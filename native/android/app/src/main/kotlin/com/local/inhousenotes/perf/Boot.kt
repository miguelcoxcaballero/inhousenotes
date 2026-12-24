package com.local.inhousenotes.perf

import android.os.Process
import android.os.SystemClock
import android.util.Log

/** Where the time of a start goes, ms since the process was created; logged once. */
internal object Boot {
    private val marks = java.util.concurrent.ConcurrentLinkedQueue<Pair<String, Long>>()
    @Volatile private var done = false
    fun mark(name: String) { if (!done) marks += name to SystemClock.uptimeMillis() - Process.getStartUptimeMillis() }
    fun log() { if (done) return; done = true; Log.i("ihn-start", marks.joinToString(" ") { "${it.first}=${it.second}" }) }
}
