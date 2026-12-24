package eu.clearito.app.ui

import android.os.SystemClock
import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import eu.clearito.app.R
import eu.clearito.app.data.Account
import eu.clearito.app.data.ApiException
import eu.clearito.app.data.AppState
import eu.clearito.app.data.PinState
import eu.clearito.app.data.digits
import kotlinx.coroutines.delay

/** Asks for the number and then for the code that was sent there. */
@Composable
fun ConfirmNumber(
    form: Form,
    title: String,
    text: String,
    onBack: (() -> Unit)? = null,
    onCode: suspend Account.(number: String, code: String) -> Unit,
) {
    val sentTo = form.sentTo
    if (sentTo == null) {
        val next = form::requestCode
        Page(title, onBack, { MainButton(stringResource(R.string.next), !form.busy && form.number.isNotBlank(), next) }) {
            Body(text)
            Field(
                form.number,
                { form.number = it.take(30) },
                stringResource(R.string.number),
                KeyboardType.Phone,
                Modifier.semantics { contentType = ContentType.PhoneNumber },
                onDone = next,
            )
            ProblemText(form.problem)
        }
        return
    }

    val back = {
        form.sentTo = null
        form.problem = null
    }
    BackHandler(onBack = back)
    val next = { if (form.code.length == 6) form.run { onCode(sentTo, form.code) } }
    val field = remember { FocusRequester() }
    Page(
        stringResource(R.string.code_title),
        back,
        {
            MainButton(stringResource(R.string.next), !form.busy && form.code.length == 6, next)
            val seconds = secondsUntil(form.resendAt)
            if (seconds > 0) {
                SideButton(stringResource(R.string.code_again_in, DateUtils.formatElapsedTime(seconds)), false) {}
            } else {
                SideButton(stringResource(R.string.code_again), !form.busy, form::requestCode)
            }
        },
    ) {
        Body(stringResource(R.string.code_text, form.number))
        Field(
            form.code,
            { form.code = digits(it, 6) },
            stringResource(R.string.code),
            KeyboardType.NumberPassword,
            Modifier.focusRequester(field).semantics { contentType = ContentType.SmsOtpCode },
            onDone = next,
        )
        ProblemText(form.problem)
    }
    // After the page has started with its title.
    LaunchedEffect(Unit) { field.requestFocus() }
}

/** Counts down to a time measured since the phone was started. */
@Composable
private fun secondsUntil(time: Long): Long {
    var now by remember(time) { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(time) {
        while (now < time) {
            delay(500)
            now = SystemClock.elapsedRealtime()
        }
    }
    return ((time - now + 999) / 1000).coerceAtLeast(0)
}

@Composable
fun ChangeNumber(form: Form, state: AppState, back: () -> Unit) = MoveAccount(
    form,
    state,
    stringResource(R.string.change_number),
    stringResource(R.string.change_number_text),
    R.string.number_changed,
    back,
)

@Composable
fun StopTakeover(form: Form, state: AppState, back: () -> Unit) = MoveAccount(
    form,
    state,
    stringResource(if (state.ownWait == null) R.string.stop_title else R.string.own_wait_end),
    stringResource(R.string.stop_text),
    if (state.ownWait == null) R.string.takeover_stopped else R.string.own_wait_ended,
    back,
)

/** Both are the same step for the server: the account belongs to the confirmed number from now on. */
@Composable
private fun MoveAccount(form: Form, state: AppState, title: String, text: String, message: Int, back: () -> Unit) {
    val hasPin = state.status?.pin
    if (hasPin == null) {
        // Otherwise a code would be wasted before it turns out that the PIN is needed.
        Page(title, back) { ProblemText(Problem.Offline) }
        return
    }
    val confirmed = form.confirmed
    if (confirmed == null) {
        ConfirmNumber(form, title, text, back) { number, code ->
            val result = confirmNumber(number, code)
            val free = result.existing == null || isOwn(result.existing)
            if (free && !hasPin) {
                setNumber(result.ticket, null, false, null)
                form.done(message)
            } else {
                form.confirmed = result
            }
        }
        return
    }

    var ask by remember { mutableStateOf(false) }
    val other = confirmed.existing?.takeIf { it.account != state.id }
    val otherNeedsPin = other != null && other.pin != PinState.NONE && !other.waitOver
    val move = {
        form.run {
            try {
                setNumber(
                    confirmed.ticket,
                    form.pin.takeIf { hasPin },
                    other != null,
                    form.otherPin.takeIf { otherNeedsPin },
                )
                form.done(message)
            } catch (e: ApiException) {
                // The number has to be confirmed again.
                if (e.code == "ticket_invalid" || e.code == "number_in_use") {
                    form.confirmed = null
                    form.sentTo = null
                }
                throw e
            }
        }
    }
    val ready = !form.busy && (!hasPin || form.pin.length >= 6) && (!otherNeedsPin || form.otherPin.length >= 6)
    Page(
        stringResource(R.string.finish_title),
        back,
        {
            if (other == null) MainButton(stringResource(R.string.next), ready, move)
            else MainButton(stringResource(R.string.other_account_yes), ready) { ask = true }
        },
    ) {
        if (hasPin) PinField(form.pin, { form.pin = it }, stringResource(R.string.own_pin))
        if (other != null) Body(stringResource(R.string.other_account))
        if (otherNeedsPin) {
            PinField(form.otherPin, { form.otherPin = it }, stringResource(R.string.other_account_pin))
        }
        ProblemText(form.problem)
    }
    if (ask) {
        Question(
            stringResource(R.string.other_account_question),
            stringResource(R.string.replace_question_text),
            stringResource(R.string.other_account_yes),
            { ask = false },
        ) {
            ask = false
            move()
        }
    }
}
