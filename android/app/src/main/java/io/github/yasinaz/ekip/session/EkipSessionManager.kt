package io.github.yasinaz.ekip.session

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import androidx.core.content.ContextCompat
import io.github.yasinaz.ekip.BuildConfig
import io.github.yasinaz.ekip.audio.AndroidAudioController
import io.github.yasinaz.ekip.data.AppPreferences
import io.github.yasinaz.ekip.data.KeystoreSecretStore
import io.github.yasinaz.ekip.data.NonSecretSettings
import io.github.yasinaz.ekip.service.EkipCallService
import io.github.yasinaz.ekip.util.AttachmentHelper
import io.github.yasinaz.ekip.util.InviteQrParser
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.ekip_android.AndroidAudioConfig
import uniffi.ekip_android.AndroidBitratePreset
import uniffi.ekip_android.AndroidEngineConfig
import uniffi.ekip_android.AndroidEvent
import uniffi.ekip_android.AndroidHostAccessMode
import uniffi.ekip_android.AndroidKnockDecision
import uniffi.ekip_android.AndroidNetworkConfig
import uniffi.ekip_android.AndroidNoiseSuppressionMode
import uniffi.ekip_android.AndroidPeerAudioPref
import uniffi.ekip_android.AndroidSessionState
import uniffi.ekip_android.AndroidSpatialAudioMode
import uniffi.ekip_android.AndroidVoiceMode
import uniffi.ekip_android.EkipAndroidEngine
import uniffi.ekip_android.EkipAndroidException

/**
 * Process-scoped owner of [EkipAndroidEngine], [AndroidAudioController], and [EkipUiState].
 * Survives configuration changes (rotation) and screen locks while keeping the call alive.
 */
class EkipSessionManager(private val appContext: Context) {

    private val prefs = AppPreferences(appContext)
    private val secretStore = KeystoreSecretStore(appContext)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val initialSettings = prefs.load()
    private val initialTrustedPeers = prefs.loadTrustedPeers()
    private val initialBannedPeers = prefs.loadBannedPeers()
    private val peerPrefsLock = Any()

    @Volatile
    private var savedPeerPrefs: Map<String, AndroidPeerAudioPref> = prefs.loadPeerPrefs()

    private val engine: EkipAndroidEngine = EkipAndroidEngine(
        secretStore = secretStore,
        initialConfig = buildEngineConfig(
            initialSettings,
            initialTrustedPeers,
            initialBannedPeers,
            savedPeerPrefs
        )
    )
    private val audioController = AndroidAudioController(appContext, engine).apply {
        setQuietMicBoost(initialSettings.quietMicBoost)
    }

    private val _uiState = MutableStateFlow(
        EkipUiState(
            protocolVersion = engine.protocolVersion().toInt(),
            appVersion = BuildConfig.VERSION_NAME,
            trustedPeers = initialTrustedPeers,
            bannedPeers = initialBannedPeers,
            settings = initialSettings,
            statusBanner = engine.startupWarning()
        )
    )
    val uiState: StateFlow<EkipUiState> = _uiState.asStateFlow()

    // Held strictly in RAM for privacy-safe Copy Key action; never exposed in UI text.
    @Volatile
    private var activeRoomKey: String? = null

    private var eventLoopJob: Job? = null

    @Volatile
    private var serviceStarted = false

    init {
        AttachmentHelper.clearSessionCache(appContext)
        eventLoopJob = scope.launch {
            while (isActive) {
                val events = runCatching { engine.waitForEvents(500u) }.getOrDefault(emptyList())
                if (events.isNotEmpty()) {
                    for (ev in events) {
                        handleEvent(ev)
                    }
                }
            }
        }
    }

    fun loadRememberedRoomKey(): String? = secretStore.loadRememberedRoomKey()

    fun generateRoomKey(): String? = runCatching { engine.generateRoomKey() }.getOrNull()

    fun parseInviteQr(raw: String) = runCatching { engine.parseInviteQr(raw) }.getOrNull()

    fun renderInviteQr(includeRoomKey: Boolean): uniffi.ekip_android.QrMatrixData? {
        val code = _uiState.value.roomCode
        if (code.isBlank()) return null
        val payload = if (includeRoomKey) {
            InviteQrParser.formatInvite(code, activeRoomKey)
        } else {
            code
        }
        return runCatching { engine.renderQrMatrix(payload) }.getOrNull()
    }

    fun sendAttachment(fileName: String, bytes: ByteArray) {
        runCatching { engine.sendAttachment(fileName, bytes) }
            .onSuccess {
                _uiState.update { it.copy(statusBanner = "Sending $fileName…") }
            }
            .onFailure { err ->
                _uiState.update { it.copy(errorMessage = err.message ?: "Failed to send attachment") }
            }
    }

    fun showError(message: String) {
        _uiState.update { it.copy(errorMessage = message) }
    }

    fun showBanner(message: String) {
        _uiState.update { it.copy(statusBanner = message) }
    }

    fun clearError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun clearBanner() {
        _uiState.update { it.copy(statusBanner = null) }
    }

    fun setActiveRoomTab(tab: RoomTab) {
        _uiState.update { st ->
            st.copy(
                activeRoomTab = tab,
                unreadChatCount = if (tab == RoomTab.CHAT) 0 else st.unreadChatCount
            )
        }
    }

    fun updateDisplayName(name: String) {
        val updated = _uiState.value.settings.copy(displayName = name)
        _uiState.update { it.copy(settings = updated) }
        prefs.save(updated)
    }

    fun setRememberRoomKey(remember: Boolean) {
        val updated = _uiState.value.settings.copy(rememberRoomKey = remember)
        _uiState.update { it.copy(settings = updated) }
        prefs.save(updated)
        if (!remember) {
            secretStore.clearRememberedRoomKey()
        }
    }

    fun hostRoom(displayName: String, accessChoice: HostAccessChoice, roomKey: String?) {
        val cleanName = displayName.trim().ifEmpty { "Android" }
        updateDisplayName(cleanName)
        val trimmedKey = roomKey?.trim().orEmpty()
        try {
            when (accessChoice) {
                HostAccessChoice.APPROVAL -> {
                    activeRoomKey = null
                    engine.hostRoom(cleanName, AndroidHostAccessMode.APPROVAL, null, true)
                }
                HostAccessChoice.ROOM_KEY -> {
                    activeRoomKey = trimmedKey
                    engine.hostRoom(cleanName, AndroidHostAccessMode.ROOM_KEY, trimmedKey, false)
                }
                HostAccessChoice.BOTH -> {
                    activeRoomKey = trimmedKey
                    engine.hostRoom(cleanName, AndroidHostAccessMode.ROOM_KEY, trimmedKey, true)
                }
            }
            if (_uiState.value.settings.rememberRoomKey && trimmedKey.isNotEmpty() && accessChoice != HostAccessChoice.APPROVAL) {
                secretStore.saveRememberedRoomKey(trimmedKey)
            }
            audioController.setInCallMode(true)
            syncServiceForRoom(active = true)
            syncAudioCapture()
        } catch (e: EkipAndroidException) {
            activeRoomKey = null
            _uiState.update { it.copy(errorMessage = e.message ?: "Failed to host room") }
        }
    }

    fun joinRoom(ekipId: String, displayName: String, roomKey: String?) {
        val cleanName = displayName.trim().ifEmpty { "Android" }
        val cleanId = ekipId.trim()
        val trimmedKey = roomKey?.trim()?.takeIf { it.isNotEmpty() }
        updateDisplayName(cleanName)
        try {
            activeRoomKey = trimmedKey
            engine.joinRoom(cleanId, cleanName, trimmedKey)
            prefs.addRecentEkipId(cleanId)
            val refreshed = prefs.load()
            _uiState.update { it.copy(settings = refreshed) }
            if (refreshed.rememberRoomKey) {
                if (trimmedKey != null) {
                    secretStore.saveRememberedRoomKey(trimmedKey)
                }
            }
            audioController.setInCallMode(true)
            syncServiceForRoom(active = true)
            syncAudioCapture()
        } catch (e: EkipAndroidException) {
            activeRoomKey = null
            _uiState.update { it.copy(errorMessage = e.message ?: "Failed to join room") }
        }
    }

    fun disconnect() {
        activeRoomKey = null
        AttachmentHelper.clearSessionCache(appContext)
        engine.setMicTest(false)
        engine.setMicMeterActive(false)
        engine.disconnect()
        audioController.stopAll()
        syncServiceForRoom(active = false)
    }

    fun sendChat(text: String) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        runCatching { engine.sendChat(trimmed) }
            .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
    }

    fun toggleMute() {
        val next = !_uiState.value.muted
        engine.setMuted(next)
        _uiState.update { it.copy(muted = next) }
        updateServiceNotification()
    }

    fun toggleDeafen() {
        val next = !_uiState.value.deafened
        engine.setDeafened(next)
        _uiState.update { it.copy(deafened = next) }
        updateServiceNotification()
    }

    fun cycleOutputRoute() {
        val next = audioController.cycleOutputRoute()
        _uiState.update { it.copy(audioRoute = next) }
    }

    fun setPeerVolume(peerId: UShort, volumePct: Int) {
        val clamped = volumePct.coerceIn(0, 200)
        engine.setPeerVolume(peerId, clamped.toUShort())
        _uiState.update { st ->
            st.copy(peers = st.peers.map { if (it.peerId == peerId) it.copy(volumePct = clamped) else it })
        }
        updatePeerPref(peerId) { it.copy(volumePct = clamped.toUShort()) }
    }

    fun setPeerMuted(peerId: UShort, muted: Boolean) {
        engine.setPeerMuted(peerId, muted)
        _uiState.update { st ->
            st.copy(peers = st.peers.map { if (it.peerId == peerId) it.copy(localMuted = muted) else it })
        }
        updatePeerPref(peerId) { it.copy(localMuted = muted) }
    }

    fun setPeerRxEnhance(peerId: UShort, enhanced: Boolean) {
        engine.setPeerRxEnhance(peerId, enhanced)
        _uiState.update { st ->
            st.copy(peers = st.peers.map { if (it.peerId == peerId) it.copy(rxEnhanced = enhanced) else it })
        }
        updatePeerPref(peerId) { it.copy(enhanced = enhanced) }
    }

    private fun updatePeerPref(
        peerId: UShort,
        transform: (AndroidPeerAudioPref) -> AndroidPeerAudioPref
    ) {
        val peer = _uiState.value.peers.firstOrNull { it.peerId == peerId } ?: return
        if (peer.endpointId.isEmpty()) return
        val snapshot = synchronized(peerPrefsLock) {
            val prev = savedPeerPrefs[peer.endpointId] ?: AndroidPeerAudioPref(
                volumePct = peer.volumePct.coerceIn(0, 200).toUShort(),
                localMuted = peer.localMuted,
                enhanced = peer.rxEnhanced
            )
            val next = savedPeerPrefs.toMutableMap().apply {
                put(peer.endpointId, transform(prev))
            }.toMap()
            savedPeerPrefs = next
            next
        }
        prefs.savePeerPrefs(snapshot)
    }

    fun setWhisperTarget(peerId: UShort?, active: Boolean) {
        engine.setWhisperTarget(peerId)
        engine.setWhisperActive(active && peerId != null)
        _uiState.update { it.copy(activeWhisperTarget = if (active) peerId else null) }
    }

    fun setMicTest(enabled: Boolean) {
        engine.setMicTest(enabled)
        engine.setMicMeterActive(enabled)
        _uiState.update { it.copy(micTestEnabled = enabled) }
        if (enabled) {
            audioController.syncMicCapture(needed = true, hasMicPermission = hasMicPermission())
        } else {
            audioController.syncMicCapture(
                needed = engine.isMicCaptureNeeded(),
                hasMicPermission = hasMicPermission()
            )
        }
    }

    fun decideKnock(requestId: ULong, decision: AndroidKnockDecision) {
        runCatching { engine.decideKnock(requestId, decision) }
            .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
    }

    fun kickPeer(peerId: UShort, ban: Boolean) {
        runCatching { engine.kickPeer(peerId, ban) }
            .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
    }

    fun setRoomLocked(locked: Boolean) {
        runCatching { engine.setRoomLocked(locked) }
            .onFailure { err -> _uiState.update { it.copy(errorMessage = err.message) } }
    }

    fun revokeTrusted(endpointId: String) {
        runCatching { engine.revokeTrusted(endpointId) }
    }

    fun unbanPeer(endpointId: String) {
        runCatching { engine.unbanPeer(endpointId) }
    }

    fun updateSettings(newSettings: NonSecretSettings) {
        val sanitized = newSettings.copy(
            displayName = newSettings.displayName.trim(),
            customRelayUrl = newSettings.customRelayUrl.trim()
        )
        prefs.save(sanitized)
        _uiState.update { it.copy(settings = sanitized) }
        audioController.setQuietMicBoost(sanitized.quietMicBoost)
        runCatching {
            engine.updateAudioConfig(buildAudioConfig(sanitized))
            engine.updateNetworkConfig(buildNetworkConfig(sanitized))
        }.onFailure { err ->
            _uiState.update { it.copy(errorMessage = err.message) }
        }
    }

    fun copyToClipboard(label: String, text: String) {
        if (text.isEmpty()) return
        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
        _uiState.update { it.copy(statusBanner = "Copied $label") }
    }

    fun copyActiveRoomKey() {
        val key = activeRoomKey ?: return
        copyToClipboard("Room Key", key)
    }

    fun readClipboardText(): String {
        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = cm.primaryClip ?: return ""
        if (clip.itemCount == 0) return ""
        return clip.getItemAt(0).coerceToText(appContext).toString().trim()
    }

    fun shutdown() {
        eventLoopJob?.cancel()
        audioController.stopAll()
        AttachmentHelper.clearSessionCache(appContext)
        syncServiceForRoom(active = false)
        engine.shutdown()
        scope.cancel()
    }

    private fun handleEvent(event: AndroidEvent) {
        val cachedPath = if (event is AndroidEvent.AttachmentCompleted) {
            AttachmentHelper.putSessionFile(appContext, event.transferId, event.bytes)
        } else {
            null
        }
        val prefsSnapshot = savedPeerPrefs
        _uiState.update { prevState ->
            reduceEkipEvent(
                state = prevState,
                event = event,
                resolvedAttachmentPath = cachedPath,
                savedPeerPrefs = prefsSnapshot
            )
        }

        when (event) {
            is AndroidEvent.AccessListsUpdated -> {
                prefs.saveTrustedPeers(event.trustedPeers)
                prefs.saveBannedPeers(event.bannedPeers)
            }
            is AndroidEvent.MicCaptureNeededChanged -> {
                audioController.syncMicCapture(
                    needed = event.needed,
                    hasMicPermission = hasMicPermission()
                )
            }
            is AndroidEvent.SessionChanged -> {
                if (event.state is AndroidSessionState.Disconnected) {
                    activeRoomKey = null
                    AttachmentHelper.clearSessionCache(appContext)
                    audioController.stopAll()
                    syncServiceForRoom(active = false)
                } else {
                    updateServiceNotification()
                }
            }
            is AndroidEvent.RoomSecurityModeChanged,
            is AndroidEvent.RosterReplaced,
            is AndroidEvent.PeerJoined,
            is AndroidEvent.PeerLeft -> updateServiceNotification()
            else -> {}
        }
    }

    private fun syncAudioCapture() {
        audioController.syncMicCapture(
            needed = engine.isMicCaptureNeeded(),
            hasMicPermission = hasMicPermission()
        )
    }

    private fun syncServiceForRoom(active: Boolean) {
        if (active && hasMicPermission()) {
            val st = _uiState.value
            serviceStarted = EkipCallService.start(appContext, st.muted, st.securityBadgeLabel, st.peers.size)
        } else if (serviceStarted) {
            EkipCallService.stop(appContext)
            serviceStarted = false
        }
    }

    private fun updateServiceNotification() {
        if (!serviceStarted) return
        val st = _uiState.value
        runCatching {
            EkipCallService.update(appContext, st.muted, st.securityBadgeLabel, st.peers.size)
        }
    }

    private fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun buildAudioConfig(s: NonSecretSettings) = AndroidAudioConfig(
        noiseSuppression = if (s.quietMicBoost) AndroidNoiseSuppressionMode.OFF else AndroidNoiseSuppressionMode.LIGHT,
        bitratePreset = s.bitratePreset,
        voiceMode = if (s.quietMicBoost) AndroidVoiceMode.ALWAYS_OPEN else AndroidVoiceMode.VOICE_ACTIVATION,
        micGainDb = 0f,
        quietMicBoost = s.quietMicBoost,
        agcEnabled = !s.quietMicBoost,
        vadThresholdDb = -45f,
        spatialMode = s.spatialMode,
        pttCuesEnabled = true,
        soundCuesEnabled = true
    )

    private fun buildNetworkConfig(s: NonSecretSettings) = AndroidNetworkConfig(
        customRelayUrl = s.customRelayUrl.trim().takeIf { it.isNotEmpty() },
        relayOnly = s.relayOnly,
        trafficMasking = s.trafficMasking,
        quietMicBoost = s.quietMicBoost,
        bitratePreset = s.bitratePreset,
        spatialMode = s.spatialMode
    )

    private fun buildEngineConfig(
        s: NonSecretSettings,
        trustedPeers: List<uniffi.ekip_android.AndroidTrustedPeer>,
        bannedPeers: List<uniffi.ekip_android.AndroidBannedPeer>,
        peerPrefs: Map<String, AndroidPeerAudioPref>
    ) = AndroidEngineConfig(
        audio = buildAudioConfig(s),
        network = buildNetworkConfig(s),
        trustedPeers = trustedPeers,
        bannedPeers = bannedPeers,
        peerPrefs = peerPrefs
    )
}
