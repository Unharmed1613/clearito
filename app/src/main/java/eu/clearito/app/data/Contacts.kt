package eu.clearito.app.data

import eu.clearito.app.R
import java.text.Collator
import uniffi.clearito_ffi.Contact
import uniffi.clearito_ffi.ContactState

/** Null as long as nobody has told the name. */
fun shownName(contact: Contact): String? = contact.ownName ?: contact.name

fun statusText(contact: Contact): Int = when {
    contact.state == ContactState.BLOCKED -> R.string.contact_blocked
    contact.keyMismatch -> R.string.contact_mismatch
    contact.gone -> R.string.contact_gone
    contact.state == ContactState.INCOMING -> R.string.contact_incoming
    contact.state == ContactState.REQUESTED -> R.string.contact_requested
    contact.verified -> R.string.contact_checked
    contact.newPhone -> R.string.contact_new_phone
    else -> R.string.contact_unchecked
}

fun openRequests(contacts: List<Contact>) = contacts.filter { it.state == ContactState.INCOMING }

fun blockedContacts(contacts: List<Contact>) = byName(contacts.filter { it.state == ContactState.BLOCKED })

fun shownContacts(contacts: List<Contact>) =
    byName(contacts.filter { it.state == ContactState.REQUESTED || it.state == ContactState.ACCEPTED })

private fun byName(contacts: List<Contact>) =
    contacts.sortedWith(compareBy(nullsLast(Collator.getInstance()::compare), ::shownName))

/** Once, as soon as there is something to lose. */
fun suggestPin(state: AppState): Boolean = !state.pinSuggested && state.status?.pin == false &&
    state.contacts.any { it.state == ContactState.ACCEPTED }
