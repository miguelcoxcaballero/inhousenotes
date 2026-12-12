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

    static int selectMode(int width, int height, int currentModeId,
            int[] ids, int[] widths, int[] heights, float[] rates) {
        int selected = -1;
        float bestRate = 0f;
        for (int i = 0; i < ids.length; i++) {
            float rate = rates[i];
            if (widths[i] != width || heights[i] != height
                    || Float.isNaN(rate) || Float.isInfinite(rate)
                    || rate <= 0f || rate > 120.01f) continue;
            // Prefer the current mode for equivalent rates, avoiding needless
            // switches between duplicate panel configurations.
            if (selected < 0 || rate > bestRate + 0.01f
                    || (Math.abs(rate - bestRate) <= 0.01f && ids[i] == currentModeId)) {
                selected = i;
                bestRate = rate;
            }
        }
        return selected;
    }
}
