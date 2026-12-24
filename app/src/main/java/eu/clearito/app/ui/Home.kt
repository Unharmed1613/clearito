package eu.clearito.app.ui

import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.clearito.app.R
import eu.clearito.app.data.Account
import eu.clearito.app.data.AppState
import eu.clearito.app.data.Step
import eu.clearito.app.data.Storage
import eu.clearito.app.data.linkToAsk
import eu.clearito.app.data.nextStep
import eu.clearito.app.data.openRequests
import eu.clearito.app.data.shownContacts
import eu.clearito.app.data.suggestPin
import eu.clearito.app.data.takeover
import eu.clearito.app.ui.theme.LocalClearColors

@Composable
fun App(form: Form) {
    val state by form.account.state.collectAsStateWithLifecycle()
    val step = nextStep(state)
    val context = LocalContext.current
    Column(Modifier.fillMaxSize().background(LocalClearColors.current.page).safeDrawingPadding()) {
        if (state.clockWrong) {
            Banner(stringResource(R.string.clock_wrong), stringResource(R.string.clock_settings)) {
                context.startActivity(Intent(Settings.ACTION_DATE_SETTINGS))
            }
        }
        LaunchedEffect(step) { form.enter(step) }
        key(step) {
            when (step) {
                Step.STORAGE -> BrokenStorage(form, state)
                Step.LOADING -> Unit
                Step.WELCOME -> Welcome(form)
                Step.NUMBER -> SetupNumber(form)
                Step.EXISTING -> state.confirmed?.existing?.let { ExistingAccount(form, it) }
                Step.CONNECTING -> Connecting(form, state)
                Step.NAME -> AskName(form)
                Step.FINDABLE -> AskFindable(form)
                Step.ADDRESS_BOOK -> AskAddressBook(form, state)
                Step.NOTIFICATIONS -> AskNotifications(form)
                Step.HOME -> Home(form, state)
                Step.REPLACED -> Replaced(form)
                Step.DELETED -> Deleted(form)
                Step.UNKNOWN -> Unknown(form)
            }
        }
    }
}

@Composable
private fun Home(form: Form, state: AppState) {
    val place = form.place
    BackHandler(place != null) { form.go(place?.parent) }
    key(place, form.contact) {
        when (place) {
            null -> Chats(form, state)
            Place.REQUESTS, Place.REQUEST, Place.CONTACT, Place.RENAME, Place.CHECK -> Contacts(form, state, place)
            Place.ADD -> AddContact(form, state) { form.go(null) }
            Place.SCAN -> Scanner(form) { form.go(place.parent) }
            Place.ADDRESS_BOOK -> AddressBook(form, state, { form.go(place.parent) })
            else -> Settings(form, state, place)
        }
    }

    val wait = takeover(state)
    if (wait == null || form.seenWait == wait || place == Place.STOP) {
        val link = linkToAsk(form.link, state)
        if (link != null) AskLink(form, link) else if (place == null && suggestPin(state)) SuggestPin(form)
        return
    }
    AlertDialog(
        onDismissRequest = { form.seenWait = wait },
        title = { Text(stringResource(R.string.takeover_title)) },
        text = { Text(takeoverText(wait)) },
        confirmButton = {
            TextButton({
                form.seenWait = wait
                form.go(Place.STOP)
            }) { Text(stringResource(R.string.takeover_stop)) }
        },
        dismissButton = { TextButton({ form.seenWait = wait }) { Text(stringResource(R.string.not_now)) } },
    )
}

@Composable
private fun SuggestPin(form: Form) {
    val later = { form.run { pinSuggested() } }
    AlertDialog(
        onDismissRequest = later,
        title = { Text(stringResource(R.string.suggest_pin_title)) },
        text = { Text(stringResource(R.string.suggest_pin_text)) },
        confirmButton = {
            TextButton({
                form.run {
                    pinSuggested()
                    form.go(Place.PIN)
                }
            }) { Text(stringResource(R.string.pin_set)) }
        },
        dismissButton = { TextButton(later) { Text(stringResource(R.string.later)) } },
    )
}

@Composable
private fun takeoverText(wait: Long) =
    stringResource(R.string.takeover_text, LocalContext.current.formatTime(wait))

@Composable
private fun Chats(form: Form, state: AppState) {
    val colors = LocalClearColors.current
    val title = stringResource(R.string.app_name)
    Column(Modifier.fillMaxSize().semantics { paneTitle = title }) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 24.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                colors.heading,
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.SemiBold,
            )
            IconButton({ form.go(Place.ADD) }) {
                Icon(painterResource(R.drawable.ic_add), stringResource(R.string.add_contact), tint = colors.heading)
            }
            IconButton({ form.go(Place.SETTINGS) }) {
                Icon(painterResource(R.drawable.ic_more), stringResource(R.string.settings), tint = colors.heading)
            }
        }
        val takeover = takeover(state)
        val wait = state.status?.waitUntil
        if (takeover != null) {
            Banner(takeoverText(takeover), stringResource(R.string.takeover_stop)) { form.go(Place.STOP) }
        } else if (wait != null) {
            val time = LocalContext.current.formatTime(wait)
            Banner(stringResource(R.string.own_wait, time), stringResource(R.string.own_wait_end)) { form.go(Place.STOP) }
        }
        form.problem?.let { Column(Modifier.padding(24.dp, 8.dp)) { ProblemText(it) } }
        val requests = openRequests(state.contacts)
        if (requests.isNotEmpty()) {
            val count = requests.size
            Entry(pluralStringResource(R.plurals.requests, count, count), null, { form.showRequests(requests) }, 24.dp, LocalClearColors.current.tint)
        }
        val contacts = shownContacts(state.contacts)
        if (contacts.isEmpty()) {
            Column(Modifier.fillMaxSize().padding(24.dp), Arrangement.Center, Alignment.CenterHorizontally) {
                Body(stringResource(R.string.no_contacts))
                SideButton(stringResource(R.string.add_contact)) { form.go(Place.ADD) }
            }
        } else {
            LazyColumn(Modifier.fillMaxSize()) {
                items(contacts, { it.account }) { ContactEntry(it) { form.open(Place.CONTACT, it.account) } }
            }
        }
    }
}

@Composable
private fun Replaced(form: Form) = Ended(
    form,
    stringResource(R.string.replaced_title),
    stringResource(R.string.replaced_text),
    stringResource(R.string.replaced_again),
)

@Composable
private fun Deleted(form: Form) = Ended(
    form,
    stringResource(R.string.deleted_title),
    stringResource(R.string.deleted_text),
    stringResource(R.string.deleted_again),
)

@Composable
private fun BrokenStorage(form: Form, state: AppState) {
    val title = stringResource(R.string.storage_title)
    if (state.storage == Storage.UNREADABLE) {
        Ended(form, title, stringResource(R.string.storage_unreadable), stringResource(R.string.deleted_again))
        return
    }
    Page(title, buttons = { MainButton(stringResource(R.string.try_again), !form.busy) { form.run { poll() } } }) {
        Body(stringResource(R.string.problem_storage))
    }
}

/** The account cannot be used on this phone any more. Going on means to begin with an empty app. */
@Composable
private fun Ended(form: Form, title: String, text: String, again: String) {
    var ask by remember { mutableStateOf(false) }
    Page(title, buttons = { MainButton(again, !form.busy) { ask = true } }) {
        Body(text)
        ProblemText(form.problem)
    }
    if (ask) {
        Question(
            stringResource(R.string.start_over_question),
            stringResource(R.string.start_over_text),
            stringResource(R.string.start_over_yes),
            { ask = false },
        ) {
            ask = false
            form.run { startOver() }
        }
    }
}

@Composable
private fun Unknown(form: Form) {
    ConfirmNumber(
        form,
        stringResource(R.string.unknown_title),
        stringResource(R.string.unknown_text),
        onCode = Account::confirmAgain,
    )
}
