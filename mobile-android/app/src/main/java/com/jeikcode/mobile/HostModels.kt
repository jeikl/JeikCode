package com.jeikcode.mobile

import java.net.URI
import java.net.URLEncoder
import java.nio.charset.StandardCharsets

data class HostEntry(
    val id: String,
    val label: String,
    val url: String,
    val lastUsedAt: Long,
)

data class ParsedTarget(
    val baseUrl: String,
    val token: String?,
)

object HostModels {
    fun splitUrlAndToken(raw: String): ParsedTarget? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.any { it.isWhitespace() }) {
            return null
        }

        val withScheme = if (trimmed.contains("://")) {
            trimmed
        } else {
            val hostCandidate = extractBareHost(trimmed) ?: return null
            val scheme = if (isPrivateOrLocalHost(hostCandidate)) "http" else "https"
            "$scheme://$trimmed"
        }

        val uri = runCatching { URI(withScheme) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme != "http" && scheme != "https") return null
        if (!uri.userInfo.isNullOrEmpty()) return null
        val host = uri.host?.takeIf { it.isNotBlank() } ?: return null
        if (uri.port != -1 && (uri.port < 1 || uri.port > 65535)) return null

        val extractedToken = extractQueryParam(uri.rawQuery, "token")
        val remainingQuery = stripQueryParam(uri.rawQuery, "token")

        val rawPath = uri.rawPath ?: ""
        val cleanPath = when {
            rawPath.isEmpty() || rawPath == "/" -> ""
            rawPath.endsWith("/") -> rawPath.trimEnd('/')
            else -> rawPath
        }

        val portPart = when {
            uri.port == -1 -> ""
            scheme == "http" && uri.port == 80 -> ""
            scheme == "https" && uri.port == 443 -> ""
            else -> ":${uri.port}"
        }
        val formattedHost = if (host.contains(":") && !host.startsWith("[")) "[$host]" else host
        val queryPart = if (remainingQuery.isNullOrEmpty()) "" else "?$remainingQuery"

        return ParsedTarget(
            baseUrl = "$scheme://$formattedHost$portPart$cleanPath$queryPart",
            token = extractedToken?.takeIf { it.isNotBlank() },
        )
    }

    fun normalizeServerUrl(raw: String): String? = splitUrlAndToken(raw)?.baseUrl

    fun parseQrPayload(raw: String): ParsedTarget? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
            val urlField = extractJsonStringField(trimmed, "url") ?: return null
            val tokenField = extractJsonStringField(trimmed, "token")?.takeIf { it.isNotBlank() }
            val parsed = splitUrlAndToken(urlField) ?: return null
            return ParsedTarget(
                baseUrl = parsed.baseUrl,
                token = tokenField ?: parsed.token,
            )
        }
        return splitUrlAndToken(trimmed)
    }

    fun buildEntryUrl(baseUrl: String, token: String?): String {
        val cleanToken = token?.trim().orEmpty()
        if (cleanToken.isEmpty()) return baseUrl
        val encoded = URLEncoder.encode(cleanToken, StandardCharsets.UTF_8.name())
        val sep = if (baseUrl.contains("?")) "&" else "?"
        return "$baseUrl${sep}token=$encoded"
    }

    fun isSameOrigin(targetUrl: String, baseUrl: String): Boolean {
        val target = runCatching { URI(targetUrl) }.getOrNull() ?: return false
        val base = runCatching { URI(baseUrl) }.getOrNull() ?: return false
        val ts = target.scheme?.lowercase() ?: return false
        val bs = base.scheme?.lowercase() ?: return false
        val th = target.host?.lowercase() ?: return false
        val bh = base.host?.lowercase() ?: return false
        return ts == bs && th == bh && effectivePort(target) == effectivePort(base)
    }

    fun isPrivateOrLocalHost(rawHost: String): Boolean {
        val host = rawHost.trim().trimStart('[').trimEnd(']').lowercase()
        if (host.isEmpty()) return false
        if (host == "localhost" || host == "::1" || host.endsWith(".localhost") || host.endsWith(".local")) {
            return true
        }
        if (host.startsWith("fc") || host.startsWith("fd") || host.startsWith("fe80:")) {
            return true
        }
        val parts = host.split('.')
        if (parts.size == 4 && parts.all { it.toIntOrNull() in 0..255 }) {
            val a = parts[0].toInt()
            val b = parts[1].toInt()
            return when {
                a == 10 -> true
                a == 127 -> true
                a == 192 && b == 168 -> true
                a == 172 && b in 16..31 -> true
                a == 169 && b == 254 -> true
                // Carrier-grade NAT / Tailscale (100.64.0.0/10)
                a == 100 && b in 64..127 -> true
                else -> false
            }
        }
        return false
    }

    fun defaultLabelForUrl(baseUrl: String): String {
        val uri = runCatching { URI(baseUrl) }.getOrNull() ?: return baseUrl
        val host = uri.host ?: return baseUrl
        return if (uri.port != -1) "$host:${uri.port}" else host
    }

    private fun extractBareHost(value: String): String? {
        val authority = value.substringBefore('/').substringBefore('?').substringBefore('#')
        if (authority.isEmpty() || authority.contains('@')) return null
        return if (authority.startsWith("[")) {
            val end = authority.indexOf(']')
            if (end <= 1) null else authority.substring(1, end)
        } else {
            authority.substringBefore(':').takeIf { it.isNotBlank() }
        }
    }

    private fun effectivePort(uri: URI): Int {
        if (uri.port != -1) return uri.port
        return when (uri.scheme?.lowercase()) {
            "https" -> 443
            "http" -> 80
            else -> -1
        }
    }

    private fun extractQueryParam(rawQuery: String?, name: String): String? {
        if (rawQuery.isNullOrEmpty()) return null
        val prefix = "$name="
        for (pair in rawQuery.split('&')) {
            if (pair.startsWith(prefix)) {
                val value = pair.substring(prefix.length)
                return runCatching {
                    java.net.URLDecoder.decode(value, StandardCharsets.UTF_8.name())
                }.getOrDefault(value)
            }
        }
        return null
    }

    private fun stripQueryParam(rawQuery: String?, name: String): String? {
        if (rawQuery.isNullOrEmpty()) return null
        val prefix = "$name="
        val kept = rawQuery.split('&').filter { it.isNotEmpty() && !it.startsWith(prefix) }
        return if (kept.isEmpty()) null else kept.joinToString("&")
    }

    private fun extractJsonStringField(json: String, field: String): String? {
        val pattern = Regex(""""${Regex.escape(field)}"\s*:\s*"((?:\\.|[^"\\])*)"""")
        val match = pattern.find(json) ?: return null
        val raw = match.groupValues[1]
        return buildString(raw.length) {
            var i = 0
            while (i < raw.length) {
                val ch = raw[i]
                if (ch == '\\' && i + 1 < raw.length) {
                    val next = raw[i + 1]
                    when (next) {
                        '"', '\\', '/' -> append(next)
                        'n' -> append('\n')
                        'r' -> append('\r')
                        't' -> append('\t')
                        'u' -> {
                            if (i + 5 < raw.length) {
                                val hex = raw.substring(i + 2, i + 6)
                                hex.toIntOrNull(16)?.let { append(it.toChar()) }
                                i += 4
                            }
                        }
                        else -> append(next)
                    }
                    i += 2
                } else {
                    append(ch)
                    i += 1
                }
            }
        }
    }
}
