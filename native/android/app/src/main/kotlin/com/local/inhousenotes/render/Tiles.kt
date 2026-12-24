package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import java.util.concurrent.atomic.AtomicInteger

/** Pixels of one square of a canvas. Immutable once published: a later paint writes to a copy (no tearing, no locks). */
internal class Tile(val bitmap: Bitmap, private val pool: TilePool) {
    private val refs = AtomicInteger(1)
    fun retain() = apply { refs.incrementAndGet() }
    fun release() { if (refs.decrementAndGet() == 0) pool.recycle(bitmap) }
}

/**
 * Bitmaps of dropped tiles. A freed tile may still be part of the display list on screen, so it is reused only after
 * the frame that replaced it was drawn ([frameDrawn]).
 */
internal class TilePool(private val limit: Long) {
    private val free = ArrayList<Bitmap>()
    private var bytes = 0L
    private val retired = ArrayList<Bitmap>()
    private val live = java.util.concurrent.atomic.AtomicLong()
    /** Bytes of every tile bitmap handed out and not returned. */
    val liveBytes: Long get() = live.get()

    fun obtain(w: Int, h: Int): Bitmap {
        val b = synchronized(this) {
            free.indexOfLast { it.width == w && it.height == h }.takeIf { it >= 0 }?.let { i -> free.removeAt(i).also { bytes -= it.allocationByteCount } }
        }
        live.addAndGet(4L * w * h)
        return b?.apply { eraseColor(0) } ?: Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
    }

    @Synchronized fun recycle(b: Bitmap) {
        live.addAndGet(-b.allocationByteCount.toLong())
        retired += b
        // Nothing is drawn while the window is hidden: do not hoard.
        if (retired.size > 64) { retired.forEach { it.recycle() }; retired.clear() }
    }

    @Synchronized fun frameDrawn() {
        for (b in retired) {
            if (bytes + b.allocationByteCount <= limit) { free += b; bytes += b.allocationByteCount } else b.recycle()
        }
        retired.clear()
    }

    @Synchronized fun trim() { free.forEach { it.recycle() }; free.clear(); bytes = 0 }
}

/** One state of a canvas: its size and the tiles that are not fully transparent. */
internal class TileSet(val w: Int, val h: Int, val tiles: Array<Tile?>) {
    val cols = count(w)
    fun retain() = apply { for (t in tiles) t?.retain() }
    fun release() { for (t in tiles) t?.release() }
    val blank: Boolean get() = tiles.all { it == null }
    fun left(i: Int) = i % cols * SIZE
    fun top(i: Int) = i / cols * SIZE

    /** Draws at 1 canvas px = 1 unit. Without antialiased edges neighbouring tiles neither overlap nor leave a gap. */
    fun draw(c: Canvas, p: Paint = COPY) {
        for (i in tiles.indices) tiles[i]?.let { c.drawBitmap(it.bitmap, left(i).toFloat(), top(i).toFloat(), p) }
    }

    /** All pixels of the region in one bitmap (scaled reads and encoders need them together). */
    fun region(x: Int, y: Int, rw: Int, rh: Int): Bitmap {
        val b = Bitmap.createBitmap(rw, rh, Bitmap.Config.ARGB_8888)
        val c = Canvas(b)
        c.translate(-x.toFloat(), -y.toFloat())
        draw(c, SRC)
        return b
    }

    companion object {
        const val SIZE = 512
        val EMPTY = TileSet(0, 0, emptyArray())
        fun count(px: Int) = (px + SIZE - 1) / SIZE
        fun blank(w: Int, h: Int) = TileSet(w, h, arrayOfNulls(count(w) * count(h)))
        val COPY = Paint(Paint.FILTER_BITMAP_FLAG)
        val SRC = Paint().apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC) }
    }
}
