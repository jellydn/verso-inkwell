package app.versoreader.shared.core

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.UnknownHostException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Android 17 asks before an app may reach devices on the local network. */
fun interface LocalNetworkAccess {
    /**
     * Asks for the permission if the server at [address] needs it; false when it
     * does and it isn't held. The request is worth sending either way: a VPN's
     * addresses can look local and need no permission.
     */
    suspend fun ensure(address: String?): Boolean
}

private const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"
private const val FIRST_SDK = 37

/**
 * [LocalNetworkAccess] through the activity it is attached to, so only people
 * with a server at home ever see the prompt. With no activity it doesn't ask.
 */
class AndroidLocalNetwork(context: Context) : LocalNetworkAccess {
    private val context = context.applicationContext
    private var owner: Any? = null
    private var launcher: ((String) -> Unit)? = null
    private var pending: CompletableDeferred<Boolean>? = null

    /** The activity registers its permission launcher here before it is started. */
    fun attach(owner: Any, launch: (String) -> Unit) {
        this.owner = owner
        launcher = launch
    }

    fun detach(owner: Any) {
        if (this.owner === owner) {
            this.owner = null
            launcher = null
        }
    }

    /** The activity forwards the prompt's answer here. */
    fun onResult(granted: Boolean) {
        pending?.complete(granted)
        pending = null
    }

    override suspend fun ensure(address: String?): Boolean {
        if (Build.VERSION.SDK_INT < FIRST_SDK || address == null) return true
        if (held()) return true
        if (!withContext(Dispatchers.IO) { isLocalServer(address) }) return true
        return withContext(Dispatchers.Main.immediate) { ask() }
    }

    private suspend fun ask(): Boolean {
        if (held()) return true
        pending?.let { return it.await() }
        val launch = launcher ?: return false
        val answer = CompletableDeferred<Boolean>()
        pending = answer
        try {
            launch(PERMISSION)
        } catch (e: Exception) {
            VersoLog.e("LocalNetwork", "asking failed: $e")
            onResult(false)
        }
        return answer.await()
    }

    private fun held() = context.checkSelfPermission(PERMISSION) == PackageManager.PERMISSION_GRANTED
}

/** The host of a typed server address, with or without a scheme. */
internal fun hostOf(address: String): String {
    val authority = address.trim().substringAfter("://").takeWhile { it !in "/?#" }.substringAfterLast('@')
    val host = when {
        authority.startsWith("[") -> authority.drop(1).substringBefore(']')
        // More than one colon: a bare IPv6 address.
        authority.count { it == ':' } > 1 -> authority
        else -> authority.substringBefore(':')
    }
    return host.trimEnd('.').lowercase()
}

/** Whether the server's name or any of its addresses is on a local network. Looks the name up. */
internal fun isLocalServer(
    address: String,
    lookUp: (String) -> Array<InetAddress> = InetAddress::getAllByName,
): Boolean {
    val host = hostOf(address)
    if (host.isEmpty() || host == "localhost") return false
    // Looking up an mDNS name needs the permission itself.
    if (host.endsWith(".local")) return true
    return try {
        lookUp(host).any(::isLocalAddress)
    } catch (_: UnknownHostException) {
        false
    } catch (_: SecurityException) {
        false
    }
}

private fun isLocalAddress(address: InetAddress): Boolean {
    if (address.isLoopbackAddress) return false
    if (address.isSiteLocalAddress || address.isLinkLocalAddress || address.isMulticastAddress) return true
    val bytes = address.address
    val first = bytes[0].toInt() and 0xff
    return when (address) {
        // Carrier-grade NAT, 100.64.0.0/10.
        is Inet4Address -> first == 100 && (bytes[1].toInt() and 0xc0) == 0x40
        // Unique local, fc00::/7.
        is Inet6Address -> (first and 0xfe) == 0xfc
        else -> false
    }
}
