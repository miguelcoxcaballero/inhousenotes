package com.local.inhousenotes.lab

import android.content.Context
import android.content.Intent
import android.util.Log
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONObject
import java.io.IOException

/**
 * Test hooks of the debug and benchmark builds. Intent extras: `ihn.mock` = origin of tests/v6/mock/http.mjs, kept until
 * it is set to "" (every request then goes there, signed in as its first user); `ihn.frames` = a label: logs the frame
 * times measured since the last one; `ihn.off` = "blur", "glass" or both: leaves those filters out until the process ends;
 * `ihn.watch` = true: logs where the main thread was while the app started.
 */
internal object Lab {
    private const val PREFS = "ihn-lab"
    @Volatile var mock = ""
        private set

    fun open(context: Context, intent: Intent?) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val e = intent?.extras
        e?.getString("ihn.mock")?.let { prefs.edit().putString("mock", it).commit() }
        mock = prefs.getString("mock", "") ?: ""
        if (mock.isNotEmpty()) require(mock.toHttpUrlOrNull()?.host in setOf("10.0.2.2", "127.0.0.1", "localhost")) { "ihn.mock must be this machine" }
        e?.getString("ihn.off")?.let { off = it.split(',').toSet() }
        if (e?.getBoolean("ihn.watch") == true) watch()
        e?.getString("ihn.frames")?.let { Log.i("ihn-frames", report(it)) }
    }

    private var off = emptySet<String>()
    fun off(what: String) = what in off

    /** What the display system has to keep for us, for the frames report. */
    private var kept: () -> String = { "" }
    fun keeps(f: () -> String) { kept = f }

    // -------------------------------------------------------------------------------------------- start
    @Volatile private var watching = false
    fun drawn() { watching = false }
    private fun watch() {
        val main = android.os.Looper.getMainLooper().thread
        watching = true
        Thread({
            val seen = HashMap<String, Int>(); val timeline = StringBuilder(); var last = ""
            val from = android.os.SystemClock.uptimeMillis()
            while (watching && android.os.SystemClock.uptimeMillis() - from < 5000) {
                val s = main.stackTrace
                // Where it stands, what the system was doing with us, and the first method of ours.
                val at = s.take(2).joinToString(" < ") { it.className.substringAfterLast('.') + "." + it.methodName }
                val step = s.firstOrNull { it.methodName.startsWith("perform") || it.methodName.startsWith("relayout") || (it.methodName.startsWith("handle") && it.className != "android.os.Handler") }?.methodName ?: "-"
                val ours = s.firstOrNull { it.className.startsWith("com.local.inhousenotes") }?.let { it.className.substringAfterLast('.') + "." + it.methodName } ?: "-"
                seen.merge("$step | $ours | $at", 1, Int::plus)
                val now = "$step/$ours"
                if (now != last) { timeline.append(" ${android.os.SystemClock.uptimeMillis() - from}:$now"); last = now }
                Thread.sleep(5)
            }
            Log.i("ihn-watch", "timeline$timeline")
            for ((k, n) in seen.entries.sortedByDescending { it.value }.take(14)) Log.i("ihn-watch", "$n x $k")
        }, "ihn-watch").apply { priority = Thread.MAX_PRIORITY }.start()
    }

    // ------------------------------------------------------------------------------------------ network
    /** Below the redirects and the resumable-upload addresses, which keep naming Google. */
    fun client(b: OkHttpClient.Builder): OkHttpClient.Builder = b.addInterceptor { chain ->
        val r = chain.request()
        val to = mock.toHttpUrlOrNull()
        if (to == null || r.url.host == to.host) return@addInterceptor chain.proceed(r)
        chain.proceed(r.newBuilder().url(r.url.newBuilder().scheme(to.scheme).host(to.host).port(to.port).build()).header("X-Mock-Host", r.url.host).build())
    }

    /** The grant of the shared session provider: the signed-in user of the mock; null = ask the real one. */
    fun grant(): String? {
        if (mock.isEmpty()) return null
        return try {
            OkHttpClient().newCall(Request.Builder().url("$mock/__mock/session").build()).execute().use { r ->
                val s = JSONObject(r.body!!.string())
                val token = JSONObject(s.getString("drive-token-v1"))
                JSONObject().put("access_token", token.getString("token")).put("scope", token.getString("grantedScopes")).put("expiresAt", token.getLong("expiry"))
                    .put("email", s.getString("drive-hint-email")).put("client_id", "mock").put("updatedAt", System.currentTimeMillis()).toString()
            }
        } catch (e: IOException) { Log.w("ihn", "no mock session: ${e.message}"); "" }
    }

    // ------------------------------------------------------------------------------------------- frames
    private class Times { val v = ArrayList<Long>(); fun add(n: Long) { if (v.size < 20_000) v += n }
        fun json(): JSONObject { v.sort(); fun p(q: Double) = if (v.isEmpty()) 0.0 else Math.round(v[((v.size - 1) * q).toInt()] / 1e4) / 100.0
            return JSONObject().put("n", v.size).put("p50", p(.5)).put("p95", p(.95)).put("p99", p(.99)).put("max", p(1.0)) } }
    private var ui = Times(); private var pen = Times()
    private var work = 0L; private var last = 0L; private var chained = false; private var missed = 0; private var period = Long.MAX_VALUE; private var touched = 0L

    const val INPUT = 0; const val CORE = 1; const val RECORD = 2; const val CANVAS = 3; const val LAYERS = 4; const val FRONT = 5
    private val names = listOf("input", "core", "record", "canvas", "layers", "front")
    private var parts = List(6) { Times() }
    /** What the UI thread spends on pointer events, in the core's frame call, recording the window and in parts of the replay. */
    fun part(k: Int, ns: Long) { parts[k].add(ns); now[k] += ns }
    /** The time this thread really had a processor: the emulator's display takes most of them. */
    fun cpu() = android.os.Debug.threadCpuTimeNanos()
    fun layers(n: Int) { changed += n }

    // The slowest frames, each with everything since the one before it.
    private val now = LongArray(6)
    private var changed = 0; private var wall = 0L; private var busy = 0L
    private var cpu = Times()
    private val slow = ArrayList<Pair<Long, String>>()
    private fun close() {
        if (wall > 0) {
            cpu.add(busy)
            fun ms(n: Long) = Math.round(n / 1e4) / 100.0
            slow += wall to "${ms(wall)} ms, cpu ${ms(busy)}, $changed layers changed: " + names.indices.filter { now[it] > 50_000 }.joinToString { "${names[it]} ${ms(now[it])}" }
            slow.sortByDescending { it.first }
            if (slow.size > 8) slow.removeAt(8)
        }
        now.fill(0); changed = 0; wall = 0; busy = 0
    }

    /** `work` ns of one frame of the core (its call and the replay), and whether it asked for the next one. */
    fun frame(vsync: Long, work: Long, cpu: Long, more: Boolean) {
        wall += work; busy += cpu
        if (chained && last != 0L) {
            val gap = vsync - last
            if (gap in 3_000_000 until period) period = gap
            if (period != Long.MAX_VALUE) missed += (Math.round(gap.toDouble() / period).toInt() - 1).coerceIn(0, 1000)
        }
        last = vsync; chained = more
        ui.add(work)
        this.work = work
    }
    /** The window recorded its frame in `work` ns: it belongs to the core's frame of the same vsync. */
    fun drew(work: Long, cpu: Long) { part(RECORD, work); wall += work; busy += cpu; close(); if (this.work > 0 && ui.v.isNotEmpty()) { ui.v[ui.v.size - 1] = this.work + work; this.work = 0 } else ui.add(work) }
    fun pen() { if (touched == 0L) touched = System.nanoTime() }
    /** Ink of the pen was handed to the display. */
    fun ink() { if (touched != 0L) { pen.add(System.nanoTime() - touched); touched = 0 } }

    fun report(label: String): String {
        val out = JSONObject().put("label", label).put("ui", ui.json()).put("pen", pen.json()).put("missed", missed).put("periodMs", if (period == Long.MAX_VALUE) 0.0 else Math.round(period / 1e4) / 100.0)
        names.forEachIndexed { k, n -> out.put(n, parts[k].json()) }
        out.put("cpu", cpu.json()).put("slow", org.json.JSONArray(slow.map { it.second })).put("kept", kept())
        cpu = Times(); slow.clear()
        parts = List(6) { Times() }
        ui = Times(); pen = Times(); missed = 0; chained = false; touched = 0
        return out.toString()
    }
}
