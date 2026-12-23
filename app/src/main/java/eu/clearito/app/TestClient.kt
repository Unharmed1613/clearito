package eu.clearito.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.core.content.edit
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import uniffi.clearito_ffi.Event
import uniffi.clearito_ffi.KernException
import uniffi.clearito_ffi.StoredMessage
import uniffi.clearito_ffi.TestChat

data class TestState(
    val library: String = TestClient.LIBRARIES.first(),
    val device: String = "",
    val peer: String = "",
    val chat: String? = null,
    val round: ULong? = null,
    val offline: Boolean = false,
    val history: List<StoredMessage> = emptyList(),
    val error: String? = null,
)

/**
 * Connects the Rust core with the test server. Every function blocks, so call them off the main
 * thread. One instance per process, because the core expects to be the only user of its database.
 */
class TestClient private constructor(private val context: Context) {
    private val prefs = context.getSharedPreferences("test", Context.MODE_PRIVATE)
    private val databaseKey by lazy(::loadDatabaseKey)
    private var core: TestChat? = null

    private val mutableState = MutableStateFlow(TestState())
    val state: StateFlow<TestState> = mutableState.asStateFlow()

    init {
        use(prefs.getString("library", null).takeIf { it in LIBRARIES } ?: LIBRARIES.first())
    }

    /** Switches the library. Each one has its own database, device id and chat. */
    @Synchronized
    fun use(library: String) {
        require(library in LIBRARIES)
        core?.close()
        core = TestChat.open(context.filesDir.path, databaseKey, library)
        prefs.edit { putString("library", library) }
        mutableState.value = TestState(library = library, offline = prefs.getBoolean("offline", false))
        refresh()
    }

    @Synchronized
    fun setPeer(device: String) {
        prefs.edit { putString("peer.${state.value.library}", device.trim()) }
        refresh()
    }

    @Synchronized
    fun setOffline(offline: Boolean) {
        prefs.edit { putBoolean("offline", offline) }
        refresh()
    }

    /** Leaves key packages on the server, so that others can start a chat with this device. */
    @Synchronized
    fun publish() {
        val packages = JSONArray(core().keyPackages(5u, false).map(::encode))
        val lastResort = encode(core().keyPackages(1u, true).single())
        val body = JSONObject().put("packages", packages).put("last_resort", lastResort)
        request("PUT", "/packages/${state.value.device}", body.toString().toByteArray(), "application/json")
        refresh()
    }

    @Synchronized
    fun start() {
        val chat = core().start(request("POST", "/packages/${peer()}/take", ByteArray(0)))
        prefs.edit { putString("chat.${state.value.library}", chat) }
        refresh()
    }

    @Synchronized
    fun send(text: String) {
        val chat = checkNotNull(state.value.chat) { "no chat yet" }
        queue(core().send(chat, text))
        refresh()
        if (!state.value.offline) deliver()
    }

    /** Sends what is waiting here, then fetches what is waiting on the server. */
    @Synchronized
    fun fetch() {
        check(!state.value.offline) { "offline" }
        deliver()
        var error: String? = null
        val waiting = JSONArray(request("GET", "/queue/${state.value.device}").decodeToString())
        for (i in 0 until waiting.length()) {
            val entry = waiting.getJSONObject(i)
            try {
                val packet = Base64.decode(entry.getString("packet"), Base64.DEFAULT)
                for (event in core().receive(packet)) {
                    when (event) {
                        is Event.Joined -> prefs.edit { putString("chat.${state.value.library}", event.chat) }
                        is Event.SendNow -> queue(event.packet)
                        is Event.Message, Event.Duplicate -> Unit
                    }
                }
            } catch (e: KernException.Temporary) {
                // The database did not work. The packet stays on the server, and so does its order.
                error = e.message
                break
            } catch (e: KernException.Failed) {
                error = e.message
            }
            // Only now, after the core has stored the message. An unreadable one would stay unreadable.
            request("DELETE", "/queue/${state.value.device}/${entry.getString("id")}")
        }
        deliver()
        refresh(error)
    }

    /** Works on temporary databases, so the chats are not touched. */
    fun measure(runs: Int): String =
        LIBRARIES.joinToString("\n") { uniffi.clearito_ffi.measure(context.cacheDir.path, it, runs.toUInt()) }

    fun report(error: Throwable) {
        mutableState.value = state.value.copy(error = error.message ?: error.toString())
    }

    private fun core() = checkNotNull(core)

    private fun peer() = state.value.peer.also { check(it.isNotEmpty()) { "the other device is missing" } }

    private fun refresh(error: String? = null) {
        val library = state.value.library
        val chat = prefs.getString("chat.$library", null)
        mutableState.value = TestState(
            library = library,
            device = core().deviceId(),
            peer = prefs.getString("peer.$library", null).orEmpty(),
            chat = chat,
            round = chat?.let { core().round(it) },
            offline = prefs.getBoolean("offline", false),
            history = chat?.let { core().history(it) }.orEmpty(),
            error = error,
        )
    }

    // Packets wait as files, so they survive the end of the app.

    private fun outbox() = File(context.filesDir, "outbox/${state.value.library}").apply { mkdirs() }

    private fun waitingFiles() = outbox().listFiles().orEmpty().sortedBy { it.name.toLong() }

    private fun queue(packet: ByteArray) {
        val number = (waitingFiles().lastOrNull()?.name?.toLong() ?: 0) + 1
        File(outbox(), number.toString()).writeBytes(packet)
    }

    private fun deliver() {
        for (file in waitingFiles()) {
            request("POST", "/queue/${peer()}", file.readBytes())
            file.delete()
        }
    }

    private fun request(
        method: String,
        path: String,
        body: ByteArray? = null,
        type: String = "application/octet-stream",
    ): ByteArray {
        val connection = URL("http://127.0.0.1:8080$path").openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.connectTimeout = 5000
            connection.readTimeout = 5000
            if (body != null) {
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", type)
                connection.outputStream.use { it.write(body) }
            }
            if (connection.responseCode != 200) throw IOException("$method $path: ${connection.responseCode}")
            return connection.inputStream.use { it.readBytes() }
        } finally {
            connection.disconnect()
        }
    }

    private fun encode(bytes: ByteArray) = Base64.encodeToString(bytes, Base64.NO_WRAP)

    /** The random database key, stored encrypted with a key that never leaves the Android Keystore. */
    private fun loadDatabaseKey(): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        prefs.getString("database_key", null)?.let { stored ->
            val bytes = Base64.decode(stored, Base64.DEFAULT)
            cipher.init(Cipher.DECRYPT_MODE, wrappingKey(), GCMParameterSpec(128, bytes, 0, IV_SIZE))
            return cipher.doFinal(bytes, IV_SIZE, bytes.size - IV_SIZE)
        }
        val key = ByteArray(32).also(SecureRandom()::nextBytes)
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey())
        check(cipher.iv.size == IV_SIZE)
        val stored = encode(cipher.iv + cipher.doFinal(key))
        // Has to be on disk before a database is encrypted with it.
        check(prefs.edit().putString("database_key", stored).commit()) { "cannot store the database key" }
        return key
    }

    private fun wrappingKey(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(KEY_ALIAS, null) as SecretKey?)?.let { return it }
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(KEY_ALIAS, purposes)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            .apply { init(spec) }
            .generateKey()
    }

    companion object {
        val LIBRARIES = listOf("openmls-0020", "openmls-0011")
        private const val KEY_ALIAS = "database"
        private const val IV_SIZE = 12
        private var instance: TestClient? = null

        @Synchronized
        fun get(context: Context): TestClient =
            instance ?: TestClient(context.applicationContext).also { instance = it }
    }
}
