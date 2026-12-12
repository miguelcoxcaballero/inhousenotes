package com.local.inhousenotes;

import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.webkit.WebView;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleEventObserver;
import androidx.lifecycle.LifecycleOwner;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Collections;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Only the trusted foreground document can send a PDF. Never write to disk on its UI thread. */
final class InhousePdfChannel {
    private static final String ORIGIN = "https://inhousenotes.com";
    interface Chooser { void open(Uri uri, String name); }

    static Runnable attach(LifecycleOwner owner, WebView view, InhousePdfExport file, Chooser chooser) {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)
                || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_ARRAY_BUFFER)) return () -> {};
        InhousePdfChannel channel = new InhousePdfChannel(file, chooser);
        WebViewCompat.addWebMessageListener(view, "InhousePdfChannel", Collections.singleton(ORIGIN),
            (source, message, origin, mainFrame, reply) -> {
                if (mainFrame && ORIGIN.equals(origin.toString())) channel.receive(message, reply);
            });
        owner.getLifecycle().addObserver((LifecycleEventObserver) (source, event) -> {
            if (event == Lifecycle.Event.ON_DESTROY) channel.close();
        });
        return channel.expire;
    }

    private final Handler ui = new Handler(Looper.getMainLooper());
    private final Runnable expire = this::reset;
    // At most an old session's cleanup and one new write may be queued.
    private final ThreadPoolExecutor io = new ThreadPoolExecutor(1, 1, 5, TimeUnit.SECONDS,
        new ArrayBlockingQueue<>(2), task -> new Thread(task, "NotesPdfWriter"));
    private final InhousePdfStream stream;
    private final Chooser chooser;
    private JavaScriptReplyProxy page;
    private volatile int generation;
    private String job;
    private boolean writing;

    InhousePdfChannel(InhousePdfExport file, Chooser chooser) {
        stream = new InhousePdfStream(file);
        this.chooser = chooser;
        io.allowCoreThreadTimeOut(true);
    }

    void receive(WebMessageCompat message, JavaScriptReplyProxy reply) {
        if (io.isShutdown() || (page != null && page != reply)) return;
        if (message.getType() == WebMessageCompat.TYPE_STRING) {
            if (page != null && ("cancel:" + job).equals(message.getData())) reset();
            return;
        }
        byte[] bytes = message.getArrayBuffer();
        if (bytes == null || bytes.length < InhousePdfStream.HEADER
                || bytes.length > InhousePdfStream.HEADER + InhousePdfStream.MAX_NAME + InhousePdfStream.LIMIT) return;
        ByteBuffer header = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);
        String id = Long.toString(header.getInt() & 0xffffffffL);
        String key = id + ":" + header.getInt();
        if (writing || (page != null && !id.equals(job))) {
            respond(reply, "!" + key);
            return;
        }
        page = reply;
        job = id;
        writing = true;
        int ticket = generation;
        ui.removeCallbacks(expire);
        ui.postDelayed(expire, 35000);
        io.execute(() -> {
            try {
                Uri uri = stream.append(bytes, () -> generation == ticket);
                String name = stream.filename;
                ui.post(() -> {
                    if (ticket != generation) return;
                    writing = false;
                    if (uri != null) {
                        clear();
                        // The file is already in Downloads even if no viewer can open it.
                        try { chooser.open(uri, name); } catch (RuntimeException unavailable) { }
                    }
                    respond(reply, key);
                });
            } catch (IOException | RuntimeException error) {
                ui.post(() -> {
                    if (ticket != generation) return;
                    clear();
                    respond(reply, "!" + key);
                });
            }
        });
    }

    private void respond(JavaScriptReplyProxy reply, String result) {
        try { reply.postMessage(result); } catch (IllegalStateException detached) { reset(); }
    }

    private void clear() {
        ui.removeCallbacks(expire);
        generation++;
        writing = false;
        page = null;
        job = null;
    }

    private void reset() {
        if (page == null) return;
        clear();
        // Keep cleanup behind any in-flight write, but discard a queued write.
        io.getQueue().clear();
        io.execute(stream::reset);
    }

    void close() {
        reset();
        io.shutdown();
    }
}
