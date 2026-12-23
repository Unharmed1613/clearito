package eu.clearito.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/** Test screen of stage 1, not the design of the real app. */
@Composable
fun TestScreen(client: TestClient) {
    val state by client.state.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    var draft by remember { mutableStateOf("") }
    var peer by remember(state.library, state.peer) { mutableStateOf(state.peer) }
    var measurement by remember { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()

    fun run(action: () -> Unit) {
        scope.launch(Dispatchers.IO) { runCatching(action).onFailure(client::report) }
    }

    LaunchedEffect(state.history.size) {
        if (state.history.isNotEmpty()) list.scrollToItem(state.history.lastIndex)
    }

    Surface(Modifier.fillMaxSize()) {
        Column(
            Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                stringResource(R.string.not_secure),
                Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.errorContainer).padding(8.dp),
                color = MaterialTheme.colorScheme.onErrorContainer,
                textAlign = TextAlign.Center,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (library in TestClient.LIBRARIES) {
                    FilterChip(library == state.library, { run { client.use(library) } }, { Text(library) })
                }
            }
            SelectionContainer {
                Text(stringResource(R.string.own_device, state.device), style = MaterialTheme.typography.bodySmall)
            }
            OutlinedTextField(
                peer,
                { peer = it },
                Modifier.fillMaxWidth(),
                label = { Text(stringResource(R.string.other_device)) },
                textStyle = MaterialTheme.typography.bodySmall,
                singleLine = true,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton({ run { client.publish() } }) { Text(stringResource(R.string.publish)) }
                TextButton({ run { client.setPeer(peer); client.start() } }) { Text(stringResource(R.string.start)) }
                TextButton({ run { client.setPeer(peer); client.fetch() } }) { Text(stringResource(R.string.fetch)) }
                TextButton({ run { measurement = client.measure(runs = 100) } }) {
                    Text(stringResource(R.string.measure))
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Switch(state.offline, { offline -> run { client.setOffline(offline) } })
                Text(stringResource(R.string.offline), Modifier.weight(1f))
                Text(stringResource(R.string.round, state.round?.toString() ?: "–"))
            }
            state.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), list, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                measurement?.let { item { SelectionContainer { Text(it, style = MaterialTheme.typography.bodySmall) } } }
                items(state.history, { it.id }) { message ->
                    Text(
                        message.text,
                        Modifier.fillMaxWidth(),
                        color = with(MaterialTheme.colorScheme) { if (message.mine) primary else onSurface },
                        textAlign = if (message.mine) TextAlign.End else TextAlign.Start,
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    draft,
                    { draft = it },
                    Modifier.weight(1f),
                    label = { Text(stringResource(R.string.message)) },
                )
                Button(
                    {
                        val text = draft
                        draft = ""
                        run { client.setPeer(peer); client.send(text) }
                    },
                    enabled = draft.isNotBlank() && state.chat != null,
                ) { Text(stringResource(R.string.send)) }
            }
        }
    }
}
