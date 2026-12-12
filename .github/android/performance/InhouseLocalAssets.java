package com.local.inhousenotes;

import android.content.Context;
import android.os.Build;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebViewClient;

/** Foreground WebView policy and bundled resources. */
public final class InhouseLocalAssets {
    private InhouseLocalAssets() {}

    public static void attach(Bridge bridge, Runnable resetNavigation) {
        WebView view = bridge.getWebView();
        Context app = view.getContext().getApplicationContext();
        if (Build.VERSION.SDK_INT >= 26) view.setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_IMPORTANT, true);
        if (Build.VERSION.SDK_INT >= 23) view.getSettings().setOffscreenPreRaster(false);
        bridge.setWebViewClient(new BridgeWebViewClient(bridge) {
            @Override public void onPageStarted(WebView webView, String url, android.graphics.Bitmap favicon) {
                resetNavigation.run();
                super.onPageStarted(webView, url, favicon);
            }
            @Override public WebResourceResponse shouldInterceptRequest(WebView webView, WebResourceRequest request) {
                WebResourceResponse response = InhouseAssetStore.intercept(app, request);
                return response != null ? response : super.shouldInterceptRequest(webView, request);
            }
        });
    }
}
