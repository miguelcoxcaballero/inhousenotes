"""Generated foreground lifecycle and real executor with a blocked cookie store."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_android_refresh_rate import PACKAGE, android_jar, java_tool, make_builder


class CookiePersistenceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="ihn-cookie-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src = self.root / "android/app/src/main"
        self.java = self.src / "java/com/local/inhousenotes"

    def activity(self, language, suffix):
        path = self.src / language / "com/local/inhousenotes" / ("MainActivity." + suffix)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("// Capacitor template")
        make_builder().patch_oauth_persistence(self.root, PACKAGE)
        return path.read_text()

    def check_lifecycle(self, code):
        self.assertIn("setAcceptCookie(true)", code)
        self.assertIn("setAcceptThirdPartyCookies(webView, true)", code)
        self.assertNotIn("flush()", code)
        self.assertEqual(code.count("InhouseCookieStore.requestFlush()"), 2)
        for lifecycle in ("onPause", "onStop"):
            callback = code.split(lifecycle + "()", 1)[1].split("super." + lifecycle, 1)[0]
            self.assertIn("InhouseCookieStore.requestFlush()", callback)
        self.assertTrue((self.java / "InhouseCookieStore.java").exists())

    def test_java_lifecycle(self):
        self.check_lifecycle(self.activity("java", "java"))

    def test_kotlin_lifecycle(self):
        self.check_lifecycle(self.activity("kotlin", "kt"))

    def test_android_sdk(self):
        javac, jar = java_tool("javac"), android_jar()
        if not javac or not jar:
            self.skipTest("JDK and Android SDK required")
        self.activity("java", "java")
        subprocess.run([javac, "-classpath", jar, "-d", self.root,
                        self.java / "InhouseCookieStore.java"], check=True)

    def test_flush_is_serial_and_keeps_a_trailing_write(self):
        javac, java = java_tool("javac"), java_tool("java")
        if not javac or not java:
            self.skipTest("JDK required")
        self.activity("java", "java")
        manager = self.root / "CookieManager.java"
        manager.write_text("""package android.webkit;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;
public class CookieManager {
    public static final CookieManager instance = new CookieManager();
    public static CookieManager getInstance() { return instance; }
    public static final CountDownLatch blocked = new CountDownLatch(1);
    public static final CountDownLatch release = new CountDownLatch(1);
    public static final CountDownLatch finished = new CountDownLatch(1);
    public static final AtomicInteger writes = new AtomicInteger();
    public static final AtomicInteger concurrent = new AtomicInteger();
    public static volatile int latest, persisted;
    public static volatile boolean overlap;
    public static volatile Thread caller;
    public void flush() {
        if (concurrent.incrementAndGet() != 1) overlap = true;
        int n = writes.incrementAndGet();
        caller = Thread.currentThread();
        int snapshot = latest;
        try {
            if (n == 1) {
                blocked.countDown();
                if (!release.await(5, TimeUnit.SECONDS)) throw new AssertionError("UI blocked");
            }
            persisted = snapshot;
        } catch (InterruptedException ex) { throw new AssertionError(ex); }
        finally {
            concurrent.decrementAndGet();
            if (n >= 2) finished.countDown();
        }
    }
}""")
        logger = self.root / "Log.java"
        logger.write_text("""package android.util;
public class Log { public static int w(String tag, String message) { throw new AssertionError(message); } }""")
        check = self.root / "Check.java"
        check.write_text("""package com.local.inhousenotes;
import static android.webkit.CookieManager.*;
import java.util.concurrent.TimeUnit;
public class Check {
    public static void main(String[] args) throws Exception {
        InhouseCookieStore.requestFlush();
        assert blocked.await(3, TimeUnit.SECONDS);
        assert caller != Thread.currentThread();
        for (int i = 1; i <= 1000; i++) {
            latest = i;
            InhouseCookieStore.requestFlush();
        }
        assert writes.get() == 1;
        release.countDown();
        assert finished.await(3, TimeUnit.SECONDS);
        assert !overlap && persisted == 1000;
        assert writes.get() == 2;
    }
}""")
        subprocess.run([javac, "-d", self.root, self.java / "InhouseCookieStore.java",
                        manager, logger, check], check=True)
        subprocess.run([java, "-ea", "-cp", self.root, PACKAGE + ".Check"], check=True, timeout=12)
