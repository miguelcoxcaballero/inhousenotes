package com.local.inhousenotes;

import android.net.Uri;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;

/** One unpublished PDF, accessed only on the writer thread. See host/pdf-channel.js. */
final class InhousePdfStream {
    interface Active { boolean get(); }
    static final int HEADER = 20;
    static final int LIMIT = 180000;
    static final int MAX_NAME = 1024;
    private final InhousePdfExport file;
    private long size, written;
    private int job, next;
    String filename;

    InhousePdfStream(InhousePdfExport file) { this.file = file; }

    void reset() {
        file.cancel();
        written = size = next = 0;
    }

    /** Null acknowledges a non-final write. A URI means publication succeeded. */
    Uri append(byte[] packet, Active active) throws IOException {
        try {
            ByteBuffer in = ByteBuffer.wrap(packet).order(ByteOrder.LITTLE_ENDIAN);
            int id = in.getInt(), index = in.getInt();
            double total = in.getDouble();
            int name = in.getInt();
            if (index != next || index < 0 || !(total > 0 && total <= (long) LIMIT * Integer.MAX_VALUE)
                    || total != (long) total) throw new IOException("Invalid PDF sequence");
            if (index == 0) {
                if (name <= 0 || name > MAX_NAME || name >= in.remaining()) throw new IOException("Invalid PDF name");
                file.begin(new String(packet, HEADER, name, StandardCharsets.UTF_8));
                filename = file.filename();
                job = id;
                size = (long) total;
            } else if (name != 0 || job != id || total != size) {
                throw new IOException("Mismatched PDF transfer");
            }
            int length = in.remaining() - name;
            if (length != Math.min(LIMIT, size - written)) throw new IOException("Incomplete PDF chunk");
            file.appendBytes(packet, HEADER + name);
            written += length;
            next++;
            if (written < size) return null;
            // The Activity can close while the storage provider blocks.
            if (!active.get()) throw new IOException("PDF export cancelled");
            Uri result = file.finish();
            written = size = next = 0;
            return result;
        } catch (IOException | RuntimeException error) {
            reset();
            throw error;
        }
    }
}
