package com.local.inhousenotes.core

import android.content.Context
import android.os.Build
import com.local.inhousenotes.BuildConfig
import java.io.File
import java.util.Locale
import java.util.TimeZone

/** The argument of `create` (docs/native/CONTRACTS.md §3.3). */
class Config(
    val flags: Int, val w: Float, val h: Float, val dpr: Float, val safe: FloatArray, val touchPoints: Int,
    val media: Int, val url: String,
) {
    fun encode(context: Context): ByteArray {
        val locale = Locale.getDefault()
        val mobile = if (context.resources.configuration.smallestScreenWidthDp < 600) " Mobile" else ""
        return Writer()
            .str("Mozilla/5.0 (Linux; Android ${Build.VERSION.RELEASE}; ${Build.MODEL})$mobile InhouseNotesApp/${BuildConfig.VERSION_NAME}")
            .str(locale.toLanguageTag()).str("Android").str(TimeZone.getDefault().id).str(locale.country)
            .i32(flags).f32(w).f32(h).f32(dpr).also { o -> safe.forEach(o::f32) }
            .i32(touchPoints).u8(media).str(url).str(legacy(context)).str(BuildConfig.APP_VERSION).i32(BuildConfig.VERSION_CODE).build()
    }

    companion object {
        const val APP = 1; const val HEADLESS = 2; const val E2E = 4; const val ONLINE = 16; const val HIDDEN = 64
        fun media(dark: Boolean, still: Boolean, hover: Boolean, fine: Boolean) = (if (dark) 1 else 0) or (if (still) 2 else 0) or (if (hover) 4 else 0) or (if (fine) 8 else 0)
        /** The profile of the 5.x app, if there ever was one. */
        fun legacy(context: Context): String = File(context.applicationInfo.dataDir, "app_webview").takeIf { it.isDirectory }?.path ?: ""
    }
}

/** Starts an engine; the demo scene stands in when the APK was built without Rust (debug builds only). */
object Cores {
    /** Any thread but the UI's, before [create]. null, or what to tell the user. */
    fun prepare(context: Context): String? {
        if (!NativeCore.available) return null
        return try { NativeCore.prepare(context.filesDir.apply { mkdirs() }.path, context.cacheDir.apply { mkdirs() }.path) }
        catch (_: UnsatisfiedLinkError) { null } // `create` opens the store itself then
    }

    fun create(context: Context, config: Config, platform: Platform): Core? {
        if (NativeCore.available) {
            val files = context.filesDir.apply { mkdirs() }; val cache = context.cacheDir.apply { mkdirs() }
            return RustCore.create(config.encode(context), files.path, cache.path, platform)
        }
        return try {
            Class.forName("com.local.inhousenotes.demo.DemoCore").getConstructor(Config::class.java, Platform::class.java).newInstance(config, platform) as Core
        } catch (_: ClassNotFoundException) { null }
    }
}
