package com.local.inhousenotes

import android.content.Context
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import androidx.work.Worker
import androidx.work.WorkerParameters
import com.local.inhousenotes.perf.InputPriority
import com.local.inhousenotes.sync.BackgroundSync
import com.local.inhousenotes.sync.Headless
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Uploads what is still in the outbox without a window, also after a restart of the process or the phone. WorkManager
 * stored this class name in installed apps: it must not change.
 */
class InhouseSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    private val done = CountDownLatch(1)
    @Volatile private var drained = false

    override fun doWork(): Result {
        val thread = HandlerThread("ihn-sync").apply { start() }
        val handler = Handler(thread.looper)
        val main = Handler(applicationContext.mainLooper)
        var engine: Headless? = null
        lateinit var start: Runnable
        val released = Runnable { main.postDelayed(start, InputPriority.remaining(SystemClock.uptimeMillis())) }
        // Only the start waits for the pen: an upload that already owns a document is never interrupted for it.
        start = Runnable {
            if (done.count == 0L) return@Runnable
            if (isStopped) { done.countDown(); return@Runnable }
            if (InputPriority.waitForRelease(released)) return@Runnable
            val delay = InputPriority.remaining(SystemClock.uptimeMillis())
            if (delay > 0) { main.postDelayed(start, delay); return@Runnable }
            BackgroundSync.scanStarting()
            handler.post {
                try { engine = Headless(applicationContext, handler) { json -> drained = BackgroundSync.drained(json); done.countDown() }.also { if (!it.start()) done.countDown() } }
                catch (e: Exception) { Log.e("ihn", "background sync", e); done.countDown() }
            }
        }
        main.post(start)
        try { done.await(8, TimeUnit.MINUTES) } catch (_: InterruptedException) { Thread.currentThread().interrupt() }
        done.countDown()
        main.post { InputPriority.cancel(released); main.removeCallbacks(start) }
        handler.post { engine?.stop(); thread.quitSafely() }
        if (!drained || isStopped) return Result.retry()
        BackgroundSync.retirePolling(applicationContext)
        return Result.success()
    }

    override fun onStopped() { done.countDown(); super.onStopped() }
}
