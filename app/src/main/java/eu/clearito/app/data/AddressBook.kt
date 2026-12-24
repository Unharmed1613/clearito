package eu.clearito.app.data

import android.content.ContentResolver
import android.provider.ContactsContract.CommonDataKinds.Phone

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

fun blocks(numbers: Collection<String>): List<List<String>> = numbers.chunked(BLOCK)
