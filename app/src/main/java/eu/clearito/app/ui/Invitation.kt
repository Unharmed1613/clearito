package eu.clearito.app.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import eu.clearito.app.R
import eu.clearito.app.data.Account
import uniffi.clearito_ffi.Opened

/** Asks before anything is sent, because a link can be opened by mistake. */
@Composable
fun AskLink(form: Form, link: String) = Question(
    stringResource(R.string.link_question),
    stringResource(R.string.link_question_text),
    stringResource(R.string.connect),
    { form.link = null },
) {
    form.link = null
    form.go(null)
    form.run { connect(form, link) }
}

/** Opens an invitation, whether it was scanned or came as a link. */
suspend fun Account.connect(form: Form, invitation: String) {
    val message = when (openInvitation(invitation)) {
        Opened.OWN_ACCOUNT -> {
            form.problem = Problem.Text(R.string.problem_own_invitation)
            return
        }
        Opened.ALREADY_VERIFIED -> R.string.already_checked
        Opened.VERIFIED -> R.string.now_checked
        Opened.REQUESTED -> R.string.connecting
    }
    form.done(message)
    form.go(null)
}
