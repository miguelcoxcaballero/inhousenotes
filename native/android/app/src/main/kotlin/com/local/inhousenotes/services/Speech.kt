package com.local.inhousenotes.services

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer

/**
 * One utterance at a time through the recogniser of the device, with the words and the errors of the web's
 * `SpeechRecognition` (host/platform.js). Only on the UI thread.
 */
class Speech(private val context: Context) {
    private var own: SpeechRecognizer? = null

    fun start(language: String, tell: (Int, String) -> Unit) {
        stop()
        if (!SpeechRecognizer.isRecognitionAvailable(context)) return tell(2, "unsupported")
        val it = SpeechRecognizer.createSpeechRecognizer(context)
        own = it
        it.setRecognitionListener(object : RecognitionListener {
            private fun words(b: Bundle?) = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty()
            private fun end(why: String) {
                if (own !== it) return
                stop()
                tell(2, why)
            }
            override fun onPartialResults(b: Bundle?) { val w = words(b); if (own === it && w.isNotEmpty()) tell(1, w) }
            override fun onResults(b: Bundle?) { val w = words(b); if (own === it && w.isNotEmpty()) tell(1, w); end("") }
            override fun onError(code: Int) = end(reason(code))
            override fun onReadyForSpeech(b: Bundle?) { if (own === it) tell(0, "") }
            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(v: Float) {}
            override fun onBufferReceived(b: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onEvent(type: Int, b: Bundle?) {}
        })
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        if (language.isNotEmpty()) intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
        it.startListening(intent)
    }

    /** Closes the microphone without another word. */
    fun stop() { own?.let { own = null; it.cancel(); it.destroy() } }

    companion object {
        fun reason(code: Int) = when (code) {
            SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "not-allowed"
            SpeechRecognizer.ERROR_NETWORK, SpeechRecognizer.ERROR_NETWORK_TIMEOUT, SpeechRecognizer.ERROR_SERVER -> "network"
            SpeechRecognizer.ERROR_AUDIO -> "audio-capture"
            12, 13 -> "language-not-supported" // ERROR_LANGUAGE_NOT_SUPPORTED, ERROR_LANGUAGE_UNAVAILABLE since API 31
            else -> "no-speech"
        }
    }
}
