package app.versoreader.shared.core

import java.net.InetAddress
import java.net.UnknownHostException
import kotlin.test.Test
import kotlin.test.assertEquals

class AndroidLocalNetworkTest {
    /** Literal addresses parse without a lookup; names come from the table. */
    private fun lookUp(host: String): Array<InetAddress> = when {
        host == "nas" -> arrayOf(InetAddress.getByName("192.168.1.9"))
        host == "books.example.com" -> arrayOf(InetAddress.getByName("93.184.216.34"))
        host.all { it.isDigit() || it == '.' } || ':' in host -> arrayOf(InetAddress.getByName(host))
        else -> throw UnknownHostException(host)
    }

    @Test
    fun onlyServersOnALocalNetworkNeedThePermission() {
        val cases = mapOf(
            "192.168.1.5:8001" to true,
            "http://10.0.2.2:8001/path" to true,
            "https://172.16.0.1" to true,
            "169.254.3.4" to true,
            "100.101.102.103" to true,
            "http://[fd12::1]:8001" to true,
            "fe80::1" to true,
            "http://user@NAS:80" to true,
            "storyteller.local." to true,
            "https://books.example.com" to false,
            "http://127.0.0.1:8001" to false,
            "localhost:8001" to false,
            "100.128.0.1" to false,
            "http://unknown.example" to false,
            "" to false,
        )
        for ((address, local) in cases) assertEquals(local, isLocalServer(address, ::lookUp), address)
    }
}
