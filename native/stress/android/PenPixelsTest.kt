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
        val results = JSONArray()
        var records = 0
        for (series in 0..2) {
            val stage = Stage(800, 1280, 1f, false)
            try {
                records += replay(stage, series, results)
            } finally {
                stage.presenter.engine.close()
            }
        }
        val rows = List(results.length()) { results.getJSONObject(it) }
        assertEquals(36, rows.size)
        val max = rows.maxOf { it.getInt("max") }
        File(dir, "raster.json").writeText(JSONObject().put("contacts", rows.size)
            .put("liveBindings", rows.count { it.getBoolean("bound") })
            .put("liveKeyLocated", rows.all { it.getBoolean("located") })
            .put("locatedOnlyWithoutLiveBit", rows.any { it.getBoolean("masked") })
            .put("streams", records).put("largestChannelDelta", max).put("cases", results).toString())
    }

    private fun replay(stage: Stage, series: Int, results: JSONArray): Int {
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
        val centers = mutableListOf<Pair<Float, Float>>()
        var contact = 0
        var records = 0
        var phase = -1
        DataInputStream(File(dir, "ink-$series.bin").inputStream().buffered()).use { input ->
            while (true) {
                val n = input.readInt()
                if (n > 0) {
                    require(n <= 16 * 1024 * 1024)
                    val stream = ByteArray(n)
                    input.readFully(stream)
                    stage.play(stream)
                    stage.settle()
                    if (phase == -2) {
                        for (key in liveKeys) {
                            val rect = stage.presenter.locate(key) ?: continue
                            val center = rect.centerX() to rect.centerY()
                            if (centers.lastOrNull() != center) centers += center
                        }
                    }
                    records++
                    continue
                }
                if (n == -4) break
                assertEquals(phase, n)
                val picture = stage.picture()
                stage.presenter.frameDrawn()
                val pixels = region(contact, picture)
                when (n) {
                    -1 -> {
                        liveKeys.clear()
                        centers.clear()
                        matched = false
                        onlyWithoutFlag = false
                        before = pixels
                        phase = -2
                    }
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
                        var peak = -1
                        var left = Int.MAX_VALUE
                        var right = Int.MIN_VALUE
                        var liveInk = 0
                        var finalInk = 0
                        for (i in pixels.indices) {
                            val diff = delta(live[i], pixels[i])
                            if (diff > largest) {
                                largest = diff
                                peak = i
                            }
                            if (diff > 2) {
                                changed++
                                left = minOf(left, i % 200)
                                right = maxOf(right, i % 200)
                            }
                            if (delta(before[i], live[i]) > 4) liveInk++
                            if (delta(before[i], pixels[i]) > 4) finalInk++
                        }
                        // A missing live stroke with a visible final is a measured failure.
                        // Two blank images would be an invalid comparison.
                        if (liveInk == 0 && finalInk == 0) {
                            Stage.save("missing-ink-$series-$contact", picture)
                            fail("contact $contact has no ink, live=$liveInk final=$finalInk")
                        }
                        // Report offsets in the original pointer coordinate system.
                        val dx = 185 + (contact % 2) * 220
                        val dy = 330 + (contact / 2) * 95
                        val coords = JSONArray()
                        for ((x,y) in centers) coords.put(JSONArray().put((x-dx).toDouble()).put((y-dy).toDouble()))
                        val row = JSONObject().put("series", series).put("case", contact).put("max", largest)
                            .put("pixelsOverTwo", changed).put("liveInk", liveInk).put("finalInk", finalInk)
                            .put("bound", liveKeys.isNotEmpty()).put("located", matched).put("masked", onlyWithoutFlag)
                            .put("tileCenters", coords)
                        if (peak >= 0) row.put("peak", JSONArray().put(peak % 200 - 35).put(peak / 200 - 45))
                        if (changed > 0) row.put("extentX", JSONArray().put(left - 35).put(right - 35))
                        results.put(row)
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
        return records
    }
}
