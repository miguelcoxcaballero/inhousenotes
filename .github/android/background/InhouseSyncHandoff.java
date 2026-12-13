package com.local.inhousenotes;

/** One outbox shared by all Activities and the in-process WorkManager worker. */
final class InhouseSyncHandoff {
    interface Submit { void enqueue(boolean followUp, Runnable failed); }

    // WorkManager owns the durable queue. At process start a persisted worker
    // must still pass scanStarting() before it can read any documents.
    private boolean mayHaveRead;
    private Object pending;
    private boolean coalesced;

    synchronized void scanStarting() {
        pending = null;
        mayHaveRead = true;
    }

    synchronized void cancelled() {
        pending = null;
        mayHaveRead = false;
    }

    synchronized void schedule(Submit submit) {
        if (pending != null) {
            coalesced = true;
            return;
        }
        request(submit, true);
    }

    // A worker still waiting for the network or the pen covers every new edit.
    // Once it could have read the queue, the next edit needs a successor even
    // if WorkManager still considers the reporting worker active.
    private void request(Submit submit, boolean canRetry) {
        Object ticket = new Object();
        pending = ticket;
        coalesced = false;
        try {
            submit.enqueue(mayHaveRead, () -> failed(ticket, submit, canRetry));
        } catch (RuntimeException error) {
            if (pending == ticket) pending = null;
            throw error;
        }
    }

    private synchronized void failed(Object ticket, Submit submit, boolean canRetry) {
        // Ignore late completions after sign-out, a scan or another submission.
        if (pending != ticket) return;
        pending = null;
        // Bound retries even when WorkManager rejects the operation immediately.
        if (canRetry || coalesced) request(submit, false);
    }
}
