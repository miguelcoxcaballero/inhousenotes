package com.local.inhousenotes

import android.graphics.Color
import android.os.Looper
import android.view.InputDevice
import android.view.MotionEvent
import com.local.inhousenotes.demo.DemoCore
import com.local.inhousenotes.render.TileSet
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The whole window with the demo core: start, draw, write, scroll, stop. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w411dp-h891dp-xxhdpi")
class ActivityTest {
    private fun idle() { repeat(20) { shadowOf(Looper.getMainLooper()).idle(); Thread.sleep(5) } }

    private fun event(action: Int, tool: Int, t: Long, vararg p: Pair<Float, Float>): MotionEvent {
        val props = arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = tool })
        fun at(x: Float, y: Float) = arrayOf(MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = 0.5f; size = 1f })
        val e = MotionEvent.obtain(1000, t, action, 1, props, at(p[0].first, p[0].second), 0, 0, 1f, 1f, 3, 0, if (tool == MotionEvent.TOOL_TYPE_STYLUS) InputDevice.SOURCE_STYLUS else InputDevice.SOURCE_TOUCHSCREEN, 0)
        for (i in 1 until p.size) e.addBatch(t + i, at(p[i].first, p[i].second), 0)
        return e
    }

    @Test fun writesAndScrolls() {
        org.junit.Assume.assumeFalse(com.local.inhousenotes.core.NativeCore.available)
        val c = Robolectric.buildActivity(MainActivity::class.java).setup()
        val a = c.get()
        val v = a.view.core
        idle()
        assertTrue(v.width > 0 && v.hasContent)
        val core = v.engine.core as DemoCore
        fun shot(name: String) = Stage.hardware(v.width, v.height) { v.draw(it) }.also { Stage.save(name, it) }
        val s = MotionEvent.TOOL_TYPE_STYLUS
        a.dispatchTouchEvent(event(MotionEvent.ACTION_DOWN, s, 1000, 200f to 700f))
        for (i in 1..40) a.dispatchTouchEvent(event(MotionEvent.ACTION_MOVE, s, 1000L + i * 4, 200f + i * 12 - 6 to 700f + (i % 7) * 20f, 200f + i * 12 to 700f + (i % 5) * 20f))
        idle()
        val live = shot("activity-live")
        assertEquals("history arrives with the event", 81, core.samples)
        a.dispatchTouchEvent(event(MotionEvent.ACTION_UP, s, 1200, 680f to 700f))
        idle()
        val done = shot("activity-done")
        assertEquals(1, core.strokes)
        val (mean, far) = Stage.compare(live, done)
        assertTrue("the committed stroke equals the live one: $mean $far", mean < 0.05)
        // A finger scrolls; nothing is recorded again for it.
        val f = MotionEvent.TOOL_TYPE_FINGER
        a.dispatchTouchEvent(event(MotionEvent.ACTION_DOWN, f, 2000, 500f to 1500f))
        a.dispatchTouchEvent(event(MotionEvent.ACTION_MOVE, f, 2016, 500f to 1100f))
        a.dispatchTouchEvent(event(MotionEvent.ACTION_UP, f, 2032, 500f to 1100f))
        idle()
        shot("activity-scrolled")
        val before = v.engine.frames
        Thread.sleep(300); idle()
        assertEquals("no frames when nothing happens", before, v.engine.frames)
        c.pause().stop().destroy()
        assertNull(v.engine.core)
    }
}
