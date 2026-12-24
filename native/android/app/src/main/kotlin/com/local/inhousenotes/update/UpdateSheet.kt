package com.local.inhousenotes.update

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.Bundle
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.view.animation.LinearInterpolator
import android.view.animation.PathInterpolator
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.local.inhousenotes.update.Updater.Install
import com.local.inhousenotes.update.Updater.Screen
import com.local.inhousenotes.update.Updater.Tone

/** The bottom sheet (phones) or dialog (from 720 dp) of `updater.css`, made of plain views. */
@SuppressLint("ViewConstructor")
class UpdateSheet(private val activity: Activity, private val parent: ViewGroup) : Updater.Ui {
    lateinit var updater: Updater
    override var screen: Screen? = null
        private set

    private class Palette(val surface: Int, val high: Int, val highest: Int, val on: Int, val variant: Int, val outline: Int, val primary: Int, val onPrimary: Int, val error: Int, val warn: Int, val ok: Int)
    private val light = Palette(c(0xfafafa), c(0xf0f0f0), c(0xe5e5e5), c(0x1c1c1c), c(0x4a4a4a), c(0xd0d0d0), c(0x242424), c(0xffffff), c(0xb3261e), c(0x8b5000), c(0x1f7a46))
    private val dark = Palette(c(0x1c1c1c), c(0x262626), c(0x333333), c(0xededed), c(0xc7c7c7), c(0x4a4a4a), c(0xededed), c(0x242424), c(0xf2b8b5), c(0xffb95c), c(0x7fd8a2))
    private var p = light
    private val d = activity.resources.displayMetrics.density
    private fun px(v: Float) = Math.round(v * d)
    private fun px(v: Int) = Math.round(v * d)

    private var overlay: Overlay? = null
    private lateinit var card: Card
    private lateinit var body: LinearLayout
    private var status: StatusLine? = null
    private var installButton: TextView? = null
    private var dock: Dock? = null
    private val idle = ArrayList<View>()
    private var recoveryView: View? = null

    private val motion get() = Build.VERSION.SDK_INT < 26 || ValueAnimator.areAnimatorsEnabled()

    // ------------------------------------------------------------------------------------------ shell
    private fun shell(s: Screen, margin: Boolean = true): LinearLayout {
        p = if (activity.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES) dark else light
        val fresh = overlay == null
        if (fresh) {
            val o = Overlay(activity)
            card = Card(activity, o)
            o.addView(card)
            overlay = o
            parent.addView(o, ViewGroup.LayoutParams(-1, -1))
            ViewCompat.requestApplyInsets(o)
            o.enter()
        }
        card.paint()
        body = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        card.content(body)
        if (!fresh && motion) { body.alpha = 0f; body.scaleX = .98f; body.scaleY = .98f; body.animate().alpha(1f).scaleX(1f).scaleY(1f).setStartDelay(50).setDuration(300).setInterpolator(STANDARD).start() }
        idle.clear(); installButton = null; dock = null; recoveryView = null
        status = StatusLine(activity, if (margin) 16 else 0)
        screen = s
        return body
    }

    override fun close() {
        screen = null
        val o = overlay ?: return
        overlay = null
        o.leave()
    }

    private fun text(value: CharSequence, size: Float = 14f, line: Float = 20f, color: Int = p.on, medium: Boolean = false, spacing: Float = .25f) = TextView(activity).apply {
        setTextColor(color); textSize = size
        typeface = if (medium) MEDIUM else Typeface.SANS_SERIF
        letterSpacing = spacing / size
        includeFontPadding = false
        gravity = Gravity.CENTER_VERTICAL or Gravity.START
        val h = Math.round(android.util.TypedValue.applyDimension(android.util.TypedValue.COMPLEX_UNIT_SP, line, resources.displayMetrics))
        // Every text set later gets the line height too.
        setSpannableFactory(object : android.text.Spannable.Factory() {
            override fun newSpannable(source: CharSequence) = android.text.SpannableString(source).apply { setSpan(Line(h), 0, length, android.text.Spanned.SPAN_INCLUSIVE_INCLUSIVE) }
        })
        setText(value, TextView.BufferType.SPANNABLE)
        fontFeatureSettings = "tnum"
    }
    /** Whole pixels can make the measured width a hair too small for the text; it must not break for that. */
    private fun TextView.oneLine() { maxLines = 1; setHorizontallyScrolling(true) }
    /** The line height of CSS, on every line: `setLineHeight` leaves the last one, and so each single line, as it is. */
    private class Line(private val h: Int) : android.text.style.LineHeightSpan {
        override fun chooseHeight(text: CharSequence, start: Int, end: Int, spanstartv: Int, v: Int, fm: Paint.FontMetricsInt) {
            val extra = h - (fm.descent - fm.ascent)
            fm.ascent -= Math.floorDiv(extra, 2); fm.descent = fm.ascent + h
            fm.top = fm.ascent; fm.bottom = fm.descent
        }
    }
    private fun LinearLayout.put(v: View, top: Int = 0, w: Int = -1, h: Int = -2, bottom: Int = 0, side: Int = 0, end: Boolean = false): View {
        addView(v, LinearLayout.LayoutParams(if (w > 0) px(w) else w, if (h > 0) px(h) else h).apply { topMargin = px(top); bottomMargin = px(bottom); leftMargin = px(side); rightMargin = px(side); if (end) gravity = Gravity.END })
        return v
    }
    private fun ripple(color: Int, radius: Float, fill: Int = 0): RippleDrawable {
        fun shape(c: Int) = GradientDrawable().apply { cornerRadius = radius * d; setColor(c) }
        return RippleDrawable(ColorStateList.valueOf(color and 0xffffff or 0x1f000000), if (fill != 0) shape(fill) else null, shape(-1))
    }
    private fun button(label: String, filled: Boolean = false, height: Int = 40, action: () -> Unit) = text(label, color = p.primary, medium = true, spacing = .1f).apply {
        gravity = Gravity.CENTER
        isClickable = true; isFocusable = true
        setPadding(px(if (filled) 24 else 12), 0, px(if (filled) 24 else 12), 0)
        isSingleLine = true; this.height = px(height)
        ViewCompat.setAccessibilityDelegate(this, BUTTON)
        if (filled) { setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()), intArrayOf(alpha(p.on, .38f), p.onPrimary))); background = ripple(p.onPrimary, 20f, p.primary) }
        else { setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()), intArrayOf(alpha(p.on, .38f), p.primary))); background = ripple(p.primary, height / 2f) }
        setOnClickListener { action() }
    }
    private fun enabled(v: TextView, on: Boolean, filled: Boolean) { v.isEnabled = on; if (filled) v.background = ripple(p.onPrimary, 20f, if (on) p.primary else alpha(p.on, .12f)) }
    private fun row(vararg v: View) = LinearLayout(activity).apply {
        gravity = Gravity.END or Gravity.CENTER_VERTICAL
        v.forEachIndexed { i, b -> addView(b, LinearLayout.LayoutParams(-2, -2).apply { if (i > 0) leftMargin = px(8) }) }
    }
    private fun title(value: String) = text(value, 24f, 32f, spacing = 0f).also { ViewCompat.setAccessibilityHeading(it, true); ViewCompat.setAccessibilityPaneTitle(card, value) }
    private fun sub(value: String) = text(value, medium = true, spacing = .1f).also { ViewCompat.setAccessibilityHeading(it, true) }

    // ---------------------------------------------------------------------------------------- screens
    override fun settings(channel: String, installed: String) {
        val b = shell(Screen.SETTINGS, false)
        b.put(title("Updates"))
        b.put(text("Inhouse Notes $installed", color = p.variant), 4)
        b.put(sub("Channel"), 24, bottom = 4)
        for ((name, note) in listOf("B" to "Reviewed releases", "A" to "Development builds, may be unstable")) {
            val on = name == channel
            val item = LinearLayout(activity).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(px(24), px(8), px(24), px(8)); minimumHeight = px(72)
                background = ripple(p.on, 0f)
                isFocusable = true
                contentDescription = "Version $name. $note"
                addView(Radio(on), LinearLayout.LayoutParams(px(20), px(20)))
                addView(LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL; addView(text("Version $name", 16f, 24f, spacing = .5f)); addView(text(note, 13.333f, 16f, p.variant)) }, LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = px(16) })
                setOnClickListener { updater.select(name) }
                ViewCompat.setAccessibilityDelegate(this, object : androidx.core.view.AccessibilityDelegateCompat() {
                    override fun onInitializeAccessibilityNodeInfo(v: View, i: androidx.core.view.accessibility.AccessibilityNodeInfoCompat) { super.onInitializeAccessibilityNodeInfo(v, i); i.className = "android.widget.RadioButton"; i.isCheckable = true; @Suppress("DEPRECATION") i.isChecked = on }
                })
            }
            b.put(item, side = -24)
        }
        b.put(View(activity).apply { setBackgroundColor(p.outline) }, 8, h = 1, bottom = 8)
        val check = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_VERTICAL
            setPadding(px(24), px(8), px(24), px(8)); minimumHeight = px(56)
            background = ripple(p.on, 0f); isFocusable = true
            ViewCompat.setAccessibilityDelegate(this, BUTTON)
            addView(text("Check for updates", 16f, 24f, spacing = .5f)); addView(status)
            setOnClickListener { updater.check(true) }
        }
        b.put(check, side = -24)
        val credits = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            fun link(t: String, url: String) = text(t, 12f, 16f, p.variant, spacing = .4f).apply { setPadding(px(2), px(12), px(2), px(12)); oneLine(); setOnClickListener { updater.browse(url) }; isFocusable = true }
            addView(link("Made by Inhouse", "https://inhouse.miguelcoxcaballero.com/"))
            addView(text("·", 12f, 16f, p.variant).apply { setPadding(px(8), 0, px(8), 0) })
            addView(link("GitHub", "https://github.com/${Catalog.REPOSITORY}"))
        }
        b.put(LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL; addView(credits, LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = -px(2) }); addView(button("Done") { updater.close() }) }, 24)
    }

    override fun warning() {
        val b = shell(Screen.WARNING)
        b.put(Icon(WARNING, p.warn), w = 24, h = 24, bottom = if (parent.width >= px(720)) 16 else 24).apply { (layoutParams as LinearLayout.LayoutParams).gravity = Gravity.CENTER_HORIZONTAL }
        b.put(title("Switch to version A?").apply { gravity = Gravity.CENTER })
        b.put(text("Version A gets untested development updates. Expect bugs, crashes or data loss.", color = p.variant), 16)
        val slide = Slide(activity) { updater.consent() }
        slide.visibility = View.GONE
        b.put(slide, 24, h = 56)
        lateinit var yes: View
        yes = button("I understand") { yes.visibility = View.GONE; slide.visibility = View.VISIBLE; if (motion) { slide.alpha = 0f; slide.animate().alpha(1f).setDuration(250).start() }; slide.requestFocus() }
        b.put(row(button("Cancel") { updater.settings() }, yes), 24)
        b.put(status!!)
    }

    override fun offer(catalog: Catalog, changes: List<Release>, installed: String) {
        val r = catalog.latest!!
        val b = shell(Screen.OFFER)
        b.put(title("Update available"))
        val line = SpannableStringBuilder("$installed → ")
        val at = line.length
        line.append(r.version)
        line.setSpan(StyleSpan(Typeface.BOLD), at, line.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        line.setSpan(ForegroundColorSpan(p.on), at, line.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        line.append(" · ${Catalog.size(r.size)}")
        b.put(text(line, color = p.variant), 4)
        if (changes.isNotEmpty()) { b.put(sub("What’s new"), 24, bottom = 4); b.put(text(r.changelog, color = p.variant)) }

        val more = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL; visibility = View.GONE }
        val earlier = changes.filter { it.code != r.code }
        if (earlier.isNotEmpty()) {
            more.put(sub("Also in this update"), 4, bottom = 8)
            for (e in earlier.take(3)) more.put(LinearLayout(activity).apply {
                addView(text(e.version, 12f, 20f, p.variant, spacing = .4f), LinearLayout.LayoutParams(px(56), -2))
                addView(text(e.changelog), LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = px(12) })
            }, bottom = 8)
            if (earlier.size > 3) more.put(text("+${earlier.size - 3} earlier ${if (earlier.size == 4) "version" else "versions"}", 12f, color = p.variant), bottom = 12, side = 0).apply { (layoutParams as LinearLayout.LayoutParams).leftMargin = px(68) }
        }
        fun fact(name: String, value: View) {
            more.put(View(activity).apply { setBackgroundColor(p.outline) }, h = 1)
            more.put(LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL; minimumHeight = px(43); clipChildren = false; addView(text(name, color = p.variant), LinearLayout.LayoutParams(0, -2, 1f)); addView(value) })
        }
        Catalog.date(r.releasedAt)?.let { fact("Released", text(it)) }
        val change = button("Change", height = 32) { updater.settings() }.apply { setPadding(px(8), 0, px(8), 0); contentDescription = "Change channel" }
        idle += change
        fact("Channel", LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL; clipChildren = false; addView(text("Version ${catalog.channel} ")); addView(change, LinearLayout.LayoutParams(-2, -2).apply { rightMargin = -px(8) }) })

        val arrow = Icon(EXPAND, p.primary)
        val toggle = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(px(12), 0, px(8), 0); background = ripple(p.primary, 20f); isFocusable = true
            addView(text("Details", color = p.primary, medium = true, spacing = .1f)); addView(arrow, LinearLayout.LayoutParams(px(18), px(18)).apply { leftMargin = px(4) })
            ViewCompat.setAccessibilityDelegate(this, BUTTON)
            ViewCompat.setStateDescription(this, "Collapsed")
            setOnClickListener {
                val open = more.visibility != View.VISIBLE
                more.visibility = if (open) View.VISIBLE else View.GONE
                ViewCompat.setStateDescription(this, if (open) "Expanded" else "Collapsed")
                if (motion) arrow.animate().rotation(if (open) 180f else 0f).setDuration(300).setInterpolator(STANDARD).start() else arrow.rotation = if (open) 180f else 0f
            }
        }
        b.put(toggle, 12, w = -2, h = 40).apply { (layoutParams as LinearLayout.LayoutParams).leftMargin = px(-12) }
        b.put(more, 4)
        b.put(status!!)
        recoveryView = Updater.page(r.url)?.let { recovery(it) }?.also { b.put(it, 12) }
        val later = button("Later") { updater.later() }
        idle += later
        val install = button("Update", true) { updater.update() }
        installButton = install
        dock = Dock(row(later, install)).also { b.put(it, 24) }
    }

    override fun outcome(title: String, message: String, recovery: String?) {
        val b = shell(Screen.RESULT)
        b.put(title(title))
        b.put(text(message, color = p.variant), 16)
        if (recovery != null) b.put(recovery(recovery), 12)
        b.put(status!!)
        b.put(row(button("Updates") { updater.settings() }, button("Done", true) { updater.close() }), 24)
    }

    private fun recovery(url: String) = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        addView(text("Download APK", color = p.primary, medium = true).apply { paintFlags = paintFlags or Paint.UNDERLINE_TEXT_FLAG; minHeight = px(40); isFocusable = true; setOnClickListener { updater.browse(url) } }, LinearLayout.LayoutParams(-2, -2))
        addView(text("Choose the APK under Assets on GitHub.", 12f, 18f, p.variant))
    }

    override fun status(text: String, tone: Tone) { status?.set(text, tone) }

    override fun installing(state: Install, downloaded: Long, total: Long, verifying: Boolean) {
        val busy = state == Install.BUSY
        dock?.set(busy, downloaded, total, verifying)
        idle.forEach { it.isEnabled = !busy }
        installButton?.let {
            enabled(it, !busy, true)
            it.text = when (state) { Install.OPEN -> "Open installer"; Install.CONTINUE -> "Continue"; Install.RETRY -> "Try again"; else -> it.text }
        }
        // Asking for the permission leaves the link as it was: hidden by the tap on Update.
        if (state != Install.CONTINUE) recoveryView?.visibility = if (busy) View.GONE else View.VISIBLE
    }

    // ------------------------------------------------------------------------------------------ parts
    private inner class StatusLine(c: Context, private val top: Int) : LinearLayout(c) {
        init { gravity = Gravity.CENTER_VERTICAL; visibility = View.GONE; ViewCompat.setAccessibilityLiveRegion(this, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE) }
        fun set(value: String, tone: Tone) {
            removeAllViews()
            visibility = if (value.isEmpty()) View.GONE else View.VISIBLE
            if (value.isEmpty()) return
            (layoutParams as? LinearLayout.LayoutParams)?.topMargin = px(top)
            val color = when (tone) { Tone.ERROR -> p.error; Tone.WARN -> p.warn; else -> p.variant }
            val icon: View? = when (tone) { Tone.BUSY -> Spinner(color); Tone.OK -> Icon(DONE, p.ok); Tone.WARN, Tone.ERROR -> Icon(ERROR, color); Tone.NONE -> null }
            if (icon != null) addView(icon, LinearLayout.LayoutParams(px(if (tone == Tone.BUSY) 16 else 18), px(if (tone == Tone.BUSY) 16 else 18)).apply { rightMargin = px(8) })
            addView(text(value, color = color), LinearLayout.LayoutParams(0, -2, 1f))
        }
    }

    /** The buttons give way to the download. */
    private inner class Dock(private val actions: View) : FrameLayout(activity) {
        private val label = text("Preparing download…", medium = true, spacing = .1f)
        private val value = text("", color = p.variant)
        private val track = Track()
        private val progress = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL; visibility = View.INVISIBLE
            addView(track, LinearLayout.LayoutParams(-1, px(4)))
            addView(LinearLayout(activity).apply { addView(label, LinearLayout.LayoutParams(0, -2, 1f)); addView(value) }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = px(8) })
        }
        init { addView(actions, LayoutParams(-1, -2, Gravity.CENTER_VERTICAL)); addView(progress, LayoutParams(-1, -2, Gravity.CENTER_VERTICAL)) }
        fun set(busy: Boolean, downloaded: Long, total: Long, verifying: Boolean) {
            actions.visibility = if (busy) View.INVISIBLE else View.VISIBLE
            progress.visibility = if (busy) View.VISIBLE else View.INVISIBLE
            if (!busy) { track.fraction = 0f; return }
            if (downloaded < 0) { track.fraction = -1f; label.text = "Preparing download…"; value.text = ""; return }
            val percent = if (total > 0) Math.round(downloaded * 100.0 / total).toInt().coerceIn(0, 100) else 0
            track.fraction = percent / 100f
            label.text = if (verifying || percent >= 100) "Verifying…" else "Downloading… $percent%"
            value.text = if (downloaded > 0 && total > 0) "${Catalog.size(downloaded)} of ${Catalog.size(total)}" else ""
        }
    }

    private inner class Track : View(activity) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        /** Below zero: nothing known yet. */
        var fraction = 0f
            set(v) { field = v; invalidate() }
        override fun onDraw(c: Canvas) {
            val r = height / 2f; val w = width.toFloat()
            paint.color = p.highest; c.drawRoundRect(0f, 0f, w, height.toFloat(), r, r, paint)
            paint.color = p.primary
            if (fraction >= 0) { if (fraction > 0) c.drawRoundRect(0f, 0f, w * fraction, height.toFloat(), r, r, paint); return }
            val t = STANDARD.getInterpolation((drawingTime % 1400) / 1400f)
            val x = w * .4f * (-1f + 3.5f * t)
            c.save(); c.clipRect(0f, 0f, w, height.toFloat()); c.drawRoundRect(x, 0f, x + w * .4f, height.toFloat(), r, r, paint); c.restore()
            if (isShown) postInvalidateOnAnimation()
        }
    }

    private inner class Radio(private val on: Boolean) : View(activity) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        override fun onDraw(c: Canvas) {
            val m = width / 2f
            paint.style = Paint.Style.STROKE; paint.strokeWidth = 2 * d; paint.color = if (on) p.primary else p.variant
            c.drawCircle(m, m, m - d, paint)
            if (on) { paint.style = Paint.Style.FILL; c.drawCircle(m, m, 5 * d, paint) }
        }
    }

    private inner class Spinner(color: Int) : View(activity) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeWidth = 2 * d; this.color = color }
        override fun onDraw(c: Canvas) {
            val t = if (motion) 800L else 2000L
            c.rotate(360f * (drawingTime % t) / t, width / 2f, height / 2f)
            c.drawArc(d, d, width - d, height - d, 45f, 270f, false, paint)
            if (isShown) postInvalidateOnAnimation()
        }
    }

    private inner class Icon(private val kind: Int, color: Int) : View(activity) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeWidth = 2f; strokeCap = Paint.Cap.ROUND; strokeJoin = Paint.Join.ROUND; this.color = color }
        private val path = icon(kind)
        init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }
        override fun onDraw(c: Canvas) { c.scale(width / 24f, height / 24f); c.drawPath(path, paint) }
    }

    /** Only a completed drag from the thumb (or End on a keyboard) confirms; a tap never does. */
    internal inner class Slide(context: Context, private val confirm: () -> Unit) : View(context) {
        var value = 0f
            private set
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeWidth = 2f; strokeCap = Paint.Cap.ROUND; strokeJoin = Paint.Join.ROUND }
        private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply { typeface = MEDIUM; textSize = 14 * resources.displayMetrics.scaledDensity; letterSpacing = .1f / 14; textAlign = Paint.Align.CENTER }
        private val arrow = icon(ARROW)
        private val box = RectF()
        private var from = Float.NaN
        private var start = 0f
        private var back: ValueAnimator? = null
        init { isFocusable = true; isFocusableInTouchMode = false; contentDescription = "Slide to confirm version A" }
        private fun span() = maxOf(1f, width - 56 * d)
        override fun onDraw(c: Canvas) {
            val r = 28 * d; val x = value * span()
            box.set(0f, 0f, width.toFloat(), height.toFloat())
            paint.color = p.highest; c.drawRoundRect(box, r, r, paint)
            box.right = 56 * d + x
            paint.color = alpha(p.warn, .2f); c.drawRoundRect(box, r, r, paint)
            label.color = alpha(p.variant, (1 - value * 1.8f).coerceIn(0f, 1f))
            c.drawText("Slide to switch to A", (width + 48 * d) / 2, height / 2f - (label.ascent() + label.descent()) / 2, label)
            paint.color = p.primary; c.drawCircle(28 * d + x, height / 2f, 24 * d, paint)
            c.translate(28 * d + x - 10 * d, height / 2f - 10 * d); c.scale(20 * d / 24, 20 * d / 24)
            stroke.color = p.onPrimary; c.drawPath(arrow, stroke)
        }
        private fun set(v: Float) { value = v.coerceIn(0f, 1f); invalidate() }
        private fun finish() {
            if (value >= .92f) { set(1f); confirm(); return }
            back?.cancel()
            if (!motion) { set(0f); return }
            back = ValueAnimator.ofFloat(value, 0f).apply { duration = 400; interpolator = DECELERATE; addUpdateListener { set(it.animatedValue as Float) }; start() }
        }
        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    val x = 4 * d + value * span()
                    if (e.x < x - 12 * d || e.x > x + 60 * d) return false
                    back?.cancel(); from = e.x; start = value
                    parent.requestDisallowInterceptTouchEvent(true)
                }
                MotionEvent.ACTION_MOVE -> if (!from.isNaN()) set(start + (e.x - from) / span())
                MotionEvent.ACTION_UP -> if (!from.isNaN()) { from = Float.NaN; finish() }
                MotionEvent.ACTION_CANCEL -> if (!from.isNaN()) { from = Float.NaN; set(0f) }
            }
            return true
        }
        override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
            when (code) { KeyEvent.KEYCODE_MOVE_END -> { set(1f); finish() }; KeyEvent.KEYCODE_DPAD_RIGHT -> { set(value + .01f); if (value >= 1f) finish() }; KeyEvent.KEYCODE_DPAD_LEFT -> set(value - .01f); KeyEvent.KEYCODE_MOVE_HOME -> set(0f); else -> return super.onKeyDown(code, e) }
            return true
        }
        override fun onInitializeAccessibilityNodeInfo(i: AccessibilityNodeInfo) {
            super.onInitializeAccessibilityNodeInfo(i)
            i.className = "android.widget.SeekBar"
            @Suppress("DEPRECATION") i.rangeInfo = AccessibilityNodeInfo.RangeInfo.obtain(AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_PERCENT, 0f, 100f, value * 100)
            i.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS)
        }
        override fun performAccessibilityAction(action: Int, args: Bundle?): Boolean {
            if (action != AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS.id) return super.performAccessibilityAction(action, args)
            set((args?.getFloat(AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE) ?: 0f) / 100)
            if (value >= 1f) finish()
            return true
        }
    }

    // ------------------------------------------------------------------------------- overlay and sheet
    private inner class Overlay(c: Context) : FrameLayout(c) {
        val wide get() = width >= px(720)
        private var scrim = 0f
        var drag = 0f
            set(v) { field = v; shade() }
        private var leaving = false
        init {
            isClickable = true; isFocusableInTouchMode = true; elevation = 100 * d; outlineProvider = null
            if (Build.VERSION.SDK_INT >= 28) isScreenReaderFocusable = false
            setOnClickListener { updater.dismiss() }
            ViewCompat.setOnApplyWindowInsetsListener(this) { _, i ->
                // The window keeps the camera's strip above everything, and below Android 15 all of its edges.
                val b = i.getInsets(WindowInsetsCompat.Type.navigationBars() or WindowInsetsCompat.Type.displayCutout())
                if (Build.VERSION.SDK_INT >= 35) { safe[0] = b.left; safe[2] = b.right; safe[3] = b.bottom }
                requestLayout(); i
            }
        }
        private val safe = IntArray(4)
        private fun shade() = setBackgroundColor(((.32f * scrim * (1 - drag)) * 255).toInt() shl 24)
        fun enter() {
            requestFocus()
            if (!motion) { scrim = 1f; shade(); return }
            ValueAnimator.ofFloat(0f, 1f).apply { duration = 200; interpolator = LinearInterpolator(); addUpdateListener { if (!leaving) { scrim = it.animatedFraction; shade() } }; start() }
            card.alpha = 0f
            post {
                if (leaving) return@post
                card.alpha = 1f
                if (wide) { card.alpha = 0f; card.scaleX = .94f; card.scaleY = .94f; card.animate().alpha(1f).scaleX(1f).scaleY(1f).setDuration(300).setInterpolator(DECELERATE).start() }
                else { card.translationY = card.height.toFloat(); card.animate().translationY(0f).setDuration(500).setInterpolator(DECELERATE).start() }
            }
        }
        fun leave() {
            leaving = true
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            isClickable = false; isEnabled = false
            val end = Runnable { this@UpdateSheet.parent.removeView(this) }
            if (!motion || !isAttachedToWindow) { end.run(); return }
            if (wide) card.animate().alpha(0f).setDuration(150).setInterpolator(LinearInterpolator()).withEndAction(end).start()
            else card.animate().translationY(card.height.toFloat()).setDuration(220).setInterpolator(ACCELERATE).withEndAction(end).start()
            val s = scrim
            ValueAnimator.ofFloat(s, 0f).apply { duration = 200; addUpdateListener { scrim = it.animatedValue as Float; shade() }; start() }
        }
        override fun dispatchTouchEvent(e: MotionEvent) = if (leaving) false else super.dispatchTouchEvent(e)
        override fun onMeasure(w: Int, h: Int) {
            val W = MeasureSpec.getSize(w); val H = MeasureSpec.getSize(h)
            setMeasuredDimension(W, H)
            val dialog = W >= px(720)
            val room = W - safe[0] - safe[2]
            card.frame(dialog, if (dialog) 0 else safe[3])
            if (dialog) card.measure(MeasureSpec.makeMeasureSpec(minOf(px(520), room - px(48)), MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(H - safe[1] - safe[3] - px(96), MeasureSpec.AT_MOST))
            else card.measure(MeasureSpec.makeMeasureSpec(minOf(px(640), room), MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(H - safe[1] - px(56), MeasureSpec.AT_MOST))
        }
        override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
            val w = r - l; val h = b - t
            val x = safe[0] + (w - safe[0] - safe[2] - card.measuredWidth) / 2
            val y = if (w >= px(720)) safe[1] + (h - safe[1] - safe[3] - card.measuredHeight) / 2 else h - card.measuredHeight
            card.layout(x, y, x + card.measuredWidth, y + card.measuredHeight)
        }
        override fun onKeyDown(code: Int, e: KeyEvent): Boolean = if (code == KeyEvent.KEYCODE_ESCAPE) updater.dismiss() else super.onKeyDown(code, e)
    }

    private inner class Card(c: Context, private val over: Overlay) : ScrollView(c) {
        private val inner = LinearLayout(c).apply { orientation = LinearLayout.VERTICAL; clipToPadding = false; clipChildren = false }
        private val handle = View(c)
        private var dialog = false
        private var dragging = false
        private var y0 = Float.NaN
        private var speed: VelocityTracker? = null
        init { isClickable = true; isFillViewport = false; overScrollMode = OVER_SCROLL_NEVER; isVerticalScrollBarEnabled = false; clipToOutline = true; addView(inner); inner.addView(handle, LinearLayout.LayoutParams(px(32), px(4)).apply { topMargin = px(22); bottomMargin = px(18); gravity = Gravity.CENTER_HORIZONTAL }) }
        fun content(v: View) { while (inner.childCount > 1) inner.removeViewAt(1); inner.addView(v, LinearLayout.LayoutParams(-1, -2)); scrollTo(0, 0) }
        fun paint() {
            val r = 28 * d
            background = GradientDrawable().apply { setColor(if (dialog) p.high else p.surface); cornerRadii = if (dialog) FloatArray(8) { r } else floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f) }
            handle.background = GradientDrawable().apply { setColor(alpha(p.variant, .4f)); cornerRadius = 2 * d }
        }
        fun frame(asDialog: Boolean, bottom: Int) {
            if (dialog != asDialog) { dialog = asDialog; paint() }
            handle.visibility = if (dialog) View.GONE else View.VISIBLE
            inner.setPadding(px(24), if (dialog) px(24) else 0, px(24), if (dialog) px(24) else maxOf(px(16), bottom))
        }
        /** The handle and the headline pull the sheet down; the rest scrolls when it does not fit. */
        override fun onInterceptTouchEvent(e: MotionEvent): Boolean {
            if (!dialog && !updater.busy && e.getToolType(0) != MotionEvent.TOOL_TYPE_MOUSE) when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> y0 = if (scrollY == 0 && e.y < px(84)) e.rawY else Float.NaN
                MotionEvent.ACTION_MOVE -> if (!y0.isNaN() && e.rawY - y0 > px(6)) { dragging = true; return true }
            }
            return super.onInterceptTouchEvent(e)
        }
        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            if (y0.isNaN() || dialog || updater.busy) return super.onTouchEvent(e)
            val v = speed ?: VelocityTracker.obtain().also { speed = it }
            val raw = e.rawY - y0
            v.addMovement(MotionEvent.obtain(e).apply { offsetLocation(0f, translationY) })
            when (e.actionMasked) {
                MotionEvent.ACTION_MOVE -> { dragging = true; animate().cancel(); translationY = if (raw > 0) raw else raw / 6; over.drag = (translationY / height).coerceIn(0f, 1f) }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.computeCurrentVelocity(1000); val fast = v.yVelocity / d > 600 && raw > px(32)
                    v.recycle(); speed = null; y0 = Float.NaN; dragging = false
                    if (e.actionMasked == MotionEvent.ACTION_UP && (raw > minOf(px(140).toFloat(), height * .3f) || fast)) { updater.dismiss(); return true }
                    over.drag = 0f
                    animate().translationY(0f).setDuration(350).setInterpolator(DECELERATE).start()
                }
            }
            return true
        }
    }

    private companion object {
        fun c(rgb: Int) = rgb or (0xff shl 24)
        fun alpha(color: Int, a: Float) = color and 0xffffff or (Math.round(a * 255) shl 24)
        val MEDIUM: Typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        val STANDARD = PathInterpolator(.2f, 0f, 0f, 1f)
        val DECELERATE = PathInterpolator(.05f, .7f, .1f, 1f)
        val ACCELERATE = PathInterpolator(.3f, 0f, .8f, .15f)
        val BUTTON = object : androidx.core.view.AccessibilityDelegateCompat() {
            override fun onInitializeAccessibilityNodeInfo(v: View, i: androidx.core.view.accessibility.AccessibilityNodeInfoCompat) { super.onInitializeAccessibilityNodeInfo(v, i); i.className = "android.widget.Button" }
        }
        const val EXPAND = 0; const val ARROW = 1; const val WARNING = 2; const val DONE = 3; const val ERROR = 4
        fun icon(kind: Int) = Path().apply {
            when (kind) {
                EXPAND -> { moveTo(7f, 10f); lineTo(12f, 15f); lineTo(17f, 10f) }
                ARROW -> { moveTo(5f, 12f); lineTo(19f, 12f); moveTo(13f, 6f); lineTo(19f, 12f); lineTo(13f, 18f) }
                WARNING -> { moveTo(12f, 4.5f); lineTo(2.8f, 20f); lineTo(21.2f, 20f); close(); moveTo(12f, 10f); lineTo(12f, 14.4f); moveTo(12f, 17.3f); lineTo(12f, 17.4f) }
                DONE -> { moveTo(5f, 12.5f); lineTo(9.5f, 17f); lineTo(19f, 7.5f) }
                ERROR -> { addCircle(12f, 12f, 9f, Path.Direction.CW); moveTo(12f, 7.5f); lineTo(12f, 13f); moveTo(12f, 16.4f); lineTo(12f, 16.5f) }
            }
        }
    }
}
