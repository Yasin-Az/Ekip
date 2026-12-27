package io.github.yasinaz.ekip

import io.github.yasinaz.ekip.util.AttachmentHelper
import io.github.yasinaz.ekip.util.InviteQrParser
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class InviteQrAndAttachmentTest {

    private val sampleKey = "ekipk1:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmno12"

    @Test
    fun parsesPureIdPureKeyAndCombinedQr() {
        val code = "ekip1:abcdef1234567890"
        val p1 = InviteQrParser.parse(code)
        assertNotNull(p1)
        assertEquals(code, p1!!.roomCode)
        assertNull(p1.roomKey)

        val p2 = InviteQrParser.parse(sampleKey)
        assertNotNull(p2)
        assertNull(p2!!.roomCode)
        assertEquals(sampleKey, p2.roomKey)

        val combined = InviteQrParser.formatInvite(code, sampleKey)
        val p3 = InviteQrParser.parse(combined)
        assertNotNull(p3)
        assertEquals(code, p3!!.roomCode)
        assertEquals(sampleKey, p3.roomKey)

        // Malformed rejected cleanly
        assertNull(InviteQrParser.parse(""))
        assertNull(InviteQrParser.parse("https://example.com"))
        assertNull(InviteQrParser.parse("$code#badkey"))
        assertNull(InviteQrParser.parse("$code#"))
        assertNull(InviteQrParser.parse("#$sampleKey"))
    }

    @Test
    fun validatesAttachmentSizeLimits() {
        assertNotNull(AttachmentHelper.validateSize(0L, isImage = true))
        assertNull(AttachmentHelper.validateSize(1024L, isImage = true))
        assertNull(AttachmentHelper.validateSize(AttachmentHelper.MAX_IMAGE_BYTES, isImage = true))
        assertNotNull(AttachmentHelper.validateSize(AttachmentHelper.MAX_IMAGE_BYTES + 1L, isImage = true))

        assertNull(AttachmentHelper.validateSize(AttachmentHelper.MAX_FILE_BYTES, isImage = false))
        assertNotNull(AttachmentHelper.validateSize(AttachmentHelper.MAX_FILE_BYTES + 1L, isImage = false))
    }
}
