package com.local.inhousenotes;

import android.content.Context;
import android.webkit.WebView;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import androidx.work.*;
import java.util.Collections;
import java.util.concurrent.CancellationException;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import org.json.JSONObject;

/** Only the first-party top-level page can schedule account synchronization. */
public final class InhouseBackgroundSync {
    private static final String ONCE = "inhouse-offline-outbox";
    // Previous installations kept polling after the last document was saved.
    private static final String PERIODIC = "inhouse-offline-retry";
    private static final InhouseSyncHandoff handoff = new InhouseSyncHandoff();

    static void scanStarting() { handoff.scanStarting(); }

    public interface Completion { void complete(JSONObject result); }
    public static void attach(Context context, WebView webView) { attach(context, webView, null); }
    public static boolean attach(Context context, WebView webView, Completion completion) {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return false;
        Context app = context.getApplicationContext();
        WebViewCompat.addWebMessageListener(webView, "InhouseBackgroundChannel",
            Collections.singleton("https://inhousenotes.com"), (view, message, origin, mainFrame, reply) -> {
                if (!mainFrame || !"https".equals(origin.getScheme()) || !"inhousenotes.com".equals(origin.getHost())) return;
                try {
                    JSONObject data = new JSONObject(message.getData());
                    switch (data.optString("type")) {
                        case "schedule": if (completion == null) schedule(app); break;
                        case "cancel": if (completion == null) cancel(app); break;
                        case "complete": if (completion != null) completion.complete(data.optJSONObject("result")); break;
                    }
                } catch (Exception ignored) { /* An invalid message cannot alter the queue. */ }
            });
        return true;
    }
    public static void schedule(Context context) {
        Context app = context.getApplicationContext();
        handoff.schedule((followUp, failed) -> {
            WorkManager work = WorkManager.getInstance(app);
            Constraints online = new Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build();
            OneTimeWorkRequest request = new OneTimeWorkRequest.Builder(InhouseSyncWorker.class)
                    .setConstraints(online)
                    .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS).build();
            Operation submission = work.enqueueUniqueWork(ONCE,
                    followUp ? ExistingWorkPolicy.APPEND_OR_REPLACE : ExistingWorkPolicy.KEEP, request);
            // The listener runs only after completion, never wait on the UI thread.
            submission.getResult().addListener(() -> {
                try { submission.getResult().get(); }
                catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    failed.run();
                } catch (ExecutionException | CancellationException error) { failed.run(); }
            }, Runnable::run);
            work.cancelUniqueWork(PERIODIC);
        });
    }
    public static void cancel(Context context) {
        WorkManager work = WorkManager.getInstance(context);
        handoff.cancelled();
        work.cancelUniqueWork(ONCE); work.cancelUniqueWork(PERIODIC);
    }
    static void retirePolling(Context context) {
        WorkManager.getInstance(context).cancelUniqueWork(PERIODIC);
    }
    private InhouseBackgroundSync() {}
}
