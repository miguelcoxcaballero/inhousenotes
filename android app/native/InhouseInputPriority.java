package __PACKAGE__;

/**
 * The foreground Activity and WorkManager share the main looper. Keep the
 * expensive startup of a second WebView out of a burst of touches. Only a
 * pending worker schedules a wakeup. No handlers, allocations or IPC per move.
 */
final class InhouseInputPriority {
    private static final long QUIET_MS = 600;
    private static long quietAt;

    private InhouseInputPriority() {}

    // MotionEvent.getEventTime() and Handler use uptime, independent of wall clock changes.
    static void touch(long time) {
        quietAt = Math.max(quietAt, time + QUIET_MS);
    }

    static void pause() {
        quietAt = 0;
    }

    static long remaining(long now) {
        return Math.max(0, quietAt - now);
    }
}
