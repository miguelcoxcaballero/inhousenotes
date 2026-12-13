package __PACKAGE__;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.view.Display;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;

/** Lifecycle-driven hints; Android retains control over thermal/battery limits. */
final class InhouseDisplayPerformance implements DisplayManager.DisplayListener,
        View.OnAttachStateChangeListener {
    private final Activity activity;
    private final InhouseInputPriority input = new InhouseInputPriority();
    private final View content;
    private final DisplayManager displays;
    private final Handler main = new Handler(Looper.getMainLooper());
    private boolean resumed;
    private boolean listening;
    private boolean powerReceiverRegistered;
    private boolean interactive;
    private final InhouseRefreshRatePolicy.Proximity proximity = new InhouseRefreshRatePolicy.Proximity();
    // Leave enough time for a fling or a folder transition after the finger lifts.
    private static final long SETTLE_MS = 1500;
    private final InhouseRefreshRatePolicy.Idle idle = new InhouseRefreshRatePolicy.Idle();
    private final Runnable idleTask = this::checkIdle;
    private int displayId = -1;
    private float requestedRate = Float.NaN;
    private final InhouseRefreshRatePolicy.Modes modes = new InhouseRefreshRatePolicy.Modes();
    private final Runnable refreshTask = this::readDisplay;
    private final Runnable boostTask = () -> {
        if (resumed && interactive) setPreference(modes.modeId(), modes.rate());
    };
    private final BroadcastReceiver powerReceiver = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) { refresh(); }
    };

    InhouseDisplayPerformance(Activity activity, View content) {
        this.activity = activity;
        this.content = content;
        displays = (DisplayManager) activity.getSystemService(Context.DISPLAY_SERVICE);
        content.addOnAttachStateChangeListener(this);
    }

    void resume() {
        if (!resumed) {
            resumed = true;
            if (displays != null) {
                displays.registerDisplayListener(this, main);
                listening = true;
            }
            IntentFilter filter = new IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED);
            if (Build.VERSION.SDK_INT >= 33) {
                activity.registerReceiver(powerReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                activity.registerReceiver(powerReceiver, filter);
            }
            powerReceiverRegistered = true;
        }
        refresh();
    }

    void hover(MotionEvent event) {
        if (!resumed) return;
        int action = event.getActionMasked();
        if (action != MotionEvent.ACTION_HOVER_ENTER && action != MotionEvent.ACTION_HOVER_MOVE
                && action != MotionEvent.ACTION_HOVER_EXIT) return;
        int tool = event.getToolType(0);
        if (tool != MotionEvent.TOOL_TYPE_STYLUS && tool != MotionEvent.TOOL_TYPE_ERASER) return;
        if (action == MotionEvent.ACTION_HOVER_EXIT) {
            proximity.exited();
        } else if (proximity.entered(event.getEventTime(), interactive)) {
            // Keep a pending worker from creating a second WebView just
            // before tip-down, even on fixed-rate and power-limited panels.
            InhouseInputPriority.deferUntil(SystemClock.uptimeMillis() + InhouseRefreshRatePolicy.Proximity.WARM_MS);
            if (!modes.canBoost()) return;
            // Let the display switch before tip-down. A real touch takes
            // over the idle deadline and keeps unbuffered dispatch.
            beginInteraction();
            idleAfter(InhouseRefreshRatePolicy.Proximity.WARM_MS);
        }
    }

    void touch(MotionEvent event) {
        if (!resumed) return;
        // Also protect pen input on 60 Hz panels and in battery saver.
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            input.begin();
            int tool = event.getToolType(event.getActionIndex());
            if (tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER) {
                // Android clears this hint at the end of the gesture. Finger scrolling keeps batching.
                content.requestUnbufferedDispatch(event);
            }
        } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            // The input queue can already be delayed. Give the editor
            // the full quiet window from dispatch, including the final ink.
            input.end(SystemClock.uptimeMillis());
        }
        // Unbuffered stylus dispatch above remains active on every panel.
        // Skip boost/idle callbacks on fixed 60 Hz displays or in power save.
        // A pending refresh must still see an interaction that started before it ran.
        if (!interactive && !modes.canBoost()) return;
        if (action == MotionEvent.ACTION_DOWN) {
            idle.down();
            if (!interactive) {
                beginInteraction();
            }
        } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            idleAfter(SETTLE_MS);
        }
    }

    private void idleAfter(long delay) {
        long at = SystemClock.uptimeMillis() + delay;
        if (idle.schedule(at)) main.postAtTime(idleTask, at);
    }

    private void checkIdle() {
        long next = idle.check(SystemClock.uptimeMillis());
        if (next > 0) main.postAtTime(idleTask, next);
        else if (next == 0) releasePreference();
    }

    private void releasePreference() {
        interactive = false;
        setPreference(0, 0f);
    }

    private void beginInteraction() {
        interactive = true;
        // Deliver the input first. The display listener has already chosen the mode.
        main.post(boostTask);
    }

    void pause() {
        input.pause();
        resumed = false;
        proximity.exited();
        interactive = false;
        idle.clear();
        main.removeCallbacks(idleTask);
        main.removeCallbacks(refreshTask);
        main.removeCallbacks(boostTask);
        modes.clear();
        if (listening) {
            displays.unregisterDisplayListener(this);
            listening = false;
        }
        if (powerReceiverRegistered) {
            activity.unregisterReceiver(powerReceiver);
            powerReceiverRegistered = false;
        }
        setPreference(0, 0f);
    }

    void dispose() {
        pause();
        content.removeOnAttachStateChangeListener(this);
    }

    void refresh() {
        if (!resumed) return;
        // Invalidate immediately on power/display changes. Coalesce repeated callbacks.
        modes.invalidate();
        main.removeCallbacks(boostTask);
        main.removeCallbacks(refreshTask);
        main.post(refreshTask);
    }

    /** Query Android on resume or configuration change, outside hover and touch dispatch. */
    private void readDisplay() {
        if (!resumed) return;
        modes.clear();
        Display display = content.getDisplay();
        PowerManager power = (PowerManager) activity.getSystemService(Context.POWER_SERVICE);
        if (display != null && content.isAttachedToWindow()
                && (power == null || !power.isPowerSaveMode())) {
            displayId = display.getDisplayId();
            Display.Mode current = display.getMode();
            modes.begin(current.getPhysicalWidth(), current.getPhysicalHeight(), current.getModeId());
            for (Display.Mode candidate : display.getSupportedModes()) {
                modes.consider(candidate.getModeId(), candidate.getPhysicalWidth(),
                        candidate.getPhysicalHeight(), candidate.getRefreshRate());
            }
        }
        if (interactive) boostTask.run();
        else setPreference(0, 0f);
    }

    private void setPreference(int modeId, float rate) {
        WindowManager.LayoutParams attributes = activity.getWindow().getAttributes();
        if (attributes.preferredDisplayModeId != modeId
                || Math.abs(attributes.preferredRefreshRate - rate) > 0.01f) {
            attributes.preferredDisplayModeId = modeId;
            attributes.preferredRefreshRate = rate;
            activity.getWindow().setAttributes(attributes);
        }
        if (Build.VERSION.SDK_INT >= 35 && Float.compare(requestedRate, rate) != 0) {
            content.setRequestedFrameRate(rate > 0f
                    ? rate : View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
        requestedRate = rate;
    }

    @Override public void onDisplayAdded(int id) { refresh(); }
    @Override public void onDisplayRemoved(int id) { if (id == displayId) refresh(); }
    @Override public void onDisplayChanged(int id) {
        Display current = content.getDisplay();
        if (current != null && current.getDisplayId() == id) refresh();
    }
    @Override public void onViewAttachedToWindow(View view) {
        requestedRate = Float.NaN;
        refresh();
    }
    @Override public void onViewDetachedFromWindow(View view) {
        // A detached view may never receive the final UP or CANCEL.
        input.pause();
        proximity.exited();
        idle.clear();
        main.removeCallbacks(idleTask);
        main.removeCallbacks(refreshTask);
        main.removeCallbacks(boostTask);
        modes.clear();
        releasePreference();
        requestedRate = Float.NaN;
    }
}
