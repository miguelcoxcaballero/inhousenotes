package com.local.inhousenotes.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Canvas
import android.hardware.input.InputManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.DragEvent
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.View
import android.view.ViewConfiguration
import android.view.accessibility.AccessibilityNodeProvider
import android.widget.FrameLayout
import androidx.core.graphics.Insets
import com.local.inhousenotes.core.Core
import com.local.inhousenotes.lab.Lab
import com.local.inhousenotes.render.FrontInk
import com.local.inhousenotes.render.Presenter
import com.local.inhousenotes.services.Http

/** The window's content: draws the core's layers, feeds it input, holds the native text field. */
class CoreView(context: Context) : FrameLayout(context), Presenter.Host {
    /** Called once with the first usable size, and with every later one. */
    var onViewport: (w: Float, h: Float, safe: FloatArray) -> Unit = { _, _, _ -> }
    var onFiles: (DragEvent) -> Boolean = { false }
    var onFirstFrame: (() -> Unit)? = null
    /** Fed from the core once it exports a tree; until then the window has its label only. */
    var accessibility: AccessibilityNodeProvider? = null

    var density = resources.displayMetrics.density
        private set
    val presenter = Presenter(context.assets, this, { Http.get(it) }, maxImagePixels = resources.displayMetrics.let { (it.widthPixels.toLong() * it.heightPixels * 3 / 2).coerceIn(1_500_000L, 8_000_000L) }).also { it.density(density) }
    val engine = Engine(::replay)
    private val pointers = Pointers({ density }) { b, n ->
        engine.core?.let { val from = System.nanoTime(); val r = it.pointer(b, n); Lab.part(Lab.INPUT, System.nanoTime() - from); engine.settle(r) }
    }
    private val edit = EditOverlay(context, presenter.fonts, { density }) { k, v, a, b, what -> engine.core?.let { engine.settle(it.textEdit(k, v, a, b, what)) } }
    private val main = Handler(Looper.getMainLooper())
    private var safe = Insets.NONE
    private var keyboard = 0

    init {
        setWillNotDraw(false)
        isFocusable = true
        isFocusableInTouchMode = true
        if (Build.VERSION.SDK_INT >= 26) defaultFocusHighlightEnabled = false
        contentDescription = "Inhouse Notes"
        addView(edit, LayoutParams(1, 1))
    }

    private fun replay(b: java.nio.ByteBuffer) = presenter.replay(b)

    // ------------------------------------------------------------------------------------------- picture
    override fun onDraw(canvas: Canvas) {
        val from = System.nanoTime(); val cpu = Lab.cpu()
        presenter.draw(canvas)
        presenter.frameDrawn()
        Lab.drew(System.nanoTime() - from, Lab.cpu() - cpu)
        Lab.ink()
        if (presenter.tree.root != 0) onFirstFrame?.let { onFirstFrame = null; it() }
    }
    val hasContent: Boolean get() = presenter.tree.root != 0

    override fun complete(req: Int, status: Int, data: ByteArray?) { engine.core?.complete(req, status, data) }
    override fun imageLoaded(image: Int, w: Int, h: Int) { engine.core?.imageLoaded(image, w, h) }
    override fun later(r: Runnable) { main.post(r) }
    override fun later(r: Runnable, ms: Long) { main.postDelayed(r, ms) }
    override fun edit(e: Presenter.Edit) = edit.apply(e)
    override fun cursor(kind: Int) { if (Build.VERSION.SDK_INT >= 24) pointerIcon = PointerIcon.getSystemIcon(context, CURSORS.getOrElse(kind) { PointerIcon.TYPE_DEFAULT }) }
    override fun haptic(kind: Int) {
        performHapticFeedback(when (kind) {
            1 -> HapticFeedbackConstants.LONG_PRESS
            2 -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY
            3 -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS
            else -> HapticFeedbackConstants.VIRTUAL_KEY
        })
    }

    // -------------------------------------------------------------------------------------------- layout
    /** Bars and cutouts to keep clear of, and the height of the keyboard, px. */
    fun insets(safe: Insets, keyboard: Int) {
        if (safe == this.safe && keyboard == this.keyboard) return
        this.safe = safe; this.keyboard = keyboard
        report()
    }
    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) { super.onSizeChanged(w, h, oldw, oldh); report() }
    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        val d = resources.displayMetrics.density
        if (d != density) { density = d; presenter.density(d); report() }
    }
    private fun report() {
        if (width == 0 || height == 0) return
        val bottom = if (keyboard > 0) maxOf(0, safe.bottom - keyboard) else safe.bottom
        onViewport(width / density, (height - keyboard).coerceAtLeast(1) / density, floatArrayOf(safe.top / density, safe.right / density, bottom / density, safe.left / density))
    }

    // --------------------------------------------------------------------------------------------- input
    override fun onInterceptTouchEvent(e: MotionEvent) = false
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (e.actionMasked == MotionEvent.ACTION_DOWN) parent?.requestDisallowInterceptTouchEvent(true)
        pen(e)
        if (Pointers.type(e, 0) == Pointers.PEN) Lab.pen()
        return pointers.event(e)
    }
    private var frontInk: FrontInk? = null
    init {
        // The question goes to the graphics service, which is slow while the app starts (35 to 70 ms on the emulator).
        if (Build.VERSION.SDK_INT >= 33) com.local.inhousenotes.services.Services.io.execute {
            if (FrontInk.supported()) main.post { frontInk = FrontInk(this, presenter).also { presenter.ink = it } }
        }
    }
    private fun pen(e: MotionEvent) { if (Build.VERSION.SDK_INT >= 33 && Pointers.type(e, 0) == Pointers.PEN) frontInk?.warm() }
    /** The window is hidden: nothing of it may stay on top of other apps. */
    fun hidden() { if (Build.VERSION.SDK_INT >= 33) frontInk?.close() }
    override fun onHoverEvent(e: MotionEvent): Boolean { pen(e); return pointers.event(e) }
    override fun onGenericMotionEvent(e: MotionEvent): Boolean {
        if (e.actionMasked == MotionEvent.ACTION_SCROLL) {
            val v = ViewConfiguration.get(context)
            val fy = if (Build.VERSION.SDK_INT >= 26) v.scaledVerticalScrollFactor else 64 * density
            val fx = if (Build.VERSION.SDK_INT >= 26) v.scaledHorizontalScrollFactor else 64 * density
            val dx = e.getAxisValue(MotionEvent.AXIS_HSCROLL) * fx; val dy = -e.getAxisValue(MotionEvent.AXIS_VSCROLL) * fy
            engine.core?.let { engine.settle(it.wheel(e.x / density, e.y / density, dx / density, dy / density, Pointers.mods(e.metaState))) }
            return true
        }
        return pointers.event(e) || super.onGenericMotionEvent(e)
    }
    fun cancelPointers() = pointers.cancelAll()

    /** True when the core used the key. */
    fun key(e: KeyEvent): Boolean {
        val (key, code) = Keys.map(e) ?: return false
        val typing = edit.hasFocus() && edit.active
        // Text goes to the field; the core sees what a page would handle itself: shortcuts, Escape, Enter, Tab.
        if (typing && !e.isCtrlPressed && !e.isMetaPressed && key !in FIELD_KEYS) return false
        if (typing && (e.isCtrlPressed && key.lowercase() in EDIT_KEYS || key == "Enter")) return false
        val core = engine.core ?: return false
        return engine.settle(core.key(e.action == KeyEvent.ACTION_DOWN, key, code, Keys.meta(e)))
    }
    val typing: Boolean get() = edit.active

    override fun onDragEvent(e: DragEvent): Boolean = when (e.action) {
        DragEvent.ACTION_DRAG_STARTED -> e.localState == null
        DragEvent.ACTION_DROP -> onFiles(e)
        else -> true
    }

    override fun getAccessibilityNodeProvider(): AccessibilityNodeProvider? = accessibility ?: super.getAccessibilityNodeProvider()

    // -------------------------------------------------------------------------------------------- media
    fun dark() = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    fun reducedMotion() = Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    fun mouse(): Boolean {
        val m = context.getSystemService(Context.INPUT_SERVICE) as InputManager
        return m.inputDeviceIds.any { id -> m.getInputDevice(id)?.let { !it.isVirtual && it.supportsSource(InputDevice.SOURCE_MOUSE) } == true }
    }

    private companion object {
        val FIELD_KEYS = setOf("Escape", "Tab", "Enter")
        val EDIT_KEYS = setOf("a", "c", "v", "x", "z", "y")
        /** Order of `ihn-ui`'s cursors: default, pointer, text, grab, grabbing, crosshair, move, col-resize, row-resize, not-allowed, none. */
        val CURSORS = intArrayOf(PointerIcon.TYPE_DEFAULT, PointerIcon.TYPE_HAND, PointerIcon.TYPE_TEXT, PointerIcon.TYPE_GRAB, PointerIcon.TYPE_GRABBING, PointerIcon.TYPE_CROSSHAIR,
            PointerIcon.TYPE_ALL_SCROLL, PointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW, PointerIcon.TYPE_VERTICAL_DOUBLE_ARROW, PointerIcon.TYPE_NO_DROP, PointerIcon.TYPE_NULL).toList()
    }
}
