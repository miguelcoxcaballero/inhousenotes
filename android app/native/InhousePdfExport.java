package __PACKAGE__;

import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import android.util.Base64;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.Locale;

/** One unpublished export. Only finish() makes a complete file visible to the user. */
final class InhousePdfExport {
    interface FileUri { Uri get(File file); }
    private final Context context;
    private final FileUri legacyUri;
    private String name;
    private Uri pending;
    private File partial;
    private OutputStream stream;
    private String tail = "";
    private boolean disposed;

    InhousePdfExport(Context context, FileUri legacyUri) {
        this.context = context;
        this.legacyUri = legacyUri;
    }

    synchronized void begin(String requested) throws IOException {
        cancel();
        if (disposed) throw new IOException("Activity closed");
        name = requested == null || requested.trim().isEmpty() ? "cuaderno.pdf"
                : requested.replaceAll("[\\\\/:*?\"<>|\\p{Cntrl}]+", "_");
        if (!name.toLowerCase(Locale.ROOT).endsWith(".pdf")) name += ".pdf";
    }

    // Decode as the bridge receives each piece. Keep the final Base64 group
    // across calls, including when a sender splits a group at a chunk boundary.
    synchronized void append(String chunk) throws IOException {
        if (name == null) throw new IOException("No PDF export in progress");
        if (chunk == null || chunk.isEmpty()) return;
        try {
            if (stream == null) stream = open();
            if (chunk.indexOf('\n') >= 0 || chunk.indexOf('\r') >= 0) chunk = chunk.replace("\r", "").replace("\n", "");
            String input = tail.isEmpty() ? chunk : tail + chunk;
            int end = input.length() & ~3;
            tail = input.substring(end);
            if (end > 0) stream.write(Base64.decode(input.substring(0, end), Base64.DEFAULT));
        } catch (IOException | RuntimeException error) {
            cancel();
            throw error;
        }
    }

    // The binary channel supplies a validated payload inside its packet.
    // Write directly from that array without allocating a second copy.
    synchronized void appendBytes(byte[] packet, int offset) throws IOException {
        if (name == null) throw new IOException("No PDF export in progress");
        try {
            if (stream == null) stream = open();
            stream.write(packet, offset, packet.length - offset);
        } catch (IOException | RuntimeException error) {
            cancel();
            throw error;
        }
    }

    private OutputStream open() throws IOException {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ContentResolver resolver = context.getContentResolver();
            ContentValues values = new ContentValues();
            values.put(MediaStore.Downloads.DISPLAY_NAME, name);
            values.put(MediaStore.Downloads.MIME_TYPE, "application/pdf");
            values.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS);
            values.put(MediaStore.Downloads.IS_PENDING, 1);
            pending = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
            if (pending == null) throw new IOException("Could not create download");
            OutputStream stream = resolver.openOutputStream(pending);
            if (stream == null) throw new IOException("Could not open download");
            return stream;
        }
        File dir = new File(context.getCacheDir(), "exports");
        if (!dir.mkdirs() && !dir.isDirectory()) throw new IOException("Could not create export directory");
        partial = File.createTempFile(".ihn-", ".part", dir);
        return new FileOutputStream(partial);
    }

    synchronized String filename() { return name; }

    synchronized Uri finish() throws IOException {
        try {
            if (stream == null) throw new IOException("Empty PDF export");
            if (!tail.isEmpty()) stream.write(Base64.decode(tail, Base64.DEFAULT));
            stream.close();
            stream = null;
            Uri result;
            if (pending != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                ContentValues values = new ContentValues();
                values.put(MediaStore.Downloads.IS_PENDING, 0);
                if (context.getContentResolver().update(pending, values, null, null) != 1)
                    throw new IOException("Could not publish PDF");
                result = pending;
                pending = null;
            } else {
                File file = new File(partial.getParentFile(), name);
                result = legacyUri.get(file);
                if (!partial.renameTo(file)) throw new IOException("Could not publish PDF");
                partial = null;
            }
            return result;
        } finally {
            cancel();
        }
    }

    synchronized void cancel() {
        if (stream != null) {
            try { stream.close(); } catch (IOException | RuntimeException ignored) { }
            stream = null;
        }
        if (pending != null) {
            try { context.getContentResolver().delete(pending, null, null); } catch (RuntimeException ignored) { }
            pending = null;
        }
        if (partial != null) {
            partial.delete();
            partial = null;
        }
        name = null;
        tail = "";
    }

    synchronized void dispose() {
        disposed = true;
        cancel();
    }
}
