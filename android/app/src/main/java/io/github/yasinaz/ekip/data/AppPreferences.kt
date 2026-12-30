package io.github.yasinaz.ekip.data

import android.content.Context
import uniffi.ekip_android.AndroidBannedPeer
import uniffi.ekip_android.AndroidBitratePreset
import uniffi.ekip_android.AndroidPeerAudioPref
import uniffi.ekip_android.AndroidSpatialAudioMode
import uniffi.ekip_android.AndroidTrustedPeer

enum class EkipThemeId(val label: String) {
    NORDIC_FROST("Nordic Frost"),
    MIDNIGHT_VIOLET("Midnight Violet"),
    PURE_BLACK("Pure Black"),
    DAYLIGHT("Daylight")
}

data class NonSecretSettings(
    val displayName: String = "",
    val themeId: EkipThemeId = EkipThemeId.NORDIC_FROST,
    val bitratePreset: AndroidBitratePreset = AndroidBitratePreset.HIGH,
    val spatialMode: AndroidSpatialAudioMode = AndroidSpatialAudioMode.OFF,
    val quietMicBoost: Boolean = false,
    val trafficMasking: Boolean = false,
    val relayOnly: Boolean = false,
    val customRelayUrl: String = "",
    val rememberRoomKey: Boolean = false,
    val recentEkipIds: List<String> = emptyList()
)

/**
 * Stores non-secret user preferences separately from [KeystoreSecretStore].
 */
class AppPreferences(context: Context) {

    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun load(): NonSecretSettings {
        val theme = prefs.getString(KEY_THEME, EkipThemeId.NORDIC_FROST.name)
            ?.let { runCatching { EkipThemeId.valueOf(it) }.getOrNull() }
            ?: EkipThemeId.NORDIC_FROST
        val bitrate = prefs.getString(KEY_BITRATE, AndroidBitratePreset.HIGH.name)
            ?.let { runCatching { AndroidBitratePreset.valueOf(it) }.getOrNull() }
            ?: AndroidBitratePreset.HIGH
        val spatial = prefs.getString(KEY_SPATIAL, AndroidSpatialAudioMode.OFF.name)
            ?.let { runCatching { AndroidSpatialAudioMode.valueOf(it) }.getOrNull() }
            ?: AndroidSpatialAudioMode.OFF
        val recents = prefs.getString(KEY_RECENTS, "")
            .orEmpty()
            .split('\n')
            .map { it.trim() }
            .filter { it.isNotEmpty() }

        return NonSecretSettings(
            displayName = prefs.getString(KEY_DISPLAY_NAME, "").orEmpty(),
            themeId = theme,
            bitratePreset = bitrate,
            spatialMode = spatial,
            quietMicBoost = prefs.getBoolean(KEY_QUIET_MIC_BOOST, false),
            trafficMasking = prefs.getBoolean(KEY_TRAFFIC_MASKING, false),
            relayOnly = prefs.getBoolean(KEY_RELAY_ONLY, false),
            customRelayUrl = prefs.getString(KEY_CUSTOM_RELAY_URL, "").orEmpty(),
            rememberRoomKey = prefs.getBoolean(KEY_REMEMBER_ROOM_KEY, false),
            recentEkipIds = recents
        )
    }

    fun save(settings: NonSecretSettings) {
        prefs.edit()
            .putString(KEY_DISPLAY_NAME, settings.displayName.trim())
            .putString(KEY_THEME, settings.themeId.name)
            .putString(KEY_BITRATE, settings.bitratePreset.name)
            .putString(KEY_SPATIAL, settings.spatialMode.name)
            .putBoolean(KEY_QUIET_MIC_BOOST, settings.quietMicBoost)
            .putBoolean(KEY_TRAFFIC_MASKING, settings.trafficMasking)
            .putBoolean(KEY_RELAY_ONLY, settings.relayOnly)
            .putString(KEY_CUSTOM_RELAY_URL, settings.customRelayUrl.trim())
            .putBoolean(KEY_REMEMBER_ROOM_KEY, settings.rememberRoomKey)
            .putString(KEY_RECENTS, settings.recentEkipIds.take(MAX_RECENTS).joinToString("\n"))
            .apply()
    }

    fun addRecentEkipId(ekipId: String) {
        val trimmed = ekipId.trim()
        if (trimmed.isEmpty()) return
        val current = load().recentEkipIds.filterNot { it == trimmed }
        val updated = (listOf(trimmed) + current).take(MAX_RECENTS)
        prefs.edit().putString(KEY_RECENTS, updated.joinToString("\n")).apply()
    }

    fun loadTrustedPeers(): List<AndroidTrustedPeer> =
        decodeTrustedPeers(prefs.getString(KEY_TRUSTED_PEERS, "").orEmpty())

    fun saveTrustedPeers(peers: List<AndroidTrustedPeer>) {
        prefs.edit().putString(KEY_TRUSTED_PEERS, encodeTrustedPeers(peers)).apply()
    }

    fun loadBannedPeers(): List<AndroidBannedPeer> =
        decodeBannedPeers(prefs.getString(KEY_BANNED_PEERS, "").orEmpty())

    fun saveBannedPeers(peers: List<AndroidBannedPeer>) {
        prefs.edit().putString(KEY_BANNED_PEERS, encodeBannedPeers(peers)).apply()
    }

    fun loadPeerPrefs(): Map<String, AndroidPeerAudioPref> =
        decodePeerPrefs(prefs.getString(KEY_PEER_PREFS, "").orEmpty())

    fun savePeerPrefs(peerPrefs: Map<String, AndroidPeerAudioPref>) {
        prefs.edit().putString(KEY_PEER_PREFS, encodePeerPrefs(peerPrefs)).apply()
    }

    companion object {
        private const val PREFS_NAME = "ekip_preferences"
        private const val KEY_DISPLAY_NAME = "display_name"
        private const val KEY_THEME = "theme_id"
        private const val KEY_BITRATE = "bitrate_preset"
        private const val KEY_SPATIAL = "spatial_mode"
        private const val KEY_QUIET_MIC_BOOST = "quiet_mic_boost"
        private const val KEY_TRAFFIC_MASKING = "traffic_masking"
        private const val KEY_RELAY_ONLY = "relay_only"
        private const val KEY_CUSTOM_RELAY_URL = "custom_relay_url"
        private const val KEY_REMEMBER_ROOM_KEY = "remember_room_key"
        private const val KEY_RECENTS = "recent_ekip_ids"
        private const val KEY_TRUSTED_PEERS = "trusted_peers"
        private const val KEY_BANNED_PEERS = "banned_peers"
        private const val KEY_PEER_PREFS = "peer_prefs"
        private const val MAX_RECENTS = 8

        private fun escapeField(raw: String): String = buildString(raw.length) {
            for (ch in raw) {
                when (ch) {
                    '\\' -> append("\\\\")
                    '\t' -> append("\\t")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    else -> append(ch)
                }
            }
        }

        private fun unescapeField(raw: String): String = buildString(raw.length) {
            var i = 0
            while (i < raw.length) {
                val ch = raw[i]
                if (ch == '\\' && i + 1 < raw.length) {
                    when (raw[i + 1]) {
                        '\\' -> append('\\')
                        't' -> append('\t')
                        'n' -> append('\n')
                        'r' -> append('\r')
                        else -> {
                            append('\\')
                            append(raw[i + 1])
                        }
                    }
                    i += 2
                } else {
                    append(ch)
                    i += 1
                }
            }
        }

        internal fun encodeTrustedPeers(peers: List<AndroidTrustedPeer>): String =
            peers.joinToString("\n") { peer ->
                "${escapeField(peer.nodeId)}\t${escapeField(peer.displayName)}\t${peer.addedAt}"
            }

        internal fun decodeTrustedPeers(raw: String): List<AndroidTrustedPeer> {
            if (raw.isEmpty()) return emptyList()
            val out = mutableListOf<AndroidTrustedPeer>()
            for (line in raw.split('\n')) {
                if (line.isEmpty()) continue
                val parts = line.split('\t', limit = 3)
                if (parts.size != 3) continue
                val nodeId = unescapeField(parts[0])
                val addedAt = parts[2].toULongOrNull() ?: continue
                if (nodeId.isEmpty()) continue
                out += AndroidTrustedPeer(
                    nodeId = nodeId,
                    displayName = unescapeField(parts[1]),
                    addedAt = addedAt
                )
            }
            return out
        }

        internal fun encodeBannedPeers(peers: List<AndroidBannedPeer>): String =
            peers.joinToString("\n") { peer ->
                "${escapeField(peer.nodeId)}\t${escapeField(peer.displayName)}"
            }

        internal fun decodeBannedPeers(raw: String): List<AndroidBannedPeer> {
            if (raw.isEmpty()) return emptyList()
            val out = mutableListOf<AndroidBannedPeer>()
            for (line in raw.split('\n')) {
                if (line.isEmpty()) continue
                val parts = line.split('\t', limit = 2)
                if (parts.size != 2) continue
                val nodeId = unescapeField(parts[0])
                if (nodeId.isEmpty()) continue
                out += AndroidBannedPeer(
                    nodeId = nodeId,
                    displayName = unescapeField(parts[1])
                )
            }
            return out
        }

        internal fun encodePeerPrefs(peerPrefs: Map<String, AndroidPeerAudioPref>): String =
            peerPrefs.entries.joinToString("\n") { (nodeId, pref) ->
                val vol = pref.volumePct.toInt().coerceIn(0, 200)
                val muted = if (pref.localMuted) "1" else "0"
                val enhanced = if (pref.enhanced) "1" else "0"
                "${escapeField(nodeId)}\t$vol\t$muted\t$enhanced"
            }

        internal fun decodePeerPrefs(raw: String): Map<String, AndroidPeerAudioPref> {
            if (raw.isEmpty()) return emptyMap()
            val out = LinkedHashMap<String, AndroidPeerAudioPref>()
            for (line in raw.split('\n')) {
                if (line.isEmpty()) continue
                val parts = line.split('\t', limit = 4)
                if (parts.size != 4) continue
                val nodeId = unescapeField(parts[0])
                if (nodeId.isEmpty()) continue
                val vol = parts[1].toIntOrNull()?.coerceIn(0, 200)?.toUShort() ?: continue
                val muted = parts[2] == "1" || parts[2].equals("true", ignoreCase = true)
                val enhanced = parts[3] == "1" || parts[3].equals("true", ignoreCase = true)
                out[nodeId] = AndroidPeerAudioPref(
                    volumePct = vol,
                    localMuted = muted,
                    enhanced = enhanced
                )
            }
            return out
        }
    }
}
