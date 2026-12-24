package com.local.inhousenotes

import android.graphics.Bitmap
import com.local.inhousenotes.render.CanvasEngine
import com.local.inhousenotes.render.Presenter
import com.local.inhousenotes.render.TileSet
import java.io.DataInputStream
import java.io.File
import kotlin.math.abs
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Use the production compositor on synthetic display lists emitted by the Rust editor. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PenPixelsTest {
    private val dir get() = File(requireNotNull(System.getenv("IHN_STRESS_ROOT")))

    private fun region(case: Int, bitmap: Bitmap): IntArray {
        // The entire stroke plus margin. Keep the toolbar, save light and clock out.
        val rect = IntArray(200 * 90)
        bitmap.getPixels(rect, 0, 200, 150 + (case % 2) * 220, 285 + (case / 2) * 95, 200, 90)
        return rect
    }

    private fun delta(a: Int, b: Int): Int {
        var worst = 0
        for (shift in 0..24 step 8) {
            val left = (a ushr shift) and 255
            val right = (b ushr shift) and 255
            worst = maxOf(worst, abs(left - right))
        }
        return worst
    }

    @Test fun liveAndFinal() {
        val stage = Stage(800, 1280, 1f, false)
        val results = JSONArray()
        val liveKeys = linkedSetOf<Int>()
        stage.presenter.ink = object : Presenter.InkSink {
            override fun changed(s: CanvasEngine.Surface, tiles: TileSet) {
                if (s.key < 0) liveKeys += s.key
            }
            override fun moved() {}
        }
        var matched = false
        var onlyWithoutFlag = false
        var before = IntArray(0)
        var live = IntArray(0)
        var max = 0
        var contact = 0
        var records = 0
        var phase = -1
        DataInputStream(File(dir, "ink.bin").inputStream().buffered()).use { input ->
            while (true) {
                val n = input.readInt()
                if (n > 0) {
                    require(n <= 16 * 1024 * 1024)
                    val stream = ByteArray(n)
                    input.readFully(stream)
                    stage.play(stream)
                    stage.settle()
                    records++
                    continue
                }
                if (n == -4) break
                assertEquals(phase, n)
                val picture = stage.picture()
                stage.presenter.frameDrawn()
                val pixels = region(contact, picture)
                when (n) {
                    -1 -> { before = pixels; phase = -2 }
                    -2 -> {
                        live = pixels
                        for (key in liveKeys) {
                            if (stage.presenter.locate(key) != null) matched = true
                            else if (stage.presenter.locate(key and Int.MAX_VALUE) != null) onlyWithoutFlag = true
                        }
                        phase = -3
                    }
                    -3 -> {
                        var largest = 0
                        var changed = 0
                        var liveInk = 0
                        var finalInk = 0
                        for (i in pixels.indices) {
                            val diff = delta(live[i], pixels[i])
                            largest = maxOf(largest, diff)
                            if (diff > 2) changed++
                            if (delta(before[i], live[i]) > 4) liveInk++
                            if (delta(before[i], pixels[i]) > 4) finalInk++
                        }
                        // A missing live stroke with a visible final is a measured failure.
                        // Two blank images would be an invalid comparison.
                        if (liveInk == 0 && finalInk == 0) {
                            Stage.save("missing-ink-$contact", picture)
                            fail("contact $contact has no ink, live=$liveInk final=$finalInk")
                        }
                        results.put(JSONObject().put("case", contact).put("max", largest)
                            .put("pixelsOverTwo", changed).put("liveInk", liveInk).put("finalInk", finalInk))
                        max = maxOf(max, largest)
                        contact++
                        phase = -1
                    }
                    else -> fail("unknown marker $n")
                }
                picture.recycle()
            }
            assertEquals(-1, input.read())
        }
        assertEquals(-1, phase)
        assertEquals(12, contact)
        File(dir, "raster.json").writeText(JSONObject().put("contacts", contact)
            .put("liveBindings", liveKeys.size).put("liveKeyLocated", matched)
            .put("locatedOnlyWithoutLiveBit", onlyWithoutFlag).put("streams", records).put("largestChannelDelta", max).put("cases", results).toString())
    }
}
