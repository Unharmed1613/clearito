package eu.clearito.app.data

import java.time.Instant
import java.time.ZoneId
import kotlin.math.abs
import uniffi.clearito_ffi.AccountState
import uniffi.clearito_ffi.Contact

enum class PinState { NONE, REQUIRED, LOCKED }

/** The account that a confirmed number already has. */
data class Existing(val account: String, val pin: PinState, val waitUntil: Long?, val waitOver: Boolean)

/** A number that was just confirmed by SMS. Only kept in memory. */
data class Confirmed(val ticket: String, val existing: Existing?)

/** What the server says about the own account. */
data class Status(
    val findable: Boolean,
    val pin: Boolean,
    val pinLocked: Boolean,
    val waitUntil: Long?,
    val waitOver: Boolean,
    val packagesLeft: Int,
)

/** Whether the encrypted database can be used. */
enum class Storage {
    OK,

    /** It did not work this time, for example because the disk is full. */
    BUSY,

    /** It does not fit its key any more. */
    UNREADABLE,
}

/** This phone has asked for a waiting period, but the answer has not come. */
const val OWN_WAIT_REQUESTED = -1L

data class AppState(
    val storage: Storage = Storage.OK,
    /** Null until the database is open. */
    val account: AccountState? = null,
    val id: String? = null,
    val name: String? = null,
    val termsAccepted: Boolean = false,
    val findableAnswered: Boolean = false,
    val addressBookAsked: Boolean = false,
    val notificationsAsked: Boolean = false,
    /** A registration was sent, but the answer never came. */
    val pendingUncertain: Boolean = false,
    val confirmed: Confirmed? = null,
    val status: Status? = null,
    /** The waiting period this phone has started itself, or [OWN_WAIT_REQUESTED]. */
    val ownWait: Long? = null,
    /** Everybody the core knows, including open requests and blocked people. */
    val contacts: List<Contact> = emptyList(),
    val pinSuggested: Boolean = false,
    val clockWrong: Boolean = false,
    val offline: Boolean = false,
)

enum class Step { STORAGE, LOADING, WELCOME, NUMBER, EXISTING, CONNECTING, NAME, FINDABLE, ADDRESS_BOOK, NOTIFICATIONS, HOME, REPLACED, DELETED, UNKNOWN }

/** Which screen comes next only depends on what is stored, so the app goes on where it was closed. */
fun nextStep(state: AppState): Step = when {
    state.storage != Storage.OK -> Step.STORAGE
    state.account == null -> Step.LOADING
    else -> nextStep(state, state.account)
}

private fun nextStep(state: AppState, account: AccountState) = when (account) {
    AccountState.NONE, AccountState.PENDING -> when {
        account == AccountState.PENDING && state.pendingUncertain -> Step.CONNECTING
        !state.termsAccepted -> Step.WELCOME
        state.confirmed?.existing != null -> Step.EXISTING
        else -> Step.NUMBER
    }
    AccountState.ACTIVE -> when {
        state.name == null -> Step.NAME
        !state.findableAnswered -> Step.FINDABLE
        !state.addressBookAsked -> Step.ADDRESS_BOOK
        !state.notificationsAsked -> Step.NOTIFICATIONS
        else -> Step.HOME
    }
    AccountState.REPLACED -> Step.REPLACED
    AccountState.DELETED -> Step.DELETED
    AccountState.UNKNOWN -> Step.UNKNOWN
}

/** A link that was opened waits until the app is set up. */
fun linkToAsk(link: String?, state: AppState): String? = link?.takeIf { nextStep(state) == Step.HOME }

/** Key packages from a phone with a wrong clock would be useless for others. */
fun clockIsWrong(phone: Long, server: Long): Boolean = abs(phone - server) > 30 * 60

/** Four weeks and one week before the deletion, at ten in the morning. */
fun reminderTimes(deletion: Long, zone: ZoneId): List<Long> {
    val day = Instant.ofEpochSecond(deletion).atZone(zone).toLocalDate()
    return listOf(28L, 7L).map { day.minusDays(it).atTime(10, 0).atZone(zone).toEpochSecond() }
}

fun isPin(text: String): Boolean = text.length in 6..12 && text.all { it in '0'..'9' }

fun pinCanBeSaved(pin: String, repeated: String): Boolean = isPin(pin) && pin == repeated

/** The first [max] digits as 0 to 9, whatever script or separators the keyboard uses. */
fun digits(input: String, max: Int): String =
    input.mapNotNull { it.digitToIntOrNull() }.take(max).joinToString("")

/** When a stranger could take over the account, if one has started a waiting period. */
fun takeover(state: AppState): Long? = state.status?.waitUntil?.takeIf { it != state.ownWait }

/** What this phone knows about its own waiting period after the server named the current one. */
fun ownWaitAfter(own: Long?, server: Long?): Long? =
    if (own == OWN_WAIT_REQUESTED) server else own?.takeIf { it == server }
