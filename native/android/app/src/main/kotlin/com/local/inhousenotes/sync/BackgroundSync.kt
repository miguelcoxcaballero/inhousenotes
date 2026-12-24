package com.local.inhousenotes.sync

import android.content.Context
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequest
import androidx.work.WorkManager
import com.local.inhousenotes.InhouseSyncWorker
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/** The durable request to empty the outbox. Work names are those of the 5.x app, whose queued work goes on. */
object BackgroundSync {
    private const val ONCE = "inhouse-offline-outbox"
    /** Older versions polled. */
    private const val PERIODIC = "inhouse-offline-retry"
    private val handoff = Handoff()

    fun scanStarting() = handoff.scanStarting()

    fun schedule(context: Context) {
        val app = context.applicationContext
        handoff.schedule { followUp, failed ->
            val work = WorkManager.getInstance(app)
            val request = OneTimeWorkRequest.Builder(InhouseSyncWorker::class.java)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS).build()
            val result = work.enqueueUniqueWork(ONCE, if (followUp) ExistingWorkPolicy.APPEND_OR_REPLACE else ExistingWorkPolicy.KEEP, request).result
            result.addListener({ try { result.get() } catch (_: Exception) { failed() } }, Runnable::run)
            work.cancelUniqueWork(PERIODIC)
        }
    }
    fun cancel(context: Context) {
        val work = WorkManager.getInstance(context.applicationContext)
        handoff.cancelled()
        work.cancelUniqueWork(ONCE); work.cancelUniqueWork(PERIODIC)
    }
    fun retirePolling(context: Context) { WorkManager.getInstance(context).cancelUniqueWork(PERIODIC) }

    /** Anything but a complete, clean report is tried again. */
    fun drained(json: String): Boolean = try {
        val o = JSONObject(json)
        o.opt("busy") == false && (o.opt("pending") as? Number)?.toDouble() == 0.0 && o.optJSONArray("errors")?.length() == 0
    } catch (_: Exception) { false }

    /**
     * One request covers every edit until a worker may have read the queue; the next edit after that needs a successor,
     * even while WorkManager still counts the worker as active.
     */
    internal class Handoff {
        private var mayHaveRead = false
        private var pending: Any? = null
        private var coalesced = false

        @Synchronized fun scanStarting() { pending = null; mayHaveRead = true }
        @Synchronized fun cancelled() { pending = null; mayHaveRead = false }
        @Synchronized fun schedule(submit: (followUp: Boolean, failed: () -> Unit) -> Unit) {
            if (pending != null) { coalesced = true; return }
            request(submit, true)
        }
        private fun request(submit: (Boolean, () -> Unit) -> Unit, retry: Boolean) {
            val ticket = Any()
            pending = ticket
            coalesced = false
            try { submit(mayHaveRead) { failed(ticket, submit, retry) } } catch (e: RuntimeException) { if (pending === ticket) pending = null; throw e }
        }
        /** Answers that come after a sign-out, a scan or another request no longer matter. */
        @Synchronized private fun failed(ticket: Any, submit: (Boolean, () -> Unit) -> Unit, retry: Boolean) {
            if (pending !== ticket) return
            pending = null
            if (retry || coalesced) request(submit, false)
        }
    }
}
