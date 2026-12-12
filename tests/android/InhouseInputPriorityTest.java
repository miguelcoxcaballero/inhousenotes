package com.local.inhousenotes;

public class InhouseInputPriorityTest {
    public static void main(String[] args) {
        long now = 1234;
        // New process or no active user. Background work can start immediately.
        assert InhouseInputPriority.remaining(now) == 0;
        long wake = now;
        int checks = 0;
        // A worker becomes runnable on the first frame of a minute of writing.
        for (int i = 0; i < 7500; i++, now += 8) {
            InhouseInputPriority.touch(now);
            if (wake <= now) {
                long remaining = InhouseInputPriority.remaining(now);
                assert remaining > 0;
                wake = now + remaining;
                checks++;
            }
        }
        assert checks == 100 : checks;
        long last = now - 8;
        // Out-of-order delivery cannot make a newer contact expire early.
        InhouseInputPriority.touch(last - 300);
        assert InhouseInputPriority.remaining(last + 599) == 1;
        assert InhouseInputPriority.remaining(last + 600) == 0;
        // A user leaving the app hands the outbox back to Android.
        InhouseInputPriority.touch(last + 900);
        InhouseInputPriority.pause();
        assert InhouseInputPriority.remaining(last + 901) == 0;
    }
}
