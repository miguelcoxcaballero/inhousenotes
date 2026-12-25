package com.local.inhousenotes.core

import java.nio.ByteBuffer

/** One engine. The app talks to this interface, so tests can replay recorded streams without the native library. */
interface Core {
    fun frame(timeMs: Double): Int
    fun stream(): ByteBuffer?
    fun pointer(buf: ByteBuffer, len: Int): Int
    fun key(down: Boolean, key: String, code: String, meta: Int): Int
    fun textEdit(key: Int, value: String, selStart: Int, selEnd: Int, action: Int): Int
    fun wheel(x: Float, y: Float, dx: Float, dy: Float, meta: Int): Int
    fun lifecycle(code: Int, a: Double = 0.0, b: Double = 0.0, c: Double = 0.0, s: String = "")
    fun viewport(w: Float, h: Float, dpr: Float, top: Float, right: Float, bottom: Float, left: Float)
    fun media(dark: Boolean, reducedMotion: Boolean, hover: Boolean, finePointer: Boolean)
    fun complete(req: Int, status: Int, data: ByteArray? = null)
    fun message(chan: Int, data: ByteArray)
    fun imageLoaded(image: Int, w: Int, h: Int)
    fun back(): Boolean
    fun test(name: String, args: String): String
    fun destroy()

    companion object {
        /** Result bits of [frame] and the input calls. */
        const val WANTS_FRAME = 1
        const val HAS_STREAM = 2
        const val CONSUMED = 4
        /** `frame` time that only delivers what is queued. */
        const val PUMP = -1.0
    }
}

/** `abi::life` codes and the native ones of CONTRACTS §3.3. */
object Life {
    const val VISIBILITY = 1
    const val PAGEHIDE = 2
    const val ONLINE = 4
    const val OFFLINE = 5
    const val FULLSCREEN = 7
    const val BLUR = 9
    const val FOCUS = 10
    const val RESUME = 13
    const val DEEP_LINK = 64
    const val FLUSH = 65
}

object Chan {
    const val OAUTH = 1
    const val SPEECH = 7
    const val HTTP_HEADERS = 0x80
    const val FILES = 0x81
    const val MEMORY = 0x82
    const val HTTP_PART = 0x83
}

/** The real engine. `complete`, `message` and `imageLoaded` may arrive on any thread, also after [destroy]. */
class RustCore private constructor(private val core: Long) : Core {
    override fun frame(timeMs: Double) = NativeCore.frame(core, timeMs)
    override fun stream() = NativeCore.stream(core)
    override fun pointer(buf: ByteBuffer, len: Int) = NativeCore.pointer(core, buf, len)
    override fun key(down: Boolean, key: String, code: String, meta: Int) = NativeCore.key(core, down, key, code, meta)
    override fun textEdit(key: Int, value: String, selStart: Int, selEnd: Int, action: Int) = NativeCore.textEdit(core, key, value, selStart, selEnd, action)
    override fun wheel(x: Float, y: Float, dx: Float, dy: Float, meta: Int) = NativeCore.wheel(core, x, y, dx, dy, meta)
    override fun lifecycle(code: Int, a: Double, b: Double, c: Double, s: String) = NativeCore.lifecycle(core, code, a, b, c, s)
    override fun viewport(w: Float, h: Float, dpr: Float, top: Float, right: Float, bottom: Float, left: Float) =
        NativeCore.viewport(core, w, h, dpr, top, right, bottom, left)
    override fun media(dark: Boolean, reducedMotion: Boolean, hover: Boolean, finePointer: Boolean) =
        NativeCore.media(core, dark, reducedMotion, hover, finePointer)
    override fun complete(req: Int, status: Int, data: ByteArray?) = NativeCore.complete(core, req, status, 0, data)
    override fun message(chan: Int, data: ByteArray) = NativeCore.message(core, chan, data)
    override fun imageLoaded(image: Int, w: Int, h: Int) = NativeCore.imageLoaded(core, image, w, h)
    override fun back() = NativeCore.back(core)
    override fun test(name: String, args: String) = NativeCore.test(core, name, args)
    override fun destroy() = NativeCore.destroy(core)

    companion object {
        fun create(config: ByteArray, filesDir: String, cacheDir: String, platform: Platform): RustCore? =
            NativeCore.create(config, filesDir, cacheDir, platform).takeIf { it != 0L }?.let(::RustCore)
    }
}
