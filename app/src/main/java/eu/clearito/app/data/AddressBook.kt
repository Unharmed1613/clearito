package eu.clearito.app.data

import android.content.ContentResolver
import android.provider.ContactsContract.CommonDataKinds.Phone
import java.io.IOException

class BookEntry(val name: String, val number: String)

/** Somebody from the address book who can be found. Only kept in memory. */
class Match(val account: String, val name: String)

/** As many as the server compares at once. */
private const val BLOCK = 3000

/** Those that nobody has, for trying things out. */
private val TEST_NUMBER = Regex("""\+4917139200\d\d""")

/** Needs the permission to read contacts. Reads nothing but names and numbers. */
fun readAddressBook(resolver: ContentResolver): List<BookEntry> {
    val columns = arrayOf(Phone.DISPLAY_NAME, Phone.NUMBER)
    val cursor = resolver.query(Phone.CONTENT_URI, columns, null, null, null) ?: return emptyList()
    return cursor.use {
        buildList {
            while (it.moveToNext()) {
                val number = it.getString(1) ?: continue
                add(BookEntry(it.getString(0) ?: number, number))
            }
        }
    }
}

/** The names by number. [normalize] returns null for a number that cannot have an account. */
fun numbersToMatch(
    entries: List<BookEntry>,
    testOnly: Boolean,
    normalize: (String) -> String?,
): Map<String, String> = buildMap {
    for (entry in entries) {
        val number = normalize(entry.number) ?: continue
        if (!testOnly || TEST_NUMBER.matches(number)) putIfAbsent(number, entry.name)
    }
}

/**
 * What came of comparing [compared] of [total] numbers. The next time begins at [next], which is 0
 * if the end was reached.
 */
class Comparison<T>(val found: List<T>, val compared: Int, val total: Int, val next: Int)

/** Asks for blocks of [numbers] from [start] on. If it is too much for a day, the result is what was found so far. */
inline fun <T> compare(numbers: List<String>, start: Int, ask: (List<String>) -> List<T>): Comparison<T> {
    val first = if (start < numbers.size) start else 0
    val found = mutableListOf<T>()
    var next = first
    for (block in blocks(numbers.drop(first))) {
        try {
            found += ask(block)
        } catch (e: Exception) {
            val expected = e is IOException || (e as? ApiException)?.code == "too_many_numbers"
            if (next == first || !expected) throw e
            return Comparison(found, next - first, numbers.size, next)
        }
        next += block.size
    }
    return Comparison(found, next - first, numbers.size, 0)
}

fun blocks(numbers: Collection<String>): List<List<String>> = numbers.chunked(BLOCK)
