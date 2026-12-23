package eu.clearito.app.ui

import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import eu.clearito.app.R
import eu.clearito.app.data.Step
import eu.clearito.app.data.nextStep
import eu.clearito.app.ui.theme.LocalClearColors

@Composable
fun App(form: Form = viewModel()) {
    val state by form.account.state.collectAsStateWithLifecycle()
    val step = nextStep(state)
    val context = LocalContext.current
    Column(Modifier.fillMaxSize().background(LocalClearColors.current.page).safeDrawingPadding()) {
        if (state.clockWrong) {
            Banner(stringResource(R.string.clock_wrong), stringResource(R.string.clock_settings)) {
                context.startActivity(Intent(Settings.ACTION_DATE_SETTINGS))
            }
        }
        key(step) {
            when (step) {
                Step.LOADING -> Unit
                Step.WELCOME -> Welcome(form)
                Step.NUMBER -> SetupNumber(form)
                Step.EXISTING -> state.confirmed?.existing?.let { ExistingAccount(form, it) }
                Step.CONNECTING -> Connecting(form, state)
                Step.NAME -> {
                    // The number, the code and the PIN are not needed any more.
                    LaunchedEffect(Unit) { form.clear() }
                    AskName(form)
                }
                Step.FINDABLE -> AskFindable(form)
                Step.NOTIFICATIONS -> AskNotifications(form)
                Step.HOME, Step.REPLACED, Step.DELETED, Step.UNKNOWN -> Chats()
            }
        }
    }
}

@Composable
fun Chats() {
    val colors = LocalClearColors.current
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 24.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(R.string.app_name),
                Modifier.weight(1f).semantics { heading() },
                colors.heading,
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Box(Modifier.fillMaxSize().padding(24.dp), Alignment.Center) { Body(stringResource(R.string.no_chats)) }
    }
}
