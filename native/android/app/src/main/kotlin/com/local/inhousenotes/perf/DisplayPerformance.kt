package com.local.inhousenotes.perf

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import kotlin.math.abs

/** Asks for the fastest panel mode while the user interacts and releases it when idle; Android keeps the last word. */
class DisplayPerformance(private val activity: Activity, private val view: View) : DisplayManager.DisplayListener {
    private val input = InputPriority()
    private val displays = activity.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
    private val main = Handler(Looper.getMainLooper())
    private val proximity = RefreshRatePolicy.Proximity()
    private val idle = RefreshRatePolicy.Idle()
    private val modes = RefreshRatePolicy.Modes()
    private var resumed = false
    private var interactive = false
    private var requested = Float.NaN
    private val idleTask = Runnable { checkIdle() }
    private val refreshTask = Runnable { read() }
    private val boostTask = Runnable { if (resumed && interactive) prefer(modes.modeId, modes.rate) }
    private val power = object : BroadcastReceiver() { override fun onReceive(c: Context, i: Intent) = refresh() }

    fun resume() {
        if (!resumed) {
            resumed = true
            displays.registerDisplayListener(this, main)
            val f = IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
            if (Build.VERSION.SDK_INT >= 33) activity.registerReceiver(power, f, Context.RECEIVER_NOT_EXPORTED) else activity.registerReceiver(power, f)
        }
        refresh()
        // The first tap after coming back starts an animation too.
        begin(); idleAfter(SETTLE_MS)
    }

    fun pause() {
        input.pause()
        if (!resumed) return
        resumed = false
        interactive = false
        proximity.exited(); idle.clear(); modes.clear()
        main.removeCallbacks(idleTask); main.removeCallbacks(refreshTask); main.removeCallbacks(boostTask)
        displays.unregisterDisplayListener(this)
        activity.unregisterReceiver(power)
        prefer(0, 0f)
    }

    fun hover(e: MotionEvent) {
        if (!resumed) return
        val tool = e.getToolType(0)
        if (tool != MotionEvent.TOOL_TYPE_STYLUS && tool != MotionEvent.TOOL_TYPE_ERASER) return
        if (e.actionMasked == MotionEvent.ACTION_HOVER_EXIT) proximity.exited()
        else if (proximity.entered()) {
            InputPriority.approach(SystemClock.uptimeMillis())
            if (!proximity.tryWarm(e.eventTime, interactive) || !modes.canBoost()) return
            // Let the panel switch before the tip lands.
            begin()
            idleAfter(RefreshRatePolicy.Proximity.WARM_MS)
        }
    }

    fun touch(e: MotionEvent) {
        if (!resumed) return
        val down = e.actionMasked == MotionEvent.ACTION_DOWN || e.actionMasked == MotionEvent.ACTION_POINTER_DOWN
        val over = e.actionMasked == MotionEvent.ACTION_UP || e.actionMasked == MotionEvent.ACTION_CANCEL
        if (down) {
            input.begin()
            val tool = e.getToolType(e.actionIndex)
            // Every pen sample at once, not once per frame. Fingers keep batching: they only scroll.
            if (tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER) view.requestUnbufferedDispatch(e)
        } else if (over) input.end(SystemClock.uptimeMillis())
        if (!interactive && !modes.canBoost()) return
        if (e.actionMasked == MotionEvent.ACTION_DOWN) { idle.down(); if (!interactive) begin() } else if (over) idleAfter(SETTLE_MS)
    }

    private fun begin() { interactive = true; main.post(boostTask) }
    private fun idleAfter(ms: Long) { val at = SystemClock.uptimeMillis() + ms; if (idle.schedule(at)) main.postAtTime(idleTask, at) }
    private fun checkIdle() {
        val next = idle.check(SystemClock.uptimeMillis())
        if (next > 0) main.postAtTime(idleTask, next) else if (next == 0L) { interactive = false; prefer(0, 0f) }
    }

    fun refresh() {
        if (!resumed) return
        modes.invalidate()
        main.removeCallbacks(boostTask); main.removeCallbacks(refreshTask)
        main.post(refreshTask)
    }
    private fun read() {
        if (!resumed) return
        modes.clear()
        val display = view.display
        val saving = (activity.getSystemService(Context.POWER_SERVICE) as? PowerManager)?.isPowerSaveMode == true
        if (display != null && !saving) {
            val now = display.mode
            modes.begin(now.physicalWidth, now.physicalHeight, now.modeId)
            for (m in display.supportedModes) modes.consider(m.modeId, m.physicalWidth, m.physicalHeight, m.refreshRate)
        }
        if (interactive) boostTask.run() else prefer(0, 0f)
    }

    private fun prefer(mode: Int, rate: Float) {
        val a = activity.window.attributes
        if (a.preferredDisplayModeId != mode || abs(a.preferredRefreshRate - rate) > 0.01f) {
            a.preferredDisplayModeId = mode
            a.preferredRefreshRate = rate
            activity.window.attributes = a
        }
        if (Build.VERSION.SDK_INT >= 35 && requested != rate) view.requestedFrameRate = if (rate > 0) rate else View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE
        requested = rate
    }

    override fun onDisplayAdded(id: Int) = refresh()
    override fun onDisplayRemoved(id: Int) = refresh()
    override fun onDisplayChanged(id: Int) { if (view.display?.displayId == id) refresh() }

    /** Long enough that the panel is still fast when the next tap starts an animation: switching in the middle of one drops frames. */
    private companion object { const val SETTLE_MS = 12_000L }
}
