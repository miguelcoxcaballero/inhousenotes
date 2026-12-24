package com.local.inhousenotes.core

import java.nio.ByteBuffer

/** JNI surface of `libihn.so` (native/crates/ihn-jni). Signatures are the contract of docs/native/CONTRACTS.md §3. */
object NativeCore {
    /** False when the library is not in this APK (a build without Rust). */
    val available: Boolean = try {
        System.loadLibrary("ihn")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    /** Opens the store and brings old data over; may take seconds, not on the UI thread. null, or the reason why it failed. */
    external fun prepare(filesDir: String, cacheDir: String): String?
    external fun create(config: ByteArray, filesDir: String, cacheDir: String, platform: Platform): Long
    external fun destroy(core: Long)
    external fun frame(core: Long, timeMs: Double): Int
    external fun stream(core: Long): ByteBuffer?
    external fun pointer(core: Long, buf: ByteBuffer, len: Int): Int
    external fun key(core: Long, down: Boolean, key: String, code: String, meta: Int): Int
    external fun textEdit(core: Long, key: Int, value: String, selStart: Int, selEnd: Int, action: Int): Int
    external fun wheel(core: Long, x: Float, y: Float, dx: Float, dy: Float, meta: Int): Int
    external fun lifecycle(core: Long, code: Int, a: Double, b: Double, c: Double, s: String)
    external fun viewport(core: Long, w: Float, h: Float, dpr: Float, top: Float, right: Float, bottom: Float, left: Float)
    external fun media(core: Long, dark: Boolean, reducedMotion: Boolean, hover: Boolean, finePointer: Boolean)
    external fun complete(core: Long, req: Int, status: Int, obj: Int, data: ByteArray?)
    external fun message(core: Long, chan: Int, data: ByteArray)
    external fun imageLoaded(core: Long, image: Int, w: Int, h: Int)
    external fun back(core: Long): Boolean
    external fun test(core: Long, name: String, args: String): String
}
