package com.local.inhousenotes.render

import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.util.Base64
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import kotlin.math.max

/** The encoded bytes behind an image URL of the stream. */
internal class ImageData(private val file: File?, private val bytes: ByteArray?) {
    fun open(): InputStream = if (bytes != null) ByteArrayInputStream(bytes) else file!!.inputStream().buffered(1 shl 16)

    /** Natural size with the EXIF orientation applied; `null` when this is no image Android reads. */
    val info: Info? by lazy {
        try {
            val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            open().use { BitmapFactory.decodeStream(it, null, o) }
            if (o.outWidth <= 0 || o.outHeight <= 0) null
            else {
                val turn = if (o.outMimeType == "image/jpeg") open().use { ExifInterface(it).getAttributeInt(ExifInterface.TAG_ORIENTATION, 1) } else 1
                Info(if (turn >= 5) o.outHeight else o.outWidth, if (turn >= 5) o.outWidth else o.outHeight, turn)
            }
        } catch (_: Exception) { null }
    }

    class Info(val width: Int, val height: Int, val turn: Int)

    /** Pixels at 1/`sample` of the natural size, upright. */
    fun decode(sample: Int): Bitmap? {
        val at = info ?: return null
        val raw = try {
            open().use { BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sample; inPreferredConfig = Bitmap.Config.ARGB_8888 }) }
        } catch (_: java.io.IOException) { null } ?: return null
        if (at.turn <= 1 || at.turn > 8) return raw
        val m = Matrix()
        when (at.turn) {
            2 -> m.setScale(-1f, 1f)
            3 -> m.setRotate(180f)
            4 -> m.setScale(1f, -1f)
            5 -> { m.setRotate(90f); m.postScale(-1f, 1f) }
            6 -> m.setRotate(90f)
            7 -> { m.setRotate(-90f); m.postScale(-1f, 1f) }
            8 -> m.setRotate(-90f)
        }
        return Bitmap.createBitmap(raw, 0, 0, raw.width, raw.height, m, true)
    }

    companion object {
        fun dataUrl(url: String): ByteArray? {
            val comma = url.indexOf(',')
            if (comma < 0) return null
            return try {
                if (url.substring(0, comma).endsWith(";base64")) Base64.decode(url.substring(comma + 1), Base64.DEFAULT) else Uri.decode(url.substring(comma + 1)).toByteArray(Charsets.ISO_8859_1)
            } catch (_: IllegalArgumentException) { null }
        }

        /** Largest power of two that keeps at least `wanted` of the natural resolution. */
        fun sample(wanted: Float): Int {
            var s = 1
            while (s < 64 && 1f / (s * 2) >= wanted) s *= 2
            return s
        }
    }
}

/** An `HTMLImageElement` of the canvas stream: known size, pixels decoded when drawn and only as large as needed. */
internal class CanvasImage(private val data: ImageData, private val cache: Cache) {
    val width = data.info!!.width
    val height = data.info!!.height
    private var bitmap: Bitmap? = null
    private var sample = 0

    /** Raster threads. `scale` = target px per natural px. */
    @Synchronized fun pixels(scale: Float): Bitmap? {
        val want = ImageData.sample(scale)
        bitmap?.let { if (sample <= want) { cache.used(this, it); return it } }
        val b = data.decode(want) ?: return bitmap
        bitmap = b
        sample = want
        cache.used(this, b)
        return b
    }
    @Synchronized fun forget() { bitmap = null; sample = 0 }

    /** Keeps the pixels of the images drawn last within a budget. */
    class Cache(private val limit: Long) {
        private val order = LinkedHashMap<CanvasImage, Long>(16, 0.75f, true)
        fun used(i: CanvasImage, b: Bitmap) {
            val drop = ArrayList<CanvasImage>()
            synchronized(order) {
                order[i] = b.allocationByteCount.toLong()
                var sum = order.values.sum()
                val it = order.entries.iterator()
                while (sum > limit && it.hasNext()) {
                    val e = it.next()
                    if (e.key === i) continue
                    sum -= e.value
                    drop += e.key
                    it.remove()
                }
            }
            // Outside the lock, and never the image whose lock this thread holds.
            for (d in drop) Thread.holdsLock(d).let { mine -> if (!mine) d.forget() }
        }
        fun clear() = synchronized(order) { order.keys.toList().also { order.clear() } }.forEach { it.forget() }
    }
}

/** Reads the URL forms of CONTRACTS §3.3: `file://`, `data:`, `https://` and paths inside the APK. */
class ImageLoader(private val assets: AssetManager, private val fetch: (url: String) -> ByteArray?) {
    internal fun load(url: String): ImageData? = try {
        when {
            url.startsWith("file://") -> Uri.parse(url).path?.let { File(it) }?.takeIf { it.isFile }?.let { ImageData(it, null) }
            url.startsWith("data:") -> ImageData.dataUrl(url)?.let { ImageData(null, it) }
            url.startsWith("https://") || url.startsWith("http://") -> fetch(url)?.let { ImageData(null, it) }
            else -> ImageData(null, assets.open(url.trimStart('.', '/').substringBefore('?')).use { it.readBytes() })
        }?.takeIf { it.info != null }
    } catch (_: java.io.IOException) { null }

    internal fun screen(data: ImageData, pixels: Long): Bitmap? {
        val i = data.info ?: return null
        return data.decode(ImageData.sample(kotlin.math.sqrt(pixels.toFloat() / max(1L, i.width.toLong() * i.height)).coerceAtMost(1f)))
    }
}
