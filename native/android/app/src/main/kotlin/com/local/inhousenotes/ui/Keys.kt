package com.local.inhousenotes.ui

import android.view.KeyEvent

/** `KeyEvent` → the DOM's `key` and `code`. */
object Keys {
    private val special = mapOf(
        KeyEvent.KEYCODE_ENTER to ("Enter" to "Enter"), KeyEvent.KEYCODE_NUMPAD_ENTER to ("Enter" to "NumpadEnter"), KeyEvent.KEYCODE_ESCAPE to ("Escape" to "Escape"),
        KeyEvent.KEYCODE_TAB to ("Tab" to "Tab"), KeyEvent.KEYCODE_SPACE to (" " to "Space"), KeyEvent.KEYCODE_DEL to ("Backspace" to "Backspace"),
        KeyEvent.KEYCODE_FORWARD_DEL to ("Delete" to "Delete"), KeyEvent.KEYCODE_INSERT to ("Insert" to "Insert"),
        KeyEvent.KEYCODE_DPAD_LEFT to ("ArrowLeft" to "ArrowLeft"), KeyEvent.KEYCODE_DPAD_RIGHT to ("ArrowRight" to "ArrowRight"),
        KeyEvent.KEYCODE_DPAD_UP to ("ArrowUp" to "ArrowUp"), KeyEvent.KEYCODE_DPAD_DOWN to ("ArrowDown" to "ArrowDown"), KeyEvent.KEYCODE_DPAD_CENTER to ("Enter" to "Enter"),
        KeyEvent.KEYCODE_MOVE_HOME to ("Home" to "Home"), KeyEvent.KEYCODE_MOVE_END to ("End" to "End"),
        KeyEvent.KEYCODE_PAGE_UP to ("PageUp" to "PageUp"), KeyEvent.KEYCODE_PAGE_DOWN to ("PageDown" to "PageDown"),
        KeyEvent.KEYCODE_SHIFT_LEFT to ("Shift" to "ShiftLeft"), KeyEvent.KEYCODE_SHIFT_RIGHT to ("Shift" to "ShiftRight"),
        KeyEvent.KEYCODE_CTRL_LEFT to ("Control" to "ControlLeft"), KeyEvent.KEYCODE_CTRL_RIGHT to ("Control" to "ControlRight"),
        KeyEvent.KEYCODE_ALT_LEFT to ("Alt" to "AltLeft"), KeyEvent.KEYCODE_ALT_RIGHT to ("AltGraph" to "AltRight"),
        KeyEvent.KEYCODE_META_LEFT to ("Meta" to "MetaLeft"), KeyEvent.KEYCODE_META_RIGHT to ("Meta" to "MetaRight"),
        KeyEvent.KEYCODE_CAPS_LOCK to ("CapsLock" to "CapsLock"), KeyEvent.KEYCODE_MENU to ("ContextMenu" to "ContextMenu"),
    )
    private val codes = mapOf(
        KeyEvent.KEYCODE_MINUS to "Minus", KeyEvent.KEYCODE_EQUALS to "Equal", KeyEvent.KEYCODE_LEFT_BRACKET to "BracketLeft", KeyEvent.KEYCODE_RIGHT_BRACKET to "BracketRight",
        KeyEvent.KEYCODE_BACKSLASH to "Backslash", KeyEvent.KEYCODE_SEMICOLON to "Semicolon", KeyEvent.KEYCODE_APOSTROPHE to "Quote", KeyEvent.KEYCODE_GRAVE to "Backquote",
        KeyEvent.KEYCODE_COMMA to "Comma", KeyEvent.KEYCODE_PERIOD to "Period", KeyEvent.KEYCODE_SLASH to "Slash",
        KeyEvent.KEYCODE_NUMPAD_ADD to "NumpadAdd", KeyEvent.KEYCODE_NUMPAD_SUBTRACT to "NumpadSubtract", KeyEvent.KEYCODE_NUMPAD_MULTIPLY to "NumpadMultiply", KeyEvent.KEYCODE_NUMPAD_DIVIDE to "NumpadDivide",
    )

    /** null: not a key a page would see (volume, media, Back…). */
    fun map(e: KeyEvent): Pair<String, String>? {
        val k = e.keyCode
        special[k]?.let { return it }
        if (k in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12) return "F${k - KeyEvent.KEYCODE_F1 + 1}".let { it to it }
        val code = when (k) {
            in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> "Key${'A' + (k - KeyEvent.KEYCODE_A)}"
            in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> "Digit${k - KeyEvent.KEYCODE_0}"
            in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 -> "Numpad${k - KeyEvent.KEYCODE_NUMPAD_0}"
            else -> codes[k] ?: return null
        }
        // The character without Ctrl/Alt/Meta, as browsers report shortcuts.
        val c = e.getUnicodeChar(e.metaState and (KeyEvent.META_CTRL_MASK or KeyEvent.META_ALT_MASK or KeyEvent.META_META_MASK).inv())
        if (c == 0) return null
        return (if (c and android.view.KeyCharacterMap.COMBINING_ACCENT != 0) "Dead" else String(Character.toChars(c))) to code
    }
    fun meta(e: KeyEvent) = Pointers.mods(e.metaState) or if (e.repeatCount > 0) 32 else 0
}
