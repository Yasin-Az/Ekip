package io.github.yasinaz.ekip.util

/**
 * Pure-Kotlin strict URL validator & link extractor for chat messages.
 *
 * Accepts only `http://` and `https://` URLs with a valid host and zero whitespace,
 * control characters, or Unicode bidirectional override characters.
 * Rejects `file://`, `javascript:`, `content://`, `intent://`, `data:`, etc.
 */
object SafeUrlValidator {

    private val URL_CANDIDATE = Regex("""[A-Za-z][A-Za-z0-9+.\-]*://[^\s<>"'\]\)]+""")
    private val TRAILING_PUNCT = charArrayOf('.', ',', ';', ':', '!', '?', ')')

    data class TextSegment(
        val text: String,
        val safeUrl: String? = null
    )

    fun isSafeHttpUrl(raw: String): Boolean {
        if (raw.isEmpty() || raw.length > 2048) return false
        for (ch in raw) {
            if (ch.isWhitespace() || ch.isISOControl() || isDangerousBidi(ch)) {
                return false
            }
        }
        val lower = raw.lowercase()
        val afterScheme = when {
            lower.startsWith("https://") -> raw.substring(8)
            lower.startsWith("http://") -> raw.substring(7)
            else -> return false
        }
        if (afterScheme.isEmpty()) return false

        val authority = afterScheme
            .substringBefore('/')
            .substringBefore('?')
            .substringBefore('#')

        // Disallow userinfo spoofing (e.g., https://trusted.com@evil.com)
        if (authority.isEmpty() || '@' in authority) return false

        val host = if (authority.startsWith("[")) {
            val end = authority.indexOf(']')
            if (end <= 1) return false
            authority.substring(1, end)
        } else {
            authority.substringBefore(':')
        }

        if (host.isEmpty()) return false
        if (host.startsWith('.') || host.endsWith('.')) return false
        if (host.contains("..")) return false

        // Port check if present
        val afterHost = if (authority.startsWith("[")) {
            authority.substringAfter(']', "")
        } else {
            authority.substringAfter(host, "")
        }
        if (afterHost.isNotEmpty()) {
            if (!afterHost.startsWith(':')) return false
            val portStr = afterHost.substring(1)
            val port = portStr.toIntOrNull() ?: return false
            if (port !in 1..65535) return false
        }

        return true
    }

    fun sanitizeLink(raw: String): String? {
        val trimmed = raw.trimEnd(*TRAILING_PUNCT)
        return trimmed.takeIf { isSafeHttpUrl(it) }
    }

    fun splitIntoSegments(text: String): List<TextSegment> {
        if (text.isEmpty()) return emptyList()
        val segments = mutableListOf<TextSegment>()
        var cursor = 0
        for (match in URL_CANDIDATE.findAll(text)) {
            if (match.range.first > cursor) {
                segments += TextSegment(text.substring(cursor, match.range.first))
            }
            val raw = match.value
            val clean = raw.trimEnd(*TRAILING_PUNCT)
            val trailing = raw.substring(clean.length)
            if (isSafeHttpUrl(clean)) {
                segments += TextSegment(clean, safeUrl = clean)
            } else {
                segments += TextSegment(clean)
            }
            if (trailing.isNotEmpty()) {
                segments += TextSegment(trailing)
            }
            cursor = match.range.last + 1
        }
        if (cursor < text.length) {
            segments += TextSegment(text.substring(cursor))
        }
        return segments
    }

    private fun isDangerousBidi(ch: Char): Boolean {
        return ch in '\u202A'..'\u202E' ||
            ch in '\u2066'..'\u2069' ||
            ch == '\u200E' || ch == '\u200F' || ch == '\u061C'
    }
}
