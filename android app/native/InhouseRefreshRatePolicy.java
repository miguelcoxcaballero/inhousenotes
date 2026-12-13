package __PACKAGE__;

/** Pure selection policy, shared by every generated Activity. */
final class InhouseRefreshRatePolicy {
    private InhouseRefreshRatePolicy() {}

    // A continuous stream of hover events may last minutes. Do not keep
    // requesting the faster mode unless the user actually makes contact.
    static final class Proximity {
        static final long WARM_MS = 400;
        static final long REARM_MS = 2000;
        private boolean nearby;
        private long eligibleAt;

        boolean entered() {
            if (nearby) return false;
            nearby = true;
            return true;
        }

        boolean tryWarm(long now, boolean interactive) {
            if (interactive || now < eligibleAt) return false;
            eligibleAt = now + REARM_MS;
            return true;
        }

        void exited() { nearby = false; }
    }

    /** One outstanding idle check per Activity. Deadlines use Handler uptime. */
    static final class Idle {
        private long deadline;
        private boolean queued;

        void down() { deadline = 0; }

        boolean schedule(long at) {
            deadline = at;
            if (queued) return false;
            queued = true;
            return true;
        }

        // A callback that lands in the middle of a letter must not lower
        // the refresh rate or post a new check until the next lift.
        long check(long now) {
            queued = false;
            if (deadline == 0) return -1;
            if (deadline > now) {
                queued = true;
                return deadline;
            }
            deadline = 0;
            return 0;
        }

        void clear() {
            deadline = 0;
            queued = false;
        }
    }

    /** Cached candidates for one display configuration. Zero releases both hints to Android. */
    static final class Modes {
        private int width, height, current;
        private int modeId;
        private float rate;
        private boolean pending;

        // Preserve a gesture that starts while the display query is queued.
        void invalidate() {
            clear();
            pending = true;
        }

        boolean canBoost() { return pending || modeId != 0; }

        void clear() {
            pending = false;
            modeId = 0;
            rate = 0f;
        }

        void begin(int w, int h, int currentId) {
            clear();
            width = w;
            height = h;
            current = currentId;
        }

        void consider(int id, int w, int h, float hz) {
            if (width != w || height != h) return;
            // Only request a high refresh rate. Forcing a 60 Hz mode and
            // clearing it again on idle can trigger two window updates per
            // writing burst without any frame-rate benefit.
            if (!(hz > 60.01f && hz <= 120.01f)) return;
            // Keep the current mode when two configurations expose the same rate.
            if (modeId == 0 || hz > rate + 0.01f || (Math.abs(hz - rate) <= 0.01f && id == current)) {
                modeId = id;
                rate = hz;
            }
        }

        int modeId() { return modeId; }
        float rate() { return rate; }
    }
}
