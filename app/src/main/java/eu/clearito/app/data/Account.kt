package eu.clearito.app.data

import android.content.Context
import android.util.Base64
import androidx.core.content.edit
import java.io.IOException
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import uniffi.clearito_ffi.AccountState
import uniffi.clearito_ffi.Core
import uniffi.clearito_ffi.Registration

/**
 * The own account: what is stored on the phone and what the server knows. One instance per process,
 * because the core expects to be the only user of its database.
 *
 * Every function throws [ApiException] or [IOException]. A function goes on when its caller is
 * cancelled, for example because the screen was turned.
 */
class Account private constructor(private val context: Context) {
    private val prefs = context.getSharedPreferences("account", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val lock = Mutex()
    private lateinit var core: Core
    private var token: String? = null

    private val mutableState = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = mutableState.asStateFlow()

    private suspend fun <T> run(work: () -> T): T = scope.async {
        lock.withLock {
            if (!::core.isInitialized) open()
            try {
                work()
            } catch (e: JSONException) {
                throw IOException("unexpected answer", e)
            }
        }
    }.await()

    private fun open() {
        core = Core.open(context.filesDir.path, DatabaseKey(context).load())
        val account = core.accountState()
        mutableState.value = AppState(
            account = account,
            id = if (account == AccountState.NONE) null else core.registration().account,
            name = core.name(),
            termsAccepted = prefs.getBoolean(TERMS, false),
            findableAnswered = core.findableAnswered(),
            notificationsAsked = prefs.getBoolean(NOTIFICATIONS, false),
            pendingUncertain = account == AccountState.PENDING,
        )
    }

    /** The app came to the foreground. */
    suspend fun opened() = run {
        connected {
            authorized("POST", "/account/opened")
            refresh()
        }
        registerAgain()
    }

    /** Regularly while the app is in the foreground, or when the user wants to try again. */
    suspend fun poll() = run {
        connected { refresh() }
        registerAgain()
    }

    // Setup

    suspend fun acceptTerms() = run {
        prefs.edit { putBoolean(TERMS, true) }
        mutableState.update { it.copy(termsAccepted = true) }
    }

    suspend fun requestCode(number: String) = run {
        request("POST", "/codes", json("number" to number))
        Unit
    }

    /** For a new account the code is all that is needed. Otherwise the user has to choose first. */
    suspend fun confirmForSetup(number: String, code: String) = run {
        val confirmed = check(number, code)
        mutableState.update { it.copy(confirmed = confirmed) }
        if (confirmed.existing == null) register("new", null)
    }

    suspend fun recover(pin: String?) = run { register("recover", pin) }

    /** Deletes the old account of the number. */
    suspend fun replace(pin: String?) = run { register("replace", pin) }

    /** Waits for a recovery without the PIN. */
    suspend fun startWait() = run {
        val confirmed = checkNotNull(state.value.confirmed)
        val until = request("POST", "/wait", json("ticket" to confirmed.ticket)).getLong("wait_until")
        val existing = confirmed.existing?.copy(waitUntil = until)
        mutableState.update { it.copy(confirmed = confirmed.copy(existing = existing)) }
    }

    suspend fun forgetNumber() = run { mutableState.update { it.copy(confirmed = null) } }

    suspend fun setName(name: String) = run {
        val stored = core.setName(name)
        mutableState.update { it.copy(name = stored) }
    }

    suspend fun setFindable(findable: Boolean) = run {
        authorized("PUT", "/account/findable", json("findable" to findable))
        core.setFindableAnswered()
        mutableState.update { it.copy(findableAnswered = true, status = it.status?.copy(findable = findable)) }
    }

    suspend fun notificationsAsked() = run {
        prefs.edit { putBoolean(NOTIFICATIONS, true) }
        mutableState.update { it.copy(notificationsAsked = true) }
    }

    private fun check(number: String, code: String): Confirmed {
        val answer = request("POST", "/codes/check", json("number" to number, "code" to code))
        val existing = answer.optJSONObject("existing")?.let {
            Existing(
                account = it.getString("account"),
                pin = PinState.valueOf(it.getString("pin").uppercase(Locale.ROOT)),
                waitUntil = it.optionalLong("wait_until"),
                waitOver = it.getBoolean("wait_over"),
            )
        }
        return Confirmed(answer.getString("ticket"), existing)
    }

    private fun register(mode: String, pin: String?) {
        val confirmed = checkNotNull(state.value.confirmed)
        val own = core.prepareAccount(confirmed.existing?.account.takeIf { mode == "recover" })
        send(own, mode, confirmed.ticket, pin)
    }

    /** The registration of a new account got lost, but the number is still confirmed. */
    private fun registerAgain() {
        val state = state.value
        val lost = state.account == AccountState.PENDING && !state.pendingUncertain
        if (!lost || state.confirmed == null || state.confirmed.existing != null) return
        try {
            register("new", null)
        } catch (_: ApiException) {
            // Back to the number.
        } catch (_: IOException) {
            // Still uncertain, so the next attempt starts with a login.
        }
    }

    private fun send(own: Registration, mode: String, ticket: String, pin: String?) {
        // Only an answer tells whether the account exists now.
        mutableState.update { it.copy(account = core.accountState(), pendingUncertain = true) }
        val body = json(
            "ticket" to ticket,
            "mode" to mode,
            "pin" to pin,
            "account" to own.account,
            "device" to own.device,
            "login_key" to encode(own.loginKey),
            "record" to encode(own.record),
        )
        try {
            request("POST", "/accounts", body)
        } catch (e: ApiException) {
            mutableState.update { it.copy(pendingUncertain = false, confirmed = it.confirmed?.after(e)) }
            throw e
        }
        remember(AccountState.ACTIVE)
        // The account is ready. What is missing follows when the app is opened or after a minute.
        connected { refresh() }
    }

    // What the server has to know

    /** Runs [work] logged in. Without a connection the app stays usable. */
    private fun connected(work: () -> Unit) {
        val reachable = when (state.value.account) {
            AccountState.PENDING -> state.value.pendingUncertain
            AccountState.ACTIVE, AccountState.UNKNOWN -> true
            else -> false
        }
        if (!reachable) return
        try {
            // A new login compares the clocks again.
            if (token == null || state.value.clockWrong) logIn()
            work()
            mutableState.update { it.copy(offline = false) }
        } catch (_: IOException) {
            mutableState.update { it.copy(offline = true) }
        } catch (e: ApiException) {
            // Those that say something about the account are already handled in logIn.
            if (e.code !in GONE) mutableState.update { it.copy(offline = true) }
        }
    }

    private fun refresh() {
        val answer = authorized("GET", "/account")
        val status = Status(
            findable = answer.getBoolean("findable"),
            pin = answer.getBoolean("pin"),
            pinLocked = answer.getBoolean("pin_locked"),
            waitUntil = answer.optionalLong("wait_until"),
            waitOver = answer.getBoolean("wait_over"),
            packagesLeft = answer.getInt("packages_left"),
        )
        mutableState.update { it.copy(status = status) }
        if (!state.value.clockWrong) refill(status.packagesLeft)
    }

    /** Leaves key packages on the server, so that others can start a chat while this phone is off. */
    private fun refill(left: Int) {
        val now = now()
        val lastResort = core.lastResortDue(now)
        val missing = if (left < 10) 30 - left else 0
        if (missing == 0 && !lastResort) return
        val packages = if (missing > 0) core.keyPackages(missing.toUInt(), false).map(::encode) else emptyList()
        val body = json(
            "packages" to JSONArray(packages),
            "last_resort" to if (lastResort) encode(core.keyPackages(1u, true).single()) else null,
        )
        authorized("PUT", "/packages", body)
        if (lastResort) core.lastResortUploaded(now)
    }

    private fun authorized(method: String, path: String, body: JSONObject? = null): JSONObject {
        try {
            return request(method, path, body, token ?: logIn())
        } catch (e: ApiException) {
            if (e.code != "session_invalid") throw e
        }
        return request(method, path, body, logIn())
    }

    private fun logIn(): String {
        token = null
        val own = core.registration()
        val nonce = request("POST", "/challenge").getString("nonce")
        val body = json(
            "account" to own.account,
            "device" to own.device,
            "nonce" to nonce,
            "signature" to encode(core.signLogin(Base64.decode(nonce, Base64.DEFAULT))),
        )
        val answer = try {
            request("POST", "/session", body)
        } catch (e: ApiException) {
            refused(e.code)
            throw e
        }
        val clockWrong = clockIsWrong(now(), answer.getLong("time"))
        mutableState.update { it.copy(clockWrong = clockWrong) }
        remember(AccountState.ACTIVE)
        return answer.getString("token").also { token = it }
    }

    private fun refused(code: String) {
        val account = GONE[code] ?: return
        if (state.value.account == AccountState.PENDING) {
            // The registration never arrived. The phone starts again with the number.
            mutableState.update { it.copy(pendingUncertain = false) }
        } else {
            remember(account)
        }
    }

    private fun remember(account: AccountState) {
        if (core.accountState() != account) core.setAccountState(account)
        mutableState.update {
            it.copy(
                account = account,
                id = core.registration().account,
                pendingUncertain = false,
                confirmed = null,
                status = it.status.takeIf { account == AccountState.ACTIVE },
            )
        }
    }

    companion object {
        private const val TERMS = "terms_accepted"
        private const val NOTIFICATIONS = "notifications_asked"
        private val GONE = mapOf(
            "replaced" to AccountState.REPLACED,
            "deleted" to AccountState.DELETED,
            "unknown" to AccountState.UNKNOWN,
        )
        private var instance: Account? = null

        @Synchronized
        fun get(context: Context): Account =
            instance ?: Account(context.applicationContext).also { instance = it }

        /** What is still true after the server refused a registration. */
        private fun Confirmed.after(e: ApiException) = when (e.code) {
            "ticket_invalid", "mode_mismatch" -> null
            "pin_locked" -> copy(existing = existing?.copy(pin = PinState.LOCKED))
            "pin_wrong" if e.left == 0 -> copy(existing = existing?.copy(pin = PinState.LOCKED))
            else -> this
        }

        private fun now() = System.currentTimeMillis() / 1000

        private fun encode(bytes: ByteArray) = Base64.encodeToString(bytes, Base64.NO_WRAP)

        /** Leaves out what is null. */
        private fun json(vararg values: Pair<String, Any?>) =
            JSONObject().apply { for ((key, value) in values) if (value != null) put(key, value) }

        private fun JSONObject.optionalLong(key: String) = if (isNull(key)) null else getLong(key)
    }
}
