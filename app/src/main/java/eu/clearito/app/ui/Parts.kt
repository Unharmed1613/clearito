package eu.clearito.app.ui

import android.content.Context
import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import eu.clearito.app.R
import eu.clearito.app.data.digits
import eu.clearito.app.ui.theme.LocalClearColors

/** A screen with its content at the top and its buttons at the bottom. Scrolls as a whole, for large fonts. */
@Composable
fun Page(
    title: String,
    onBack: (() -> Unit)? = null,
    buttons: @Composable ColumnScope.() -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = LocalClearColors.current
    // TalkBack goes to the title of a new page. Otherwise it would silently stay on the button.
    val start = remember { FocusRequester() }
    LaunchedEffect(Unit) { start.requestFocus() }
    Column(Modifier.fillMaxSize()) {
        if (onBack != null) {
            IconButton(onBack, Modifier.padding(4.dp)) {
                Icon(painterResource(R.drawable.ic_back), stringResource(R.string.back), tint = colors.heading)
            }
        }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth(), Alignment.TopCenter) {
            Column(
                Modifier
                    .verticalScroll(rememberScrollState())
                    .widthIn(max = 560.dp)
                    .heightIn(min = maxHeight)
                    .padding(horizontal = 24.dp)
                    .padding(top = if (onBack == null) 32.dp else 4.dp, bottom = 16.dp),
                Arrangement.SpaceBetween,
            ) {
                Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(16.dp)) {
                    Text(
                        title,
                        Modifier.focusRequester(start).focusable().semantics { heading() },
                        color = colors.heading,
                        style = MaterialTheme.typography.headlineMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    content()
                }
                Column(Modifier.fillMaxWidth().padding(top = 24.dp), Arrangement.spacedBy(8.dp), content = buttons)
            }
        }
    }
}

@Composable
fun Body(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, LocalClearColors.current.body, style = MaterialTheme.typography.bodyLarge)

@Composable
fun MainButton(text: String, enabled: Boolean = true, onClick: () -> Unit) {
    val colors = LocalClearColors.current
    Button(
        onClick,
        Modifier.fillMaxWidth().heightIn(min = 52.dp),
        enabled,
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.action,
            contentColor = colors.onAction,
            disabledContainerColor = colors.tint,
            disabledContentColor = colors.body,
        ),
    ) { Text(text, textAlign = TextAlign.Center, style = MaterialTheme.typography.titleMedium) }
}

@Composable
fun SideButton(text: String, enabled: Boolean = true, onClick: () -> Unit) {
    TextButton(onClick, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled) {
        Text(text, textAlign = TextAlign.Center, style = MaterialTheme.typography.titleMedium)
    }
}

/** What went wrong. Read out as soon as it appears. */
@Composable
fun ProblemText(problem: Problem?) {
    if (problem == null) return
    Text(
        problemText(problem),
        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        LocalClearColors.current.error,
        style = MaterialTheme.typography.bodyLarge,
    )
}

@Composable
private fun problemText(problem: Problem): String = when (problem) {
    Problem.Offline -> stringResource(R.string.problem_offline)
    is Problem.Text -> stringResource(problem.text)
    is Problem.Refused -> {
        val left = problem.left ?: 0
        when (problem.code) {
            // There is a limit for each day and one for each month.
            "too_many_numbers" -> {
                val today = (problem.retryAfter ?: 0) <= 24 * 60 * 60
                stringResource(if (today) R.string.problem_numbers_today else R.string.problem_numbers_month)
            }
            "number_not_supported" -> stringResource(R.string.problem_number)
            "too_many_codes" -> stringResource(R.string.problem_too_many_codes)
            "code_wrong" ->
                if (left > 0) pluralStringResource(R.plurals.problem_code_wrong, left, left)
                else stringResource(R.string.problem_code_expired)
            "code_expired" -> stringResource(R.string.problem_code_expired)
            "ticket_invalid", "mode_mismatch" -> stringResource(R.string.problem_ticket)
            "number_in_use" -> stringResource(R.string.other_account)
            "pin_required", "existing_pin_required" -> stringResource(R.string.problem_pin_missing)
            "pin_wrong" ->
                if (left > 0) pluralStringResource(R.plurals.problem_pin_wrong, left, left)
                else stringResource(R.string.problem_pin_locked)
            // There are two PINs on this screen.
            "existing_pin_wrong" ->
                if (left > 0) pluralStringResource(R.plurals.problem_other_pin_wrong, left, left)
                else stringResource(R.string.problem_other_pin_locked)
            "pin_format" -> stringResource(R.string.problem_pin_format)
            "pin_locked" -> stringResource(R.string.problem_pin_locked)
            "existing_pin_locked" -> stringResource(R.string.problem_other_pin_locked)
            else -> stringResource(R.string.problem_server)
        }
    }
}

@Composable
fun Field(
    value: String,
    onChange: (String) -> Unit,
    label: String,
    keyboard: KeyboardType,
    modifier: Modifier = Modifier,
    hidden: Boolean = false,
    onDone: () -> Unit = {},
) {
    OutlinedTextField(
        value,
        onChange,
        modifier.fillMaxWidth(),
        label = { Text(label) },
        singleLine = true,
        visualTransformation = if (hidden) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
    )
}

@Composable
fun PinField(value: String, onChange: (String) -> Unit, label: String, onDone: () -> Unit = {}) =
    Field(value, { onChange(digits(it, 12)) }, label, KeyboardType.NumberPassword, hidden = true, onDone = onDone)

/** A line that leads somewhere. [inset] is its distance from the edge of the screen. */
@Composable
fun Entry(
    title: String,
    value: String?,
    onClick: (() -> Unit)?,
    inset: Dp = 0.dp,
    background: Color = Color.Transparent,
    start: @Composable () -> Unit = {},
) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(background)
            .then(if (onClick == null) Modifier else Modifier.clickable(onClick = onClick))
            .heightIn(min = 64.dp)
            .padding(inset, 10.dp),
        Arrangement.spacedBy(16.dp),
        Alignment.CenterVertically,
    ) {
        start()
        Column {
            Text(title, color = LocalClearColors.current.heading, style = MaterialTheme.typography.titleMedium)
            if (value != null) Body(value)
        }
    }
}

/** Something that could be an attack. */
@Composable
fun Warning(text: String) {
    val colors = LocalClearColors.current
    Text(
        text,
        Modifier
            .fillMaxWidth()
            .border(2.dp, colors.error, RoundedCornerShape(16.dp))
            .padding(16.dp),
        colors.error,
        style = MaterialTheme.typography.bodyLarge,
    )
}

/** One of several choices, with what it means. */
@Composable
fun Choice(selected: Boolean, title: String, text: String?, onClick: () -> Unit) {
    val colors = LocalClearColors.current
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(if (selected) colors.tint else colors.raised)
            .selectable(selected, role = Role.RadioButton, onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(16.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        RadioButton(selected, null)
        Column {
            Text(title, color = colors.heading, style = MaterialTheme.typography.titleMedium)
            if (text != null) Body(text)
        }
    }
}

@Composable
fun Check(checked: Boolean, text: String, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(checked, role = Role.Checkbox, onValueChange = onChange).heightIn(min = 56.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        Checkbox(checked, null)
        Body(text)
    }
}

/** Something the user should know before anything else, with a way to deal with it. */
@Composable
fun Banner(text: String, button: String, onClick: () -> Unit) {
    val colors = LocalClearColors.current
    Column(Modifier.fillMaxWidth().background(colors.tint).padding(24.dp, 12.dp, 12.dp, 4.dp)) {
        Text(
            text,
            Modifier.padding(end = 12.dp).semantics { liveRegion = LiveRegionMode.Polite },
            colors.heading,
            style = MaterialTheme.typography.bodyLarge,
        )
        TextButton(onClick, Modifier.align(Alignment.End)) {
            Text(button, color = colors.heading, fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
fun Question(title: String, text: String, yes: String, onNo: () -> Unit, onYes: () -> Unit) {
    AlertDialog(
        onDismissRequest = onNo,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = { TextButton(onYes) { Text(yes) } },
        dismissButton = { TextButton(onNo) { Text(stringResource(R.string.cancel)) } },
    )
}

fun Context.formatDay(seconds: Long): String =
    DateUtils.formatDateTime(this, seconds * 1000, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_YEAR)

fun Context.formatTime(seconds: Long): String {
    val flags = DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_YEAR or DateUtils.FORMAT_SHOW_TIME
    return DateUtils.formatDateTime(this, seconds * 1000, flags)
}
