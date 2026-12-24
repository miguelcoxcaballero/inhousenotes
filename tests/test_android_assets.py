"""Compile the shared asset reader, then exercise it on the JVM with recorded APK accesses."""
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest

from test_android_refresh_rate import ROOT, android_jar, java_tool

READER = ROOT / '.github/android/background/InhouseAssetStore.java'
FOREGROUND = ROOT / '.github/android/performance/InhouseLocalAssets.java'

BRIDGE = {
    'com.getcapacitor.Bridge': """public abstract class Bridge {
        public abstract android.webkit.WebView getWebView();
        public abstract void setWebViewClient(BridgeWebViewClient client);
    }""",
    'com.getcapacitor.BridgeWebViewClient': """public class BridgeWebViewClient extends android.webkit.WebViewClient {
        public BridgeWebViewClient(Bridge bridge) {}
    }""",
}

ANDROID = {
    'android.content.Context': """public class Context {
        public Context getApplicationContext() { return this; }
        public android.content.res.AssetManager getAssets() { return new android.content.res.AssetManager(); }
    }""",
    'android.content.res.AssetManager': """import java.io.*;
    public class AssetManager {
        public static final int ACCESS_STREAMING = 2;
        public static final java.util.concurrent.atomic.AtomicInteger manifests = new java.util.concurrent.atomic.AtomicInteger();
        public static final java.util.concurrent.atomic.AtomicInteger opens = new java.util.concurrent.atomic.AtomicInteger();
        public InputStream open(String name) throws IOException {
            assert name.equals("inhouse-native/native-assets.json");
            manifests.incrementAndGet();
            return new FileInputStream("native-assets.json");
        }
        public InputStream open(String name, int flag) throws IOException {
            assert flag == ACCESS_STREAMING;
            assert name.startsWith("inhouse-native/");
            opens.incrementAndGet();
            return new FileInputStream(name.substring("inhouse-native/".length()));
        }
    }""",
    'android.net.Uri': """public class Uri {
        private final java.net.URI url;
        public Uri(String value) { url = java.net.URI.create(value); }
        public String getScheme() { return url.getScheme(); }
        public String getHost() { return url.getHost(); }
        public int getPort() { return url.getPort(); }
        public String getPath() { return url.getPath(); }
        public String getQueryParameter(String key) {
            String query = url.getQuery();
            return query != null && query.startsWith(key + "=") ? query.substring(key.length() + 1) : null;
        }
    }""",
    'android.webkit.WebResourceRequest': """public record WebResourceRequest(
        android.net.Uri getUrl, String getMethod, boolean isForMainFrame) {}""",
    'android.webkit.WebResourceResponse': """public record WebResourceResponse(
        String mime, String encoding, int status, String reason, java.util.Map<String,String> headers, java.io.InputStream body) {}""",
}

CHECK = """import android.content.Context;
import android.content.res.AssetManager;
import android.net.Uri;
import android.webkit.*;
import java.util.concurrent.*;
import java.nio.file.*;

public class Check {
    static final String BASE = "https://inhousenotes.com";
    static final Context context = new Context();

    static WebResourceResponse request(String url, String method, boolean main) {
        return InhouseAssetStore.intercept(context, new WebResourceRequest(new Uri(url), method, main));
    }

    public static void main(String[] args) throws Exception {
        String path = "/host/main.js?native=" + args[0];
        String valid = BASE + path;
        assert request(valid, "GET", true) == null;
        assert request(valid, "PATCH", false) == null;
        for (String invalid : new String[] {BASE + ":444" + path, "http://inhousenotes.com" + path,
                "https://www.googleapis.com" + path, BASE + "/host/main.js", BASE + "/../" + path}) {
            assert request(invalid, "GET", false) == null;
        }
        assert AssetManager.manifests.get() == 0;
        ExecutorService pool = Executors.newFixedThreadPool(8);
        try {
            var results = new java.util.ArrayList<Future<WebResourceResponse>>();
            for (int i = 0; i < 32; i++) results.add(pool.submit(() -> request(valid, "GET", false)));
            byte[] expected = Files.readAllBytes(Path.of("host/main.js"));
            for (var result : results) {
                var response = result.get();
                assert response.status() == 200;
                assert response.encoding().equals("UTF-8");
                assert response.headers().get("Content-Length").equals(String.valueOf(expected.length));
                try (var stream = response.body()) { assert java.util.Arrays.equals(expected, stream.readAllBytes()); }
            }
        } finally { pool.shutdownNow(); }
        assert request(BASE + "/host/main.js?native=" + "0".repeat(64), "GET", false) == null;
        assert request(BASE + "/sync.html?native=" + args[0], "GET", false) == null;
        assert AssetManager.opens.get() == 32;
        var wasm = request(BASE + ":443/wasm/ihn.wasm?native=" + args[1], "GET", false);
        assert wasm.mime().equals("application/wasm") && wasm.encoding() == null;
        wasm.body().close();
        assert AssetManager.manifests.get() == 1;
    }
}
"""


class AndroidAssetTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def sources(self, classes):
        for name, body in classes.items():
            package, cls = name.rsplit('.', 1)
            path = self.root / (cls + '.java')
            path.write_text(f'package {package};\n{body}')
            yield str(path)

    def test_navigation_install(self):
        java = self.root / 'android/app/src/main/java/com/local/inhousenotes'
        java.mkdir(parents=True)
        activity = java / 'MainActivity.java'
        activity.write_text('InhouseBackgroundSync.attach(this, webView);')
        manifest = self.root / 'android/app/src/main/AndroidManifest.xml'
        manifest.write_text('<manifest xmlns:android="http://schemas.android.com/apk/res/android">\n</manifest>\n')
        install = runpy.run_path(str(ROOT / '.github/scripts/install_native_assets.py'))['install']
        for _ in range(2):
            install(self.root, ROOT)
        self.assertEqual(activity.read_text().count('InhouseBack.attach(this, getOnBackPressedDispatcher(), webView)'), 1)
        self.assertEqual(activity.read_text().count('InhousePdfChannel.attach(this, webView, newPdfExport()'), 1)
        self.assertEqual(activity.read_text().count('InhouseSpeech.attach(this, webView)'), 1)
        self.assertEqual(manifest.read_text().count('android.permission.RECORD_AUDIO'), 1)
        self.assertEqual(manifest.read_text().count('android.speech.RecognitionService'), 1)
        self.assertTrue((java / 'InhouseSpeech.java').is_file())
        self.assertTrue((java / 'InhousePdfChannel.java').is_file())
        self.assertTrue((java / 'InhousePdfStream.java').is_file())
        self.assertTrue((java / 'InhouseBack.java').is_file())
        self.assertTrue((java / 'InhouseLocalAssets.java').is_file())

    def test_navigation_callback(self):
        # AndroidX activity, lifecycle-common-jvm, webkit and the Kotlin stdlib.
        androidx = os.environ.get('ANDROIDX_CLASSPATH')
        sdk = android_jar()
        if not (androidx and sdk and java_tool('javac') and java_tool('java')):
            self.skipTest('Set ANDROIDX_CLASSPATH, ANDROID_JAR and JAVA_HOME to exercise AndroidX Back')
        cp = os.pathsep.join([str(self.root), androidx])
        subprocess.run([java_tool('javac'), '-proc:none', '-d', self.root, '-classpath', os.pathsep.join([cp, sdk]),
                        FOREGROUND.with_name('InhouseBack.java'), ROOT / 'tests/android/InhouseBackTest.java'], check=True)
        subprocess.run([java_tool('java'), '-ea', '-classpath', cp, 'com.local.inhousenotes.InhouseBackTest'], check=True)

    def test_android_api(self):
        sdk = android_jar()
        if not sdk or not java_tool('javac'):
            self.skipTest('Set ANDROID_JAR and JAVA_HOME to compile against Android')
        subprocess.run([java_tool('javac'), '-d', self.root, '-classpath', sdk,
                        *self.sources(BRIDGE), READER, FOREGROUND], check=True)

    def test_concurrent_requests(self):
        jar = os.environ.get('JSON_JAR')
        if not jar or not java_tool('javac'):
            self.skipTest('Set JSON_JAR to an org.json JVM jar and JAVA_HOME to JDK 17+')
        import hashlib
        paths = ('host/main.js', 'wasm/ihn.wasm')
        digests = [hashlib.sha256((ROOT / path).read_bytes()).hexdigest() for path in paths]
        subprocess.run([java_tool('javac'), '-d', self.root, '-classpath', jar, READER,
                        *self.sources(ANDROID), *self.sources({'com.local.inhousenotes.Check': CHECK})], check=True)
        subprocess.run([java_tool('java'), '-ea', '-classpath', os.pathsep.join([str(self.root), jar]),
                        'com.local.inhousenotes.Check', *digests], cwd=ROOT, check=True)


if __name__ == '__main__':
    unittest.main()
