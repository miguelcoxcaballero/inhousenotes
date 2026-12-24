package com.local.inhousenotes.render

import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.os.Build

/** The bundled faces, picked with the CSS weight-matching rules. */
class Fonts(private val assets: AssetManager) {
    companion object {
        /** `computed::Family`. */
        const val COMFORTAA = 0
        const val DM_SANS = 1
        const val SYSTEM = 2
        const val MONO = 3
        private val FILES = arrayOf(
            mapOf(400 to "ui-0", 500 to "ui-1", 600 to "ui-2", 700 to "ui-3"),
            mapOf(400 to "ui-4", 500 to "ui-5", 600 to "ui-6"),
        )

        /**
         * The share of the letter spacing that this Android version puts before the first glyph: half of it before
         * Android 15, none since. CSS puts all of it after each glyph.
         */
        val spacingLead: Float by lazy {
            val b = Bitmap.createBitmap(60, 24, Bitmap.Config.ALPHA_8)
            val p = Paint().apply { textSize = 20f; letterSpacing = 2f }
            Canvas(b).drawText("I", 0f, 20f, p)
            // Half of the spacing is 20 px; the glyph itself is far narrower.
            val row = ByteArray(b.rowBytes * b.height).also { b.copyPixelsToBuffer(java.nio.ByteBuffer.wrap(it)) }
            val first = (0 until 60).firstOrNull { x -> (0 until 24).any { y -> row[y * b.rowBytes + x] != 0.toByte() } } ?: 0
            if (first >= 18) 0.5f else 0f
        }

        /** CSS Fonts 4 §5.2: 400–500 try up to 500 first, lighter weights look down, bolder ones up. */
        fun match(wanted: Int, available: Collection<Int>): Int {
            val up = available.filter { it >= wanted }.sorted()
            val down = available.filter { it < wanted }.sortedDescending()
            return when {
                wanted in 400..500 -> up.firstOrNull { it <= 500 } ?: down.firstOrNull() ?: up.first()
                wanted < 400 -> (available.filter { it <= wanted }.maxOrNull()) ?: up.first()
                else -> up.firstOrNull() ?: down.first()
            }
        }
    }

    private val faces = HashMap<Int, Typeface>()

    @Synchronized fun face(family: Int, weight: Int, italic: Boolean): Typeface {
        val files = FILES.getOrNull(family)
        val picked = if (files != null) match(weight, files.keys) else weight.coerceIn(1, 1000)
        return faces.getOrPut(family shl 16 or (picked shl 1) or (if (italic) 1 else 0)) {
            if (files != null) return@getOrPut Typeface.createFromAsset(assets, "fonts/${files.getValue(picked)}.ttf")
            val base = if (family == MONO) Typeface.MONOSPACE else Typeface.SANS_SERIF
            if (Build.VERSION.SDK_INT >= 28) Typeface.create(base, picked, italic)
            else Typeface.create(base, (if (picked >= 600) Typeface.BOLD else 0) or (if (italic) Typeface.ITALIC else 0))
        }
    }

    /** `size` and `spacing` in px of the target canvas. Glyphs are placed and shaped like Chrome's: no hinting, linear metrics. */
    fun apply(p: Paint, family: Int, weight: Int, italic: Boolean, size: Float, spacing: Float) {
        p.isAntiAlias = true
        p.isSubpixelText = true
        p.isLinearText = true
        p.hinting = Paint.HINTING_OFF
        p.typeface = face(family, weight, italic)
        p.textSize = size
        p.textSkewX = if (italic && family <= DM_SANS) -0.25f else 0f
        p.letterSpacing = if (size > 0 && spacing != 0f) spacing / size else 0f
        // CSS turns optional ligatures off when letters are spaced.
        p.fontFeatureSettings = if (spacing != 0f) "'liga' 0, 'clig' 0" else null
    }
}
