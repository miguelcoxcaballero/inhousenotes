package com.local.inhousenotes;

public class InhouseInputPriorityTest {
    public static void main(String[] args) {
        InhouseInputPriority first = new InhouseInputPriority();
        long now = 1234;
        int[] wakes = {0};
        Runnable worker = () -> wakes[0]++;
        Runnable cancelled = () -> { throw new AssertionError("Stopped worker restarted"); };
        assert !InhouseInputPriority.waitForRelease(worker);
        assert InhouseInputPriority.remaining(now) == 0;

        // 30 seconds in range must not starve the outbox. The 400 ms
        // approach window applies once, even at 250 hover reports/s.
        InhouseRefreshRatePolicy.Proximity pen = new InhouseRefreshRatePolicy.Proximity();
        for (long t = 0; t < 30000; t += 4) {
            if (pen.entered()) InhouseInputPriority.approach(now + t);
            assert InhouseInputPriority.remaining(now + t) == Math.max(0, 400 - t);
        }
        assert wakes[0] == 0;
        now += 30000;
        pen.exited();
        assert pen.entered();
        InhouseInputPriority.approach(now);
        assert InhouseInputPriority.remaining(now) == 400;

        // A 60-second contact needs no polling. Even if the pen stops moving,
        // starting a second WebView must wait for actual release.
        first.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        assert InhouseInputPriority.waitForRelease(cancelled);
        InhouseInputPriority.cancel(cancelled);
        now += 60_000;
        assert InhouseInputPriority.waitForRelease(worker);
        assert wakes[0] == 0;
        first.end(now);
        assert wakes[0] == 1;
        assert !InhouseInputPriority.waitForRelease(worker);
        InhouseInputPriority.approach(now);
        assert InhouseInputPriority.remaining(now + 599) == 1;
        assert InhouseInputPriority.remaining(now + 600) == 0;

        // The panel is still fast for 1500 ms after touch. The worker's
        // 600 ms timer would otherwise expire just as the tip returns.
        pen.exited();
        assert pen.entered();
        InhouseInputPriority.approach(now + 550);
        assert !pen.tryWarm(now + 550, true);
        for (long t = 560; t < 2000; t += 10) {
            pen.exited();
            if (pen.entered()) InhouseInputPriority.approach(now + t);
        }
        assert InhouseInputPriority.remaining(now + 600) == 350;
        assert InhouseInputPriority.remaining(now + 950) == 0;

        now += 2000;
        // A timer that fires during another stroke waits again. Releasing
        // a secondary pointer must not release the primary contact.
        first.begin();
        first.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        first.end(now + 750);
        assert wakes[0] == 2;
        first.end(now + 700);
        assert InhouseInputPriority.remaining(now + 750) == 600;
        assert wakes[0] == 2;

        // Pausing with the pen still down returns the outbox to Android.
        first.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        first.pause();
        assert wakes[0] == 3;
        assert InhouseInputPriority.remaining(now + 900) == 0;
        assert !InhouseInputPriority.waitForRelease(worker);

        // A second resumed window owns its own gesture. Detach and pause
        // notifications from the first one cannot end the second one.
        InhouseInputPriority second = new InhouseInputPriority();
        first.begin();
        second.begin();
        second.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        first.pause();
        first.pause();
        first.end(now + 950);
        assert wakes[0] == 3;
        assert InhouseInputPriority.waitForRelease(worker);
        second.end(now + 1000);
        assert wakes[0] == 4;
        assert InhouseInputPriority.remaining(now + 1000) == 600;

        first.begin();
        second.begin();
        assert InhouseInputPriority.waitForRelease(worker);
        second.end(now + 1100);
        assert wakes[0] == 4;
        first.pause();
        assert wakes[0] == 5;
        assert InhouseInputPriority.remaining(now + 1100) == 0;
        assert !InhouseInputPriority.waitForRelease(worker);
    }
}
