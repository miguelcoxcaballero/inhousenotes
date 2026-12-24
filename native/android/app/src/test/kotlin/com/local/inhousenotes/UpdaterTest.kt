package com.local.inhousenotes

import android.app.Activity
import android.content.Intent
import android.os.Looper
import android.util.Base64
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import com.inhouse.services.updater.InstallState
import com.inhouse.services.updater.PhotosUpdateInstaller
import com.inhouse.services.updater.UpdateState
import com.local.inhousenotes.update.Catalog
import com.local.inhousenotes.update.UpdateSheet
import com.local.inhousenotes.update.Updater
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.File

/** The rules of vendor/inhouse-services-updater/web/updater.js, through the real sheet. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], qualifiers = "w411dp-h891dp-xxhdpi")
class UpdaterTest {
    private lateinit var a: Activity
    private lateinit var sheet: UpdateSheet
    private lateinit var u: Updater
    private var time = System.currentTimeMillis()
    private var code = 30L
    private var version = "1.0.29"
    private val asked = ArrayList<String>()
    private var answer: (String) -> String = { error("offline") }
    private var installs = ArrayList<String>()
    private var installer: PhotosUpdateInstaller.Result? = null
    private var listener: PhotosUpdateInstaller.Listener? = null

    private fun release(v: String, c: Int, log: String = "Change $c") = JSONObject().put("version", v).put("versionCode", c).put("apkUrl", "https://github.com/${Catalog.REPOSITORY}/releases/download/android-v$v/inhouse-notes-release-v$v.apk")
        .put("apkSha256", "ab".repeat(32)).put("apkSizeBytes", 6593065).put("changelog", log).put("releasedAt", "2026-12-20T10:00:00+00:00")
    private fun catalog(ch: String, vararg r: JSONObject) = JSONObject().put("schemaVersion", 1).put("channel", ch).put("latest", r.firstOrNull() ?: JSONObject.NULL).put("releases", JSONArray(r.toList())).toString()

    @Before fun open() {
        a = Robolectric.buildActivity(Activity::class.java).setup().get()
        fresh()
    }
    private fun fresh() {
        sheet = UpdateSheet(a, a.findViewById(android.R.id.content))
        u = Updater(a, sheet, Runnable::run, { version }, { code }, { time }, { asked += it; answer(it) }, { r, l, d -> installs += r.url; listener = l; installer = d })
        sheet.updater = u
    }
    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(700))
    private fun all(v: View = a.window.decorView): List<View> = listOf(v) + ((v as? ViewGroup)?.let { g -> (0 until g.childCount).flatMap { all(g.getChildAt(it)) } } ?: emptyList())
    private fun find(t: String) = all().filterIsInstance<TextView>().firstOrNull { it.isShown && it.text.toString() == t }
    private fun has(t: String) = assertNotNull("no “$t” in ${all().filterIsInstance<TextView>().filter { it.isShown }.map { it.text.toString() }}", find(t))
    private fun tap(t: String) { var v: View? = find(t) ?: error("no “$t”"); while (v != null && !v.hasOnClickListeners()) v = v.parent as? View; assertTrue(v!!.performClick()); idle() }
    private fun shot(name: String) { idle(); val v = a.window.decorView; Stage.save(name, Stage.hardware(v.width, v.height) { v.draw(it) }) }
    private fun channel() = JSONObject(UpdateState.read(a)).getString("channel")

    @Test fun catalogRules() {
        val real = Catalog.parse(File(System.getProperty("ihn.repo"), "updates/A.json").readText(), "A")
        assertTrue(real.latest!!.code >= 30)
        assertEquals("https://github.com/${Catalog.REPOSITORY}/releases/tag/android-v${real.latest!!.version}", Catalog.page(real.latest!!.url))
        Catalog.parse(File(System.getProperty("ihn.repo"), "updates/B.json").readText(), "B")
        fun bad(why: String, json: String, ch: String = "B") = try { Catalog.parse(json, ch); fail(why) } catch (_: Exception) {}
        bad("other channel", catalog("A", release("1.1.0", 31)))
        bad("other host", catalog("B", release("1.1.0", 31).put("apkUrl", "https://evil.com/${Catalog.REPOSITORY}/releases/download/x/a.apk")))
        bad("other repository", catalog("B", release("1.1.0", 31).put("apkUrl", "https://github.com/x/y/releases/download/x/a.apk")))
        bad("path climbs", catalog("B", release("1.1.0", 31).put("apkUrl", "https://github.com/${Catalog.REPOSITORY}/releases/download/../../../../x/a.apk")))
        bad("credentials", catalog("B", release("1.1.0", 31).put("apkUrl", "https://u@github.com/${Catalog.REPOSITORY}/releases/download/x/a.apk")))
        bad("long changelog", catalog("B", release("1.1.0", 31, "x".repeat(121))))
        bad("no changelog", catalog("B", release("1.1.0", 31, " ")))
        bad("checksum", catalog("B", release("1.1.0", 31).put("apkSha256", "zz")))
        bad("duplicates", catalog("B", release("1.1.0", 31), release("1.0.9", 31)))
        bad("latest is not the highest", catalog("B", release("1.0.30", 31), release("1.1.0", 32)))
        assertTrue(Catalog.newer(Catalog.parse(catalog("B", release("1.1.0", 31)), "B").latest, "1.0.29", 30))
        assertFalse("never a downgrade", Catalog.newer(Catalog.parse(catalog("B", release("1.0.1", 99)), "B").latest, "1.0.29", 30))
        assertEquals("6.3 MB", Catalog.size(6593065))
    }

    @Test fun offerLaterAndManual() {
        assertEquals("B", channel())
        answer = { catalog("B", release("1.1.0", 33, "Native app."), release("1.0.31", 32), release("1.0.30", 31), release("1.0.29", 30)) }
        u.resume(); idle()
        assertTrue(asked[0], asked[0].startsWith("https://raw.githubusercontent.com/${Catalog.REPOSITORY}/main/updates/B.json?check="))
        has("Update available"); has("1.0.29 → 1.1.0 · 6.3 MB"); has("Native app."); assertNull(find("Released"))
        shot("updater-offer")
        tap("Details"); has("Also in this update"); has("Change 32"); has("Released"); has("Version B ")
        shot("updater-details")
        tap("Later")
        assertFalse(u.showing)
        u.pause(); val n = asked.size
        time += Updater.TWO_WEEKS - 1000; u.resume(); idle()
        assertEquals("quiet for 14 days", n, asked.size)
        u.open(); idle(); has("Update available"); assertTrue(u.dismiss()); idle()
        time += Updater.TWO_WEEKS + 1; u.pause(); u.resume(); idle(); has("Update available")
    }

    @Test fun rawCopyIsOldThenTheApi() {
        answer = { if ("api.github" in it) JSONObject().put("content", Base64.encodeToString(catalog("B", release("1.1.0", 31)).toByteArray(), Base64.DEFAULT)).toString() else catalog("B", release("1.0.29", 30)) }
        u.resume(); idle(); has("Update available")
    }

    @Test fun manualResults() {
        u.open(); idle(); has("Could not check for updates."); shot("updater-settings")
        answer = { if ("api" in it) error("") else catalog("B") }; tap("Check for updates"); has("No releases on version B.")
        answer = { if ("api" in it) error("") else catalog("B", release("1.0.29", 30)) }; tap("Check for updates"); has("You’re up to date.")
        answer = { if ("api" in it) error("") else catalog("B", release("1.0.28", 29)) }; tap("Check for updates"); has("Your version is newer than version B.")
    }

    @Test fun developmentNeedsTheWholeSlide() {
        answer = { if ("/A.json" in it) catalog("A", release("1.1.0", 31)) else catalog("B") }
        u.open(); idle(); asked.clear()
        tap("Version A"); has("Switch to version A?"); has("Version A gets untested development updates. Expect bugs, crashes or data loss.")
        shot("updater-warning")
        assertEquals("nothing is asked or saved yet", 0 to "B", asked.size to channel())
        tap("Cancel"); has("Updates"); assertEquals("B", channel())
        tap("Version A"); tap("I understand")
        val s = all().first { it is UpdateSheet.Slide } as UpdateSheet.Slide
        shot("updater-slide")
        val d = a.resources.displayMetrics.density
        fun touch(action: Int, x: Float) { val e = MotionEvent.obtain(0, 0, action, x, 20 * d, 0); s.dispatchTouchEvent(e); idle() }
        touch(MotionEvent.ACTION_DOWN, s.width - 20 * d); touch(MotionEvent.ACTION_UP, s.width - 20 * d)
        assertEquals("a tap at the end is not a slide", "B", channel())
        touch(MotionEvent.ACTION_DOWN, 28 * d); touch(MotionEvent.ACTION_MOVE, s.width * .7f); touch(MotionEvent.ACTION_UP, s.width * .7f)
        assertEquals("not far enough", "B" to 0f, channel() to s.value)
        touch(MotionEvent.ACTION_DOWN, 28 * d); touch(MotionEvent.ACTION_MOVE, s.width.toFloat()); touch(MotionEvent.ACTION_CANCEL, s.width.toFloat())
        assertEquals("a cancelled gesture", "B", channel())
        touch(MotionEvent.ACTION_DOWN, 28 * d); touch(MotionEvent.ACTION_MOVE, s.width.toFloat()); touch(MotionEvent.ACTION_UP, s.width.toFloat())
        assertEquals("A", channel()); assertEquals(1, JSONObject(UpdateState.read(a)).getInt("developmentConsent"))
        has("Update available")
        tap("Details"); tap("Change"); tap("Version B")
        assertEquals("choosing B clears the consent", "B" to 0, channel() to JSONObject(UpdateState.read(a)).getInt("developmentConsent"))
    }

    @Test fun installation() {
        answer = { catalog("B", release("1.1.0", 31)) }
        u.resume(); idle(); tap("Update")
        assertEquals("https://github.com/${Catalog.REPOSITORY}/releases/download/android-v1.1.0/inhouse-notes-release-v1.1.0.apk", installs.single())
        listener!!.progress(3296532, 6593065); idle(); has("Downloading… 50%"); has("3.1 MB of 6.3 MB")
        shot("updater-progress")
        assertTrue("no way out during a download", u.dismiss()); assertTrue(u.showing)
        listener!!.stage("verifying"); idle(); has("Verifying…")
        installer!!.success("permission_required"); idle(); has("Allow installs from this app, then tap Continue."); tap("Continue")
        assertEquals(2, installs.size)
        installer!!.error("update_failed", "Broken", null); idle(); has("Broken"); tap("Try again")
        installer!!.success("ready"); idle(); has("Open installer"); has("Confirm the installation in Android. If the app closes, open it again."); has("Download APK")
        // The app comes back with the old version, then with the new one.
        fresh(); u.resume(); idle(); has("Update not confirmed"); tap("Done")
        fresh(); u.resume(); idle(); assertNull("said once", find("Update not confirmed"))
        code = 31; version = "1.1.0"; fresh(); u.resume(); idle(); has("Update installed"); has("Inhouse Notes 1.1.0")
        shot("updater-installed")
        fresh(); u.resume(); idle(); assertFalse(u.showing)
    }

    @Test fun installStateOfTheVendor() {
        InstallState.begin(a, "x", 99, "9.9.9"); InstallState.finish(a, "x", "cancelled", "Installation cancelled. You can try again.")
        u.resume(); idle(); has("Update not installed"); has("Installation cancelled. You can try again.")
        tap("Done"); fresh(); u.resume(); idle(); assertFalse(u.showing)
    }

    @Test @Config(sdk = [36], qualifiers = "w1200dp-h800dp-night-xhdpi") fun tablet() {
        answer = { catalog("B", release("1.1.0", 31, "Native app.")) }
        u.resume(); idle(); has("Update available"); shot("updater-tablet-dark")
    }

    /** The states of the web captures (test-results/ihn-ui-shots), side by side with them. Chromium draws the text in another font. */
    @Test @Config(sdk = [36], qualifiers = "w360dp-h800dp-xxhdpi") fun likeTheWebOnAPhone() = pairs("phone-360")
    @Test @Config(sdk = [36], qualifiers = "w820dp-h1180dp-xhdpi") fun likeTheWebOnATablet() = pairs("tablet-820")
    @Test @Config(sdk = [36], qualifiers = "w412dp-h915dp-420dpi") fun likeTheWebOnAPhone412() = pairs("phone-412")
    @Test @Config(sdk = [36], qualifiers = "w1280dp-h800dp-land-mdpi") fun likeTheWebOnADesktop() = pairs("desktop-1280")
    private fun pairs(size: String) {
        val r = release("1.0.30", 31, "Inhouse Notes 6.").put("apkSizeBytes", 6815744)
        answer = { catalog(if ("/A.json" in it) "A" else "B", r) }
        fun pair(name: String, file: String = "test-results/ihn-ui-shots/$name.$size.png") {
            idle()
            val v = a.window.decorView
            val got = Stage.hardware(v.width, v.height) { v.draw(it) }
            // The sheet and its scrim alone, for StreamsTest: the page of the same state goes below it.
            if (name.startsWith("updater-offer") || name.startsWith("updater-channels")) {
                val content = a.findViewById<ViewGroup>(android.R.id.content)
                val alone = Stage.hardware(v.width, v.height) { content.draw(it) }
                File(System.getProperty("ihn.repo")!!, "native/android/app/build/parity/sheet-$name.$size.png").apply { parentFile!!.mkdirs() }.outputStream().use { alone.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
            }
            val want = Stage.load(File(System.getProperty("ihn.repo")!!, file)) ?: return
            val both = android.graphics.Bitmap.createBitmap(got.width + want.width + 8, maxOf(got.height, want.height), android.graphics.Bitmap.Config.ARGB_8888)
            android.graphics.Canvas(both).apply { drawBitmap(got, 0f, 0f, null); drawBitmap(want, got.width + 8f, 0f, null) }
            Stage.save("web-$name.$size", both)
            // The card's upper and lower edge, on a column without text.
            fun card(b: android.graphics.Bitmap): Pair<Float, Float> { val d = a.resources.displayMetrics.density; val x = (b.width / 2 - 60 * d).toInt()
                val rows = (0 until b.height).filter { y -> android.graphics.Color.red(b.getPixel(x, y)) >= 238 }; return rows.first() / d to rows.last() / d }
            val g = card(got); val w = card(want)
            // Views have whole pixels: where a dp is 2.625 of them, every line can be half a pixel taller.
            val near = if (a.resources.displayMetrics.density % 1f == 0f) 1f else 3f
            assertTrue("$name.$size: $g, the web $w", Math.abs(g.first - w.first) <= near && Math.abs(g.second - w.second) <= near)
        }
        u.resume(); pair("updater-offer")
        assertTrue(u.dismiss()); idle()
        u.open(); idle(); if (find("Details") != null) { tap("Details"); pair("updater-channels-details") }
        if (find("Change") != null) tap("Change")
        pair("updater-channels-settings")
        tap("Version A"); pair("updater-channels-version-a-warning")
        // From src/test/chrome/updater.mjs.
        fun state(name: String) = pair("updater-$name", "native/android/app/build/chrome/updater/$name.$size.png")
        tap("I understand"); state("slide")
        dock(::state)
    }
    private fun dock(state: (String) -> Unit) {
        assertTrue(u.dismiss()); idle(); fresh(); u.open(); idle(); tap("Update"); state("started")
        listener!!.progress(3407872, 6815744); state("half")
        installer!!.success("permission_required"); state("permission"); tap("Continue")
        installer!!.error("update_failed", "Broken", null); state("error"); tap("Try again")
        installer!!.success("ready"); state("ready")
        code = 31; u.resume(); state("installed")
    }
}
