package com.jeikcode.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HostModelsTest {
    @Test
    fun normalizeServerUrlHandlesSchemesAndPrivateDefaults() {
        assertEquals("http://192.168.1.10:13457", HostModels.normalizeServerUrl("192.168.1.10:13457"))
        assertEquals("http://100.64.1.2:13457", HostModels.normalizeServerUrl("100.64.1.2:13457/"))
        assertEquals("http://localhost:13457", HostModels.normalizeServerUrl("localhost:13457"))
        assertEquals("https://code.example.com", HostModels.normalizeServerUrl("code.example.com/"))
        assertEquals("https://code.example.com/ui", HostModels.normalizeServerUrl("https://code.example.com/ui/"))
        assertEquals("https://code.example.com", HostModels.normalizeServerUrl("https://code.example.com:443"))
        assertEquals("http://192.168.1.10", HostModels.normalizeServerUrl("http://192.168.1.10:80"))
    }

    @Test
    fun normalizeServerUrlRejectsUnsafeOrInvalidInputs() {
        assertNull(HostModels.normalizeServerUrl(""))
        assertNull(HostModels.normalizeServerUrl("javascript:alert(1)"))
        assertNull(HostModels.normalizeServerUrl("file:///etc/passwd"))
        assertNull(HostModels.normalizeServerUrl("https://user:pass@example.com"))
        assertNull(HostModels.normalizeServerUrl("http://example.com:99999"))
        assertNull(HostModels.normalizeServerUrl("http://exa mple.com"))
    }

    @Test
    fun splitUrlAndTokenExtractsTokenWithoutSavingItInBaseUrl() {
        val parsed = HostModels.splitUrlAndToken("http://192.168.1.10:13457/?token=abc%2B123&desktop=0")
        assertEquals("http://192.168.1.10:13457?desktop=0", parsed?.baseUrl)
        assertEquals("abc+123", parsed?.token)
    }

    @Test
    fun parseQrPayloadSupportsJsonAndUrl() {
        val json = HostModels.parseQrPayload("""{"url":"https://box.ts.net:13457/","token":"s3cr3t"}""")
        assertEquals("https://box.ts.net:13457", json?.baseUrl)
        assertEquals("s3cr3t", json?.token)

        val direct = HostModels.parseQrPayload("http://192.168.2.5:13457/?token=tok")
        assertEquals("http://192.168.2.5:13457", direct?.baseUrl)
        assertEquals("tok", direct?.token)
    }

    @Test
    fun buildEntryUrlEncodesTokenSafely() {
        assertEquals(
            "http://192.168.1.10:13457?token=a%2Bb+c".replace("+", "%20"),
            HostModels.buildEntryUrl("http://192.168.1.10:13457", "a+b c").replace("+", "%20"),
        )
        assertEquals(
            "https://example.com?foo=1&token=xyz",
            HostModels.buildEntryUrl("https://example.com?foo=1", "xyz"),
        )
        assertEquals(
            "https://example.com",
            HostModels.buildEntryUrl("https://example.com", null),
        )
    }

    @Test
    fun privateHostDetectionAndOriginCheck() {
        assertTrue(HostModels.isPrivateOrLocalHost("localhost"))
        assertTrue(HostModels.isPrivateOrLocalHost("192.168.1.2"))
        assertTrue(HostModels.isPrivateOrLocalHost("10.144.144.1"))
        assertTrue(HostModels.isPrivateOrLocalHost("100.100.100.100"))
        assertTrue(HostModels.isPrivateOrLocalHost("172.16.0.5"))
        assertFalse(HostModels.isPrivateOrLocalHost("172.32.0.5"))
        assertFalse(HostModels.isPrivateOrLocalHost("example.com"))
        assertTrue(HostModels.isSameOrigin("https://example.com:443/chat", "https://example.com"))
        assertFalse(HostModels.isSameOrigin("https://evil.com/chat", "https://example.com"))
    }
}
