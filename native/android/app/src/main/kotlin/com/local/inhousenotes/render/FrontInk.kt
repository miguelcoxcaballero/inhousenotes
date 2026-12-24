package com.local.inhousenotes.render

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.Rect
import android.graphics.RectF
import android.hardware.HardwareBuffer
import android.os.Build
import android.util.Log
import android.view.SurfaceControl
import android.view.SurfaceView
import android.view.ViewGroup
import androidx.annotation.RequiresApi
import androidx.graphics.lowlatency.CanvasFrontBufferedRenderer
import com.local.inhousenotes.lab.Lab
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The stroke under the pen, drawn straight into the buffer on screen: it shows without waiting for the frame of the
 * window. The window draws the same ink in the same place, so nothing is missing if this surface is late, busy or not
 * there, and the surface goes only after the window has shown the finished stroke.
 */
@RequiresApi(29)
internal class FrontInk(private val parent: ViewGroup, private val presenter: Presenter) : Presenter.InkSink, CanvasFrontBufferedRenderer.Callback<FrontInk.Shot> {
    /** One state of the ink tile and where it is, px of the view. */
    class Shot(val tiles: TileSet, val at: RectF, val clip: RectF, val covers: List<RectF>) {
        private val open = AtomicBoolean(true)
        fun release() { if (open.compareAndSet(true, false)) tiles.release() }
    }

    private var view: SurfaceView? = null
    private var renderer: CanvasFrontBufferedRenderer<Shot>? = null
    private var broken = false
    private var live: CanvasEngine.Surface? = null
    private var tiles: TileSet? = null
    private var before: RectF? = null
    private var clip: RectF? = null
    private var generation = 0
    private var visible = false
    /** Bitmaps the GPU may still read. */
    private val recent = ArrayDeque<Shot>()
    private val sleep = Runnable { close() }
    /** Shots handed to the front buffer, for the tests. */
    @Volatile var shown = 0
        private set

    /** The pen is near: have the surface ready before it touches. */
    fun warm() {
        parent.removeCallbacks(sleep)
        parent.postDelayed(sleep, IDLE_MS)
        if (broken || view != null) return
        try {
            val v = SurfaceView(parent.context)
            v.setZOrderOnTop(true)
            v.holder.setFormat(PixelFormat.TRANSPARENT)
            v.importantForAccessibility = android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO
            v.isFocusable = false
            parent.addView(v, 0, ViewGroup.LayoutParams(-1, -1))
            view = v
            renderer = CanvasFrontBufferedRenderer(v, this)
        } catch (e: RuntimeException) { fail(e) }
    }

    fun close() {
        parent.removeCallbacks(sleep)
        val r = renderer; val v = view
        renderer = null; view = null; live = null; tiles = null; visible = false
        generation++
        try { r?.release(true) } catch (e: RuntimeException) { Log.w("ihn", "front ink", e) }
        if (v != null) parent.removeView(v)
        while (recent.isNotEmpty()) recent.removeFirst().release()
    }
    private fun fail(e: Throwable) { Log.w("ihn", "front ink is off", e); broken = true; close() }

    // UI thread, right after the stream was replayed.
    override fun changed(s: CanvasEngine.Surface, tiles: TileSet) {
        if (s.key and LIVE == 0) return
        live = s
    }
    override fun moved() { if (live != null) submit() }

    private fun submit() {
        val s = live ?: return
        val r = renderer ?: return
        val now = s.front
        val at = if (now.blank) null else presenter.locate(s.key)
        if (at == null) return end()
        if (!r.isValid()) return
        val place = presenter.visible(s.key, at) ?: return end()
        if (visible && now === tiles && at == before && place.first == clip) return
        tiles = now; before = at; clip = place.first
        generation++
        visible = true
        parent.removeCallbacks(sleep); parent.postDelayed(sleep, IDLE_MS)
        val shot = Shot(now.retain(), at, place.first, place.second)
        recent += shot
        while (recent.size > KEEP) recent.removeFirst().release()
        try { r.renderFrontBufferedLayer(shot); shown++; Lab.ink() } catch (e: RuntimeException) { fail(e) }
    }

    /** The stroke belongs to the page now. The window shows it one frame after its commit. */
    private fun end() {
        live = null; tiles = null
        if (!visible) return
        visible = false
        val g = ++generation
        parent.viewTreeObserver.registerFrameCommitCallback { parent.postOnAnimation { parent.postOnAnimation { if (g == generation) clear() } } }
        parent.invalidate()
    }
    private fun clear() {
        last.setEmpty()
        try { renderer?.clear() } catch (e: RuntimeException) { fail(e) }
        while (recent.isNotEmpty()) recent.removeFirst().release()
    }

    // The renderer's thread.
    private val last = Rect()
    private val box = Rect()
    private val erase = Paint().apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR) }
    private val copy = Paint(Paint.FILTER_BITMAP_FLAG).apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC) }

    override fun onDrawFrontBufferedLayer(canvas: Canvas, bufferWidth: Int, bufferHeight: Int, param: Shot) {
        try {
            param.at.roundOut(box)
            // What the tile leaves behind when it follows the pen, and what is below it now.
            if (!last.isEmpty && last != box) canvas.drawRect(last, erase)
            canvas.drawRect(box, erase)
            last.set(box)
            val t = param.tiles
            canvas.clipRect(param.clip)
            for (c in param.covers) canvas.clipOutRect(c)
            canvas.translate(param.at.left, param.at.top)
            canvas.scale(param.at.width() / t.w, param.at.height() / t.h)
            t.draw(canvas, copy)
        } catch (e: RuntimeException) { Log.w("ihn", "front ink", e) }
    }
    override fun onDrawMultiBufferedLayer(canvas: Canvas, bufferWidth: Int, bufferHeight: Int, params: Collection<Shot>) {}

    companion object {
        /** `ihn-native` marks the canvases of `data-live-ink` with this bit. */
        const val LIVE = 1 shl 31
        private const val KEEP = 4
        private const val IDLE_MS = 20_000L

        /** Only where the display can show a buffer while it is written: elsewhere the window is as fast. */
        fun supported(): Boolean = Build.VERSION.SDK_INT >= 33 && try {
            HardwareBuffer.isSupported(1, 1, HardwareBuffer.RGBA_8888, 1, HardwareBuffer.USAGE_FRONT_BUFFER or HardwareBuffer.USAGE_COMPOSER_OVERLAY or HardwareBuffer.USAGE_GPU_COLOR_OUTPUT or HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE)
        } catch (_: RuntimeException) { false }
    }
}
