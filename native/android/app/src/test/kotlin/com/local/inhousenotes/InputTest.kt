package com.local.inhousenotes

import android.net.Uri
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import com.local.inhousenotes.perf.InputPriority
import com.local.inhousenotes.perf.RefreshRatePolicy
import com.local.inhousenotes.ui.Keys
import com.local.inhousenotes.ui.Pointers
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.ByteOrder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class InputTest {
    private class Batch(val action: Int, val type: Int, val id: Int, val button: Int, val meta: Int, val samples: List<FloatArray>, val times: List<Double>, val buttons: List<Int>)
    private val got = ArrayList<Batch>()
    private val pointers = Pointers({ 2f }) { b, n ->
        val r = b.duplicate().order(ByteOrder.LITTLE_ENDIAN); r.flip()
        assertEquals(n, r.remaining())
        val h = intArrayOf(r.get().toInt(), r.get().toInt(), r.int, r.int, r.int); val s = ArrayList<FloatArray>(); val t = ArrayList<Double>(); val bs = ArrayList<Int>()
        repeat(r.int) { val x = r.float; val y = r.float; t += r.double; s += floatArrayOf(x, y, r.float, r.float, r.float); bs += r.int }
        assertEquals(0, r.remaining())
        got += Batch(h[0], h[1], h[2], h[3], h[4], s, t, bs)
    }
    private class P(val id: Int, val tool: Int, val x: Float, val y: Float, val pressure: Float = .5f, val tilt: Float = 0f, val orientation: Float = 0f)
    private fun ev(action: Int, vararg p: P, t: Long = 10, state: Int = 0, source: Int = InputDevice.SOURCE_TOUCHSCREEN, meta: Int = 0, flags: Int = 0, index: Int = 0): MotionEvent =
        MotionEvent.obtain(0, t, action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), p.size, Array(p.size) { i -> MotionEvent.PointerProperties().apply { id = p[i].id; toolType = p[i].tool } },
            Array(p.size) { i -> coords(p[i]) }, meta, state, 1f, 1f, 0, 0, source, flags)
    private fun coords(p: P) = MotionEvent.PointerCoords().apply { x = p.x; y = p.y; pressure = p.pressure; setAxisValue(MotionEvent.AXIS_TILT, p.tilt); orientation = p.orientation }
    private val pen = MotionEvent.TOOL_TYPE_STYLUS; private val finger = MotionEvent.TOOL_TYPE_FINGER

    @Test fun aFingerThatLiftsElsewhereHasMoved() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, finger, 100f, 900f)))
        pointers.event(ev(MotionEvent.ACTION_UP, P(0, finger, 100f, 200f), t = 260))
        assertEquals(listOf(Pointers.DOWN, Pointers.MOVE, Pointers.UP), got.map { it.action })
        assertEquals(100f, got[1].samples[0][1]); assertEquals(1, got[1].buttons[0])
        got.clear()
        // A tap stays a tap: 10 px are 5 dp.
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, finger, 100f, 900f)))
        pointers.event(ev(MotionEvent.ACTION_UP, P(0, finger, 100f, 910f), t = 60))
        assertEquals(listOf(Pointers.DOWN, Pointers.UP), got.map { it.action })
    }

    @Test fun historyComesFirstAndComplete() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(3, pen, 20f, 40f)))
        val m = ev(MotionEvent.ACTION_MOVE, P(3, pen, 22f, 44f), t = 12)
        m.addBatch(14, arrayOf(coords(P(3, pen, 24f, 48f, .7f))), 0); m.addBatch(16, arrayOf(coords(P(3, pen, 26f, 52f, .9f))), 0)
        pointers.event(m)
        assertEquals(listOf(1, 2), got.map { it.action })
        assertEquals(listOf(11f, 12f, 13f), got[1].samples.map { it[0] })
        assertEquals(listOf(12.0, 14.0, 16.0), got[1].times)
        assertEquals(.9f, got[1].samples[2][2], .001f)
        assertEquals(0 to 1, got[0].button to got[0].buttons[0])
        assertEquals(-1 to 1, got[1].button to got[1].buttons[0])
    }

    @Test fun penSilencesPalm() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, finger, 1f, 1f)))
        pointers.event(ev(MotionEvent.ACTION_POINTER_DOWN, P(0, finger, 1f, 1f), P(1, pen, 5f, 5f), index = 1))
        assertEquals("the finger is cancelled before the pen starts", listOf(1 to 3, 4 to 3, 1 to 2), got.map { it.action to it.type })
        got.clear()
        pointers.event(ev(MotionEvent.ACTION_POINTER_DOWN, P(0, finger, 1f, 1f), P(1, pen, 5f, 5f), P(2, finger, 9f, 9f), index = 2))
        pointers.event(ev(MotionEvent.ACTION_MOVE, P(0, finger, 1f, 1f), P(1, pen, 6f, 5f), P(2, finger, 9f, 9f)))
        assertEquals("only the pen moves", listOf(1), got.map { it.id })
    }

    @Test fun lateCancelIsNoTap() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, finger, 1f, 1f)))
        pointers.event(ev(MotionEvent.ACTION_UP, P(0, finger, 1f, 1f), flags = MotionEvent.FLAG_CANCELED))
        assertEquals(4, got.last().action)
        assertFalse(pointers.active)
    }

    @Test fun penButtonsAndEraser() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, pen, 1f, 1f), state = MotionEvent.BUTTON_STYLUS_PRIMARY))
        assertEquals(2 to 3, got.last().button to got.last().buttons[0])
        pointers.event(ev(MotionEvent.ACTION_MOVE, P(0, pen, 2f, 1f)))
        assertEquals("released in contact", 2 to 1, got.last().button to got.last().buttons[0])
        pointers.event(ev(MotionEvent.ACTION_UP, P(0, pen, 2f, 1f)))
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, MotionEvent.TOOL_TYPE_ERASER, 1f, 1f)))
        assertEquals(Triple(2, 5, 32), Triple(got.last().type, got.last().button, got.last().buttons[0]))
        pointers.event(ev(MotionEvent.ACTION_CANCEL, P(0, MotionEvent.TOOL_TYPE_ERASER, 1f, 1f)))
        got.clear()
        pointers.event(ev(211, P(0, pen, 1f, 1f), state = MotionEvent.BUTTON_STYLUS_PRIMARY)); pointers.event(ev(213, P(0, pen, 1f, 4f), state = MotionEvent.BUTTON_STYLUS_PRIMARY)); pointers.event(ev(212, P(0, pen, 1f, 4f)))
        assertEquals("Samsung's own codes", listOf(1, 2, 3), got.map { it.action })
        got.clear()
        pointers.event(ev(MotionEvent.ACTION_HOVER_MOVE, P(0, pen, 1f, 4f, 0f), state = MotionEvent.BUTTON_STYLUS_PRIMARY))
        assertEquals(5 to 2, got.last().action to got.last().buttons[0])
    }

    @Test fun tiltAndMouse() {
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, pen, 1f, 1f, tilt = Math.toRadians(30.0).toFloat(), orientation = Math.toRadians(-90.0).toFloat())))
        assertEquals(30f, got[0].samples[0][3], .1f); assertEquals(0f, got[0].samples[0][4], .1f)
        got.clear(); pointers.cancelAll()
        assertEquals(4, got.single().action); got.clear()
        val m = InputDevice.SOURCE_MOUSE; val t = MotionEvent.TOOL_TYPE_MOUSE
        pointers.event(ev(MotionEvent.ACTION_DOWN, P(0, t, 1f, 1f), state = MotionEvent.BUTTON_SECONDARY, source = m, meta = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON))
        assertEquals(listOf(1, 2, 2, 3), listOf(got[0].type, got[0].button, got[0].buttons[0], got[0].meta))
        pointers.event(ev(MotionEvent.ACTION_UP, P(0, t, 1f, 1f), source = m))
        assertEquals(2 to 0, got.last().button to got.last().buttons[0])
    }

    @Test fun keys() {
        fun k(code: Int, meta: Int = 0) = Keys.map(KeyEvent(0, 0, KeyEvent.ACTION_DOWN, code, 0, meta))
        assertEquals("Escape" to "Escape", k(KeyEvent.KEYCODE_ESCAPE))
        assertEquals("ArrowLeft" to "ArrowLeft", k(KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals("KeyZ", k(KeyEvent.KEYCODE_Z, KeyEvent.META_CTRL_ON)?.second)
        assertEquals("z", k(KeyEvent.KEYCODE_Z, KeyEvent.META_CTRL_ON)?.first)
        assertNull(k(KeyEvent.KEYCODE_VOLUME_UP)); assertNull(k(KeyEvent.KEYCODE_BACK))
    }

    @Test fun signInAnswers() {
        fun r(u: String) = MainActivity.redirect(Uri.parse(u), "com.local.inhousenotes")
        assertEquals("code=4%2Fa&state=s", r("com.local.inhousenotes:/oauth2redirect?code=4%2Fa&state=s"))
        assertEquals("access_token=t", r("inhousenotes://oauth2callback#access_token=t"))
        assertNull(r("https://inhousenotes.com/?code=1")); assertNull(r("inhousenotes://other?code=1"))
    }

    @Test fun refreshRate() {
        val m = RefreshRatePolicy.Modes()
        m.begin(1080, 2400, 1)
        m.consider(1, 1080, 2400, 60f); m.consider(2, 1080, 2400, 120f); m.consider(3, 1440, 3200, 120f); m.consider(4, 1080, 2400, 144f); m.consider(5, 1080, 2400, 90f)
        assertEquals(2, m.modeId)
        val i = RefreshRatePolicy.Idle()
        assertTrue(i.schedule(100)); assertFalse("one check at a time", i.schedule(200))
        assertEquals(200, i.check(100)); assertEquals(0, i.check(200))
        i.schedule(300); i.down(); assertEquals(-1, i.check(300))
        val p = RefreshRatePolicy.Proximity()
        assertTrue(p.entered()); assertFalse(p.entered()); assertTrue(p.tryWarm(0, false)); assertFalse(p.tryWarm(100, false)); assertFalse(p.tryWarm(9000, true))
    }

    @Test fun backgroundWaitsForTheHand() {
        var woke = 0; val wake = Runnable { woke++ }
        val a = InputPriority()
        assertFalse(InputPriority.waitForRelease(wake))
        a.begin(); assertTrue(InputPriority.waitForRelease(wake)); assertTrue(InputPriority.waitForRelease(wake))
        a.end(1000)
        assertEquals(1, woke)
        assertEquals(InputPriority.QUIET_MS, InputPriority.remaining(1000)); assertEquals(0, InputPriority.remaining(5000))
    }
}
