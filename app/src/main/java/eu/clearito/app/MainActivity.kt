package eu.clearito.app

import android.content.Intent
import android.content.Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.lifecycle.Lifecycle.State.STARTED
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import eu.clearito.app.ui.App
import eu.clearito.app.ui.Form
import eu.clearito.app.ui.Place
import eu.clearito.app.ui.theme.ClearTheme
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val form: Form by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Not again after the screen was turned, or when the app comes back from the list of recent apps.
        if (savedInstanceState == null && intent.flags and FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) openLink(intent)
        lifecycleScope.launch {
            repeatOnLifecycle(STARTED) {
                form.seenWait = null
                form.account.opened()
                while (true) {
                    form.account.pause(expecting = form.place == Place.ADD)
                    form.account.poll()
                }
            }
        }
        setContent { ClearTheme { App(form) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openLink(intent)
    }

    private fun openLink(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW) form.link = intent.dataString ?: form.link
    }
}
