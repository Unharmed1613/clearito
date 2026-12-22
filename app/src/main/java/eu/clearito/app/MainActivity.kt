package eu.clearito.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Text
import androidx.compose.ui.Modifier
import uniffi.clearito_ffi.cipherVersion

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val version = runCatching { cipherVersion(filesDir.path) }.getOrElse { "error: $it" }
        setContent { Text("SQLCipher $version", Modifier.safeDrawingPadding()) }
    }
}
