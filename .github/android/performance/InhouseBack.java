package com.local.inhousenotes;

import android.webkit.WebView;
import androidx.activity.OnBackPressedCallback;
import androidx.activity.OnBackPressedDispatcher;
import androidx.lifecycle.LifecycleOwner;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.util.Collections;

/** Let Android own Back at the root and route it to Notes inside a document or folder. */
final class InhouseBack extends OnBackPressedCallback {
    private static final String ORIGIN = "https://inhousenotes.com";
    private JavaScriptReplyProxy page;

    InhouseBack() {
        super(false);
    }

    static Runnable attach(LifecycleOwner owner, OnBackPressedDispatcher dispatcher, WebView view) {
        InhouseBack back = new InhouseBack();
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            dispatcher.addCallback(owner, back);
            WebViewCompat.addWebMessageListener(view, "InhouseNavigation", Collections.singleton(ORIGIN),
                (source, message, origin, mainFrame, reply) -> {
                    if (!mainFrame || !ORIGIN.equals(origin.toString())) return;
                    back.receive(message.getData(), reply);
                });
        }
        return back::reset;
    }

    void receive(String action, JavaScriptReplyProxy reply) {
        if ("enter".equals(action)) {
            page = reply;
            setEnabled(true);
        } else if ("leave".equals(action) && page == reply) {
            reset();
        }
    }

    void reset() {
        page = null;
        setEnabled(false);
    }

    @Override public void handleOnBackPressed() {
        if (page == null) return;
        try {
            page.postMessage("back");
        } catch (IllegalStateException detached) {
            // A navigation may have destroyed the old renderer.
            reset();
        }
    }
}
