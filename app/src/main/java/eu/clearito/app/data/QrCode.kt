package eu.clearito.app.data

import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.EncodeHintType
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.BitMatrix
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.google.zxing.qrcode.QRCodeWriter

/** The modules of a QR code with the margin that scanners need. */
class QrCode(private val modules: BitMatrix) {
    val size get() = modules.width

    /** Whether the module is dark. */
    operator fun get(x: Int, y: Int): Boolean = modules[x, y]
}

fun qrCode(text: String) =
    QrCode(QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 4)))

/** The text of the QR code in a gray picture, whose lines begin every [stride] bytes. */
fun readQrCode(pixels: ByteArray, stride: Int, width: Int, height: Int): String? {
    val picture = PlanarYUVLuminanceSource(pixels, stride, height, 0, 0, width, height, false)
    return read(picture) ?: read(picture.invert())
}

private fun read(picture: LuminanceSource): String? = try {
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(picture))).text
} catch (_: ReaderException) {
    null
}
