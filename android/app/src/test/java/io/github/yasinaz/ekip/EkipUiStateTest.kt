package io.github.yasinaz.ekip

import io.github.yasinaz.ekip.data.EkipThemeId
import io.github.yasinaz.ekip.data.NonSecretSettings
import io.github.yasinaz.ekip.session.ChatMessageUi
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.MAX_CHAT_MESSAGES
import io.github.yasinaz.ekip.session.RoomTab
import io.github.yasinaz.ekip.session.reduceEkipEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.ekip_android.AndroidAttachmentKind
import uniffi.ekip_android.AndroidChatEntry
import uniffi.ekip_android.AndroidEvent
import uniffi.ekip_android.AndroidPeerAudioPref
import uniffi.ekip_android.AndroidPeerDisplay
import uniffi.ekip_android.AndroidSessionState

class EkipUiStateTest {

    @Test
    fun knockBannerAddAndClear() {
        var state = EkipUiState()
        state = reduceEkipEvent(
            state,
            AndroidEvent.JoinRequestReceived(
                requestId = 42uL,
                nodeId = "node-abc",
                username = "Ali"
            )
        )
        assertEquals(1, state.pendingKnocks.size)
        assertEquals("Ali", state.pendingKnocks.first().username)

        state = reduceEkipEvent(state, AndroidEvent.JoinRequestCleared(requestId = 42uL))
        assertTrue(state.pendingKnocks.isEmpty())
    }

    @Test
    fun unreadCounterIncrementsOnlyForRemoteMessagesOutsideChatTab() {
        var state = EkipUiState(
            sessionState = AndroidSessionState.Connected,
            localPeerId = 1u,
            activeRoomTab = RoomTab.VOICE
        )
        state = reduceEkipEvent(
            state,
            AndroidEvent.ChatReceived(
                AndroidChatEntry.User(
                    msgId = 1uL,
                    senderId = 2u,
                    senderNodeId = "node-2",
                    senderName = "Peer",
                    text = "سلام",
                    sentAtUnixMs = 1000uL
                )
            )
        )
        assertEquals(1, state.unreadChatCount)

        state = reduceEkipEvent(
            state,
            AndroidEvent.ChatReceived(
                AndroidChatEntry.User(
                    msgId = 2uL,
                    senderId = 1u,
                    senderNodeId = "node-1",
                    senderName = "Me",
                    text = "hi",
                    sentAtUnixMs = 1001uL
                )
            )
        )
        assertEquals(1, state.unreadChatCount)

        state = state.copy(activeRoomTab = RoomTab.CHAT, unreadChatCount = 0)
        state = reduceEkipEvent(
            state,
            AndroidEvent.ChatReceived(
                AndroidChatEntry.User(
                    msgId = 3uL,
                    senderId = 2u,
                    senderNodeId = "node-2",
                    senderName = "Peer",
                    text = "again",
                    sentAtUnixMs = 1002uL
                )
            )
        )
        assertEquals(0, state.unreadChatCount)
    }

    @Test
    fun disconnectResetsRoomStateAndMicTest() {
        var state = EkipUiState(
            sessionState = AndroidSessionState.Connected,
            isHost = true,
            roomCode = "ekip1:host",
            roomKeyActive = true,
            roomLocked = true,
            requireApproval = true,
            safetyCode = "ABCD-1234",
            localPeerId = 1u,
            micTestEnabled = true,
            unreadChatCount = 5,
            activeRoomTab = RoomTab.CHAT,
            settings = NonSecretSettings(themeId = EkipThemeId.MIDNIGHT_VIOLET)
        )
        state = reduceEkipEvent(
            state,
            AndroidEvent.SessionChanged(AndroidSessionState.Disconnected)
        )
        assertFalse(state.isInRoom)
        assertFalse(state.isHost)
        assertFalse(state.roomKeyActive)
        assertFalse(state.roomLocked)
        assertFalse(state.requireApproval)
        assertFalse(state.micTestEnabled)
        assertEquals("", state.roomCode)
        assertNull(state.safetyCode)
        assertEquals(0, state.unreadChatCount)
        assertEquals(RoomTab.VOICE, state.activeRoomTab)
        assertEquals(EkipThemeId.MIDNIGHT_VIOLET, state.settings.themeId)
        assertTrue(state.peers.isEmpty())
        assertTrue(state.messages.isEmpty())
        assertTrue(state.pendingKnocks.isEmpty())
    }

    @Test
    fun messagesAreCappedAtMaxChatMessages() {
        var state = EkipUiState(
            sessionState = AndroidSessionState.Connected,
            localPeerId = 1u,
            activeRoomTab = RoomTab.CHAT
        )
        val total = MAX_CHAT_MESSAGES + 15
        for (i in 1..total) {
            state = reduceEkipEvent(
                state,
                AndroidEvent.ChatReceived(
                    AndroidChatEntry.User(
                        msgId = i.toULong(),
                        senderId = 2u,
                        senderNodeId = "node-2",
                        senderName = "Peer",
                        text = "msg-$i",
                        sentAtUnixMs = i.toULong()
                    )
                )
            )
        }
        assertEquals(MAX_CHAT_MESSAGES, state.messages.size)
        val first = state.messages.first() as ChatMessageUi.User
        val last = state.messages.last() as ChatMessageUi.User
        assertEquals("msg-16", first.text)
        assertEquals("msg-$total", last.text)
    }

    @Test
    fun attachmentCompletionStoresAndPreservesCachedFilePath() {
        var state = EkipUiState(
            sessionState = AndroidSessionState.Connected,
            localPeerId = 1u,
            activeRoomTab = RoomTab.VOICE
        )
        state = reduceEkipEvent(
            state,
            AndroidEvent.AttachmentCompleted(
                transferId = 7uL,
                senderId = 2u,
                senderNodeId = "node-2",
                senderName = "Peer",
                fileName = "photo.png",
                mimeType = "image/png",
                kind = AndroidAttachmentKind.IMAGE,
                bytes = byteArrayOf(1, 2, 3, 4),
                sentAtUnixMs = 5000uL
            ),
            resolvedAttachmentPath = "/cache/ekip_session_att/att-7.bin"
        )
        assertEquals(1, state.unreadChatCount)
        val completed = state.messages.single() as ChatMessageUi.Attachment
        assertEquals("/cache/ekip_session_att/att-7.bin", completed.cachedFilePath)
        assertTrue(completed.isComplete)
        assertNull(completed.failedReason)

        // Later progress update without a new resolved path must preserve cachedFilePath.
        state = reduceEkipEvent(
            state,
            AndroidEvent.AttachmentProgress(
                transferId = 7uL,
                senderId = 2u,
                senderNodeId = "node-2",
                senderName = "Peer",
                fileName = "photo.png",
                mimeType = "image/png",
                kind = AndroidAttachmentKind.IMAGE,
                bytesTransferred = 4uL,
                totalBytes = 4uL,
                sentAtUnixMs = 5000uL
            )
        )
        val afterProgress = state.messages.single() as ChatMessageUi.Attachment
        assertEquals("/cache/ekip_session_att/att-7.bin", afterProgress.cachedFilePath)
        assertTrue(afterProgress.isComplete)
    }

    @Test
    fun savedPeerPrefsApplyOnRosterReplacedAndPeerJoined() {
        val prefs = mapOf(
            "node-2" to AndroidPeerAudioPref(volumePct = 150u, localMuted = true, enhanced = true),
            "node-3" to AndroidPeerAudioPref(volumePct = 60u, localMuted = false, enhanced = true)
        )
        var state = EkipUiState(sessionState = AndroidSessionState.Connected)
        state = reduceEkipEvent(
            state,
            AndroidEvent.RosterReplaced(
                localPeerId = 1u,
                peers = listOf(
                    AndroidPeerDisplay(
                        peerId = 2u,
                        endpointId = "node-2",
                        username = "Sara",
                        muted = false,
                        deafened = false,
                        isHost = false,
                        speaking = false
                    )
                )
            ),
            savedPeerPrefs = prefs
        )
        val sara = state.peers.single()
        assertEquals(150, sara.volumePct)
        assertTrue(sara.localMuted)
        assertTrue(sara.rxEnhanced)

        state = reduceEkipEvent(
            state,
            AndroidEvent.PeerJoined(
                peer = AndroidPeerDisplay(
                    peerId = 3u,
                    endpointId = "node-3",
                    username = "Kian",
                    muted = false,
                    deafened = false,
                    isHost = false,
                    speaking = false
                )
            ),
            savedPeerPrefs = prefs
        )
        val kian = state.peers.first { it.endpointId == "node-3" }
        assertEquals(60, kian.volumePct)
        assertFalse(kian.localMuted)
        assertTrue(kian.rxEnhanced)
    }
}
