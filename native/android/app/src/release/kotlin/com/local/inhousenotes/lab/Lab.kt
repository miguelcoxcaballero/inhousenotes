package com.local.inhousenotes.lab

import android.content.Context
import android.content.Intent
import okhttp3.OkHttpClient

/** What only test builds have; a release answers nothing here (see src/demo). */
internal object Lab {
    fun open(@Suppress("UNUSED_PARAMETER") context: Context, @Suppress("UNUSED_PARAMETER") intent: Intent?) {}
    fun client(b: OkHttpClient.Builder): OkHttpClient.Builder = b
    fun grant(): String? = null
    fun frame(@Suppress("UNUSED_PARAMETER") vsync: Long, @Suppress("UNUSED_PARAMETER") work: Long, @Suppress("UNUSED_PARAMETER") more: Boolean) {}
    fun drew(@Suppress("UNUSED_PARAMETER") work: Long) {}
    fun pen() {}
    fun ink() {}
}
