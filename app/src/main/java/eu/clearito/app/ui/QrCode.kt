package eu.clearito.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import eu.clearito.app.data.qrCode

/** Always black on white, because not every scanner reads the opposite. */
@Composable
fun QrCode(text: String, description: String, modifier: Modifier = Modifier) {
    val code = remember(text) { qrCode(text) }
    val semantics = Modifier.semantics {
        contentDescription = description
        role = Role.Image
    }
    Canvas(modifier.widthIn(max = 320.dp).fillMaxWidth().aspectRatio(1f).then(semantics)) {
        drawRect(Color.White)
        // Whole pixels, so that no fine lines appear between the modules.
        val module = (size.width / code.size).toInt()
        val start = ((size.width - module * code.size) / 2).toInt()
        for (y in 0 until code.size) for (x in 0 until code.size) {
            if (!code[x, y]) continue
            val corner = Offset((start + x * module).toFloat(), (start + y * module).toFloat())
            drawRect(Color.Black, corner, Size(module.toFloat(), module.toFloat()))
        }
    }
}
