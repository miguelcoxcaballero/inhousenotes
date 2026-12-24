package com.local.inhousenotes

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import com.local.inhousenotes.core.Writer
import com.local.inhousenotes.demo.Box
import com.local.inhousenotes.demo.Stream
import com.local.inhousenotes.render.Cmd
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.util.Base64

/**
 * The canvas commands that Rust makes for the recorded scenes of tests/v6/fixtures/traces, on the canvases of the app and
 * on those of Chromium (`src/test/chrome/scenes.mjs`). Twin of tests/v6/e2e/internal-canvas.spec.mjs. The commands are
 * made by `IHN_CMD_DUMP=<dir> cargo test -p ihn-core render::tests`; the folder and that of the pictures are the
 * environment variables IHN_CMD_DUMP and IHN_CMD_PICTURES. Without them the tests are skipped, not passed.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class SceneTest {
    @Test fun thumbnails() = scene("thumbnails")
    @Test fun inkPen() = scene("ink-pen")
    @Test fun inkHighlighter() = scene("ink-highlighter")
    @Test fun pagePreview() = scene("page-preview")
    @Test fun scrollPreview() = scene("scroll-preview")
    @Test fun densePageErase() = scene("dense-page-erase")

    private fun scene(name: String) {
        val dumps = System.getenv("IHN_CMD_DUMP"); val pictures = System.getenv("IHN_CMD_PICTURES")
        org.junit.Assume.assumeTrue(dumps != null && pictures != null)
        val dump = JSONObject(File(dumps!!, "$name.json").readText())
        val dom = dump.getJSONArray("dom"); val segments = dump.getJSONArray("segments")
        // The recorded page had its canvases with their sizes. Here they are said right after the command that binds each.
        val sized = HashSet<Int>()
        val commands = List(segments.length()) { n ->
            val from = Base64.getDecoder().decode(segments.getString(n)); val b = java.nio.ByteBuffer.wrap(from).order(java.nio.ByteOrder.LITTLE_ENDIAN)
            val to = Writer(); var done = 0
            for (at in 0..from.size - 9) {
                if (from[at] != Cmd.BIND.toByte() || at < done) continue
                val d = (0 until dom.length()).map { dom.getJSONArray(it) }.find { it.getInt(0) == b.getInt(at + 5) } ?: continue
                to.raw(from.copyOfRange(done, at + 9)).u8(Cmd.WIDTH).i32(b.getInt(at + 1)).i32(d.getInt(2)).u8(Cmd.HEIGHT).i32(b.getInt(at + 1)).i32(d.getInt(3))
                done = at + 9; assertTrue("$name: bound twice", sized.add(d.getInt(0)))
            }
            to.raw(from.copyOfRange(done, from.size)).build()
        }
        assertEquals("$name: every canvas is bound", dom.length(), sized.size)
        val wanted = File(pictures!!).listFiles()!!.filter { it.name.startsWith("$name-") }.associateBy { it.name.removePrefix("$name-").removeSuffix(".png") }
        assertTrue("$name has reference pictures", wanted.isNotEmpty())
        var looked = 0
        fun run(w: Int, h: Int, key: Int?): Stage {
            val stage = Stage(w, h, 1f, true)
            stage.play(Stream().root(1, -1).layer(1, w.toFloat(), h.toFloat()) { if (key != null) canvas(key, Box(0f, 0f, w.toFloat(), h.toFloat())) }.bytes())
            for (c in commands) stage.play(Writer().u8(2).u8(1).i32(c.size).raw(c).build())
            return stage
        }
        for (i in 0 until maxOf(1, dom.length())) {
            val d = dom.optJSONArray(i)
            val stage = run(d?.getInt(2) ?: 1, d?.getInt(3) ?: 1, d?.getInt(0))
            if (d != null) { check("$name canvas ${d.getString(1)}", stage.picture(), onWhite(Stage.load(wanted.getValue("canvas-${d.getInt(0)}"))!!)); looked++ }
            if (i > 0) continue
            val encoded = wanted.filterKeys { it.startsWith("encoded-") }
            stage.settle { stage.answers.size >= encoded.size }
            assertEquals("$name: every encoder answers", encoded.keys, stage.answers.keys.map { "encoded-$it" }.toSet())
            for ((k, file) in encoded) {
                val (status, data) = stage.answers.getValue(k.removePrefix("encoded-").toInt())
                assertEquals("$name $k", 0, status)
                val text = String(data!!, 0, minOf(5, data.size)) == "data:"
                val bytes = if (text) Base64.getDecoder().decode(String(data).substringAfter(',')) else data
                check("$name $k", BitmapFactory.decodeByteArray(bytes, 0, bytes.size), Stage.load(file)!!); looked++
            }
        }
        assertEquals("$name: every picture compared", wanted.size, looked)
    }

    private fun onWhite(b: Bitmap) = Bitmap.createBitmap(b.width, b.height, Bitmap.Config.ARGB_8888).also { android.graphics.Canvas(it).run { drawColor(Color.WHITE); drawBitmap(b, 0f, 0f, null) } }

    private fun check(what: String, got: Bitmap, want: Bitmap) {
        assertEquals("$what: size", want.width to want.height, got.width to got.height)
        val (mean, far) = Stage.compare(got, want)
        val ink = share(want); val small = want.width < 250; val block = blocks(got, want)
        println("%s %d×%d mean %.3f far %.3f%% ink %.2f%% / %.2f%% block %.1f".format(what, got.width, got.height, mean, far * 100, share(got) * 100, ink * 100, block))
        // A preview is a shrunk JPEG: each has its own noise there, but no part may be lighter or darker.
        if (small) return assertTrue("$what: block $block", block < 8)
        // Edges of lines are drawn by two rasterizers; a missing or displaced line changes these numbers.
        assertTrue("$what: mean $mean", mean < 0.1)
        assertTrue("$what: far $far", far < 0.0005)
        assertEquals("$what: ink", ink, share(got), 0.0001 + ink * 0.01)
    }

    /** The largest difference between the averages of the same 8 × 8 pixels. */
    private fun blocks(a: Bitmap, b: Bitmap): Double {
        fun light(m: Bitmap) = IntArray(m.width * m.height).also { m.getPixels(it, 0, m.width, 0, 0, m.width, m.height) }.map { (Color.red(it) + Color.green(it) + Color.blue(it)) / 3.0 }
        val p = light(a); val q = light(b); var most = 0.0
        for (y in 0..a.height - 8 step 8) for (x in 0..a.width - 8 step 8) {
            var d = 0.0
            for (i in 0 until 64) { val at = (y + i / 8) * a.width + x + i % 8; d += p[at] - q[at] }
            most = maxOf(most, kotlin.math.abs(d) / 64)
        }
        return most
    }

    /** How much of a picture is not paper. */
    private fun share(b: Bitmap): Double {
        val p = IntArray(b.width * b.height); b.getPixels(p, 0, b.width, 0, 0, b.width, b.height)
        return p.count { minOf(Color.red(it), Color.green(it), Color.blue(it)) < 128 }.toDouble() / p.size
    }
}
