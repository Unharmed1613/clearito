package eu.clearito.app.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** The phone could not read or write its own data. If it is [unreadable], trying again does not help. */
class StorageException(val unreadable: Boolean, cause: Throwable? = null) : Exception(cause)

/** The random database key, stored encrypted with a key that never leaves the Android Keystore. */
class DatabaseKey(context: Context) {
    private val prefs = context.getSharedPreferences("database_key", Context.MODE_PRIVATE)

    fun load(): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        prefs.getString("key", null)?.let { stored ->
            val bytes = Base64.decode(stored, Base64.DEFAULT)
            // Never a new one here, because it could not decrypt anything.
            val wrappingKey = keyStore().getKey(ALIAS, null) ?: throw StorageException(unreadable = true)
            try {
                cipher.init(Cipher.DECRYPT_MODE, wrappingKey, GCMParameterSpec(128, bytes, 0, IV_SIZE))
                return cipher.doFinal(bytes, IV_SIZE, bytes.size - IV_SIZE)
            } catch (e: AEADBadTagException) {
                throw StorageException(unreadable = true, e)
            } catch (e: KeyPermanentlyInvalidatedException) {
                throw StorageException(unreadable = true, e)
            }
        }
        val key = ByteArray(32).also(SecureRandom()::nextBytes)
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey())
        check(cipher.iv.size == IV_SIZE)
        val stored = Base64.encodeToString(cipher.iv + cipher.doFinal(key), Base64.NO_WRAP)
        // Has to be on disk before a database is encrypted with it.
        if (!prefs.edit().putString("key", stored).commit()) throw StorageException(unreadable = false)
        return key
    }

    /** Makes what was encrypted with the key unreadable for ever. */
    fun delete() {
        keyStore().deleteEntry(ALIAS)
        if (!prefs.edit().clear().commit()) throw StorageException(unreadable = false)
    }

    private fun keyStore() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun wrappingKey(): SecretKey {
        (keyStore().getKey(ALIAS, null) as SecretKey?)?.let { return it }
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(ALIAS, purposes)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            .apply { init(spec) }
            .generateKey()
    }

    private companion object {
        const val ALIAS = "database"
        const val IV_SIZE = 12
    }
}
