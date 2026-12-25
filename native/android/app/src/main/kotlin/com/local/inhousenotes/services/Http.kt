package com.local.inhousenotes.services

import com.local.inhousenotes.core.Reader
import com.local.inhousenotes.core.Writer
import com.local.inhousenotes.lab.Lab
import okhttp3.Call
import okhttp3.Callback
import okhttp3.ConnectionPool
import okhttp3.Dispatcher
import okhttp3.Headers
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.Response
import okio.BufferedSink
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.net.SocketTimeoutException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/** Request op 1. One client per process, so the background engine reuses the connections of the foreground. */
internal class Http(private val headers: (req: Int) -> Unit, private val part: (req: Int, data: ByteArray) -> Unit, private val done: (req: Int, status: Int, data: ByteArray?) -> Unit) {
    private val calls = ConcurrentHashMap<Int, Call>()

    private sealed interface Part { val length: Long }
    private class Bytes(val bytes: ByteArray) : Part { override val length get() = bytes.size.toLong() }
    private class Slice(val path: String, val offset: Long, override val length: Long) : Part

    /** Sent once: a lost answer to a write must not send the write again. */
    private class Body(private val parts: List<Part>) : RequestBody() {
        override fun contentType() = null
        override fun contentLength() = parts.sumOf { it.length }
        override fun isOneShot() = true
        override fun writeTo(sink: BufferedSink) {
            for (p in parts) when (p) {
                is Bytes -> sink.write(p.bytes)
                is Slice -> RandomAccessFile(p.path, "r").use { f ->
                    f.seek(p.offset)
                    val b = ByteArray(1 shl 16)
                    var left = p.length
                    while (left > 0) {
                        val n = f.read(b, 0, minOf(left, b.size.toLong()).toInt())
                        if (n < 0) throw IOException("${p.path} is shorter than announced")
                        sink.write(b, 0, n)
                        left -= n
                    }
                }
            }
        }
    }

    fun start(req: Int, args: Reader) {
        val method = args.str(); val url = args.str(); val lines = args.str()
        val flags = args.i32(); val idle = args.f64()
        val parts = List(args.i32()) { if (args.u8() == 1) Bytes(args.bytes()) else Slice(args.str(), args.f64().toLong(), args.f64().toLong()) }
        val out = args.str()
        val request = try {
            val h = Headers.Builder()
            for (line in lines.split('\n')) if (line.isNotEmpty()) { val c = line.indexOf(':'); h.addUnsafeNonAscii(line.substring(0, c).trim(), line.substring(c + 1).trim()) }
            if (flags and 1 != 0) h["Cache-Control"] = "no-cache"
            val body = if (parts.isNotEmpty() || method in setOf("POST", "PUT", "PATCH")) Body(parts) else null
            Request.Builder().url(url).headers(h.build()).method(method, body).build()
        } catch (e: IllegalArgumentException) { return done(req, -1, (e.message ?: "Bad request").toByteArray()) }
        val call = client.newCall(request)
        calls[req] = call
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) = finish(req, -1, message(e))
            override fun onResponse(call: Call, response: Response) = response.use { answer(req, it, flags, idle, out) }
        })
    }

    private fun answer(req: Int, r: Response, flags: Int, idle: Double, out: String) {
        headers(req)
        val text = StringBuilder()
        for ((k, v) in r.headers) text.append(k.lowercase()).append(": ").append(v).append('\n')
        val w = Writer().str(text.toString())
        val file = out.takeIf { it.isNotEmpty() }?.let(::File)
        try {
            if (flags and 2 != 0) { calls[req]?.cancel(); return finish(req, r.code, if (file != null) w.f64(0.0).build() else w.build()) }
            val source = r.body!!.source()
            if (idle > 0) source.timeout().timeout(idle.toLong(), TimeUnit.MILLISECONDS)
            if (file == null && flags and 4 != 0 && r.isSuccessful) {
                val b = ByteArray(1 shl 13)
                // `read` gives what is there; it does not wait for a full buffer.
                while (true) { val n = source.read(b); if (n < 0) break; val bytes = b.copyOf(n); w.raw(bytes); if (calls.containsKey(req)) part(req, bytes) }
            } else if (file == null) w.raw(source.readByteArray())
            else {
                var size = 0L
                file.outputStream().use { o ->
                    val b = ByteArray(1 shl 16)
                    while (true) { val n = source.read(b); if (n < 0) break; o.write(b, 0, n); size += n }
                }
                w.f64(size.toDouble())
            }
            finish(req, r.code, w.build())
        } catch (e: OutOfMemoryError) {
            finish(req, -1, "The answer does not fit in memory".toByteArray())
        } catch (e: IOException) {
            file?.delete()
            finish(req, if (e is SocketTimeoutException) IDLE else -1, message(e))
        }
    }
    private fun message(e: Throwable) = (e.message ?: e.javaClass.simpleName).toByteArray()
    private fun finish(req: Int, status: Int, data: ByteArray?) { if (calls.remove(req) != null) done(req, status, data) }

    /** False when `req` is no running HTTP request. */
    fun cancel(req: Int): Boolean { val c = calls.remove(req) ?: return false; c.cancel(); return true }
    fun cancelAll() { for (r in calls.keys.toList()) cancel(r) }

    companion object {
        private const val IDLE = -5
        val client: OkHttpClient by lazy {
            OkHttpClient.Builder()
                .followRedirects(false).followSslRedirects(false)
                .connectTimeout(15, TimeUnit.SECONDS).readTimeout(0, TimeUnit.SECONDS).writeTimeout(60, TimeUnit.SECONDS)
                .pingInterval(0, TimeUnit.SECONDS)
                .connectionPool(ConnectionPool(8, 5, TimeUnit.MINUTES))
                .dispatcher(Dispatcher().apply { maxRequests = 64; maxRequestsPerHost = 12 })
                .let(Lab::client)
                .build()
        }
        /** Small public files (images, update catalogs). */
        fun get(url: String, timeoutMs: Long = 20_000, limit: Long = 64L shl 20, accept: String? = null): ByteArray? = try {
            val call = client.newBuilder().followRedirects(true).followSslRedirects(true).callTimeout(timeoutMs, TimeUnit.MILLISECONDS).build()
                .newCall(Request.Builder().url(url).apply { accept?.let { header("Accept", it) } }.cacheControl(okhttp3.CacheControl.FORCE_NETWORK).build())
            call.execute().use { r -> if (!r.isSuccessful) null else r.body!!.source().let { s -> if (s.request(limit)) null else s.readByteArray() } }
        } catch (_: IOException) { null } catch (_: IllegalArgumentException) { null }
    }
}
