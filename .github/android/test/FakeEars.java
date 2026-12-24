package com.local.inhousenotes;

import android.content.Intent;
import android.os.Bundle;
import android.os.RemoteException;
import android.speech.RecognitionService;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import java.util.ArrayList;
import java.util.Collections;

/** A recogniser that always hears the same, and says in which language it was asked to listen. */
public class FakeEars extends RecognitionService {
    private static Bundle words(String text) {
        Bundle all = new Bundle();
        all.putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, new ArrayList<>(Collections.singletonList(text)));
        return all;
    }

    @Override protected void onStartListening(Intent intent, Callback to) {
        String language = intent.getStringExtra(RecognizerIntent.EXTRA_LANGUAGE);
        try {
            to.readyForSpeech(new Bundle());
            if ("xx".equals(language)) {
                to.error(SpeechRecognizer.ERROR_NO_MATCH);
                return;
            }
            to.partialResults(words("dos y"));
            to.results(words("dos y dos " + language));
        } catch (RemoteException gone) {
            throw new IllegalStateException(gone);
        }
    }
    @Override protected void onStopListening(Callback to) {}
    @Override protected void onCancel(Callback to) {}
}
