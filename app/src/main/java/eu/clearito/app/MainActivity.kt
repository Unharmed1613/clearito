package eu.clearito.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.Lifecycle.State.STARTED
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import eu.clearito.app.data.Account
import eu.clearito.app.ui.App
import eu.clearito.app.ui.theme.ClearTheme
import kotlin.time.Duration.Companion.minutes
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val account = Account.get(this)
        lifecycleScope.launch {
            repeatOnLifecycle(STARTED) {
                account.opened()
                while (true) {
                    delay(1.minutes)
                    account.poll()
                }
            }
        }
        setContent { ClearTheme { App() } }
    }
}
