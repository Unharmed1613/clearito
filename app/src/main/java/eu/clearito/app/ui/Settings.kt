package eu.clearito.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import eu.clearito.app.BuildConfig
import eu.clearito.app.R
import eu.clearito.app.data.AppState
import eu.clearito.app.ui.theme.LocalClearColors
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun Settings(form: Form, state: AppState, place: Place) {
    val back = { form.go(place.parent) }
    when (place) {
        Place.SETTINGS -> Overview(form, state, back)
        Place.NAME -> ChangeName(form, state, back)
        Place.FINDABLE -> ChangeFindable(form, state, back)
        Place.NUMBER -> ChangeNumber(form, state, back)
        Place.STOP -> StopTakeover(form, state, back)
        Place.PIN -> ChangePin(form, state, back)
        Place.PIN_FORGOTTEN -> ForgottenPin(form, back)
        Place.DELETE -> DeleteAccount(form, back)
        Place.INFO -> Info(form, back)
        Place.LICENSES -> Licenses(back)
    }
}

@Composable
private fun Overview(form: Form, state: AppState, back: () -> Unit) {
    val offline = stringResource(R.string.not_loaded)
    val status = state.status
    Page(stringResource(R.string.settings), back) {
        Column {
            val name = state.name.orEmpty()
            Entry(name, stringResource(R.string.name), { form.go(Place.NAME) }) {
                if (state.id != null && name.isNotEmpty()) Avatar(state.id, name, 48.dp)
            }
            val findable = when (status?.findable) {
                null -> offline
                true -> stringResource(R.string.findable_on)
                false -> stringResource(R.string.findable_off)
            }
            Entry(stringResource(R.string.findable), findable, { form.go(Place.FINDABLE) })
            Entry(stringResource(R.string.change_number), null, { form.go(Place.NUMBER) })
            val pin = when (status?.pin) {
                null -> offline
                true -> stringResource(R.string.pin_on)
                false -> stringResource(R.string.pin_off)
            }
            Entry(stringResource(R.string.pin), pin, { form.go(Place.PIN) })
            Entry(stringResource(R.string.info), null, { form.go(Place.INFO) })
            Entry(stringResource(R.string.delete_account), null, { form.go(Place.DELETE) })
        }
    }
}

@Composable
private fun Entry(title: String, value: String?, onClick: () -> Unit, start: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 64.dp).padding(vertical = 10.dp),
        Arrangement.spacedBy(16.dp),
        Alignment.CenterVertically,
    ) {
        start()
        Column {
            Text(title, color = LocalClearColors.current.heading, style = MaterialTheme.typography.titleMedium)
            if (value != null) Body(value)
        }
    }
}

@Composable
private fun ChangeName(form: Form, state: AppState, back: () -> Unit) {
    LaunchedEffect(Unit) { form.name = state.name.orEmpty() }
    val save = { form.saveName { form.done(R.string.saved) } }
    Page(
        stringResource(R.string.name),
        back,
        { MainButton(stringResource(R.string.save), !form.busy && form.name.isNotBlank(), save) },
    ) {
        Body(stringResource(R.string.name_text))
        NameField(form, save)
        ProblemText(form.problem)
    }
}

@Composable
private fun ChangeFindable(form: Form, state: AppState, back: () -> Unit) {
    var chosen by remember { mutableStateOf<Boolean?>(null) }
    val findable = chosen ?: state.status?.findable
    Page(
        stringResource(R.string.findable_title),
        back,
        {
            MainButton(stringResource(R.string.save), !form.busy && findable != null) {
                form.run {
                    setFindable(checkNotNull(findable))
                    form.done(R.string.saved)
                }
            }
        },
    ) {
        FindableChoices(findable) { chosen = it }
        ProblemText(form.problem)
    }
}

@Composable
private fun DeleteAccount(form: Form, back: () -> Unit) {
    var ask by remember { mutableStateOf(false) }
    Page(
        stringResource(R.string.delete_account),
        back,
        { MainButton(stringResource(R.string.delete_account), !form.busy) { ask = true } },
    ) {
        Body(stringResource(R.string.delete_text))
        Body(stringResource(R.string.delete_text_others))
        ProblemText(form.problem)
    }
    if (ask) {
        Question(
            stringResource(R.string.delete_question),
            stringResource(R.string.delete_text),
            stringResource(R.string.delete_yes),
            { ask = false },
        ) {
            ask = false
            form.run {
                try {
                    delete()
                    form.go(null)
                } catch (_: IOException) {
                    form.problem = Problem.Text(R.string.problem_delete_offline)
                }
            }
        }
    }
}

@Composable
private fun Info(form: Form, back: () -> Unit) {
    Page(stringResource(R.string.info), back) {
        Body(stringResource(R.string.version, BuildConfig.VERSION_NAME))
        Body(stringResource(R.string.welcome_beta))
        Body(stringResource(R.string.welcome_test))
        Entry(stringResource(R.string.licenses), null, { form.go(Place.LICENSES) })
    }
}

@Composable
private fun Licenses(back: () -> Unit) {
    val assets = LocalContext.current.assets
    val lines by produceState(emptyList<String>()) {
        value = withContext(Dispatchers.IO) { assets.open("licenses.txt").bufferedReader().readLines() }
    }
    Page(stringResource(R.string.licenses), back) {
        Body(stringResource(R.string.licenses_text))
        for (line in lines) {
            Text(line, color = LocalClearColors.current.body, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
