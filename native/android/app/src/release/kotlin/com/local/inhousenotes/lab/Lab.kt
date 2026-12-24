package com.local.inhousenotes.lab

import android.content.Context
import android.content.Intent
import okhttp3.OkHttpClient

/** What only test builds have; a release answers nothing here (see src/demo). */
internal object Lab {
    fun open(@Suppress("UNUSED_PARAMETER") context: Context, @Suppress("UNUSED_PARAMETER") intent: Intent?) {}
    fun client(b: OkHttpClient.Builder): OkHttpClient.Builder = b
    fun grant(): String? = null
    fun frame(@Suppress("UNUSED_PARAMETER") vsync: Long, @Suppress("UNUSED_PARAMETER") work: Long, @Suppress("UNUSED_PARAMETER") cpu: Long, @Suppress("UNUSED_PARAMETER") more: Boolean) {}
    fun drew(@Suppress("UNUSED_PARAMETER") work: Long, @Suppress("UNUSED_PARAMETER") cpu: Long) {}
    fun cpu() = 0L
    fun off(@Suppress("UNUSED_PARAMETER") what: String) = false
    fun drawn() {}
    fun keeps(@Suppress("UNUSED_PARAMETER") f: () -> String) {}
    fun layers(@Suppress("UNUSED_PARAMETER") n: Int) {}
    const val INPUT = 0; const val CORE = 1; const val CANVAS = 3; const val LAYERS = 4; const val FRONT = 5
    fun part(@Suppress("UNUSED_PARAMETER") k: Int, @Suppress("UNUSED_PARAMETER") ns: Long) {}
    fun pen() {}
    fun ink() {}
}
