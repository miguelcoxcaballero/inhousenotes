package com.local.inhousenotes.core

/** Implemented here, called from Rust on any thread (docs/native/CONTRACTS.md §3). No method may block. */
interface Platform {
    fun wake()
    fun request(req: Int, op: Int, args: ByteArray)
    fun intl(op: Int, input: String): String
    fun log(level: Int, text: String)
}
