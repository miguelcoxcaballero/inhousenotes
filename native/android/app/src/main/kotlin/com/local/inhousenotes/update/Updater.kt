package com.local.inhousenotes.update

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import com.inhouse.services.updater.InstallState
import com.inhouse.services.updater.PhotosUpdateInstaller
import com.inhouse.services.updater.UpdateState
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executor

/**
 * When to look for an update, what to show and how the installation went: `vendor/inhouse-services-updater/web/updater.js`
 * without a page. B is the default channel, A needs consent, every prompt is optional and Later waits 14 days. The
 * installer itself is the frozen shared one.
 */
class Updater(
    private val activity: Activity,
    private val ui: Ui,
    private val background: Executor,
    private val installed: () -> String = { UpdateState.version(activity) },
    private val installedCode: () -> Long = { UpdateState.versionCode(activity) },
    private val now: () -> Long = System::currentTimeMillis,
    private val fetch: (String) -> String = ::download,
    private val install: (Release, PhotosUpdateInstaller.Listener, PhotosUpdateInstaller.Result) -> Unit = { r, l, d -> PhotosUpdateInstaller(activity, l).installUpdate(r.url, r.sha256, d) },
) {
    enum class Tone { NONE, BUSY, OK, WARN, ERROR }
    enum class Install { IDLE, BUSY, OPEN, CONTINUE, RETRY }

    interface Ui {
        val screen: Screen?
        fun settings(channel: String, installed: String)
        fun warning()
        fun offer(catalog: Catalog, changes: List<Release>, installed: String)
        fun outcome(title: String, message: String, recovery: String?)
        fun status(text: String, tone: Tone)
        fun installing(state: Install, downloaded: Long, total: Long, verifying: Boolean)
        fun close()
    }
    enum class Screen { SETTINGS, WARNING, OFFER, RESULT }

    private val main = Handler(Looper.getMainLooper())
    private val prefs = activity.getSharedPreferences("inhouse-services-updater-ui", 0)
    private var available: Catalog? = null
    private var checking = false
    private var generation = 0
    private var lastPrompt = ""
    var busy = false
        private set
    private var resumed = false
    private val periodic = Runnable { automatic(); arm() }

    val showing: Boolean get() = ui.screen != null
    val channel: String get() = JSONObject(UpdateState.read(activity)).optString("channel", "B")
    private fun snooze(): Long = JSONObject(UpdateState.read(activity)).optJSONObject("snooze")?.optLong(channel, 0) ?: 0
    private fun snoozed() = snooze() > now()
    private fun save(channel: String, snooze: Long?) {
        val s = JSONObject(UpdateState.read(activity))
        s.put("channel", channel).put("developmentConsent", if (channel == "A") 1 else 0)
        if (snooze != null) s.put("snooze", (s.optJSONObject("snooze") ?: JSONObject()).put(channel, snooze))
        UpdateState.save(activity, s.toString())
    }

    // ---------------------------------------------------------------------------------------- moments
    fun resume() { if (resumed) return; resumed = true; automatic(); arm() }
    fun pause() { resumed = false; main.removeCallbacks(periodic) }
    private fun arm() { main.removeCallbacks(periodic); if (resumed) main.postDelayed(periodic, 15 * 60_000L) }
    private fun automatic() { if (!refresh()) check(false) }

    /** From the profile menu. */
    fun open() { if (!busy) { settings(); check(true) } }
    fun settings() { generation++; checking = false; available = null; ui.settings(channel, installed()) }
    fun select(to: String) {
        if (busy || to == channel) return
        if (to == "A") { generation++; checking = false; available = null; ui.warning() } else change("B")
    }
    /** Only after the acknowledgement and the whole slide. */
    fun consent() = change("A")
    private fun change(to: String) { save(to, null); lastPrompt = ""; settings(); check(true) }
    fun later() { save(channel, now() + TWO_WEEKS); lastPrompt = ""; close() }
    /** Back, a tap outside or a drag down: like Later when an update is on offer. */
    fun dismiss(): Boolean { if (ui.screen == null) return false; if (!busy) { if (ui.screen == Screen.OFFER) later() else close() }; return true }
    fun close() { generation++; checking = false; available = null; ui.close() }
    fun browse(url: String) { try { activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (_: Exception) { ui.status("Could not open the page.", Tone.ERROR) } }
    fun recovery() = available?.latest?.let { page(it.url) }?.let(::browse)

    // ------------------------------------------------------------------------------------------ check
    private fun catalog(channel: String): Catalog {
        val path = "updates/$channel.json"
        var first: Catalog? = null
        try {
            first = Catalog.parse(fetch("https://raw.githubusercontent.com/${Catalog.REPOSITORY}/main/$path?check=${now()}"), channel)
            if (Catalog.newer(first.latest, installed(), installedCode())) return first
        } catch (_: Exception) { /* A release can precede the raw copy: the same channel through the API. */ }
        try {
            val o = JSONObject(fetch("https://api.github.com/repos/${Catalog.REPOSITORY}/contents/$path?ref=main&check=${now()}"))
            val second = Catalog.parse(String(android.util.Base64.decode(o.getString("content"), android.util.Base64.DEFAULT)), channel)
            if (first == null || (second.latest?.code ?: 0) >= (first.latest?.code ?: 0)) return second
        } catch (e: Exception) { if (first == null) throw e }
        return first!!
    }

    fun check(manual: Boolean) {
        if (busy || (!manual && (snoozed() || checking || ui.screen != null))) return
        if (manual) { if (ui.screen == null) ui.settings(channel, installed()); ui.status("Checking…", Tone.BUSY); generation++ }
        val token = generation
        val wanted = channel
        checking = true
        background.execute {
            val found = try { catalog(wanted) } catch (_: Exception) { null }
            main.post {
                if (token != generation || wanted != channel || activity.isDestroyed) return@post
                checking = false
                if (found != null && Catalog.newer(found.latest, installed(), installedCode())) {
                    val id = "$wanted:${found.latest!!.code}:${snooze()}"
                    if (manual || (!snoozed() && id != lastPrompt && ui.screen == null && resumed)) { if (!manual) lastPrompt = id; show(found) }
                } else if (manual) report(found)
            }
        }
    }
    private fun show(c: Catalog) { available = c; ui.offer(c, c.releases.filter { Catalog.newer(it, installed(), installedCode()) }, installed()) }
    private fun report(c: Catalog?) = when {
        c == null -> ui.status("Could not check for updates.", Tone.ERROR)
        c.latest == null -> ui.status("No releases on version ${c.channel}.", Tone.NONE)
        Catalog.compare(installed(), c.latest.version) > 0 -> ui.status("Your version is newer than version ${c.channel}.", Tone.NONE)
        else -> ui.status("You’re up to date.", Tone.OK)
    }

    // ---------------------------------------------------------------------------------------- install
    private fun pending(): JSONObject? = prefs.getString("installation", null)?.let { try { JSONObject(it) } catch (_: Exception) { null } }
    /** Written at once: the installation can end this process. */
    private fun pending(o: JSONObject?) { prefs.edit().apply { if (o == null) remove("installation") else putString("installation", o.toString()) }.commit() }

    fun update() {
        val r = available?.latest ?: return
        if (busy) return
        busy = true
        pending(JSONObject().put("version", r.version).put("versionCode", r.code).put("apkUrl", r.url).put("awaitingResult", false))
        ui.status("", Tone.NONE)
        ui.installing(Install.BUSY, -1, r.size, false)
        val listener = object : PhotosUpdateInstaller.Listener {
            override fun progress(downloadedBytes: Long, totalBytes: Long) = onMain { if (busy) ui.installing(Install.BUSY, downloadedBytes, if (totalBytes > 0) totalBytes else r.size, false) }
            override fun stage(value: String) = onMain { if (busy && value == "verifying") ui.installing(Install.BUSY, r.size, r.size, true) }
        }
        try {
            install(r, listener, object : PhotosUpdateInstaller.Result {
                override fun success(value: String) = onMain { result(value, "") }
                override fun error(code: String, message: String?, details: Any?) = onMain { result("error", message ?: "") }
            })
        } catch (e: Exception) { result("error", e.message ?: "") }
    }
    private fun onMain(r: () -> Unit) { if (Looper.myLooper() == Looper.getMainLooper()) r() else main.post(r) }

    private fun result(status: String, message: String) {
        if (status == "installed") {
            pending(null); busy = false; available = null
            ui.outcome("Update installed", "Inhouse Notes ${installed()}", null)
            return
        }
        if (status == "downloading") return
        busy = false
        if (ui.screen != Screen.OFFER) return
        when (status) {
            "ready", "installing" -> {
                pending()?.let { pending(it.put("awaitingResult", true)) }
                ui.installing(Install.OPEN, 0, 0, false)
                ui.status("Confirm the installation in Android. If the app closes, open it again.", Tone.NONE)
            }
            "permission_required" -> { ui.installing(Install.CONTINUE, 0, 0, false); ui.status("Allow installs from this app, then tap Continue.", Tone.WARN) }
            else -> {
                ui.installing(Install.RETRY, 0, 0, false)
                ui.status(message.ifEmpty { if (status == "cancelled") "Installation cancelled." else "The update could not be installed." }, if (status == "error") Tone.ERROR else Tone.WARN)
            }
        }
    }

    /** What became of the last installation. True when it was shown. Only a newer installed version is a success. */
    fun refresh(): Boolean {
        if (busy) return false
        val state = JSONObject(InstallState.read(activity))
        val p = pending()
        val code = p?.optLong("versionCode") ?: 0
        val offered = if (ui.screen == Screen.OFFER) available?.latest?.code ?: 0 else 0
        val asked = maxOf(code, offered)
        val status = state.optString("status")
        val id = "${state.optString("id")}:$status"
        if (state.has("id") && status in ENDED && id != prefs.getString("seen", "") && state.optLong("expectedVersionCode") >= asked) {
            val message = state.optString("message")
            when {
                status == "installed" || ui.screen == Screen.OFFER -> result(status, message)
                else -> ui.outcome("Update not installed", message.ifEmpty { if (status == "cancelled") "Installation cancelled." else "Android could not install the update." }, p?.takeIf { code == state.optLong("expectedVersionCode") }?.let { page(it.optString("apkUrl")) })
            }
            prefs.edit().putString("seen", id).commit()
            pending(null)
            return true
        }
        if (p == null || code < offered) return false
        if (if (installedCode() > 0) installedCode() >= code else Catalog.compare(installed(), p.optString("version")) >= 0) { result("installed", ""); return true }
        if (status == "installing" && state.optLong("expectedVersionCode") >= asked) return false
        if (p.optBoolean("awaitingResult") && !p.optBoolean("reported")) {
            val message = "Installation has not been confirmed. You can try again."
            if (ui.screen == Screen.OFFER) result("unconfirmed", message) else ui.outcome("Update not confirmed", message, page(p.optString("apkUrl")))
            pending(p.put("reported", true))
            return true
        }
        return false
    }

    companion object {
        const val TWO_WEEKS = 14 * 86_400_000L
        private val ENDED = setOf("installed", "cancelled", "error")
        fun page(url: String): String? = try { Catalog.page(url) } catch (_: Exception) { null }

        private fun download(url: String): String {
            val c = URL(url).openConnection() as HttpURLConnection
            c.connectTimeout = 12_000; c.readTimeout = 12_000; c.useCaches = false
            c.setRequestProperty("Cache-Control", "no-cache")
            try {
                if (c.responseCode !in 200..299) error("HTTP ${c.responseCode}")
                return c.inputStream.use { String(it.readBytes()) }
            } finally { c.disconnect() }
        }
    }
}
