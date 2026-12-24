package com.local.inhousenotes.ui

import android.os.Build
import android.view.InputDevice
import android.view.MotionEvent
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin

/**
 * `MotionEvent` → pointer batches (docs/native/CONTRACTS.md §3.1) with the meaning Chrome gives them: pen buttons,
 * tilts, palm rejection, complete history.
 */
class Pointers(private val density: () -> Float, private val send: (ByteBuffer, Int) -> Unit) {
    private var buf: ByteBuffer = ByteBuffer.allocateDirect(8192).order(ByteOrder.LITTLE_ENDIAN)
    /** Pointers the core believes to be down: id → type. */
    private val down = LinkedHashMap<Int, Int>()
    private val buttons = HashMap<Int, Int>()
    /** Where the core believes each finger to be, px. */
    private val at = HashMap<Int, Pair<Float, Float>>()
    private var penDown = false
    val active: Boolean get() = down.isNotEmpty()

    fun event(e: MotionEvent): Boolean {
        val action = samsung(e.actionMasked)
        val index = if (action == MotionEvent.ACTION_POINTER_DOWN || action == MotionEvent.ACTION_POINTER_UP) e.actionIndex else 0
        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> press(e, index)
            MotionEvent.ACTION_MOVE -> for (i in 0 until e.pointerCount) move(e, i)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> lift(e, index)
            MotionEvent.ACTION_CANCEL -> for (i in 0 until e.pointerCount) if (e.getPointerId(i) in down) cancel(e, i)
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> put(HOVER, e, 0, -1, held(e, 0, false), true)
            MotionEvent.ACTION_HOVER_EXIT -> if (e.buttonState == 0) put(HOVER, e, 0, -1, 0, false)
            // A second mouse button while the first is down, or the first one itself: `ACTION_DOWN` already told.
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> if (type(e, 0) == MOUSE) chord(e)
            else -> return false
        }
        return true
    }

    private fun press(e: MotionEvent, i: Int) {
        val t = type(e, i)
        if (t == TOUCH) {
            // The palm rests while the pen writes, and Android may name it.
            if (penDown || palm(e, i)) return
        }
        if (t == PEN) {
            penDown = true
            for (k in 0 until e.pointerCount) if (k != i && down[e.getPointerId(k)] == TOUCH) cancel(e, k)
        }
        val id = e.getPointerId(i)
        down[id] = t
        val held = held(e, i, true)
        buttons[id] = held
        if (t == TOUCH) at[id] = e.getX(i) to e.getY(i)
        put(DOWN, e, i, button(held), held, false)
    }

    private fun move(e: MotionEvent, i: Int) {
        val id = e.getPointerId(i)
        val t = down[id] ?: return
        if (t == TOUCH && palm(e, i)) return cancel(e, i)
        val held = held(e, i, true)
        // Pressing or releasing the pen's button in contact is a move with `button` set.
        val before = buttons.put(id, held) ?: held
        if (t == TOUCH) at[id] = e.getX(i) to e.getY(i)
        put(MOVE, e, i, if (before == held) -1 else button(before xor held), held, true)
    }

    private fun lift(e: MotionEvent, i: Int) {
        val id = e.getPointerId(i)
        val t = down[id] ?: return
        if (Build.VERSION.SDK_INT >= 33 && e.flags and MotionEvent.FLAG_CANCELED != 0) return cancel(e, i)
        down.remove(id)
        if (t == PEN) penDown = false
        val before = buttons.remove(id) ?: 1
        // A finger that lifts far from where it was last seen has moved, not tapped: `input swipe` and a very busy system leave the moves out.
        val seen = at.remove(id)
        if (t == TOUCH && seen != null && hypot(e.getX(i) - seen.first, e.getY(i) - seen.second) > SLOP * density()) put(MOVE, e, i, -1, before, false)
        put(UP, e, i, button(before), 0, false)
    }

    private fun cancel(e: MotionEvent, i: Int) {
        val id = e.getPointerId(i)
        if (down.remove(id) == PEN) penDown = false
        buttons.remove(id); at.remove(id)
        put(CANCEL, e, i, -1, 0, false)
    }

    private fun chord(e: MotionEvent) {
        val id = e.getPointerId(0)
        if (id !in down) return
        val held = mouse(e.buttonState)
        val before = buttons.put(id, held) ?: held
        if (held != 0 && held != before) put(MOVE, e, 0, button(before xor held), held, false)
    }

    /** Cancels everything that is down: the window lost the gesture. */
    fun cancelAll() {
        val now = System.nanoTime() / 1e6
        for ((id, t) in down.toList()) {
            begin(CANCEL, t, id, -1, 0, 1)
            sample(0f, 0f, now, 0f, 0f, 0f, 0)
            send(buf, buf.position())
        }
        down.clear(); buttons.clear(); at.clear(); penDown = false
    }

    private fun palm(e: MotionEvent, i: Int) = Build.VERSION.SDK_INT >= 29 && (e.getToolType(i) == TOOL_PALM || e.classification == CLASSIFICATION_PALM)

    // ------------------------------------------------------------------------------------------- encoding
    private fun begin(action: Int, type: Int, id: Int, button: Int, meta: Int, n: Int) {
        val need = 18 + n * 36
        if (buf.capacity() < need) buf = ByteBuffer.allocateDirect(need * 2).order(ByteOrder.LITTLE_ENDIAN)
        buf.clear()
        buf.put(action.toByte()).put(type.toByte()).putInt(id).putInt(button).putInt(meta).putInt(n)
    }
    private fun sample(x: Float, y: Float, t: Double, pressure: Float, tx: Float, ty: Float, buttons: Int) {
        buf.putFloat(x).putFloat(y).putDouble(t).putFloat(pressure).putFloat(tx).putFloat(ty).putInt(buttons)
    }

    private fun put(action: Int, e: MotionEvent, i: Int, button: Int, buttons: Int, history: Boolean) {
        val t = type(e, i)
        val n = if (history) e.historySize else 0
        begin(action, t, e.getPointerId(i), button, mods(e.metaState), n + 1)
        val k = 1 / density()
        for (h in 0 until n) {
            val at = if (Build.VERSION.SDK_INT >= 34) e.getHistoricalEventTimeNanos(h) / 1e6 else e.getHistoricalEventTime(h).toDouble()
            put(e.getHistoricalX(i, h) * k, e.getHistoricalY(i, h) * k, at, t, e.getHistoricalPressure(i, h), e.getHistoricalAxisValue(MotionEvent.AXIS_TILT, i, h), e.getHistoricalOrientation(i, h), buttons)
        }
        val at = if (Build.VERSION.SDK_INT >= 34) e.eventTimeNanos / 1e6 else e.eventTime.toDouble()
        put(e.getX(i) * k, e.getY(i) * k, at, t, e.getPressure(i), e.getAxisValue(MotionEvent.AXIS_TILT, i), e.getOrientation(i), buttons)
        send(buf, buf.position())
    }
    private fun put(x: Float, y: Float, at: Double, type: Int, pressure: Float, tilt: Float, orientation: Float, buttons: Int) {
        val p = if (buttons == 0) 0f else if (type == MOUSE) 0.5f else pressure.coerceIn(0f, 1f)
        if (type != PEN || tilt == 0f) return sample(x, y, at, p, 0f, 0f, buttons)
        // As Chromium's MotionEventAndroid: the pen's lean split along the axes, degrees.
        val r = sin(tilt); val z = cos(tilt)
        sample(x, y, at, p, deg(atan2(sin(-orientation) * r, z)), deg(atan2(cos(-orientation) * r, z)), buttons)
    }
    private fun deg(v: Float) = (v * 180 / PI).toFloat()

    companion object {
        const val DOWN = 1; const val MOVE = 2; const val UP = 3; const val CANCEL = 4; const val HOVER = 5
        const val MOUSE = 1; const val PEN = 2; const val TOUCH = 3
        private const val TOOL_PALM = 5
        /** Movement a finger may make and still tap, dp (`SLOP` of the core). */
        private const val SLOP = 8f
        private const val CLASSIFICATION_PALM = 5

        fun type(e: MotionEvent, i: Int) = when (e.getToolType(i)) {
            MotionEvent.TOOL_TYPE_STYLUS, MotionEvent.TOOL_TYPE_ERASER -> PEN
            MotionEvent.TOOL_TYPE_MOUSE -> MOUSE
            MotionEvent.TOOL_TYPE_FINGER -> if (e.isFromSource(InputDevice.SOURCE_MOUSE)) MOUSE else TOUCH
            else -> if (e.isFromSource(InputDevice.SOURCE_MOUSE)) MOUSE else TOUCH
        }

        /** `PointerEvent.buttons`. */
        fun held(e: MotionEvent, i: Int, contact: Boolean): Int {
            val state = e.buttonState
            if (type(e, i) == MOUSE) return mouse(state).let { if (contact && it == 0) 1 else it }
            if (type(e, i) == TOUCH) return if (contact) 1 else 0
            if (e.getToolType(i) == MotionEvent.TOOL_TYPE_ERASER) return if (contact) 32 else 0
            var b = if (contact) 1 else 0
            if (state and (MotionEvent.BUTTON_STYLUS_PRIMARY or MotionEvent.BUTTON_SECONDARY) != 0) b = b or 2
            if (state and (MotionEvent.BUTTON_STYLUS_SECONDARY or MotionEvent.BUTTON_TERTIARY) != 0) b = b or 4
            return b
        }
        private fun mouse(state: Int): Int {
            var b = 0
            if (state and MotionEvent.BUTTON_PRIMARY != 0) b = b or 1
            if (state and MotionEvent.BUTTON_SECONDARY != 0) b = b or 2
            if (state and MotionEvent.BUTTON_TERTIARY != 0) b = b or 4
            if (state and MotionEvent.BUTTON_BACK != 0) b = b or 8
            if (state and MotionEvent.BUTTON_FORWARD != 0) b = b or 16
            return b
        }
        /** `PointerEvent.button` of the most telling changed bit. */
        fun button(bits: Int) = when {
            bits and 32 != 0 -> 5
            bits and 2 != 0 -> 2
            bits and 4 != 0 -> 1
            bits and 8 != 0 -> 3
            bits and 16 != 0 -> 4
            else -> 0
        }
        /** S Pen gestures with the side button held arrive with Samsung's own action codes. */
        fun samsung(action: Int) = when (action) {
            211 -> MotionEvent.ACTION_DOWN
            212 -> MotionEvent.ACTION_UP
            213 -> MotionEvent.ACTION_MOVE
            214 -> MotionEvent.ACTION_CANCEL
            else -> action
        }
        /** `abi::ev` modifier bits. */
        fun mods(meta: Int): Int = (if (meta and android.view.KeyEvent.META_CTRL_ON != 0) 1 else 0) or (if (meta and android.view.KeyEvent.META_SHIFT_ON != 0) 2 else 0) or
            (if (meta and android.view.KeyEvent.META_ALT_ON != 0) 4 else 0) or (if (meta and android.view.KeyEvent.META_META_ON != 0) 8 else 0)
    }
}
