package __PACKAGE__;

import java.util.ArrayList;

/**
 * The foreground Activity and WorkManager share the main looper. Keep the
 * expensive startup of a second WebView out of a burst of touches. Only a
 * pending worker schedules a wakeup. No handlers, allocations or IPC per move.
 */
final class InhouseInputPriority {
    private static final long QUIET_MS = 600;
    private static long quietAt;
    private static long nextApproach;
    // More than one Activity can be resumed on a tablet. Count windows,
    // not pointers. Never retain the Activity or its view in this queue.
    private static int activeWindows;
    private boolean touching;
    private static final ArrayList<Runnable> waiting = new ArrayList<>();

    // Main looper only. A stationary tip is still an active contact.
    void begin() {
        if (touching) return;
        touching = true;
        activeWindows++;
    }

    static boolean waitForRelease(Runnable wake) {
        if (activeWindows == 0) return false;
        if (!waiting.contains(wake)) waiting.add(wake);
        return true;
    }

    static void cancel(Runnable wake) {
        waiting.remove(wake);
    }

    // The existing worker timer checks this deadline. A pen approach
    // must not queue a handler of its own or shorten a touch deadline.
    static void approach(long now) {
        long deadline = now + InhouseRefreshRatePolicy.Proximity.WARM_MS;
        if (activeWindows != 0 || deadline <= quietAt || now < nextApproach) return;
        quietAt = deadline;
        nextApproach = now + InhouseRefreshRatePolicy.Proximity.REARM_MS;
    }

    // A wake only posts a new check, so work never starts inline in
    // input dispatch or onPause.
    void end(long deliveredAt) {
        release(Math.max(quietAt, deliveredAt + QUIET_MS));
    }

    void pause() {
        release(0);
    }

    private void release(long deadline) {
        if (!touching) return;
        touching = false;
        if (--activeWindows != 0) return;
        // A real contact rearms the worker guard independently of the
        // panel. Noisy hover exits alone cannot keep delaying the outbox.
        nextApproach = 0;
        quietAt = deadline;
        while (!waiting.isEmpty()) waiting.remove(waiting.size() - 1).run();
    }

    static long remaining(long now) {
        return Math.max(0, quietAt - now);
    }
}
