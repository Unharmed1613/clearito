package eu.clearito.app.data

import eu.clearito.app.BuildConfig
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONException
import org.json.JSONObject

/** The server refused. [left] counts attempts, [retryAfter] seconds. */
class ApiException(val code: String, val left: Int? = null, val retryAfter: Long? = null) : Exception(code)

/** One request to the server. Blocks. Throws [ApiException], or [IOException] without a usable answer. */
fun request(method: String, path: String, body: JSONObject? = null, token: String? = null): JSONObject {
    if (BuildConfig.SERVER_URL.isEmpty()) throw IOException("no server yet")
    val connection = URL("${BuildConfig.SERVER_URL}/v1$path").openConnection() as HttpURLConnection
    try {
        connection.requestMethod = method
        connection.connectTimeout = 10_000
        connection.readTimeout = 30_000
        connection.useCaches = false
        // Otherwise Android may silently repeat a request on a reused connection.
        connection.setRequestProperty("Connection", "close")
        token?.let { connection.setRequestProperty("Authorization", "Bearer $it") }
        if (body != null) {
            val bytes = body.toString().toByteArray()
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", "application/json")
            connection.setFixedLengthStreamingMode(bytes.size)
            connection.outputStream.use { it.write(bytes) }
        }
        val ok = connection.responseCode in 200..299
        val stream = if (ok) connection.inputStream else connection.errorStream
        val text = stream?.use { it.readBytes().decodeToString() }.orEmpty()
        val answer = if (ok && text.isEmpty()) JSONObject() else JSONObject(text)
        if (ok) return answer
        throw ApiException(
            answer.getString("error"),
            answer.optInt("left", -1).takeIf { it >= 0 },
            answer.optLong("retry_after", -1).takeIf { it >= 0 },
        )
    } catch (e: JSONException) {
        // Not our server, for example the login page of a hotel.
        throw IOException("unexpected answer", e)
    } finally {
        connection.disconnect()
    }
}
