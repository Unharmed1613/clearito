package eu.clearito.app.ui

import android.Manifest.permission.POST_NOTIFICATIONS
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat.checkSelfPermission
import eu.clearito.app.R
import eu.clearito.app.data.Account
import eu.clearito.app.data.AppState
import eu.clearito.app.data.Existing
import eu.clearito.app.data.PinState
import uniffi.clearito_ffi.NameException
import uniffi.clearito_ffi.cleanName
import uniffi.clearito_ffi.isReserved

@Composable
fun Welcome(form: Form) {
    var accepted by rememberSaveable { mutableStateOf(false) }
    Page(
        stringResource(R.string.welcome_title),
        buttons = { MainButton(stringResource(R.string.next), accepted && !form.busy) { form.run { acceptTerms() } } },
    ) {
        Body(stringResource(R.string.welcome_beta))
        Body(stringResource(R.string.welcome_test))
        Body(stringResource(R.string.welcome_rules))
        Check(accepted, stringResource(R.string.welcome_accept)) { accepted = it }
    }
}

@Composable
fun SetupNumber(form: Form) = ConfirmNumber(
    form,
    stringResource(R.string.number_title),
    stringResource(R.string.number_text),
    onCode = Account::confirmForSetup,
)

/** A registration was sent, and nobody knows yet whether it arrived. */
@Composable
fun Connecting(form: Form, state: AppState) {
    Page(
        stringResource(R.string.connecting_title),
        buttons = {
            if (state.offline) MainButton(stringResource(R.string.try_again), !form.busy) { form.run { poll() } }
        },
    ) {
        if (state.offline) ProblemText(Problem.Offline)
    }
}

/** The number already has an account: get it back or start again. */
@Composable
fun ExistingAccount(form: Form, existing: Existing) {
    var replace by rememberSaveable { mutableStateOf<Boolean?>(null) }
    var question by remember { mutableStateOf<Question?>(null) }
    val context = LocalContext.current
    val needsPin = existing.pin != PinState.NONE && !existing.waitOver
    val pin = form.pin.takeIf { needsPin }
    val possible = !needsPin || (existing.pin == PinState.REQUIRED && form.pin.length >= 6)

    val next = {
        when (replace) {
            true -> question = Question.REPLACE
            false -> form.run { recover(pin) }
            null -> Unit
        }
    }
    Page(
        stringResource(R.string.existing_title),
        buttons = {
            MainButton(stringResource(R.string.next), !form.busy && replace != null && possible, next)
            if (needsPin && existing.waitUntil == null) {
                SideButton(stringResource(R.string.pin_forgotten), !form.busy) { question = Question.WAIT }
            }
            SideButton(stringResource(R.string.other_number), !form.busy) {
                form.run { forgetNumber() }
                form.clear()
            }
        },
    ) {
        Column(Modifier.selectableGroup(), Arrangement.spacedBy(8.dp)) {
            Choice(replace == false, stringResource(R.string.recover), stringResource(R.string.recover_text)) {
                replace = false
            }
            Choice(replace == true, stringResource(R.string.replace), stringResource(R.string.replace_text)) {
                replace = true
            }
        }
        when {
            existing.waitOver -> Body(stringResource(R.string.wait_over))
            existing.pin == PinState.REQUIRED -> {
                Body(stringResource(R.string.existing_pin_text))
                PinField(form.pin, { form.pin = it }, stringResource(R.string.pin))
            }
            existing.pin == PinState.LOCKED && form.problem == null -> Body(stringResource(R.string.problem_pin_locked))
        }
        if (needsPin && existing.waitUntil != null) {
            Body(stringResource(R.string.wait_running, context.formatTime(existing.waitUntil)))
        }
        ProblemText(form.problem)
    }

    when (question) {
        Question.REPLACE -> Question(
            stringResource(R.string.replace_question),
            stringResource(R.string.replace_question_text),
            stringResource(R.string.replace_yes),
            { question = null },
        ) {
            question = null
            form.run { replace(pin) }
        }
        Question.WAIT -> Question(
            stringResource(R.string.wait_question),
            stringResource(R.string.wait_question_text),
            stringResource(R.string.wait_yes),
            { question = null },
        ) {
            question = null
            form.run { startWait() }
        }
        null -> Unit
    }
}

private enum class Question { REPLACE, WAIT }

@Composable
fun AskName(form: Form) {
    val save = { form.saveName {} }
    Page(
        stringResource(R.string.name_title),
        buttons = { MainButton(stringResource(R.string.next), !form.busy && form.name.isNotBlank(), save) },
    ) {
        Body(stringResource(R.string.name_text))
        NameField(form, save)
        ProblemText(form.problem)
    }
}

@Composable
fun NameField(form: Form, onDone: () -> Unit) =
    Field(form.name, { form.name = it.take(200) }, stringResource(R.string.name), KeyboardType.Text, onDone = onDone)

/** Checks the name here, because the core does not say what is wrong with it. */
fun Form.saveName(done: () -> Unit) {
    val clean = try {
        cleanName(name)
    } catch (_: NameException.TooLong) {
        problem = Problem.Text(R.string.problem_name_long)
        return
    } catch (_: NameException) {
        problem = Problem.Text(R.string.problem_name_empty)
        return
    }
    if (isReserved(clean)) {
        problem = Problem.Text(R.string.problem_name_reserved)
        return
    }
    run {
        setName(clean)
        done()
    }
}

@Composable
fun AskFindable(form: Form) {
    var findable by rememberSaveable { mutableStateOf<Boolean?>(null) }
    Page(
        stringResource(R.string.findable_title),
        buttons = {
            MainButton(stringResource(R.string.next), !form.busy && findable != null) {
                findable?.let { form.run { setFindable(it) } }
            }
        },
    ) {
        FindableChoices(findable) { findable = it }
        ProblemText(form.problem)
    }
}

@Composable
fun FindableChoices(findable: Boolean?, onChange: (Boolean) -> Unit) {
    Column(Modifier.selectableGroup(), Arrangement.spacedBy(8.dp)) {
        Choice(findable == true, stringResource(R.string.findable_yes), stringResource(R.string.findable_yes_text)) {
            onChange(true)
        }
        Choice(findable == false, stringResource(R.string.findable_no), stringResource(R.string.findable_no_text)) {
            onChange(false)
        }
    }
}

@Composable
fun AskNotifications(form: Form) {
    val done = { form.run { notificationsAsked() } }
    val context = LocalContext.current
    val needed = Build.VERSION.SDK_INT >= 33 && checkSelfPermission(context, POST_NOTIFICATIONS) != PERMISSION_GRANTED
    if (!needed) {
        // Not while the last step is still being saved.
        LaunchedEffect(form.busy) { done() }
        return
    }
    // Refusing is fine too.
    val launcher = rememberLauncherForActivityResult(RequestPermission()) { done() }
    Page(
        stringResource(R.string.notifications_title),
        buttons = {
            MainButton(stringResource(R.string.notifications_allow), !form.busy) { launcher.launch(POST_NOTIFICATIONS) }
            SideButton(stringResource(R.string.not_now), !form.busy, done)
        },
    ) {
        Body(stringResource(R.string.notifications_text))
    }
}
