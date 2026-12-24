package com.local.inhousenotes

import android.graphics.Bitmap
import android.graphics.Canvas
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

/**
 * What `ihn-ui` paints for the recorded app states, drawn by this renderer, next to Chromium's picture of the same state:
 *   cd native && IHN_STREAMS=$PWD/target/ihn-streams cargo test -p ihn-ui --test paint every_state
 *   node native/tools/record-boxes.mjs     (the pictures)
 * Reports; the numbers include images and canvases, which the streams do not carry.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class StreamsTest {
    private val repo = File(System.getProperty("ihn.repo")!!)
    @Test fun states() {
        val files = File(repo, "native/target/ihn-streams").listFiles { f -> f.name.endsWith(".bin") }?.sorted().orEmpty()
        val only = System.getProperty("ihn.states")?.split(',')
        assumeTrue(files.isNotEmpty())
        val rows = ArrayList<Pair<Double, String>>()
        for (f in files) {
            val name = f.name.removeSuffix(".bin")
            if (only != null && only.none { it in name }) continue
            val want = Stage.load(File(repo, "test-results/ihn-ui-shots/$name.png")) ?: continue
            val from = System.nanoTime()
            val dpr = when (name.substringAfterLast('.')) { "phone-360" -> 3f; "tablet-820" -> 2f; "desktop-1280" -> 1f; else -> continue }
            try {
                val stage = Stage(want.width, want.height, dpr, true)
                stage.play(f.readBytes())
                val got = stage.picture()
                val (mean, far) = Stage.compare(got, want)
                rows += far to "%-52s mean %6.3f far %7.3f%% drift %.2f, %d ms".format(name, mean, far * 100, stage.presenter.tree.worstDrift, (System.nanoTime() - from) / 1_000_000)
                if (far > 0.004 || only != null) {
                    val both = Bitmap.createBitmap(want.width * 2 + 8, want.height, Bitmap.Config.ARGB_8888)
                    Canvas(both).apply { drawBitmap(got, 0f, 0f, null); drawBitmap(want, want.width + 8f, 0f, null) }
                    Stage.save("state-$name", both)
                }
            } catch (e: Exception) { rows += 1.0 to "$name failed: $e at ${e.stackTrace.firstOrNull()}" }
        }
        rows.sortByDescending { it.first }
        for (r in rows) println(r.second)
    }
}
