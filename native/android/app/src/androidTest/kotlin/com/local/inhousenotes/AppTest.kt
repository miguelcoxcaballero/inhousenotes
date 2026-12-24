package com.local.inhousenotes

import android.app.Instrumentation
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Color
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import com.local.inhousenotes.core.NativeCore
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.FixMethodOrder
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.MethodSorters
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.regex.Pattern

/** On a device: the real window, the real core when the APK has one, pictures for the report. */
@RunWith(AndroidJUnit4::class)
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
class AppTest {
    private val i: Instrumentation = InstrumentationRegistry.getInstrumentation()
    private lateinit var activity: MainActivity
    private val view get() = activity.view.core

    @Before fun open() {
        activity = i.startActivitySync(Intent(i.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) as MainActivity
    }
    @After fun close() { i.runOnMainSync { activity.finishAndRemoveTask() }; i.waitForIdleSync(); SystemClock.sleep(300) }

    private fun until(what: String, ms: Long = 15_000, test: () -> Boolean) {
        val end = SystemClock.uptimeMillis() + ms
        while (true) {
            var ok = false
            i.runOnMainSync { ok = test() }
            if (ok) return
            if (SystemClock.uptimeMillis() > end) { shot("timeout"); fail("Timed out: $what") }
            SystemClock.sleep(20)
        }
    }
    /** The emulator sometimes has no picture for a moment, for example while it turns. */
    private fun screen(): Bitmap {
        repeat(20) { i.uiAutomation.takeScreenshot()?.let { return it }; SystemClock.sleep(250) }
        throw AssertionError("The emulator gives no screenshot")
    }
    private fun shot(name: String): Bitmap {
        val b = screen()
        File(i.targetContext.getExternalFilesDir(null), "shots").apply { mkdirs() }.resolve("$name.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
        return b
    }

    private fun inject(action: Int, down: Long, tool: Int, x: Float, y: Float) {
        val e = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = tool }),
            arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = .6f; size = 1f }), 0, 0, 1f, 1f, 0, 0, if (tool == MotionEvent.TOOL_TYPE_STYLUS) InputDevice.SOURCE_STYLUS else InputDevice.SOURCE_TOUCHSCREEN, 0)
        i.uiAutomation.injectInputEvent(e, true)
        e.recycle()
    }
    private fun drag(tool: Int, x0: Float, y0: Float, x1: Float, y1: Float, steps: Int = 40, up: Boolean = true) {
        val t = SystemClock.uptimeMillis()
        inject(MotionEvent.ACTION_DOWN, t, tool, x0, y0)
        for (k in 1..steps) inject(MotionEvent.ACTION_MOVE, t, tool, x0 + (x1 - x0) * k / steps, y0 + (y1 - y0) * k / steps + if (tool == MotionEvent.TOOL_TYPE_STYLUS) (k % 6) * 6f else 0f)
        if (up) inject(MotionEvent.ACTION_UP, t, tool, x1, y1)
    }

    @Test fun a_startsAndDraws() {
        until("first content") { view.hasContent }
        SystemClock.sleep(1500)
        val b = shot("start")
        // Something other than the launch colour is visible.
        val w = b.width; val h = b.height
        val seen = HashSet<Int>()
        for (y in h / 10 until h * 9 / 10 step 7) for (x in 0 until w step 7) seen += b.getPixel(x, y)
        assertTrue("only ${seen.size} colours on screen", seen.size > 8)
        i.uiAutomation.executeShellCommand("log -t ihn-test core=${if (NativeCore.available) "rust" else "demo"} drift=${view.presenter.tree.worstDrift}").close()
    }

    @Test fun b_idleMakesNoFrames() {
        until("first content") { view.hasContent }
        SystemClock.sleep(6000)
        var before = 0L; var after = 0L
        i.runOnMainSync { before = view.engine.frames }
        SystemClock.sleep(3000)
        i.runOnMainSync { after = view.engine.frames }
        assertTrue("${after - before} frames while idle", after - before <= 2)
    }

    @Test fun c_penAndFinger() {
        until("first content") { view.hasContent }
        SystemClock.sleep(1000)
        val w = view.width.toFloat(); val h = view.height.toFloat()
        drag(MotionEvent.TOOL_TYPE_STYLUS, w * .2f, h * .4f, w * .8f, h * .45f, 120, up = false)
        shot("pen-down")
        inject(MotionEvent.ACTION_UP, SystemClock.uptimeMillis(), MotionEvent.TOOL_TYPE_STYLUS, w * .8f, h * .45f)
        shot("pen-up")
        repeat(4) { drag(MotionEvent.TOOL_TYPE_FINGER, w * .5f, h * .8f, w * .5f, h * .2f, 30); drag(MotionEvent.TOOL_TYPE_FINGER, w * .5f, h * .2f, w * .5f, h * .8f, 30) }
        SystemClock.sleep(500)
        shot("scrolled")
        until("still alive") { view.engine.core != null && view.hasContent }
    }

    @Test fun d_rotationAndBackground() {
        until("first content") { view.hasContent }
        i.uiAutomation.setRotation(android.app.UiAutomation.ROTATION_FREEZE_90)
        until("landscape") { view.width > view.height }
        SystemClock.sleep(1200)
        shot("landscape")
        i.uiAutomation.setRotation(android.app.UiAutomation.ROTATION_FREEZE_0)
        until("portrait") { view.width < view.height }
        i.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_HOME)
        // The launcher of a busy emulator can take seconds: opening the app before it has left the screen would only be undone.
        until("the background") { !view.engine.visible }
        i.targetContext.startActivity(Intent(i.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        until("content after the background") { view.hasContent && view.engine.visible }
        SystemClock.sleep(1500)
        val b = shot("resumed")
        // Not only what the view believes: the button of the Welcome page is on the screen.
        assertTrue("the screen is not blank", (0 until b.width).count { x -> Color.luminance(b.getPixel(x, b.height * 909 / 1000)) < .05f } > b.width / 2)
    }

    /** The status bar is not there, nothing of the app lies under it, and it stays away after a dialog and a turn. */
    @Test fun d_statusBarIsAway() {
        until("first content") { view.hasContent }
        fun away() = androidx.core.view.ViewCompat.getRootWindowInsets(activity.window.decorView)?.isVisible(androidx.core.view.WindowInsetsCompat.Type.statusBars()) == false
        until("no status bar") { away() }
        i.uiAutomation.setRotation(android.app.UiAutomation.ROTATION_FREEZE_90)
        until("landscape without it") { view.width > view.height && away() }
        i.uiAutomation.setRotation(android.app.UiAutomation.ROTATION_FREEZE_0)
        until("portrait without it") { view.width < view.height && away() }
        until("the app from the edge or the camera's strip down") {
            val cut = androidx.core.view.ViewCompat.getRootWindowInsets(activity.window.decorView)!!.getInsets(androidx.core.view.WindowInsetsCompat.Type.displayCutout()).top
            IntArray(2).also(view::getLocationInWindow)[1] == cut
        }
        shot("no-status-bar")
    }

    /** The microphone of the companion: Android's own question, then the recogniser of the device (a fake one, `FakeEars`). */
    @Test fun e_microphone() {
        val device = UiDevice.getInstance(i)
        device.executeShellCommand("settings put secure voice_recognition_service ${i.context.packageName}/com.local.inhousenotes.FakeEars")
        // As every recogniser has: without it Android adds a refusal to each of its answers.
        device.executeShellCommand("pm grant ${i.context.packageName} android.permission.RECORD_AUDIO")
        assertEquals("the fake recogniser may not hear", PackageManager.PERMISSION_GRANTED, i.context.packageManager.checkPermission(android.Manifest.permission.RECORD_AUDIO, i.context.packageName))
        val allowed = { i.targetContext.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED }
        assertFalse("allowed before anybody was asked", allowed())
        val told = CopyOnWriteArrayList<String>()
        val listen = { language: String -> told.clear(); i.runOnMainSync { activity.listen(language) { what, text -> told.add("$what $text") } } }
        val heard = { what: String, test: () -> Boolean -> try { until(what) { test() } } catch (e: AssertionError) { throw AssertionError("$what: $told", e) } }
        listen("es-ES")
        val yes = device.wait(Until.findObject(By.res(Pattern.compile(".*:id/permission_allow_(foreground_only_)?button"))), 20_000)
        assertNotNull("Android did not ask for the microphone", yes)
        yes.click()
        // It stays open: one sentence after another, and nobody is told that the recogniser starts again.
        heard("the words") { told.count { it == "3 " } >= 3 }
        assertEquals(listOf("0 ", "1 dos y", "1 dos y dos es-ES", "3 ", "0 "), told.take(5))
        assertFalse("it closed: $told", told.any { it.startsWith("2") })
        assertTrue(allowed())
        i.runOnMainSync { activity.hush() }
        // One that never hears anything is given up after a while, with the web's word for it.
        listen("xx")
        heard("nothing heard") { told.lastOrNull() == "2 no-speech" }
        listen("en-US")
        heard("the words again") { "1 dos y dos en-US" in told }
        i.runOnMainSync { activity.hush() }
        val quiet = told.size
        Thread.sleep(1500)
        assertEquals("it went on after it was closed", quiet, told.size)
    }
}
