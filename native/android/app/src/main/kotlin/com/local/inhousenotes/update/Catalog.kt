package com.local.inhousenotes.update

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.time.OffsetDateTime
import java.time.format.DateTimeFormatter
import java.util.Locale

/** The release rules of `vendor/inhouse-services-updater/web/updater.js` 1.2.3. */
class Release(val version: String, val code: Long, val url: String, val sha256: String, val size: Long, val changelog: String, val releasedAt: String)

class Catalog(val channel: String, val latest: Release?, val releases: List<Release>) {
    companion object {
        const val REPOSITORY = "miguelcoxcaballero/inhousenotes"
        private const val DOWNLOADS = "/$REPOSITORY/releases/download/"
        private const val SAFE = 9007199254740991L
        private val VERSION = Regex("\\d+\\.\\d+\\.\\d+")
        private val HASH = Regex("[a-fA-F0-9]{64}")

        fun compare(a: String, b: String): Int {
            fun parts(v: String) = v.split('.').map { it.toLongOrNull() ?: 0L }
            val x = parts(a); val y = parts(b)
            for (i in 0 until maxOf(x.size, y.size)) { val d = (x.getOrElse(i) { 0 }).compareTo(y.getOrElse(i) { 0 }); if (d != 0) return d }
            return 0
        }

        fun newer(r: Release?, installed: String, code: Long): Boolean {
            if (r == null) return false
            val c = compare(r.version, installed)
            return c >= 0 && if (code > 0) r.code > code else c > 0
        }

        fun apkUrl(value: String): String {
            val u = URI(value)
            require(u.scheme == "https" && u.host == "github.com" && u.port == -1 && u.rawUserInfo == null && u.rawPath.startsWith(DOWNLOADS) && u.rawPath.endsWith(".apk") && u.normalize().rawPath == u.rawPath) { "Invalid download." }
            return value
        }

        /** The page of one release: never "latest", never the file itself. */
        fun page(url: String): String {
            val path = URI(apkUrl(url)).rawPath.removePrefix(DOWNLOADS).split('/')
            require(path.size == 2 && path.all { it.isNotEmpty() }) { "Invalid release download." }
            return "https://github.com/$REPOSITORY/releases/tag/${path[0]}"
        }

        private fun integer(o: JSONObject, key: String): Long {
            val n = o.opt(key) as? Number ?: error("Invalid number.")
            require(n.toDouble() == Math.rint(n.toDouble()) && n.toLong() in 1..SAFE) { "Invalid number." }
            return n.toLong()
        }

        private fun release(o: JSONObject): Release {
            val version = o.opt("version") as? String ?: ""
            require(VERSION.matches(version)) { "Invalid version." }
            val sha = o.opt("apkSha256") as? String ?: ""
            require(HASH.matches(sha)) { "Invalid download integrity." }
            val log = o.opt("changelog") as? String ?: ""
            require(log.isNotBlank() && log.length <= 120) { "Keep the changelog short." }
            return Release(version, integer(o, "versionCode"), apkUrl(o.opt("apkUrl") as? String ?: ""), sha, integer(o, "apkSizeBytes"), log, o.optString("releasedAt"))
        }

        fun parse(json: String, channel: String): Catalog {
            val o = JSONObject(json)
            val list = o.opt("releases") as? JSONArray
            require(o.opt("schemaVersion") == 1 && o.opt("channel") == channel && list != null) { "Invalid update catalog." }
            val releases = (0 until list.length()).map { release(list.getJSONObject(it)) }.sortedByDescending { it.code }
            require(releases.map { it.code }.toSet().size == releases.size) { "Duplicate versions." }
            val latest = if (o.isNull("latest")) null else release(o.getJSONObject("latest"))
            if (latest != null) require(releases.isNotEmpty() && latest.code == releases[0].code && latest.sha256 == releases[0].sha256) { "Inconsistent update catalog." }
            else require(releases.isEmpty()) { "Missing latest version." }
            return Catalog(channel, latest, releases)
        }

        fun size(bytes: Long): String = if (bytes >= 1048576) String.format(Locale.ROOT, "%.1f MB", bytes / 1048576.0) else "${maxOf(1L, Math.round(bytes / 1024.0))} KB"

        fun date(iso: String): String? = try {
            if (android.os.Build.VERSION.SDK_INT >= 26) OffsetDateTime.parse(iso).atZoneSameInstant(java.time.ZoneId.systemDefault()).format(DateTimeFormatter.ofPattern("MMM d, yyyy", Locale.ENGLISH))
            else java.text.SimpleDateFormat("MMM d, yyyy", Locale.ENGLISH).format(java.text.SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.ROOT).apply { timeZone = java.util.TimeZone.getTimeZone("UTC") }.parse(iso)!!)
        } catch (_: Exception) { null }
    }
}
