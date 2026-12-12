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
    private static boolean touching;
    private static final ArrayList<Runnable> waiting = new ArrayList<>();

    private InhouseInputPriority() {}

    // Main looper only. A stationary tip is still an active contact.
    static void begin() {
        touching = true;
    }

    static boolean waitForRelease(Runnable wake) {
        if (!touching) return false;
        if (!waiting.contains(wake)) waiting.add(wake);
        return true;
    }

    static void cancel(Runnable wake) {
        waiting.remove(wake);
    }

    // MotionEvent and Handler use uptime. A wake only posts a new check,
    // so work never starts inline in input dispatch or onPause.
    static void end(long time) {
        release(Math.max(quietAt, time + QUIET_MS));
    }

    static void pause() {
        release(0);
    }

    private static void release(long deadline) {
        touching = false;
        quietAt = deadline;
        while (!waiting.isEmpty()) waiting.remove(waiting.size() - 1).run();
    }

    static long remaining(long now) {
        return Math.max(0, quietAt - now);
    }
}
