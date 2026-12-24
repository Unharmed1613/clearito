package eu.clearito.app

import eu.clearito.app.data.AppState
import eu.clearito.app.data.linkToAsk
import eu.clearito.app.data.qrCode
import eu.clearito.app.data.readQrCode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.clearito_ffi.AccountState

class InvitationTest {
    private val link = "http://127.0.0.1:8080/i#" + "Ab3-_xYz".repeat(11)

    /** What a camera would see, [scale] pixels for each module, with a line longer than the picture is wide. */
    private fun picture(text: String, scale: Int, stride: Int, dark: Int, light: Int): Pair<ByteArray, Int> {
        val code = qrCode(text)
        val size = code.size * scale
        val pixels = ByteArray(size * (size + stride)) { 77 }
        for (y in 0 until size) for (x in 0 until size) {
            pixels[y * (size + stride) + x] = (if (code[x / scale, y / scale]) dark else light).toByte()
        }
        return pixels to size
    }

    @Test
    fun `qr code can be read back`() {
        for ((dark, light) in listOf(0 to 255, 60 to 190, 255 to 0)) {
            val (pixels, size) = picture(link, 4, 13, dark, light)
            assertEquals("$dark on $light", link, readQrCode(pixels, size + 13, size, size))
        }
    }

    @Test
    fun `a picture without a code gives nothing`() {
        assertEquals(null, readQrCode(ByteArray(640 * 480) { (it * 7919 % 251).toByte() }, 640, 640, 480))
    }

    @Test
    fun `qr code has a margin of four modules`() {
        val code = qrCode(link)
        for (i in 0 until code.size) for (edge in 0 until 4) {
            assertTrue(!code[i, edge] && !code[edge, i] && !code[i, code.size - 1 - edge] && !code[code.size - 1 - edge, i])
        }
        assertTrue(code[4, 4])
    }

    @Test
    fun `link waits for setup`() {
        val ready = AppState(
            account = AccountState.ACTIVE,
            termsAccepted = true,
            name = "Ada",
            findableAnswered = true,
            addressBookAsked = true,
            notificationsAsked = true,
        )
        assertEquals(null, linkToAsk(link, AppState()))
        assertEquals(null, linkToAsk(link, ready.copy(name = null)))
        assertEquals(null, linkToAsk(link, ready.copy(notificationsAsked = false)))
        assertEquals(link, linkToAsk(link, ready))
        assertEquals(null, linkToAsk(null, ready))
    }
}
