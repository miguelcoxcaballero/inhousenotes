package com.local.inhousenotes.ui

import android.content.Context
import android.graphics.Color
import android.text.Editable
import android.text.InputType
import android.text.TextUtils
import android.text.TextWatcher
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import com.local.inhousenotes.render.Fonts
import com.local.inhousenotes.render.Presenter
import kotlin.math.roundToInt

/**
 * The focused text field: a real `EditText` exactly over the box the core drew, so that keyboards, selection handles,
 * autofill, spelling and accessibility behave like in any other app.
 */
class EditOverlay(context: Context, private val fonts: Fonts, private val density: () -> Float, private val send: (key: Int, value: String, s0: Int, s1: Int, action: Int) -> Unit) : EditText(context) {
    private var shown: Presenter.Edit? = null
    private var quiet = false
    val active: Boolean get() = shown != null

    init {
        background = null
        setPadding(0, 0, 0, 0)
        includeFontPadding = false
        visibility = View.GONE
        importantForAutofill()
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun afterTextChanged(s: Editable?) = report(CHANGE)
        })
        setOnEditorActionListener { _, _, e -> if (e == null || e.action == KeyEvent.ACTION_DOWN) report(ENTER); shown?.kind != MULTILINE }
        setOnFocusChangeListener { _, has -> if (!has && !quiet && shown != null) report(BLUR) }
    }
    private fun importantForAutofill() { if (android.os.Build.VERSION.SDK_INT >= 26) importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_AUTO }

    private fun report(action: Int) { val e = shown ?: return; if (!quiet) send(e.key, text.toString(), maxOf(0, selectionStart), maxOf(0, selectionEnd), action) }

    override fun onSelectionChanged(a: Int, b: Int) { super.onSelectionChanged(a, b); @Suppress("UNNECESSARY_SAFE_CALL") if (send != null && shown != null) report(CHANGE) }

    fun apply(e: Presenter.Edit) {
        if (e.action == 0) return hide()
        val before = shown
        val fresh = before == null || before.key != e.key
        quiet = true
        try {
            shown = e
            val d = density()
            val p = FrameLayout.LayoutParams(maxOf(1, (e.w * d).roundToInt()), maxOf(1, (e.h * d).roundToInt()))
            p.leftMargin = (e.x * d).roundToInt(); p.topMargin = (e.y * d).roundToInt()
            layoutParams = p
            if (fresh || before!!.kind != e.kind) kind(e.kind)
            fonts.apply(paint, e.family, e.weight, e.italic, e.size * d, e.spacing * d)
            typeface = paint.typeface
            setTextSize(TypedValue.COMPLEX_UNIT_PX, e.size * d)
            letterSpacing = if (e.size > 0) e.spacing / e.size else 0f
            setTextColor(e.color)
            setHintTextColor(Color.argb(Color.alpha(e.color) * 6 / 10, Color.red(e.color), Color.green(e.color), Color.blue(e.color)))
            gravity = (when (e.align) { 1 -> Gravity.CENTER_HORIZONTAL; 2 -> Gravity.END; else -> Gravity.START }) or if (e.kind == MULTILINE) Gravity.TOP else Gravity.CENTER_VERTICAL
            if (hint?.toString() != e.placeholder) { hint = e.placeholder; contentDescription = null }
            val replaced = text.toString() != e.value
            if (replaced) setText(e.value)
            // Taking the focus moves the caret to the end: the core's selection comes after it.
            if (fresh) { visibility = View.VISIBLE; bringToFront(); requestFocus() }
            val n = text.length
            val a = e.selStart.coerceIn(0, n); val b = e.selEnd.coerceIn(0, n)
            if ((fresh || replaced) && (selectionStart != a || selectionEnd != b)) setSelection(a, b)
        } finally { quiet = false }
        if (fresh) {
            post { if (shown != null) keyboard()?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT) }
        }
    }

    private fun hide() {
        if (shown == null) return
        shown = null
        quiet = true
        keyboard()?.hideSoftInputFromWindow(windowToken, 0)
        (parent as? View)?.requestFocus()
        clearFocus()
        visibility = View.GONE
        setText("")
        quiet = false
    }

    private fun keyboard() = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager

    private fun kind(kind: Int) {
        inputType = when (kind) {
            1 -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_EMAIL_ADDRESS
            3 -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            MULTILINE -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
            2 -> InputType.TYPE_CLASS_TEXT
            else -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
        }
        isSingleLine = kind != MULTILINE
        ellipsize = null as TextUtils.TruncateAt?
        imeOptions = (when (kind) { 2 -> EditorInfo.IME_ACTION_SEARCH; MULTILINE -> EditorInfo.IME_ACTION_NONE; else -> EditorInfo.IME_ACTION_DONE }) or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN
    }

    private companion object { const val CHANGE = 0; const val ENTER = 1; const val BLUR = 2; const val MULTILINE = 4 }
}
