package com.local.inhousenotes;

/** A single unique WorkManager chain. KEEP leaves any unfinished work intact. */
public final class InhouseSyncHandoffTest {
    private static final class Queue implements InhouseSyncHandoff.Submit {
        int waiting, starts, latest, seen, submissions;
        Runnable failure;
        boolean running;
        InhouseSyncHandoff handoff = new InhouseSyncHandoff();

        @Override public void enqueue(boolean followUp, Runnable failed) {
            submissions++;
            failure = failed;
            if (followUp || (!running && waiting == 0)) waiting++;
        }

        void background() {
            latest++;
            handoff.schedule(this);
        }

        void start() {
            assert waiting > 0 && !running;
            waiting--;
            running = true;
        }

        void read() {
            assert running;
            handoff.scanStarting();
            seen = latest;
            starts++;
        }
    }

    public static void main(String[] args) {
        Queue q = new Queue();
        for (int i = 0; i < 120; i++) q.background();
        assert q.waiting == 1;
        q.start();
        // An online worker waiting for pen-up can still include new edits.
        for (int i = 0; i < 120; i++) q.background();
        assert q.waiting == 0 && q.submissions == 1;
        Runnable stale = q.failure;
        q.read();
        assert q.seen == 240;
        // A failed submission cannot consume the required follow-up.
        try {
            q.handoff.schedule((followUp, failed) -> { throw new IllegalStateException(); });
            throw new AssertionError("Submission unexpectedly succeeded");
        } catch (IllegalStateException expected) { }
        // Includes the interval after the WebView reported completion but
        // before WorkManager has recorded success.
        for (int i = 0; i < 120; i++) q.background();
        stale.run();
        assert q.waiting == 1 && q.running && q.submissions == 2;
        q.running = false;
        q.start();
        q.read();
        assert q.seen == q.latest && q.starts == 2 && q.waiting == 0;
        System.out.println("360 handoffs, " + q.submissions + " submissions, " + q.starts + " scans, latest revision " + q.seen);

        // A new edit after the last worker has finished is never suppressed.
        q.running = false;
        q.background();
        assert q.waiting == 1;
        // A process restart leaves the pending request in WorkManager.
        q.handoff = new InhouseSyncHandoff();
        q.background();
        assert q.waiting == 1;
        q.start();
        q.read();
        q.background();
        assert q.waiting == 1;
        q.running = false;
        q.handoff.cancelled();
        q.waiting = 0; // sign-out cancelled the chain
        q.failure.run();
        assert q.waiting == 0;
        q.background();
        assert q.waiting == 1;
        q.start();
        q.read();
        assert q.seen == q.latest;

        // A failed asynchronous submit while a worker runs must still APPEND.
        Queue retry = new Queue();
        retry.background();
        retry.start();
        retry.read();
        retry.background();
        retry.background();
        retry.waiting = 0;
        Runnable rejected = retry.failure;
        rejected.run();
        rejected.run();
        assert retry.submissions == 3 && retry.waiting == 1;
        retry.running = false;
        retry.start();
        retry.read();
        assert retry.seen == 3;

        // Repeated rejection stops. A later handoff can submit again.
        Queue offline = new Queue();
        offline.background();
        offline.waiting = 0;
        offline.failure.run();
        offline.waiting = 0;
        offline.failure.run();
        assert offline.submissions == 2 && offline.waiting == 0;
        offline.background();
        assert offline.submissions == 3 && offline.waiting == 1;
    }
}
