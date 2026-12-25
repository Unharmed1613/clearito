package eu.clearito.app.data

import android.content.Context
import android.os.SystemClock
import android.util.Base64
import androidx.core.content.edit
import eu.clearito.app.BuildConfig
import eu.clearito.app.cancelReminders
import eu.clearito.app.setReminders
import java.io.IOException
import java.security.GeneralSecurityException
import java.text.Collator
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import uniffi.clearito_ffi.AccountState
import uniffi.clearito_ffi.Core
import uniffi.clearito_ffi.InvitationKind
import uniffi.clearito_ffi.InvitationLink
import uniffi.clearito_ffi.KernException
import uniffi.clearito_ffi.Registration
import uniffi.clearito_ffi.Task
import uniffi.clearito_ffi.deletionTimeFrom
import uniffi.clearito_ffi.germanMobile

/**
 * The own account: what is stored on the phone and what the server knows. One instance per process,
 * because the core expects to be the only user of its database.
 *
 * Every function throws [ApiException], [IOException] without a connection, [StorageException], or a
 * [KernException] that says what the user did wrong. A function goes on when its caller is cancelled,
 * for example because the screen was turned.
 */
class Account private constructor(private val context: Context) {
    private val prefs = context.getSharedPreferences("account", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val lock = Mutex()

    @Volatile
    private var opened: Core? = null
    private val core get() = checkNotNull(opened)

    /** The server does not know yet that the app was opened. Only this counts as use. */
    private var openingReported = false
    private var token: String? = null

    /** When the server was last asked about the account, in milliseconds since the phone was started. */
    private var refreshed = 0L

    /** When the user did something that others may answer. */
    @Volatile
    private var changed = 0L
    private val wake = Channel<Unit>(Channel.CONFLATED)

    private val mutableState = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = mutableState.asStateFlow()

    private suspend fun <T> run(work: () -> T): T = scope.async {
        lock.withLock {
            guarded {
                if (opened == null) open()
                work()
            }
        }
    }.await()

    /** Needs only the database, so it does not wait for the network. */
    private suspend fun <T> local(work: Core.() -> T): T =
        scope.async { guarded { checkNotNull(opened).work() } }.await()

    /** Like [local], and the server gets to know about it afterwards. */
    private suspend fun <T> change(work: Core.() -> T): T = local {
        work().also {
            showContacts()
            changed = SystemClock.elapsedRealtime()
            wake()
        }
    }

    private fun <T> guarded(work: () -> T): T = try {
        work()
    } catch (e: JSONException) {
        throw IOException("unexpected answer", e)
    } catch (e: KernException) {
        if (e !is KernException.Temporary && e !is KernException.Failed) throw e
        throw StorageException(unreadable = false, e)
    } catch (e: GeneralSecurityException) {
        throw StorageException(unreadable = false, e)
    }

    private fun open() {
        try {
            if (prefs.getBoolean(WIPING, false)) erase()
            val key = DatabaseKey(context).load()
            opened = try {
                Core.open(context.filesDir.path, key)
            } catch (e: KernException.Failed) {
                throw StorageException(unreadable = true, e)
            }
            show()
        } catch (e: Exception) {
            opened?.close()
            opened = null
            val unreadable = e is StorageException && e.unreadable
            mutableState.value = AppState(storage = if (unreadable) Storage.UNREADABLE else Storage.BUSY)
            throw e as? StorageException ?: StorageException(unreadable = false, e)
        }
    }

    /** Fills the state from the database. */
    private fun show() {
        val account = core.accountState()
        mutableState.value = AppState(
            account = account,
            id = if (account == AccountState.NONE) null else core.registration().account,
            name = core.name(),
            termsAccepted = prefs.getBoolean(TERMS, false),
            findableAnswered = core.findableAnswered(),
            addressBookAsked = prefs.getBoolean(ADDRESS_BOOK, false),
            notificationsAsked = prefs.getBoolean(NOTIFICATIONS, false),
            pendingUncertain = account == AccountState.PENDING,
            ownWait = prefs.getLong(OWN_WAIT, 0).takeIf { it != 0L },
            contacts = core.contacts(now()),
            pinSuggested = prefs.getBoolean(PIN_SUGGESTED, false),
        )
    }

    private fun showContacts() = mutableState.update { it.copy(contacts = core.contacts(now())) }

    /** The app came to the foreground. */
    suspend fun opened() {
        openingReported = false
        refreshed = 0
        poll()
    }

    /** Lets the next [poll] begin at once. */
    fun wake() {
        wake.trySend(Unit)
    }

    /** Until it is time for the next [poll]. Shorter if an answer is likely. */
    suspend fun pause(expecting: Boolean) {
        val soon = expecting || SystemClock.elapsedRealtime() - changed < 30_000
        withTimeoutOrNull(if (soon) 2_000 else 15_000) { wake.receive() }
    }

    /** Regularly while the app is in the foreground, or when the user wants to try again. */
    suspend fun poll() {
        try {
            run {
                connected {
                    if (refreshed == 0L || SystemClock.elapsedRealtime() - refreshed > 60_000) refresh()
                    // Times are part of keys and invitations, and a wrong one would throw away good ones.
                    if (!state.value.clockWrong) sync(core, connection, ::now)
                }
                if (state.value.account != AccountState.NONE) showContacts()
                registerAgain()
            }
        } catch (_: StorageException) {
            // If the database does not open, the state says so. Anything else is tried again later.
        }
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
        wake()
    }

    suspend fun setFindable(findable: Boolean) = run {
        authorized("PUT", "/account/findable", json("findable" to findable))
        prefs.edit { putBoolean(FINDABLE, findable) }
        core.setFindableAnswered()
        mutableState.update { it.copy(findableAnswered = true, status = it.status?.copy(findable = findable)) }
    }

    suspend fun addressBookAsked() = run {
        prefs.edit { putBoolean(ADDRESS_BOOK, true) }
        mutableState.update { it.copy(addressBookAsked = true) }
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
        mutableState.update { it.copy(account = core.accountState()) }
        try {
            request("POST", "/accounts", registration(own, mode, ticket, pin))
        } catch (e: ApiException) {
            mutableState.update { it.copy(confirmed = it.confirmed?.after(e)) }
            throw e
        } catch (e: Exception) {
            // Only an answer tells whether the account exists now. Not earlier than here, because
            // this leaves the screen and with it what was typed in.
            mutableState.update { it.copy(pendingUncertain = true, offline = true) }
            throw e
        }
        remember(AccountState.ACTIVE)
        // The account is ready. What is missing follows after a minute.
        openingReported = false
        connected { refresh() }
    }

    // Contacts

    /** Asks for the first time, or again if the contact may be asked again. */
    suspend fun ask(account: String, ownName: String?) = change { request(account, ownName, now()) }

    suspend fun accept(account: String) = change { accept(account, now()) }

    suspend fun decline(account: String) = change { decline(account, now()) }

    /** Without [name] the contact is shown with the name they chose. */
    suspend fun rename(account: String, name: String?) = change { rename(account, name) }

    suspend fun block(account: String) = change { block(account, now()) }

    suspend fun unblock(account: String) = change { unblock(account, now()) }

    /** The code to show: [shown] until somebody has used it or it has been visible for too long. */
    suspend fun code(shown: InvitationLink?): InvitationLink = local {
        val good = shown != null && now() < shown.openUntil && invitationIsOpen(shown.link, now())
        if (good) shown else invite(InvitationKind.CODE, BuildConfig.INVITE_URL, now())
    }

    suspend fun newLink(): String = local { invite(InvitationKind.LINK, BuildConfig.INVITE_URL, now()).link }

    suspend fun openLinks() = local { openLinks(now()) }

    suspend fun withdraw(link: Long) = local { withdraw(link) }

    suspend fun openInvitation(text: String) = change { openInvitation(text, now()) }

    /** Who from the address book wants to be found. Only the numbers go to the server. */
    suspend fun findByNumber(): Comparison<Match> = run {
        val entries = readAddressBook(context.contentResolver)
        val names = numbersToMatch(entries, BuildConfig.TEST_NUMBERS_ONLY, ::germanMobile)
        // Sorted, so that the next time can go on where this one had to stop.
        val result = compare(names.keys.sorted(), prefs.getInt(COMPARED, 0)) { block ->
            val matches = authorized("POST", "/contacts/match", json("numbers" to JSONArray(block))).getJSONArray("matches")
            List(matches.length()) { matches.getJSONObject(it) }
        }
        prefs.edit { putInt(COMPARED, result.next) }
        val found = result.found.map { Match(it.getString("account"), names[it.getString("number")].orEmpty()) }
            .filter { it.account != state.value.id && it.name.isNotEmpty() }
            .distinctBy { it.account }
            .sortedWith(compareBy(Collator.getInstance(), Match::name))
        Comparison(found, result.compared, result.total, result.next)
    }

    /** The user has seen the suggestion to set a PIN. */
    suspend fun pinSuggested() = change {
        prefs.edit { putBoolean(PIN_SUGGESTED, true) }
        mutableState.update { it.copy(pinSuggested = true) }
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
        // Before the request, because its answer may get lost. The next status then tells the time.
        if (existing.waitUntil == null) rememberOwnWait(OWN_WAIT_REQUESTED)
        request("POST", "/wait", json("ticket" to confirmed.ticket))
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
            existing == null -> {
                val body = registration(core.registration(), "new", confirmed.ticket, null)
                request("POST", "/accounts", body)
                remember(AccountState.ACTIVE)
            }
            // It came back, or the answer to the last attempt got lost.
            isOwn(existing) -> logIn()
            else -> remember(AccountState.REPLACED)
        }
        openingReported = false
        connected { refresh() }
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
    suspend fun startOver() = scope.async { lock.withLock { guarded { wipe() } } }.await()

    private fun wipe() {
        // The next start goes on if the app ends in the middle of this.
        prefs.edit(commit = true) { putBoolean(WIPING, true) }
        opened?.close()
        opened = null
        token = null
        open()
    }

    private fun erase() {
        cancelReminders(context)
        // Without its key the database is unreadable, whatever remains of it in the flash memory.
        DatabaseKey(context).delete()
        val files = context.filesDir.listFiles { file -> file.name.startsWith(DATABASE) }.orEmpty()
        if (!files.all { it.delete() }) throw StorageException(unreadable = false)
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
            if (prefs.getBoolean(RESTORE, false)) {
                // The server had forgotten the account, and with it this answer.
                authorized("PUT", "/account/findable", json("findable" to prefs.getBoolean(FINDABLE, false)))
                prefs.edit { remove(RESTORE) }
            }
            if (!openingReported) {
                authorized("POST", "/account/opened")
                openingReported = true
                setReminders(context, deletionTimeFrom(now()))
            }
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
            if (e.code in listOf("deleted", "unknown") && prefs.getBoolean(DELETING, false)) wipe()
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
        refreshed = SystemClock.elapsedRealtime()
        if (!answer.getBoolean("address_known")) core.addressMissing()
        val ownWait = state.value.ownWait
        ownWaitAfter(ownWait, status.waitUntil).let { if (it != ownWait) rememberOwnWait(it) }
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

    private fun authorized(method: String, path: String, body: JSONObject? = null): JSONObject =
        loggedIn { request(method, path, body, it) }

    private fun <T> loggedIn(work: (token: String) -> T): T {
        try {
            return work(token ?: logIn())
        } catch (e: ApiException) {
            if (e.code != "session_invalid" || e.ownAccount) throw e
        }
        return work(logIn())
    }

    private val connection = object : Server {
        override fun waiting(): List<Packet> {
            val text = loggedIn { exchange("GET", "/queue", headers = login(it)) }
            return usable {
                val list = JSONArray(text)
                List(list.length()) { i -> list.getJSONObject(i).let { Packet(it.getString("id"), it.bytes("packet")) } }
            }
        }

        override fun remove(packet: String) {
            authorized("DELETE", "/queue/$packet")
        }

        override fun publish(address: Task.PublishAddress) {
            val body = json(
                "envelope_key" to encode(address.envelopeKey),
                "delivery_hash" to encode(address.deliveryHash),
                "keep_previous" to address.keepPrevious,
            )
            authorized("PUT", "/address", body)
        }

        override fun takePackage(account: String) =
            authorized("POST", "/packages/$account/take").let { usable { it.found(it.bytes("package")) } }

        override fun address(account: String) =
            authorized("GET", "/address/$account").let { usable { it.found(null) } }

        override fun deliver(delivery: Task.Deliver) {
            val send = { headers: Map<String, String> ->
                exchange("POST", "/queue/${delivery.device}", delivery.envelope, headers, "application/octet-stream")
            }
            val key = delivery.deliveryKey
            // With a key the server must not learn who sends this.
            if (key != null) send(mapOf("Delivery-Key" to encode(key))) else loggedIn { send(login(it)) }
        }
    }

    private fun logIn(): String = try {
        openSession()
    } catch (e: ApiException) {
        throw ApiException(e.code, e.left, e.retryAfter, ownAccount = true)
    }

    private fun openSession(): String {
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
            if (account == AccountState.UNKNOWN) prefs.edit(commit = true) { putBoolean(RESTORE, true) }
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
        private const val ADDRESS_BOOK = "address_book_asked"
        private const val NOTIFICATIONS = "notifications_asked"
        private const val FINDABLE = "findable"

        /** The server has forgotten the account, so it needs the answer about finding again. */
        private const val RESTORE = "restore"
        private const val OWN_WAIT = "own_wait"
        private const val PIN_SUGGESTED = "pin_suggested"

        /** How many numbers of the address book were compared before a limit was reached. */
        private const val COMPARED = "compared"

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

        private fun JSONObject.bytes(key: String): ByteArray = Base64.decode(getString(key), Base64.DEFAULT)

        private fun JSONObject.found(keyPackage: ByteArray?) = Found(bytes("record"), bytes("envelope_key"), keyPackage)

        private fun JSONObject.optionalLong(key: String) = if (isNull(key)) null else getLong(key)
    }
}
