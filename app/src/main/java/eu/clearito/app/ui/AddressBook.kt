package eu.clearito.app.ui

import android.Manifest.permission.READ_CONTACTS
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import eu.clearito.app.R
import eu.clearito.app.data.AppState
import eu.clearito.app.data.Match
import eu.clearito.app.data.statusText

/** The step during setup. */
@Composable
fun AskAddressBook(form: Form, state: AppState) {
    val done = { form.run { addressBookAsked() } }
    AddressBook(form, state, null) {
        if (form.comparison == null) SideButton(stringResource(R.string.skip), !form.busy, done)
        else MainButton(stringResource(R.string.next), !form.busy, done)
    }
}

/** Compares the numbers in the address book with the accounts that want to be found. */
@Composable
fun AddressBook(
    form: Form,
    state: AppState,
    onBack: (() -> Unit)?,
    moreButtons: @Composable ColumnScope.() -> Unit = {},
) {
    val context = LocalContext.current
    var refused by remember { mutableStateOf(false) }
    val compare = { form.run { form.comparison = findByNumber() } }
    val launcher = rememberLauncherForActivityResult(RequestPermission()) {
        refused = !it
        if (it) compare()
    }
    val comparison = form.comparison
    val matches = comparison?.found
    Page(
        stringResource(R.string.address_book_title),
        onBack,
        {
            if (matches == null) {
                MainButton(stringResource(R.string.compare), !form.busy) {
                    if (context.has(READ_CONTACTS)) compare() else launcher.launch(READ_CONTACTS)
                }
                if (refused) SideButton(stringResource(R.string.app_settings)) { context.openAppSettings() }
            }
            moreButtons()
        },
    ) {
        if (comparison != null && comparison.next > 0) {
            Body(stringResource(R.string.address_book_partly, comparison.compared, comparison.total))
        }
        when {
            matches == null -> Body(stringResource(R.string.address_book_text))
            matches.isEmpty() -> Body(stringResource(R.string.nobody_found))
            else -> Column { for (match in matches) MatchEntry(form, state, match) }
        }
        if (matches == null && refused) Body(stringResource(R.string.address_book_refused))
        ProblemText(form.problem)
    }
}

@Composable
private fun MatchEntry(form: Form, state: AppState, match: Match) {
    val known = state.contacts.find { it.account == match.account }
    val status = stringResource(if (known == null) R.string.send_request else statusText(known))
    val ask = { form.run { ask(match.account, match.name) } }
    Entry(match.name, status, ask.takeIf { known == null }) { Avatar(match.account, match.name, 48.dp) }
}
