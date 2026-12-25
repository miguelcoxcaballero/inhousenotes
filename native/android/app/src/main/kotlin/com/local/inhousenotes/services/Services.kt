package com.local.inhousenotes.services

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.util.Log
import android.widget.Toast
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.core.Chan
import com.local.inhousenotes.core.Platform
import com.local.inhousenotes.core.Reader
import com.local.inhousenotes.core.Writer
import com.local.inhousenotes.render.CanvasEngine
import com.local.inhousenotes.render.Fonts
import com.local.inhousenotes.render.ImageData
import com.local.inhousenotes.render.ImageLoader
import com.local.inhousenotes.render.Raster
import com.local.inhousenotes.render.TilePool
import java.io.File
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/**
 * The [Platform] of one engine (docs/native/CONTRACTS.md §3.2). Everything that needs a window goes to [window], which
 * the headless engine does not have.
 */
class Services(context: Context, private val window: Window?, private val onWake: () -> Unit, private val syncDone: (String) -> Unit = {}) : Platform {
    /** Called on the UI thread. */
    interface Window {
        fun openUrl(url: String)
        fun oauth(url: String)
        fun share(uri: Uri, mime: String, title: String)
        fun pick(types: Array<String>, multiple: Boolean, done: (List<Uri>?) -> Unit)
        fun pdfSaved(uri: Uri, name: String)
        fun updater(open: Boolean): Boolean
        fun fullscreen(on: Boolean)
        /** Options and whether each is disabled; answers the chosen index or null. */
        fun select(options: List<Pair<String, Boolean>>, selected: Int, done: (Int?) -> Unit)
        fun exit(recreate: Boolean, url: String)
        /** Turns one utterance into text; `tell(0, "")` when the microphone is open, `tell(1, text so far)`, then once `tell(2, why it ended)`. */
        fun listen(language: String, tell: (Int, String) -> Unit)
        fun hush()
    }

    private val app = context.applicationContext
    private val lock = Any()
    private var core: Core? = null
    private var early: ArrayList<(Core) -> Unit>? = ArrayList()

    /** Answers can be ready before `create()` has returned: they wait for this. */
    fun attach(c: Core) { val q = synchronized(lock) { core = c; early.also { early = null } }; q?.forEach { it(c) } }
    fun detach() { synchronized(lock) { core = null; early = null }; http.cancelAll(); PdfPages.thread.execute { pages.close() } }
    private fun tell(what: (Core) -> Unit) { synchronized(lock) { early?.add(what) ?: core?.let(what) } }
    fun complete(req: Int, status: Int, data: ByteArray? = null) = tell { it.complete(req, status, data) }
    fun message(chan: Int, data: ByteArray) = tell { it.message(chan, data) }

    private val http = Http({ message(Chan.HTTP_HEADERS, Writer().i32(it).build()) }, { req, data -> message(Chan.HTTP_PART, Writer().i32(req).raw(data).build()) }, ::complete)
    private val secrets by lazy { Secrets(app) }
    private val pages = PdfPages()
    private val fonts by lazy { Fonts(app.assets) }
    private val loader by lazy { ImageLoader(app.assets) { Http.get(it) } }

    override fun wake() = onWake()
    override fun intl(op: Int, input: String): String = try { Intl.run(op, input) } catch (e: Exception) { Log.w("ihn", "intl $op", e); "" }
    override fun log(level: Int, text: String) { Log.println(Log.DEBUG + level.coerceIn(0, 3), "ihn", text) }

    /** Runs `work` elsewhere and answers with its bytes, or with -2 and the message. */
    private fun background(req: Int, on: java.util.concurrent.Executor = io, work: () -> ByteArray?) = on.execute {
        try { complete(req, 0, work()) }
        catch (e: Exception) { Log.w("ihn", "request $req", e); complete(req, FAILED, (e.message ?: e.javaClass.simpleName).toByteArray()) }
        catch (e: OutOfMemoryError) { complete(req, FAILED, "Not enough memory".toByteArray()) }
        catch (e: LinkageError) { complete(req, UNAVAILABLE); Log.w("ihn", "request $req", e) } // Robolectric has no PdfRenderer
    }
    private fun onWindow(req: Int, work: (Window) -> ByteArray?) {
        val w = window ?: return complete(req, UNAVAILABLE)
        app.mainExecutor2().execute { try { complete(req, 0, work(w)) } catch (e: Exception) { Log.w("ihn", "request $req", e); complete(req, FAILED, (e.message ?: "").toByteArray()) } }
    }

    override fun request(req: Int, op: Int, args: ByteArray) {
        val r = Reader(args)
        try { dispatch(req, op, r) } catch (e: Exception) { Log.e("ihn", "request $op", e); complete(req, FAILED, (e.message ?: "").toByteArray()) }
    }

    private fun dispatch(req: Int, op: Int, r: Reader) {
        when (op) {
            1 -> http.start(req, r)
            2 -> { val url = r.str(); onWindow(req) { it.openUrl(url); null } }
            3 -> { val url = r.str(); onWindow(req) { it.oauth(url); null } }
            4 -> {
                val path = r.str(); val name = r.str(); val mime = r.str(); val title = r.str()
                val w = window ?: return complete(req, UNAVAILABLE)
                background(req) { val uri = PdfDownload.share(app, File(path), name); app.mainExecutor2().execute { w.share(uri, mime, title) }; null }
            }
            5 -> {
                val types = Files.accept(r.str()); val multiple = r.u8() != 0; val dir = r.str()
                val w = window ?: return complete(req, UNAVAILABLE)
                app.mainExecutor2().execute {
                    try { w.pick(types, multiple) { uris -> if (uris.isNullOrEmpty()) complete(req, CANCELLED) else background(req) { Files.import(app, uris, dir) } } }
                    catch (e: Exception) { complete(req, UNAVAILABLE, (e.message ?: "").toByteArray()) }
                }
            }
            6 -> {
                val path = r.str(); val name = r.str()
                io.execute {
                    try {
                        val uri = PdfDownload.save(app, File(path), name)
                        app.mainExecutor2().execute { toast("PDF guardado en Descargas", true); window?.pdfSaved(uri, PdfDownload.name(name)) }
                        complete(req, 0, Writer().str("PDF saved. Choose an app to open or share it").build())
                    } catch (e: Exception) {
                        app.mainExecutor2().execute { toast("No se pudo guardar el PDF", true) }
                        complete(req, FAILED, (e.message ?: "PDF export failed").toByteArray())
                    }
                }
            }
            7 -> { val text = r.str(); app.mainExecutor2().execute { try { clipboard().setPrimaryClip(ClipData.newPlainText("", text)); complete(req, 0) } catch (e: RuntimeException) { complete(req, FAILED) } } }
            8 -> { val images = r.u8() != 0; val dir = r.str(); app.mainExecutor2().execute { val clip = try { clipboard().primaryClip } catch (_: RuntimeException) { null }; background(req) { content(clip, images, dir) } } }
            9 -> background(req, PdfPages.thread) { pages.render(r) }
            10 -> { val path = r.str(); background(req) { ImageData(File(path), null).info?.let { Writer().i32(it.width).i32(it.height).build() } ?: error("Not an image") } }
            11 -> { val open = r.u8() == 1; val w = window ?: return complete(req, UNAVAILABLE); app.mainExecutor2().execute { complete(req, if (w.updater(open)) 0 else UNAVAILABLE) } }
            12 -> { val text = r.str(); val long = r.u8() != 0; app.mainExecutor2().execute { toast(text, long); complete(req, 0) } }
            13 -> { val on = r.u8() != 0; onWindow(req) { it.fullscreen(on); null } }
            14 -> {
                val action = r.u8(); val json = r.str()
                if (action == 2) syncDone(json) else com.local.inhousenotes.sync.BackgroundSync.let { if (action == 0) it.schedule(app) else it.cancel(app) }
                complete(req, 0)
            }
            15 -> {
                val action = r.u8(); val key = r.str(); val value = r.str()
                background(req, one) { when (action) { 0 -> Writer().raw(secrets.get(key).toByteArray()).build(); 1 -> { secrets.set(key, value); null }; else -> { secrets.delete(key); null } } }
            }
            16 -> { val path = r.str(); PdfPages.thread.execute { pages.close(path) } }
            17 -> { val batch = r.bytes(); Raster.pool.execute { encode(req, batch) } }
            18 -> { val which = r.i32(); http.cancel(which) }
            19 -> { val recreate = r.u8() == 1; val url = if (r.left >= 4) r.str() else ""; window?.let { w -> app.mainExecutor2().execute { w.exit(recreate, url) } } }
            20 -> {
                repeat(4) { r.f32() } // the box: the list opens as a dialog, as in Chrome for Android
                val selected = r.i32(); val options = List(r.i32()) { r.str() to (r.u8() != 0) }
                val w = window ?: return complete(req, UNAVAILABLE)
                app.mainExecutor2().execute { w.select(options, selected) { i -> if (i == null) complete(req, CANCELLED) else complete(req, 0, Writer().i32(i).build()) } }
            }
            21 -> {
                val id = r.i32(); val language = r.str()
                val tell = { what: Int, text: String -> message(Chan.SPEECH, Writer().i32(id).u8(what).raw(text.toByteArray()).build()) }
                val w = window ?: return tell(2, "unsupported")
                app.mainExecutor2().execute { try { w.listen(language, tell) } catch (e: Exception) { Log.w("ihn", "listen", e); tell(2, "unsupported") } }
            }
            22 -> window?.let { w -> app.mainExecutor2().execute { w.hush() } }
            else -> complete(req, UNAVAILABLE)
        }
    }

    private fun toast(text: String, long: Boolean) = Toast.makeText(app, text, if (long) Toast.LENGTH_LONG else Toast.LENGTH_SHORT).show()
    private fun clipboard() = app.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    /** Text and files of a clip: `str text, u32 n, n × file`. */
    private fun content(clip: ClipData?, imagesOnly: Boolean, dir: String): ByteArray {
        val text = StringBuilder()
        val files = ArrayList<Uri>()
        for (i in 0 until (clip?.itemCount ?: 0)) {
            val item = clip!!.getItemAt(i)
            val uri = item.uri
            if (uri != null) { if (!imagesOnly || (app.contentResolver.getType(uri) ?: Files.mime(uri.toString())).startsWith("image/")) files += uri }
            else if (!imagesOnly) item.coerceToText(app)?.let(text::append)
        }
        val w = Writer()
        var n = 0
        for (u in files) try { Files.copy(app, u, File(dir), w); n++ } catch (e: Exception) { Log.w("ihn", "clip item", e) }
        return Writer().str(text.toString()).i32(n).raw(w.build()).build()
    }
    /** Files dropped on or pasted into the window: message `0x81`. */
    fun files(clip: ClipData, x: Float, y: Float, dropped: Boolean, release: () -> Unit = {}) = io.execute {
        try { message(Chan.FILES, Writer().f32(x).f32(y).u8(if (dropped) 1 else 0).raw(content(clip, false, File(app.cacheDir, "ihn/in").path)).build()) } finally { app.mainExecutor2().execute(release) }
    }

    /** Request op 17: a drawing of its own, unrelated to the surfaces on screen. */
    private fun encode(req: Int, batch: ByteArray) {
        var out: ByteArray? = null
        val engine = CanvasEngine(fonts, loader, sync = true, TilePool(0), { _, status, data -> out = data.takeIf { status == 0 } })
        try { engine.batch(batch) } catch (e: Exception) { Log.w("ihn", "encode", e) }
        engine.close()
        complete(req, if (out != null) 0 else FAILED, out)
    }

    companion object {
        const val UNAVAILABLE = -1; const val FAILED = -2; const val CANCELLED = -3
        private fun pool(n: Int, name: String) = ThreadPoolExecutor(n, n, 10, TimeUnit.SECONDS, LinkedBlockingQueue()) { Thread(it, name) }.apply { allowCoreThreadTimeOut(true) }
        val io = pool(4, "ihn-io")
        /** In order: a delete must not overtake the write before it. */
        private val one = pool(1, "ihn-secrets")
    }
}

/** `Context.mainExecutor` exists since API 28. */
internal fun Context.mainExecutor2(): java.util.concurrent.Executor = androidx.core.content.ContextCompat.getMainExecutor(this)
