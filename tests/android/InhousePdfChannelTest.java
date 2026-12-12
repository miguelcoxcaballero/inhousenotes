package com.local.inhousenotes;

import android.content.Context;
import android.os.Handler;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** Real WebMessageCompat packets, worker and writer with a recording MediaStore. */
public final class InhousePdfChannelTest {
    private static final Thread ui = Thread.currentThread();

    private static final class Page extends JavaScriptReplyProxy {
        String last;
        @Override public void postMessage(String data) { assert Thread.currentThread() == ui; last = data; }
        @Override public void postMessage(byte[] data) { throw new AssertionError(); }
    }

    private static WebMessageCompat packet(int id, int seq, int total, int count) {
        byte[] name = (seq == 0 ? "Física" : "").getBytes(StandardCharsets.UTF_8);
        var data = ByteBuffer.allocate(20 + name.length + count).order(ByteOrder.LITTLE_ENDIAN);
        data.putInt(id).putInt(seq).putDouble(total).putInt(name.length).put(name);
        return new WebMessageCompat(data.array());
    }

    private static void pump() throws Exception {
        Runnable task = Handler.tasks.poll(3, TimeUnit.SECONDS);
        assert task != null;
        task.run();
    }

    public static void main(String[] args) throws Exception {
        Context context = new Context();
        var store = context.resolver;
        var writer = new InhousePdfExport(context, file -> new android.net.Uri());
        int[] opened = { 0 };
        var channel = new InhousePdfChannel(writer, (uri, name) -> {
            assert Thread.currentThread() == ui;
            assert name.equals("Física.pdf") && store.published == opened[0] + 1;
            opened[0]++;
        });
        var page = new Page();
        var other = new Page();
        try {
            store.beforeWrite = () -> { assert Thread.currentThread() != ui; };
            for (int i = 0; i < 400; i++) {
                channel.receive(packet(-1, i, 72000000, 180000), page);
                pump();
                assert page.last.equals("4294967295:" + i);
                assert store.size == (i + 1) * 180000;
                assert store.published == (i == 399 ? 1 : 0);
            }
            assert opened[0] == 1;
            channel.receive(packet(2, 0, 180001, 180000), page);
            pump();
            channel.receive(new WebMessageCompat("cancel:2"), other);
            channel.receive(packet(2, 1, 180001, 1), other);
            assert other.last == null;
            channel.receive(packet(2, 2, 180001, 1), page);
            pump();
            assert page.last.equals("!2:2") && store.removed == 1;
            channel.receive(packet(3, 0, 2, 1), page);
            pump();
            assert page.last.equals("!3:0") && opened[0] == 1;
            store.failWrite = true;
            channel.receive(packet(4, 0, 2, 2), page);
            pump();
            assert page.last.equals("!4:0") && store.removed == 2;
            store.failWrite = false;
            CountDownLatch blocked = new CountDownLatch(1), go = new CountDownLatch(1);
            store.beforeWrite = () -> {
                assert Thread.currentThread() != ui;
                blocked.countDown();
                try { assert go.await(3, TimeUnit.SECONDS); }
                catch (InterruptedException stopped) { throw new AssertionError(stopped); }
            };
            channel.receive(packet(5, 0, 5, 5), page);
            assert blocked.await(3, TimeUnit.SECONDS);
            channel.receive(new WebMessageCompat("cancel:5"), page);
            channel.receive(packet(6, 0, 1, 1), other);
            go.countDown();
            pump();
            pump();
            assert page.last.equals("!4:0") && other.last.equals("6:0");
            assert store.removed == 3 && store.published == 2 && opened[0] == 2;
        } finally {
            channel.close();
        }
    }
}
