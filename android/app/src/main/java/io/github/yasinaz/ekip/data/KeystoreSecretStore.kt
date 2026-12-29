package io.github.yasinaz.ekip.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import uniffi.ekip_android.AndroidSecretStore
import java.security.KeyStore
import java.util.Arrays
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android Keystore (`AES/GCM/NoPadding`, hardware-backed via TEE/StrongBox where supported
 * by the device) implementation of UniFFI's [AndroidSecretStore].
 *
 * Encrypts secrets under a non-exportable AndroidKeyStore key. Only Base64(IV) + Base64(ciphertext+tag)
 * are stored in private SharedPreferences; plaintext identity keys and room keys are never written to disk.
 */
class KeystoreSecretStore(context: Context) : AndroidSecretStore {

    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val keyAlias = "ekip_v2_secret_master_key"

    override fun loadIdentityKey(): String? = decrypt(KEY_IDENTITY)

    override fun saveIdentityKey(hexKey: String): Boolean {
        val trimmed = hexKey.trim()
        if (trimmed.isEmpty()) return false
        return encryptAndStore(KEY_IDENTITY, trimmed)
    }

    override fun loadRememberedRoomKey(): String? = decrypt(KEY_REMEMBERED_ROOM_KEY)

    override fun saveRememberedRoomKey(key: String): Boolean {
        val trimmed = key.trim()
        if (trimmed.isEmpty()) {
            return clearRememberedRoomKey()
        }
        return encryptAndStore(KEY_REMEMBERED_ROOM_KEY, trimmed)
    }

    override fun clearRememberedRoomKey(): Boolean {
        return prefs.edit().remove(KEY_REMEMBERED_ROOM_KEY).commit()
    }

    private fun getOrCreateKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getKey(keyAlias, null) as? SecretKey
        if (existing != null) return existing

        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    private fun encryptAndStore(prefKey: String, plaintext: String): Boolean {
        val plainBytes = plaintext.toByteArray(Charsets.UTF_8)
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(plainBytes)
            val encoded = "${Base64.encodeToString(iv, Base64.NO_WRAP)}:${Base64.encodeToString(ciphertext, Base64.NO_WRAP)}"
            prefs.edit().putString(prefKey, encoded).commit()
        } catch (_: Exception) {
            false
        } finally {
            Arrays.fill(plainBytes, 0.toByte())
        }
    }

    private fun decrypt(prefKey: String): String? {
        val stored = prefs.getString(prefKey, null) ?: return null
        val sep = stored.indexOf(':')
        if (sep <= 0 || sep >= stored.length - 1) return null
        return try {
            val iv = Base64.decode(stored.substring(0, sep), Base64.NO_WRAP)
            val ciphertext = Base64.decode(stored.substring(sep + 1), Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(GCM_TAG_BITS, iv))
            val plainBytes = cipher.doFinal(ciphertext)
            try {
                String(plainBytes, Charsets.UTF_8)
            } finally {
                Arrays.fill(plainBytes, 0.toByte())
            }
        } catch (_: Exception) {
            null
        }
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128
        private const val PREFS_NAME = "ekip_encrypted_secrets"
        private const val KEY_IDENTITY = "identity_secret_key_enc"
        private const val KEY_REMEMBERED_ROOM_KEY = "remembered_room_key_enc"
    }
}
