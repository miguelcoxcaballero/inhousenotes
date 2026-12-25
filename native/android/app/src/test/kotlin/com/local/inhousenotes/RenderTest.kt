package com.local.inhousenotes

import com.local.inhousenotes.demo.Box
import com.local.inhousenotes.demo.Stream
import com.local.inhousenotes.render.TextItem
import org.json.JSONObject
import org.junit.Assert.assertEquals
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

    /** The opacity of a layer applies to its finished picture: what lies covered inside it must not shine through. */
    @Test fun opacityOfAGroup() {
        for (nodes in listOf(true, false)) {
            val stage = Stage(200, 200, 2f, nodes)
            val s = Stream()
            s.root(1, c(0xffff0000))
            s.layer(1, 100f, 100f) { child(2) }
            s.layer(2, 100f, 100f) { rect(Box(0f, 0f, 100f, 100f), c(0xff000000)); rect(Box(10f, 10f, 30f, 80f), c(0xffffffff)); child(3) }
            s.layer(3, 30f, 80f) { rect(Box(0f, 0f, 30f, 80f), c(0xffffffff)) }
            s.props(2, 0f, 0f, opacity = 0.5f); s.props(3, 60f, 10f)
            stage.play(s.bytes())
            val b = stage.picture()
            fun near(want: Int, x: Int, y: Int, what: String) { val got = b.getPixel(x, y); assertTrue("$nodes $what ${Integer.toHexString(got)}", listOf(16, 8, 0).all { kotlin.math.abs((got shr it and 255) - (want shr it and 255)) <= 2 }) }
            near(c(0xff800000), 100, 100, "black"); near(c(0xffff8080), 50, 100, "own white"); near(c(0xffff8080), 150, 100, "white of a child")
            // Fading changes a property and records nothing.
            val f = Stream(); f.props(2, 0f, 0f, opacity = 0.25f); stage.play(f.bytes())
            val d = stage.picture().getPixel(150, 100)
            assertTrue("faded ${Integer.toHexString(d)}", kotlin.math.abs((d shr 8 and 255) - 64) <= 2)
        }
    }

    /** A layer kept as a picture (the inside of an opening folder) looks the same while the one around it grows, fades and changes. */
    @Test fun stillLayers() {
        val stages = listOf(true, false).map { Stage(400, 400, 2f, true) to it }
        for ((stage, still) in stages) {
            val s = Stream()
            s.root(1, c(0xffeeeeee))
            s.layer(1, 200f, 200f) { child(2) }
            s.layer(2, 160f, 160f) { child(3) }
            s.layer(3, 160f, 160f) { rrect(Box(0f, 0f, 160f, 160f, 6f), c(0xffffcc66)); child(4) }
            s.layer(4, 60f, 60f) { rect(Box(0f, 0f, 60f, 60f), c(0xff336699)) }
            s.props(2, 20f, 20f, matrix = Stream.matrix2d(.5f, 0f, 0f, .5f, 0f, 0f)); s.props(3, 0f, 0f, still = still); s.props(4, 30f, 30f)
            stage.play(s.bytes())
        }
        fun same(what: String) { val (a, b) = stages.map { it.first.picture() }; val (mean, far) = Stage.compare(a, b); assertTrue("$what: mean $mean far $far", mean < 0.6 && far < 0.01) }
        fun both(what: String, f: Stream.() -> Unit) { for ((stage, still) in stages) { val s = Stream(); s.f(); if (what == "faded") s.props(3, 0f, 0f, opacity = .5f, still = still); stage.play(s.bytes()) }; same(what) }
        same("small")
        both("grown") { props(2, 20f, 20f) }
        both("faded") { }
        both("changed") { props(4, 70f, 50f) }
    }

    /** `text-shadow`, against src/test/chrome/text-shadow.html. */
    @Test fun textShadows() {
        val s = Stream()
        s.root(1, c(0xff7788aa))
        s.layer(1, 400f, 600f) {
            fun line(x: Float, y: Float, family: Int, weight: Int, size: Float, spacing: Float, color: Long, dx: Float, dy: Float, blur: Float, shadow: Long, t: String) {
                if (blur > 0) textBlur(blur)
                text(x + dx, y + dy, family, weight, size, spacing, c(shadow), 0f, t); text(x, y, family, weight, size, spacing, c(color), 0f, t)
            }
            line(20f, 35f, 1, 600, 14f, 0f, 0xff1a1a1a, 0f, 0f, 2f, 0x8cffffff, "Document 120 — one")
            line(20f, 78f, 0, 600, 20f, 0f, 0xffffffff, 2f, 3f, 8f, 0xcc000000, "Inhouse Notes 1234567890")
            line(20f, 125f, 1, 400, 14f, .6f, 0xff1a1a1a, 0f, 1f, 0f, 0xffffffff, "No blur, moved by one")
            line(20f, 187f, 0, 700, 40f, 0f, 0xffffdd00, 0f, 0f, 16f, 0xff000000, "Large")
        }
        for (nodes in listOf(true, false)) {
            val stage = Stage(800, 1200, 2f, nodes)
            stage.play(s.bytes())
            val got = stage.picture()
            Stage.save("text-shadow-${if (nodes) "hw" else "sw"}", got)
            val want = Stage.load(File(Stage.chrome, "text-shadow.png")) ?: continue
            for ((k, y) in listOf(20, 60, 110, 140).withIndex()) {
                val (mean, far) = Stage.compare(got, want, 0, 2 * y, 800, if (k == 3) 140 else 70)
                println("text-shadow $nodes line $k mean %.3f far %.3f%%".format(mean, far * 100))
                assertTrue("line $k: mean $mean far $far", mean < 1.0 && far < 0.01)
            }
        }
    }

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
    /** The system keeps a surface and filters it for every blurred node, on screen or not: 120 cards had 120 of them. */
    @Test fun blursOnlyNearTheScreen() {
        val stage = Stage(800, 1200, 2f, true)
        stage.play(Stream().also { s ->
            s.root(1, c(0xfff5f5f0))
            s.layer(1, 400f, 600f) { child(2) }
            s.layer(2, 400f, 600f) { for (i in 0 until 120) child(10 + i) }
            s.props(2, 0f, 0f, clip = Box(0f, 0f, 400f, 600f))
            for (i in 0 until 120) { s.layer(10 + i, 60f, 32f) { rect(Box(0f, 0f, 60f, 32f), c(0xff3366cc)) }; s.props(10 + i, 20f, 20f + 100f * i, blur = 1f) }
        }.bytes())
        stage.picture()
        val tree = stage.presenter.tree
        assertTrue("${tree.blursOn} filters", tree.blursOn in 6..13)
        // Scrolled far down: the filters go with the screen, and the first cards give theirs back.
        stage.play(Stream().also { it.props(2, 0f, 0f, clip = Box(0f, 0f, 400f, 600f), scrollY = 6000f) }.bytes())
        val got = stage.picture()
        assertTrue("${tree.blursOn} filters", tree.blursOn in 6..20)
        // The edge of a card on the screen is soft.
        val edge = got.getPixel(2 * 50, 2 * 20); val inside = got.getPixel(2 * 50, 2 * 36)
        assertTrue("%x %x".format(edge, inside), android.graphics.Color.red(edge) in android.graphics.Color.red(inside) + 20..0xf0)
    }
    /** The system cuts a node with an effect to the node's box: it has to be the box of what is painted, not of the element. */
    @Test fun effectsReachBeyondTheElement() {
        for (nodes in listOf(true, false)) {
            val stage = Stage(400, 400, 2f, nodes)
            stage.play(Stream().also { s ->
                s.root(1, c(0xffffffff))
                s.layer(1, 200f, 200f) { child(2); child(3); child(5); child(6) }
                // Blurred, with paint above, left of and beyond its own box; scaled about its origin.
                s.layer(2, 10f, 10f) { rect(Box(-20f, -10f, 60f, 40f), c(0xff000000)) }
                s.props(2, 40f, 30f, blur = 2f, matrix = FloatArray(16).also { it[0] = 1.5f; it[5] = 1.5f; it[10] = 1f; it[15] = 1f })
                // Half seen through, with a child that overflows.
                s.layer(3, 10f, 10f) { rect(Box(0f, 0f, 10f, 10f), c(0xffff0000)); child(4) }
                s.props(3, 40f, 110f, opacity = 0.5f)
                s.layer(4, 50f, 30f) { rect(Box(0f, 0f, 50f, 30f), c(0xff0000ff)) }
                s.props(4, -30f, 15f)
                // Taller than any surface can be, scrolled away from its start.
                s.layer(5, 40f, 20000f) { rect(Box(0f, 0f, 40f, 20000f), c(0xff00ff00)) }
                s.props(5, 150f, -9000f, opacity = 0.5f)
                // The shadow of a text far down a list: a layer at the origin of the list. It costs nothing until it is near.
                s.layer(6, 60f, 30f) { rect(Box(20f, 9000f, 60f, 20f), c(0xff000000)) }
                s.props(6, 0f, 0f, blur = 1f)
            }.bytes())
            val got = stage.picture()
            Stage.save("effects-${if (nodes) "hw" else "sw"}", got)
            fun at(x: Float, y: Float) = got.getPixel((2 * x).toInt(), (2 * y).toInt()).let { listOf(it shr 16 and 255, it shr 8 and 255, it and 255) }
            fun near(want: List<Int>, x: Float, y: Float) { val g = at(x, y); assertTrue("$nodes: $g at $x, $y instead of $want", g.zip(want).all { (a, b) -> kotlin.math.abs(a - b) <= 3 }) }
            // The box is 10..100 by 15..75 after scaling.
            near(listOf(0, 0, 0), 20f, 24f); near(listOf(0, 0, 0), 90f, 66f); near(listOf(255, 255, 255), 115f, 45f)
            assertTrue("$nodes: soft edge ${at(10f, 45f)}", at(10f, 45f)[0] in 90..165)
            near(listOf(255, 128, 128), 45f, 115f); near(listOf(128, 128, 255), 15f, 140f); near(listOf(128, 128, 255), 55f, 150f)
            near(listOf(128, 255, 128), 170f, 5f); near(listOf(128, 255, 128), 170f, 190f)
            // Its surfaces are not larger than what the screen shows of them.
            if (nodes) assertEquals(1, stage.presenter.tree.blursOn)
            if (nodes) assertTrue(stage.presenter.tree.kept(), Regex("surfaces ([0-9]+) KB").find(stage.presenter.tree.kept())!!.groupValues[1].toInt() < 1000)
        }
    }
    /** `mask-image` and `clip-path` shape the whole element, its blurred backdrop included. */
    @Test fun masksShapeTheGlassToo() {
        for (nodes in listOf(true, false)) {
            val stage = Stage(400, 400, 2f, nodes)
            stage.play(Stream().also { s ->
                s.root(1, c(0xffffffff))
                s.layer(1, 200f, 200f) { rect(Box(0f, 0f, 100f, 200f), c(0xff0000ff)); rect(Box(100f, 0f, 100f, 200f), c(0xffffff00)); child(2); child(3) }
                s.layer(2, 180f, 80f) { clip(Box(0f, 0f, 180f, 70f)) { mask(Box(0f, 0f, 180f, 80f), 0f, 0f, 0f, 60f, 0f to 0, 1f to c(0xff000000)) { rect(Box(0f, 0f, 180f, 80f), c(0x80ff0000)) } } }
                s.props(2, 10f, 10f, glass = 6f)
                s.layer(3, 180f, 60f) { rect(Box(0f, 0f, 10f, 10f), c(0x01ff0000)) }
                s.props(3, 10f, 130f, glass = 6f)
            }.bytes())
            val got = stage.picture()
            Stage.save("glass-mask-${if (nodes) "hw" else "sw"}", got)
            // 3 px left of the edge between blue and yellow: green comes only from the blur.
            fun green(y: Float) = android.graphics.Color.green(got.getPixel(2 * 97, (2 * y).toInt()))
            assertTrue("no mask ${green(160f)}", green(160f) > 50)
            assertTrue("upper edge ${green(11f)}", green(11f) < 8)
            assertTrue("clipped ${green(85f)}", green(85f) == 0)
            // The sheet of half a red is masked once, not twice: a quarter half way down.
            fun red(y: Float) = android.graphics.Color.red(got.getPixel(2 * 40, (2 * y).toInt()))
            assertEquals(128f, red(75f).toFloat(), 4f); assertEquals(64f, red(40f).toFloat(), 4f)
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
