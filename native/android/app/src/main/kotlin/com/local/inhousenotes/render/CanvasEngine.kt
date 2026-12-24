package com.local.inhousenotes.render

import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.Path
import android.os.Build
import android.os.Looper
import android.util.Log
import com.local.inhousenotes.core.Writer
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.min

/** Threads that paint canvases, decode and encode images. One pool per process. */
internal object Raster : Context2D.Helpers {
    private const val UI_PARTS = 12
    val threads = (Runtime.getRuntime().availableProcessors() - 1).coerceIn(2, 4)
    val pool = ThreadPoolExecutor(threads, threads, 5, TimeUnit.SECONDS, LinkedBlockingQueue()) { r -> Thread(r, "ihn-raster") }.apply { allowCoreThreadTimeOut(true) }

    override fun run(n: Int, part: (Int) -> Unit) {
        // The UI thread only paints small batches, a pen stroke: a few squares of 0.1 ms. Waiting for a helper that the
        // system has put aside with one of them in hand costs a frame.
        if (n <= 2 || (n <= UI_PARTS && Looper.myLooper() == Looper.getMainLooper())) { for (i in 0 until n) part(i); return }
        val next = AtomicInteger(); val left = CountDownLatch(n)
        var failed: Throwable? = null
        val work = Runnable {
            while (true) {
                val i = next.getAndIncrement()
                if (i >= n) break
                try { part(i) } catch (e: Throwable) { failed = e } finally { left.countDown() }
            }
        }
        repeat(min(threads, n) - 1) { pool.execute(work) }
        // This thread takes parts too, so a busy pool cannot block it for ever.
        work.run()
        left.await()
        failed?.let { throw it }
    }
}

/**
 * Executes family 2 of the stream (`host/canvas.js` in the web build). [batch] only sorts the commands into one queue
 * per canvas; painting runs on [Raster], in order within a canvas, and yields an immutable [TileSet] per batch. Small
 * batches (pen strokes) are painted at once on the calling thread.
 */
internal class CanvasEngine(
    private val fonts: Fonts,
    private val loader: ImageLoader,
    /** Everything on the calling thread: the headless engine and `CANVAS_ENCODE`. */
    private val sync: Boolean,
    val pool: TilePool,
    /** `complete()`; any thread. */
    private val answer: (req: Int, status: Int, data: ByteArray?) -> Unit,
    /** Some queued paint finished; raster thread. */
    private val finished: () -> Unit = {},
) {
    /** The tiles a [Job] leaves behind. Whoever wants them claims before the job ends or while another claim is held. */
    class Result {
        private var claims = 0
        private var set: TileSet? = null
        val done: Boolean @Synchronized get() = set != null
        /** Something of the drawing is missing: good enough to look at, never to be saved. */
        @Volatile var damaged = false
        @Synchronized fun claim(): Result { set?.retain() ?: claims++; return this }
        @Synchronized fun release() { set?.release() ?: claims-- }
        @Synchronized fun give(t: TileSet) { repeat(claims) { t.retain() }; set = t; t.release() }
        @Synchronized fun get(): TileSet = set!!
    }

    class Surface(val id: Int) {
        /** Key of the CANVAS items that show it; 0 = off screen. */
        var key = 0
        internal lateinit var ctx: Context2D
        internal var tail: Job? = null
        internal var seq = 0
        /** What the UI shows. */
        var front: TileSet = TileSet.EMPTY
        internal var frontSeq = 0
        internal var w = 300
        internal var h = 150
        internal var dropped = false
        internal var started = false
        /** A batch failed since the last resize. Belongs to the jobs of this surface, which run one after the other. */
        @Volatile internal var damaged = false
    }

    /** The state of a canvas at the end of a batch, waiting to be shown. */
    class Commit(val surface: Surface, private val seq: Int, private val result: Result) {
        val ready: Boolean get() = result.done
        /** UI thread; true when the picture changed. */
        fun apply(): Boolean {
            if (seq <= surface.frontSeq) { result.release(); return false }
            surface.front.release()
            surface.front = result.get()
            surface.frontSeq = seq
            return true
        }
    }

    internal class Job(val surface: Surface?, val work: (() -> Unit)? = null) {
        val result = Result()
        /** Pairs `start, end` into [buf], or `-1 - width, height` for a resize. */
        val parts = ArrayList<Int>()
        /** Path2D and drawImage operands in the order the commands meet them. */
        val refs = ArrayList<Any?>()
        var buf: ByteBuffer? = null
        var bytes = 0
        var heavy = false
        val waits = AtomicInteger(1)
        private var then: ArrayList<Job>? = ArrayList(0)
        /** False when this job is already over. */
        @Synchronized fun after(j: Job): Boolean { (then ?: return false) += j; return true }
        @Synchronized fun over(): List<Job> = then!!.also { then = null }
    }

    /** A `Path2D`: decoded where it is first used. */
    private class PathRef(private val buf: ByteBuffer, private val from: Int) {
        val shape: Context2D.Shape by lazy { Context2D.Shape(readPath(buf, from)) }
    }
    private class ImageRef(@Volatile var image: CanvasImage?)

    private val surfaces = HashMap<Int, Surface>()
    private val contexts = HashSet<Int>()
    private val byKey = HashMap<Int, Surface>()
    private val paths = HashMap<Int, PathRef>()
    private val images = ConcurrentHashMap<Int, ImageRef>()
    private var target: Surface? = null
    private var open: Job? = null
    private var last: Job? = null
    private val touched = LinkedHashMap<Surface, Job>()
    private val cache = CanvasImage.Cache((Runtime.getRuntime().maxMemory() / 6).coerceIn(24L shl 20, 96L shl 20))

    fun shown(key: Int): Surface? = byKey[key]
    fun surface(id: Int): Surface? = surfaces[id]

    // ---------------------------------------------------------------------------------------------- scan
    /** `bytes` is owned by the engine from now on. */
    fun batch(bytes: ByteArray) {
        val b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        var p = 0
        while (p < bytes.size) {
            val op = b.get(p).toInt()
            val from = p
            val q = p + 1
            p = Cmd.skip(b, op, q)
            when (op) {
                Cmd.CREATE -> { flush(); val s = add(b.getInt(q)); if (b.get(q + 4).toInt() == 0) resize(s, 1, 1) else resize(s, b.getInt(q + 5), b.getInt(q + 9)) }
                Cmd.BIND -> { flush(); val s = add(b.getInt(q)); s.key = b.getInt(q + 4); byKey.put(s.key, s)?.let(::retire); resize(s, 300, 150) }
                Cmd.DROP -> { flush(); val id = b.getInt(q); contexts -= id; surfaces.remove(id)?.let { if (target === it) target = null; drop(it) } }
                Cmd.WIDTH -> surfaces[b.getInt(q)]?.let { resize(it, b.getInt(q + 4), it.h) }
                Cmd.HEIGHT -> surfaces[b.getInt(q)]?.let { resize(it, it.w, b.getInt(q + 4)) }
                Cmd.CTX -> { target = surfaces[b.getInt(q)]; if (target != null) contexts += b.getInt(q) }
                Cmd.SELECT -> target = b.getInt(q).takeIf { it in contexts }?.let { surfaces[it] }
                Cmd.PATH_BEGIN -> {
                    paths[b.getInt(q)] = PathRef(b, p)
                    while (b.get(p).toInt() != Cmd.PATH_END) p = Cmd.skip(b, b.get(p).toInt(), p + 1)
                    p += 1
                }
                Cmd.PATH_END -> {}
                Cmd.PATH_DROP -> paths.remove(b.getInt(q))
                Cmd.TO_DATA_URL, Cmd.TO_BLOB, Cmd.ASYNC_DATA_URL -> encode(b, q)
                Cmd.IMAGE_URL -> { flush(); image(b.getInt(q), b.getInt(q + 4), text(b, q + 8)) }
                Cmd.IMAGE_BLOB -> answer(b.getInt(q + 4), 1, null)
                Cmd.IMAGE_DROP -> images.remove(b.getInt(q))
                Cmd.READ_PIXELS -> {}
                else -> target?.let { paint(it, b, op, q, from, p) }
            }
        }
        flush()
    }

    private fun add(id: Int): Surface {
        surfaces.remove(id)?.let(::drop)
        return Surface(id).also { it.ctx = Context2D(pool, fonts, if (sync) INLINE else Raster); surfaces[id] = it }
    }
    private fun drop(s: Surface) { s.dropped = true; if (s.key == 0) retire(s) }
    /** The canvas is neither addressable nor visible any more. */
    private fun retire(s: Surface) {
        s.dropped = true
        touched -= s
        // After whatever still paints it; later jobs read results, not the context.
        val j = Job(s) { s.ctx.drop() }
        s.tail?.let { t -> wait(j, t); t.result.release() }
        s.tail = null
        start(j)
        s.front.release()
        s.front = TileSet.EMPTY
        s.frontSeq = Int.MAX_VALUE
    }
    private fun wait(j: Job, on: Job) { if (on.after(j)) j.waits.incrementAndGet() }
    /** Canvases that were dropped while visible go when no layer shows them. */
    fun sweep(visible: (Int) -> Boolean) {
        if (byKey.isEmpty()) return
        val it = byKey.entries.iterator()
        while (it.hasNext()) { val e = it.next(); if (e.value.dropped && !visible(e.key)) { it.remove(); retire(e.value) } }
    }

    private fun job(s: Surface): Job {
        open?.let { if (it.surface === s) return it }
        flush()
        return Job(s).also { open = it }
    }
    private fun resize(s: Surface, w: Int, h: Int) {
        s.w = w.coerceIn(0, MAX_SIDE); s.h = h.coerceIn(0, MAX_SIDE)
        val j = job(s)
        // Everything painted before is gone: do not even paint it.
        if (j.refs.isEmpty()) { j.parts.clear(); j.bytes = 0 }
        j.parts.add(-1 - s.w); j.parts.add(s.h)
        if (s.w > TileSet.SIZE || s.h > TileSet.SIZE) j.heavy = true
    }
    private fun paint(s: Surface, b: ByteBuffer, op: Int, q: Int, from: Int, to: Int) {
        var j = job(s)
        when (op) {
            Cmd.STROKE_PATH, Cmd.FILL_PATH -> j.refs += paths[b.getInt(q)]
            Cmd.DRAW_IMAGE -> {
                if (b.get(q).toInt() == 0) {
                    val src = surfaces[b.getInt(q + 1)]
                    if (src === s) { flush(); j = job(s) }
                    j.refs += src?.tail?.also { t -> t.result.claim(); wait(j, t) }
                    if (src != null && (src.w > TileSet.SIZE || src.h > TileSet.SIZE)) j.heavy = true
                } else { j.refs += images[b.getInt(q + 1)]?.image; j.heavy = true }
            }
            Cmd.FILL_RECT, Cmd.CLEAR_RECT -> if (s.w > TileSet.SIZE || s.h > TileSet.SIZE) j.heavy = true
        }
        if (j.buf == null) j.buf = b
        val n = j.parts.size
        if (n > 0 && j.parts[n - 1] == from && j.parts[n - 2] >= 0) j.parts[n - 1] = to else { j.parts.add(from); j.parts.add(to) }
        j.bytes += to - from
    }

    private fun flush() {
        val j = open ?: return
        open = null
        val s = j.surface!!
        val before = s.tail
        s.tail = j
        j.result.claim()
        if (before != null) { wait(j, before); before.result.release() }
        s.seq += 1
        if (s.key != 0) touched[s] = j
        start(j)
    }

    /** Runs the job when nothing is left to wait for. */
    private fun start(j: Job) {
        if (j.waits.decrementAndGet() > 0) return
        if (sync || (!j.heavy && j.bytes < INLINE_BYTES)) execute(j) else queue(j)
    }
    private fun queue(j: Job) = Raster.pool.execute { execute(j); finished() }

    /** What the last batches changed on visible canvases. */
    fun commits(): List<Commit> {
        if (touched.isEmpty()) return emptyList()
        val out = touched.map { (s, j) -> Commit(s, s.seq, j.result.claim()) }
        touched.clear()
        return out
    }

    /** Frees every canvas. */
    fun close() {
        for (s in (surfaces.values + byKey.values).toSet()) retire(s)
        surfaces.clear(); byKey.clear(); images.clear(); paths.clear(); cache.clear()
    }

    // --------------------------------------------------------------------------------------------- paint
    private fun execute(j: Job) {
        if (j.work != null) j.work.invoke() else paint(j)
        for (n in j.over()) if (n.waits.decrementAndGet() == 0) { if (sync) execute(n) else queue(n) }
    }

    private fun paint(j: Job) {
        val s = j.surface!!
        val ctx = s.ctx
        fun once(): TileSet? = try {
            var ref = 0
            for (i in j.parts.indices step 2) {
                val a = j.parts[i]
                if (a < 0) { ctx.resize(-1 - a, j.parts[i + 1]); s.damaged = false } else ref = play(s, j.buf!!, a, j.parts[i + 1], j.refs, ref)
            }
            if (ctx.missing) { ctx.missing = false; s.damaged = true }
            ctx.finish()
        } catch (e: OutOfMemoryError) {
            pool.trim(); cache.clear()
            Log.e("ihn", "canvas out of memory", e)
            null
        } catch (e: RuntimeException) {
            Log.e("ihn", "canvas batch failed", e)
            null
        }
        // A drawing that starts with an empty canvas can be made again; one on top of older paint cannot.
        val out = once() ?: (if (j.parts[0] < 0) once() else null)
            ?: run { s.damaged = true; try { ctx.finish() } catch (e: Throwable) { Log.e("ihn", "canvas lost", e); ctx.tiles.retain() } }
        j.result.damaged = s.damaged
        for (r in j.refs) (r as? Job)?.result?.release()
        j.refs.clear()
        j.buf = null
        j.result.give(out)
    }

    private fun play(s: Surface, b: ByteBuffer, start: Int, end: Int, refs: List<Any?>, first: Int): Int {
        val c = s.ctx
        var ref = first
        var p = start
        fun d(i: Int) = b.getDouble(p + 8 * i)
        fun f(i: Int) = b.getDouble(p + 8 * i).toFloat()
        while (p < end) {
            val op = b.get(p).toInt()
            p += 1
            val next = Cmd.skip(b, op, p)
            when (op) {
                Cmd.SAVE -> c.save()
                Cmd.RESTORE -> c.restore()
                Cmd.SET_TRANSFORM -> c.setTransform(d(0), d(1), d(2), d(3), d(4), d(5))
                Cmd.SCALE -> c.scale(d(0), d(1))
                Cmd.TRANSLATE -> c.translate(d(0), d(1))
                Cmd.ROTATE -> c.rotate(d(0))
                Cmd.FILL_STYLE -> color(b, p)?.let(c::fillStyle)
                Cmd.STROKE_STYLE -> color(b, p)?.let(c::strokeStyle)
                Cmd.LINE_WIDTH -> c.lineWidth(d(0))
                Cmd.LINE_CAP -> c.lineCap(b.get(p).toInt())
                Cmd.LINE_JOIN -> c.lineJoin(b.get(p).toInt())
                Cmd.GLOBAL_ALPHA -> c.globalAlpha(d(0))
                Cmd.COMPOSITE -> c.composite(b.get(p).toInt())
                Cmd.LINE_DASH -> { val at = p + 1; c.lineDash(FloatArray(b.get(p).toInt() and 255) { b.getDouble(at + 8 * it).toFloat() }) }
                Cmd.BEGIN_PATH -> c.beginPath()
                Cmd.MOVE_TO -> c.moveTo(f(0), f(1))
                Cmd.LINE_TO -> c.lineTo(f(0), f(1))
                Cmd.BEZIER_TO -> c.bezierTo(f(0), f(1), f(2), f(3), f(4), f(5))
                Cmd.QUAD_TO -> c.quadTo(f(0), f(1), f(2), f(3))
                Cmd.ARC -> c.arc(f(0), f(1), f(2), d(3), d(4))
                Cmd.ROUND_RECT -> c.roundRect(f(0), f(1), f(2), f(3), f(4))
                Cmd.RECT -> c.rect(f(0), f(1), f(2), f(3))
                Cmd.CLOSE_PATH -> c.closePath()
                Cmd.CLIP -> c.clip()
                Cmd.STROKE -> c.stroke()
                Cmd.FILL -> c.fill()
                Cmd.CLEAR_RECT -> c.clearRect(f(0), f(1), f(2), f(3))
                Cmd.FILL_RECT -> c.fillRect(f(0), f(1), f(2), f(3))
                Cmd.STROKE_RECT -> c.strokeRect(f(0), f(1), f(2), f(3))
                Cmd.STROKE_PATH -> (refs[ref++] as? PathRef)?.let { c.stroke(it.shape) }
                Cmd.FILL_PATH -> (refs[ref++] as? PathRef)?.let { c.fill(it.shape) }
                Cmd.DRAW_IMAGE -> {
                    val at = p + 6
                    val a = FloatArray(b.get(p + 5).toInt() and 255) { b.getDouble(at + 8 * it).toFloat() }
                    when (val from = refs[ref++]) {
                        is Job -> { if (from.result.damaged) s.damaged = true; c.drawSurface(from.result.get(), a) }
                        is CanvasImage -> c.drawImage(from, a)
                    }
                }
                Cmd.FILTER -> c.filter(text(b, p))
                Cmd.SHADOW_COLOR -> color(b, p)?.let(c::shadowColor)
                Cmd.SHADOW_BLUR -> c.shadowBlur(d(0))
                Cmd.RADIAL_FILL -> {
                    val n = b.get(p + 48).toInt() and 255
                    val at = FloatArray(n); val colors = IntArray(n)
                    var q = p + 49
                    for (i in 0 until n) { at[i] = b.getDouble(q).toFloat(); colors[i] = color(b, q + 8) ?: 0; q += 12 + b.getInt(q + 8) }
                    c.radialFill(f(0), f(1), f(2), f(3), f(4), f(5), at, colors)
                }
                Cmd.FONT -> c.font(text(b, p))
                Cmd.TEXT_ALIGN -> c.textAlign(text(b, p))
                Cmd.TEXT_BASELINE -> c.textBaseline(text(b, p))
                Cmd.FILL_TEXT -> { val n = b.getInt(p); c.fillText(text(b, p), b.getDouble(p + 4 + n).toFloat(), b.getDouble(p + 12 + n).toFloat()) }
            }
            p = next
        }
        return ref
    }

    // ----------------------------------------------------------------------------------- images, encoders
    private fun background(work: () -> Unit) = if (sync) work() else Raster.pool.execute(work)

    private fun image(id: Int, req: Int, url: String) {
        val ref = ImageRef(null)
        images[id] = ref
        background {
            val data = loader.load(url)
            if (data == null) answer(req, 1, null)
            else { ref.image = CanvasImage(data, cache); val i = data.info!!; answer(req, 0, Writer().f64(i.width.toDouble()).f64(i.height.toDouble()).build()) }
        }
    }

    private fun encode(b: ByteBuffer, q: Int) {
        flush()
        val req = b.getInt(q + 4)
        val mime = text(b, q + 8)
        val quality = b.getDouble(q + 12 + b.getInt(q + 8))
        val s = surfaces[b.getInt(q)]
        val tail = s?.tail
        if (tail == null || s.w == 0 || s.h == 0) return answer(req, 1, null)
        val result = tail.result.claim()
        val j = Job(null) {
            val t = result.get()
            val out = if (result.damaged) null.also { result.release() } else try { compress(t.region(0, 0, t.w, t.h), mime, quality) } catch (e: OutOfMemoryError) { pool.trim(); cache.clear(); null } finally { result.release() }
            answer(req, if (out == null) 1 else 0, out)
        }
        j.heavy = true
        wait(j, tail)
        start(j)
    }

    companion object {
        private const val INLINE_BYTES = 8192
        /** Chrome's limit for one side of a canvas. */
        private const val MAX_SIDE = 32767
        private val INLINE = Context2D.Helpers { n, part -> for (i in 0 until n) part(i) }
        private val colors = ConcurrentHashMap<String, Int>()

        private fun text(b: ByteBuffer, at: Int) = String(b.array(), at + 4, b.getInt(at), Charsets.UTF_8)
        private fun color(b: ByteBuffer, at: Int): Int? {
            val s = text(b, at)
            colors[s]?.let { return it }
            val v = Css.color(s) ?: return null
            if (colors.size > 2000) colors.clear()
            colors[s] = v
            return v
        }

        private fun readPath(b: ByteBuffer, from: Int): Path {
            val path = Path()
            var p = from
            fun f(i: Int) = b.getDouble(p + 8 * i).toFloat()
            while (true) {
                val op = b.get(p).toInt()
                p += 1
                when (op) {
                    Cmd.PATH_END -> return path
                    Cmd.MOVE_TO -> path.moveTo(f(0), f(1))
                    Cmd.LINE_TO -> if (path.isEmpty) path.moveTo(f(0), f(1)) else path.lineTo(f(0), f(1))
                    Cmd.QUAD_TO -> { if (path.isEmpty) path.moveTo(f(0), f(1)); path.quadTo(f(0), f(1), f(2), f(3)) }
                    Cmd.BEZIER_TO -> { if (path.isEmpty) path.moveTo(f(0), f(1)); path.cubicTo(f(0), f(1), f(2), f(3), f(4), f(5)) }
                    Cmd.ARC -> Context2D.arc(path, f(0), f(1), f(2), b.getDouble(p + 24), b.getDouble(p + 32))
                    Cmd.RECT -> Context2D.rect(path, f(0), f(1), f(2), f(3))
                    Cmd.ROUND_RECT -> Context2D.roundRect(path, f(0), f(1), f(2), f(3), f(4))
                    Cmd.CLOSE_PATH -> if (!path.isEmpty) path.close()
                }
                p = Cmd.skip(b, op, p)
            }
        }

        fun compress(bitmap: Bitmap, mime: String, quality: Double): ByteArray? {
            val out = ByteArrayOutputStream(bitmap.width * bitmap.height / 8 + 1024)
            @Suppress("DEPRECATION")
            val ok = when (mime) {
                "image/jpeg" -> bitmap.compress(Bitmap.CompressFormat.JPEG, percent(quality, 92), out)
                "image/webp" -> bitmap.compress(if (Build.VERSION.SDK_INT >= 30) Bitmap.CompressFormat.WEBP_LOSSY else Bitmap.CompressFormat.WEBP, percent(quality, 80).coerceAtMost(if (Build.VERSION.SDK_INT >= 30) 100 else 99), out)
                else -> bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
            }
            bitmap.recycle()
            return if (ok) out.toByteArray() else null
        }
        private fun percent(q: Double, standard: Int) = if (q in 0.0..1.0) (q * 100 + 0.5).toInt() else standard
    }
}
