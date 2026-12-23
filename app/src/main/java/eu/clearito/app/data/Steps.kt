package eu.clearito.app.data

import java.time.Instant
import java.time.ZoneId
import kotlin.math.abs
import uniffi.clearito_ffi.AccountState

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

data class AppState(
    /** Null until the database is open. */
    val account: AccountState? = null,
    val id: String? = null,
    val name: String? = null,
    val termsAccepted: Boolean = false,
    val findableAnswered: Boolean = false,
    val notificationsAsked: Boolean = false,
    /** A registration was sent, but the answer never came. */
    val pendingUncertain: Boolean = false,
    val confirmed: Confirmed? = null,
    val status: Status? = null,
    /** The waiting period this phone has started itself, because the PIN was forgotten. */
    val ownWait: Long? = null,
    val clockWrong: Boolean = false,
    val offline: Boolean = false,
)

enum class Step { LOADING, WELCOME, NUMBER, EXISTING, CONNECTING, NAME, FINDABLE, NOTIFICATIONS, HOME, REPLACED, DELETED, UNKNOWN }

/** Which screen comes next only depends on what is stored, so the app goes on where it was closed. */
fun nextStep(state: AppState): Step = when (state.account) {
    null -> Step.LOADING
    AccountState.NONE, AccountState.PENDING -> when {
        state.account == AccountState.PENDING && state.pendingUncertain -> Step.CONNECTING
        !state.termsAccepted -> Step.WELCOME
        state.confirmed?.existing != null -> Step.EXISTING
        else -> Step.NUMBER
    }
    AccountState.ACTIVE -> when {
        state.name == null -> Step.NAME
        !state.findableAnswered -> Step.FINDABLE
        !state.notificationsAsked -> Step.NOTIFICATIONS
        else -> Step.HOME
    }
    AccountState.REPLACED -> Step.REPLACED
    AccountState.DELETED -> Step.DELETED
    AccountState.UNKNOWN -> Step.UNKNOWN
}

/** Key packages from a phone with a wrong clock would be useless for others. */
fun clockIsWrong(phone: Long, server: Long): Boolean = abs(phone - server) > 30 * 60

/** Four weeks and one week before the deletion, at ten in the morning. */
fun reminderTimes(deletion: Long, zone: ZoneId): List<Long> {
    val day = Instant.ofEpochSecond(deletion).atZone(zone).toLocalDate()
    return listOf(28L, 7L).map { day.minusDays(it).atTime(10, 0).atZone(zone).toEpochSecond() }
}

fun pinCanBeSaved(pin: String, repeated: String): Boolean =
    pin.length in 6..12 && pin.all { it in '0'..'9' } && pin == repeated

/** The first [max] digits as 0 to 9, whatever script or separators the keyboard uses. */
fun digits(input: String, max: Int): String =
    input.mapNotNull { it.digitToIntOrNull() }.take(max).joinToString("")
