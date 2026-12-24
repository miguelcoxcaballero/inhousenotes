package com.local.inhousenotes.services

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.inhouse.services.oauth.GoogleSessionAccess
import com.local.inhousenotes.lab.Lab
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Request op 15: values encrypted with a Keystore key; `google-session` is the grant shared by the Inhouse apps. */
internal class Secrets(private val context: Context) {
    private val store = context.getSharedPreferences("ihn-secrets", Context.MODE_PRIVATE)

    @Synchronized fun get(name: String): String {
        if (name == GOOGLE) return Lab.grant() ?: GoogleSessionAccess.discover(context)
        val text = store.getString(name, null) ?: return ""
        return try {
            val b = Base64.decode(text, Base64.NO_WRAP)
            val c = Cipher.getInstance(AES)
            c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, b, 0, 12))
            c.updateAAD(name.toByteArray())
            String(c.doFinal(b, 12, b.size - 12), Charsets.UTF_8)
        } catch (_: Exception) {
            // Restored from a backup of another device, or the lock screen was reset: the key is gone for good.
            store.edit().remove(name).apply()
            ""
        }
    }
    @Synchronized fun set(name: String, value: String) {
        if (name == GOOGLE) return if (Lab.grant() == null) GoogleSessionAccess.write(context, value) else Unit
        val c = Cipher.getInstance(AES)
        c.init(Cipher.ENCRYPT_MODE, key())
        c.updateAAD(name.toByteArray())
        check(store.edit().putString(name, Base64.encodeToString(c.iv + c.doFinal(value.toByteArray()), Base64.NO_WRAP)).commit()) { "Could not store $name" }
    }
    @Synchronized fun delete(name: String) {
        if (name == GOOGLE) { if (Lab.grant() == null) GoogleSessionAccess.write(context, null) } else store.edit().remove(name).commit()
    }

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build())
        }.generateKey()
    }

    private companion object { const val GOOGLE = "google-session"; const val ALIAS = "ihn-secrets-v1"; const val AES = "AES/GCM/NoPadding" }
}
