package eu.clearito.app

import eu.clearito.app.data.AppState
import eu.clearito.app.data.Confirmed
import eu.clearito.app.data.Existing
import eu.clearito.app.data.OWN_WAIT_REQUESTED
import eu.clearito.app.data.PinState
import eu.clearito.app.data.Status
import eu.clearito.app.data.Step
import eu.clearito.app.data.Storage
import eu.clearito.app.data.clockIsWrong
import eu.clearito.app.data.digits
import eu.clearito.app.data.nextStep
import eu.clearito.app.data.ownWaitAfter
import eu.clearito.app.data.pinCanBeSaved
import eu.clearito.app.data.reminderTimes
import eu.clearito.app.data.takeover
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.clearito_ffi.AccountState

class StepsTest {
    private val none = AppState(account = AccountState.NONE)
    private val existing = Confirmed("ticket", Existing("00", PinState.NONE, null, false))

    @Test
    fun `setup without an account`() {
        assertEquals(Step.LOADING, nextStep(AppState()))
        assertEquals(Step.WELCOME, nextStep(none))
        assertEquals(Step.NUMBER, nextStep(none.copy(termsAccepted = true)))
        assertEquals(Step.EXISTING, nextStep(none.copy(termsAccepted = true, confirmed = existing)))
    }

    @Test
    fun `unfinished account asks the server first`() {
        val pending = AppState(account = AccountState.PENDING, termsAccepted = true, pendingUncertain = true)
        assertEquals(Step.CONNECTING, nextStep(pending))
        assertEquals(Step.CONNECTING, nextStep(pending.copy(confirmed = existing)))
        // The server said that the registration never arrived.
        assertEquals(Step.NUMBER, nextStep(pending.copy(pendingUncertain = false)))
        assertEquals(Step.EXISTING, nextStep(pending.copy(pendingUncertain = false, confirmed = existing)))
    }

    @Test
    fun `finished account goes on where it stopped`() {
        val active = AppState(account = AccountState.ACTIVE, termsAccepted = true)
        assertEquals(Step.NAME, nextStep(active))
        val named = active.copy(name = "Ada")
        assertEquals(Step.FINDABLE, nextStep(named))
    }

    @Test
    fun `steps with address book`() {
        val findable = AppState(account = AccountState.ACTIVE, termsAccepted = true, name = "Ada", findableAnswered = true)
        assertEquals(Step.ADDRESS_BOOK, nextStep(findable))
        assertEquals(Step.NOTIFICATIONS, nextStep(findable.copy(addressBookAsked = true)))
        // Somebody who has set up the app before this step existed sees only this one.
        assertEquals(Step.ADDRESS_BOOK, nextStep(findable.copy(notificationsAsked = true)))
        assertEquals(Step.HOME, nextStep(findable.copy(addressBookAsked = true, notificationsAsked = true)))
    }

    @Test
    fun `lost accounts have their own screens`() {
        val state = AppState(termsAccepted = true, name = "Ada", findableAnswered = true, notificationsAsked = true)
        assertEquals(Step.REPLACED, nextStep(state.copy(account = AccountState.REPLACED)))
        assertEquals(Step.DELETED, nextStep(state.copy(account = AccountState.DELETED)))
        assertEquals(Step.UNKNOWN, nextStep(state.copy(account = AccountState.UNKNOWN)))
    }

    @Test
    fun `clock may be half an hour off`() {
        val now = 1_800_000_000L
        for (minutes in listOf(-29, 0, 29)) assertFalse(clockIsWrong(now + minutes * 60, now))
        for (minutes in listOf(-31, 31, 60 * 24 * 365)) assertTrue(clockIsWrong(now + minutes * 60, now))
    }

    @Test
    fun `reminds four weeks and one week before`() {
        val berlin = ZoneId.of("Europe/Berlin")
        // Opened on 2027-01-15, so the account is deleted on 2027-05-01.
        val deletion = Instant.parse("2027-05-01T00:00:00Z").epochSecond
        val at = { text: String -> LocalDateTime.parse(text).atZone(berlin).toEpochSecond() }
        assertEquals(listOf(at("2027-04-03T10:00"), at("2027-04-24T10:00")), reminderTimes(deletion, berlin))
    }

    @Test
    fun `pin has six to twelve digits and is repeated`() {
        for (good in listOf("123456", "123456789012")) assertTrue(pinCanBeSaved(good, good))
        for (bad in listOf("", "12345", "1234567890123", "12345a", "١٢٣٤٥٦")) assertFalse(bad, pinCanBeSaved(bad, bad))
        assertFalse(pinCanBeSaved("123456", "123457"))
        assertFalse(pinCanBeSaved("123456", ""))
    }

    @Test
    fun `digits of every script are accepted`() {
        assertEquals("123456", digits("123 456", 6))
        assertEquals("123456", digits("١٢٣٤٥٦", 6))
        assertEquals("123456", digits("Code: 1234567", 6))
        assertEquals("", digits("abc", 6))
    }

    @Test
    fun `a database that does not open comes first`() {
        for (storage in listOf(Storage.BUSY, Storage.UNREADABLE)) {
            assertEquals(Step.STORAGE, nextStep(AppState(storage = storage)))
        }
    }

    private fun waiting(until: Long?, own: Long?) =
        AppState(ownWait = own, status = Status(false, true, false, until, false, 30))

    @Test
    fun `only a waiting period of others is a takeover`() {
        assertEquals(null, takeover(AppState()))
        assertEquals(null, takeover(waiting(null, null)))
        assertEquals(100L, takeover(waiting(100, null)))
        assertEquals(null, takeover(waiting(100, 100)))
        // The own one is over, and then somebody else has started another.
        assertEquals(200L, takeover(waiting(200, 100)))
    }

    @Test
    fun `the own waiting period is recognized although its answer got lost`() {
        assertEquals(100L, ownWaitAfter(OWN_WAIT_REQUESTED, 100))
        // The request never arrived. Whatever starts later belongs to somebody else.
        assertEquals(null, ownWaitAfter(OWN_WAIT_REQUESTED, null))
        assertEquals(100L, ownWaitAfter(100, 100))
        assertEquals(null, ownWaitAfter(100, null))
        assertEquals(null, ownWaitAfter(100, 200))
        assertEquals(null, ownWaitAfter(null, 100))
    }
}
