package eu.clearito.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp

/** The same in light and dark, so that people recognize each other. */
val AVATAR_COLORS = listOf(0xFF2D628C, 0xFF7A3E9D, 0xFFA4161A, 0xFF2F6B3A, 0xFF8A4B08, 0xFF00696B).map(::Color)

fun avatarColor(account: String): Color = AVATAR_COLORS[account.take(2).toInt(16) % AVATAR_COLORS.size]

/** The first character. Characters outside of 16 bits, such as emoji, stay whole. */
fun initial(name: String): String = name.take(Character.charCount(name.codePointAt(0))).uppercase()

@Composable
fun Avatar(account: String, name: String, size: Dp, modifier: Modifier = Modifier) {
    Box(modifier.size(size).background(avatarColor(account), CircleShape), Alignment.Center) {
        // Fits the circle, so it does not grow with the font size of the phone.
        val textSize = with(LocalDensity.current) { (size * 0.45f).toSp() }
        Text(
            initial(name),
            Modifier.clearAndSetSemantics {},
            color = Color.White,
            fontSize = textSize,
            fontWeight = FontWeight.SemiBold,
        )
    }
}
