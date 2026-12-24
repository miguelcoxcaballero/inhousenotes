package com.local.inhousenotes.render

import android.graphics.DashPathEffect
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import com.local.inhousenotes.core.Reader

/** The decoded content of one layer. Bytes: `render.rs` `List`; lengths are CSS px there and device px here. */
internal class DisplayList(val items: Array<Item>, val images: IntArray, val canvases: IntArray, val children: IntArray) {
    companion object {
        val EMPTY = DisplayList(emptyArray(), IntArray(0), IntArray(0), IntArray(0))
        private val CAPS = arrayOf(Paint.Cap.BUTT, Paint.Cap.ROUND, Paint.Cap.SQUARE)
        private val JOINS = arrayOf(Paint.Join.MITER, Paint.Join.ROUND, Paint.Join.BEVEL)

        fun decode(r: Reader, d: Float, fonts: Fonts): DisplayList = Decoder(r, d, fonts).run()
    }

    private class Decoder(private val r: Reader, private val d: Float, private val fonts: Fonts) {
        private val items = ArrayList<Item>()
        private val images = ArrayList<Int>()
        private val canvases = ArrayList<Int>()
        private val children = ArrayList<Int>()
        /** Open saves; a mask is applied by its own restore. */
        private val saves = ArrayList<MaskItem?>()

        private fun px() = r.f32() * d
        private fun rect(): RectF { val x = px(); val y = px(); return RectF(x, y, x + px(), y + px()) }
        private fun rrect() = RRect(rect(), FloatArray(8) { px() }.also(::fit))
        private fun fit(radii: FloatArray) { for (i in radii.indices) if (!(radii[i] > 0f)) radii[i] = 0f }

        private fun fill(): Fill = when (val kind = r.u8()) {
            0 -> Fill(r.i32())
            1 -> {
                val x0 = px(); val y0 = px(); val x1 = px(); val y1 = px()
                val repeat = r.u8() != 0
                val n = r.u8()
                val at = FloatArray(n); val colors = IntArray(n)
                for (i in 0 until n) { at[i] = r.f32(); colors[i] = r.i32() }
                Fill.linear(x0, y0, x1, y1, repeat, at, colors)
            }
            2 -> { val id = r.i32(); images += id; Fill.pattern(id, rect()) }
            else -> error("ihn: paint $kind")
        }

        /** The path; with [parts] every contour is also added to it as a path of its own. */
        private fun verbs(scale: Float, parts: ArrayList<Path>? = null): Path {
            val all = Path()
            var p = all
            for (i in 0 until r.i32()) when (val v = r.u8()) {
                0 -> { if (parts != null) p = Path().also(parts::add); p.moveTo(r.f32() * scale, r.f32() * scale) }
                1 -> p.lineTo(r.f32() * scale, r.f32() * scale)
                2 -> p.quadTo(r.f32() * scale, r.f32() * scale, r.f32() * scale, r.f32() * scale)
                3 -> p.cubicTo(r.f32() * scale, r.f32() * scale, r.f32() * scale, r.f32() * scale, r.f32() * scale, r.f32() * scale)
                4 -> p.close()
                else -> error("ihn: verb $v")
            }
            parts?.forEach(all::addPath)
            return all
        }

        /** A CSS px matrix `a b c d e f` acting on device px. */
        private fun matrix(scaled: Boolean): Matrix {
            val a = r.f32(); val b = r.f32(); val c = r.f32(); val e = r.f32(); val x = r.f32() * d; val y = r.f32() * d
            val k = if (scaled) d else 1f
            return Matrix().apply { setValues(floatArrayOf(a * k, c * k, x, b * k, e * k, y, 0f, 0f, 1f)) }
        }

        /** The scale of a matrix that only moves, turns and scales evenly; 0 for any other. */
        private fun similarity(m: Matrix): Float {
            val v = FloatArray(9).also(m::getValues)
            val a = v[0]; val b = v[3]; val c = v[1]; val e = v[4]
            val k = Math.hypot(a.toDouble(), b.toDouble()).toFloat()
            return if (k > 0f && Math.abs(a - e) <= k * 1e-4f && Math.abs(b + c) <= k * 1e-4f) k else 0f
        }

        private fun path(): Item {
            val m = matrix(scaled = true)
            val flags = r.u8()
            val fill = r.i32(); val stroke = r.i32()
            val width = r.f32(); val cap = r.u8(); val join = r.u8()
            val dash = FloatArray(r.u16()) { r.f32() }
            val parts = ArrayList<Path>()
            val path = verbs(1f, parts)
            if (flags and 4 != 0) path.fillType = Path.FillType.EVEN_ODD
            val f = if (flags and 1 != 0 && fill ushr 24 != 0) Paint(Paint.ANTI_ALIAS_FLAG).apply { color = fill } else null
            val s = if (flags and 2 != 0 && stroke ushr 24 != 0 && width > 0) Paint(Paint.ANTI_ALIAS_FLAG).apply {
                style = Paint.Style.STROKE
                color = stroke
                strokeWidth = width
                strokeCap = CAPS[cap]
                strokeJoin = JOINS[join]
                if (dash.size >= 2 && dash.any { it > 0 }) pathEffect = DashPathEffect(if (dash.size % 2 == 0) dash else dash + dash, 0f)
            } else null
            // The GPU draws one big path of many contours (the handwriting of the Welcome pages) without antialiasing, and
            // small ones with it: an opaque stroke is drawn contour by contour, in device px.
            val k = similarity(m)
            if (k > 0f && (dash.isEmpty() || dash.none { it > 0 })) {
                s?.strokeWidth = width * k
                val list = if (f == null && stroke ushr 24 == 255) parts else listOf(path)
                list.forEach { it.transform(m) }
                return PathItem(null, list, f, s)
            }
            return PathItem(m, listOf(path), f, s)
        }

        /** `text-shadow`: the text of the next item, blurred. */
        private fun blurred(): Item {
            val blur = px()
            val code = r.u8()
            check(code == 5) { "ihn: blur before item $code" }
            return text(blur)
        }
        private fun text(blur: Float = 0f): Item {
            val x = px(); val y = px()
            val family = r.u8(); val weight = r.u16(); val italic = r.u8() != 0
            val size = px(); val spacing = px()
            val p = Paint()
            p.color = r.i32()
            val decoration = r.u8()
            val width = px()
            val text = r.str()
            fonts.apply(p, family, weight, italic, size, spacing)
            return TextItem(x, y, p, size, spacing, decoration, width, text, family <= Fonts.DM_SANS, blur)
        }

        fun run(): DisplayList {
            while (r.left > 0) {
                val item: Item = when (val code = r.u8()) {
                    1 -> RectItem(RRect(rect(), FloatArray(8)), fill())
                    2 -> RectItem(rrect(), fill())
                    3 -> { val o = rrect(); BorderItem(o, FloatArray(4) { px() }, IntArray(4) { r.i32() }, r.u8()) }
                    4 -> { val b = rrect(); ShadowItem(b, px(), px(), px(), px(), r.i32(), r.u8() != 0) }
                    5 -> text()
                    6 -> path()
                    7 -> {
                        val id = r.i32()
                        images += id
                        val dst = rrect()
                        val sx = r.f32(); val sy = r.f32()
                        ImageItem(id, dst, RectF(sx, sy, sx + r.f32(), sy + r.f32()), r.f32())
                    }
                    8 -> { val key = r.i32(); canvases += key; CanvasItem(key, rrect()) }
                    9 -> ChildItem(r.i32().also { children += it })
                    10 -> { saves += null; ClipItem(rrect(), null) }
                    11 -> { saves += null; ClipItem(null, verbs(d)) }
                    12 -> { saves += null; OpacityItem(r.f32()) }
                    13 -> { saves += null; MatrixItem(matrix(scaled = false)) }
                    14 -> MaskItem(rect(), fill()).also { saves += it }
                    15 -> RestoreItem(saves.removeAt(saves.size - 1))
                    16 -> { saves += null; ColourItem(FloatArray(20) { i -> r.f32() * if (i % 5 == 4) 255f else 1f }) }
                    17 -> blurred()
                    else -> error("ihn: display item $code at ${r.pos}")
                }
                items += item
            }
            check(saves.isEmpty()) { "ihn: ${saves.size} unbalanced saves" }
            return DisplayList(items.toTypedArray(), images.toIntArray(), canvases.toIntArray(), children.toIntArray())
        }
    }
}
