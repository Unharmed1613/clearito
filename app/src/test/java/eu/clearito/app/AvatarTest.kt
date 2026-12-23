package eu.clearito.app

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import eu.clearito.app.ui.AVATAR_COLORS
import eu.clearito.app.ui.avatarColor
import eu.clearito.app.ui.initial
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AvatarTest {
    @Test
    fun `white is readable on every color`() {
        for (color in AVATAR_COLORS) {
            val contrast = (Color.White.luminance() + 0.05) / (color.luminance() + 0.05)
            assertTrue("$color: $contrast", contrast >= 4.5)
        }
    }

    @Test
    fun `color follows from the first byte of the account`() {
        assertEquals(6, AVATAR_COLORS.toSet().size)
        assertEquals(AVATAR_COLORS[0], avatarColor("06" + "ff".repeat(15)))
        assertEquals(AVATAR_COLORS[255 % 6], avatarColor("ff" + "00".repeat(15)))
    }

    @Test
    fun `initial is one visible character`() {
        assertEquals("A", initial("ada"))
        assertEquals("Ö", initial("özlem"))
        assertEquals("😀", initial("😀 smile"))
        assertEquals("م", initial("محمد"))
    }
}
