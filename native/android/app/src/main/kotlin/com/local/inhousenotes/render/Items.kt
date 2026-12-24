package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.BlurMaskFilter
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.RectF
import android.graphics.Region
import android.graphics.Shader
import android.os.Build
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.round

/** What display items need from the tree that owns them. */
interface ItemHost {
    fun child(canvas: Canvas, layer: Int)
    /** Draws the canvas element `key` into `dst`. */
    fun surface(canvas: Canvas, key: Int, dst: RectF)
    fun image(id: Int): Bitmap?
}

/** One decoded display list item, in device px. Drawn once into a RenderNode, or on every frame where there are none. */
internal abstract class Item {
    abstract fun draw(c: Canvas, h: ItemHost)
    /** Grows `out` by everything this item may paint. */
    open fun bounds(out: Bounds) {}
    /** Opens a canvas state that a [RestoreItem] closes. */
    open val opens: Boolean get() = false
}

/** An accumulating rectangle; empty until the first [add]. */
class Bounds {
    var l = Float.MAX_VALUE; var t = Float.MAX_VALUE; var r = -Float.MAX_VALUE; var b = -Float.MAX_VALUE
    val empty: Boolean get() = l > r || t > b
    fun reset() { l = Float.MAX_VALUE; t = Float.MAX_VALUE; r = -Float.MAX_VALUE; b = -Float.MAX_VALUE }
    fun add(x0: Float, y0: Float, x1: Float, y1: Float) {
        if (x0 < l) l = x0
        if (y0 < t) t = y0
        if (x1 > r) r = x1
        if (y1 > b) b = y1
    }
    fun add(o: RectF, by: Float = 0f) = add(o.left - by, o.top - by, o.right + by, o.bottom + by)
    fun rect() = if (empty) RectF() else RectF(l, t, r, b)
}

/** A rectangle with CSS corner radii (`rx, ry` of top-left, top-right, bottom-right, bottom-left). */
internal class RRect(val rect: RectF, val radii: FloatArray) {
    val plain = radii.all { it <= 0f }
    /** All corners share one radius pair: the platform's direct call applies. */
    val uniform = (2 until 8).all { radii[it] == radii[it % 2] }
    val path: Path by lazy { Path().apply { addRoundRect(rect, radii, Path.Direction.CW) } }

    /** Whether `r` lies inside, but for corners of a small radius and rounding. */
    fun holds(r: RectF) = r.left >= rect.left - .5f && r.top >= rect.top - .5f && r.right <= rect.right + .5f && r.bottom <= rect.bottom + .5f &&
        (plain || radii.max() <= minOf(r.width(), r.height()) / 4)

    fun draw(c: Canvas, p: Paint) {
        if (plain) c.drawRect(rect, p) else if (uniform) c.drawRoundRect(rect, radii[0], radii[1], p) else c.drawPath(path, p)
    }
    fun clip(c: Canvas) { if (plain) c.clipRect(rect) else c.clipPath(path) }
    @Suppress("DEPRECATION")
    fun clipOut(c: Canvas) {
        if (Build.VERSION.SDK_INT >= 26) { if (plain) c.clipOutRect(rect) else c.clipOutPath(path) }
        else if (plain) c.clipRect(rect, Region.Op.DIFFERENCE) else c.clipPath(path, Region.Op.DIFFERENCE)
    }
    /** The edge `by` px further in on each side (top, right, bottom, left), as CSS derives padding edges. */
    fun inset(top: Float, right: Float, bottom: Float, left: Float): RRect {
        val r = RectF(rect.left + left, rect.top + top, max(rect.left + left, rect.right - right), max(rect.top + top, rect.bottom - bottom))
        val q = radii
        return RRect(r, floatArrayOf(max(0f, q[0] - left), max(0f, q[1] - top), max(0f, q[2] - right), max(0f, q[3] - top),
            max(0f, q[4] - right), max(0f, q[5] - bottom), max(0f, q[6] - left), max(0f, q[7] - bottom)))
    }
    /** The shadow edge `by` px further out; small corners grow less so that sharp ones stay sharp (CSS Backgrounds §6.1.1). */
    fun spread(by: Float): RRect {
        if (by <= 0f) return inset(-by, -by, -by, -by)
        fun grow(r: Float) = if (r <= 0f) 0f else if (r >= by) r + by else r + by * (1 + (r / by - 1).let { it * it * it })
        return RRect(RectF(rect.left - by, rect.top - by, rect.right + by, rect.bottom + by), FloatArray(8) { grow(radii[it]) })
    }
}

/** A `paint` of the stream. Patterns resolve when drawn because their image may still be loading. */
internal class Fill(argb: Int) {
    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG).apply { color = argb }
    var image = 0
    private var tile: RectF? = null
    private var made: Bitmap? = null
    val solid: Boolean get() = paint.shader == null && image == 0 && paint.color ushr 24 == 255
    val visible: Boolean get() = paint.shader != null || image != 0 || paint.color ushr 24 != 0

    fun ready(h: ItemHost): Boolean {
        val t = tile ?: return true
        val b = h.image(image) ?: return false
        if (b !== made) {
            made = b
            paint.shader = BitmapShader(b, Shader.TileMode.REPEAT, Shader.TileMode.REPEAT).apply {
                setLocalMatrix(Matrix().apply { setRectToRect(RectF(0f, 0f, b.width.toFloat(), b.height.toFloat()), t, Matrix.ScaleToFit.FILL) })
            }
        }
        return true
    }

    companion object {
        fun linear(x0: Float, y0: Float, x1: Float, y1: Float, repeat: Boolean, at: FloatArray, colors: IntArray): Fill = when {
            colors.isEmpty() -> Fill(0)
            colors.size == 1 || (x0 == x1 && y0 == y1) -> Fill(colors.last())
            else -> Fill(0xff000000.toInt()).apply {
                paint.shader = LinearGradient(x0, y0, x1, y1, colors, at, if (repeat) Shader.TileMode.REPEAT else Shader.TileMode.CLAMP)
            }
        }
        fun pattern(image: Int, tile: RectF) = Fill(0xff000000.toInt()).apply { this.image = image; this.tile = tile }
    }
}

internal class RectItem(val shape: RRect, val fill: Fill) : Item() {
    override fun draw(c: Canvas, h: ItemHost) { if (fill.visible && fill.ready(h)) shape.draw(c, fill.paint) }
    override fun bounds(out: Bounds) = out.add(shape.rect)
}

internal class BorderItem(private val outer: RRect, private val w: FloatArray, private val colors: IntArray, private val style: Int) : Item() {
    private val p = Paint(Paint.ANTI_ALIAS_FLAG)
    private val inner = outer.inset(w[0], w[1], w[2], w[3])
    private val shown = (0..3).filter { w[it] > 0f && colors[it] ushr 24 != 0 }
    private val oneColor = shown.map { colors[it] }.distinct().size == 1 && (0..3).all { w[it] <= 0f || it in shown }
    private val ring: Path? by lazy {
        Path().apply {
            fillType = Path.FillType.EVEN_ODD
            addRoundRect(outer.rect, outer.radii, Path.Direction.CW)
            addRoundRect(inner.rect, inner.radii, Path.Direction.CW)
        }
    }
    private val sides = if (style == SOLID && !oneColor) shown.map { it to quad(it) } else emptyList()
    private val strokes = if (style != SOLID) dashes() else emptyList()

    override fun draw(c: Canvas, h: ItemHost) {
        if (shown.isEmpty()) return
        if (style != SOLID) { for ((path, paint) in strokes) c.drawPath(path, paint); return }
        if (oneColor) { p.color = colors[shown[0]]; ring(c); return }
        for ((i, side) in sides) {
            val s = c.save()
            c.clipPath(side)
            p.color = colors[i]
            ring(c)
            c.restoreToCount(s)
        }
    }

    private fun ring(c: Canvas) {
        if (outer.plain) {
            // Four rectangles are exact on every pixel grid and cheaper than an even-odd path.
            val o = outer.rect; val n = inner.rect
            if (w[0] > 0) c.drawRect(o.left, o.top, o.right, n.top, p)
            if (w[2] > 0) c.drawRect(o.left, n.bottom, o.right, o.bottom, p)
            if (w[3] > 0) c.drawRect(o.left, n.top, n.left, n.bottom, p)
            if (w[1] > 0) c.drawRect(n.right, n.top, o.right, n.bottom, p)
        } else if (Build.VERSION.SDK_INT >= 29 && !inner.rect.isEmpty) {
            c.drawDoubleRoundRect(outer.rect, outer.radii, inner.rect, inner.radii, p)
        } else c.drawPath(ring!!, p)
    }

    /** The part of the ring that belongs to one side: sides meet on the line between outer and inner corners. */
    private fun quad(i: Int): Path {
        val o = outer.rect; val n = inner.rect
        val cx = (n.left + n.right) / 2; val cy = (n.top + n.bottom) / 2
        fun corner(ox: Float, oy: Float, nx: Float, ny: Float): FloatArray {
            // Continue the mitre to the middle so that rounded inner corners stay covered.
            val dx = nx - ox; val dy = ny - oy
            if (dx == 0f || dy == 0f) return floatArrayOf(nx, ny)
            val k = minOf(abs((cx - ox) / dx), abs((cy - oy) / dy))
            return floatArrayOf(ox + dx * k, oy + dy * k)
        }
        val a = corner(o.left, o.top, n.left, n.top); val b = corner(o.right, o.top, n.right, n.top)
        val d = corner(o.right, o.bottom, n.right, n.bottom); val e = corner(o.left, o.bottom, n.left, n.bottom)
        val q = when (i) {
            0 -> floatArrayOf(o.left, o.top, o.right, o.top, b[0], b[1], a[0], a[1])
            1 -> floatArrayOf(o.right, o.top, o.right, o.bottom, d[0], d[1], b[0], b[1])
            2 -> floatArrayOf(o.right, o.bottom, o.left, o.bottom, e[0], e[1], d[0], d[1])
            else -> floatArrayOf(o.left, o.bottom, o.left, o.top, a[0], a[1], e[0], e[1])
        }
        return Path().apply { moveTo(q[0], q[1]); lineTo(q[2], q[3]); lineTo(q[4], q[5]); lineTo(q[6], q[7]); close() }
    }

    private fun stroke(i: Int, length: Float, closed: Boolean) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        this.style = Paint.Style.STROKE
        strokeWidth = w[i]
        color = colors[i]
        val dash: Float; val gap: Float
        if (this@BorderItem.style == DASHED) {
            dash = w[i] * if (w[i] >= 3) 2 else 3
            gap = gap(length, dash, w[i] * if (w[i] >= 3) 1 else 2, closed)
        } else if (w[i] <= 3f) {
            // Chrome draws fine dots as squares.
            dash = w[i]
            gap = gap(length, dash, w[i], closed)
        } else {
            dash = 0.001f
            // A hair less, so that the last dot is not lost to rounding.
            gap = gap(length, w[i], w[i], closed) + w[i] - 0.002f
            strokeCap = Paint.Cap.ROUND
        }
        if (gap > 0) pathEffect = DashPathEffect(floatArrayOf(dash, gap), 0f)
    }

    /** Chrome's `SelectBestDashGap`: whole dashes with the gap nearest to the nominal one. */
    private fun gap(length: Float, dash: Float, gap: Float, closed: Boolean): Float {
        val available = if (closed) length else length + gap
        val few = floor(available / (dash + gap)); val many = few + 1
        val fewGap = (length - few * dash) / (if (closed) few else few - 1)
        val manyGap = (length - many * dash) / (if (closed) many else many - 1)
        return if (manyGap <= 0 || abs(fewGap - gap) < abs(manyGap - gap)) fewGap else manyGap
    }

    private fun dashes(): List<Pair<Path, Paint>> {
        if (shown.isEmpty()) return emptyList()
        if (!outer.plain) {
            val mid = outer.inset(w[0] / 2, w[1] / 2, w[2] / 2, w[3] / 2)
            val length = android.graphics.PathMeasure(mid.path, true).length
            return listOf(mid.path to stroke(shown[0], length, true))
        }
        val o = outer.rect
        return shown.map { i ->
            val h = w[i] / 2
            // Round dots start half a dot inside, dashes at the very corner.
            val pad = if (style == DOTTED && w[i] > 3f) h else 0f
            val v = when (i) {
                0 -> floatArrayOf(o.left + pad, o.top + h, o.right - pad, o.top + h)
                1 -> floatArrayOf(o.right - h, o.top + pad, o.right - h, o.bottom - pad)
                2 -> floatArrayOf(o.left + pad, o.bottom - h, o.right - pad, o.bottom - h)
                else -> floatArrayOf(o.left + h, o.top + pad, o.left + h, o.bottom - pad)
            }
            val length = abs(v[2] - v[0]) + abs(v[3] - v[1]) + pad * 2
            Path().apply { moveTo(v[0], v[1]); lineTo(v[2], v[3]) } to stroke(i, length, false)
        }
    }

    override fun bounds(out: Bounds) = out.add(outer.rect)

    private companion object { const val SOLID = 0; const val DASHED = 1; const val DOTTED = 2 }
}

/** `box-shadow`. Chrome blurs with a Gaussian of sigma = blur / 2; [sigmaRadius] turns that into Android's radius. */
internal class ShadowItem(private val box: RRect, private val dx: Float, private val dy: Float, private val blur: Float, spread: Float, color: Int, private val inset: Boolean) : Item() {
    private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        this.color = color
        sigmaRadius(blur / 2)?.let { maskFilter = BlurMaskFilter(it, BlurMaskFilter.Blur.NORMAL) }
    }
    private val shape: RRect = box.spread(if (inset) -spread else spread).let { s ->
        RRect(RectF(s.rect).apply { offset(dx, dy) }, s.radii)
    }
    private val reach = blur * 1.5f + 2
    /** Under a rounded, antialiased edge the shadow continues one pixel so that no light seam shows. */
    private val hole = if (box.plain) box else box.inset(1f, 1f, 1f, 1f)
    private val frame: Path? = if (!inset) null else Path().apply {
        fillType = Path.FillType.EVEN_ODD
        val far = reach + abs(dx) + abs(dy) + abs(spread)
        addRect(RectF(box.rect).apply { inset(-far, -far) }, Path.Direction.CW)
        if (!shape.rect.isEmpty) addRoundRect(shape.rect, shape.radii, Path.Direction.CW)
    }
    private var baked: Baked? = null

    override fun draw(c: Canvas, h: ItemHost) {
        if (p.color ushr 24 == 0) return
        val s = c.save()
        if (inset) box.clip(c) else hole.clipOut(c)
        if (p.maskFilter != null && c.isHardwareAccelerated && Build.VERSION.SDK_INT < 28) bake().draw(c)
        else if (inset) c.drawPath(frame!!, p) else shape.draw(c, p)
        c.restoreToCount(s)
    }

    override fun bounds(out: Bounds) { if (inset) out.add(box.rect) else out.add(shape.rect, reach) }

    /** Before API 28 the hardware canvas ignores mask filters: draw the mask in software once and tint it. */
    private fun bake(): Baked = baked ?: run {
        val area = Bounds().also(::bounds).rect()
        // Blurred edges carry no detail: a quarter of the resolution is indistinguishable and 16 times smaller.
        val k = if (blur >= 12f) 0.25f else 1f
        val b = Bitmap.createBitmap(max(1, (area.width() * k + 1).toInt()), max(1, (area.height() * k + 1).toInt()), Bitmap.Config.ALPHA_8)
        val sc = Canvas(b)
        sc.scale(k, k)
        sc.translate(-area.left, -area.top)
        val mask = Paint(p).apply { color = 0xff000000.toInt() }
        if (inset) sc.drawPath(frame!!, mask) else shape.draw(sc, mask)
        Baked(b, RectF(area.left, area.top, area.left + b.width / k, area.top + b.height / k), Paint(Paint.FILTER_BITMAP_FLAG).apply { color = p.color })
    }.also { baked = it }

    private class Baked(val bitmap: Bitmap, val dst: RectF, val paint: Paint) {
        fun draw(c: Canvas) = c.drawBitmap(bitmap, null, dst, paint)
    }

    companion object {
        /** Inverse of Skia's `ConvertRadiusToSigma` (0.57735 r + 0.5); null = no visible blur. */
        fun sigmaRadius(sigma: Float): Float? = if (sigma <= 0.05f) null else max(0.01f, (sigma - 0.5f) / 0.57735f)
    }
}

internal class TextItem(private val x: Float, private val y: Float, private val p: Paint, private val size: Float, private val spacing: Float,
                        private val decoration: Int, val width: Float, val text: String, bundled: Boolean, private val blur: Float = 0f) : Item() {
    /** Every glyph comes from a font of this APK, so its width is known to Rust exactly. */
    val bundled = bundled && text.all { it.code < 0x250 }
    /** What this device lays out minus what Rust measured, px. Bundled fonts must stay below half a CSS px. */
    val drift: Float
    private val left: Float

    init {
        // measureText() rounds up to whole px.
        val own = p.getRunAdvance(text, 0, text.length, 0, text.length, false, text.length)
        drift = own - width
        // A fallback font of the device (emoji, CJK) may differ from the one Rust knows: fit the reserved width.
        if (abs(drift) > 0.5f && width > 0 && own > 0 && width / own in 0.8f..1.25f) p.textScaleX = width / own
        left = x - spacing * Fonts.spacingLead
        // Chrome blurs with a Gaussian of sigma = blur / 2.
        ShadowItem.sigmaRadius(blur / 2)?.let { p.maskFilter = BlurMaskFilter(it, BlurMaskFilter.Blur.NORMAL) }
    }
    private var baked: Bitmap? = null

    override fun draw(c: Canvas, h: ItemHost) {
        // Before API 28 the hardware canvas ignores mask filters: the blurred text becomes a mask once.
        if (p.maskFilter != null && c.isHardwareAccelerated && Build.VERSION.SDK_INT < 28) {
            val at = Bounds().also(::bounds).rect(); val l = floor(at.left); val t = floor(at.top)
            val b = baked ?: Bitmap.createBitmap(ceil(at.right - l).toInt(), ceil(at.bottom - t).toInt(), Bitmap.Config.ALPHA_8).also { baked = it; paint(Canvas(it).apply { translate(-l, -t) }, Paint(p).apply { alpha = 255 }) }
            c.drawBitmap(b, l, t, Paint().apply { color = p.color })
        } else paint(c, p)
    }
    private fun paint(c: Canvas, p: Paint) {
        c.drawText(text, left, y, p)
        if (decoration == 0) return
        // Chrome's automatic thickness and offsets, on whole px.
        val auto = max(1f, size / 10)
        val y0 = if (decoration and 2 != 0) y + round(p.ascent()) / 3 - auto / 2 else y + max(1f, ceil(auto / 2))
        val top = floor(y0 + 0.5f)
        val thick = round(auto)
        c.drawRect(x, top, x + width, top + thick, p)
    }

    override fun bounds(out: Bounds) { val e = if (blur > 0f) blur * 1.5f + 1 else 0f; out.add(x - size / 2 - e, y - size * 1.3f - e, x + width + size / 2 + e, y + size * 0.5f + e) }
    fun box(ascent: Float = 1f, descent: Float = 0.3f) = RectF(x, y - size * ascent, x + width, y + size * descent)
}

internal class PathItem(private val m: Matrix?, private val paths: List<Path>, private val fill: Paint?, private val stroke: Paint?) : Item() {
    // Handwriting: many short strokes of one colour are drawn once, in software, and then cost one picture per frame.
    private val once = paths.size >= MANY && m == null && fill == null && stroke != null
    private var mask: Bitmap? = null
    private var maskX = 0f
    private var maskY = 0f
    private val tint = if (once) Paint(Paint.FILTER_BITMAP_FLAG).apply { color = stroke!!.color } else null

    /** False when the strokes cover too much for one picture. */
    private fun masked(c: Canvas): Boolean {
        if (!once) return false
        val b = mask ?: run {
            val r = Bounds().also(::bounds).rect().apply { roundOut(this) }
            if (r.isEmpty || r.width() > SIDE || r.height() > SIDE) return false
            maskX = r.left; maskY = r.top
            val ink = Paint(stroke!!).apply { alpha = 255 }
            Bitmap.createBitmap(r.width().toInt(), r.height().toInt(), Bitmap.Config.ALPHA_8).also { b ->
                val on = Canvas(b).apply { translate(-r.left, -r.top) }
                for (p in paths) on.drawPath(p, ink)
                mask = b
            }
        }
        c.drawBitmap(b, maskX, maskY, tint)
        return true
    }
    private fun roundOut(r: RectF) = r.set(floor(r.left), floor(r.top), ceil(r.right), ceil(r.bottom))

    override fun draw(c: Canvas, h: ItemHost) {
        if (masked(c)) return
        val s = if (m != null) c.save().also { c.concat(m) } else 0
        fill?.let { for (p in paths) c.drawPath(p, it) }
        stroke?.let { for (p in paths) c.drawPath(p, it) }
        if (m != null) c.restoreToCount(s)
    }
    override fun bounds(out: Bounds) {
        val r = RectF()
        val one = RectF()
        // A straight line has an empty rectangle, which `union` skips.
        paths.forEachIndexed { i, p ->
            @Suppress("DEPRECATION") p.computeBounds(one, true)
            if (i == 0) r.set(one) else { r.left = minOf(r.left, one.left); r.top = minOf(r.top, one.top); r.right = maxOf(r.right, one.right); r.bottom = maxOf(r.bottom, one.bottom) }
        }
        stroke?.let { r.inset(-it.strokeWidth * 2, -it.strokeWidth * 2) }
        m?.mapRect(r)
        out.add(r, 1f)
    }
    private companion object { const val MANY = 12; const val SIDE = 2048f }
}

internal class ImageItem(val image: Int, val dst: RRect, private val src: RectF, opacity: Float) : Item() {
    val solid = opacity >= 1f
    private val p = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG).apply { alpha = (opacity.coerceIn(0f, 1f) * 255 + 0.5f).toInt() }
    private var made: Bitmap? = null
    override fun draw(c: Canvas, h: ItemHost) {
        val b = h.image(image) ?: return
        if (dst.rect.isEmpty || src.isEmpty) return
        if (b !== made) {
            made = b
            // The image in place: `src` (fractions) lands on `dst`.
            val from = RectF(src.left * b.width, src.top * b.height, src.right * b.width, src.bottom * b.height)
            p.shader = BitmapShader(b, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply {
                setLocalMatrix(Matrix().apply { setRectToRect(from, dst.rect, Matrix.ScaleToFit.FILL) })
            }
            // Large photos in small boxes alias without mip levels.
            if (from.width() > dst.rect.width() * 1.5f && !b.hasMipMap()) b.setHasMipMap(true)
        }
        dst.draw(c, p)
    }
    override fun bounds(out: Bounds) = out.add(dst.rect)
}

internal class CanvasItem(val key: Int, val dst: RRect) : Item() {
    override fun draw(c: Canvas, h: ItemHost) {
        if (dst.plain) return h.surface(c, key, dst.rect)
        val s = c.save()
        dst.clip(c)
        h.surface(c, key, dst.rect)
        c.restoreToCount(s)
    }
    override fun bounds(out: Bounds) = out.add(dst.rect)
}

internal class ChildItem(val layer: Int) : Item() {
    override fun draw(c: Canvas, h: ItemHost) = h.child(c, layer)
}

/** Items that open a canvas state; each has exactly one [RestoreItem]. */
internal class ClipItem(private val shape: RRect?, private val path: Path?) : Item() {
    override val opens get() = true
    fun contains(r: RectF) = shape != null && shape.holds(r)
    override fun draw(c: Canvas, h: ItemHost) { c.save(); if (shape != null) shape.clip(c) else c.clipPath(path!!) }
}
internal class OpacityItem(opacity: Float) : Item() {
    private val alpha = (opacity.coerceIn(0f, 1f) * 255 + 0.5f).toInt()
    override val opens get() = true
    override fun draw(c: Canvas, h: ItemHost) { c.saveLayerAlpha(null, alpha) }
}
/** What follows goes through a colour matrix. */
internal class ColourItem(matrix: FloatArray) : Item() {
    private val p = Paint().apply { colorFilter = android.graphics.ColorMatrixColorFilter(matrix) }
    override val opens get() = true
    override fun draw(c: Canvas, h: ItemHost) { c.saveLayer(null, p) }
}
internal class MatrixItem(val m: Matrix) : Item() {
    override val opens get() = true
    override fun draw(c: Canvas, h: ItemHost) { c.save(); c.concat(m) }
}
internal class MaskItem(val rect: RectF, val fill: Fill) : Item() {
    override val opens get() = true
    override fun draw(c: Canvas, h: ItemHost) { c.saveLayer(rect, null) }
}
internal class RestoreItem(private val mask: MaskItem?) : Item() {
    private val p = mask?.let { Paint(it.fill.paint).apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.DST_IN); isAntiAlias = false } }
    override fun draw(c: Canvas, h: ItemHost) {
        if (mask != null && mask.fill.ready(h)) {
            if (mask.fill.image != 0) p!!.shader = mask.fill.paint.shader
            c.drawRect(mask.rect, p!!)
        }
        c.restore()
    }
}
