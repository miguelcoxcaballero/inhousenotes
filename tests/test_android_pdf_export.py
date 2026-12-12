"""Compile the Android writer against the SDK and exercise it with a constrained JVM heap."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

from test_android_refresh_rate import ROOT, PACKAGE, make_builder, java_tool, android_jar


# A recording MediaStore and file-backed pre-Q cache. No Android emulator required.
FAKES = {
    "net.Uri": "public class Uri {}",
    "os.Build": """public class Build {
        public static class VERSION { public static int SDK_INT = 35; }
        public static class VERSION_CODES { public static final int Q = 29; }
    }""",
    "os.Environment": 'public class Environment { public static final String DIRECTORY_DOWNLOADS = "Download"; }',
    "provider.MediaStore": """public class MediaStore {
        public static class Downloads {
            public static final String DISPLAY_NAME="name", MIME_TYPE="mime", RELATIVE_PATH="path", IS_PENDING="pending";
            public static final android.net.Uri EXTERNAL_CONTENT_URI = new android.net.Uri();
        }
    }""",
    "util.Base64": """public class Base64 {
        public static final int DEFAULT = 0;
        public static byte[] decode(String s, int flags) { return java.util.Base64.getDecoder().decode(s); }
    }""",
    "content.ContentValues": "public class ContentValues extends java.util.HashMap<String,Object> {}",
    "content.Context": """public class Context {
        public final ContentResolver resolver = new ContentResolver();
        public ContentResolver getContentResolver() { return resolver; }
        public java.io.File getCacheDir() { return new java.io.File("."); }
    }""",
    "content.ContentResolver": """import android.net.Uri;
    import java.io.*;
    public class ContentResolver {
        public boolean closed, failWrite, failUpdate;
        public Runnable beforeWrite;
        public int removed, published;
        public long size;
        public Uri insert(Uri uri, ContentValues v) {
            assert (int)v.get("pending") == 1;
            size = 0;
            closed = false;
            return new Uri();
        }
        public OutputStream openOutputStream(Uri uri) {
            return new OutputStream() {
                public void write(int b) { throw new AssertionError(); }
                public void write(byte[] b, int start, int count) throws IOException {
                    if (beforeWrite != null) beforeWrite.run();
                    if (failWrite) throw new IOException("Storage full");
                    assert count <= 180000;
                    size += count;
                }
                public void close() { closed = true; }
            };
        }
        public int update(Uri uri, ContentValues v, String where, String[] args) {
            assert closed && (int)v.get("pending") == 0;
            if (failUpdate) return 0;
            published++;
            return 1;
        }
        public int delete(Uri uri, String where, String[] args) { removed++; return 1; }
    }""",
}

HARNESS = """import java.io.IOException;
import java.nio.file.*;
import android.content.Context;
import android.os.Build;

public class ExportTest {
    interface Operation { void run() throws IOException; }
    static void fails(Operation op) {
        try { op.run(); throw new AssertionError("Unexpected success"); }
        catch (IOException expected) { }
    }
    public static void main(String[] args) throws Exception {
        Context context = new Context();
        var store = context.resolver;
        var export = new InhousePdfExport(context, file -> new android.net.Uri());
        String chunk = java.util.Base64.getEncoder().encodeToString(new byte[180000]);
        export.begin("Large");
        for (int i = 0; i < 400; i++) {
            export.append(chunk);
            assert store.size == (i+1)*180000L && store.published == 0;
        }
        export.finish();
        assert store.published == 1 && store.removed == 0;
        export.begin("Interrupted");
        export.append(chunk);
        export.begin("Write failure");
        assert store.closed && store.removed == 1;
        store.failWrite = true;
        fails(() -> export.append(chunk));
        fails(export::finish);
        assert store.closed && store.removed == 2 && store.published == 1;
        store.failWrite = false;
        export.begin("Publication failure");
        export.append(chunk);
        store.failUpdate = true;
        fails(export::finish);
        assert store.removed == 3 && store.published == 1;
        export.begin("Empty");
        fails(export::finish);

        Build.VERSION.SDK_INT = 28;
        export.begin("old/file");
        assert export.filename().equals("old_file.pdf");
        byte[] pdf = "%PDF-1.7 data".getBytes();
        String encoded = java.util.Base64.getEncoder().encodeToString(pdf);
        for (int i = 0; i < encoded.length(); i++) export.append(encoded.substring(i,i+1));
        Path file = Path.of("exports/old_file.pdf");
        assert !Files.exists(file);
        export.finish();
        assert java.util.Arrays.equals(Files.readAllBytes(file), pdf);
        export.begin("old_file.pdf");
        export.append(chunk);
        export.dispose();
        fails(export::finish);
        assert java.util.Arrays.equals(Files.readAllBytes(file), pdf);
        try (var files = Files.list(file.getParent())) { assert files.count() == 1; }
        fails(() -> export.begin("closed"));
    }
}
"""


class AndroidPdfTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        main = self.root / "android/app/src/main"
        java = main / "java" / Path(*PACKAGE.split("."))
        java.mkdir(parents=True)
        self.writer = java / "InhousePdfExport.java"
        for language, extension in (("java", "java"), ("kotlin", "kt")):
            activity = main / language / Path(*PACKAGE.split(".")) / ("MainActivity." + extension)
            activity.parent.mkdir(parents=True, exist_ok=True)
            activity.touch()
            make_builder().patch_oauth_persistence(self.root, PACKAGE)
            text = activity.read_text()
            for method in ("begin", "append", "cancel", "finish", "dispose"):
                self.assertIn("pdfExport." + method + "(", text)
            self.assertNotIn("pendingPdfBase64", text)
            activity.unlink()

    def test_android_sdk(self):
        javac, jar = java_tool("javac"), android_jar()
        if not javac or not jar:
            self.skipTest("JDK and Android SDK required")
        subprocess.run([javac, "-classpath", jar, "-d", str(self.root), str(self.writer)], check=True)

    def test_binary_channel(self):
        javac, java, sdk = java_tool("javac"), java_tool("java"), android_jar()
        deps = os.environ.get("ANDROIDX_CLASSPATH")
        if not (javac and java and sdk and deps):
            self.skipTest("JDK, SDK and AndroidX required")
        channel = ROOT / ".github/android/performance/InhousePdfChannel.java"
        sources = [self.writer, channel, channel.with_name("InhousePdfStream.java")]
        cp = os.pathsep.join([str(self.root), deps, sdk])
        subprocess.run([javac, "-proc:none", "-d", self.root, "-classpath", cp, *sources], check=True)
        for qualified, body in FAKES.items():
            package, name = qualified.split(".")
            (self.root / (name + ".java")).write_text(f"package android.{package};\n{body}")
        (self.root / "Looper.java").write_text("package android.os; public class Looper { public static Looper getMainLooper() { return new Looper(); } }")
        (self.root / "Handler.java").write_text("""package android.os;
            public class Handler {
                public static final java.util.concurrent.BlockingQueue<Runnable> tasks = new java.util.concurrent.LinkedBlockingQueue<>();
                public Handler(Looper looper) {}
                public boolean post(Runnable action) { return tasks.offer(action); }
                public boolean postDelayed(Runnable action, long ms) { return true; }
                public void removeCallbacks(Runnable action) {}
            }""")
        subprocess.run([javac, "-proc:none", "-d", self.root, "-classpath", cp, self.writer, *self.root.glob("*.java"),
                        ROOT / "tests/android/InhousePdfChannelTest.java"], check=True)
        subprocess.run([java, "-Xmx16m", "-ea", "-classpath", cp, PACKAGE + ".InhousePdfChannelTest"], check=True, timeout=30)

    def test_stream_lifecycle(self):
        javac, java = java_tool("javac"), java_tool("java")
        if not javac or not java:
            self.skipTest("JDK required")
        for qualified, body in FAKES.items():
            package, name = qualified.split(".")
            (self.root / (name + ".java")).write_text(f"package android.{package};\n{body}")
        (self.root / "ExportTest.java").write_text(f"package {PACKAGE};\n{HARNESS}")
        subprocess.run([javac, "-d", ".", str(self.writer), *map(str, self.root.glob("*.java"))], cwd=self.root, check=True)
        subprocess.run([java, "-Xmx16m", "-ea", PACKAGE + ".ExportTest"], cwd=self.root, check=True)


if __name__ == "__main__":
    unittest.main()
