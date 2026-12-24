package eu.clearito.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import eu.clearito.app.R
import eu.clearito.app.data.AppState
import eu.clearito.app.data.blockedContacts
import eu.clearito.app.data.openRequests
import eu.clearito.app.data.shownName
import eu.clearito.app.data.statusText
import eu.clearito.app.ui.theme.LocalClearColors
import uniffi.clearito_ffi.Contact
import uniffi.clearito_ffi.ContactState
import uniffi.clearito_ffi.NameException
import uniffi.clearito_ffi.cleanName

@Composable
fun nameOf(contact: Contact): String = shownName(contact)
    ?: stringResource(if (contact.reservedName) R.string.reserved_name else R.string.contact_no_name)

@Composable
fun ContactEntry(contact: Contact, onClick: () -> Unit) =
    Entry(nameOf(contact), stringResource(statusText(contact)), onClick, 24.dp) {
        Avatar(contact.account, nameOf(contact), 48.dp)
    }

/** With only one there is nothing to choose. */
fun Form.showRequests(requests: List<Contact>) {
    val only = requests.singleOrNull()
    if (only == null) go(Place.REQUESTS) else open(Place.REQUEST, only.account)
}

@Composable
fun Contacts(form: Form, state: AppState, place: Place) {
    val requests = openRequests(state.contacts)
    if (place == Place.REQUESTS) {
        Requests(form, requests)
        return
    }
    val contact = state.contacts.find { it.account == form.contact }
    // Where the page came from, but not to a list with nothing in it.
    val back = { form.go(place.parent.takeIf { it != Place.REQUESTS || requests.size > 1 }) }
    val missing = contact == null || (place == Place.REQUEST) != (contact.state == ContactState.INCOMING) ||
        contact.state == ContactState.BLOCKED
    if (missing) {
        // For example because they took their request back by blocking, or it was just answered.
        LaunchedEffect(Unit) { form.go(null) }
        return
    }
    when (place) {
        Place.REQUEST -> Request(form, contact, back)
        Place.RENAME -> Rename(form, contact, back)
        Place.CHECK -> CheckContact(form, back)
        else -> ContactPage(form, contact, back)
    }
}

@Composable
private fun Requests(form: Form, requests: List<Contact>) {
    Page(stringResource(R.string.requests_title), { form.go(null) }) {
        Column {
            for (contact in requests) {
                Entry(nameOf(contact), null, { form.open(Place.REQUEST, contact.account) }) {
                    Avatar(contact.account, nameOf(contact), 48.dp)
                }
            }
        }
    }
}

@Composable
private fun Request(form: Form, contact: Contact, back: () -> Unit) {
    var askBlock by remember { mutableStateOf(false) }
    val suspicious = contact.reservedName
    val accept = {
        form.run {
            accept(contact.account)
            form.open(Place.CONTACT, contact.account)
        }
    }
    val decline = {
        form.run {
            decline(contact.account)
            back()
        }
    }
    Page(
        stringResource(R.string.request_title),
        back,
        {
            val free = !form.busy
            if (suspicious) {
                MainButton(stringResource(R.string.block), free) { askBlock = true }
                SideButton(stringResource(R.string.decline), free, decline)
                SideButton(stringResource(R.string.accept), free, accept)
            } else {
                MainButton(stringResource(R.string.accept), free, accept)
                SideButton(stringResource(R.string.decline), free, decline)
                SideButton(stringResource(R.string.block), free) { askBlock = true }
            }
        },
    ) {
        Person(contact, null)
        if (suspicious) Warning(stringResource(R.string.reserved_name_warning))
        else Body(stringResource(R.string.request_name))
        Body(stringResource(R.string.request_warning))
        ProblemText(form.problem)
    }
    if (askBlock) BlockQuestion(form, contact) { askBlock = false }
}

@Composable
private fun ContactPage(form: Form, contact: Contact, back: () -> Unit) {
    var askBlock by remember { mutableStateOf(false) }
    val again = {
        form.run {
            ask(contact.account, null)
            form.done(R.string.sent_again)
        }
    }
    Page(
        nameOf(contact),
        back,
        {
            val free = !form.busy
            val requested = contact.state == ContactState.REQUESTED
            if (contact.keyMismatch) {
                MainButton(stringResource(R.string.block), free) { askBlock = true }
                if (requested) SideButton(stringResource(R.string.try_later), free, again)
            } else if (requested && contact.mayRepeat) {
                MainButton(stringResource(R.string.send_again), free, again)
            }
            if (!contact.verified && !contact.gone && !(requested && contact.keyMismatch)) {
                SideButton(stringResource(R.string.check), free) { form.go(Place.CHECK) }
            }
            SideButton(stringResource(R.string.rename), free) {
                form.go(Place.RENAME)
                form.name = contact.ownName.orEmpty()
            }
            if (!contact.keyMismatch) SideButton(stringResource(R.string.block), free) { askBlock = true }
        },
    ) {
        Person(contact, stringResource(statusText(contact)))
        val chosen = contact.name
        if (contact.ownName != null && chosen != null && chosen != contact.ownName) {
            Body(stringResource(R.string.contact_calls_themselves, chosen))
        }
        if (contact.keyMismatch) Warning(stringResource(R.string.mismatch_warning))
        ProblemText(form.problem)
    }
    if (askBlock) BlockQuestion(form, contact) { askBlock = false }
}

/** [status] replaces the name where the page already has it as its title. */
@Composable
private fun Person(contact: Contact, status: String?) {
    Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
        Avatar(contact.account, nameOf(contact), 72.dp)
        Text(
            status ?: nameOf(contact),
            color = LocalClearColors.current.heading,
            style = MaterialTheme.typography.titleLarge,
        )
    }
}

@Composable
private fun BlockQuestion(form: Form, contact: Contact, close: () -> Unit) = Question(
    stringResource(R.string.block_question),
    stringResource(R.string.block_text),
    stringResource(R.string.block),
    close,
) {
    close()
    form.run {
        block(contact.account)
        form.done(R.string.contact_was_blocked)
        form.go(null)
    }
}

@Composable
private fun Rename(form: Form, contact: Contact, back: () -> Unit) {
    val save = {
        val name = try {
            cleanName(form.name)
        } catch (_: NameException.Empty) {
            null
        } catch (_: NameException) {
            ""
        }
        if (name == "") {
            form.problem = Problem.Text(R.string.problem_name_long)
        } else {
            form.run {
                rename(contact.account, name)
                form.done(R.string.saved)
            }
        }
    }
    Page(stringResource(R.string.rename), back, { MainButton(stringResource(R.string.save), !form.busy, save) }) {
        Body(stringResource(R.string.rename_text))
        Field(form.name, { form.name = it.take(200) }, stringResource(R.string.name), KeyboardType.Text, onDone = save)
        ProblemText(form.problem)
    }
}

@Composable
private fun CheckContact(form: Form, back: () -> Unit) {
    Page(
        stringResource(R.string.check_title),
        back,
        {
            MainButton(stringResource(R.string.scan)) { form.go(Place.SCAN) }
            SideButton(stringResource(R.string.show_own_code)) { form.go(Place.ADD) }
        },
    ) { Body(stringResource(R.string.check_text)) }
}

@Composable
fun Blocked(form: Form, state: AppState, back: () -> Unit) {
    var chosen by remember { mutableStateOf<Contact?>(null) }
    val blocked = blockedContacts(state.contacts)
    Page(stringResource(R.string.blocked), back) {
        if (blocked.isEmpty()) Body(stringResource(R.string.nobody_blocked))
        Column {
            for (contact in blocked) {
                Entry(nameOf(contact), stringResource(R.string.unblock), { chosen = contact }) {
                    Avatar(contact.account, nameOf(contact), 48.dp)
                }
            }
        }
        ProblemText(form.problem)
    }
    chosen?.let {
        Question(
            stringResource(R.string.unblock_question),
            stringResource(R.string.unblock_text),
            stringResource(R.string.unblock),
            { chosen = null },
        ) {
            chosen = null
            form.run {
                unblock(it.account)
                form.done(R.string.contact_was_unblocked)
            }
        }
    }
}
