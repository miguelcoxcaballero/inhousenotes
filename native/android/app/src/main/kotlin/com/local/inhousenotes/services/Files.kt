package com.local.inhousenotes.services

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import com.local.inhousenotes.core.Writer
import java.io.File
import java.io.IOException

/** Copies what other apps hand over into the directory the engine owns; record layout of `PICK_FILES`. */
internal object Files {
    fun import(context: Context, uris: List<Uri>, dir: String): ByteArray {
        val w = Writer().i32(uris.size)
        for (u in uris) copy(context, u, File(dir), w)
        return w.build()
    }

    fun copy(context: Context, uri: Uri, dir: File, w: Writer) {
        // Never a path of this app's own files.
        if (uri.scheme != ContentResolver.SCHEME_CONTENT) throw IOException("Unsupported source")
        val r = context.contentResolver
        var name = uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        var modified = System.currentTimeMillis()
        try {
            r.query(uri, null, null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    c.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { i -> c.getString(i)?.let { name = it } }
                    c.getColumnIndex("last_modified").takeIf { it >= 0 }?.let { i -> c.getLong(i).takeIf { it > 0 }?.let { modified = it } }
                }
            }
        } catch (_: RuntimeException) { /* a provider without metadata */ }
        val type = r.getType(uri) ?: mime(name)
        dir.mkdirs()
        val file = File.createTempFile("in-", "-" + name.takeLast(40).replace(Regex("[^A-Za-z0-9._-]"), "_"), dir)
        try {
            (r.openInputStream(uri) ?: throw IOException("Could not open $name")).use { i -> file.outputStream().use { i.copyTo(it, 1 shl 16) } }
        } catch (e: Exception) { file.delete(); throw IOException(e.message ?: "Could not read $name", e) }
        w.str(file.path).str(name).str(type).f64(file.length().toDouble()).f64(modified.toDouble())
    }

    fun mime(name: String): String = types[name.substringAfterLast('.', "").lowercase()] ?: "application/octet-stream"
    private val types = mapOf("pdf" to "application/pdf", "png" to "image/png", "jpg" to "image/jpeg", "jpeg" to "image/jpeg", "webp" to "image/webp", "gif" to "image/gif",
        "bmp" to "image/bmp", "svg" to "image/svg+xml", "heic" to "image/heic", "heif" to "image/heif", "avif" to "image/avif", "json" to "application/json", "txt" to "text/plain", "zip" to "application/zip")

    /** `<input accept>` → MIME types for the system picker. */
    fun accept(accept: String): Array<String> {
        val t = accept.split(',').map { it.trim().lowercase() }.filter { it.isNotEmpty() }.map { if (it.startsWith(".")) mime("x$it") else it }.distinct()
        return if (t.isEmpty()) arrayOf("*/*") else t.toTypedArray()
    }
}
