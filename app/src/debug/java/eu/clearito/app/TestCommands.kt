package eu.clearito.app

import android.content.ContentProvider
import android.content.ContentValues
import android.net.Uri
import android.os.Bundle

/**
 * Drives the test app without its screen, for example:
 * `adb shell content call --uri content://eu.clearito.app.debug.test --method send --arg hello`
 */
class TestCommands : ContentProvider() {
    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        val client = TestClient.get(context!!)
        val result = runCatching {
            when (method) {
                "library" -> client.use(arg!!)
                "peer" -> client.setPeer(arg!!)
                "publish" -> client.publish()
                "start" -> client.start()
                "send" -> client.send(arg!!)
                "fetch" -> client.fetch()
                "offline" -> client.setOffline(arg.toBoolean())
                "measure" -> return@runCatching client.measure(arg?.toInt() ?: 100)
                "state" -> Unit
                else -> error("unknown method $method")
            }
            client.state.value.run {
                "device=$device chat=$chat round=$round error=$error history=" +
                    history.joinToString("|") { (if (it.mine) ">" else "<") + it.text }
            }
        }
        return Bundle().apply { putString("result", result.getOrElse { "FAILED $it" }) }
    }

    override fun onCreate() = true
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0
    override fun query(uri: Uri, p: Array<String>?, s: String?, a: Array<String>?, o: String?) = null
}
