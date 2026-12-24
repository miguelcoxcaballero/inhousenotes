package com.local.inhousenotes.services

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper

/** Tells changes of `navigator.onLine` on the UI thread. */
class Connectivity(context: Context, private val changed: (Boolean) -> Unit) : ConnectivityManager.NetworkCallback() {
    private val manager = context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    private val main = Handler(Looper.getMainLooper())
    private val networks = HashSet<Network>()
    private var told = online(context)
    private var running = false

    fun start() {
        if (running) return
        running = true
        manager.registerNetworkCallback(NetworkRequest.Builder().addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build(), this)
        tell()
    }
    fun stop() { if (running) { running = false; networks.clear(); manager.unregisterNetworkCallback(this) } }

    override fun onAvailable(network: Network) { main.post { networks += network; tell() } }
    override fun onLost(network: Network) { main.post { networks -= network; tell() } }
    private fun tell() { if (!running) return; val now = networks.isNotEmpty() || online(manager); if (now != told) { told = now; changed(now) } }

    companion object {
        fun online(context: Context) = online(context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager)
        private fun online(m: ConnectivityManager) = m.getNetworkCapabilities(m.activeNetwork)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true
    }
}
