package io.github.yasinaz.ekip

import io.github.yasinaz.ekip.data.EkipThemeId
import io.github.yasinaz.ekip.data.NonSecretSettings
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.RoomTab
import io.github.yasinaz.ekip.session.reduceEkipEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.ekip_android.AndroidChatEntry
import uniffi.ekip_android.AndroidEvent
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
}
