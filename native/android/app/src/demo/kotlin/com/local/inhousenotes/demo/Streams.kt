package com.local.inhousenotes.demo

import com.local.inhousenotes.core.Writer

/** Builds render streams byte for byte like `ihn-ui::render` and `ihn-core::render::cmd`: for tests and the demo scene. */
class Stream {
    private val out = Writer()
    fun bytes() = out.build()
    private fun record(family: Int, op: Int, body: ByteArray) = apply { out.u8(family).u8(op).i32(body.size).raw(body) }

    fun layer(id: Int, w: Float, h: Float, list: DisplayWriter.() -> Unit) = record(5, 1, Writer().i32(id).f32(w).f32(h).raw(DisplayWriter().apply(list).bytes()).build())
    fun props(id: Int, x: Float = 0f, y: Float = 0f, opacity: Float = 1f, matrix: FloatArray? = null, clip: Box? = null, blur: Float = 0f, glass: Float = 0f, saturate: Float = 1f, scrollX: Float = 0f, scrollY: Float = 0f, still: Boolean = false) =
        record(5, 2, Writer().i32(id).f32(x).f32(y).f32(opacity).u8(if (matrix != null) 1 else 0).also { w -> matrix?.forEach(w::f32) }
            .u8(if (clip != null) 1 else 0).also { w -> clip?.write(w) }.f32(blur).f32(glass).f32(saturate).f32(scrollX).f32(scrollY).u8(if (still) 1 else 0).build())
    fun free(id: Int) = record(5, 3, Writer().i32(id).build())
    fun root(id: Int, argb: Int) = record(5, 4, Writer().i32(id).i32(argb).build())
    fun imageReq(id: Int, url: String) = record(5, 5, Writer().i32(id).str(url).build())
    fun imageFree(id: Int) = record(5, 6, Writer().i32(id).build())
    fun edit(action: Int, key: Int, kind: Int, x: Float, y: Float, w: Float, h: Float, family: Int, weight: Int, size: Float, color: Int, value: String, s0: Int, s1: Int, hint: String) =
        record(5, 7, Writer().u8(action).i32(key).u8(kind).f32(x).f32(y).f32(w).f32(h).u8(family).u16(weight).u8(0).f32(size).f32(0f).i32(color).u8(0).str(value).i32(s0).i32(s1).str(hint).build())
    fun cursor(kind: Int) = record(5, 8, byteArrayOf(kind.toByte()))
    fun haptic(kind: Int) = record(5, 9, byteArrayOf(kind.toByte()))
    fun canvas(cmds: CanvasWriter.() -> Unit) = record(2, 1, CanvasWriter().apply(cmds).bytes())

    companion object {
        fun matrix2d(a: Float, b: Float, c: Float, d: Float, e: Float, f: Float) = floatArrayOf(a, b, 0f, 0f, c, d, 0f, 0f, 0f, 0f, 1f, 0f, e, f, 0f, 1f)
    }
}

class Box(val x: Float, val y: Float, val w: Float, val h: Float, val radii: FloatArray = FloatArray(8)) {
    constructor(x: Float, y: Float, w: Float, h: Float, r: Float) : this(x, y, w, h, FloatArray(8) { r })
    fun rect(o: Writer) = o.f32(x).f32(y).f32(w).f32(h)
    fun write(o: Writer) { rect(o); radii.forEach(o::f32) }
}

class DisplayWriter {
    private val o = Writer()
    fun bytes() = o.build()
    fun rect(b: Box, argb: Int) { o.u8(1); b.rect(o); color(argb) }
    fun rrect(b: Box, argb: Int) { o.u8(2); b.write(o); color(argb) }
    fun gradient(b: Box, x0: Float, y0: Float, x1: Float, y1: Float, vararg stops: Pair<Float, Int>) { o.u8(2); b.write(o); linear(x0, y0, x1, y1, stops) }
    fun pattern(b: Box, image: Int, tile: Box) { o.u8(2); b.write(o); o.u8(2).i32(image); tile.rect(o) }
    private fun color(argb: Int) { o.u8(0).i32(argb) }
    private fun linear(x0: Float, y0: Float, x1: Float, y1: Float, stops: Array<out Pair<Float, Int>>) {
        o.u8(1).f32(x0).f32(y0).f32(x1).f32(y1).u8(0).u8(stops.size)
        for ((at, c) in stops) o.f32(at).i32(c)
    }
    fun border(b: Box, widths: FloatArray, colors: IntArray, style: Int = 0) { o.u8(3); b.write(o); widths.forEach(o::f32); colors.forEach(o::i32); o.u8(style) }
    fun shadow(b: Box, dx: Float, dy: Float, blur: Float, spread: Float, argb: Int, inset: Boolean = false) { o.u8(4); b.write(o); o.f32(dx).f32(dy).f32(blur).f32(spread).i32(argb).u8(if (inset) 1 else 0) }
    fun text(x: Float, y: Float, family: Int, weight: Int, size: Float, spacing: Float, argb: Int, width: Float, s: String, decoration: Int = 0, italic: Boolean = false) {
        o.u8(5).f32(x).f32(y).u8(family).u16(weight).u8(if (italic) 1 else 0).f32(size).f32(spacing).i32(argb).u8(decoration).f32(width).str(s)
    }
    /** Applies to the text that follows. */
    fun textBlur(blur: Float) { o.u8(17).f32(blur) }
    /** `verbs`: "M x y L x y Q … C … Z". */
    fun path(m: FloatArray, fill: Int?, stroke: Int?, width: Float, cap: Int, join: Int, verbs: String, evenOdd: Boolean = false, dash: FloatArray = FloatArray(0)) {
        o.u8(6); m.forEach(o::f32)
        o.u8((if (fill != null) 1 else 0) or (if (stroke != null) 2 else 0) or (if (evenOdd) 4 else 0)).i32(fill ?: 0).i32(stroke ?: 0).f32(width).u8(cap).u8(join).u16(dash.size)
        dash.forEach(o::f32)
        verbs(verbs)
    }
    private fun verbs(s: String) {
        val t = s.trim().split(Regex("[ ,]+"))
        o.i32(t.count { it[0].isLetter() })
        for (v in t) when (v) { "M" -> o.u8(0); "L" -> o.u8(1); "Q" -> o.u8(2); "C" -> o.u8(3); "Z" -> o.u8(4); else -> o.f32(v.toFloat()) }
    }
    fun image(id: Int, dst: Box, src: Box = Box(0f, 0f, 1f, 1f), opacity: Float = 1f) { o.u8(7).i32(id); dst.write(o); src.rect(o); o.f32(opacity) }
    fun canvas(key: Int, dst: Box) { o.u8(8).i32(key); dst.write(o) }
    fun child(layer: Int) { o.u8(9).i32(layer) }
    fun clip(b: Box, inner: () -> Unit) { o.u8(10); b.write(o); inner(); o.u8(15) }
    fun clipPath(v: String, inner: () -> Unit) { o.u8(11); verbs(v); inner(); o.u8(15) }
    fun opacity(v: Float, inner: () -> Unit) { o.u8(12).f32(v); inner(); o.u8(15) }
    fun matrix(m: FloatArray, inner: () -> Unit) { o.u8(13); m.forEach(o::f32); inner(); o.u8(15) }
    fun mask(b: Box, x0: Float, y0: Float, x1: Float, y1: Float, vararg stops: Pair<Float, Int>, inner: () -> Unit) { o.u8(14); b.rect(o); linear(x0, y0, x1, y1, stops); inner(); o.u8(15) }
}

/** Method names follow `CanvasRenderingContext2D`. */
class CanvasWriter {
    private val o = Writer()
    fun bytes() = o.build()
    private fun op(code: Int, vararg v: Number) = apply { o.u8(code); v.forEach { o.f64(it.toDouble()) } }
    fun create(id: Int) = apply { o.u8(1).i32(id).u8(0) }
    fun create(id: Int, w: Int, h: Int) = apply { o.u8(1).i32(id).u8(1).i32(w).i32(h) }
    fun bind(id: Int, key: Int) = apply { o.u8(2).i32(id).i32(key) }
    fun drop(id: Int) = apply { o.u8(3).i32(id) }
    fun size(id: Int, w: Int, h: Int) = apply { o.u8(4).i32(id).i32(w).u8(5).i32(id).i32(h) }
    fun ctx(id: Int) = apply { o.u8(6).i32(id).u8(0) }
    fun select(id: Int) = apply { o.u8(7).i32(id) }
    fun save() = op(8); fun restore() = op(9)
    fun setTransform(a: Number, b: Number, c: Number, d: Number, e: Number, f: Number) = op(10, a, b, c, d, e, f)
    fun scale(x: Number, y: Number) = op(11, x, y); fun translate(x: Number, y: Number) = op(12, x, y); fun rotate(a: Number) = op(13, a)
    fun fillStyle(s: String) = apply { o.u8(14).str(s) }; fun strokeStyle(s: String) = apply { o.u8(15).str(s) }
    fun lineWidth(v: Number) = op(16, v)
    fun lineCap(v: Int) = apply { o.u8(17).u8(v) }; fun lineJoin(v: Int) = apply { o.u8(18).u8(v) }
    fun globalAlpha(v: Number) = op(19, v); fun composite(v: Int) = apply { o.u8(20).u8(v) }
    fun lineDash(vararg v: Double) = apply { o.u8(21).u8(v.size); v.forEach { o.f64(it) } }
    fun beginPath() = op(22); fun moveTo(x: Number, y: Number) = op(23, x, y); fun lineTo(x: Number, y: Number) = op(24, x, y)
    fun bezierTo(a: Number, b: Number, c: Number, d: Number, x: Number, y: Number) = op(25, a, b, c, d, x, y)
    fun quadTo(a: Number, b: Number, x: Number, y: Number) = op(26, a, b, x, y)
    fun arc(x: Number, y: Number, r: Number, a0: Number, a1: Number) = op(27, x, y, r, a0, a1)
    fun roundRect(x: Number, y: Number, w: Number, h: Number, r: Number) = op(28, x, y, w, h, r)
    fun rect(x: Number, y: Number, w: Number, h: Number) = op(29, x, y, w, h)
    fun clip() = op(30); fun stroke() = op(31); fun fill() = op(32)
    fun clearRect(x: Number, y: Number, w: Number, h: Number) = op(33, x, y, w, h)
    fun fillRect(x: Number, y: Number, w: Number, h: Number) = op(34, x, y, w, h)
    fun strokeRect(x: Number, y: Number, w: Number, h: Number) = op(35, x, y, w, h)
    fun drawCanvas(id: Int, vararg v: Number) = apply { o.u8(36).u8(0).i32(id).u8(v.size); v.forEach { o.f64(it.toDouble()) } }
    fun drawImage(id: Int, vararg v: Number) = apply { o.u8(36).u8(1).i32(id).u8(v.size); v.forEach { o.f64(it.toDouble()) } }
    fun path(id: Int, build: CanvasWriter.() -> Unit) = apply { o.u8(37).i32(id); o.raw(CanvasWriter().apply(build).bytes()); o.u8(38) }
    fun strokePath(id: Int) = apply { o.u8(39).i32(id) }; fun fillPath(id: Int) = apply { o.u8(55).i32(id) }; fun pathDrop(id: Int) = apply { o.u8(40).i32(id) }
    fun filter(s: String) = apply { o.u8(41).str(s) }
    fun shadow(color: String, blur: Number) = apply { o.u8(42).str(color); op(43, blur) }
    fun radialFill(x0: Number, y0: Number, r0: Number, x1: Number, y1: Number, r1: Number, vararg stops: Pair<Double, String>) = apply {
        op(44, x0, y0, r0, x1, y1, r1); o.u8(stops.size); stops.forEach { o.f64(it.first).str(it.second) }
    }
    fun toBlob(id: Int, req: Int, type: String, quality: Double) = apply { o.u8(46).i32(id).i32(req).str(type).f64(quality) }
    fun toDataUrl(id: Int, req: Int, type: String, quality: Double) = apply { o.u8(45).i32(id).i32(req).str(type).f64(quality) }
    fun imageUrl(id: Int, req: Int, url: String) = apply { o.u8(47).i32(id).i32(req).str(url) }
    fun font(s: String) = apply { o.u8(50).str(s) }; fun textAlign(s: String) = apply { o.u8(51).str(s) }; fun textBaseline(s: String) = apply { o.u8(52).str(s) }
    fun fillText(s: String, x: Number, y: Number) = apply { o.u8(53).str(s).f64(x.toDouble()).f64(y.toDouble()) }
    fun closePath() = op(56)
}
