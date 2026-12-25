package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.BlendMode
import android.graphics.Canvas
import android.graphics.ColorMatrixColorFilter
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import kotlin.math.floor
import com.local.inhousenotes.lab.Lab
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
import kotlin.math.min

/** A layer's compositor properties, in device px. */
internal class Props {
    var x = 0f; var y = 0f; var opacity = 1f
    var matrix: Matrix? = null
    var clip: RRect? = null
    var blur = 0f; var backdropBlur = 0f; var backdropSaturate = 1f
    var scrollX = 0f; var scrollY = 0f
    /** Only the whole of it moves or fades: it is drawn once and kept as a picture. */
    var still = false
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
            still = r.u8() != 0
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
        /** Masks and clips around the whole list. */
        var wraps = 0
        /** How many of them are drawn around the glass too and not by the content: they shape the element, its backdrop included. */
        val lifted: Int get() = if (props.glass && props.scrollX == 0f && props.scrollY == 0f) wraps else 0
        /** Sigma of the filter that is set on the node. */
        var blurOn = 0f
        /** The box of the outer node when its result goes through an effect; null = the element's own box. */
        var frame: Rect? = null
        var glass: Glass? = null

        /** What its own items paint and its children, in content coordinates; both follow from [list]. */
        val own = Bounds()
        val kids = ArrayList<Pair<Int, Matrix?>>()
        /** [version] of the last change of content or properties. */
        var stamp = 0
        // What the whole subtree paints, its last change and whether it shows a canvas; valid for version [at].
        var at = -1
        val box = RectF()
        var last = 0
        var canvas = false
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
    /** Layers with a `filter: blur()` or see-through: the system gives each a surface of its own, as large as its node. */
    private val effectLayers = LinkedHashSet<Layer>()
    private var effectsAt = -1
    val blursOn: Int get() = effectLayers.count { it.blurOn > 0f }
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
        l.wraps = wraps(l.list.items)
        l.contentDirty = true
        l.stamp = ++version
        l.own.reset(); l.kids.clear()
        transformed(l.list.items, l.list.items.size) { i, m ->
            if (i is ChildItem) l.kids += i.layer to m?.let(::Matrix)
            else if (m == null) i.bounds(l.own)
            else Bounds().also(i::bounds).let { if (!it.empty) l.own.add(it.rect().also(m::mapRect)) }
        }
        for (i in l.list.items) if (i is TextItem && i.bundled && abs(i.drift) > abs(worstDrift)) { worstDrift = i.drift; worstDriftText = i.text }
    }
    private fun wraps(items: Array<Item>): Int {
        var n = 0
        while (n < items.size && (items[n] is MaskItem || items[n] is ClipItem)) n++
        if (n == 0) return 0
        // Each must stay open until the closers at the very end.
        var depth = 0
        val open = IntArray(items.size) { k -> if (items[k].opens) ++depth else if (items[k] is RestoreItem) --depth else depth }
        while (n > 0 && !(2 * n <= items.size && (n until items.size - n).all { open[it] >= n })) n--
        return n
    }
    fun props(id: Int, p: Props, seq: Int) {
        val l = layers.getOrPut(id) { Layer(id) }
        if (l.propsSeq > seq) return
        l.propsSeq = seq
        l.stamp = ++version
        val old = l.props; val lifted = l.lifted
        l.props = p
        if (l.lifted != lifted) l.contentDirty = true
        if (p.glass) glassLayers += l else glassLayers -= l
        if (p.blur > 0f || (p.opacity > 0f && p.opacity < 1f && !p.still) || l.blurOn > 0f || l.frame != null) effectLayers += l else effectLayers -= l
        if (Build.VERSION.SDK_INT >= 29) l.nodes?.let { apply(l, it, old, p) }
    }
    fun free(id: Int) {
        val l = layers.remove(id) ?: return
        for (c in l.list.children) if (parents[c] == id) parents.remove(c)
        glassLayers -= l; effectLayers -= l
        if (Build.VERSION.SDK_INT >= 29) { l.nodes?.outer?.discardDisplayList(); l.nodes?.content?.discardDisplayList(); (l.glass as? NodeGlass)?.node?.discardDisplayList() }
        version++
    }
    fun parent(id: Int): Int? = parents[id]
    fun root(id: Int, argb: Int) { root = id; background = argb; version++ }
    fun image(id: Int, b: Bitmap?) {
        if (b == null) images.remove(id) else images[id] = b
        for (l in layers.values) if (id in l.list.images) { l.contentDirty = true; imageVersion++; l.stamp = ++version }
    }
    private var imageVersion = 0
    fun surfaceChanged() { surfaceStamp = ++version }
    private var surfaceStamp = 0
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
        if (p.still != old.still) o.setUseCompositingLayer(p.still, null)
        if (o.alpha != p.opacity) o.alpha = p.opacity.coerceIn(0f, 1f)
        if (old.clip?.rect != p.clip?.rect || !(old.clip?.radii contentEquals p.clip?.radii) || p.glass != old.glass) n.outerDirty = true
        n.content.setTranslationX(-p.scrollX)
        n.content.setTranslationY(-p.scrollY)
    }

    private fun inner(c: Canvas, l: Layer) { val k = l.lifted; val items = l.list.items; for (i in k until items.size - k) items[i].draw(c, this) }
    /** Draws `f` inside the lifted masks and clips of the layer. */
    private inline fun around(c: Canvas, l: Layer, f: () -> Unit) {
        val k = l.lifted; val items = l.list.items
        for (i in 0 until k) items[i].draw(c, this)
        val s = if (k > 0) c.save() else 0
        f()
        if (k > 0) c.restoreToCount(s)
        for (i in items.size - k until items.size) items[i].draw(c, this)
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
                n.content.setPosition(0, 0, max(1, ceil(max(b.right, l.w)).toInt()), max(1, ceil(max(b.bottom, l.h)).toInt()))
                n.content.setClipToBounds(false)
                n.content.setHasOverlappingRendering(true)
                val c = n.content.beginRecording()
                try { inner(c, l) } finally { n.content.endRecording() }
                n.outerDirty = true
            }
            if (n.outerDirty || !n.outer.hasDisplayList()) {
                n.outerDirty = false
                val f = l.frame
                if (f == null) n.outer.setPosition(0, 0, max(1, ceil(l.w).toInt()), max(1, ceil(l.h).toInt())) else n.outer.setPosition(f)
                n.outer.setClipToBounds(false)
                // Its opacity is that of the finished picture; without this every nested drawing would get it by itself.
                n.outer.setHasOverlappingRendering(true)
                // Scales and turns stay about the element's own origin.
                val x = f?.left?.toFloat() ?: 0f; val y = f?.top?.toFloat() ?: 0f
                n.outer.setPivotX(-x); n.outer.setPivotY(-y)
                val c = n.outer.beginRecording()
                try {
                    if (f != null) c.translate(-x, -y)
                    n.matrix?.let(c::concat)
                    around(c, l) {
                        glassNode(l)?.let { drawGlass(c, l, it) }
                        l.props.clip?.clip(c)
                        c.drawRenderNode(n.content)
                    }
                } finally { n.outer.endRecording() }
            }
        }
    }

    /** How often a layer was drawn or recorded into another one. */
    var references = 0
        private set
    override fun child(canvas: Canvas, layer: Int) {
        val l = layers[layer] ?: return
        val n = l.nodes
        references++
        if (n != null && Build.VERSION.SDK_INT >= 29 && !soft) canvas.drawRenderNode(n.outer) else soft(canvas, l)
    }
    override fun surface(canvas: Canvas, key: Int, dst: RectF) = surfaces(canvas, key, dst)

    /** Draws everything. On a hardware canvas with nodes this only references the root node. */
    fun draw(c: Canvas) {
        c.drawColor(background)
        val r = layers[root] ?: return
        if (Build.VERSION.SDK_INT >= 29 && useNodes && c.isHardwareAccelerated) {
            if (effectLayers.isNotEmpty() && effectsAt != version) updateEffects()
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
        val b = if (p.opacity < 1f || p.blur > 0) RectF(bounds(l)).apply { if (p.glass) union(0f, 0f, l.w, l.h) } else null
        if (p.blur > 0.5f) { if (p.glass) (l.glass as? SoftGlass)?.draw(c, l); softBlur(c, l, b!!) }
        else {
            if (b != null) {
                b.offset(-p.scrollX, -p.scrollY)
                p.clip?.let { if (!b.intersect(it.rect)) { c.restoreToCount(s); return } }
                c.saveLayer(b, layerPaint.apply { alpha = (p.opacity * 255 + 0.5f).toInt() })
            }
            around(c, l) {
                if (p.glass) (l.glass as? SoftGlass)?.draw(c, l)
                p.clip?.clip(c)
                c.translate(-p.scrollX, -p.scrollY)
                inner(c, l)
            }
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

    /** Calls `f` with the first `n` items and the matrix the open [MatrixItem]s give them. */
    private inline fun transformed(items: Array<Item>, n: Int, f: (Item, Matrix?) -> Unit) {
        var m: Matrix? = null
        var stack: ArrayList<Matrix?>? = null
        for (k in 0 until n) {
            val i = items[k]
            if (i.opens) { (stack ?: ArrayList<Matrix?>().also { stack = it }) += m; if (i is MatrixItem) m = Matrix(m).apply { preConcat(i.m) } }
            else if (i is RestoreItem) m = stack!!.removeAt(stack!!.lastIndex)
            f(i, m)
        }
    }

    /** What the layer may paint with its children, in content coordinates; the element's box only counts where it is painted. Do not keep or change the result. */
    fun bounds(l: Layer): RectF {
        if (l.at == version) return l.box
        l.at = version
        val b = Bounds().apply { add(l.own.rect()) }
        l.last = l.stamp
        l.canvas = l.list.canvases.isNotEmpty()
        for ((c, m) in l.kids) layers[c]?.let { child ->
            val r = placed(child, m)
            if (!r.isEmpty) b.add(r)
            l.last = max(l.last, child.last)
            l.canvas = l.canvas || child.canvas
        }
        l.box.set(b.rect())
        return l.box
    }

    /** What a child paints, in the content coordinates of its parent. */
    private fun placed(l: Layer, m: Matrix?): RectF {
        val r = RectF(bounds(l))
        r.offset(-l.props.scrollX, -l.props.scrollY)
        l.props.clip?.let { if (!r.intersect(it.rect)) r.setEmpty() }
        if (l.props.glass && l.props.clip == null) r.union(0f, 0f, l.w, l.h)
        if (l.props.blur > 0f) r.inset(-l.props.blur * 3, -l.props.blur * 3)
        l.props.matrix?.mapRect(r)
        r.offset(l.props.x, l.props.y)
        m?.mapRect(r)
        return r
    }

    // ---------------------------------------------------------------------------------------------- glass
    interface Glass

    /** `backdrop-filter` (API 31+): what lies below is drawn a second time through a blur. */
    @RequiresApi(31)
    inner class NodeGlass : Glass {
        val node = RenderNode("glass")
        var key: List<Any?> = emptyList()
        /** [version] it was last compared with. */
        var at = -1
    }
    /** Below API 31: a small software picture of what lies below, blurred. */
    inner class SoftGlass(val bitmap: Bitmap, val area: RectF) : Glass {
        var key: List<Any?> = emptyList()
        var stamp = 0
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

    /**
     * What a glass layer shows: the items painted before `chain.last()` that touch its box, per ancestor from the level
     * [from] on. Below that level everything is hidden by something opaque. Without this choice a glass would draw every
     * glass painted before it again, and each of those the ones before it: twice the work for every further card.
     */
    private inner class Under(val chain: List<Layer>) {
        var from = 0
        /** Content of level [from] → the glass layer's own box. */
        val back = Matrix()
        val picks = ArrayList<IntArray>()
        /** Last change of anything drawn. */
        var stamp = 0

        /** False when the box cannot be shown. */
        fun choose(): Boolean {
            val l = chain.last()
            val box = RectF(0f, 0f, l.w, l.h)
            val m = Matrix()
            step(m, l, false)
            for (i in chain.size - 2 downTo 0) {
                val a = chain[i]
                val r = RectF(box).also(m::mapRect)
                from = i
                val hidden = pick(a, chain[i + 1].id, r)
                stamp = max(stamp, a.stamp)
                if (hidden || i == 0) break
                val up = Matrix()
                step(up, a, true)
                m.postConcat(up)
            }
            picks.reverse()
            return m.invert(back)
        }
        /** Adds the way from `l`'s parent into `l`. */
        private fun step(m: Matrix, l: Layer, scroll: Boolean) {
            m.preTranslate(l.props.x, l.props.y)
            l.props.matrix?.let(m::preConcat)
            if (scroll) m.preTranslate(-l.props.scrollX, -l.props.scrollY)
        }
        /** Chooses the items of one level before the child `next`; true when one of them hides everything below the box. */
        private fun pick(a: Layer, next: Int, r: RectF): Boolean {
            val items = a.list.items
            val end = items.indexOfFirst { it is ChildItem && it.layer == next }
            val out = ArrayList<Int>()
            val open = ArrayList<Int>()
            var hidden = false
            var k = 0
            transformed(items, max(0, end)) { i, m ->
                when {
                    i.opens -> { open += out.size; out += k }
                    // Nothing was drawn since its opener: both go.
                    i is RestoreItem -> { val at = open.removeAt(open.lastIndex); if (at == out.size - 1) out.removeAt(at) else out += k }
                    else -> {
                        val b = if (i is ChildItem) layers[i.layer]?.let { placed(it, m) } else Bounds().also(i::bounds).rect().also { m?.mapRect(it) }
                        if (b != null && RectF.intersects(b, r)) {
                            if (m == null && open.all { o -> (items[out[o]] as? ClipItem)?.contains(r) == true } && opaque(i, r)) { hidden = true; val clips = open.map { o -> out[o] }; out.clear(); out += clips; for (o in open.indices) open[o] = o }
                            out += k
                            if (i is ChildItem) layers[i.layer]!!.let { stamp = max(stamp, max(it.last, if (it.canvas) surfaceStamp else 0)) }
                            if (i is CanvasItem) stamp = max(stamp, surfaceStamp)
                        }
                    }
                }
                k++
            }
            picks += out.toIntArray()
            return hidden
        }
        fun draw(c: Canvas) {
            c.concat(back)
            c.drawColor(background)
            for (i in from until chain.size - 1) {
                val l = chain[i]
                if (i > from) {
                    c.translate(l.props.x, l.props.y)
                    l.props.matrix?.let(c::concat)
                    l.props.clip?.clip(c)
                    c.translate(-l.props.scrollX, -l.props.scrollY)
                }
                for (k in picks[i - from]) l.list.items[k].draw(c, this@LayerTree)
            }
        }
        /** Equal keys draw the same nodes at the same places. Scrolling moves the glass with what lies below it. */
        fun key(): List<Any?> {
            val key = ArrayList<Any?>(chain.size * 7)
            key += background; key += imageVersion
            for (i in from until chain.size) {
                val a = chain[i]
                if (i > from) { key += a.props.x; key += a.props.y; key += a.props.matrix }
                if (i < chain.size - 1) {
                    key += a.list; key.add(picks[i - from].asList())
                    if (i > from) { key += a.props.scrollX; key += a.props.scrollY; key += a.props.clip?.rect }
                } else { key += a.props.backdropBlur; key += a.props.backdropSaturate; key += a.w; key += a.h }
            }
            return key
        }
    }

    /** Whether an item paints every pixel of `r` without letting anything through. Corners are taken as filled. */
    private fun opaque(i: Item, r: RectF): Boolean = when (i) {
        is RectItem -> i.fill.solid && i.shape.holds(r)
        is ImageItem -> i.solid && i.dst.holds(r) && images[i.image]?.hasAlpha() == false
        is ChildItem -> layers[i.layer]?.let { l ->
            val p = l.props
            if (p.opacity < 1f || p.blur > 0f || p.matrix != null) false
            else {
                val q = RectF(r).apply { offset(-p.x, -p.y) }
                if (p.clip?.holds(q) == false) false
                else { q.offset(p.scrollX, p.scrollY); var depth = 0; l.list.items.any { if (it.opens) depth++ else if (it is RestoreItem) depth--; depth == 0 && opaque(it, q) } }
            }
        } == true
        else -> false
    }

    /** True when a glass snapshot is older than what it shows; draw again after [GLASS_MS]. */
    var glassStale = false
        private set

    /** Where the box of a glass layer is: 1 on the screen, 0 near it, -1 far away or invisible. */
    private fun near(chain: List<Layer>): Int {
        if (chain.any { it.props.opacity <= 0f }) return -1
        val l = chain.last()
        val at = RectF(0f, 0f, l.w, l.h).also(place(chain)::mapRect)
        val v = layers[root]!!
        if (at.intersects(0f, 0f, v.w, v.h)) return 1
        return if (at.intersects(-v.w, -v.h, 2 * v.w, 2 * v.h)) 0 else -1
    }

    /**
     * An effect sees only what is inside the node's box, on screen or not. The box is that of everything painted, with
     * the spread of the blur, but not more of it than the screen and a quarter of one around it; far away there is no filter.
     */
    @RequiresApi(29)
    private fun updateEffects() {
        effectsAt = version
        val v = layers[root] ?: return
        for (l in effectLayers) {
            val p = l.props; val n = l.nodes!!
            var frame: Rect? = null
            var blur = if (Lab.off("blur")) 0f else p.blur
            val chain = if (blur > 0f || (p.opacity > 0f && p.opacity < 1f && !p.still)) chain(l) else null
            if (chain != null) {
                val box = RectF(bounds(l)).apply { offset(-p.scrollX, -p.scrollY) }
                p.clip?.let { if (!box.intersect(it.rect)) box.setEmpty() }
                if (p.glass) box.union(0f, 0f, l.w, l.h)
                if (blur > 0f && !box.isEmpty) box.inset(-3 * blur, -3 * blur)
                val m = place(chain); val back = Matrix()
                if (n.matrix != null) n.matrix!!.mapRect(box)
                else if (m.isAffine && m.invert(back)) {
                    val seen = RectF(0f, 0f, v.w, v.h).also(back::mapRect)
                    val old = l.frame
                    // What is shown is inside the old box: scrolling does not record again for every pixel.
                    val need = RectF(seen).apply { inset(-3 * blur, -3 * blur); if (!intersect(box)) setEmpty() }
                    if (old != null && !need.isEmpty && RectF(old).run { contains(need) && box.contains(this) || contains(box) } && old.width() <= 2 * seen.width() + 2 && old.height() <= 2 * seen.height() + 2) box.set(old)
                    else if (!box.intersect(RectF(seen).apply { inset(-seen.width() / 4 - 3 * blur, -seen.height() / 4 - 3 * blur) })) box.setEmpty()
                }
                if (box.isEmpty) blur = 0f
                else frame = Rect(floor(box.left).toInt(), floor(box.top).toInt(), ceil(box.right).toInt(), ceil(box.bottom).toInt())
            } else blur = 0f
            if (frame != l.frame) { l.frame = frame; n.outerDirty = true }
            if (Build.VERSION.SDK_INT >= 31 && blur != l.blurOn) {
                l.blurOn = blur
                n.outer.setRenderEffect(ShadowItem.sigmaRadius(blur)?.let { RenderEffect.createBlurEffect(it, it, Shader.TileMode.DECAL) })
            }
        }
    }

    @RequiresApi(29)
    private fun updateGlass() {
        glassStale = false
        if (Lab.off("glass")) return
        var dirty = false
        for (l in glassLayers) {
            val old = l.glass
            if (old is NodeGlass && Build.VERSION.SDK_INT >= 31 && old.at == version && old.node.hasDisplayList()) continue
            val chain = chain(l) ?: continue
            val near = near(chain)
            if (near < 1) {
                // Its texture is given back.
                if (near < 0 && old != null) { l.glass = null; l.nodes!!.outerDirty = true; dirty = true; if (Build.VERSION.SDK_INT >= 31) (old as? NodeGlass)?.node?.discardDisplayList() }
                continue
            }
            val under = Under(chain)
            if (!under.choose()) continue
            if (Build.VERSION.SDK_INT >= 31) {
                val g = old as? NodeGlass ?: NodeGlass().also { l.glass = it; l.nodes!!.outerDirty = true; dirty = true }
                g.at = version
                // Children below are live nodes: record again only when an ancestor's own list or the choice changed.
                val key = under.key()
                if (key != g.key || !g.node.hasDisplayList()) {
                    g.key = key
                    g.node.setPosition(0, 0, ceil(l.w).toInt(), ceil(l.h).toInt())
                    val c = g.node.beginRecording()
                    try { under.draw(c) } finally { g.node.endRecording() }
                    // Chrome mirrors the backdrop at the edges of the element.
                    val blur = ShadowItem.sigmaRadius(l.props.backdropBlur)?.let { RenderEffect.createBlurEffect(it, it, Shader.TileMode.MIRROR) }
                    val sat = RenderEffect.createColorFilterEffect(ColorMatrixColorFilter(Css.saturation(l.props.backdropSaturate)))
                    g.node.setRenderEffect(if (blur != null) RenderEffect.createChainEffect(sat, blur) else sat)
                }
            } else if (refresh(l, under)) { l.nodes!!.outerDirty = true; dirty = true }
        }
        if (dirty) record()
    }

    /** Surfaces the display system keeps for layers with an effect, with their size, and the pictures. */
    fun kept(): String {
        var n = 0; var px = 0L
        fun add(w: Int, h: Int) { n++; px += (w + 63L) / 64 * 64 * ((h + 63L) / 64 * 64) }
        for (l in effectLayers) l.frame?.let { add(it.width(), it.height()) }
        for (l in glassLayers) if (Build.VERSION.SDK_INT >= 31 && l.glass is NodeGlass) add(ceil(l.w).toInt(), ceil(l.h).toInt())
        return "${layers.size} layers, ${glassLayers.count { it.glass != null }} of ${glassLayers.size} glass and $blursOn of ${effectLayers.count { it.props.blur > 0f }} blurs on, $n surfaces ${px * 4 / 1024} KB, ${images.size} pictures ${images.values.sumOf { it.allocationByteCount.toLong() } / 1024} KB, scrolled ${layers.values.maxOfOrNull { it.props.scrollY }?.toInt() ?: 0} px"
    }

    /** Takes a new snapshot when something changed below, but not more often than [GLASS_MS]. */
    private fun refresh(l: Layer, under: Under): Boolean {
        val g = l.glass as? SoftGlass
        val now = android.os.SystemClock.uptimeMillis()
        val key = under.key()
        if (g != null) {
            if (g.stamp == under.stamp && g.key == key) return false
            if (now - g.time < GLASS_MS) { glassStale = true; return false }
        }
        softGlass(l, under)
        (l.glass as? SoftGlass)?.let { it.stamp = under.stamp; it.key = key; it.time = now }
        return true
    }

    private fun softGlass(l: Layer, under: Under) {
        val r = l.props.backdropBlur
        val k = SoftBlur.scale(r)
        val area = RectF(0f, 0f, l.w, l.h)
        val b = SoftBlur.canvas(area, k) ?: return
        val c = Canvas(b)
        // Whole pixels, so that nothing beyond the box gets into the blur.
        c.scale(b.width / l.w, b.height / l.h)
        val was = soft
        soft = true
        try { under.draw(c) } finally { soft = was }
        SoftBlur.blur(b, r * k)
        if (abs(l.props.backdropSaturate - 1f) > 0.001f) {
            val out = Bitmap.createBitmap(b.width, b.height, Bitmap.Config.ARGB_8888)
            Canvas(out).drawBitmap(b, 0f, 0f, Paint().apply { colorFilter = ColorMatrixColorFilter(Css.saturation(l.props.backdropSaturate)) })
            l.glass = SoftGlass(out, area)
        } else l.glass = SoftGlass(b, area)
    }

    private fun prepareSoft() {
        glassStale = false
        for (l in glassLayers) {
            val chain = chain(l) ?: continue
            val near = near(chain)
            if (near > 0) Under(chain).let { if (it.choose()) refresh(l, it) } else if (near < 0) l.glass = null
        }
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
