package com.local.inhousenotes;

public class InhouseInputPriorityTest {
    public static void main(String[] args) {
        long now = 1234;
        int[] wakes = {0};
        Runnable worker = () -> wakes[0]++;
        Runnable cancelled = () -> { throw new AssertionError("Stopped worker restarted"); };
        assert !InhouseInputPriority.waitForRelease(worker);
        assert InhouseInputPriority.remaining(now) == 0;

        // A 60-second contact needs no polling. Even if the pen stops moving,
        // starting a second WebView must wait for actual release.
        InhouseInputPriority.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        assert InhouseInputPriority.waitForRelease(cancelled);
        InhouseInputPriority.cancel(cancelled);
        now += 60_000;
        assert InhouseInputPriority.waitForRelease(worker);
        assert wakes[0] == 0;
        InhouseInputPriority.end(now);
        assert wakes[0] == 1;
        assert !InhouseInputPriority.waitForRelease(worker);
        assert InhouseInputPriority.remaining(now + 599) == 1;
        assert InhouseInputPriority.remaining(now + 600) == 0;

        // A timer that fires during another stroke waits again. Releasing
        // a secondary pointer must not release the primary contact.
        InhouseInputPriority.begin();
        InhouseInputPriority.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        InhouseInputPriority.end(now + 750);
        assert wakes[0] == 2;
        InhouseInputPriority.end(now + 700);
        assert InhouseInputPriority.remaining(now + 750) == 600;
        assert wakes[0] == 2;

        // Pausing with the pen still down returns the outbox to Android.
        InhouseInputPriority.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        InhouseInputPriority.pause();
        assert wakes[0] == 3;
        assert InhouseInputPriority.remaining(now + 900) == 0;
        assert !InhouseInputPriority.waitForRelease(worker);
    }
}
