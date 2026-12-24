package com.local.inhousenotes.core

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Little-endian reader of the ABI's payloads (`str`/`bytes` = u32 length + data). */
class Reader(private val b: ByteBuffer) {
    constructor(bytes: ByteArray, from: Int = 0, to: Int = bytes.size) : this(ByteBuffer.wrap(bytes, from, to - from))

    init { b.order(ByteOrder.LITTLE_ENDIAN) }

    var pos: Int
        get() = b.position()
        set(v) { b.position(v) }
    val left: Int get() = b.remaining()
    fun u8(): Int = b.get().toInt() and 0xff
    fun u16(): Int = b.short.toInt() and 0xffff
    fun i32(): Int = b.int
    fun f32(): Float = b.float
    fun f64(): Double = b.double
    fun bytes(n: Int = b.int): ByteArray {
        require(n in 0..b.remaining()) { "Bad length $n of ${b.remaining()}" }
        return ByteArray(n).also { b.get(it) }
    }
    fun str(): String = String(bytes(), Charsets.UTF_8)
}

/** Little-endian writer; the counterpart of [Reader]. */
class Writer {
    private val out = ByteArrayOutputStream()
    private val tmp = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN)
    fun u8(v: Int) = apply { out.write(v) }
    fun u16(v: Int) = apply { out.write(v); out.write(v shr 8) }
    fun i32(v: Int) = apply { tmp.putInt(0, v); out.write(tmp.array(), 0, 4) }
    fun f32(v: Float) = apply { tmp.putFloat(0, v); out.write(tmp.array(), 0, 4) }
    fun f64(v: Double) = apply { tmp.putDouble(0, v); out.write(tmp.array(), 0, 8) }
    fun raw(v: ByteArray) = apply { out.write(v, 0, v.size) }
    fun bytes(v: ByteArray) = apply { i32(v.size); raw(v) }
    fun str(v: String) = bytes(v.toByteArray(Charsets.UTF_8))
    fun build(): ByteArray = out.toByteArray()
}
