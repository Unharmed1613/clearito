package eu.clearito.app.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import eu.clearito.app.R
import eu.clearito.app.data.AppState
import eu.clearito.app.data.isPin
import eu.clearito.app.data.pinCanBeSaved

@Composable
fun ChangePin(form: Form, state: AppState, back: () -> Unit) {
    val status = state.status
    if (status == null) {
        Page(stringResource(R.string.pin), back) { ProblemText(Problem.Offline) }
        return
    }
    var askRemove by remember { mutableStateOf(false) }
    val context = LocalContext.current
    // Without the right PIN only the waiting period helps.
    val usable = status.pin && !status.pinLocked
    val waited = status.pin && status.waitOver

    val save = {
        when {
            status.pin && !isPin(form.pin) -> form.problem = Problem.Text(R.string.problem_pin_missing)
            pinCanBeSaved(form.newPin, form.repeatedPin) -> form.run {
                setPin(form.pin.takeIf { status.pin }, form.newPin)
                form.done(if (status.waitUntil == null) R.string.pin_saved else R.string.pin_saved_waiting)
            }
            isPin(form.newPin) -> form.problem = Problem.Text(R.string.problem_pin_repeat)
            else -> form.problem = Problem.Text(R.string.problem_pin_format)
        }
    }
    Page(
        stringResource(R.string.pin),
        back,
        {
            when {
                !status.pin -> MainButton(stringResource(R.string.pin_set), !form.busy, save)
                waited -> MainButton(stringResource(R.string.pin_remove), !form.busy) { askRemove = true }
                else -> {
                    val entered = !form.busy && form.pin.length >= 6
                    if (usable) {
                        MainButton(stringResource(R.string.pin_change), entered, save)
                        SideButton(stringResource(R.string.pin_remove), entered) { askRemove = true }
                    }
                    if (status.waitUntil == null) {
                        SideButton(stringResource(R.string.pin_forgotten), !form.busy) { form.go(Place.PIN_FORGOTTEN) }
                    }
                }
            }
            if (status.pin && status.waitUntil != null) {
                SideButton(stringResource(R.string.own_wait_end), !form.busy) { form.go(Place.STOP) }
            }
        },
    ) {
        Body(stringResource(R.string.pin_text))
        if (waited) Body(stringResource(R.string.pin_wait_over))
        if (status.pin && !status.waitOver && status.waitUntil != null) {
            Body(stringResource(R.string.pin_wait_running, context.formatTime(status.waitUntil)))
        }
        if (!waited) {
            if (usable) PinField(form.pin, { form.pin = it }, stringResource(R.string.pin_current))
            if (usable || !status.pin) {
                PinField(form.newPin, { form.newPin = it }, stringResource(R.string.pin_new))
                PinField(form.repeatedPin, { form.repeatedPin = it }, stringResource(R.string.pin_repeat), save)
            }
            if (status.pinLocked && form.problem == null) Body(stringResource(R.string.problem_pin_locked))
        }
        ProblemText(form.problem)
    }

    if (askRemove) {
        Question(
            stringResource(R.string.pin_remove_question),
            stringResource(R.string.pin_remove_text),
            stringResource(R.string.pin_remove),
            { askRemove = false },
        ) {
            askRemove = false
            form.run {
                setPin(form.pin.takeIf { !waited }, null)
                form.done(R.string.pin_removed)
            }
        }
    }
}

@Composable
fun ForgottenPin(form: Form, back: () -> Unit) = ConfirmNumber(
    form,
    stringResource(R.string.pin_forgotten),
    stringResource(R.string.pin_forgotten_text),
    back,
) { number, code ->
    if (forgetPin(number, code)) form.done(R.string.pin_wait_started)
    else {
        form.sentTo = null
        form.problem = Problem.Text(R.string.problem_not_own_number)
    }
}
