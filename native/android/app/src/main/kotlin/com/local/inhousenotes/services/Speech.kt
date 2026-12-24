package com.local.inhousenotes.services

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.speech.RecognitionListener
import android.speech.RecognitionService
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer

/**
 * The recogniser of the device, open until [stop]. A recogniser ends after every sentence and every silence: the
 * next one starts here at once, and nobody outside notices. Where Android can (13 and later) one session goes on
 * from sentence to sentence. The words and errors are those of the web's `SpeechRecognition` (host/platform.js):
 * 0 open, 1 words so far, 3 the sentence is complete, 2 closed and why. Only on the UI thread.
 */
class Speech(private val context: Context) {
    private var session: Session? = null

    fun start(language: String, tell: (Int, String) -> Unit) {
        stop()
        if (!SpeechRecognizer.isRecognitionAvailable(context)) return tell(2, "unsupported")
        session = Session(language, tell).also { it.open() }
    }

    /** Closes the microphone without another word. */
    fun stop() { session?.let { session = null; it.close() } }

    private inner class Session(private val language: String, private val tell: (Int, String) -> Unit) : RecognitionListener {
        private val clock = Handler(Looper.getMainLooper())
        private val sound = context.getSystemService(AudioManager::class.java)
        private var own: SpeechRecognizer? = null
        private var alive = true
        private var last = ""
        /** One session for many sentences, until it proves not to work here. */
        private var segments = Build.VERSION.SDK_INT >= 33
        private var since = 0L
        /** Times in a row that it closed at once. */
        private var tries = 0
        private var muted = false
        /** Only the recogniser of the device: the better one did not work. */
        private var plain = false

        fun open(again: Boolean = false) {
            if (!alive) return
            since = SystemClock.elapsedRealtime()
            val better = if (plain) null else better()
            val it = own ?: (if (better != null) SpeechRecognizer.createSpeechRecognizer(context, better) else SpeechRecognizer.createSpeechRecognizer(context)).also { made -> own = made; made.setRecognitionListener(this) }
            val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 1500)
            if (segments) intent.putExtra(RecognizerIntent.EXTRA_SEGMENTED_SESSION, RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS)
            // Commas and capitals, without waiting longer for them.
            if (Build.VERSION.SDK_INT >= 33) intent.putExtra(RecognizerIntent.EXTRA_ENABLE_FORMATTING, RecognizerIntent.FORMATTING_OPTIMIZE_LATENCY)
            if (language.isNotEmpty()) intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
            // The tone of the start is for the first time only. Music goes on.
            if (again) quiet(true)
            it.startListening(intent)
        }

        fun close() {
            alive = false
            clock.removeCallbacksAndMessages(null)
            quiet(false)
            own?.let { own = null; it.cancel(); it.destroy() }
        }

        private fun quiet(on: Boolean) {
            if (on == muted || on && sound.isMusicActive) return
            // Never for long, whatever the recogniser does.
            if (on) clock.postDelayed({ quiet(false) }, 1200)
            try {
                sound.adjustStreamVolume(AudioManager.STREAM_MUSIC, if (on) AudioManager.ADJUST_MUTE else AudioManager.ADJUST_UNMUTE, 0)
                muted = on
            } catch (_: SecurityException) { muted = false }
        }

        private fun words(b: Bundle?) = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty()

        private fun heard(w: String) {
            if (!alive || w.isBlank()) return
            tries = 0
            if (w != last) { last = w; tell(1, w) }
            if (segments) {
                // A recogniser that takes the request and never ends a sentence is asked for one at a time from now on.
                clock.removeCallbacks(stuck)
                clock.postDelayed(stuck, 2500)
            }
        }

        private val stuck = Runnable { segments = false; own?.stopListening() }

        private fun sentence(w: String) {
            clock.removeCallbacks(stuck)
            if (!alive) return
            if (w.isNotBlank()) { if (w != last) tell(1, w) } else if (last.isBlank()) return
            last = ""
            tell(3, "")
        }

        private fun next(wait: Long) { clock.postDelayed({ open(again = true) }, wait) }

        private fun end(why: String) {
            if (!alive) return
            if (session === this) session = null
            close()
            tell(2, why)
        }

        override fun onReadyForSpeech(b: Bundle?) { if (alive) { clock.postDelayed({ quiet(false) }, 250); tell(0, "") } }
        override fun onPartialResults(b: Bundle?) = heard(words(b))
        override fun onResults(b: Bundle?) { sentence(words(b)); tries = 0; next(30) }
        override fun onSegmentResults(b: Bundle) = sentence(words(b))
        override fun onEndOfSegmentedSession() { sentence(""); next(30) }

        override fun onError(code: Int) {
            if (!alive) return
            sentence("")
            val lasted = SystemClock.elapsedRealtime() - since
            tries = if (lasted > 1500) 0 else tries + 1
            if (!plain && tries > 0 && better() != null && reason(code) != "network") {
                plain = true
                own?.let { own = null; it.destroy() }
                return next(30)
            }
            // Allowed a moment ago, and the system does not know it everywhere yet.
            if (code == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS && tries in 1..5
                && context.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                own?.let { own = null; it.destroy() }
                return next(250)
            }
            when (val why = reason(code)) {
                // A silence, or a recogniser that was not ready yet.
                "no-speech" -> {
                    if (tries >= 8) return end("no-speech")
                    if (code != SpeechRecognizer.ERROR_NO_MATCH && code != SpeechRecognizer.ERROR_SPEECH_TIMEOUT) own?.let { own = null; it.destroy() }
                    if (tries >= 3) segments = false
                    next(if (tries < 2) 30L else 150L shl minOf(tries, 4))
                }
                else -> end(why)
            }
        }

        override fun onBeginningOfSpeech() {}
        override fun onRmsChanged(v: Float) {}
        override fun onBufferReceived(b: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(type: Int, b: Bundle?) {}
    }

    /** Google's recogniser where the maker of the phone put its own in its place; another choice of theirs is kept. */
    private fun better(): ComponentName? {
        val now = try { Settings.Secure.getString(context.contentResolver, "voice_recognition_service") } catch (_: SecurityException) { null }
        if (now != null && !now.startsWith("com.samsung.")) return null
        return context.packageManager.queryIntentServices(Intent(RecognitionService.SERVICE_INTERFACE), 0)
            .firstOrNull { it.serviceInfo.packageName == "com.google.android.googlequicksearchbox" }
            ?.let { ComponentName(it.serviceInfo.packageName, it.serviceInfo.name) }
    }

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
