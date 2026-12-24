package com.local.inhousenotes

import android.view.InputDevice
import android.view.MotionEvent
import com.local.inhousenotes.ui.Pointers
import java.io.DataOutputStream
import java.io.File
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Only installed into the isolated host-test source set by native/stress/android.sh. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class PenBridgeTest {
    private val dir get() = File(requireNotNull(System.getenv("IHN_STRESS_ROOT")))
    private fun coords(s: Int, i: Int) = MotionEvent.PointerCoords().apply {
        // Integer device pixels, density 2. Consecutive samples always differ.
        x = (280 + s % 7 + i).toFloat()
        y = (700 + (s % 40) * 19 + kotlin.math.abs(32 - i % 64)).toFloat()
        pressure = if (i == 999) 0f else 0.25f + (i % 17) / 32f
        size = 0.25f
    }

    @Test fun motionHistory() {
        val sizes = intArrayOf(1, 4, 8, 16, 64, 256)
        val prop = arrayOf(MotionEvent.PointerProperties().apply {
            id = 3
            toolType = MotionEvent.TOOL_TYPE_STYLUS
        })
        DataOutputStream(File(dir, "pen.bin").outputStream().buffered()).use { out ->
            out.writeInt(1_000)
            var seen = 0
            var batches = 0
            var expected = 0
            val pointers = Pointers({ 2f }) { b, n ->
                val data = b.duplicate().order(ByteOrder.LITTLE_ENDIAN).apply { flip() }
                assertEquals(n, data.remaining())
                val raw = ByteArray(n)
                data.duplicate().get(raw)
                out.writeInt(n)
                out.write(raw)
                val step = seen % 1_000
                val action = when (step) { 0 -> 1; 999 -> 3; else -> 2 }
                assertEquals(action, data.get().toInt())
                assertEquals(2, data.get().toInt())
                assertEquals(3, data.int)
                data.position(14)
                assertEquals(expected, data.int)
                repeat(expected) {
                    val point = coords(seen / 1_000, seen % 1_000)
                    assertEquals(point.x / 2f, data.float, 0f)
                    assertEquals(point.y / 2f, data.float, 0f)
                    assertEquals(1000.0 + seen * 4.0, data.double, 0.0001)
                    assertEquals(point.pressure, data.float, 0f)
                    data.position(data.position() + 8)
                    assertEquals(if (action == 3) 0 else 1, data.int)
                    seen++
                }
                assertFalse(data.hasRemaining())
                batches++
            }
            repeat(1_000) { s ->
                val down = 1_000L + s * 4_000L
                var i = 0
                while (i < 1_000) {
                    val action = when (i) {
                        0 -> MotionEvent.ACTION_DOWN
                        999 -> MotionEvent.ACTION_UP
                        else -> MotionEvent.ACTION_MOVE
                    }
                    expected = if (action == MotionEvent.ACTION_MOVE) {
                        minOf(999 - i, sizes[batches % sizes.size])
                    } else 1
                    val event = MotionEvent.obtain(
                        down, down + i * 4L, action, 1, prop, arrayOf(coords(s, i)),
                        0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_STYLUS, 0
                    )
                    try {
                        for (j in 1 until expected) {
                            event.addBatch(down + (i + j) * 4L, arrayOf(coords(s, i + j)), 0)
                        }
                        assertEquals(expected - 1, event.historySize)
                        assertTrue(pointers.event(event))
                    } finally {
                        event.recycle()
                    }
                    i += expected
                    assertEquals(1_000 * s + i, seen)
                }
            }
            assertEquals(1_000_000, seen)
        }
    }
}
