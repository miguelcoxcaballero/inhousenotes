package com.local.inhousenotes.render

import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.RectF
import android.graphics.RenderNode
import android.os.Build
import android.os.SystemClock
import com.local.inhousenotes.core.Reader
import com.local.inhousenotes.lab.Lab
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Replays the render stream (docs/native/CONTRACTS.md §2, §3.3) into a [LayerTree] and a [CanvasEngine]. UI thread. */
class Presenter(
    assets: AssetManager,
    private val host: Host,
    fetch: (String) -> ByteArray?,
    private val useNodes: Boolean = Build.VERSION.SDK_INT >= 29,
    maxImagePixels: Long = 4_000_000,
) {
    interface Host {
        /** `complete()`; any thread. */
        fun complete(req: Int, status: Int, data: ByteArray?)
        /** `imageLoaded()`; any thread. */
        fun imageLoaded(image: Int, w: Int, h: Int)
        /** Runs on the UI thread as soon as possible. */
        fun later(r: Runnable)
        fun later(r: Runnable, ms: Long)
        /** The picture changed: draw a frame. */
        fun invalidate()
        fun edit(e: Edit)
        fun cursor(kind: Int)
        fun haptic(kind: Int)
    }

    /** Record 7. Geometry in CSS px. */
    class Edit(val action: Int, val key: Int, val kind: Int, val x: Float, val y: Float, val w: Float, val h: Float, val family: Int, val weight: Int,
               val italic: Boolean, val size: Float, val spacing: Float, val color: Int, val align: Int, val value: String, val selStart: Int, val selEnd: Int, val placeholder: String)

    val fonts = Fonts(assets)
    private val loader = ImageLoader(assets, fetch)
    private val pool = TilePool(48L shl 20)
    internal val tree = LayerTree(fonts, useNodes).also { it.surfaces = ::drawSurface; Lab.keeps(it::kept) }
    private val imageBudget = maxImagePixels
    private var density = 1f
    private var seq = 0
    private val wantedImages = HashSet<Int>()

    /** Records of one stream whose canvases are still being painted: they appear together. */
    private class Held(val seq: Int, val records: ByteBuffer, val commits: List<CanvasEngine.Commit>, val until: Long, val density: Float) {
        /** Layers whose geometry belongs to the content that is not there yet. */
        val geometry = HashSet<Int>()
    }
    private val held = ArrayDeque<Held>()
    /** Paint that missed its deadline: shown when it is ready. */
    private val late = ArrayList<CanvasEngine.Commit>()
    private val check = Runnable { settle() }

    internal val engine = CanvasEngine(fonts, loader, sync = false, pool, { req, status, data -> host.complete(req, status, data) }, { host.later(check) })

    /** Shows ink before the next frame of the window; null where the device cannot. */
    internal var ink: InkSink? = null
    internal interface InkSink { fun changed(s: CanvasEngine.Surface, tiles: TileSet); fun moved() }

    fun density(d: Float) { density = d; tree.reset(d) }

    /** Replays everything `stream()` returned. */
    fun replay(stream: ByteBuffer) {
        val b = stream.duplicate().order(ByteOrder.LITTLE_ENDIAN)
        val from = b.position()
        seq += 1
        var structure = false
        var records = false
        moves.clear(); relaid.clear(); freed.clear()
        while (b.remaining() >= 6) {
            val family = b.get().toInt(); val op = b.get().toInt(); val n = b.int
            require(n in 0..b.remaining()) { "ihn: record $family/$op of $n bytes" }
            val at = b.position()
            if (family == 2 && op == 1) { val t = System.nanoTime(); val bytes = ByteArray(n); b.get(bytes); engine.batch(bytes); Lab.part(Lab.CANVAS, System.nanoTime() - t) }
            else if (family == 5) when (op) {
                PROPS -> { records = true; moves += at }
                IMAGE_REQ -> body(b, at, n).let { requestImage(it.i32(), it.str()) }
                EDIT -> host.edit(edit(body(b, at, n)))
                CURSOR -> host.cursor(b.get(at).toInt())
                HAPTIC -> host.haptic(b.get(at).toInt())
                else -> { records = true; structure = true; if (op == LAYER || op == FREE) relaid += b.getInt(at); if (op == FREE) freed += b.getInt(at) }
            }
            b.position(at + n)
        }
        b.limit(b.position()).position(from)
        val commits = engine.commits()
        if (!records && commits.isEmpty()) return
        val direct = commits.all { it.ready } && (held.isEmpty() || !structure
            && commits.none { c -> held.any { h -> h.commits.any { it.surface === c.surface } } }
            && moves.none { at -> held.any { b.getInt(at) in it.geometry } })
        var changed = false
        if (direct) changed = show(b, commits, seq, density)
        else {
            val copy = ByteBuffer.allocate(b.remaining()).put(b).order(ByteOrder.LITTLE_ENDIAN).apply { flip() }
            val h = Held(seq, copy, commits, SystemClock.uptimeMillis() + HOLD_MS, density)
            // The next layer with the number of one that goes is another one: what comes for it waits too.
            h.geometry += freed
            // Moving what is there never waits for paint: scrolling and gestures stay smooth. New scales and clips
            // belong to the new content and wait with it, and so does a new place inside a layer that is painted anew:
            // the cover of a folder is a layer, its back is in the picture of the layer below.
            for (at in moves) {
                val r = body(b, at, b.limit() - at)
                val id = r.i32()
                val layer = tree.layers[id] ?: continue
                val p = Props.decode(r, density)
                if (held.any { id in it.geometry } || p.matrix != layer.props.matrix || p.clip?.rect != layer.props.clip?.rect
                    || ((p.x != layer.props.x || p.y != layer.props.y) && (id in relaid || tree.parent(id) in relaid))) h.geometry += id
                else { tree.props(id, p, seq); changed = true }
            }
            held += h
            host.later(check, HOLD_MS + 1)
        }
        if (changed) { host.invalidate(); moved() }
    }
    private fun moved() { val t = System.nanoTime(); ink?.moved(); Lab.part(Lab.FRONT, System.nanoTime() - t) }
    private val moves = ArrayList<Int>()
    /** Layers whose content or existence changes in the stream. */
    private val relaid = HashSet<Int?>()
    private val freed = HashSet<Int>()
    private fun body(b: ByteBuffer, at: Int, n: Int) = Reader(b.duplicate().order(ByteOrder.LITTLE_ENDIAN).apply { limit(at + n); position(at) })

    /** Applies what is ready, in order. */
    private fun settle() {
        var changed = false
        while (true) {
            val h = held.firstOrNull() ?: break
            if (!h.commits.all { it.ready } && SystemClock.uptimeMillis() < h.until) break
            held.removeFirst()
            val (now, later) = h.commits.partition { it.ready }
            late += later
            changed = show(h.records, now, h.seq, h.density) || changed
        }
        val it = late.iterator()
        while (it.hasNext()) { val c = it.next(); if (c.ready) { it.remove(); if (c.apply()) { shown(c.surface); changed = true } } }
        if (changed) { host.invalidate(); moved() }
    }
    val waiting: Boolean get() = held.isNotEmpty() || late.isNotEmpty()

    private fun show(b: ByteBuffer, commits: List<CanvasEngine.Commit>, seq: Int, d: Float): Boolean {
        val t = System.nanoTime()
        var changed = false; var layers = 0
        for (c in commits) if (c.apply()) { shown(c.surface); changed = true }
        var structure = false
        while (b.remaining() >= 6) {
            val family = b.get().toInt(); val op = b.get().toInt(); val n = b.int
            val at = b.position()
            if (family == 5) {
                val r = body(b, at, n)
                changed = true
                when (op) {
                    LAYER -> { tree.layer(r.i32(), r); structure = true; layers++ }
                    PROPS -> tree.props(r.i32(), Props.decode(r, d), seq)
                    FREE -> { tree.free(r.i32()); structure = true }
                    ROOT -> tree.root(r.i32(), r.i32())
                    IMAGE_FREE -> r.i32().let { id -> synchronized(wantedImages) { wantedImages -= id }; tree.image(id, null) }
                }
            }
            b.position(at + n)
        }
        if (structure) { engine.sweep(tree::shows); prune() }
        Lab.part(Lab.LAYERS, System.nanoTime() - t); Lab.layers(layers)
        return changed
    }

    // ------------------------------------------------------------------------------------------- canvases
    private val nodes = HashMap<CanvasEngine.Surface, Any>()

    private fun shown(s: CanvasEngine.Surface) {
        tree.surfaceChanged()
        if (Build.VERSION.SDK_INT >= 29) (nodes[s] as? CanvasNode)?.record(s.front)
        ink?.changed(s, s.front)
    }
    private fun prune() { val it = nodes.keys.iterator(); while (it.hasNext()) { val s = it.next(); if (s.dropped && engine.shown(s.key) !== s) it.remove() } }

    private fun drawSurface(c: Canvas, key: Int, dst: RectF) {
        val s = engine.shown(key) ?: return
        val n = c.save()
        c.translate(dst.left, dst.top)
        if (useNodes && c.isHardwareAccelerated && Build.VERSION.SDK_INT >= 29) {
            (nodes.getOrPut(s) { CanvasNode().also { it.record(s.front) } } as CanvasNode).draw(c, dst.width(), dst.height())
        } else if (s.front.w > 0 && s.front.h > 0) {
            c.scale(dst.width() / s.front.w, dst.height() / s.front.h)
            s.front.draw(c)
        }
        c.restoreToCount(n)
    }

    /** One canvas on the GPU. New pixels or a new size touch only this node, never the list of the layer that shows it. */
    @androidx.annotation.RequiresApi(29)
    private class CanvasNode {
        private val node = RenderNode("canvas").apply { setPivotX(0f); setPivotY(0f) }
        private var w = 0f; private var h = 0f
        val alive: Boolean get() = node.hasDisplayList()
        fun record(t: TileSet) {
            node.setPosition(0, 0, maxOf(1, t.w), maxOf(1, t.h))
            val c = node.beginRecording()
            try { t.draw(c) } finally { node.endRecording() }
            stretch()
        }
        fun draw(c: Canvas, w: Float, h: Float) { this.w = w; this.h = h; stretch(); c.drawRenderNode(node) }
        private fun stretch() { if (w > 0) { node.setScaleX(w / node.width); node.setScaleY(h / node.height) } }
    }

    /** Where canvas `key` is on the view, px; null when it is not on a visible, unrotated path. */
    internal fun locate(key: Int): RectF? = tree.locate(key)
    /** What of `at` is not cut off, and the boxes painted over it. */
    internal fun visible(key: Int, at: RectF): Pair<RectF, List<RectF>>? = tree.visible(key, at)

    fun draw(c: Canvas) {
        if (Build.VERSION.SDK_INT >= 29) for ((s, n) in nodes) if (!(n as CanvasNode).alive) n.record(s.front)
        tree.draw(c); if (tree.glassStale) host.later(redraw, LayerTree.GLASS_MS)
    }
    private val redraw = Runnable { host.invalidate() }
    /** One frame reached the screen; tiles it replaced may be reused. */
    fun frameDrawn() = pool.frameDrawn()
    fun trim() { pool.trim() }
    val canvasBytes: Long get() = pool.liveBytes

    // --------------------------------------------------------------------------------------------- images
    private fun requestImage(id: Int, url: String) {
        synchronized(wantedImages) { wantedImages += id }
        Raster.pool.execute {
            val data = loader.load(url)
            val b: Bitmap? = data?.let { try { loader.screen(it, imageBudget) } catch (_: OutOfMemoryError) { null } }
            if (b != null && Build.VERSION.SDK_INT >= 26) b.prepareToDraw()
            host.later {
                if (synchronized(wantedImages) { id in wantedImages }) {
                    if (b != null) { tree.image(id, b); host.invalidate() }
                    host.imageLoaded(id, data?.info?.width?.takeIf { b != null } ?: -1, data?.info?.height?.takeIf { b != null } ?: -1)
                }
            }
        }
    }

    private fun edit(r: Reader): Edit {
        val action = r.u8(); val key = r.i32(); val kind = r.u8()
        val x = r.f32(); val y = r.f32(); val w = r.f32(); val h = r.f32()
        val family = r.u8(); val weight = r.u16(); val italic = r.u8() != 0; val size = r.f32(); val spacing = r.f32()
        return Edit(action, key, kind, x, y, w, h, family, weight, italic, size, spacing, r.i32(), r.u8(), r.str(), r.i32(), r.i32(), r.str())
    }

    companion object {
        private const val LAYER = 1; private const val PROPS = 2; private const val FREE = 3; private const val ROOT = 4
        private const val IMAGE_REQ = 5; private const val IMAGE_FREE = 6; private const val EDIT = 7; private const val CURSOR = 8; private const val HAPTIC = 9
        /** Longest time new structure waits for its canvases. */
        const val HOLD_MS = 250L
    }
}
