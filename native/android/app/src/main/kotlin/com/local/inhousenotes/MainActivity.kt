package com.local.inhousenotes

import android.content.ActivityNotFoundException
import android.content.ComponentCallbacks2
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ViewTreeObserver
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.content.ContextCompat
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.local.inhousenotes.core.Chan
import com.local.inhousenotes.core.Config
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.core.Cores
import com.local.inhousenotes.core.Life
import com.local.inhousenotes.core.Writer
import com.local.inhousenotes.lab.Lab
import com.local.inhousenotes.perf.Boot
import com.local.inhousenotes.perf.DisplayPerformance
import com.local.inhousenotes.services.Connectivity
import com.local.inhousenotes.services.Services
import com.local.inhousenotes.services.Speech
import com.local.inhousenotes.update.UpdateSheet
import com.local.inhousenotes.update.Updater

class MainActivity : ComponentActivity(), Services.Window {
    internal lateinit var view: CoreViewHolder
        private set
    internal class CoreViewHolder(val core: com.local.inhousenotes.ui.CoreView)

    private val core get() = view.core
    private lateinit var services: Services
    private lateinit var display: DisplayPerformance
    private lateinit var connectivity: Connectivity
    private var started = false
    private var link = ""
    private var picked: ((List<Uri>?) -> Unit)? = null
    private val many = registerForActivityResult(ActivityResultContracts.GetMultipleContents()) { answerPick(it) }
    private val pickMany = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { answerPick(it) }
    private val pickOne = registerForActivityResult(ActivityResultContracts.OpenDocument()) { answerPick(listOfNotNull(it)) }

    private val speech by lazy { Speech(this) }
    /** What waits for the answer about the microphone. */
    private var toHear: ((Boolean) -> Unit)? = null
    private val microphone = registerForActivityResult(ActivityResultContracts.RequestPermission()) { yes -> toHear.also { toHear = null }?.invoke(yes) }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        Boot.mark("activity")
        Lab.open(this, intent)
        bars(false)
        val v = com.local.inhousenotes.ui.CoreView(this)
        view = CoreViewHolder(v)
        v.setBackgroundColor(ContextCompat.getColor(this, R.color.ihn_boot_background))
        setContentView(v)
        display = DisplayPerformance(this, v)
        connectivity = Connectivity(this) { on -> v.engine.core?.lifecycle(if (on) Life.ONLINE else Life.OFFLINE) }
        // The intent of a restored task was already handled before the process died.
        link = if (state == null) deepLink(intent) else state.getString(LINK, "")
        v.onViewport = ::viewport
        v.onFiles = { e ->
            val permission = requestDragAndDropPermissions(e)
            services.files(e.clipData, e.x / v.density, e.y / v.density, true) { permission?.release() }
            true
        }
        ViewCompat.setOnApplyWindowInsetsListener(v) { _, i -> insets(i); i }
        holdFirstFrame()
        prepare()
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() { if (::updates.isInitialized && updates.dismiss()) return; if (v.engine.core?.back() != true) moveTaskToBack(true) }
        })
        v.requestFocus()
        if (state == null) handleRedirect(intent)
    }

    /** Keeps the launch screen until the core has drawn something, but never longer than a moment. */
    private fun holdFirstFrame() {
        val since = android.os.SystemClock.uptimeMillis()
        core.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                if (!core.hasContent && android.os.SystemClock.uptimeMillis() - since < 1500) return false
                core.viewTreeObserver.removeOnPreDrawListener(this)
                return true
            }
        })
        core.onFirstFrame = { core.background = null; Boot.mark("drawn"); Boot.log(); Lab.drawn(); reportFullyDrawn() }
    }

    private fun bars(fullscreen: Boolean) {
        val color = ContextCompat.getColor(this, R.color.ihn_boot_background)
        @Suppress("DEPRECATION") if (Build.VERSION.SDK_INT < 35) { window.statusBarColor = color; window.navigationBarColor = color }
        val light = Color.luminance(color) > 0.5f
        val c = WindowInsetsControllerCompat(window, window.decorView)
        c.isAppearanceLightStatusBars = light
        c.isAppearanceLightNavigationBars = light
        // The status bar never lies over the app: it comes down with a swipe from the edge and leaves by itself.
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT in 28..34) window.attributes = window.attributes.apply {
            layoutInDisplayCutoutMode = if (Build.VERSION.SDK_INT >= 30) android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS else android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        c.hide(if (fullscreen) WindowInsetsCompat.Type.systemBars() else WindowInsetsCompat.Type.statusBars())
        if (!fullscreen) c.show(WindowInsetsCompat.Type.navigationBars())
    }

    /**
     * Bars that a swipe brings lie over the app for a moment and move nothing. The camera keeps its own strip above the
     * app; below Android 15 the app ends at the navigation bar, from there on it knows how much of it that bar covers.
     */
    private fun insets(i: WindowInsetsCompat) {
        val nav = if (fullscreen) 0 else WindowInsetsCompat.Type.navigationBars()
        val at = i.getInsets(nav or WindowInsetsCompat.Type.displayCutout())
        val keyboard = i.getInsets(WindowInsetsCompat.Type.ime()).bottom
        val inside = Build.VERSION.SDK_INT < 35
        findViewById<android.view.View>(android.R.id.content).run {
            if (inside) setPadding(at.left, at.top, at.right, at.bottom) else setPadding(0, at.top, 0, 0)
        }
        if (inside) core.insets(Insets.NONE, maxOf(0, keyboard - at.bottom)) else core.insets(Insets.of(at.left, 0, at.right, at.bottom), keyboard)
    }

    // --------------------------------------------------------------------------------------------- engine
    private fun viewport(w: Float, h: Float, safe: FloatArray) {
        val c = core.engine.core
        if (c != null) { c.viewport(w, h, core.density, safe[0], safe[1], safe[2], safe[3]); return }
        if (size == null) Boot.mark("window")
        size = Triple(w, h, safe)
        startWhenReady()
    }

    private var size: Triple<Float, Float, FloatArray>? = null
    private var ready = false

    /** Opens the store while the window comes up: the first start brings the documents of the 5.x app over. */
    private fun prepare() = Services.io.execute {
        val problem = Cores.prepare(this)
        Boot.mark("prepared")
        // Ahead of what waits: Android's own next message stands still until its render thread has set up the GPU.
        android.os.Handler(mainLooper).postAtFrontOfQueue { if (problem == null) { ready = true; startWhenReady() } else failed(problem) }
    }
    private fun startWhenReady() {
        val (w, h, safe) = size ?: return
        if (ready && !started && !isDestroyed) { started = true; start(w, h, safe) }
    }
    private fun failed(why: String) {
        Log.e("ihn", why)
        if (isDestroyed) return
        android.app.AlertDialog.Builder(this).setTitle("Inhouse Notes could not open its storage").setMessage(why)
            .setPositiveButton("Try again") { _, _ -> prepare() }.setNegativeButton("Close") { _, _ -> finish() }.setCancelable(false).show()
    }

    private fun start(w: Float, h: Float, safe: FloatArray) {
        Boot.mark("begin")
        services = Services(this, this, core.engine::wake)
        val media = Config.media(core.dark(), core.reducedMotion(), core.mouse(), core.mouse())
        val touches = if (packageManager.hasSystemFeature("android.hardware.touchscreen.multitouch.jazzhand")) 5 else 2
        val flags = Config.APP or (if (Connectivity.online(this)) Config.ONLINE else 0) or if (BuildConfig.DEBUG && intent.getBooleanExtra("ihn.e2e", false)) Config.E2E else 0
        Boot.mark("services")
        val c = Cores.create(this, Config(flags, w, h, core.density, safe, touches, media, link), services)
        link = ""
        if (c == null) { failed("The app could not start."); started = false; return }
        Boot.mark("engine")
        core.engine.start(c)
        services.attach(c)
        waiting?.let { services.message(Chan.OAUTH, it); waiting = null }
    }

    private fun stopEngine() {
        val c = core.engine.core ?: return
        core.cancelPointers()
        c.lifecycle(Life.PAGEHIDE)
        c.lifecycle(Life.FLUSH)
        services.detach()
        core.engine.stop()
    }

    /** A new engine in a new window, at `url` when a link asked for it. */
    override fun exit(recreate: Boolean, url: String) {
        if (!recreate) { moveTaskToBack(true); return }
        stopEngine()
        link = url
        recreate()
    }
    override fun onSaveInstanceState(out: Bundle) { super.onSaveInstanceState(out); if (link.isNotEmpty()) out.putString(LINK, link) }

    // ------------------------------------------------------------------------------------------ lifecycle
    override fun onStart() {
        super.onStart()
        core.engine.visible = true
        connectivity.start()
        core.engine.core?.let { it.lifecycle(Life.VISIBILITY, 0.0); it.lifecycle(Life.RESUME) }
    }
    override fun onResume() { super.onResume(); display.resume() }
    override fun onPause() {
        display.pause()
        core.cancelPointers()
        core.engine.core?.lifecycle(Life.BLUR)
        super.onPause()
    }
    override fun onStop() {
        core.engine.core?.let { it.lifecycle(Life.VISIBILITY, 1.0); it.lifecycle(Life.FLUSH) }
        core.engine.visible = false
        core.hidden()
        connectivity.stop()
        super.onStop()
    }
    override fun onDestroy() { hush(); stopEngine(); super.onDestroy() }
    override fun onWindowFocusChanged(focus: Boolean) {
        super.onWindowFocusChanged(focus)
        if (focus) { bars(fullscreen); display.refresh() }
        if (::updates.isInitialized) if (focus) updates.resume() else updates.pause()
        core.engine.core?.lifecycle(if (focus) Life.FOCUS else Life.BLUR)
    }
    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        bars(fullscreen)
        core.engine.core?.media(core.dark(), core.reducedMotion(), core.mouse(), core.mouse())
    }
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        @Suppress("DEPRECATION") if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) core.presenter.trim()
        if (started) services.message(Chan.MEMORY, Writer().u8(level).build())
    }

    // ---------------------------------------------------------------------------------------------- input
    override fun dispatchTouchEvent(e: MotionEvent): Boolean { display.touch(e); return super.dispatchTouchEvent(e) }
    override fun dispatchGenericMotionEvent(e: MotionEvent): Boolean { display.hover(e); return super.dispatchGenericMotionEvent(e) }
    override fun dispatchKeyEvent(e: KeyEvent): Boolean {
        if (e.keyCode == KeyEvent.KEYCODE_BACK) return super.dispatchKeyEvent(e)
        if (::updates.isInitialized && updates.showing) return super.dispatchKeyEvent(e)
        if (core.key(e)) return true
        if (e.action == KeyEvent.ACTION_DOWN && e.keyCode == KeyEvent.KEYCODE_V && e.isCtrlPressed && !core.typing) {
            (getSystemService(CLIPBOARD_SERVICE) as android.content.ClipboardManager).primaryClip?.let { services.files(it, 0f, 0f, false); return true }
        }
        return super.dispatchKeyEvent(e)
    }

    // -------------------------------------------------------------------------------------------- intents
    private var waiting: ByteArray? = null

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        Lab.open(this, intent)
        if (!handleRedirect(intent)) deepLink(intent).takeIf { it.isNotEmpty() }?.let { core.engine.core?.lifecycle(Life.DEEP_LINK, s = it) }
    }
    private fun deepLink(i: Intent?): String = i?.data?.takeIf { it.scheme == "https" || it.scheme == "http" }?.toString() ?: ""

    /** The answer of the Google sign-in page. */
    private fun handleRedirect(i: Intent?): Boolean {
        val payload = redirect(i?.data ?: return false, packageName) ?: return false
        if (core.engine.core != null) services.message(Chan.OAUTH, payload.toByteArray()) else waiting = payload.toByteArray()
        return true
    }

    // -------------------------------------------------------------------------------------------- services
    override fun openUrl(url: String) {
        val uri = Uri.parse(url)
        require(uri.scheme?.lowercase() in setOf("http", "https", "mailto")) { "Unsupported link" }
        startActivity(Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE))
    }
    override fun oauth(url: String) {
        val tab = CustomTabsIntent.Builder().setShowTitle(true).build()
        tab.intent.addFlags(Intent.FLAG_ACTIVITY_NO_HISTORY)
        try { tab.launchUrl(this, Uri.parse(url)) } catch (_: ActivityNotFoundException) { openUrl(url) }
    }
    override fun share(uri: Uri, mime: String, title: String) {
        val send = Intent(Intent.ACTION_SEND).setType(mime).putExtra(Intent.EXTRA_STREAM, uri).putExtra(Intent.EXTRA_TITLE, title).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = android.content.ClipData.newRawUri(title, uri)
        startActivity(Intent.createChooser(send, title))
    }
    override fun pdfSaved(uri: Uri, name: String) {
        val open = Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/pdf").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val send = Intent(Intent.ACTION_SEND).setType("application/pdf").putExtra(Intent.EXTRA_STREAM, uri).putExtra(Intent.EXTRA_TITLE, name).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        startActivity(Intent.createChooser(open, "Abrir o compartir PDF").putExtra(Intent.EXTRA_INITIAL_INTENTS, arrayOf<android.os.Parcelable>(send)))
    }
    override fun pick(types: Array<String>, multiple: Boolean, done: (List<Uri>?) -> Unit) {
        picked?.invoke(null)
        picked = done
        try { if (multiple) pickMany.launch(types) else pickOne.launch(types) }
        catch (_: ActivityNotFoundException) { try { many.launch(types.first()) } catch (e: ActivityNotFoundException) { picked = null; throw e } }
    }
    private fun answerPick(uris: List<Uri>) { val f = picked; picked = null; f?.invoke(uris) }
    override fun updater(open: Boolean): Boolean {
        if (!::updates.isInitialized) {
            val sheet = UpdateSheet(this, findViewById(android.R.id.content))
            updates = Updater(this, sheet, Services.io)
            sheet.updater = updates
        }
        if (open) updates.open()
        if (hasWindowFocus() || open) updates.resume()
        return true
    }

    override fun select(options: List<Pair<String, Boolean>>, selected: Int, done: (Int?) -> Unit) {
        var answer: Int? = null
        val list = object : android.widget.ArrayAdapter<String>(this, android.R.layout.simple_list_item_single_choice, options.map { it.first }) {
            override fun areAllItemsEnabled() = options.none { it.second }
            override fun isEnabled(i: Int) = !options[i].second
            override fun getView(i: Int, v: android.view.View?, p: android.view.ViewGroup) = super.getView(i, v, p).also { it.isEnabled = isEnabled(i) }
        }
        android.app.AlertDialog.Builder(this).setSingleChoiceItems(list, selected) { d, i -> answer = i; d.dismiss() }.setOnDismissListener { done(answer) }.show()
    }

    override fun listen(language: String, tell: (Int, String) -> Unit) {
        hush()
        val allowed = ContextCompat.checkSelfPermission(this, android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED
        if (allowed) return speech.start(language, tell)
        toHear = { yes -> if (yes) speech.start(language, tell) else tell(2, "not-allowed") }
        microphone.launch(android.Manifest.permission.RECORD_AUDIO)
    }
    override fun hush() { toHear = null; speech.stop() }

    private lateinit var updates: Updater
    private var fullscreen = false
    override fun fullscreen(on: Boolean) {
        fullscreen = on
        bars(on)
        core.engine.core?.lifecycle(Life.FULLSCREEN, if (on) 1.0 else 0.0)
    }

    companion object {
        private const val LINK = "ihn.link"
        /** `?code=…` of the PKCE flow or `#access_token=…` of the old one; null when `uri` is no sign-in answer. */
        fun redirect(uri: Uri, packageName: String): String? {
            if (!(uri.scheme == packageName || (uri.scheme == "inhousenotes" && uri.host == "oauth2callback"))) return null
            return uri.encodedQuery?.takeIf { it.isNotEmpty() } ?: uri.encodedFragment ?: ""
        }
    }
}
