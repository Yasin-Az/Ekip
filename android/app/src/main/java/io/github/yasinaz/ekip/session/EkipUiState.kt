package io.github.yasinaz.ekip.session

import io.github.yasinaz.ekip.data.NonSecretSettings
import uniffi.ekip_android.AndroidAttachmentKind
import uniffi.ekip_android.AndroidAudioDeviceStatus
import uniffi.ekip_android.AndroidBannedPeer
import uniffi.ekip_android.AndroidChatEntry
import uniffi.ekip_android.AndroidEvent
import uniffi.ekip_android.AndroidNetworkMetrics
import uniffi.ekip_android.AndroidPeerDisplay
import uniffi.ekip_android.AndroidSessionState
import uniffi.ekip_android.AndroidTrustedPeer

enum class HostAccessChoice(val label: String) {
    APPROVAL("Host Approval"),
    ROOM_KEY("Room Key"),
    BOTH("Both")
}

enum class AudioOutputRoute(val label: String) {
    EARPIECE("Ear"),
    SPEAKER("Speaker"),
    HEADSET_BT("BT")
}

enum class RoomTab {
    VOICE,
    CHAT
}

data class PeerUi(
    val peerId: UShort,
    val endpointId: String,
    val username: String,
    val muted: Boolean,
    val deafened: Boolean,
    val isHost: Boolean,
    val speaking: Boolean,
    val whispering: Boolean = false,
    val volumePct: Int = 100,
    val localMuted: Boolean = false,
    val rxEnhanced: Boolean = false
)

data class PendingKnockUi(
    val requestId: ULong,
    val nodeId: String,
    val username: String
)

sealed interface ChatMessageUi {
    val key: String

    data class User(
        val msgId: ULong,
        val senderId: UShort,
        val senderNodeId: String,
        val senderName: String,
        val text: String,
        val sentAtUnixMs: ULong,
        val isSelf: Boolean
    ) : ChatMessageUi {
        override val key: String = "u-$msgId-$sentAtUnixMs"
    }

    data class Attachment(
        val transferId: ULong,
        val senderId: UShort,
        val senderNodeId: String,
        val senderName: String,
        val fileName: String,
        val mimeType: String,
        val kind: AndroidAttachmentKind,
        val totalBytes: Long,
        val bytesTransferred: Long,
        val bytes: ByteArray? = null,
        val failedReason: String? = null,
        val sentAtUnixMs: ULong,
        val isSelf: Boolean
    ) : ChatMessageUi {
        override val key: String = "a-$transferId"

        val isComplete: Boolean get() = bytes != null && failedReason == null
    }

    data class System(
        val id: Long,
        val text: String,
        val sentAtUnixMs: ULong
    ) : ChatMessageUi {
        override val key: String = "s-$id-$sentAtUnixMs"
    }
}

data class EkipUiState(
    val protocolVersion: Int = 7,
    val appVersion: String = "2.0.1",
    val sessionState: AndroidSessionState = AndroidSessionState.Disconnected,
    val isHost: Boolean = false,
    val roomCode: String = "",
    val roomKeyActive: Boolean = false,
    val roomLocked: Boolean = false,
    val requireApproval: Boolean = false,
    val safetyCode: String? = null,
    val localPeerId: UShort = 0u,
    val localSpeaking: Boolean = false,
    val micLevelDb: Float = -65f,
    val micCaptureActive: Boolean = false,
    val muted: Boolean = false,
    val deafened: Boolean = false,
    val activeWhisperTarget: UShort? = null,
    val micTestEnabled: Boolean = false,
    val audioRoute: AudioOutputRoute = AudioOutputRoute.SPEAKER,
    val peers: List<PeerUi> = emptyList(),
    val pendingKnocks: List<PendingKnockUi> = emptyList(),
    val messages: List<ChatMessageUi> = emptyList(),
    val nextSystemMsgId: Long = 1L,
    val activeRoomTab: RoomTab = RoomTab.VOICE,
    val unreadChatCount: Int = 0,
    val trustedPeers: List<AndroidTrustedPeer> = emptyList(),
    val bannedPeers: List<AndroidBannedPeer> = emptyList(),
    val metrics: AndroidNetworkMetrics? = null,
    val inputStatus: AndroidAudioDeviceStatus = AndroidAudioDeviceStatus.Ok,
    val outputStatus: AndroidAudioDeviceStatus = AndroidAudioDeviceStatus.Ok,
    val settings: NonSecretSettings = NonSecretSettings(),
    val statusBanner: String? = null,
    val errorMessage: String? = null
) {
    val isInRoom: Boolean
        get() = sessionState !is AndroidSessionState.Disconnected

    val securityBadgeLabel: String
        get() = if (roomKeyActive) "PQ+PSK" else "PQ"
}

/**
 * Pure state reducer turning UniFFI [AndroidEvent]s into immutable [EkipUiState] snapshots.
 */
fun reduceEkipEvent(state: EkipUiState, event: AndroidEvent): EkipUiState {
    return when (event) {
        is AndroidEvent.SessionChanged -> {
            when (val next = event.state) {
                is AndroidSessionState.Disconnected -> state.copy(
                    sessionState = next,
                    isHost = false,
                    roomCode = "",
                    roomKeyActive = false,
                    roomLocked = false,
                    safetyCode = null,
                    localPeerId = 0u,
                    localSpeaking = false,
                    micLevelDb = -65f,
                    activeWhisperTarget = null,
                    micTestEnabled = false,
                    peers = emptyList(),
                    pendingKnocks = emptyList(),
                    messages = emptyList(),
                    unreadChatCount = 0,
                    activeRoomTab = RoomTab.VOICE,
                    metrics = null
                )
                is AndroidSessionState.Hosting -> state.copy(
                    sessionState = next,
                    isHost = true,
                    roomCode = next.roomCode,
                    errorMessage = null
                )
                is AndroidSessionState.Connected -> state.copy(
                    sessionState = next,
                    errorMessage = null
                )
                else -> state.copy(sessionState = next)
            }
        }

        is AndroidEvent.AuthRejected -> state.copy(
            errorMessage = event.reason,
            sessionState = AndroidSessionState.Disconnected
        )

        is AndroidEvent.NetworkError -> state.copy(
            errorMessage = event.message
        )

        is AndroidEvent.NonBlockingWarning -> state.copy(
            statusBanner = event.message
        )

        is AndroidEvent.AccessListsUpdated -> state.copy(
            trustedPeers = event.trustedPeers,
            bannedPeers = event.bannedPeers
        )

        is AndroidEvent.RosterReplaced -> {
            val prevByEndpoint = state.peers.associateBy { it.endpointId }
            val merged = event.peers.map { p ->
                val prev = prevByEndpoint[p.endpointId]
                PeerUi(
                    peerId = p.peerId,
                    endpointId = p.endpointId,
                    username = p.username,
                    muted = p.muted,
                    deafened = p.deafened,
                    isHost = p.isHost,
                    speaking = p.speaking,
                    whispering = prev?.whispering ?: false,
                    volumePct = prev?.volumePct ?: 100,
                    localMuted = prev?.localMuted ?: false,
                    rxEnhanced = prev?.rxEnhanced ?: false
                )
            }
            state.copy(localPeerId = event.localPeerId, peers = merged)
        }

        is AndroidEvent.PeerJoined -> {
            val p: AndroidPeerDisplay = event.peer
            val exists = state.peers.any { it.peerId == p.peerId || it.endpointId == p.endpointId }
            val updated = if (exists) {
                state.peers.map { cur ->
                    if (cur.peerId == p.peerId || cur.endpointId == p.endpointId) {
                        cur.copy(
                            peerId = p.peerId,
                            endpointId = p.endpointId,
                            username = p.username,
                            muted = p.muted,
                            deafened = p.deafened,
                            isHost = p.isHost,
                            speaking = p.speaking
                        )
                    } else cur
                }
            } else {
                state.peers + PeerUi(
                    peerId = p.peerId,
                    endpointId = p.endpointId,
                    username = p.username,
                    muted = p.muted,
                    deafened = p.deafened,
                    isHost = p.isHost,
                    speaking = p.speaking
                )
            }
            state.copy(peers = updated)
        }

        is AndroidEvent.PeerLeft -> state.copy(
            peers = state.peers.filterNot { it.peerId == event.peerId },
            activeWhisperTarget = state.activeWhisperTarget?.takeIf { it != event.peerId }
        )

        is AndroidEvent.PeerStateUpdated -> state.copy(
            peers = state.peers.map { p ->
                if (p.peerId == event.peerId) p.copy(muted = event.muted, deafened = event.deafened) else p
            }
        )

        is AndroidEvent.PeerSpeaking -> state.copy(
            peers = state.peers.map { p ->
                if (p.peerId == event.peerId) p.copy(speaking = event.speaking) else p
            }
        )

        is AndroidEvent.PeerWhispering -> state.copy(
            peers = state.peers.map { p ->
                if (p.peerId == event.peerId) p.copy(whispering = event.whispering) else p
            }
        )

        is AndroidEvent.LocalWhisperState -> state.copy(
            activeWhisperTarget = event.activeTargetPeerId
        )

        is AndroidEvent.LocalSpeaking -> state.copy(
            localSpeaking = event.speaking,
            micLevelDb = event.micLevelDb
        )

        is AndroidEvent.ChatReceived -> {
            when (val entry = event.entry) {
                is AndroidChatEntry.User -> {
                    val isSelf = state.localPeerId != 0u.toUShort() && entry.senderId == state.localPeerId
                    val msg = ChatMessageUi.User(
                        msgId = entry.msgId,
                        senderId = entry.senderId,
                        senderNodeId = entry.senderNodeId,
                        senderName = entry.senderName,
                        text = entry.text,
                        sentAtUnixMs = entry.sentAtUnixMs,
                        isSelf = isSelf
                    )
                    val bumpUnread = !isSelf && state.activeRoomTab != RoomTab.CHAT
                    state.copy(
                        messages = state.messages + msg,
                        unreadChatCount = if (bumpUnread) state.unreadChatCount + 1 else state.unreadChatCount
                    )
                }
                is AndroidChatEntry.System -> {
                    val msg = ChatMessageUi.System(
                        id = state.nextSystemMsgId,
                        text = entry.text,
                        sentAtUnixMs = entry.sentAtUnixMs
                    )
                    state.copy(
                        messages = state.messages + msg,
                        nextSystemMsgId = state.nextSystemMsgId + 1L
                    )
                }
                is AndroidChatEntry.Attachment -> {
                    val isSelf = state.localPeerId != 0u.toUShort() && entry.senderId == state.localPeerId
                    val existing = state.messages.any {
                        it is ChatMessageUi.Attachment && it.transferId == entry.attachment.transferId
                    }
                    if (existing) {
                        state
                    } else {
                        val msg = ChatMessageUi.Attachment(
                            transferId = entry.attachment.transferId,
                            senderId = entry.senderId,
                            senderNodeId = entry.senderNodeId,
                            senderName = entry.senderName,
                            fileName = entry.attachment.fileName,
                            mimeType = entry.attachment.mimeType,
                            kind = entry.attachment.kind,
                            totalBytes = entry.attachment.sizeBytes.toLong(),
                            bytesTransferred = 0L,
                            sentAtUnixMs = entry.sentAtUnixMs,
                            isSelf = isSelf
                        )
                        val bumpUnread = !isSelf && state.activeRoomTab != RoomTab.CHAT
                        state.copy(
                            messages = state.messages + msg,
                            unreadChatCount = if (bumpUnread) state.unreadChatCount + 1 else state.unreadChatCount
                        )
                    }
                }
            }
        }

        is AndroidEvent.AttachmentProgress -> {
            val isSelf = state.localPeerId != 0u.toUShort() && event.senderId == state.localPeerId
            val updated = upsertAttachment(
                state.messages,
                ChatMessageUi.Attachment(
                    transferId = event.transferId,
                    senderId = event.senderId,
                    senderNodeId = event.senderNodeId,
                    senderName = event.senderName,
                    fileName = event.fileName,
                    mimeType = event.mimeType,
                    kind = event.kind,
                    totalBytes = event.totalBytes.toLong(),
                    bytesTransferred = event.bytesTransferred.toLong(),
                    sentAtUnixMs = event.sentAtUnixMs,
                    isSelf = isSelf
                )
            )
            state.copy(messages = updated)
        }

        is AndroidEvent.AttachmentCompleted -> {
            val isSelf = state.localPeerId != 0u.toUShort() && event.senderId == state.localPeerId
            val alreadyExisted = state.messages.any {
                it is ChatMessageUi.Attachment && it.transferId == event.transferId
            }
            val updated = upsertAttachment(
                state.messages,
                ChatMessageUi.Attachment(
                    transferId = event.transferId,
                    senderId = event.senderId,
                    senderNodeId = event.senderNodeId,
                    senderName = event.senderName,
                    fileName = event.fileName,
                    mimeType = event.mimeType,
                    kind = event.kind,
                    totalBytes = event.bytes.size.toLong(),
                    bytesTransferred = event.bytes.size.toLong(),
                    bytes = event.bytes,
                    sentAtUnixMs = event.sentAtUnixMs,
                    isSelf = isSelf
                )
            )
            val bumpUnread = !alreadyExisted && !isSelf && state.activeRoomTab != RoomTab.CHAT
            state.copy(
                messages = updated,
                unreadChatCount = if (bumpUnread) state.unreadChatCount + 1 else state.unreadChatCount
            )
        }

        is AndroidEvent.AttachmentFailed -> {
            val updated = state.messages.map { msg ->
                if (msg is ChatMessageUi.Attachment && msg.transferId == event.transferId) {
                    msg.copy(failedReason = event.reason)
                } else msg
            }
            state.copy(
                messages = updated,
                statusBanner = "Attachment failed: ${event.fileName} (${event.reason})"
            )
        }

        is AndroidEvent.MessageDeleted -> state.copy(
            messages = state.messages.filterNot { it is ChatMessageUi.User && it.msgId == event.msgId }
        )

        is AndroidEvent.JoinRequestReceived -> {
            val filtered = state.pendingKnocks.filterNot { it.requestId == event.requestId }
            state.copy(
                pendingKnocks = filtered + PendingKnockUi(
                    requestId = event.requestId,
                    nodeId = event.nodeId,
                    username = event.username
                )
            )
        }

        is AndroidEvent.JoinRequestCleared -> state.copy(
            pendingKnocks = state.pendingKnocks.filterNot { it.requestId == event.requestId }
        )

        is AndroidEvent.SafetyCodeUpdated -> state.copy(safetyCode = event.code)

        is AndroidEvent.RoomSecurityModeChanged -> state.copy(roomKeyActive = event.roomKeyActive)

        is AndroidEvent.RoomLockChanged -> state.copy(roomLocked = event.locked)

        is AndroidEvent.RequireApprovalChanged -> state.copy(requireApproval = event.enabled)

        is AndroidEvent.HostMigrated -> state.copy(
            roomCode = event.newRoomCode,
            isHost = event.localPromoted || state.isHost,
            statusBanner = if (event.localPromoted) {
                "You are now hosting this room"
            } else {
                "Host migrated to ${event.newHostName}"
            }
        )

        is AndroidEvent.MetricsUpdated -> state.copy(metrics = event.metrics)

        is AndroidEvent.AudioDeviceStatusChanged -> state.copy(
            inputStatus = event.input,
            outputStatus = event.output
        )

        is AndroidEvent.MicCaptureNeededChanged -> state.copy(
            micCaptureActive = event.needed
        )

        is AndroidEvent.SavedRoomSuccess,
        is AndroidEvent.AudioDevicesEnumerated -> state
    }
}

private fun upsertAttachment(
    messages: List<ChatMessageUi>,
    next: ChatMessageUi.Attachment
): List<ChatMessageUi> {
    val idx = messages.indexOfFirst { it is ChatMessageUi.Attachment && it.transferId == next.transferId }
    return if (idx >= 0) {
        messages.toMutableList().apply {
            val prev = this[idx] as ChatMessageUi.Attachment
            this[idx] = next.copy(bytes = next.bytes ?: prev.bytes)
        }
    } else {
        messages + next
    }
}
