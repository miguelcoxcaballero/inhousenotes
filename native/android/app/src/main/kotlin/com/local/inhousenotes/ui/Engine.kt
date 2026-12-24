package com.local.inhousenotes.ui

import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Choreographer
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.lab.Lab
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Drives one [Core] on the UI thread: a frame only when the core asks for one, a pump when something was queued,
 * nothing at all otherwise.
 */
class Engine(private val replay: (java.nio.ByteBuffer) -> Unit) : Choreographer.FrameCallback {
    private val main: Handler = if (Build.VERSION.SDK_INT >= 28) Handler.createAsync(Looper.getMainLooper()) else Handler(Looper.getMainLooper())
    private val queued = AtomicBoolean()
    private val pump = Runnable { queued.set(false); core?.let { settle(it.frame(Core.PUMP)) } }
    private var waiting = false
    /** Hidden windows get no vsync; the core keeps its own timers. */
    var visible = true
        set(v) { field = v; if (v && wanted) request() }
    private var wanted = false
    private var replaying = false
    private var more = false
    var core: Core? = null
        private set
    var frames = 0L
        private set

    fun start(c: Core) { core = c; wake(); request() }

    /** Any thread, also from inside a call into the core. */
    fun wake() { if (queued.compareAndSet(false, true)) main.post(pump) }

    /** Handles the result bits of a call into the core; true when the event was consumed. */
    fun settle(result: Int): Boolean {
        if (result and Core.WANTS_FRAME != 0) request()
        if (result and Core.HAS_STREAM != 0) {
            more = true
            // A replay can call back into the core; its records wait, because the buffer being read is still in use.
            if (!replaying) {
                replaying = true
                try { while (more) { more = false; core?.stream()?.let(replay) } } finally { replaying = false }
            }
        }
        return result and Core.CONSUMED != 0
    }

    private fun request() {
        wanted = true
        if (waiting || !visible) return
        waiting = true
        Choreographer.getInstance().postFrameCallback(this)
    }

    override fun doFrame(nanos: Long) {
        waiting = false
        if (!visible) return
        wanted = false
        frames += 1
        val from = System.nanoTime(); val cpu = Lab.cpu()
        core?.let { val r = it.frame(nanos / 1e6); Lab.part(Lab.CORE, System.nanoTime() - from); settle(r) }
        Lab.frame(nanos, System.nanoTime() - from, Lab.cpu() - cpu, wanted)
    }

    fun stop() {
        Choreographer.getInstance().removeFrameCallback(this)
        main.removeCallbacks(pump)
        waiting = false
        val c = core
        core = null
        c?.destroy()
    }
}
