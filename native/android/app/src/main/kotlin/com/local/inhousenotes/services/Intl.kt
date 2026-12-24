package com.local.inhousenotes.services

import android.icu.text.Collator
import android.icu.text.DateFormat
import android.icu.text.NumberFormat
import android.icu.util.TimeZone
import android.icu.util.ULocale
import com.local.inhousenotes.render.Fonts
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import java.util.Date
import java.util.concurrent.ConcurrentHashMap

/** `Platform.intl`: the parts of `Intl` the app uses, on ICU, which is also what Chrome uses. */
object Intl {
    fun run(op: Int, input: String): String {
        val f = input.split('\u0000')
        fun at(i: Int) = f.getOrElse(i) { "" }
        return when (op) {
            0 -> date(at(0).toDoubleOrNull() ?: return "Invalid Date", at(1), locale(at(2)), options(at(3)))
            1 -> Integer.signum(collator(at(2), at(3)).compare(at(0), at(1))).toString()
            2 -> input.lowercase(java.util.Locale.getDefault())
            3 -> input.uppercase(java.util.Locale.getDefault())
            4 -> number(at(0).toDoubleOrNull() ?: return "NaN", locale(at(1)), options(at(2)))
            // The fonts of this device, for the layout: family, weight, italic (and a text, which may hold anything).
            64 -> { val g = input.split('\u0000', limit = 4); Fonts.advances(g[0].toInt(), g[1].toInt(), g[2] == "1", g[3]).joinToString(" ") }
            65 -> Fonts.metrics(at(0).toInt(), at(1).toInt(), at(2) == "1").joinToString(" ")
            else -> ""
        }
    }

    private fun locale(json: String): ULocale = when (val v = if (json.isBlank()) null else JSONTokener(json).nextValue()) {
        is String -> ULocale.forLanguageTag(v)
        is JSONArray -> if (v.length() > 0) ULocale.forLanguageTag(v.getString(0)) else ULocale.getDefault()
        else -> ULocale.getDefault()
    }
    private fun options(json: String) = if (json.isBlank()) JSONObject() else JSONTokener(json).nextValue() as? JSONObject ?: JSONObject()

    private fun skeleton(kind: String, o: JSONObject): String {
        fun pick(name: String, numeric: String, two: String, short: String = numeric, long: String = numeric) = when (o.optString(name)) {
            "numeric" -> numeric; "2-digit" -> two; "short" -> short; "long" -> long; "narrow" -> long + "M".repeat(if (name == "month") 1 else 0); else -> ""
        }
        val hour = when {
            !o.has("hour") -> ""
            o.optString("hourCycle") == "h23" || (o.has("hour12") && !o.optBoolean("hour12")) -> if (o.optString("hour") == "2-digit") "HH" else "H"
            o.has("hour12") -> if (o.optString("hour") == "2-digit") "hh" else "h"
            else -> if (o.optString("hour") == "2-digit") "jj" else "j"
        }
        val day = pick("weekday", "EEE", "EEE", "EEE", "EEEE") + pick("year", "y", "yy") + pick("month", "M", "MM", "MMM", "MMMM") + pick("day", "d", "dd")
        val time = hour + pick("minute", "m", "mm") + pick("second", "s", "ss") + pick("timeZoneName", "z", "z", "z", "zzzz")
        val dates = kind != "time"; val times = kind != "date"
        if (day.isEmpty() && time.isEmpty()) return (if (dates) "yMd" else "") + (if (times) "jms" else "")
        // `toLocaleDateString` with only time fields still shows the date, and the other way round.
        return (if (day.isEmpty() && kind == "date") "yMd" else day) + if (time.isEmpty() && kind == "time") "jms" else time
    }

    private fun date(ms: Double, kind: String, locale: ULocale, o: JSONObject): String {
        val zone = o.optString("timeZone").takeIf { it.isNotEmpty() }?.let(TimeZone::getTimeZone) ?: TimeZone.getDefault()
        // Chrome writes Canadian dates as ISO; older ICU data in Android does not, and the app parses them.
        if (kind == "date" && o.length() == 0 && locale.toLanguageTag() == "en-CA") return android.icu.text.SimpleDateFormat("yyyy-MM-dd", ULocale.US).apply { timeZone = zone }.format(Date(ms.toLong()))
        val styles = mapOf("full" to DateFormat.FULL, "long" to DateFormat.LONG, "medium" to DateFormat.MEDIUM, "short" to DateFormat.SHORT)
        val ds = styles[o.optString("dateStyle")]; val ts = styles[o.optString("timeStyle")]
        val format = when {
            ds != null && ts != null -> DateFormat.getDateTimeInstance(ds, ts, locale)
            ds != null -> DateFormat.getDateInstance(ds, locale)
            ts != null -> DateFormat.getTimeInstance(ts, locale)
            else -> DateFormat.getInstanceForSkeleton(skeleton(kind, o), locale)
        }
        format.timeZone = zone
        return format.format(Date(ms.toLong()))
    }

    private val collators = ConcurrentHashMap<String, Collator>()
    private fun collator(locales: String, options: String): Collator = collators.getOrPut("$locales\u0000$options\u0000${ULocale.getDefault()}") {
        val o = options(options)
        (Collator.getInstance(locale(locales)) as android.icu.text.RuleBasedCollator).cloneAsThawed().apply {
            numericCollation = o.optBoolean("numeric")
            strength = when (o.optString("sensitivity")) { "base", "case" -> Collator.PRIMARY; "accent" -> Collator.SECONDARY; else -> Collator.TERTIARY }
            if (o.optString("sensitivity") == "case") isCaseLevel = true
        }.freeze()
    }

    private fun number(v: Double, locale: ULocale, o: JSONObject): String {
        val f = when (o.optString("style")) {
            "percent" -> NumberFormat.getPercentInstance(locale)
            else -> NumberFormat.getInstance(locale)
        }
        val min = o.optInt("minimumFractionDigits", 0)
        f.minimumFractionDigits = min
        f.maximumFractionDigits = o.optInt("maximumFractionDigits", maxOf(min, if (o.optString("style") == "percent") 0 else 3))
        if (o.has("useGrouping")) f.isGroupingUsed = o.optBoolean("useGrouping", true)
        f.roundingMode = android.icu.math.BigDecimal.ROUND_HALF_UP
        return f.format(v)
    }
}
