package com.local.inhousenotes;

/** One outbox shared by all Activities and the in-process WorkManager worker. */
final class InhouseSyncHandoff {
    interface Submit { void enqueue(boolean followUp); }

    // WorkManager owns the durable queue. At process start a persisted worker
    // must still pass scanStarting() before it can read any documents.
    private boolean mayHaveRead;

    synchronized void scanStarting() {
        mayHaveRead = true;
    }

    synchronized void schedule(Submit submit) {
        // Until a worker actually starts reading, KEEP covers every new edit.
        // After that point enqueue one successor, even if the worker has sent
        // its report but WorkManager still considers it running.
        submit.enqueue(mayHaveRead);
        mayHaveRead = false;
    }
}
