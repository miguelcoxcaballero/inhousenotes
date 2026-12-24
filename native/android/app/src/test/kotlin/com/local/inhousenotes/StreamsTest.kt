package com.local.inhousenotes

import android.graphics.Bitmap
import android.graphics.Canvas
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * What `ihn-ui` paints for the recorded app states, drawn by this renderer, next to Chromium's picture of the same state:
 *   node native/tools/record-boxes.mjs     (the pictures, and the pixels of images and canvases)
 *   cd native && IHN_STREAMS=$PWD/target/ihn-streams cargo test -p ihn-ui --test paint every_state
 * The pictures go to build/parity for `tests/scorers/parity.mjs pixels`, which runs all of this and judges them;
 * `-Pihn.states=home-tabs,share` draws some and keeps both side by side in build/shots.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class StreamsTest {
    private val repo = File(System.getProperty("ihn.repo")!!)
    private val out = File(Stage.dir.parentFile, "parity").apply { mkdirs() }

    @Test fun states() {
        val files = File(repo, "native/target/ihn-streams").listFiles { f -> f.name.endsWith(".images.bin") }?.sorted().orEmpty()
        val only = System.getProperty("ihn.states")?.split(',')
        assumeTrue(files.isNotEmpty())
        val rows = ArrayList<Pair<Double, String>>()
        val failed = ArrayList<String>()
        for (f in files) {
            val name = f.name.removeSuffix(".images.bin")
            if (only != null && only.none { it in name }) continue
            val want = Stage.load(File(repo, "test-results/ihn-ui-shots/$name.png")) ?: continue
            val from = System.nanoTime()
            val dpr = when (name.substringAfterLast('.')) { "phone-360" -> 3f; "phone-412" -> 2.625f; "tablet-820" -> 2f; "desktop-1280" -> 1f; else -> continue }
            val file = File(out, "$name.png").also { it.delete() }
            try {
                val stage = Stage(want.width, want.height, dpr, true)
                val first = f.readBytes()
                val (images, canvases) = asked(first)
                stage.play(first)
                stage.settle { stage.images.size == images && stage.answers.size == canvases }
                stage.play(File(f.parentFile, "$name.canvases.bin").readBytes() + File(f.parentFile, "$name.bin").readBytes())
                val got = stage.picture()
                // UpdaterTest leaves the app's update sheet there, which lies over the page.
                if (name.startsWith("updater-")) Stage.load(File(out, "sheet-$name.png"))!!.let { Canvas(got).drawBitmap(it, (got.width - it.width) / 2f, (got.height - it.height).toFloat(), null) }
                file.outputStream().use { got.compress(Bitmap.CompressFormat.PNG, 100, it) }
                val (mean, far) = Stage.compare(got, want)
                val lost = stage.images.count { it.value.first < 0 } + stage.answers.count { it.value.first != 0 }
                rows += far to "%-52s mean %6.3f far %7.3f%% drift %.2f, %d images and %d canvases, %d lost, %d ms".format(name, mean, far * 100, stage.presenter.tree.worstDrift, images, canvases, lost, (System.nanoTime() - from) / 1_000_000)
                if (only != null) {
                    val both = Bitmap.createBitmap(want.width * 2 + 8, want.height, Bitmap.Config.ARGB_8888)
                    Canvas(both).apply { drawBitmap(got, 0f, 0f, null); drawBitmap(want, want.width + 8f, 0f, null) }
                    Stage.save("state-$name", both)
                }
            } catch (e: Throwable) { failed += "$name: $e at ${e.stackTrace.firstOrNull()}" }
        }
        rows.sortByDescending { it.first }
        for (r in rows) println(r.second)
        assertTrue(failed.joinToString("\n"), failed.isEmpty())
    }

    /** How many images (family 5) and canvas images (family 2) a stream requests. */
    private fun asked(bytes: ByteArray): Pair<Int, Int> {
        val b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        var images = 0; var canvases = 0
        while (b.hasRemaining()) {
            val family = b.get().toInt(); b.get(); val n = b.int; val end = b.position() + n
            if (family == 5) images++ else while (b.position() < end) { b.position(b.position() + 9); b.position(b.int + b.position()); canvases++ }
            b.position(end)
        }
        return images to canvases
    }
}
