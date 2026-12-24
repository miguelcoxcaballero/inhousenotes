package com.local.inhousenotes

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.FixMethodOrder
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.MethodSorters
import java.io.File
import java.net.URL

/** Signed in at the Google mock (`-e ihn.mock <origin>`): the whole way of a stroke to "Drive" and back. */
@RunWith(AndroidJUnit4::class)
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
class SignedInTest {
    private val i = InstrumentationRegistry.getInstrumentation()
    private val mock = InstrumentationRegistry.getArguments().getString("ihn.mock")
    private lateinit var a: MainActivity
    private val v get() = a.view.core

    private fun open(url: String?) {
        assumeTrue("no mock", mock != null)
        val go = Intent(i.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).putExtra("ihn.mock", mock)
        if (url != null) go.setAction(Intent.ACTION_VIEW).data = Uri.parse(url)
        a = i.startActivitySync(go) as MainActivity
        val end = SystemClock.uptimeMillis() + 20_000
        while (!v.hasContent && SystemClock.uptimeMillis() < end) SystemClock.sleep(50)
        assertTrue("content", v.hasContent)
    }
    /** The emulator sometimes has no picture for a moment, for example while it turns. */
    private fun screen(): Bitmap {
        repeat(20) { i.uiAutomation.takeScreenshot()?.let { return it }; SystemClock.sleep(250) }
        throw AssertionError("The emulator gives no screenshot")
    }
    private fun shot(name: String): Bitmap = screen().also { b ->
        File(i.targetContext.getExternalFilesDir(null), "shots").apply { mkdirs() }.resolve("$name.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
    private fun file(id: String): String {
        val all = JSONArray(URL("$mock/__mock/files").readText())
        for (k in 0 until all.length()) if (all.getJSONObject(k).getString("id") == id) return all.getJSONObject(k).getString("sha256")
        return ""
    }
    private fun ink(b: Bitmap): Int {
        var n = 0
        for (x in b.width / 4 until b.width * 3 / 4 step 2) for (y in (b.height * .46f).toInt() until (b.height * .54f).toInt()) { val c = b.getPixel(x, y); if (Color.red(c) + Color.green(c) + Color.blue(c) < 330) n++ }
        return n
    }
    private fun pen(action: Int, down: Long, x: Float, y: Float) {
        val e = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, 1, arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_STYLUS }),
            arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = .6f; size = 1f }), 0, 0, 1f, 1f, 3, 0, InputDevice.SOURCE_STYLUS, 0)
        i.uiAutomation.injectInputEvent(e, true); e.recycle()
    }

    /** Edit mode: the switch right of the green dot near the lower edge. */
    private fun edit(b: Bitmap): Pair<Float, Float> {
        for (y in b.height - 1 downTo b.height * 4 / 5) for (x in b.width / 4 until b.width / 2) {
            val c = b.getPixel(x, y)
            if (Color.green(c) > 170 && Color.red(c) < 90 && Color.blue(c) < 130) return x + 74 * v.density to y - 3 * v.density
        }
        throw AssertionError("no mode switch")
    }
    private fun tap(x: Float, y: Float) {
        val t = SystemClock.uptimeMillis()
        for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
            val e = MotionEvent.obtain(t, SystemClock.uptimeMillis(), action, x, y, 0)
            e.source = InputDevice.SOURCE_TOUCHSCREEN
            i.uiAutomation.injectInputEvent(e, true); e.recycle(); SystemClock.sleep(60)
        }
    }

    @Test fun a_homeOpenWrite() {
        open(null)
        SystemClock.sleep(6000)
        shot("home")
        // A link reaches the running app and opens in a new window.
        val next = i.addMonitor(MainActivity::class.java.name, null, false)
        i.targetContext.startActivity(Intent(i.targetContext, MainActivity::class.java).setAction(Intent.ACTION_VIEW).setData(Uri.parse("https://inhousenotes.com/?drive=$DOC")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        SystemClock.sleep(9000)
        next.lastActivity?.let { a = it as MainActivity }
        edit(shot("document")).let { (x, y) -> tap(x, y) }
        SystemClock.sleep(1500)
        val before = shot("edit-mode")
        val sha = file(DOC)
        val w = v.width.toFloat(); val h = v.height.toFloat(); val t = SystemClock.uptimeMillis()
        pen(MotionEvent.ACTION_DOWN, t, w * .3f, h * .5f)
        for (k in 1..90) pen(MotionEvent.ACTION_MOVE, t, w * (.3f + .4f * k / 90), h * .5f + 30 * Math.sin(k / 6.0).toFloat())
        val during = shot("stroke-down")
        pen(MotionEvent.ACTION_UP, t, w * .7f, h * .5f)
        SystemClock.sleep(400)
        val after = shot("stroke-up")
        assertTrue("the stroke is visible while it is written: ${ink(before)} -> ${ink(during)}", ink(during) > ink(before) + 200)
        assertTrue("the stroke is on the page: ${ink(before)} -> ${ink(after)}", ink(after) > ink(before) + 200)
        val end = SystemClock.uptimeMillis() + 60_000
        while (file(DOC) == sha && SystemClock.uptimeMillis() < end) SystemClock.sleep(500)
        shot("saved")
        assertNotEquals("Drive has a new PDF", sha, file(DOC))
    }

    /** Runs in a new process. */
    @Test fun b_reopened() {
        open("https://inhousenotes.com/?drive=$DOC")
        SystemClock.sleep(9000)
        val b = shot("reopened")
        assertTrue("the stroke is still there: ${ink(b)}", ink(b) > 200)
    }

    private companion object { const val DOC = "lib-doc-ideas" }
}
