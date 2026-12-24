package com.local.inhousenotes.perf

import kotlin.math.abs

/** Pure selection policy (from the 5.x app), without Android types. */
object RefreshRatePolicy {
    /** Hover events may last for minutes: warm the panel up once, then only a contact asks for the faster mode. */
    class Proximity {
        private var nearby = false
        private var eligibleAt = 0L
        fun entered(): Boolean = !nearby.also { nearby = true }
        fun tryWarm(now: Long, interactive: Boolean): Boolean {
            if (interactive || now < eligibleAt) return false
            eligibleAt = now + REARM_MS
            return true
        }
        fun exited() { nearby = false }
        companion object { const val WARM_MS = 400L; const val REARM_MS = 2000L }
    }

    /** One outstanding idle check per window. */
    class Idle {
        private var deadline = 0L
        private var queued = false
        fun down() { deadline = 0 }
        /** True when the caller has to post a check for `at`. */
        fun schedule(at: Long): Boolean { deadline = at; return !queued.also { queued = true } }
        /** -1: a contact is down; 0: idle now; else when to check again. */
        fun check(now: Long): Long {
            queued = false
            if (deadline == 0L) return -1
            if (deadline > now) { queued = true; return deadline }
            deadline = 0
            return 0
        }
        fun clear() { deadline = 0; queued = false }
    }

    /** The fastest mode up to 120 Hz of the current resolution. */
    class Modes {
        private var width = 0; private var height = 0; private var current = 0
        private var pending = false
        var modeId = 0; private set
        var rate = 0f; private set
        /** A gesture that starts while the display is queried still counts. */
        fun invalidate() { clear(); pending = true }
        fun canBoost() = pending || modeId != 0
        fun clear() { pending = false; modeId = 0; rate = 0f }
        fun begin(w: Int, h: Int, id: Int) { clear(); width = w; height = h; current = id }
        fun consider(id: Int, w: Int, h: Int, hz: Float) {
            if (w != width || h != height || !(hz > 60.01f && hz <= 120.01f)) return
            if (modeId == 0 || hz > rate + 0.01f || (abs(hz - rate) <= 0.01f && id == current)) { modeId = id; rate = hz }
        }
    }
}

/** Keeps the start of the background engine out of a burst of touches. Main thread. */
class InputPriority {
    private var touching = false
    fun begin() { if (!touching) { touching = true; active++ } }
    fun end(now: Long) = release(maxOf(quietAt, now + QUIET_MS))
    fun pause() = release(0)
    private fun release(deadline: Long) {
        if (!touching) return
        touching = false
        if (--active != 0) return
        nextApproach = 0
        quietAt = deadline
        while (waiting.isNotEmpty()) waiting.removeAt(waiting.size - 1).run()
    }

    companion object {
        const val QUIET_MS = 600L
        private var quietAt = 0L
        private var nextApproach = 0L
        private var active = 0
        private val waiting = ArrayList<Runnable>()
        /** True when `wake` will run after the contact; it must only post. */
        fun waitForRelease(wake: Runnable): Boolean { if (active == 0) return false; if (wake !in waiting) waiting += wake; return true }
        fun cancel(wake: Runnable) { waiting -= wake }
        fun approach(now: Long) {
            val deadline = now + RefreshRatePolicy.Proximity.WARM_MS
            if (active != 0 || deadline <= quietAt || now < nextApproach) return
            quietAt = deadline
            nextApproach = now + RefreshRatePolicy.Proximity.REARM_MS
        }
        fun remaining(now: Long) = maxOf(0L, quietAt - now)
    }
}
