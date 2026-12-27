package io.github.yasinaz.ekip.data

import android.content.Context
import uniffi.ekip_android.AndroidBitratePreset
import uniffi.ekip_android.AndroidSpatialAudioMode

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
        private const val MAX_RECENTS = 8
    }
}
