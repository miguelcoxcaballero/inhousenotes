package com.local.inhousenotes.render

import android.graphics.Color
import android.graphics.ColorMatrix
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

/** The CSS values that reach canvas commands as text: colours, `font` and `filter`. */
internal object Css {
    private val named = mapOf(
        "transparent" to 0, "black" to Color.BLACK, "white" to Color.WHITE, "red" to 0xffff0000.toInt(), "green" to 0xff008000.toInt(),
        "blue" to 0xff0000ff.toInt(), "yellow" to 0xffffff00.toInt(), "orange" to 0xffffa500.toInt(), "gray" to 0xff808080.toInt(),
        "grey" to 0xff808080.toInt(), "purple" to 0xff800080.toInt(), "pink" to 0xffffc0cb.toInt(), "brown" to 0xffa52a2a.toInt(),
        "cyan" to 0xff00ffff.toInt(), "magenta" to 0xffff00ff.toInt(), "lime" to 0xff00ff00.toInt(), "navy" to 0xff000080.toInt(),
        "teal" to 0xff008080.toInt(), "olive" to 0xff808000.toInt(), "maroon" to 0xff800000.toInt(), "silver" to 0xffc0c0c0.toInt(),
    )

    /** ARGB, or null for a value a browser would ignore. */
    fun color(text: String): Int? {
        val s = text.trim().lowercase()
        if (s.startsWith("#")) return hex(s)
        named[s]?.let { return it }
        val open = s.indexOf('(')
        if (open < 0 || !s.endsWith(")")) return null
        val parts = s.substring(open + 1, s.length - 1).split(',', ' ', '/').filter { it.isNotEmpty() }
        if (parts.size < 3) return null
        fun number(v: String, full: Float): Float? = if (v.endsWith("%")) v.dropLast(1).toFloatOrNull()?.let { it / 100 * full } else v.toFloatOrNull()
        val alpha = ((parts.getOrNull(3)?.let { number(it, 1f) ?: return null } ?: 1f).coerceIn(0f, 1f) * 255).roundToInt()
        return when (s.substring(0, open)) {
            "rgb", "rgba" -> {
                val c = parts.take(3).map { (number(it, 255f) ?: return null).roundToInt().coerceIn(0, 255) }
                Color.argb(alpha, c[0], c[1], c[2])
            }
            "hsl", "hsla" -> {
                val h = parts[0].removeSuffix("deg").toFloatOrNull() ?: return null
                val sat = (number(parts[1], 1f) ?: return null).coerceIn(0f, 1f)
                val l = (number(parts[2], 1f) ?: return null).coerceIn(0f, 1f)
                fun f(n: Float): Int {
                    val k = (n + h / 30f).mod(12f)
                    return ((l - sat * minOf(l, 1 - l) * maxOf(-1f, minOf(k - 3, 9 - k, 1f))) * 255).roundToInt()
                }
                Color.argb(alpha, f(0f), f(8f), f(4f))
            }
            else -> null
        }
    }

    private fun hex(s: String): Int? {
        val v = s.substring(1).toLongOrNull(16) ?: return null
        fun d(i: Int) = ((v shr (4 * i)) and 15).toInt() * 17
        return when (s.length) {
            4 -> Color.rgb(d(2), d(1), d(0))
            5 -> Color.argb(d(0), d(3), d(2), d(1))
            7 -> (v or 0xff000000).toInt()
            9 -> ((v shr 8) or ((v and 255) shl 24)).toInt()
            else -> null
        }
    }

    class Font(val family: Int, val weight: Int, val italic: Boolean, val size: Float)

    /** `[italic] [weight] <size>px[/line-height] <family…>`. */
    fun font(text: String): Font? {
        val m = Regex("^(.*?)([0-9.]+)px(?:/\\S+)?\\s+(.+)$").find(text.trim()) ?: return null
        val style = m.groupValues[1].lowercase().split(' ')
        val family = m.groupValues[3].lowercase()
        val weight = style.firstNotNullOfOrNull { if (it == "bold") 700 else it.toIntOrNull() } ?: 400
        val kind = when {
            "comfortaa" in family -> Fonts.COMFORTAA
            "dm sans" in family -> Fonts.DM_SANS
            "mono" in family -> Fonts.MONO
            else -> Fonts.SYSTEM
        }
        return Font(kind, weight, "italic" in style, m.groupValues[2].toFloatOrNull() ?: return null)
    }

    /** The colour functions of `filter` as one matrix; null = no change. */
    fun filter(text: String): ColorMatrix? {
        var out: ColorMatrix? = null
        for (m in Regex("([a-z-]+)\\(([^)]*)\\)").findAll(text)) {
            val raw = m.groupValues[2].trim()
            val v = if (raw.endsWith("%")) raw.dropLast(1).toFloatOrNull()?.div(100) else raw.removeSuffix("deg").toFloatOrNull()
            val step = matrix(m.groupValues[1], v ?: 1f) ?: continue
            out = (out ?: ColorMatrix()).apply { postConcat(step) }
        }
        return out
    }

    private fun matrix(name: String, v: Float): ColorMatrix? = when (name) {
        "brightness" -> ColorMatrix().apply { setScale(v, v, v, 1f) }
        "opacity" -> ColorMatrix().apply { setScale(1f, 1f, 1f, v.coerceIn(0f, 1f)) }
        "contrast" -> (127.5f * (1 - v)).let { o -> ColorMatrix(floatArrayOf(v, 0f, 0f, 0f, o, 0f, v, 0f, 0f, o, 0f, 0f, v, 0f, o, 0f, 0f, 0f, 1f, 0f)) }
        "invert" -> (1 - 2 * v).let { k -> ColorMatrix(floatArrayOf(k, 0f, 0f, 0f, 255 * v, 0f, k, 0f, 0f, 255 * v, 0f, 0f, k, 0f, 255 * v, 0f, 0f, 0f, 1f, 0f)) }
        "saturate" -> saturation(v)
        "grayscale" -> saturation(1 - v.coerceIn(0f, 1f))
        "hue-rotate" -> {
            val c = cos(Math.toRadians(v.toDouble())).toFloat(); val s = sin(Math.toRadians(v.toDouble())).toFloat()
            ColorMatrix(floatArrayOf(
                .213f + c * .787f - s * .213f, .715f - c * .715f - s * .715f, .072f - c * .072f + s * .928f, 0f, 0f,
                .213f - c * .213f + s * .143f, .715f + c * .285f + s * .140f, .072f - c * .072f - s * .283f, 0f, 0f,
                .213f - c * .213f - s * .787f, .715f - c * .715f + s * .715f, .072f + c * .928f + s * .072f, 0f, 0f,
                0f, 0f, 0f, 1f, 0f))
        }
        else -> null
    }

    /** The matrix of CSS `saturate()` (Android's own uses other luminance weights). */
    fun saturation(s: Float) = ColorMatrix(floatArrayOf(
        .213f + .787f * s, .715f - .715f * s, .072f - .072f * s, 0f, 0f,
        .213f - .213f * s, .715f + .285f * s, .072f - .072f * s, 0f, 0f,
        .213f - .213f * s, .715f - .715f * s, .072f + .928f * s, 0f, 0f,
        0f, 0f, 0f, 1f, 0f))
}
