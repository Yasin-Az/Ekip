package io.github.yasinaz.ekip.util

/**
 * Pure-Kotlin helper matching `ekip-core::protocol::room_code::parse_invite_qr` so invite QR
 * parsing can also be unit-tested on the JVM without loading native JNI libraries.
 *
 * Never log parsed Room Key strings.
 */
object InviteQrParser {

    data class ParsedInvite(
        val roomCode: String? = null,
        val roomKey: String? = null
    )

    private const val ROOM_CODE_PREFIX = "ekip1:"
    private const val ROOM_KEY_PREFIX = "ekipk1:"
    private const val ROOM_KEY_B64_LEN = 43
    private val B64URL_REGEX = Regex("^[A-Za-z0-9\\-_]{43}$")

    fun formatInvite(roomCode: String, roomKey: String?): String {
        val cleanCode = roomCode.trim()
        val cleanKey = roomKey?.trim()?.takeIf { it.isNotEmpty() }
        return if (cleanKey != null) "$cleanCode#$cleanKey" else cleanCode
    }

    fun parse(raw: String): ParsedInvite? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null

        val hashIdx = trimmed.indexOf('#')
        if (hashIdx >= 0) {
            val codePart = trimmed.substring(0, hashIdx).trim()
            val keyPart = trimmed.substring(hashIdx + 1).trim()
            if (codePart.isEmpty() || keyPart.isEmpty() || '#' in keyPart) return null
            if (!isPlausibleRoomCode(codePart) || !isPlausibleRoomKey(keyPart)) return null
            return ParsedInvite(roomCode = codePart, roomKey = keyPart)
        }

        if (trimmed.startsWith(ROOM_KEY_PREFIX)) {
            return if (isPlausibleRoomKey(trimmed)) ParsedInvite(roomKey = trimmed) else null
        }

        return if (isPlausibleRoomCode(trimmed)) ParsedInvite(roomCode = trimmed) else null
    }

    private fun isPlausibleRoomKey(raw: String): Boolean {
        if (!raw.startsWith(ROOM_KEY_PREFIX)) return false
        val body = raw.removePrefix(ROOM_KEY_PREFIX)
        return body.length == ROOM_KEY_B64_LEN && B64URL_REGEX.matches(body)
    }

    private fun isPlausibleRoomCode(raw: String): Boolean {
        if (!raw.startsWith(ROOM_CODE_PREFIX)) return false
        val body = raw.removePrefix(ROOM_CODE_PREFIX)
        if (body.isEmpty() || body.any { it.isWhitespace() }) return false
        val parts = body.split('@')
        if (parts.size > 2) return false
        if (parts[0].isEmpty()) return false
        if (parts.size == 2 && parts[1].isEmpty()) return false
        return true
    }
}
