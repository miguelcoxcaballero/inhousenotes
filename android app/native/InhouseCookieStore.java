package __PACKAGE__;

import android.util.Log;
import android.webkit.CookieManager;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** CookieManager.flush() waits for disk. Keep that wait off Activity callbacks. */
final class InhouseCookieStore {
    private InhouseCookieStore() {}

    // One writer for the process-wide WebView store. A queued flush reads the
    // latest cookies when it starts, covering all requests while it waits.
    // Keep a trailing write if cookies change during an in-flight flush.
    private static final ThreadPoolExecutor writer = new ThreadPoolExecutor(
            1, 1, 5, TimeUnit.SECONDS, new ArrayBlockingQueue<>(1),
            task -> {
                Thread thread = new Thread(task, "NotesCookies");
                thread.setDaemon(true);
                return thread;
            }, new ThreadPoolExecutor.DiscardPolicy());
    static { writer.allowCoreThreadTimeOut(true); }

    static void requestFlush() {
        writer.execute(InhouseCookieStore::flush);
    }

    private static void flush() {
        try {
            CookieManager.getInstance().flush();
        } catch (RuntimeException unavailable) {
            // WebView manages normal persistence. Retry at the next lifecycle boundary.
            Log.w("InhouseNotes", "Cookie storage unavailable during backgrounding");
        }
    }
}
