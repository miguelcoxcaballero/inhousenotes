package com.local.inhousenotes

import android.graphics.Paint
import com.local.inhousenotes.render.Fonts
import com.local.inhousenotes.services.Intl
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** The widths that the layout gets for the fonts of the device are the widths that are drawn. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class DeviceFontsTest {
    private val fonts = Fonts(RuntimeEnvironment.getApplication().assets)
    private fun widths(family: Int, weight: Int, text: String) = Intl.run(64, "$family\u0000$weight\u00000\u0000$text").split(' ').map(String::toFloat)
    private fun drawn(p: Paint, text: String) = p.getRunAdvance(text, 0, text.length, 0, text.length, false, text.length)

    /** FreeType rounds each advance to 1/64 px. */
    private fun rounding(text: String) = 0.01f + text.length / 128f

    @Test fun widthsAreThoseOfThePaint() {
        for (text in listOf("Waiting to", "upload", "Конспект лекций", "数学ノート 微分積分", "📐 Geometry 👩‍🏫", "AV To\u0000Wa"))
            for (family in listOf(Fonts.SYSTEM, Fonts.MONO)) for (weight in listOf(400, 500, 700)) for (size in listOf(11f, 28.875f, 42f)) {
                val p = Paint().also { fonts.apply(it, family, weight, false, size, 0f) }
                val w = widths(family, weight, text)
                assertEquals(text.length, w.size)
                assertEquals("$text, $family $weight $size", drawn(p, text), w.sum() * size, rounding(text))
            }
    }

    /** A document name in Comfortaa: the characters which that face lacks come from the device. */
    @Test fun missingCharactersOfABundledFace() {
        val p = Paint().also { fonts.apply(it, Fonts.COMFORTAA, 600, false, 36f, 0f) }
        for (text in listOf("数学ノート", "👩‍🏫")) assertEquals(text, drawn(p, text), widths(Fonts.SYSTEM, 600, text).sum() * 36, rounding(text))
    }

    @Test fun metrics() {
        val (ascent, descent, gap, x) = Intl.run(65, "2\u0000500\u00000").split(' ').map(String::toFloat)
        val m = Paint().also { fonts.apply(it, Fonts.SYSTEM, 500, false, 100f, 0f) }.fontMetrics
        assertEquals(-m.ascent / 100, ascent, 1e-3f); assertEquals(m.descent / 100, descent, 1e-3f); assertEquals(m.leading / 100, gap, 1e-3f)
        assertTrue("x-height $x", x in 0.4f..0.7f)
    }
}
