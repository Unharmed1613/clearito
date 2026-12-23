package eu.clearito.app.ui

import android.os.SystemClock
import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import eu.clearito.app.R
import eu.clearito.app.data.Account
import eu.clearito.app.data.digits
import kotlinx.coroutines.delay

/** Asks for the number and then for the code that was sent there. */
@Composable
fun ConfirmNumber(
    form: Form,
    title: String,
    text: String,
    onBack: (() -> Unit)? = null,
    onCode: suspend Account.(number: String, code: String) -> Unit,
) {
    val sentTo = form.sentTo
    if (sentTo == null) {
        val next = form::requestCode
        Page(title, onBack, { MainButton(stringResource(R.string.next), !form.busy && form.number.isNotBlank(), next) }) {
            Body(text)
            Field(
                form.number,
                { form.number = it.take(30) },
                stringResource(R.string.number),
                KeyboardType.Phone,
                Modifier.semantics { contentType = ContentType.PhoneNumber },
                onDone = next,
            )
            ProblemText(form.problem)
        }
        return
    }

    val back = {
        form.sentTo = null
        form.problem = null
    }
    BackHandler(onBack = back)
    val next = { if (form.code.length == 6) form.run { onCode(sentTo, form.code) } }
    Page(
        stringResource(R.string.code_title),
        back,
        {
            MainButton(stringResource(R.string.next), !form.busy && form.code.length == 6, next)
            val seconds = secondsUntil(form.resendAt)
            if (seconds > 0) {
                SideButton(stringResource(R.string.code_again_in, DateUtils.formatElapsedTime(seconds)), false) {}
            } else {
                SideButton(stringResource(R.string.code_again), !form.busy, form::requestCode)
            }
        },
    ) {
        Body(stringResource(R.string.code_text, form.number))
        Field(
            form.code,
            { form.code = digits(it, 6) },
            stringResource(R.string.code),
            KeyboardType.NumberPassword,
            Modifier.semantics { contentType = ContentType.SmsOtpCode },
            onDone = next,
        )
        ProblemText(form.problem)
    }
}

/** Counts down to a time measured since the phone was started. */
@Composable
private fun secondsUntil(time: Long): Long {
    var now by remember(time) { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(time) {
        while (now < time) {
            delay(500)
            now = SystemClock.elapsedRealtime()
        }
    }
    return ((time - now + 999) / 1000).coerceAtLeast(0)
}
