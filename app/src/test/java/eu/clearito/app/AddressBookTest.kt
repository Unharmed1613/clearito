package eu.clearito.app

import eu.clearito.app.data.BookEntry
import eu.clearito.app.data.blocks
import eu.clearito.app.data.numbersToMatch
import org.junit.Assert.assertEquals
import org.junit.Test

class AddressBookTest {
    /** The real one is part of the core and has its own tests. */
    private fun german(input: String): String? {
        val digits = input.filter { it.isDigit() || it == '+' }
        return when {
            digits.startsWith("+49") -> digits
            digits.startsWith("0") -> "+49" + digits.drop(1)
            else -> null
        }
    }

    @Test
    fun `numbers are unique and german`() {
        val entries = listOf(
            BookEntry("Ada", "0171 3920001"),
            BookEntry("Ada at work", "+49 171 3920001"),
            BookEntry("Ben", "+49 171 3920002"),
            BookEntry("Austria", "+43 660 0000000"),
        )
        val expected = mapOf("+491713920001" to "Ada", "+491713920002" to "Ben")
        assertEquals(expected, numbersToMatch(entries, testOnly = false, ::german))
    }

    @Test
    fun `blocks of 3000`() {
        val sizes = { count: Int -> blocks(List(count) { "$it" }).map { it.size } }
        assertEquals(emptyList<Int>(), sizes(0))
        assertEquals(listOf(3000), sizes(3000))
        assertEquals(listOf(3000, 3000, 1), sizes(6001))
    }

    @Test
    fun `debug sends only test numbers`() {
        val numbers = listOf("0171 3920000", "0171 3920099", "0171 3920100", "0171 3919999", "0151 3920001", "0171 39200011", "0171 392000")
        val sent = numbersToMatch(numbers.map { BookEntry("x", it) }, testOnly = true, ::german).keys
        assertEquals(setOf("+491713920000", "+491713920099"), sent)
        // Every build that exists so far.
        assertEquals(true, BuildConfig.TEST_NUMBERS_ONLY)
    }
}
