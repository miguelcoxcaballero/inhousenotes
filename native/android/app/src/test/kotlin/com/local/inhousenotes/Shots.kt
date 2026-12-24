package com.local.inhousenotes

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.HardwareRenderer
import android.graphics.PixelFormat
import android.graphics.RenderNode
import android.media.ImageReader
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import android.content.Context
import com.local.inhousenotes.render.Presenter
import org.robolectric.Shadows
import java.io.File
import java.nio.ByteBuffer
import kotlin.math.abs

/** Runs a [Presenter] without a window and takes pictures of it through HWUI or in software. */
class Stage(private val w: Int, private val h: Int, density: Float, private val nodes: Boolean) : Presenter.Host {
    val answers = java.util.concurrent.ConcurrentHashMap<Int, Pair<Int, ByteArray?>>()
    val images = java.util.concurrent.ConcurrentHashMap<Int, Pair<Int, Int>>()
    val edits = ArrayList<Presenter.Edit>()
    private val main = android.os.Handler(Looper.getMainLooper())
    var invalidations = 0
    override fun complete(req: Int, status: Int, data: ByteArray?) { answers[req] = status to data }
    override fun imageLoaded(image: Int, w: Int, h: Int) { images[image] = w to h }
    override fun post(r: Runnable) { main.post(r) }
    override fun postDelayed(r: Runnable, ms: Long) { main.postDelayed(r, ms) }
    override fun invalidate() { invalidations++ }
    override fun edit(e: Presenter.Edit) { edits += e }
    override fun cursor(kind: Int) {}
    override fun haptic(kind: Int) {}

    val presenter = Presenter(ApplicationProvider.getApplicationContext<Context>().assets, this, { null }, nodes).also { it.density(density) }

    fun play(bytes: ByteArray) = presenter.replay(ByteBuffer.allocateDirect(bytes.size).put(bytes).also { it.flip() })

    /** Waits for the raster threads. */
    fun settle(what: () -> Boolean = { !presenter.waiting }) {
        val end = System.nanoTime() + 20_000_000_000
        do { Shadows.shadowOf(Looper.getMainLooper()).idle(); if (what()) return; Thread.sleep(2) } while (System.nanoTime() < end)
        error("not settled")
    }

    fun picture(): Bitmap {
        settle()
        if (!nodes) return Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).also { presenter.draw(Canvas(it)) }
        return hardware(w, h) { presenter.draw(it) }
    }

    companion object {
        val dir = File(System.getProperty("ihn.shots")!!).apply { mkdirs() }
        val chrome = File(dir.parentFile, "chrome")

        fun hardware(w: Int, h: Int, draw: (Canvas) -> Unit): Bitmap {
            val root = RenderNode("root").apply { setPosition(0, 0, w, h) }
            draw(root.beginRecording()); root.endRecording()
            ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 1).use { reader ->
                val r = HardwareRenderer()
                r.setSurface(reader.surface); r.setContentRoot(root); r.isOpaque = true; r.start()
                r.createRenderRequest().setWaitForPresent(true).syncAndDraw()
                val b = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                reader.acquireLatestImage().use { b.copyPixelsFromBuffer(it.planes[0].buffer) }
                r.destroy()
                return b
            }
        }
        fun save(name: String, b: Bitmap) = File(dir, "$name.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
        fun load(f: File): Bitmap? = if (f.isFile) BitmapFactory.decodeFile(f.path) else null

        /** Mean difference per channel (0–255) and the share of pixels that differ by more than 24. */
        fun compare(a: Bitmap, b: Bitmap, x: Int = 0, y: Int = 0, w: Int = a.width, h: Int = a.height): Pair<Double, Double> {
            val p = IntArray(w * h); val q = IntArray(w * h)
            a.getPixels(p, 0, w, x, y, w, h); b.getPixels(q, 0, w, x, y, w, h)
            var sum = 0L; var far = 0
            for (i in p.indices) {
                val dr = abs(Color.red(p[i]) - Color.red(q[i])); val dg = abs(Color.green(p[i]) - Color.green(q[i])); val db = abs(Color.blue(p[i]) - Color.blue(q[i]))
                sum += dr + dg + db
                if (maxOf(dr, dg, db) > 24) far++
            }
            return sum / 3.0 / p.size to far.toDouble() / p.size
        }
    }
}
