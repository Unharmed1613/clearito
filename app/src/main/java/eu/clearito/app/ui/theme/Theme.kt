package eu.clearito.app.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/** The colors shared by the clear apps, named by what they are for. */
@Immutable
data class ClearColors(
    val page: Color,
    val raised: Color,
    val tint: Color,
    val soft: Color,
    val action: Color,
    val onAction: Color,
    val heading: Color,
    val body: Color,
    val mark: Color,
    val error: Color,
)

private val light = ClearColors(
    page = Color(0xFFEAF2F8),
    raised = Color(0xFFFFFFFF),
    tint = Color(0xFFC3D8E9),
    soft = Color(0xFFD5E6F5),
    action = Color(0xFF0F304A),
    onAction = Color(0xFFFFFFFF),
    heading = Color(0xFF0F304A),
    body = Color(0xFF38566E),
    mark = Color(0xFF2D628C),
    error = Color(0xFFA4161A),
)

private val dark = ClearColors(
    page = Color(0xFF00070D),
    raised = Color(0xFF142C3E),
    tint = Color(0xFF23445D),
    soft = Color(0xFF0B1F2E),
    action = Color(0xFFB6CFE3),
    onAction = Color(0xFF00070D),
    heading = Color(0xFFFFFFFF),
    body = Color(0xFFFFFFFF),
    mark = Color(0xFF8FB9DC),
    error = Color(0xFFFFB4AB),
)

val LocalClearColors = staticCompositionLocalOf { light }

@Composable
fun ClearTheme(content: @Composable () -> Unit) {
    val isDark = isSystemInDarkTheme()
    val colors = if (isDark) dark else light
    val base = if (isDark) darkColorScheme() else lightColorScheme()
    val scheme = base.copy(
        primary = colors.mark,
        onPrimary = colors.onAction,
        background = colors.page,
        onBackground = colors.heading,
        surface = colors.raised,
        onSurface = colors.heading,
        surfaceVariant = colors.soft,
        onSurfaceVariant = colors.body,
        surfaceContainer = colors.raised,
        surfaceContainerHigh = colors.raised,
        surfaceContainerHighest = colors.soft,
        outline = colors.mark,
        error = colors.error,
    )
    CompositionLocalProvider(LocalClearColors provides colors) { MaterialTheme(scheme, content = content) }
}
