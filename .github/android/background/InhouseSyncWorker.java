package com.local.inhousenotes;

import android.content.Context;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceError;
import android.webkit.WebResourceResponse;
import androidx.annotation.NonNull;
import androidx.work.Worker;
import androidx.work.WorkerParameters;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/** A separate editor database uses the same origin, credentials and durable outbox.
 * No Activity is required. WorkManager restores this work after process death/reboot.
 */
public final class InhouseSyncWorker extends Worker {
    private final Handler main = new Handler(Looper.getMainLooper());
    private final CountDownLatch done = new CountDownLatch(1);
    private final AtomicBoolean success = new AtomicBoolean(false);
    private WebView webView;
    public InhouseSyncWorker(@NonNull Context context, @NonNull WorkerParameters params) { super(context, params); }
    private final Runnable start = this::startWhenIdle;
    private final Runnable released = () -> main.postDelayed(start,
            InhouseInputPriority.remaining(SystemClock.uptimeMillis()));

    private void startWhenIdle() {
        if (done.getCount() == 0) return;
        if (isStopped()) { done.countDown(); return; }
        // Only defer startup. Never cancel an upload that already owns a document.
        if (InhouseInputPriority.waitForRelease(released)) return;
        long delay = InhouseInputPriority.remaining(SystemClock.uptimeMillis());
        if (delay > 0) {
            main.postDelayed(start, delay);
            return;
        }
        try {
            webView = new WebView(getApplicationContext());
            webView.getSettings().setJavaScriptEnabled(true);
            webView.getSettings().setDomStorageEnabled(true);
            webView.getSettings().setDatabaseEnabled(true);
            webView.getSettings().setAllowFileAccess(false);
            webView.getSettings().setAllowContentAccess(false);
            webView.getSettings().setUserAgentString(webView.getSettings().getUserAgentString() + " InhouseNotesApp/Background");
            Context app = getApplicationContext();
            webView.setWebViewClient(new WebViewClient() {
                @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                    return InhouseAssetStore.intercept(app, request);
                }
                @Override public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                    if (request.isForMainFrame()) done.countDown();
                }
                @Override public void onReceivedHttpError(WebView view, WebResourceRequest request, WebResourceResponse error) {
                    if (request.isForMainFrame()) done.countDown();
                }
                @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                    Uri url = request.getUrl();
                    return !"https".equals(url.getScheme()) || !"inhousenotes.com".equals(url.getHost());
                }
            });
            boolean attached = InhouseBackgroundSync.attach(getApplicationContext(), webView, result -> {
                success.set(InhouseSyncReport.drained(result));
                done.countDown();
            });
            if (!attached) { done.countDown(); return; }
            // Work that is offline or waiting for the pen has not read the
            // queue yet. Only a handoff after this boundary needs a successor.
            InhouseBackgroundSync.scanStarting();
            webView.loadUrl("https://inhousenotes.com/sync.html?inhouse_app=1&offline-worker=1");
        } catch (Exception error) { done.countDown(); }
    }

    @NonNull @Override public Result doWork() {
        main.post(start);
        try { done.await(8, TimeUnit.MINUTES); }
        catch (InterruptedException error) { Thread.currentThread().interrupt(); }
        finally { destroy(); }
        if (!success.get() || isStopped()) return Result.retry();
        InhouseBackgroundSync.retirePolling(getApplicationContext());
        return Result.success();
    }
    private void destroy() {
        done.countDown();
        main.post(() -> {
            InhouseInputPriority.cancel(released);
            main.removeCallbacks(start);
            if (webView != null) {
                webView.stopLoading();
                webView.destroy();
                webView = null;
            }
        });
    }
    @Override public void onStopped() { destroy(); super.onStopped(); }
}
