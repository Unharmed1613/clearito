package eu.clearito.app.ui

import android.app.Application
import android.os.SystemClock
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import eu.clearito.app.R
import eu.clearito.app.data.Account
import eu.clearito.app.data.ApiException
import eu.clearito.app.data.Comparison
import eu.clearito.app.data.Confirmed
import eu.clearito.app.data.Match
import eu.clearito.app.data.Step
import eu.clearito.app.data.StorageException
import java.io.IOException
import uniffi.clearito_ffi.InvitationLink
import uniffi.clearito_ffi.KernException
import kotlinx.coroutines.launch
import uniffi.clearito_ffi.germanMobile

/**
 * What was typed in and is not stored yet. Lives as long as the process. Android would write
 * `rememberSaveable` to disk, and the number, the code and the PIN must not get there.
 */
class Form(application: Application) : AndroidViewModel(application) {
    val account = Account.get(application)

    var busy by mutableStateOf(false)
        private set
    var problem by mutableStateOf<Problem?>(null)

    var number by mutableStateOf("")
    var code by mutableStateOf("")
    var pin by mutableStateOf("")
    var newPin by mutableStateOf("")
    var repeatedPin by mutableStateOf("")
    var name by mutableStateOf("")

    /** A number that was confirmed to move the account there, or to stop a takeover. */
    var confirmed by mutableStateOf<Confirmed?>(null)
    var otherPin by mutableStateOf("")

    /** Where the user is, apart from the chats. */
    var place by mutableStateOf<Place?>(null)
        private set

    /** The one that [place] is about. */
    var contact by mutableStateOf<String?>(null)
        private set

    /** A link that was opened and is not answered yet. */
    var link by mutableStateOf<String?>(null)

    var shownCode by mutableStateOf<InvitationLink?>(null)
        private set

    /** Who was found by the address book. Null before that. */
    var comparison by mutableStateOf<Comparison<Match>?>(null)

    /** The user has seen the warning about this waiting period since the app was opened. */
    var seenWait by mutableStateOf<Long?>(null)

    private var step: Step? = null

    /** The number that got the last code, as the server expects it. */
    var sentTo by mutableStateOf<String?>(null)

    /** When another code can be requested, in milliseconds since the phone was started. */
    var resendAt by mutableStateOf(0L)
        private set

    /** Runs one action at a time and shows what went wrong. */
    fun run(action: suspend Account.() -> Unit) {
        if (busy) return
        busy = true
        problem = null
        viewModelScope.launch {
            try {
                account.action()
            } catch (_: IOException) {
                problem = Problem.Offline
            } catch (e: ApiException) {
                problem = Problem.Refused(e.code, e.left, e.retryAfter)
            } catch (_: StorageException) {
                problem = Problem.Text(R.string.problem_storage)
            } catch (e: KernException) {
                problem = Problem.Text(problemText(e))
            } finally {
                busy = false
            }
        }
    }

    fun requestCode() {
        val number = germanMobile(number)
        if (number == null) {
            problem = Problem.Refused("number_not_supported")
            return
        }
        run {
            code = ""
            try {
                requestCode(number)
                sentTo = number
                // It may have been about another number.
                resendAt = 0
            } catch (e: ApiException) {
                if (e.code == "too_many_codes") {
                    resendAt = SystemClock.elapsedRealtime() + (e.retryAfter ?: 60) * 1000
                    // The last code may still be on its way, for example after the app was closed.
                    sentTo = number
                }
                throw e
            }
        }
    }

    /** Another step has begun, so nothing from the last one is needed. Turning the phone is none. */
    fun enter(step: Step) {
        if (step == this.step) return
        this.step = step
        place = null
        forget()
    }

    fun clear() {
        problem = null
        forget()
    }

    private fun forget() {
        number = ""
        code = ""
        pin = ""
        newPin = ""
        repeatedPin = ""
        name = ""
        sentTo = null
        confirmed = null
        otherPin = ""
        comparison = null
    }

    suspend fun showCode() {
        shownCode = account.code(shownCode)
    }

    fun go(place: Place?) {
        clear()
        this.place = place
        // From now on somebody could scan the code.
        if (place == Place.ADD) account.wake()
    }

    fun open(place: Place, contact: String) {
        this.contact = contact
        go(place)
    }

    /** Leaves the place after its work is done. */
    fun done(message: Int) {
        Toast.makeText(getApplication(), message, Toast.LENGTH_LONG).show()
        go(place?.parent)
    }
}

enum class Place(val parent: Place? = null) {
    SETTINGS,
    NAME(SETTINGS),
    FINDABLE(SETTINGS),
    NUMBER(SETTINGS),
    PIN(SETTINGS),
    PIN_FORGOTTEN(PIN),
    DELETE(SETTINGS),
    INFO(SETTINGS),
    LICENSES(INFO),
    BLOCKED(SETTINGS),

    ADD,
    SCAN(ADD),
    ADDRESS_BOOK(ADD),
    REQUESTS,
    REQUEST(REQUESTS),
    CONTACT,
    RENAME(CONTACT),
    CHECK(CONTACT),

    /** From the warning above the chats. */
    STOP,
}

private fun problemText(e: KernException) = when (e) {
    is KernException.ReservedName -> R.string.problem_name_reserved
    is KernException.TooManyLinks -> R.string.problem_too_many_links
    is KernException.Blocked -> R.string.problem_blocked
    is KernException.NotClearito -> R.string.problem_not_clearito
    is KernException.NewerVersion -> R.string.problem_newer_version
    is KernException.DamagedInvitation -> R.string.problem_damaged_invitation
    is KernException.Temporary, is KernException.Failed -> R.string.problem_storage
}

sealed interface Problem {
    data object Offline : Problem

    data class Refused(val code: String, val left: Int? = null, val retryAfter: Long? = null) : Problem

    /** A text of the app itself. */
    data class Text(val text: Int) : Problem
}
