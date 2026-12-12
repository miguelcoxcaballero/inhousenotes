package com.local.inhousenotes;

import android.content.Context;
import android.content.res.AssetManager;
import android.net.Uri;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.util.HashMap;
import java.util.Iterator;
import java.util.Map;
import org.json.JSONObject;

/** One signed APK manifest per process. Only immutable static subresources
 * qualify. Loading the manifest and opening streams run on WebView request
 * threads, never in the Activity or WorkManager's UI setup. */
final class InhouseAssetStore {
    private static volatile InhouseAssetStore shared;
    private static final String ROOT = "inhouse-native";
    private final AssetManager assets;
    private final Map<String, Entry> entries = new HashMap<>();

    private static final class Entry {
        final String digest, mime, encoding, length;

        Entry(JSONObject json) throws Exception {
            digest = json.getString("sha256");
            mime = json.getString("mime");
            length = String.valueOf(json.getLong("size"));
            encoding = mime.startsWith("text/") || mime.contains("javascript") ||
                mime.contains("json") || mime.contains("svg") ? "UTF-8" : null;
        }
    }

    private InhouseAssetStore(AssetManager assets) {
        this.assets = assets;
        try (InputStream input = assets.open(ROOT + "/native-assets.json")) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int count;
            while ((count = input.read(buffer)) != -1) bytes.write(buffer, 0, count);
            JSONObject manifest = new JSONObject(bytes.toString("UTF-8"));
            if (manifest.getInt("schemaVersion") != 1) return;
            JSONObject table = manifest.getJSONObject("assets");
            for (Iterator<String> it = table.keys(); it.hasNext();) {
                String path = it.next();
                entries.put(path, new Entry(table.getJSONObject(path)));
            }
        } catch (Exception unavailable) {
            // The installed APK cannot change within this process. Do not retry
            // the same failed disk read for every font or JS request.
            entries.clear();
        }
    }

    private static InhouseAssetStore get(Context context) {
        InhouseAssetStore store = shared;
        if (store == null) {
            synchronized (InhouseAssetStore.class) {
                store = shared;
                if (store == null) shared = store = new InhouseAssetStore(context.getApplicationContext().getAssets());
            }
        }
        return store;
    }

    static WebResourceResponse intercept(Context context, WebResourceRequest request) {
        if (request.isForMainFrame() || !"GET".equals(request.getMethod())) return null;
        Uri uri = request.getUrl();
        if (!"https".equals(uri.getScheme()) || !"inhousenotes.com".equals(uri.getHost()) ||
                (uri.getPort() != -1 && uri.getPort() != 443)) return null;
        String path = uri.getPath();
        if (path == null || !path.startsWith("/") || path.contains("..")) return null;
        String digest = uri.getQueryParameter("native");
        if (digest == null || digest.length() != 64) return null;
        return get(context).open(path, digest);
    }

    private WebResourceResponse open(String path, String digest) {
        Entry entry = entries.get(path);
        if (entry == null || !digest.equals(entry.digest)) return null;
        Map<String, String> headers = new HashMap<>();
        headers.put("Cache-Control", "public, max-age=31536000, immutable");
        headers.put("Content-Length", entry.length);
        headers.put("X-Content-Type-Options", "nosniff");
        headers.put("X-Inhouse-Asset-Source", "apk");
        InputStream input = null;
        try {
            input = assets.open(ROOT + path, AssetManager.ACCESS_STREAMING);
            return new WebResourceResponse(entry.mime, entry.encoding, 200, "OK", headers, input);
        } catch (Exception unavailable) {
            if (input != null) {
                try { input.close(); } catch (Exception ignored) {}
            }
            return null;
        }
    }
}
