package eu.clearito.app.data

import eu.clearito.app.BuildConfig
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONException
import org.json.JSONObject

/**
 * The server refused. [left] counts attempts, [retryAfter] seconds. With [ownAccount] it did not
 * even let this phone log in.
 */
class ApiException(
    val code: String,
    val left: Int? = null,
    val retryAfter: Long? = null,
    val ownAccount: Boolean = false,
) : Exception(code)

/** One request to the server. Blocks. Throws [ApiException], or [IOException] without a usable answer. */
fun request(method: String, path: String, body: JSONObject? = null, token: String? = null): JSONObject {
    val text = exchange(method, path, body?.toString()?.toByteArray(), login(token))
    return usable { if (text.isEmpty()) JSONObject() else JSONObject(text) }
}

fun login(token: String?): Map<String, String> =
    if (token == null) emptyMap() else mapOf("Authorization" to "Bearer $token")

/** Like [request], but with plain bytes and text. */
fun exchange(
    method: String,
    path: String,
    body: ByteArray? = null,
    headers: Map<String, String> = emptyMap(),
    type: String = "application/json",
): String {
    if (BuildConfig.SERVER_URL.isEmpty()) throw IOException("no server yet")
    val connection = URL("${BuildConfig.SERVER_URL}/v1$path").openConnection() as HttpURLConnection
    try {
        connection.requestMethod = method
        connection.connectTimeout = 10_000
        connection.readTimeout = 30_000
        connection.useCaches = false
        // Otherwise Android may silently repeat a request on a reused connection.
        connection.setRequestProperty("Connection", "close")
        for ((name, value) in headers) connection.setRequestProperty(name, value)
        if (body != null) {
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", type)
            connection.setFixedLengthStreamingMode(body.size)
            connection.outputStream.use { it.write(body) }
        }
        val ok = connection.responseCode in 200..299
        val stream = if (ok) connection.inputStream else connection.errorStream
        val text = stream?.use { it.readBytes().decodeToString() }.orEmpty()
        if (ok) return text
        throw usable {
            val answer = JSONObject(text)
            ApiException(
                answer.getString("error"),
                answer.optInt("left", -1).takeIf { it >= 0 },
                answer.optLong("retry_after", -1).takeIf { it >= 0 },
            )
        }
    } finally {
        connection.disconnect()
    }
}

/** Not our server, for example the login page of a hotel, looks like no connection. */
fun <T> usable(read: () -> T): T = try {
    read()
} catch (e: JSONException) {
    throw IOException("unexpected answer", e)
} catch (e: IllegalArgumentException) {
    // Not Base64.
    throw IOException("unexpected answer", e)
}
