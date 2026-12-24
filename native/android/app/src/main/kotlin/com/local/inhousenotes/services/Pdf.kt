package com.local.inhousenotes.services

import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import androidx.core.content.FileProvider
import com.local.inhousenotes.core.Reader
import com.local.inhousenotes.core.Writer
import com.local.inhousenotes.render.CanvasEngine
import java.io.File
import java.io.IOException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** Request ops 9 and 16. PdfRenderer allows one open page per process: everything runs on one thread. */
internal class PdfPages {
    private var path = ""
    private var renderer: PdfRenderer? = null

    fun render(r: Reader): ByteArray {
        val file = r.str(); val page = r.i32(); val scale = r.f64(); val background = r.i32(); val mime = r.str(); val quality = r.f64(); val out = r.str()
        if (file != path) { close(); renderer = PdfRenderer(ParcelFileDescriptor.open(File(file), ParcelFileDescriptor.MODE_READ_ONLY)); path = file }
        renderer!!.openPage(page).use { p ->
            // PdfRenderer reports whole points.
            val w = maxOf(1, (p.width * scale).toInt()); val h = maxOf(1, (p.height * scale).toInt())
            val b = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            b.eraseColor(background)
            p.render(b, null, Matrix().apply { setScale(w / p.width.toFloat(), h / p.height.toFloat()) }, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
            val bytes = CanvasEngine.compress(b, mime, quality) ?: throw IOException("Could not encode the page")
            File(out).writeBytes(bytes)
            return Writer().i32(w).i32(h).f64(bytes.size.toDouble()).build()
        }
    }
    fun close(file: String = path) { if (file == path) { renderer?.close(); renderer = null; path = "" } }

    companion object {
        val thread = ThreadPoolExecutor(1, 1, 10, TimeUnit.SECONDS, LinkedBlockingQueue()) { Thread(it, "ihn-pdf") }.apply { allowCoreThreadTimeOut(true) }
    }
}

/** Request op 6, as `InhousePdfExport` of the 5.x app: nobody sees the file before it is complete. */
internal object PdfDownload {
    fun name(wanted: String): String {
        val n = if (wanted.isBlank()) "cuaderno.pdf" else wanted.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]+"), "_")
        return if (n.lowercase().endsWith(".pdf")) n else "$n.pdf"
    }

    fun save(context: Context, source: File, wanted: String): Uri {
        val name = name(wanted)
        if (Build.VERSION.SDK_INT >= 29) {
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.MIME_TYPE, "application/pdf")
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }) ?: throw IOException("Could not create download")
            try {
                (resolver.openOutputStream(uri) ?: throw IOException("Could not open download")).use { o -> source.inputStream().use { it.copyTo(o, 1 shl 16) } }
                if (resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null) != 1) throw IOException("Could not publish PDF")
                return uri
            } catch (e: Exception) { try { resolver.delete(uri, null, null) } catch (_: RuntimeException) {}; throw e }
        }
        return share(context, source, name)
    }

    /** A copy with its real name that other apps may read. */
    fun share(context: Context, source: File, name: String): Uri {
        val dir = File(context.cacheDir, "exports").apply { if (!mkdirs() && !isDirectory) throw IOException("Could not create export directory") }
        val part = File.createTempFile(".ihn-", ".part", dir)
        val file = File(dir, name.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]+"), "_").ifEmpty { "file" })
        try { source.copyTo(part, overwrite = true); if (!part.renameTo(file)) throw IOException("Could not publish PDF") } finally { part.delete() }
        return FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
    }
}
