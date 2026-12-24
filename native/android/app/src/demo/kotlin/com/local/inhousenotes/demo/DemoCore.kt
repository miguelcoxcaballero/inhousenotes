package com.local.inhousenotes.demo

import com.local.inhousenotes.core.Config
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.core.Platform
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Stands in for libihn.so: one scrollable page with a header; pen and mouse draw through a moving ink tile, fingers scroll. */
class DemoCore(config: Config, private val platform: Platform) : Core {
    private var w = config.w; private var h = config.h; private var dpr = config.dpr
    private var top = config.safe[0]
    private var out = Stream()
    private var dirty = true
    private var scroll = 0f; private var dragY = Float.NaN
    private var vertical = 0f
    private val stroke = ArrayList<FloatArray>()
    private var pen = -1
    var strokes = 0; private set
    var samples = 0; private set

    init { scene(); platform.wake() }

    private fun scene() {
        val page = minOf(w - 24, 900f)
        out.root(1, 0xfff5f5f0.toInt())
        out.layer(1, w, h) { child(2); child(4); child(5) }
        out.layer(2, w, PAGE + 160) {
            val b = Box(12f, 80f + top, page, PAGE, 10f)
            shadow(b, 0f, 2f, 12f, 0f, 0x33000000); rrect(b, -1); canvas(PAGE_KEY, b)
        }
        out.props(2, scrollY = scroll, clip = Box(0f, 0f, w, h))
        out.layer(4, TILE / dpr, TILE / dpr) { canvas(TILE_KEY, Box(0f, 0f, TILE / dpr, TILE / dpr)) }
        out.props(4, -9999f, 0f)
        out.layer(5, w, 56f + top) {
            rect(Box(0f, 0f, w, 56f + top), 0xb3ffffff.toInt())
            text(16f, top + 35f, 0, 700, 20f, 0f, 0xff222222.toInt(), 0f, "Inhouse Notes demo")
        }
        out.props(5, glass = 12f, saturate = 1.4f, clip = Box(0f, 0f, w, 56f + top))
        out.canvas {
            bind(1, PAGE_KEY); size(1, (page * dpr).toInt(), (PAGE * dpr).toInt()); ctx(1)
            fillStyle("#fff"); fillRect(0, 0, page * dpr, PAGE * dpr); strokeStyle("#dde6f2"); lineWidth(dpr)
            var y = 40f
            while (y < PAGE) { beginPath(); moveTo(0, y * dpr); lineTo(page * dpr, y * dpr); stroke(); y += 28 }
            bind(2, TILE_KEY); size(2, TILE, TILE); ctx(2)
        }
        dirty = true
    }

    private fun flush() = if (dirty) Core.HAS_STREAM else 0
    override fun frame(timeMs: Double) = flush()
    override fun stream(): ByteBuffer? {
        if (!dirty) return null
        dirty = false
        val b = out.bytes(); out = Stream()
        return ByteBuffer.allocateDirect(b.size).put(b).also { it.flip() }
    }

    override fun pointer(buf: ByteBuffer, len: Int): Int {
        val b = buf.duplicate().order(ByteOrder.LITTLE_ENDIAN).apply { position(0) }
        val action = b.get().toInt(); val type = b.get().toInt(); val id = b.int; b.int; b.int
        val n = b.int
        for (i in 0 until n) {
            val x = b.float; val y = b.float; b.double; val p = b.float; b.float; b.float; b.int
            samples += 1
            if (type == 3) { if (action == 1) dragY = y + scroll else if (action == 2 && !dragY.isNaN()) scroll = (dragY - y).coerceIn(0f, maxOf(0f, PAGE + 160 - h)) else if (action >= 3) dragY = Float.NaN }
            else if (action == 1) { pen = id; stroke.clear(); stroke += floatArrayOf(x, y, p) }
            else if (id == pen && action == 2) stroke += floatArrayOf(x, y, p)
        }
        if (type == 3) { out.props(2, scrollY = scroll, clip = Box(0f, 0f, w, h)); dirty = true; return flush() }
        if (id != pen || action == 5) return 0
        if (action >= 3) { commit(); pen = -1 } else tile()
        dirty = true
        return flush() or Core.CONSUMED
    }

    private fun CanvasWriter.ink(dx: Float, dy: Float) {
        strokeStyle("#1a3fa0"); lineWidth(3 * dpr); lineCap(1); lineJoin(0); beginPath()
        stroke.forEachIndexed { i, s -> val x = (s[0] - dx) * dpr; val y = (s[1] - dy) * dpr; if (i == 0) { moveTo(x, y); lineTo(x + .01, y) } else lineTo(x, y) }
        stroke()
    }
    /** The tail of the stroke lives in the tile; what leaves it goes to the page at once. */
    private fun tile() {
        val last = stroke.last(); val side = TILE / dpr
        val first = stroke.first()
        if (kotlin.math.abs(last[0] - first[0]) > side / 2 - 8 || kotlin.math.abs(last[1] - first[1]) > side / 2 - 8) { page(); stroke.subList(0, stroke.size - 1).clear() }
        val x = stroke.first()[0] - side / 2; val y = stroke.first()[1] - side / 2
        out.canvas { select(2); clearRect(0, 0, TILE, TILE); ink(x, y) }
        out.props(4, x, y)
    }
    private fun page() { out.canvas { select(1); ink(12f, 80f + top - scroll) } }
    private fun commit() { page(); strokes += 1; out.canvas { select(2); clearRect(0, 0, TILE, TILE) }; out.props(4, -9999f, 0f) }

    override fun key(down: Boolean, key: String, code: String, meta: Int) = 0
    override fun textEdit(key: Int, value: String, selStart: Int, selEnd: Int, action: Int) = 0
    override fun wheel(x: Float, y: Float, dx: Float, dy: Float, meta: Int): Int { scroll = (scroll + dy).coerceIn(0f, maxOf(0f, PAGE + 160 - h)); out.props(2, scrollY = scroll, clip = Box(0f, 0f, w, h)); dirty = true; return flush() or Core.CONSUMED }
    override fun lifecycle(code: Int, a: Double, b: Double, c: Double, s: String) {}
    override fun viewport(w: Float, h: Float, dpr: Float, top: Float, right: Float, bottom: Float, left: Float) { this.w = w; this.h = h; this.dpr = dpr; this.top = top; scene(); platform.wake() }
    override fun media(dark: Boolean, reducedMotion: Boolean, hover: Boolean, finePointer: Boolean) {}
    override fun complete(req: Int, status: Int, data: ByteArray?) {}
    override fun message(chan: Int, data: ByteArray) {}
    override fun imageLoaded(image: Int, w: Int, h: Int) {}
    override fun back() = false
    override fun test(name: String, args: String) = ""
    override fun destroy() {}

    private companion object { const val PAGE = 1300f; const val TILE = 256; const val PAGE_KEY = 101; const val TILE_KEY = 102 }
}
