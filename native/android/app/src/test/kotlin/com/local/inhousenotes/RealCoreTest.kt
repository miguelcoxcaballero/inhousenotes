package com.local.inhousenotes

import android.graphics.Bitmap
import android.graphics.Color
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
    /** The core reads the monotonic clock itself: Android's clock follows it here. */
    private fun follow() {
        val behind = System.nanoTime() / 1_000_000 - android.os.SystemClock.uptimeMillis()
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(maxOf(behind, 1)))
    }
    private fun spin(ms: Long, until: () -> Boolean = { false }): Boolean {
        val end = System.nanoTime() + ms * 1_000_000
        while (System.nanoTime() < end) { follow(); if (until()) return true; Thread.sleep(4) }
        return until()
    }
    private fun clocks() {
        ShadowLog.stream = System.out
        org.robolectric.shadows.ShadowChoreographer.setPaused(true)
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
        android.os.SystemClock.setCurrentTimeMillis(System.nanoTime() / 1_000_000)
    }
    private fun shot(name: String) = Stage.save(name, Stage.hardware(v.width, v.height) { v.draw(it) })
    private fun touch(action: Int, x: Float, y: Float) {
        val now = android.os.SystemClock.uptimeMillis()
        a.dispatchTouchEvent(MotionEvent.obtain(now, now, action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER }), arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = 1f; size = 1f }), 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0))
    }

    @Test fun boots() {
        assumeTrue(NativeCore.available)
        clocks()
        a = Robolectric.buildActivity(MainActivity::class.java).setup().get()
        val drew = spin(15_000) { v.hasContent }
        spin(3000)
        println("content=$drew frames=${v.engine.frames} core=${v.engine.core} layers=${v.presenter.tree.layers.size} drift=${v.presenter.tree.worstDrift}")
        shot("real-start")
        val before = v.engine.frames; val at = android.os.SystemClock.uptimeMillis()
        spin(1500)
        println("idle: ${v.engine.frames - before} frames in ${android.os.SystemClock.uptimeMillis() - at} ms")
        val layers = v.presenter.tree.layers.size
        val x = v.width / 2f; val y = v.height * .925f
        touch(MotionEvent.ACTION_DOWN, x, y); spin(80); touch(MotionEvent.ACTION_UP, x, y)
        spin(1500)
        shot("real-sheet")
        println("after the tap: ${v.engine.frames} frames, " + v.engine.core?.test("app.state", "{}"))
        assertNotNull("the engine starts", v.engine.core)
        assertTrue("the first screen is drawn", drew)
        assertTrue("the tap on Continue with Google draws its sheet", v.presenter.tree.layers.size > layers)
    }

    /** Signed in at the mock on this machine: `node tests/v6/mock/http.mjs --scene library --scene dense-20`. */
    @Test fun signedIn() {
        assumeTrue(NativeCore.available)
        assumeTrue(try { java.net.URL("$MOCK/__mock/calls").readText(); true } catch (_: java.io.IOException) { false })
        clocks()
        fun go(url: String?) = android.content.Intent(androidx.test.core.app.ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra("ihn.mock", MOCK).also { if (url != null) it.setAction(android.content.Intent.ACTION_VIEW).data = android.net.Uri.parse(url) }
        // The deep link starts a second activity: Robolectric cannot recreate one from inside.
        val home = Robolectric.buildActivity(MainActivity::class.java, go(null)).setup()
        a = home.get()
        spin(15_000) { v.hasContent }
        spin(8000)
        shot("real-home")
        home.pause().stop().destroy()
        a = Robolectric.buildActivity(MainActivity::class.java, go("https://inhousenotes.com/?drive=lib-doc-ideas")).setup().get()
        spin(12_000)
        shot("real-document")
        edit(Stage.hardware(v.width, v.height) { v.draw(it) }).let { (x, y) -> println("switch at $x $y of ${v.width}x${v.height} frames ${v.engine.frames}"); touch(MotionEvent.ACTION_DOWN, x, y); spin(60); touch(MotionEvent.ACTION_UP, x, y); println("frames ${v.engine.frames} visible ${v.engine.visible}") }
        spin(1500)
        println("frames ${v.engine.frames} state ${com.local.inhousenotes.core.NativeCore.available} ")
        shot("real-edit")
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
    /** Edit mode: the switch right of the green dot near the lower edge. */
    private fun edit(b: Bitmap): Pair<Float, Float> {
        for (y in b.height - 1 downTo b.height * 4 / 5) for (x in b.width / 4 until b.width / 2) {
            val c = b.getPixel(x, y)
            if (Color.green(c) > 170 && Color.red(c) < 90 && Color.blue(c) < 130) return x + 74 * v.density to y - 3 * v.density
        }
        throw AssertionError("no mode switch")
    }
    private fun pen(action: Int, x: Float, y: Float) {
        val now = android.os.SystemClock.uptimeMillis()
        a.dispatchTouchEvent(MotionEvent.obtain(now, now, action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_STYLUS }), arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = .6f; size = 1f }), 0, 0, 1f, 1f, 3, 0, InputDevice.SOURCE_STYLUS, 0))
    }
    private companion object { const val MOCK = "http://127.0.0.1:4460" }
}
