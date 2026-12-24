package com.local.inhousenotes;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.webkit.WebView;
import androidx.activity.ComponentActivity;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleEventObserver;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.util.Collections;
import java.util.List;

/**
 * The microphone for the page: a WebView has no speech recogniser of its own, so this is the one of the device.
 * From the page: "listen ID LANGUAGE" or "hush". To the page: "ID WHAT TEXT", where WHAT is 0 the microphone is
 * open, 1 the words so far and, once, 2 why it ended, in the words of the web's SpeechRecognition
 * (host/platform.js). Only on the UI thread.
 */
final class InhouseSpeech implements RecognitionListener {
    private static final String ORIGIN = "https://inhousenotes.com";
    private static final long OPENS_WITHIN_MS = 8000;

    private final Context context;
    private final Handler clock = new Handler(Looper.getMainLooper());
    private final Runnable silent = () -> end("silent");
    private ActivityResultLauncher<String> permission;
    private JavaScriptReplyProxy page;
    private String id = "";
    private String language = "";
    private SpeechRecognizer recognizer;

    private InhouseSpeech(Context context) { this.context = context; }

    /** Call it in onCreate. The result closes the microphone when the page goes away. */
    static Runnable attach(ComponentActivity activity, WebView view) {
        InhouseSpeech speech = new InhouseSpeech(activity);
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return speech::stop;
        speech.permission = activity.registerForActivityResult(new ActivityResultContracts.RequestPermission(), allowed -> {
            if (speech.page == null) return;
            if (allowed) speech.start(); else speech.end("not-allowed");
        });
        activity.getLifecycle().addObserver((LifecycleEventObserver) (owner, event) -> {
            if (event == Lifecycle.Event.ON_DESTROY) speech.stop();
        });
        WebViewCompat.addWebMessageListener(view, "InhouseSpeech", Collections.singleton(ORIGIN),
            (source, message, origin, mainFrame, reply) -> {
                if (mainFrame && ORIGIN.equals(origin.toString())) speech.receive(message.getData(), reply);
            });
        return speech::stop;
    }

    private void receive(String message, JavaScriptReplyProxy reply) {
        String[] words = message == null ? new String[0] : message.split(" ", 3);
        if (words.length == 1 && "hush".equals(words[0])) stop();
        if (words.length != 3 || !"listen".equals(words[0])) return;
        stop();
        page = reply;
        id = words[1];
        language = words[2];
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) start();
        else permission.launch(Manifest.permission.RECORD_AUDIO);
    }

    private void start() {
        if (!SpeechRecognizer.isRecognitionAvailable(context)) {
            end("unsupported");
            return;
        }
        recognizer = SpeechRecognizer.createSpeechRecognizer(context);
        recognizer.setRecognitionListener(this);
        Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            .putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.getPackageName());
        if (!language.isEmpty()) intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, language);
        clock.postDelayed(silent, OPENS_WITHIN_MS);
        recognizer.startListening(intent);
    }

    /** Closes the microphone without another word. */
    private void stop() {
        clock.removeCallbacks(silent);
        page = null;
        SpeechRecognizer old = recognizer;
        recognizer = null;
        if (old != null) {
            old.cancel();
            old.destroy();
        }
    }

    private void tell(int what, String text) {
        if (page == null) return;
        try {
            page.postMessage(id + " " + what + " " + text);
        } catch (IllegalStateException detached) {
            // A navigation may have destroyed the old renderer.
            stop();
        }
    }

    private void end(String why) {
        tell(2, why);
        stop();
    }

    private void words(Bundle results) {
        List<String> all = results == null ? null : results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (all != null && !all.isEmpty() && all.get(0) != null && !all.get(0).isEmpty()) tell(1, all.get(0));
    }

    @Override public void onReadyForSpeech(Bundle parameters) {
        clock.removeCallbacks(silent);
        tell(0, "");
    }
    @Override public void onPartialResults(Bundle results) { words(results); }
    @Override public void onResults(Bundle results) {
        words(results);
        end("");
    }
    @Override public void onError(int code) { end(reason(code)); }
    @Override public void onBeginningOfSpeech() {}
    @Override public void onRmsChanged(float level) {}
    @Override public void onBufferReceived(byte[] buffer) {}
    @Override public void onEndOfSpeech() {}
    @Override public void onEvent(int type, Bundle parameters) {}

    static String reason(int code) {
        switch (code) {
            case SpeechRecognizer.ERROR_NO_MATCH: case SpeechRecognizer.ERROR_SPEECH_TIMEOUT: return "no-speech";
            case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS: return "not-allowed";
            case SpeechRecognizer.ERROR_NETWORK: case SpeechRecognizer.ERROR_NETWORK_TIMEOUT: case SpeechRecognizer.ERROR_SERVER: return "network";
            case SpeechRecognizer.ERROR_AUDIO: return "audio-capture";
            case 12: case 13: return "language-not-supported"; // ERROR_LANGUAGE_NOT_SUPPORTED, ERROR_LANGUAGE_UNAVAILABLE since API 31
            default: return "silent"; // The service did not start: busy, disconnected, a client error.
        }
    }
}
