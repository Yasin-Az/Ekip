package io.github.yasinaz.ekip

import io.github.yasinaz.ekip.data.AppPreferences
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.ekip_android.AndroidBannedPeer
import uniffi.ekip_android.AndroidPeerAudioPref
import uniffi.ekip_android.AndroidTrustedPeer

class AppPreferencesTest {

    @Test
    fun trustedPeersRoundTripWithUnicodeAndDelimiters() {
        val peers = listOf(
            AndroidTrustedPeer(
                nodeId = "node-1\twith\\slash\nline",
                displayName = "یاسین (Host)\t🔥\nLine2\rCR\\end",
                addedAt = 1_767_111_222_333uL
            ),
            AndroidTrustedPeer(
                nodeId = "ekip1:abcdef123456",
                displayName = "Alice|Bob,Charlie=1",
                addedAt = 0uL
            )
        )

        val encoded = AppPreferences.encodeTrustedPeers(peers)
        val decoded = AppPreferences.decodeTrustedPeers(encoded)
        assertEquals(peers, decoded)
    }

    @Test
    fun bannedPeersRoundTripWithUnicodeAndSpecialChars() {
        val peers = listOf(
            AndroidBannedPeer(
                nodeId = "node-bad\\1\t2",
                displayName = "مهمان\nجدید\t\"test\""
            ),
            AndroidBannedPeer(
                nodeId = "node-bad-2",
                displayName = ""
            )
        )

        val encoded = AppPreferences.encodeBannedPeers(peers)
        val decoded = AppPreferences.decodeBannedPeers(encoded)
        assertEquals(peers, decoded)
    }

    @Test
    fun peerPrefsRoundTripAndClampBounds() {
        val prefs = linkedMapOf(
            "node-a\\1\t2" to AndroidPeerAudioPref(
                volumePct = 175u,
                localMuted = true,
                enhanced = true
            ),
            "node-persian-یاسین" to AndroidPeerAudioPref(
                volumePct = 0u,
                localMuted = false,
                enhanced = false
            )
        )

        val encoded = AppPreferences.encodePeerPrefs(prefs)
        val decoded = AppPreferences.decodePeerPrefs(encoded)
        assertEquals(prefs, decoded)

        // Malformed lines are skipped and out-of-range volume clamps to 0..200.
        val noisy = "badline\nnode-x\t999\t1\t0\nnode-y\tnotnum\t0\t0\n"
        val parsed = AppPreferences.decodePeerPrefs(noisy)
        assertEquals(1, parsed.size)
        assertEquals(200u.toUShort(), parsed["node-x"]?.volumePct)
        assertTrue(parsed["node-x"]?.localMuted == true)
        assertEquals(false, parsed["node-x"]?.enhanced)
    }
}
