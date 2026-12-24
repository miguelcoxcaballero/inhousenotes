package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.BlendMode
import android.graphics.Canvas
import android.graphics.ColorMatrixColorFilter
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.RenderEffect
import android.graphics.RenderNode
import android.graphics.Shader
import android.os.Build
import androidx.annotation.RequiresApi
import com.local.inhousenotes.core.Reader
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.ceil
import kotlin.math.max

/** A layer's compositor properties, in device px. */
internal class Props {
    var x = 0f; var y = 0f; var opacity = 1f
    var matrix: Matrix? = null
    var clip: RRect? = null
    var blur = 0f; var backdropBlur = 0f; var backdropSaturate = 1f
    var scrollX = 0f; var scrollY = 0f
    val glass: Boolean get() = backdropBlur > 0f || abs(backdropSaturate - 1f) > 0.001f

    companion object {
        fun decode(r: Reader, d: Float) = Props().apply {
            x = r.f32() * d; y = r.f32() * d; opacity = r.f32()
            if (r.u8() != 0) {
                val m = FloatArray(16) { r.f32() }
                // Column-major 4x4 → the plane's 3x3 with perspective; translations and depths act on device px.
                matrix = Matrix().apply { setValues(floatArrayOf(m[0], m[4], m[12] * d, m[1], m[5], m[13] * d, m[3] / d, m[7] / d, m[15])) }.takeUnless { it.isIdentity }
            }
            if (r.u8() != 0) {
                val cx = r.f32() * d; val cy = r.f32() * d
                clip = RRect(RectF(cx, cy, cx + r.f32() * d, cy + r.f32() * d), FloatArray(8) { max(0f, r.f32() * d) })
            }
            blur = r.f32() * d; backdropBlur = r.f32() * d; backdropSaturate = r.f32()
            scrollX = r.f32() * d; scrollY = r.f32() * d
        }
    }
}

/**
 * The layer tree of family 5. With [useNodes] every layer owns RenderNodes: new content records one node, new
 * properties record nothing. Without them (API < 29, software canvases) [draw] replays the compiled items.
 *
 * Order inside a layer: translation, matrix (about the layer origin), opacity and blur of the result, clip, scroll, content.
 */
internal class LayerTree(private val fonts: Fonts, private val useNodes: Boolean) : ItemHost {
    inner class Layer(val id: Int) {
        var w = 0f; var h = 0f
        var list = DisplayList.EMPTY
        var props = Props()
        /** Sequence of the stream whose PROPS are in force. */
        var propsSeq = 0
        val nodes = if (useNodes && Build.VERSION.SDK_INT >= 29) Nodes("l$id") else null
        var contentDirty = true
        var glass: Glass? = null
    }

    @RequiresApi(29)
    class Nodes(name: String) {
        val outer = RenderNode(name)
        val content = RenderNode("$name.content")
        var outerDirty = true
        /** The part of the transform that is recorded in the outer list. */
        var matrix: Matrix? = null
    }
    private val spare = FloatArray(9)

    val layers = HashMap<Int, Layer>()
    var root = 0
        private set
    var background = 0
        private set
    private val images = HashMap<Int, Bitmap>()
    /** Resolves CANVAS items. */
    var surfaces: (Canvas, Int, RectF) -> Unit = { _, _, _ -> }
    private var density = 1f
    private var parents = HashMap<Int, Int>()
    /** Counts everything that can change what lies below a glass layer. */
    private var version = 0
    private val glassLayers = LinkedHashSet<Layer>()
    /** Largest text width drift seen with a bundled face, px. */
    var worstDrift = 0f
        private set
    var worstDriftText = ""
        private set

    fun reset(density: Float) { this.density = density }

    // -------------------------------------------------------------------------------------------- records
    fun layer(id: Int, r: Reader) = content(layers.getOrPut(id) { Layer(id) }, r)
    private fun content(l: Layer, r: Reader) {
        l.w = r.f32() * density; l.h = r.f32() * density
        for (c in l.list.children) if (parents[c] == l.id) parents.remove(c)
        l.list = DisplayList.decode(r, density, fonts)
        for (c in l.list.children) parents[c] = l.id
        l.contentDirty = true
        version++
        for (i in l.list.items) if (i is TextItem && i.bundled && abs(i.drift) > abs(worstDrift)) { worstDrift = i.drift; worstDriftText = i.text }
    }
    fun props(id: Int, p: Props, seq: Int) {
        val l = layers.getOrPut(id) { Layer(id) }
        if (l.propsSeq > seq) return
        l.propsSeq = seq
        version++
        val old = l.props
        l.props = p
        if (p.glass) glassLayers += l else glassLayers -= l
        if (Build.VERSION.SDK_INT >= 29) l.nodes?.let { apply(l, it, old, p) }
    }
    fun free(id: Int) {
        val l = layers.remove(id) ?: return
        for (c in l.list.children) if (parents[c] == id) parents.remove(c)
        glassLayers -= l
        if (Build.VERSION.SDK_INT >= 29) { l.nodes?.outer?.discardDisplayList(); l.nodes?.content?.discardDisplayList(); (l.glass as? NodeGlass)?.node?.discardDisplayList() }
        version++
    }
    fun root(id: Int, argb: Int) { root = id; background = argb; version++ }
    fun image(id: Int, b: Bitmap?) {
        if (b == null) images.remove(id) else images[id] = b
        for (l in layers.values) if (id in l.list.images) { l.contentDirty = true; imageVersion++; version++ }
    }
    private var imageVersion = 0
    fun surfaceChanged() { version++ }
    override fun image(id: Int): Bitmap? = images[id]
    fun shows(canvas: Int) = layers.values.any { canvas in it.list.canvases }
    /** The layer that shows canvas `key`. */
    fun holder(key: Int): Layer? = layers.values.firstOrNull { key in it.list.canvases }

    // ---------------------------------------------------------------------------------------------- nodes
    @RequiresApi(29)
    private fun apply(l: Layer, n: Nodes, old: Props, p: Props) {
        val o = n.outer
        // Scales and turns are node properties too; only skews and perspective need the (tiny) outer list again.
        val v = spare
        p.matrix?.getValues(v)
        val simple = p.matrix == null || (v[6] == 0f && v[7] == 0f && v[8] == 1f && abs(v[0] * v[1] + v[3] * v[4]) < 1e-6f && hypot(v[0], v[3]) > 0f)
        if (p.matrix == null) { o.setTranslationX(p.x); o.setTranslationY(p.y); o.setScaleX(1f); o.setScaleY(1f); o.setRotationZ(0f) }
        else if (simple) {
            val sx = hypot(v[0], v[3])
            o.setTranslationX(p.x + v[2]); o.setTranslationY(p.y + v[5])
            o.setScaleX(sx); o.setScaleY((v[0] * v[4] - v[1] * v[3]) / sx)
            o.setRotationZ(Math.toDegrees(atan2(v[3], v[0]).toDouble()).toFloat())
        } else { o.setTranslationX(p.x); o.setTranslationY(p.y); o.setScaleX(1f); o.setScaleY(1f); o.setRotationZ(0f) }
        val listed = p.matrix.takeUnless { simple }
        if (listed != n.matrix) { n.matrix = listed; n.outerDirty = true }
        if (o.alpha != p.opacity) o.alpha = p.opacity.coerceIn(0f, 1f)
        if (old.clip?.rect != p.clip?.rect || !(old.clip?.radii contentEquals p.clip?.radii) || p.glass != old.glass) n.outerDirty = true
        n.content.setTranslationX(-p.scrollX)
        n.content.setTranslationY(-p.scrollY)
        if (Build.VERSION.SDK_INT >= 31 && old.blur != p.blur) o.setRenderEffect(ShadowItem.sigmaRadius(p.blur)?.let { RenderEffect.createBlurEffect(it, it, Shader.TileMode.DECAL) })
    }

    /** Records whatever changed; call before the root is drawn. UI thread, API 29+. */
    @RequiresApi(29)
    private fun record() {
        for (l in layers.values) {
            val n = l.nodes!!
            // The system drops display lists when it destroys the renderer of a hidden window.
            if (l.contentDirty || !n.content.hasDisplayList()) {
                l.contentDirty = false
                val b = bounds(l)
                n.content.setPosition(0, 0, max(1, ceil(b.right).toInt()), max(1, ceil(b.bottom).toInt()))
                n.content.setClipToBounds(false)
                n.content.setHasOverlappingRendering(true)
                val c = n.content.beginRecording()
                try { for (i in l.list.items) i.draw(c, this) } finally { n.content.endRecording() }
                n.outerDirty = true
            }
            if (n.outerDirty || !n.outer.hasDisplayList()) {
                n.outerDirty = false
                n.outer.setPosition(0, 0, max(1, ceil(l.w).toInt()), max(1, ceil(l.h).toInt()))
                n.outer.setClipToBounds(false)
                n.outer.setPivotX(0f); n.outer.setPivotY(0f)
                val c = n.outer.beginRecording()
                try {
                    n.matrix?.let(c::concat)
                    glassNode(l)?.let { drawGlass(c, l, it) }
                    l.props.clip?.clip(c)
                    c.drawRenderNode(n.content)
                } finally { n.outer.endRecording() }
            }
        }
    }

    override fun child(canvas: Canvas, layer: Int) {
        val l = layers[layer] ?: return
        val n = l.nodes
        if (n != null && Build.VERSION.SDK_INT >= 29 && !soft) canvas.drawRenderNode(n.outer) else soft(canvas, l)
    }
    override fun surface(canvas: Canvas, key: Int, dst: RectF) = surfaces(canvas, key, dst)

    /** Draws everything. On a hardware canvas with nodes this only references the root node. */
    fun draw(c: Canvas) {
        c.drawColor(background)
        val r = layers[root] ?: return
        if (Build.VERSION.SDK_INT >= 29 && useNodes && c.isHardwareAccelerated) {
            record()
            if (glassLayers.isNotEmpty()) updateGlass()
            c.drawRenderNode(r.nodes!!.outer)
        } else {
            prepareSoft()
            soft = true
            try { child(c, r.id) } finally { soft = false }
        }
    }

    // ------------------------------------------------------------------------------- replay without nodes
    private var soft = false
    private val layerPaint = Paint()

    private fun soft(c: Canvas, l: Layer) {
        val p = l.props
        if (p.opacity <= 0f) return
        val s = c.save()
        c.translate(p.x, p.y)
        p.matrix?.let(c::concat)
        if (p.glass) (l.glass as? SoftGlass)?.draw(c, l)
        val b = if (p.opacity < 1f || p.blur > 0) bounds(l) else null
        if (p.blur > 0.5f) softBlur(c, l, b!!)
        else {
            if (b != null) {
                b.offset(-p.scrollX, -p.scrollY)
                p.clip?.let { if (!b.intersect(it.rect)) { c.restoreToCount(s); return } }
                c.saveLayer(b, layerPaint.apply { alpha = (p.opacity * 255 + 0.5f).toInt() })
            }
            p.clip?.clip(c)
            c.translate(-p.scrollX, -p.scrollY)
            for (i in l.list.items) i.draw(c, this)
        }
        c.restoreToCount(s)
    }

    /** `filter: blur()` without RenderEffect: a small copy, blurred and stretched. */
    private fun softBlur(c: Canvas, l: Layer, b: RectF) {
        b.inset(-l.props.blur * 3, -l.props.blur * 3)
        val k = SoftBlur.scale(l.props.blur)
        val small = SoftBlur.canvas(b, k) ?: return
        val sc = Canvas(small)
        sc.scale(k, k)
        sc.translate(-b.left, -b.top)
        val was = soft
        soft = true
        l.props.clip?.clip(sc)
        sc.translate(-l.props.scrollX, -l.props.scrollY)
        for (i in l.list.items) i.draw(sc, this)
        soft = was
        SoftBlur.blur(small, l.props.blur * k)
        c.drawBitmap(small, null, b, Paint(Paint.FILTER_BITMAP_FLAG).apply { alpha = (l.props.opacity * 255 + 0.5f).toInt() })
    }

    /** What the layer's own content may paint, in content coordinates; children count with their whole box. */
    fun bounds(l: Layer): RectF {
        val b = Bounds()
        b.add(0f, 0f, l.w, l.h)
        for (i in l.list.items) i.bounds(b)
        for (c in l.list.children) layers[c]?.let { child ->
            val r = bounds(child)
            r.offset(-child.props.scrollX, -child.props.scrollY)
            child.props.clip?.let { if (!r.intersect(it.rect)) r.setEmpty() }
            child.props.matrix?.mapRect(r)
            r.offset(child.props.x, child.props.y)
            b.add(r)
        }
        return b.rect()
    }

    // ---------------------------------------------------------------------------------------------- glass
    interface Glass

    /** `backdrop-filter` (API 31+): what lies below is drawn a second time through a blur. */
    @RequiresApi(31)
    inner class NodeGlass : Glass {
        val node = RenderNode("glass")
        var key: List<Any?> = emptyList()
        /** The path of layers from the root to this one and, per ancestor, how many items precede the way down. */
        var chain: List<Layer> = emptyList()
    }
    /** Below API 31: a small software picture of what lies below, blurred. */
    inner class SoftGlass(val bitmap: Bitmap, val area: RectF) : Glass {
        var version = 0
        var time = 0L
        private val p = Paint(Paint.FILTER_BITMAP_FLAG)
        fun draw(c: Canvas, l: Layer) {
            val s = c.save()
            (l.props.clip ?: RRect(RectF(0f, 0f, l.w, l.h), FloatArray(8))).clip(c)
            c.drawBitmap(bitmap, null, area, p)
            c.restoreToCount(s)
        }
    }

    private fun glassNode(l: Layer): Any? = if (l.props.glass) l.glass else null

    private fun drawGlass(c: Canvas, l: Layer, g: Any) {
        if (Build.VERSION.SDK_INT >= 31 && g is NodeGlass) {
            val s = c.save()
            shape(l).clip(c)
            c.drawRenderNode(g.node)
            c.restoreToCount(s)
        } else if (g is SoftGlass) g.draw(c, l)
    }

    /** The border box that shows the backdrop: the clip, or the first rounded box of the layer. */
    private fun shape(l: Layer): RRect = l.props.clip ?: l.list.items.firstNotNullOfOrNull { i ->
        (i as? RectItem)?.shape?.takeIf { abs(it.rect.width() - l.w) < 1.5f && abs(it.rect.height() - l.h) < 1.5f }
    } ?: RRect(RectF(0f, 0f, l.w, l.h), FloatArray(8))

    private fun chain(l: Layer): List<Layer>? {
        val out = arrayListOf(l)
        var id = l.id
        while (id != root) { id = parents[id] ?: return null; out += layers[id] ?: return null }
        return out.asReversed()
    }

    /** Layer coordinates → the view. */
    private fun place(chain: List<Layer>): Matrix {
        val m = Matrix()
        for ((i, l) in chain.withIndex()) {
            m.preTranslate(l.props.x, l.props.y)
            l.props.matrix?.let(m::preConcat)
            if (i < chain.size - 1) m.preTranslate(-l.props.scrollX, -l.props.scrollY)
        }
        return m
    }

    /** The box of canvas `key` on the view; null when it is not shown, or turned, faded or filtered on the way. */
    fun locate(key: Int): RectF? {
        val l = holder(key) ?: return null
        val chain = chain(l) ?: return null
        if (chain.any { it.props.opacity < 1f || it.props.blur > 0f }) return null
        val item = l.list.items.first { it is CanvasItem && it.key == key } as CanvasItem
        val m = place(chain)
        m.preTranslate(-l.props.scrollX, -l.props.scrollY)
        if (!m.rectStaysRect() || !item.dst.plain) return null
        return RectF(item.dst.rect).also { m.mapRect(it) }
    }

    fun visible(key: Int, at: RectF): Pair<RectF, List<RectF>>? {
        val chain = chain(holder(key) ?: return null) ?: return null
        val clip = RectF(at)
        val covers = ArrayList<RectF>()
        val m = Matrix()
        for ((i, l) in chain.withIndex()) {
            m.preTranslate(l.props.x, l.props.y)
            l.props.matrix?.let(m::preConcat)
            l.props.clip?.let { c -> val r = RectF(c.rect); m.mapRect(r); if (!clip.intersect(r)) return null }
            m.preTranslate(-l.props.scrollX, -l.props.scrollY)
            val items = l.list.items
            val from = items.indexOfFirst { if (i < chain.size - 1) it is ChildItem && it.layer == chain[i + 1].id else it is CanvasItem && it.key == key }
            for (k in from + 1 until items.size) cover(items[k], m, clip, covers)
        }
        return clip to covers
    }
    /** Other canvases are transparent where the pen writes; everything else counts with its box. */
    private fun cover(item: Item, m: Matrix, clip: RectF, out: ArrayList<RectF>) {
        if (item is CanvasItem || out.size > 48) return
        if (item is ChildItem) {
            val l = layers[item.layer] ?: return
            if (l.props.opacity <= 0f) return
            val n = Matrix(m).apply { preTranslate(l.props.x, l.props.y); l.props.matrix?.let(::preConcat) }
            var inner = clip
            l.props.clip?.let { c -> val r = RectF(c.rect); n.mapRect(r); if (!r.intersect(clip)) return; inner = r }
            n.preTranslate(-l.props.scrollX, -l.props.scrollY)
            for (i in l.list.items) cover(i, n, inner, out)
            return
        }
        val b = Bounds().also(item::bounds).rect()
        if (b.isEmpty) return
        m.mapRect(b)
        if (b.intersect(clip)) out += b
    }

    /** Everything painted before `chain.last()`, in view coordinates. Children are drawn live (or replayed when [soft]). */
    private fun below(c: Canvas, chain: List<Layer>) {
        c.drawColor(background)
        for (i in 0 until chain.size - 1) {
            val l = chain[i]
            val next = chain[i + 1].id
            c.translate(l.props.x, l.props.y)
            l.props.matrix?.let(c::concat)
            l.props.clip?.clip(c)
            c.translate(-l.props.scrollX, -l.props.scrollY)
            for (item in l.list.items) {
                if (item is ChildItem && item.layer == next) break
                item.draw(c, this)
            }
        }
    }

    /** True when a glass snapshot is older than what it shows; draw again after [GLASS_MS]. */
    var glassStale = false
        private set

    @RequiresApi(29)
    private fun updateGlass() {
        glassStale = false
        for (l in glassLayers) {
            if (l.props.opacity <= 0f) continue
            val chain = chain(l) ?: continue
            if (Build.VERSION.SDK_INT >= 31) {
                val g = l.glass as? NodeGlass ?: NodeGlass().also { l.glass = it; l.nodes!!.outerDirty = true }
                // Children below are live nodes: record again only when an ancestor's own list or geometry changed.
                val key = ArrayList<Any?>(chain.size * 6)
                key += background; key += imageVersion
                for (a in chain) { key += a.list; key += a.props.x; key += a.props.y; key += a.props.scrollX; key += a.props.scrollY; key += a.props.matrix; key += a.props.clip?.rect }
                key += l.props.backdropBlur; key += l.props.backdropSaturate; key += l.w; key += l.h
                if (key != g.key || !g.node.hasDisplayList()) {
                    g.key = key
                    val back = Matrix()
                    if (!place(chain).invert(back)) continue
                    g.node.setPosition(0, 0, ceil(l.w).toInt(), ceil(l.h).toInt())
                    val c = g.node.beginRecording()
                    try {
                        c.concat(back)
                        below(c, chain)
                    } finally { g.node.endRecording() }
                    // Chrome mirrors the backdrop at the edges of the element.
                    val blur = ShadowItem.sigmaRadius(l.props.backdropBlur)?.let { RenderEffect.createBlurEffect(it, it, Shader.TileMode.MIRROR) }
                    val sat = RenderEffect.createColorFilterEffect(ColorMatrixColorFilter(Css.saturation(l.props.backdropSaturate)))
                    g.node.setRenderEffect(if (blur != null) RenderEffect.createChainEffect(sat, blur) else sat)
                }
                if (l.nodes!!.outerDirty) record()
            } else if (refresh(l, chain)) {
                l.nodes!!.outerDirty = true
                record()
            }
        }
    }

    /** Takes a new snapshot when something changed below, but not more often than [GLASS_MS]. */
    private fun refresh(l: Layer, chain: List<Layer>): Boolean {
        val g = l.glass as? SoftGlass
        val now = android.os.SystemClock.uptimeMillis()
        if (g != null) {
            if (g.version == version) return false
            if (now - g.time < GLASS_MS) { glassStale = true; return false }
        }
        softGlass(l, chain)
        (l.glass as? SoftGlass)?.let { it.version = version; it.time = now }
        return true
    }

    private fun softGlass(l: Layer, chain: List<Layer>) {
        val r = l.props.backdropBlur
        val k = SoftBlur.scale(r)
        val area = RectF(0f, 0f, l.w, l.h)
        val b = SoftBlur.canvas(area, k) ?: return
        val back = Matrix()
        if (!place(chain).invert(back)) return
        val c = Canvas(b)
        c.scale(k, k)
        c.translate(-area.left, -area.top)
        c.concat(back)
        val was = soft
        soft = true
        try { below(c, chain) } finally { soft = was }
        SoftBlur.blur(b, r * k)
        if (abs(l.props.backdropSaturate - 1f) > 0.001f) {
            val out = Bitmap.createBitmap(b.width, b.height, Bitmap.Config.ARGB_8888)
            Canvas(out).drawBitmap(b, 0f, 0f, Paint().apply { colorFilter = ColorMatrixColorFilter(Css.saturation(l.props.backdropSaturate)) })
            l.glass = SoftGlass(out, area)
        } else l.glass = SoftGlass(b, area)
    }

    private fun prepareSoft() {
        glassStale = false
        for (l in glassLayers) if (l.props.opacity > 0f) chain(l)?.let { refresh(l, it) }
    }

    companion object { const val GLASS_MS = 120L }
}

/** Three box passes on a reduced picture: within one grey level of a Gaussian at the sizes the design uses. */
internal object SoftBlur {
    fun scale(sigma: Float) = if (sigma >= 12) 0.125f else if (sigma >= 5) 0.25f else 0.5f

    fun canvas(area: RectF, k: Float): Bitmap? {
        val w = ceil(area.width() * k).toInt(); val h = ceil(area.height() * k).toInt()
        if (w <= 0 || h <= 0 || w > 4096 || h > 4096) return null
        return Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
    }

    fun blur(b: Bitmap, sigma: Float) {
        val w = b.width; val h = b.height
        var a = IntArray(w * h)
        b.getPixels(a, 0, w, 0, 0, w, h)
        premultiply(a)
        var t = IntArray(w * h)
        // Box widths whose triple convolution has the wanted variance.
        val ideal = kotlin.math.sqrt(12 * sigma * sigma / 3 + 1)
        var low = ideal.toInt(); if (low % 2 == 0) low--
        low = max(1, low)
        val m = Math.round((12 * sigma * sigma - 3 * low * low - 12 * low - 9) / (-4f * low - 4))
        for (i in 0 until 3) {
            val r = ((if (i < m) low else low + 2) - 1) / 2
            if (r > 0) { pass(a, t, w, h, r); pass(t, a, h, w, r) }
        }
        unpremultiply(a)
        b.setPixels(a, 0, w, 0, 0, w, h)
    }

    /** Horizontal box of radius `r`, written transposed. */
    private fun pass(src: IntArray, dst: IntArray, w: Int, h: Int, r: Int) {
        val n = 2 * r + 1
        for (y in 0 until h) {
            val row = y * w
            var sa = 0; var sr = 0; var sg = 0; var sb = 0
            fun at(x: Int) = src[row + x.coerceIn(0, w - 1)]
            for (x in -r..r) { val p = at(x); sa += p ushr 24; sr += p shr 16 and 255; sg += p shr 8 and 255; sb += p and 255 }
            for (x in 0 until w) {
                dst[x * h + y] = ((sa + r) / n shl 24) or ((sr + r) / n shl 16) or ((sg + r) / n shl 8) or ((sb + r) / n)
                val o = at(x - r); val i = at(x + r + 1)
                sa += (i ushr 24) - (o ushr 24); sr += (i shr 16 and 255) - (o shr 16 and 255)
                sg += (i shr 8 and 255) - (o shr 8 and 255); sb += (i and 255) - (o and 255)
            }
        }
    }
    private fun premultiply(a: IntArray) {
        for (i in a.indices) { val p = a[i]; val k = p ushr 24; if (k != 255) a[i] = (k shl 24) or ((p shr 16 and 255) * k / 255 shl 16) or ((p shr 8 and 255) * k / 255 shl 8) or ((p and 255) * k / 255) }
    }
    private fun unpremultiply(a: IntArray) {
        for (i in a.indices) {
            val p = a[i]; val k = p ushr 24
            if (k != 255 && k != 0) a[i] = (k shl 24) or (minOf(255, (p shr 16 and 255) * 255 / k) shl 16) or (minOf(255, (p shr 8 and 255) * 255 / k) shl 8) or minOf(255, (p and 255) * 255 / k)
        }
    }
}
