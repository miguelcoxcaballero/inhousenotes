package com.local.inhousenotes.render

import java.nio.ByteBuffer

/** Command bytes of `ihn-core::render::cmd::op`; a unit test reads the Rust table and compares. */
internal object Cmd {
    const val CREATE = 1; const val BIND = 2; const val DROP = 3; const val WIDTH = 4; const val HEIGHT = 5; const val CTX = 6
    const val SELECT = 7; const val SAVE = 8; const val RESTORE = 9; const val SET_TRANSFORM = 10; const val SCALE = 11
    const val TRANSLATE = 12; const val ROTATE = 13; const val FILL_STYLE = 14; const val STROKE_STYLE = 15; const val LINE_WIDTH = 16
    const val LINE_CAP = 17; const val LINE_JOIN = 18; const val GLOBAL_ALPHA = 19; const val COMPOSITE = 20; const val LINE_DASH = 21
    const val BEGIN_PATH = 22; const val MOVE_TO = 23; const val LINE_TO = 24; const val BEZIER_TO = 25; const val QUAD_TO = 26
    const val ARC = 27; const val ROUND_RECT = 28; const val RECT = 29; const val CLIP = 30; const val STROKE = 31; const val FILL = 32
    const val CLEAR_RECT = 33; const val FILL_RECT = 34; const val STROKE_RECT = 35; const val DRAW_IMAGE = 36; const val PATH_BEGIN = 37
    const val PATH_END = 38; const val STROKE_PATH = 39; const val PATH_DROP = 40; const val FILTER = 41; const val SHADOW_COLOR = 42
    const val SHADOW_BLUR = 43; const val RADIAL_FILL = 44; const val TO_DATA_URL = 45; const val TO_BLOB = 46; const val IMAGE_URL = 47
    const val IMAGE_BLOB = 48; const val IMAGE_DROP = 49; const val FONT = 50; const val TEXT_ALIGN = 51; const val TEXT_BASELINE = 52
    const val FILL_TEXT = 53; const val READ_PIXELS = 54; const val FILL_PATH = 55; const val CLOSE_PATH = 56; const val ASYNC_DATA_URL = 57

    /** Bytes of the arguments; -1: variable. */
    private val FIXED = IntArray(58) { -1 }.also { t ->
        fun set(n: Int, vararg ops: Int) = ops.forEach { t[it] = n }
        set(0, SAVE, RESTORE, BEGIN_PATH, CLIP, STROKE, FILL, PATH_END, CLOSE_PATH)
        set(1, LINE_CAP, LINE_JOIN, COMPOSITE)
        set(4, DROP, SELECT, PATH_BEGIN, STROKE_PATH, PATH_DROP, IMAGE_DROP, FILL_PATH)
        set(5, CTX)
        set(8, BIND, WIDTH, HEIGHT, ROTATE, LINE_WIDTH, GLOBAL_ALPHA, SHADOW_BLUR)
        set(12, IMAGE_BLOB)
        set(16, SCALE, TRANSLATE, MOVE_TO, LINE_TO)
        set(32, QUAD_TO, RECT, CLEAR_RECT, FILL_RECT, STROKE_RECT, READ_PIXELS)
        set(40, ARC, ROUND_RECT)
        set(48, SET_TRANSFORM, BEZIER_TO)
    }

    /** The position after the arguments that start at `p`. */
    fun skip(b: ByteBuffer, op: Int, p: Int): Int {
        val fixed = if (op in 1 until FIXED.size) FIXED[op] else error("ihn: canvas command $op at $p")
        if (fixed >= 0) return p + fixed
        return when (op) {
            CREATE -> p + if (b.get(p + 4).toInt() == 0) 5 else 13
            FILL_STYLE, STROKE_STYLE, FILTER, SHADOW_COLOR, FONT, TEXT_ALIGN, TEXT_BASELINE -> p + 4 + b.getInt(p)
            LINE_DASH -> p + 1 + 8 * (b.get(p).toInt() and 255)
            DRAW_IMAGE -> p + 6 + 8 * (b.get(p + 5).toInt() and 255)
            RADIAL_FILL -> {
                var q = p + 49
                repeat(b.get(p + 48).toInt() and 255) { q += 12 + b.getInt(q + 8) }
                q
            }
            TO_DATA_URL, TO_BLOB, ASYNC_DATA_URL -> p + 20 + b.getInt(p + 8)
            IMAGE_URL -> p + 12 + b.getInt(p + 8)
            FILL_TEXT -> p + 20 + b.getInt(p)
            else -> error("ihn: canvas command $op at $p")
        }
    }
}
