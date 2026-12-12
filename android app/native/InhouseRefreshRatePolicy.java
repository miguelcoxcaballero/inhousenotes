package __PACKAGE__;

/** Pure selection policy, shared by every generated Activity. */
final class InhouseRefreshRatePolicy {
    private InhouseRefreshRatePolicy() {}

    // A continuous stream of hover events may last minutes. Do not keep
    // requesting the faster mode unless the user actually makes contact.
    static final class Proximity {
        static final long WARM_MS = 400;
        private static final long REARM_MS = 2000;
        private boolean nearby;
        private long eligibleAt;

        boolean entered(long now, boolean interactive) {
            if (nearby) return false;
            nearby = true;
            if (interactive || now < eligibleAt) return false;
            eligibleAt = now + REARM_MS;
            return true;
        }

        void exited() { nearby = false; }
    }

    /** Cached candidates for one display configuration. Zero releases both hints to Android. */
    static final class Modes {
        private int width, height, current;
        private int modeId;
        private float rate;

        void clear() {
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
            if (Float.isNaN(hz) || Float.isInfinite(hz) || hz <= 0f || hz > 120.01f) return;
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
