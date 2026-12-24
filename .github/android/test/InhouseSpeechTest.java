package com.local.inhousenotes;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.webkit.WebView;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import androidx.test.uiautomator.By;
import androidx.test.uiautomator.UiDevice;
import androidx.test.uiautomator.UiObject2;
import androidx.test.uiautomator.Until;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.regex.Pattern;
import org.junit.Test;
import org.junit.runner.RunWith;

/** The real app on the real site: it asks for the microphone, listens and gives the words to the page. */
@RunWith(AndroidJUnit4.class)
public class InhouseSpeechTest {
    private ActivityScenario<MainActivity> app;

    private String js(String code) throws Exception {
        CountDownLatch done = new CountDownLatch(1);
        String[] value = {""};
        app.onActivity(activity -> {
            WebView view = activity.getBridge().getWebView();
            view.evaluateJavascript(code, result -> { value[0] = result; done.countDown(); });
        });
        done.await(10, TimeUnit.SECONDS);
        return value[0];
    }

    private void until(String code, String wanted) throws Exception {
        String now = "";
        for (int i = 0; i < 120; i++) {
            now = js(code);
            if (wanted.equals(now)) return;
            Thread.sleep(500);
        }
        assertEquals(code, wanted, now);
    }

    @Test public void asksListensAndTells() throws Exception {
        UiDevice device = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation());
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        String ears = InstrumentationRegistry.getInstrumentation().getContext().getPackageName() + "/com.local.inhousenotes.FakeEars";
        device.executeShellCommand("settings put secure voice_recognition_service " + ears);
        assertEquals(PackageManager.PERMISSION_DENIED, context.checkSelfPermission(Manifest.permission.RECORD_AUDIO));
        app = ActivityScenario.launch(MainActivity.class);
        until("location.origin + ' ' + document.readyState", "\"https://inhousenotes.com complete\"");
        until("typeof InhouseSpeech", "\"object\"");
        js("window.told = []; InhouseSpeech.onmessage = e => told.push(e.data); InhouseSpeech.postMessage('listen 7 es-ES')");
        UiObject2 yes = device.wait(Until.findObject(By.res(Pattern.compile(".*:id/permission_allow_(foreground_only_)?button"))), 20_000);
        assertNotNull("Android did not ask for the microphone", yes);
        yes.click();
        until("told.join('|')", "\"7 0 |7 1 dos y|7 1 dos y dos es-ES|7 2 \"");
        assertEquals(PackageManager.PERMISSION_GRANTED, context.checkSelfPermission(Manifest.permission.RECORD_AUDIO));
        // Again, now without a question. Nothing heard is said as the web says it; a stray message changes nothing.
        js("told.length = 0; InhouseSpeech.postMessage('nonsense'); InhouseSpeech.postMessage('listen 8 xx')");
        until("told.join('|')", "\"8 0 |8 2 no-speech\"");
        js("told.length = 0; InhouseSpeech.postMessage('hush')");
        Thread.sleep(500);
        assertEquals("\"\"", js("told.join('|')"));
        assertTrue(app.getState().isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED));
    }
}
