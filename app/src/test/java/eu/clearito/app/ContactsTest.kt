package eu.clearito.app

import eu.clearito.app.data.AppState
import eu.clearito.app.data.Status
import eu.clearito.app.data.openRequests
import eu.clearito.app.data.shownContacts
import eu.clearito.app.data.shownName
import eu.clearito.app.data.statusText
import eu.clearito.app.data.suggestPin
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.clearito_ffi.Contact
import uniffi.clearito_ffi.ContactState

class ContactsTest {
    private val ada = Contact(
        account = "ab",
        name = "Ada",
        reservedName = false,
        ownName = null,
        state = ContactState.ACCEPTED,
        verified = false,
        newPhone = false,
        gone = false,
        keyMismatch = false,
        mayRepeat = false,
    )

    @Test
    fun `status text for every state`() {
        assertEquals(R.string.contact_unchecked, statusText(ada))
        assertEquals(R.string.contact_checked, statusText(ada.copy(verified = true)))
        assertEquals(R.string.contact_new_phone, statusText(ada.copy(newPhone = true)))
        assertEquals(R.string.contact_requested, statusText(ada.copy(state = ContactState.REQUESTED)))
        assertEquals(R.string.contact_incoming, statusText(ada.copy(state = ContactState.INCOMING)))
        assertEquals(R.string.contact_blocked, statusText(ada.copy(state = ContactState.BLOCKED, verified = true)))
        assertEquals(R.string.contact_gone, statusText(ada.copy(gone = true, verified = true)))
        // The warning must not hide behind anything but a block.
        val warning = ada.copy(keyMismatch = true, verified = true, newPhone = true, gone = true)
        assertEquals(R.string.contact_mismatch, statusText(warning))
        assertEquals(R.string.contact_mismatch, statusText(warning.copy(state = ContactState.REQUESTED)))
    }

    @Test
    fun `the own name for a contact comes first`() {
        assertEquals("Ada", shownName(ada))
        assertEquals("Mum", shownName(ada.copy(ownName = "Mum")))
        assertEquals(null, shownName(ada.copy(name = null)))
    }

    @Test
    fun `requests and blocked people are not among the contacts`() {
        val states = ContactState.entries.map { ada.copy(account = it.name, state = it) }
        assertEquals(listOf("REQUESTED", "ACCEPTED"), shownContacts(states).map { it.account })
        assertEquals(listOf("INCOMING"), openRequests(states).map { it.account })
    }

    @Test
    fun `contacts are sorted by name without a name last`() {
        val contacts = listOf(null, "ben", "Ärzte", "Carl", "Anna").map { ada.copy(name = it) }
        assertEquals(listOf("Anna", "Ärzte", "ben", "Carl", null), shownContacts(contacts).map { it.name })
    }

    @Test
    fun `pin is suggested once`() {
        val status = Status(false, pin = false, pinLocked = false, waitUntil = null, waitOver = false, packagesLeft = 30)
        val state = AppState(status = status, contacts = listOf(ada))
        assertTrue(suggestPin(state))
        assertFalse(suggestPin(state.copy(pinSuggested = true)))
        assertFalse(suggestPin(state.copy(status = status.copy(pin = true))))
        assertFalse(suggestPin(state.copy(status = null)))
        assertFalse(suggestPin(state.copy(contacts = listOf(ada.copy(state = ContactState.REQUESTED)))))
    }
}
