package com.local.inhousenotes.sync

import android.content.Context
import android.os.Handler
import android.os.SystemClock
import com.local.inhousenotes.core.Config
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.core.Cores
import com.local.inhousenotes.core.Life
import com.local.inhousenotes.core.NativeCore
import com.local.inhousenotes.render.CanvasEngine
import com.local.inhousenotes.render.Fonts
import com.local.inhousenotes.render.ImageLoader
import com.local.inhousenotes.render.TilePool
import com.local.inhousenotes.services.Http
import com.local.inhousenotes.services.Services
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean

/** An engine without a window on the thread of `handler`: only page pictures for the export are drawn, in memory. */
class Headless(context: Context, private val handler: Handler, done: (String) -> Unit) {
    private val app = context.applicationContext
    private val queued = AtomicBoolean()
    private var core: Core? = null
    private val pump = Runnable { queued.set(false); step(Core.PUMP) }
    private val vsync = Runnable { step(SystemClock.uptimeMillis().toDouble()) }
    private val services = Services(app, null, { if (queued.compareAndSet(false, true)) handler.post(pump) }, done)
    private val canvases = CanvasEngine(Fonts(app.assets), ImageLoader(app.assets) { Http.get(it) }, sync = true, TilePool(8L shl 20), { req, status, data -> core?.complete(req, status, data) })

    fun start(): Boolean {
        if (!NativeCore.available) return false
        val config = Config(Config.APP or Config.HEADLESS or Config.ONLINE or Config.HIDDEN, 412f, 915f, 1f, FloatArray(4), 0, 0, "")
        Cores.prepare(app)?.let { android.util.Log.e("ihn", it); return false }
        val c = Cores.create(app, config, services) ?: return false
        core = c
        services.attach(c)
        step(Core.PUMP)
        return true
    }

    private fun step(time: Double) {
        val c = core ?: return
        val bits = c.frame(time)
        if (bits and Core.HAS_STREAM != 0) c.stream()?.let(::replay)
        if (bits and Core.WANTS_FRAME != 0) { handler.removeCallbacks(vsync); handler.postDelayed(vsync, 16) }
    }
    private fun replay(stream: ByteBuffer) {
        val b = stream.duplicate().order(ByteOrder.LITTLE_ENDIAN)
        while (b.remaining() >= 6) {
            val family = b.get().toInt(); val op = b.get().toInt(); val n = b.int
            val at = b.position()
            if (family == 2 && op == 1) canvases.batch(ByteArray(n).also { b.get(it) })
            b.position(at + n)
        }
        canvases.commits().forEach { it.apply() }
    }

    /** On the thread of `handler`. */
    fun stop() {
        handler.removeCallbacks(pump); handler.removeCallbacks(vsync)
        val c = core ?: return
        core = null
        c.lifecycle(Life.PAGEHIDE); c.lifecycle(Life.FLUSH)
        services.detach()
        c.destroy()
        canvases.close()
    }
}
