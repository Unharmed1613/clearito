package eu.clearito.app.ui

import android.content.Intent
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import eu.clearito.app.R
import eu.clearito.app.data.AppState
import eu.clearito.app.data.StorageException
import kotlinx.coroutines.delay
import uniffi.clearito_ffi.OpenLink

@Composable
fun AddContact(form: Form, state: AppState, back: () -> Unit) {
    var askShare by remember { mutableStateOf(false) }
    var chosen by remember { mutableStateOf<OpenLink?>(null) }
    var links by remember { mutableStateOf(emptyList<OpenLink>()) }
    val context = LocalContext.current
    // Every change to the contacts can have used up the code or a link.
    LaunchedEffect(state.contacts, form.busy) {
        while (true) {
            try {
                form.showCode()
                links = form.account.openLinks()
            } catch (_: StorageException) {
                form.problem = Problem.Text(R.string.problem_storage)
            }
            delay(2000)
        }
    }
    Page(
        stringResource(R.string.add_contact),
        back,
        {
            MainButton(stringResource(R.string.scan), !form.busy) { form.go(Place.SCAN) }
            SideButton(stringResource(R.string.share_link), !form.busy) { askShare = true }
            SideButton(stringResource(R.string.match_address_book), !form.busy) { form.go(Place.ADDRESS_BOOK) }
        },
    ) {
        Body(stringResource(R.string.code_shown_text))
        form.shownCode?.let {
            QrCode(it.link, stringResource(R.string.own_code), Modifier.align(Alignment.CenterHorizontally))
        }
        ProblemText(form.problem)
        if (links.isNotEmpty()) {
            Column {
                for (link in links) {
                    val until = stringResource(R.string.open_link, context.formatTime(link.expires))
                    Entry(until, stringResource(R.string.withdraw), { chosen = link })
                }
            }
        }
    }
    if (askShare) {
        Question(
            stringResource(R.string.share_link),
            stringResource(R.string.share_link_text),
            stringResource(R.string.share),
            { askShare = false },
        ) {
            askShare = false
            form.run {
                val text = context.getString(R.string.share_message, newLink())
                val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
                context.startActivity(Intent.createChooser(send, null))
            }
        }
    }
    chosen?.let {
        Question(
            stringResource(R.string.withdraw_question),
            stringResource(R.string.withdraw_text),
            stringResource(R.string.withdraw),
            { chosen = null },
        ) {
            chosen = null
            form.run { withdraw(it.id) }
        }
    }
}
