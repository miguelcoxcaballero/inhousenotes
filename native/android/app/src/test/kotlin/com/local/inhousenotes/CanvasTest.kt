package com.local.inhousenotes

import android.graphics.BitmapFactory
import android.graphics.Color
import com.local.inhousenotes.demo.Box
import com.local.inhousenotes.demo.CanvasWriter
import com.local.inhousenotes.demo.Stream
import com.local.inhousenotes.render.Cmd
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import kotlin.math.PI
import kotlin.math.sin

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class CanvasTest {
    private fun shown(vararg canvases: Pair<Int, Box>) = Stream().root(1, -1).layer(1, 400f, 600f) { for ((k, b) in canvases) canvas(k, b) }

    /** `canvas.html`, call by call. */
    private fun CanvasWriter.scene() {
        bind(1, 77); size(1, 800, 1200); ctx(1)
        create(2); size(2, 1200, 1100); ctx(2)
        select(1)
        fillStyle("#fff"); fillRect(0, 0, 800, 1200)
        save(); scale(2, 2)
        strokeStyle("#1a73e8"); lineWidth(3.5); lineCap(1); lineJoin(0)
        beginPath(); moveTo(20, 30)
        for (i in 1 until 60) quadTo(20 + i * 6 - 3, 30 + sin(i / 3.0) * 18, 20 + i * 6, 30 + sin(i / 3.0 + .15) * 18)
        stroke()
        composite(1); strokeStyle("rgba(255,235,59,.5)"); lineWidth(16); lineCap(0)
        beginPath(); moveTo(30, 40); lineTo(300, 34); stroke()
        composite(0)
        lineDash(8.0, 5.0); lineWidth(1.5); strokeStyle("hsl(280 60% 40%)"); strokeRect(20, 70, 90, 50); lineDash()
        fillStyle("rgba(0,150,90,.35)"); beginPath(); roundRect(130, 70, 90, 50, 12); fill()
        beginPath(); arc(280, 95, 25, 0, PI * 2); fillStyle("#f80"); fill()
        beginPath(); moveTo(350, 95); arc(350, 95, 25, -.4, 1.9); closePath(); fillStyle("#80f"); fill()
        fillStyle("#222"); font("600 18px Comfortaa"); textBaseline("alphabetic"); fillText("Canvas text ñ 123", 20, 150)
        font("bold 13px DM Sans"); textAlign("center"); fillText("centred", 280, 150)
        save(); beginPath(); arc(60, 200, 30, 0, 7); clip(); fillStyle("#0aa"); fillRect(20, 160, 60, 80); restore()
        save(); shadow("rgba(0,0,0,.5)", 12); fillStyle("#fff"); fillRect(120, 180, 60, 40); restore()
        save(); filter("invert(1) hue-rotate(180deg)"); fillStyle("#d33"); fillRect(210, 180, 60, 40); filter("brightness(0.6)"); fillRect(290, 180, 60, 40); restore()
        radialFill(340, 260, 0, 340, 260, 40, 0.0 to "#ff0", 1.0 to "rgba(255,0,0,0)"); fillRect(300, 220, 80, 80)
        path(9) { moveTo(20, 260); bezierTo(60, 220, 100, 300, 140, 260); lineTo(140, 290); lineTo(20, 290); closePath() }
        fillStyle("#cde"); fillPath(9); lineWidth(2); strokeStyle("#036"); strokePath(9); pathDrop(9)
        globalAlpha(.4); lineWidth(10); lineJoin(1); beginPath(); moveTo(170, 290); lineTo(210, 250); lineTo(250, 290); stroke()
        restore()
        select(2)
        fillStyle("#fafafa"); fillRect(0, 0, 1200, 1100); lineWidth(6); strokeStyle("#333")
        for (i in 0 until 12) { beginPath(); moveTo(20 + i * 100, 10); lineTo(1180 - i * 90, 1090); stroke() }
        composite(2); beginPath(); arc(600, 550, 160, 0, 7); fill(); composite(0)
        clearRect(900, 100, 200, 200)
        select(1)
        fillStyle("#9cf"); fillRect(20, 620, 760, 560)
        drawCanvas(2, 40, 640, 360, 330)
        drawCanvas(2, 400, 400, 400, 300, 420, 640, 340, 255)
        drawCanvas(2, 40, 990)
    }

    @Test fun likeChromium() {
        val stage = Stage(800, 1200, 2f, true)
        stage.play(shown(77 to Box(0f, 0f, 400f, 600f)).canvas { scene() }.bytes())
        val got = stage.picture()
        Stage.save("canvas", got)
        val want = Stage.load(File(Stage.chrome, "canvas.png")) ?: return
        val (mean, far) = Stage.compare(got, want)
        println("canvas mean %.3f far %.3f%%".format(mean, far * 100))
        assertTrue("mean $mean", mean < 1.5)
    }

    @Test fun commandNumbersMatchRust() {
        val text = File(System.getProperty("ihn.repo")!!, "rust/crates/ihn-core/src/render/cmd.rs").readText()
        val table = text.substring(text.indexOf("pub mod op"), text.indexOf("\n}", text.indexOf("pub mod op")))
        val rust = Regex("pub const ([A-Z_0-9]+): u8 = (\\d+);").findAll(table).associate { it.groupValues[1] to it.groupValues[2].toInt() }
        assertTrue(rust.size >= 57)
        val mine = Cmd::class.java.declaredFields.filter { it.type == Int::class.java }.associate { it.isAccessible = true; it.name to it.getInt(null) }
        assertEquals(rust.toSortedMap(), mine.toSortedMap())
    }

    /** A page and a pen tile in many small batches must equal one big batch, whatever the threads do. */
    @Test fun batchesKeepStateAndOrder() {
        val one = CanvasWriter().apply { scene() }
        val whole = Stage(800, 1200, 2f, true)
        whole.play(shown(77 to Box(0f, 0f, 400f, 600f)).canvas { scene() }.bytes())
        val a = whole.picture()
        // The same commands, cut after every 7th one.
        val b = one.bytes(); val bb = java.nio.ByteBuffer.wrap(b).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        val s = shown(77 to Box(0f, 0f, 400f, 600f))
        val parts = Stage(800, 1200, 2f, true)
        parts.play(s.bytes())
        var from = 0; var p = 0; var n = 0; var inPath = false
        while (p < b.size) {
            val op = b[p].toInt()
            if (op == Cmd.PATH_BEGIN) inPath = true
            if (op == Cmd.PATH_END) inPath = false
            p = Cmd.skip(bb, op, p + 1)
            if ((++n % 7 == 0 && !inPath) || p == b.size) { val cut = b.copyOfRange(from, p); from = p; parts.play(com.local.inhousenotes.core.Writer().u8(2).u8(1).i32(cut.size).raw(cut).build()) }
        }
        val (mean, far) = Stage.compare(a, parts.picture())
        assertEquals(0.0, far, 1e-4); assertEquals(0.0, mean, 0.02)
    }

    @Test fun answersImagesAndBlobs() {
        val png = File(System.getProperty("ihn.repo")!!, "icons").listFiles()!!.first { it.extension == "png" }
        val stage = Stage(200, 200, 1f, true)
        stage.play(Stream().canvas { create(5, 64, 64); ctx(5); imageUrl(3, 11, "file://${png.path}"); imageUrl(4, 12, "file:///nope.png") }.bytes())
        stage.settle { stage.answers.size == 2 }
        assertEquals(1, stage.answers[12]!!.first)
        val size = java.nio.ByteBuffer.wrap(stage.answers[11]!!.second!!).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        assertTrue(size.getDouble(0) > 0)
        stage.play(Stream().canvas { select(5); fillStyle("#f00"); fillRect(0, 0, 64, 64); drawImage(3, 0, 0, 32, 32); toBlob(5, 21, "image/png", 1.0); fillStyle("#00f"); fillRect(0, 0, 64, 64); toBlob(5, 22, "image/jpeg", .9); toBlob(99, 23, "image/png", 1.0) }.bytes())
        stage.settle { stage.answers.size == 5 }
        val first = BitmapFactory.decodeByteArray(stage.answers[21]!!.second!!, 0, stage.answers[21]!!.second!!.size)
        assertEquals("the pixels at that point of the stream", Color.RED, first.getPixel(60, 60))
        val second = BitmapFactory.decodeByteArray(stage.answers[22]!!.second!!, 0, stage.answers[22]!!.second!!.size)
        assertTrue(Color.blue(second.getPixel(60, 60)) > 240 && Color.red(second.getPixel(60, 60)) < 20)
        assertEquals(1, stage.answers[23]!!.first)
    }

    /** Dropping, resizing and repainting for a long time neither leaks tiles nor shows a stale one. */
    @Test fun memoryStaysBounded() {
        val stage = Stage(400, 400, 1f, true)
        stage.play(shown(70 to Box(0f, 0f, 400f, 400f)).bytes())
        for (i in 0 until 60) {
            stage.play(Stream().canvas {
                if (i % 10 == 0) bind(1, 70)
                size(1, 1500, 2000); ctx(1); fillStyle(if (i % 2 == 0) "#0f0" else "#00f"); fillRect(0, 0, 1500, 2000)
                strokeStyle("#000"); lineWidth(3); beginPath(); moveTo(0, 0); lineTo(1500, 2000); stroke()
            }.bytes())
            if (i % 5 == 0) stage.settle()
            stage.presenter.frameDrawn()
        }
        stage.settle()
        assertEquals(Color.BLUE, stage.picture().getPixel(300, 50))
        assertTrue("${stage.presenter.canvasBytes shr 20} MB", stage.presenter.canvasBytes <= 13L shl 20)
        stage.play(Stream().canvas { drop(1) }.layer(1, 400f, 600f) {}.bytes())
        stage.settle { stage.presenter.canvasBytes == 0L }
    }
}
