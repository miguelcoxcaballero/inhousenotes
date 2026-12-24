package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.BlendMode
import android.graphics.Canvas
import android.graphics.ColorMatrixColorFilter
import android.graphics.DashPathEffect
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Picture
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.os.Build
import java.util.BitSet
import kotlin.math.PI
import kotlin.math.max
import kotlin.math.min

/**
 * The `CanvasRenderingContext2D` of one surface. Raster threads only, one job at a time. Commands are recorded once and
 * then played into every tile they touch, so a small stroke on a large page copies and uploads only its own squares.
 */
internal class Context2D(private val pool: TilePool, private val fonts: Fonts, private val helpers: Helpers) {
    /** Runs `n` independent parts, possibly on several threads; returns when all are done. */
    fun interface Helpers { fun run(n: Int, part: (Int) -> Unit) }

    private class State {
        val m = Matrix()
        var fill = BLACK; var fillShader: Shader? = null
        var stroke = BLACK
        var width = 1f; var cap = Paint.Cap.BUTT; var join = Paint.Join.MITER; var dash: FloatArray? = null
        var alpha = 1f; var composite = 0
        var filter: android.graphics.ColorMatrix? = null
        var shadow = 0; var blur = 0f
        var font = Css.Font(Fonts.SYSTEM, 400, false, 10f)
        var align = Paint.Align.LEFT; var baseline = "alphabetic"
        /** Clips added at this level, in canvas px; and the bounds of all clips in force. */
        val clips = ArrayList<Path>(0)
        var clip: RectF? = null

        fun copy() = State().also {
            it.m.set(m); it.fill = fill; it.fillShader = fillShader; it.stroke = stroke; it.width = width; it.cap = cap; it.join = join
            it.dash = dash; it.alpha = alpha; it.composite = composite; it.filter = filter; it.shadow = shadow; it.blur = blur
            it.font = font; it.align = align; it.baseline = baseline; it.clip = clip
        }
    }

    /** The pixels after the last finished job. This object owns one reference. */
    var tiles = TileSet.EMPTY
        private set

    private val stack = arrayListOf(State())
    private val s: State get() = stack[stack.size - 1]
    private var w = 0
    private var h = 0
    private val fillPaint = Paint()
    private val strokePaint = Paint()
    private var stale = true

    private var path = Path()
    private var pl = Float.MAX_VALUE; private var pt = Float.MAX_VALUE; private var pr = -Float.MAX_VALUE; private var pb = -Float.MAX_VALUE

    // The running job.
    private var picture: Picture? = null
    private var single: Bitmap? = null
    private var c: Canvas? = null
    private var keep = true
    private val drawn = BitSet(); private val erased = BitSet(); private val wiped = BitSet()

    // ---------------------------------------------------------------------------------------------- job
    private fun canvas(): Canvas = c ?: run {
        val out = if (w <= TileSet.SIZE && h <= TileSet.SIZE) {
            val b = pool.obtain(max(1, w), max(1, h))
            if (keep) tiles.tiles.firstOrNull()?.let { Canvas(b).drawBitmap(it.bitmap, 0f, 0f, TileSet.SRC) }
            single = b
            Canvas(b)
        } else Picture().let { picture = it; it.beginRecording(w, h) }
        c = out
        // Put the state left by earlier jobs back on the fresh canvas.
        for (i in stack.indices) {
            val st = stack[i]
            out.setMatrix(null)
            for (clip in st.clips) out.clipPath(clip)
            out.setMatrix(st.m)
            if (i < stack.size - 1) out.save()
        }
        out
    }

    /** Drops what was recorded so far: the whole canvas is transparent now. */
    private fun restart() {
        picture?.endRecording()
        picture = null
        single?.let { pool.recycle(it) }
        single = null
        c = null
        keep = false
        drawn.clear(); erased.clear(); wiped.clear()
    }

    /** Ends the job: paints the touched tiles and returns the new state with a reference for the caller. */
    fun finish(): TileSet {
        val p = picture
        if (c == null && keep) return tiles.retain()
        p?.endRecording()
        val old = tiles
        val next = arrayOfNulls<Tile>(TileSet.count(w) * TileSet.count(h))
        if (keep) for (i in next.indices) next[i] = old.tiles[i]
        val one = single
        if (one != null) {
            if (next.isNotEmpty() && (drawn.get(0) || (keep && old.tiles[0] != null))) next[0] = Tile(one, pool) else { pool.recycle(one); if (next.isNotEmpty()) next[0] = null }
        } else if (p != null) {
            val todo = ArrayList<Int>()
            for (i in next.indices) {
                if (!drawn.get(i) && !erased.get(i) && !wiped.get(i)) continue
                val base = if (wiped.get(i)) null else next[i]
                if (base == null && !drawn.get(i)) next[i] = null else todo += i
            }
            val cols = TileSet.count(w)
            helpers.run(todo.size) { k ->
                val i = todo[k]
                val x = i % cols * TileSet.SIZE; val y = i / cols * TileSet.SIZE
                val b = pool.obtain(min(TileSet.SIZE, w - x), min(TileSet.SIZE, h - y))
                val out = Canvas(b)
                if (!wiped.get(i)) next[i]?.let { out.drawBitmap(it.bitmap, 0f, 0f, TileSet.SRC) }
                out.translate(-x.toFloat(), -y.toFloat())
                p.draw(out)
                synchronized(next) { next[i] = Tile(b, pool) }
            }
        }
        val out = TileSet(w, h, next)
        for (t in next) if (t != null && t in old.tiles) t.retain()
        old.release()
        tiles = out
        picture = null; single = null; c = null; keep = true
        drawn.clear(); erased.clear(); wiped.clear()
        return out.retain()
    }

    fun drop() { restart(); keep = true; tiles.release(); tiles = TileSet.EMPTY }

    /** `canvas.width = …` / `canvas.height = …`: clears the pixels and resets the context, also with the same value. */
    fun resize(nw: Int, nh: Int) {
        restart()
        w = nw; h = nh
        stack.clear(); stack += State()
        stale = true
        beginPath()
    }
    val width: Int get() = w
    val height: Int get() = h

    // -------------------------------------------------------------------------------------------- damage
    private val box = RectF()

    /** Notes that `box` (user space) is painted; false when it cannot be visible. */
    private fun touch(set: BitSet, l: Float, t: Float, r: Float, b: Float): Boolean {
        box.set(l, t, r, b)
        s.m.mapRect(box)
        if (s.blur > 0 && s.shadow ushr 24 != 0) box.inset(-s.blur * 1.5f, -s.blur * 1.5f)
        box.inset(-1f, -1f)
        s.clip?.let { if (!box.intersect(it)) return false }
        if (!box.intersect(0f, 0f, w.toFloat(), h.toFloat())) return false
        val cols = TileSet.count(w)
        val x0 = (box.left / TileSet.SIZE).toInt(); val x1 = min(cols - 1, (box.right / TileSet.SIZE).toInt())
        val y0 = (box.top / TileSet.SIZE).toInt(); val y1 = min(TileSet.count(h) - 1, (box.bottom / TileSet.SIZE).toInt())
        for (y in y0..y1) set.set(y * cols + x0, y * cols + x1 + 1)
        return true
    }

    private fun mark(l: Float, t: Float, r: Float, b: Float): Boolean = touch(if (s.composite == DESTINATION_OUT) erased else drawn, l, t, r, b)

    // --------------------------------------------------------------------------------------------- state
    fun save() { canvas().save(); stack += s.copy() }
    fun restore() {
        if (stack.size == 1) return
        canvas().restore()
        transform { stack.removeAt(stack.size - 1) }
        stale = true
    }

    /** The current path stays where it is on the canvas when the transform changes (HTML canvas semantics). */
    private inline fun transform(change: () -> Unit) {
        if (path.isEmpty) change() else {
            val m = Matrix(s.m)
            change()
            val back = Matrix()
            if (s.m != m && s.m.invert(back)) {
                back.preConcat(m)
                path.transform(back)
                @Suppress("DEPRECATION") path.computeBounds(box, true)
                pl = box.left; pt = box.top; pr = box.right; pb = box.bottom
            }
        }
        c?.setMatrix(s.m)
        if (s.blur > 0) stale = true
    }
    private val nine = FloatArray(9).also { it[8] = 1f }
    fun setTransform(a: Double, b: Double, cc: Double, d: Double, e: Double, f: Double) = transform {
        nine[0] = a.toFloat(); nine[1] = cc.toFloat(); nine[2] = e.toFloat(); nine[3] = b.toFloat(); nine[4] = d.toFloat(); nine[5] = f.toFloat()
        s.m.setValues(nine)
    }
    fun scale(x: Double, y: Double) = transform { s.m.preScale(x.toFloat(), y.toFloat()) }
    fun translate(x: Double, y: Double) = transform { s.m.preTranslate(x.toFloat(), y.toFloat()) }
    fun rotate(a: Double) = transform { s.m.preRotate(Math.toDegrees(a).toFloat()) }

    fun fillStyle(v: Int) { s.fill = v; s.fillShader = null; stale = true }
    fun strokeStyle(v: Int) { s.stroke = v; stale = true }
    fun lineWidth(v: Double) { if (v > 0 && v.isFinite()) { s.width = v.toFloat(); stale = true } }
    fun lineCap(v: Int) { s.cap = when (v) { 1 -> Paint.Cap.ROUND; 2 -> Paint.Cap.SQUARE; else -> Paint.Cap.BUTT }; stale = true }
    fun lineJoin(v: Int) { s.join = when (v) { 0 -> Paint.Join.ROUND; 2 -> Paint.Join.BEVEL; else -> Paint.Join.MITER }; stale = true }
    fun globalAlpha(v: Double) { if (v in 0.0..1.0) { s.alpha = v.toFloat(); stale = true } }
    fun composite(v: Int) { s.composite = v; stale = true }
    fun lineDash(v: FloatArray) { s.dash = if (v.isEmpty() || v.any { it < 0 } || v.all { it == 0f }) null else if (v.size % 2 == 0) v else v + v; stale = true }
    fun filter(v: String) { s.filter = Css.filter(v); stale = true }
    fun shadowColor(v: Int) { s.shadow = v; stale = true }
    fun shadowBlur(v: Double) { if (v >= 0) { s.blur = v.toFloat(); stale = true } }
    fun font(v: String) { Css.font(v)?.let { s.font = it } }
    fun textAlign(v: String) { s.align = when (v) { "center" -> Paint.Align.CENTER; "right", "end" -> Paint.Align.RIGHT; else -> Paint.Align.LEFT } }
    fun textBaseline(v: String) { s.baseline = v }

    fun radialFill(x0: Float, y0: Float, r0: Float, x1: Float, y1: Float, r1: Float, stops: FloatArray, stopColors: IntArray) {
        val (at, colors) = straight(stops, stopColors)
        stale = true
        s.fill = if (colors.isEmpty()) 0 else colors.last()
        s.fillShader = when {
            colors.size < 2 -> null
            Build.VERSION.SDK_INT >= 31 && (r0 > 0 || x0 != x1 || y0 != y1) -> RadialGradient(x0, y0, max(0f, r0), x1, y1, max(1e-4f, r1), colors.map { android.graphics.Color.pack(it) }.toLongArray(), at, Shader.TileMode.CLAMP)
            r1 > 0 -> RadialGradient(x1, y1, r1, colors, at, Shader.TileMode.CLAMP)
            else -> null
        }
    }

    /** Canvas gradients blend colours that are not premultiplied, Android's are: more stops hide the difference. */
    private fun straight(at: FloatArray, c: IntArray): Pair<FloatArray, IntArray> {
        if (c.size < 2 || c.all { it ushr 24 == c[0] ushr 24 }) return at to c
        val a = ArrayList<Float>(); val k = ArrayList<Int>()
        for (i in 0 until c.size - 1) for (j in 0 until 16) {
            val t = j / 16f
            a += at[i] + (at[i + 1] - at[i]) * t
            fun mix(shift: Int) = ((c[i] ushr shift and 255) * (1 - t) + (c[i + 1] ushr shift and 255) * t + 0.5f).toInt() shl shift
            k += mix(24) or mix(16) or mix(8) or mix(0)
        }
        a += at.last(); k += c.last()
        return a.toFloatArray() to k.toIntArray()
    }

    private fun paints() {
        if (!stale) return
        stale = false
        style(fillPaint, s.fill, Paint.Style.FILL)
        s.fillShader?.let { fillPaint.shader = it; fillPaint.alpha = (s.alpha * 255 + 0.5f).toInt() }
        style(strokePaint, s.stroke, Paint.Style.STROKE)
        strokePaint.strokeWidth = s.width
        strokePaint.strokeCap = s.cap
        strokePaint.strokeJoin = s.join
        strokePaint.strokeMiter = 10f
        strokePaint.pathEffect = s.dash?.let { DashPathEffect(it, 0f) }
    }
    private fun style(p: Paint, argb: Int, kind: Paint.Style) {
        p.reset()
        p.isAntiAlias = true
        p.isFilterBitmap = true
        p.isDither = false
        p.style = kind
        p.color = argb
        p.alpha = ((argb ushr 24) * s.alpha + 0.5f).toInt()
        mode(p)
    }
    private fun mode(p: Paint) {
        when (s.composite) {
            MULTIPLY -> if (Build.VERSION.SDK_INT >= 29) p.blendMode = BlendMode.MULTIPLY
                // The old MULTIPLY erases transparent pixels; DARKEN handles alpha like CSS and equals it over opaque ink.
                else p.xfermode = PorterDuffXfermode(PorterDuff.Mode.DARKEN)
            DESTINATION_OUT -> p.xfermode = PorterDuffXfermode(PorterDuff.Mode.DST_OUT)
        }
        s.filter?.let { p.colorFilter = ColorMatrixColorFilter(it) }
        // Canvas shadows blur in canvas px, whatever the transform.
        if (s.shadow ushr 24 != 0 && s.blur > 0) ShadowItem.sigmaRadius(s.blur / 2 / max(1e-3f, s.m.mapRadius(1f)))?.let { p.setShadowLayer(it, 0f, 0f, s.shadow) }
    }

    // --------------------------------------------------------------------------------------------- paths
    fun beginPath() {
        path.rewind()
        pl = Float.MAX_VALUE; pt = Float.MAX_VALUE; pr = -Float.MAX_VALUE; pb = -Float.MAX_VALUE
    }
    private fun grow(x: Float, y: Float) { if (x < pl) pl = x; if (x > pr) pr = x; if (y < pt) pt = y; if (y > pb) pb = y }
    fun moveTo(x: Float, y: Float) { path.moveTo(x, y); grow(x, y) }
    fun lineTo(x: Float, y: Float) { if (path.isEmpty) path.moveTo(x, y) else path.lineTo(x, y); grow(x, y) }
    fun bezierTo(a: Float, b: Float, cx: Float, d: Float, x: Float, y: Float) {
        if (path.isEmpty) path.moveTo(a, b)
        path.cubicTo(a, b, cx, d, x, y); grow(a, b); grow(cx, d); grow(x, y)
    }
    fun quadTo(a: Float, b: Float, x: Float, y: Float) { if (path.isEmpty) path.moveTo(a, b); path.quadTo(a, b, x, y); grow(a, b); grow(x, y) }
    fun arc(x: Float, y: Float, r: Float, a0: Double, a1: Double) { arc(path, x, y, r, a0, a1); grow(x - r, y - r); grow(x + r, y + r) }
    fun rect(x: Float, y: Float, rw: Float, rh: Float) { rect(path, x, y, rw, rh); grow(x, y); grow(x + rw, y + rh) }
    fun roundRect(x: Float, y: Float, rw: Float, rh: Float, r: Float) { roundRect(path, x, y, rw, rh, r); grow(x, y); grow(x + rw, y + rh) }
    fun closePath() { if (!path.isEmpty) path.close() }

    fun clip() {
        val device = Path(path).apply { transform(s.m) }
        canvas().clipPath(path)
        s.clips += device
        val r = RectF()
        @Suppress("DEPRECATION") device.computeBounds(r, true)
        s.clip?.let { if (!r.intersect(it)) r.setEmpty() }
        s.clip = r
    }

    private fun reach(): Float = s.width * if (s.join == Paint.Join.MITER) 5f else if (s.cap == Paint.Cap.SQUARE) 0.75f else 0.5f
    fun fill() { if (!path.isEmpty) { paints(); if (mark(pl, pt, pr, pb)) canvas().drawPath(path, fillPaint) } }
    fun stroke() { if (!path.isEmpty) { paints(); val k = reach(); if (mark(pl - k, pt - k, pr + k, pb + k)) canvas().drawPath(path, strokePaint) } }
    fun fill(p: Shape) { paints(); if (mark(p.box.left, p.box.top, p.box.right, p.box.bottom)) canvas().drawPath(p.path, fillPaint) }
    fun stroke(p: Shape) {
        paints()
        val k = reach()
        if (mark(p.box.left - k, p.box.top - k, p.box.right + k, p.box.bottom + k)) canvas().drawPath(p.path, strokePaint)
    }

    // -------------------------------------------------------------------------------------------- pixels
    fun clearRect(x: Float, y: Float, rw: Float, rh: Float) {
        box.set(min(x, x + rw), min(y, y + rh), max(x, x + rw), max(y, y + rh))
        val exact = s.m.mapRect(box)
        if (exact && s.clip == null && box.left <= 0 && box.top <= 0 && box.right >= w && box.bottom >= h) return restart()
        if (!touch(erased, min(x, x + rw), min(y, y + rh), max(x, x + rw), max(y, y + rh))) return
        if (w > TileSet.SIZE || h > TileSet.SIZE) wipe(x, y, rw, rh)
        canvas().drawRect(x, y, x + rw, y + rh, CLEAR)
    }
    /** Tiles entirely inside the cleared rectangle need no pixels of their own any more. */
    private fun wipe(x: Float, y: Float, rw: Float, rh: Float) {
        if (s.clip != null) return
        box.set(min(x, x + rw), min(y, y + rh), max(x, x + rw), max(y, y + rh))
        if (!s.m.mapRect(box)) return
        val cols = TileSet.count(w)
        for (i in 0 until cols * TileSet.count(h)) {
            val l = i % cols * TileSet.SIZE; val t = i / cols * TileSet.SIZE
            if (box.left <= l && box.top <= t && box.right >= min(w, l + TileSet.SIZE) && box.bottom >= min(h, t + TileSet.SIZE)) { wiped.set(i); drawn.clear(i) }
        }
    }
    fun fillRect(x: Float, y: Float, rw: Float, rh: Float) { paints(); if (rw != 0f && rh != 0f && mark(min(x, x + rw), min(y, y + rh), max(x, x + rw), max(y, y + rh))) canvas().drawRect(min(x, x + rw), min(y, y + rh), max(x, x + rw), max(y, y + rh), fillPaint) }
    fun strokeRect(x: Float, y: Float, rw: Float, rh: Float) { paints(); val k = reach(); if (mark(x - k, y - k, x + rw + k, y + rh + k)) canvas().drawRect(x, y, x + rw, y + rh, strokePaint) }

    fun fillText(text: String, x: Float, y: Float) {
        paints()
        val p = Paint(fillPaint)
        val f = s.font
        fonts.apply(p, f.family, f.weight, f.italic, f.size, 0f)
        p.textAlign = s.align
        val fm = p.fontMetrics
        val dy = when (s.baseline) { "middle" -> -(fm.ascent + fm.descent) / 2; "top", "hanging" -> -fm.ascent; "bottom", "ideographic" -> -fm.descent; else -> 0f }
        val tw = p.measureText(text)
        if (mark(x - tw - f.size, y - f.size * 2, x + tw + f.size, y + f.size * 2)) canvas().drawText(text, x, y + dy, p)
    }

    private fun imagePaint() = Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG).apply { alpha = (s.alpha * 255 + 0.5f).toInt(); mode(this) }

    /** An image could not be decoded for the last drawing. */
    var missing = false
    fun drawImage(image: CanvasImage, a: FloatArray) {
        val (src, dst) = place(a, image.width.toFloat(), image.height.toFloat()) ?: return
        if (!mark(dst.left, dst.top, dst.right, dst.bottom)) return
        val m = Matrix().apply { setRectToRect(src, dst, Matrix.ScaleToFit.FILL) }
        val b = image.pixels(max(dst.width() / src.width(), dst.height() / src.height()) * s.m.mapRadius(1f)) ?: run { missing = true; return }
        val out = canvas()
        val n = out.save()
        out.clipRect(dst)
        out.concat(m)
        out.scale(image.width.toFloat() / b.width, image.height.toFloat() / b.height)
        out.drawBitmap(b, 0f, 0f, imagePaint())
        out.restoreToCount(n)
    }

    /** `drawImage(canvas, …)`. The tiles stay alive: the caller holds a reference until this job has finished. */
    fun drawSurface(from: TileSet, a: FloatArray) {
        if (from.w == 0 || from.h == 0) return
        val (src, dst) = place(a, from.w.toFloat(), from.h.toFloat()) ?: return
        if (from.blank || !mark(dst.left, dst.top, dst.right, dst.bottom)) return
        val x = src.left.toInt(); val y = src.top.toInt()
        val whole = from.tiles.size == 1 || (src.width() == dst.width() && src.height() == dst.height() && s.m.isIdentity)
        val out = canvas()
        val n = out.save()
        out.clipRect(dst)
        out.concat(Matrix().apply { setRectToRect(src, dst, Matrix.ScaleToFit.FILL) })
        val p = imagePaint()
        if (whole) from.draw(out, p)
        else {
            // Scaled reads across a tile edge would blend with nothing: join the needed part first.
            val rw = min(from.w - x, kotlin.math.ceil(src.right).toInt() - x); val rh = min(from.h - y, kotlin.math.ceil(src.bottom).toInt() - y)
            if (rw > 0 && rh > 0) out.drawBitmap(from.region(x, y, rw, rh), x.toFloat(), y.toFloat(), p)
        }
        out.restoreToCount(n)
    }

    private fun place(a: FloatArray, iw: Float, ih: Float): Pair<RectF, RectF>? {
        val src = if (a.size == 8) RectF(a[0], a[1], a[0] + a[2], a[1] + a[3]) else RectF(0f, 0f, iw, ih)
        val o = if (a.size == 8) 4 else 0
        val dst = RectF(a[o], a[o + 1], a[o] + if (a.size == 2) iw else a[o + 2], a[o + 1] + if (a.size == 2) ih else a[o + 3])
        if (src.isEmpty || dst.isEmpty) return null
        // The part outside the image paints nothing and shrinks the destination alike.
        val m = Matrix().apply { setRectToRect(src, dst, Matrix.ScaleToFit.FILL) }
        if (!src.intersect(0f, 0f, iw, ih)) return null
        m.mapRect(dst, src)
        return src to dst
    }

    companion object {
        private const val BLACK = 0xff000000.toInt()
        const val MULTIPLY = 1
        const val DESTINATION_OUT = 2
        private val CLEAR = Paint().apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR); isAntiAlias = true }

        fun arc(p: Path, x: Float, y: Float, r: Float, a0: Double, a1: Double) {
            if (!(r >= 0)) return
            val o = RectF(x - r, y - r, x + r, y + r)
            val from = Math.toDegrees(a0).toFloat()
            var sweep = a1 - a0
            if (sweep >= 2 * PI) {
                // Android takes the sweep modulo 360°: a full circle needs two halves.
                p.arcTo(o, from, 180f, p.isEmpty)
                p.arcTo(o, from + 180f, 180f, false)
                return
            }
            if (sweep < 0) sweep = sweep % (2 * PI) + 2 * PI
            p.arcTo(o, from, Math.toDegrees(sweep).toFloat(), p.isEmpty)
        }
        fun rect(p: Path, x: Float, y: Float, w: Float, h: Float) { p.moveTo(x, y); p.lineTo(x + w, y); p.lineTo(x + w, y + h); p.lineTo(x, y + h); p.close() }
        fun roundRect(p: Path, x: Float, y: Float, w: Float, h: Float, r: Float) {
            val k = max(0f, min(r, min(w, h) / 2))
            p.addRoundRect(RectF(x, y, x + w, y + h), k, k, Path.Direction.CW)
        }
    }

    /** A `Path2D` with its bounds. */
    class Shape(val path: Path) {
        val box = RectF().also { @Suppress("DEPRECATION") path.computeBounds(it, true) }
    }
}
