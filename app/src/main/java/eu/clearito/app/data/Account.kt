package eu.clearito.app.data

import android.content.Context
import android.util.Base64
import androidx.core.content.edit
import eu.clearito.app.cancelReminders
import eu.clearito.app.setReminders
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
import uniffi.clearito_ffi.deletionTimeFrom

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
        if (prefs.getBoolean(WIPING, false)) erase()
        load()
    }

    private fun load() {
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
            ownWait = prefs.getLong(OWN_WAIT, 0).takeIf { it != 0L },
        )
    }

    /** The app came to the foreground. */
    suspend fun opened() = run {
        connected {
            authorized("POST", "/account/opened")
            setReminders(context, deletionTimeFrom(now()))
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
        prefs.edit { putBoolean(FINDABLE, findable) }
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
        try {
            request("POST", "/accounts", registration(own, mode, ticket, pin))
        } catch (e: ApiException) {
            mutableState.update { it.copy(pendingUncertain = false, confirmed = it.confirmed?.after(e)) }
            throw e
        }
        remember(AccountState.ACTIVE)
        // The account is ready. What is missing follows when the app is opened or after a minute.
        connected {
            setReminders(context, deletionTimeFrom(now()))
            refresh()
        }
    }

    // Settings

    /** Sets, changes or removes the PIN. Without [new] it is removed. */
    suspend fun setPin(current: String?, new: String?) = run {
        try {
            authorized("PUT", "/account/pin", json("current" to current, "new" to new))
        } finally {
            // Also after a wrong PIN, because it may be locked now.
            connected { refresh() }
        }
    }

    /** Whether the confirmed number belongs to somebody else's account, which would have to go. */
    suspend fun confirmNumber(number: String, code: String): Confirmed = run { check(number, code) }

    fun isOwn(existing: Existing) = existing.account == state.value.id

    /** Moves the account to the confirmed number. With the own number, this only stops a takeover. */
    suspend fun setNumber(ticket: String, pin: String?, deleteExisting: Boolean, existingPin: String?) = run {
        val body = json(
            "ticket" to ticket,
            "pin" to pin,
            "delete_existing" to deleteExisting,
            "existing_pin" to existingPin,
        )
        authorized("PUT", "/account/number", body)
        rememberOwnWait(null)
        connected { refresh() }
    }

    /**
     * The PIN of this account was forgotten. Returns false if the number is not the own one.
     *
     * The period is only remembered as the own one if none was running before. Otherwise this phone
     * would hide the warning about a stranger who has started it.
     */
    suspend fun forgetPin(number: String, code: String): Boolean = run {
        val confirmed = check(number, code)
        val existing = confirmed.existing
        if (existing == null || !isOwn(existing)) return@run false
        val until = request("POST", "/wait", json("ticket" to confirmed.ticket)).getLong("wait_until")
        if (existing.waitUntil == null) rememberOwnWait(until)
        connected { refresh() }
        true
    }

    private fun rememberOwnWait(until: Long?) {
        prefs.edit(commit = true) { if (until == null) remove(OWN_WAIT) else putLong(OWN_WAIT, until) }
        mutableState.update { it.copy(ownWait = until) }
    }

    /** The server does not know the account any more, so it is registered again with the same keys. */
    suspend fun confirmAgain(number: String, code: String) = run {
        val confirmed = check(number, code)
        val existing = confirmed.existing
        when {
            existing == null -> restore(confirmed.ticket)
            // It came back, or the answer to the last attempt got lost.
            isOwn(existing) -> authorized("POST", "/account/opened")
            else -> remember(AccountState.REPLACED)
        }
        connected { refresh() }
    }

    private fun restore(ticket: String) {
        val own = core.registration()
        request("POST", "/accounts", registration(own, "new", ticket, null))
        remember(AccountState.ACTIVE)
        authorized("PUT", "/account/findable", json("findable" to prefs.getBoolean(FINDABLE, false)))
    }

    /**
     * Deletes the account on the server and then everything on this phone. If the server cannot be
     * reached, nothing on this phone changes.
     */
    suspend fun delete() = run {
        prefs.edit(commit = true) { putBoolean(DELETING, true) }
        try {
            authorized("DELETE", "/account")
        } catch (e: ApiException) {
            // An earlier attempt has worked, but its answer got lost. Or the server lost the account.
            if (e.code != "deleted" && e.code != "unknown") throw e
        }
        wipe()
    }

    /** Deletes everything on this phone, to begin again. */
    suspend fun startOver() = run { wipe() }

    private fun wipe() {
        // The next start goes on if the app ends in the middle of this.
        prefs.edit(commit = true) { putBoolean(WIPING, true) }
        core.close()
        token = null
        erase()
        load()
    }

    private fun erase() {
        cancelReminders(context)
        // Without its key the database is unreadable, whatever remains of it in the flash memory.
        DatabaseKey(context).delete()
        val files = context.filesDir.listFiles { file -> file.name.startsWith(DATABASE) }.orEmpty()
        for (file in files) check(file.delete()) { "cannot delete the database" }
        prefs.edit(commit = true) { clear() }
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
            if (prefs.getBoolean(DELETING, false)) prefs.edit { remove(DELETING) }
        } catch (_: IOException) {
            token = null
            mutableState.update { it.copy(offline = true) }
        } catch (e: ApiException) {
            // Those that say something about the account are already handled in logIn.
            if (e.code !in GONE) mutableState.update { it.copy(offline = true) }
            // The user wanted this, but the answer of the server got lost.
            if (e.code == "deleted" && prefs.getBoolean(DELETING, false)) wipe()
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
            // The server will not delete this account for lack of use any more.
            cancelReminders(context)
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
        private const val FINDABLE = "findable"
        private const val OWN_WAIT = "own_wait"

        /** The user has confirmed the deletion, but maybe the server has not heard of it. */
        private const val DELETING = "deleting"
        private const val WIPING = "wiping"

        /** As the core names it. Its other files begin with the same name. */
        private const val DATABASE = "clearito.db"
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

        private fun registration(own: Registration, mode: String, ticket: String, pin: String?) = json(
            "ticket" to ticket,
            "mode" to mode,
            "pin" to pin,
            "account" to own.account,
            "device" to own.device,
            "login_key" to encode(own.loginKey),
            "record" to encode(own.record),
        )

        private fun JSONObject.optionalLong(key: String) = if (isNull(key)) null else getLong(key)
    }
}
