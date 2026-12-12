package com.local.inhousenotes;

import androidx.webkit.JavaScriptReplyProxy;

/** Exercise the real AndroidX callback without a WebView or an emulator. Run with -ea. */
public final class InhouseBackTest {
    private static final class Page extends JavaScriptReplyProxy {
        int count;
        boolean detached;
        @Override public void postMessage(String command) {
            if (detached) throw new IllegalStateException();
            assert command.equals("back");
            count++;
        }
        @Override public void postMessage(byte[] data) { throw new AssertionError(); }
    }

    public static void main(String[] args) {
        InhouseBack back = new InhouseBack();
        assert !back.isEnabled();
        Page first = new Page(), second = new Page();
        back.receive("unexpected", first);
        assert !back.isEnabled();
        back.receive("enter", first);
        assert back.isEnabled();
        back.handleOnBackPressed();
        assert first.count == 1;
        back.reset();
        assert !back.isEnabled();
        back.receive("enter", second);
        back.receive("leave", first);
        assert back.isEnabled();
        back.handleOnBackPressed();
        assert first.count == 1 && second.count == 1;
        back.receive("leave", second);
        assert !back.isEnabled();
        back.receive("enter", first);
        first.detached = true;
        back.handleOnBackPressed();
        assert !back.isEnabled();
        System.out.println("Android back callback passed");
    }
}
