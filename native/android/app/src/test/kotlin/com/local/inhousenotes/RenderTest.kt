package com.local.inhousenotes

import com.local.inhousenotes.demo.Box
import com.local.inhousenotes.demo.Stream
import com.local.inhousenotes.render.TextItem
import org.json.JSONObject
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

/** `src/test/chrome/ui.html`, drawn from a stream. `ref.mjs` renders the page with Chromium into build/chrome. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class RenderTest {
    private fun c(v: Long) = v.toInt()

    private fun ui(): ByteArray {
        val widths = File(Stage.chrome, "ui.json").takeIf { it.isFile }?.let { JSONObject(it.readText()) }
        fun w(k: String, d: Double) = (widths?.optDouble(k, d) ?: d).toFloat()
        val s = Stream()
        s.root(1, c(0xfff5f5f0))
        s.layer(1, 400f, 600f) {
            val a = Box(20f, 20f, 160f, 60f, 14f)
            shadow(a, 0f, 1f, 3f, 0f, c(0x33000000)); shadow(a, 0f, 4f, 16f, 0f, c(0x2e000000)); rrect(a, c(0xffffffff))
            val b = Box(210f, 20f, 160f, 60f, 14f)
            rrect(b, c(0xffe8e8e0)); shadow(b, 0f, 0f, 0f, 1f, c(0x1a000000), true); shadow(b, 0f, 2f, 8f, 0f, c(0x59000000), true)
            rrect(Box(20f, 100f, 100f, 40f, 8f), c(0xffffffdd)); border(Box(20f, 100f, 100f, 40f, 8f), FloatArray(4) { 1f }, IntArray(4) { c(0xff333333) })
            border(Box(140f, 100f, 100f, 40f), FloatArray(4) { 2f }, IntArray(4) { c(0xff0066cc) }, 1)
            border(Box(260f, 100f, 100f, 40f), FloatArray(4) { 3f }, IntArray(4) { c(0xffcc0066) }, 2)
            border(Box(20f, 155f, 100f, 40f, 10f), floatArrayOf(6f, 3f, 9f, 12f), intArrayOf(c(0xffee3333), c(0xff33aa33), c(0xff3333ee), c(0xffeeaa33)))
            rrect(Box(140f, 155f, 100f, 40f, 12f), c(0xffccddee)); border(Box(140f, 155f, 100f, 40f, 12f), floatArrayOf(0f, 0f, 4f, 0f), intArrayOf(0, 0, c(0xff0066cc), 0))
            gradient(Box(260f, 155f, 100f, 40f, 20f), 260f, 175f, 360f, 175f, 0f to c(0xffff0066), 0.6f to c(0xff0066ff), 1f to c(0xff00ffaa))
            val o = Box(20f, 210f, 36f, 36f, 18f)
            shadow(o, 0f, 0f, 0f, 4f, c(0x4d7a5cff)); rrect(o, c(0xff7a5cff))
            opacity(0.5f) { rect(Box(80f, 210f, 80f, 36f), c(0xffee3333)); rect(Box(120f, 220f, 80f, 20f), c(0xff3333ee)) }
            mask(Box(220f, 210f, 140f, 36f), 220f, 0f, 360f, 0f, 0f to 0, 0.4f to c(0xff000000), 0.6f to c(0xff000000), 1f to 0) { rect(Box(220f, 210f, 140f, 36f), c(0xff339933)) }
            // Baselines as Chrome places them: half leading, then the rounded ascent.
            text(20f, 278f, 0, 600, 20f, 0f, c(0xff222222), w("a", 260.0), "Inhouse Notes 1234567890")
            text(20f, 305f, 1, 400, 14f, 0f, c(0xff444444), w("b", 340.0), "The quick brown fox jumps over the lazy dog — AVATAR")
            text(20f, 329f, 1, 500, 12f, .6f, c(0xff0066cc), w("c", 180.0), "LETTER SPACING Office file")
            text(20f, 354f, 1, 600, 13f, -.26f, c(0xffcc0066), w("d", 130.0), "Tight underlined text", 1)
            text(220f, 355f, 1, 400, 16f, 0f, c(0xff222222), w("e", 110.0), "Synthetic italic", 2, true)
            path(floatArrayOf(2f, 0f, 0f, 2f, 20f, 380f), null, c(0xff222222), 2f, 1, 1, "M 3 6 L 21 6 M 8 6 Q 8 2 12 2 Q 16 2 16 6 M 19 6 L 18 20 C 18 21 17 22 16 22 L 8 22 C 7 22 6 21 6 20 L 5 6")
            child(2)
            for (i in 0 until 8) rect(Box(220f + i * 20, 380f, minOf(10f, 150f - i * 20), 60f), c(0xff222222))
            for (i in 0 until 7) rect(Box(230f + i * 20, 380f, 10f, 60f), c(0xffffffff))
            child(3); child(4); child(5); child(7)
        }
        val rad = Math.toRadians(8.0); val co = (Math.cos(rad) * 1.1).toFloat(); val si = (Math.sin(rad) * 1.1).toFloat()
        s.layer(2, 100f, 40f) { rrect(Box(0f, 0f, 100f, 40f, 6f), c(0xffffcc66)) }
        s.props(2, 90f, 385f, matrix = Stream.matrix2d(co, si, -si, co, 0f, 0f))
        s.layer(3, 110f, 40f) { rrect(Box(0f, 0f, 110f, 40f, 12f), c(0x59ffffff)) }
        s.props(3, 240f, 390f, clip = Box(0f, 0f, 110f, 40f, 12f), glass = 8f, saturate = 1.4f)
        s.layer(4, 120f, 60f) { rect(Box(0f, 0f, 120f, 60f), c(0xffee3333)) }
        s.props(4, 20f, 460f, blur = 4f)
        s.layer(5, 200f, 100f) { rect(Box(0f, 0f, 200f, 200f), c(0xffffffff)); child(6) }
        s.props(5, 170f, 460f, clip = Box(0f, 0f, 200f, 100f, 18f), scrollY = 30f)
        s.layer(6, 200f, 200f) { gradient(Box(0f, 0f, 200f, 200f), 0f, 0f, 0f, 200f, 0f to c(0xffffffff), 1f to c(0xff4488cc)); rect(Box(20f, 40f, 60f, 60f), c(0xffffaa00)) }
        s.layer(7, 120f, 40f) { rect(Box(0f, 0f, 120f, 40f), c(0xff339966)) }
        val t = Math.toRadians(35.0); val cs = Math.cos(t).toFloat(); val sn = Math.sin(t).toFloat()
        // perspective(200px) * rotateY(35deg), column-major.
        s.props(7, 20f, 545f, matrix = floatArrayOf(cs, 0f, -sn, sn / 200, 0f, 1f, 0f, 0f, sn, 0f, cs, -cs / 200, 0f, 0f, 0f, 1f))
        return s.bytes()
    }

    private fun check(name: String, nodes: Boolean) {
        val stage = Stage(800, 1200, 2f, nodes)
        stage.play(ui())
        val got = stage.picture()
        Stage.save("ui-$name", got)
        println("$name drift ${stage.presenter.tree.worstDrift} '${stage.presenter.tree.worstDriftText}'")
        for (l in stage.presenter.tree.layers.values) for (i in l.list.items) if (i is TextItem) println("  ${i.drift} of ${i.width}: ${i.text}")
        val want = Stage.load(File(Stage.chrome, "ui.png")) ?: return println("no Chromium picture")
        val rows = listOf("shadow" to 0, "border" to 180, "sides" to 300, "alpha" to 410, "text" to 510, "path" to 740, "layers" to 900, "3d" to 1080)
        for ((i, r) in rows.withIndex()) {
            val h = (rows.getOrNull(i + 1)?.second ?: 1200) - r.second
            val (mean, far) = Stage.compare(got, want, 0, r.second, 800, h)
            println("%-8s %-7s mean %.3f far %.3f%%".format(name, r.first, mean, far * 100))
        }
        println("spacing lead ${com.local.inhousenotes.render.Fonts.spacingLead}")
        val (mean, far) = Stage.compare(got, want)
        println("$name total mean $mean far $far")
    }

    @Test fun hardware() = check("hw", true)
    @Test fun software() = check("sw", false)

    /** A list of cards, each with a blurred label over its own sheet and one bar over all of them. */
    private fun cards(s: Stream, n: Int, scroll: Float) {
        s.root(1, c(0xfff5f5f0))
        s.layer(1, 400f, 600f) { rect(Box(0f, 0f, 400f, 600f), c(0xfff5f5f0)); child(2); child(3) }
        s.layer(2, 400f, 600f) { for (i in 0 until n) child(10 + 2 * i) }
        s.props(2, 0f, 0f, clip = Box(0f, 0f, 400f, 600f), scrollY = scroll)
        s.layer(3, 360f, 60f) { rrect(Box(0f, 0f, 360f, 60f, 20f), c(0x80ffffff)) }
        s.props(3, 20f, 520f, clip = Box(0f, 0f, 360f, 60f, 20f), glass = 8f)
        for (i in 0 until n) {
            s.layer(10 + 2 * i, 110f, 150f) { rect(Box(0f, 0f, 110f, 150f), c(0xff3366cc)); rect(Box(0f, 70f, 110f, 30f), c(0xffffcc00)); child(11 + 2 * i) }
            s.props(10 + 2 * i, 15f + 130f * (i % 3), 20f + 170f * (i / 3))
            s.layer(11 + 2 * i, 110f, 60f) { rect(Box(0f, 0f, 110f, 60f), c(0x59ffffff)) }
            s.props(11 + 2 * i, 0f, 90f, clip = Box(0f, 0f, 110f, 60f), glass = 6f)
        }
    }
    /** Every glass used to draw every glass before it again, and so on: 2^n. A long library never finished its first frame. */
    @Test fun glassDrawsOnlyWhatItCovers() {
        for (nodes in listOf(true, false)) {
            val n = 120
            val stage = Stage(800, 1200, 2f, nodes)
            stage.play(Stream().also { cards(it, n, 0f) }.bytes())
            val got = stage.picture()
            Stage.save("glass-${if (nodes) "hw" else "sw"}", got)
            val tree = stage.presenter.tree
            // The tree itself, and for the bar the list below it: the label of a card starts at its opaque sheet.
            assertTrue("${tree.references} references", tree.references <= (if (nodes) 1 else 2) * tree.layers.size + 10)
            // Yellow of the stripe shines through the upper edge of the label, blue of the sheet through its middle.
            val up = got.getPixel(2 * 70, 2 * 112); val mid = got.getPixel(2 * 70, 2 * 145)
            assertTrue("%x %x".format(up, mid), android.graphics.Color.red(up) > android.graphics.Color.red(mid) + 20 && android.graphics.Color.blue(mid) > 200)
            if (!nodes) continue
            // Scrolling by a little moves the labels with their cards: no list is recorded but the bar's.
            // (Recorded only: a renderer that ends takes the display lists with it.)
            fun record() = android.graphics.RenderNode("test").run { setPosition(0, 0, 800, 1200); try { stage.presenter.draw(beginRecording()) } finally { endRecording() } }
            record()
            val before = tree.references
            stage.play(Stream().also { it.props(2, 0f, 0f, clip = Box(0f, 0f, 400f, 600f), scrollY = 4f) }.bytes())
            record()
            assertTrue("${tree.references - before} references for a scroll", tree.references - before <= 3)
        }
    }
}
