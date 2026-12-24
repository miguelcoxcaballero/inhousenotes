package com.local.inhousenotes

import android.os.Looper
import android.view.InputDevice
import android.view.MotionEvent
import com.local.inhousenotes.core.NativeCore
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLog

/** The activity on libihn.so built for this machine (see build.gradle.kts). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w411dp-h891dp-xxhdpi")
class RealCoreTest {
    private lateinit var a: MainActivity
    private val v get() = a.view.core
    private fun spin(ms: Long, until: () -> Boolean = { false }): Boolean {
        val end = System.nanoTime() + ms * 1_000_000
        while (System.nanoTime() < end) { shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16)); if (until()) return true; Thread.sleep(4) }
        return until()
    }
    private fun shot(name: String) = Stage.save(name, Stage.hardware(v.width, v.height) { v.draw(it) })
    private fun touch(action: Int, x: Float, y: Float) {
        val now = android.os.SystemClock.uptimeMillis()
        a.dispatchTouchEvent(MotionEvent.obtain(now, now, action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER }), arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = 1f; size = 1f }), 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0))
    }

    @Test fun boots() {
        assumeTrue(NativeCore.available)
        ShadowLog.stream = System.out
        org.robolectric.shadows.ShadowChoreographer.setPaused(true)
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
        a = Robolectric.buildActivity(MainActivity::class.java).setup().get()
        val drew = spin(15_000) { v.hasContent }
        spin(3000)
        println("content=$drew frames=${v.engine.frames} core=${v.engine.core} layers=${v.presenter.tree.layers.size} drift=${v.presenter.tree.worstDrift}")
        shot("real-start")
        val before = v.engine.frames; val at = android.os.SystemClock.uptimeMillis()
        spin(1500)
        println("idle: ${v.engine.frames - before} frames in ${android.os.SystemClock.uptimeMillis() - at} ms")
        assertNotNull("the engine starts", v.engine.core)
        assertTrue("the first screen is drawn", drew)
    }

    /** Signed in at the mock on this machine: `node tests/v6/mock/http.mjs --scene library --scene dense-20`. */
    @Test fun signedIn() {
        assumeTrue(NativeCore.available)
        assumeTrue(try { java.net.URL("$MOCK/__mock/calls").readText(); true } catch (_: java.io.IOException) { false })
        ShadowLog.stream = System.out
        org.robolectric.shadows.ShadowChoreographer.setPaused(true)
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
        val go = android.content.Intent(androidx.test.core.app.ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra("ihn.mock", MOCK)
        val c = Robolectric.buildActivity(MainActivity::class.java, go).setup()
        a = c.get()
        spin(15_000) { v.hasContent }
        spin(8000)
        shot("real-home")
        c.newIntent(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse("https://inhousenotes.com/?drive=lib-doc-ideas")))
        spin(12_000)
        shot("real-document")
        val w = v.width; val h = v.height
        pen(MotionEvent.ACTION_DOWN, w * .3f, h * .5f)
        for (k in 1..60) { pen(MotionEvent.ACTION_MOVE, w * (.3f + .4f * k / 60), h * .5f + 30 * Math.sin(k / 6.0).toFloat()); if (k % 3 == 0) spin(16) }
        shot("real-stroke-down")
        pen(MotionEvent.ACTION_UP, w * .7f, h * .5f)
        spin(1500)
        shot("real-stroke-up")
        println("pen " + com.local.inhousenotes.lab.Lab.report("real"))
        val sha = { org.json.JSONArray(java.net.URL("$MOCK/__mock/files").readText()).let { f -> (0 until f.length()).map(f::getJSONObject).first { it.getString("id") == "lib-doc-ideas" }.getString("sha256") } }
        val before = sha()
        println("saved=" + spin(20_000) { sha() != before })
        shot("real-saved")
    }
    private fun pen(action: Int, x: Float, y: Float) {
        val now = android.os.SystemClock.uptimeMillis()
        a.dispatchTouchEvent(MotionEvent.obtain(now, now, action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_STYLUS }), arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = .6f; size = 1f }), 0, 0, 1f, 1f, 3, 0, InputDevice.SOURCE_STYLUS, 0))
    }
    private companion object { const val MOCK = "http://127.0.0.1:4460" }
}
