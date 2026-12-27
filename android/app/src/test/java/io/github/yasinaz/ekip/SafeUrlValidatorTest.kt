package io.github.yasinaz.ekip

import io.github.yasinaz.ekip.util.SafeUrlValidator
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SafeUrlValidatorTest {

    @Test
    fun acceptsValidHttpAndHttpsUrls() {
        assertTrue(SafeUrlValidator.isSafeHttpUrl("https://github.com/yasinaz/ekip"))
        assertTrue(SafeUrlValidator.isSafeHttpUrl("http://example.com:8080/path?a=1#frag"))
        assertTrue(SafeUrlValidator.isSafeHttpUrl("https://[::1]:8443/relay"))
    }

    @Test
    fun rejectsUnsafeSchemesWhitespaceControlAndSpoofing() {
        assertFalse(SafeUrlValidator.isSafeHttpUrl("file:///etc/passwd"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("javascript:alert(1)"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("content://media/external/images/1"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("intent://scan/#Intent;end"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("data:text/html,<script>alert(1)</script>"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("https://example.com/has space"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("https://example.com/\nnewline"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("https://trusted.com@evil.com/"))
        assertFalse(SafeUrlValidator.isSafeHttpUrl("https://example.com/\u202Eexe"))
        assertNull(SafeUrlValidator.sanitizeLink("javascript:alert(1)"))
    }

    @Test
    fun splitsMessageSegmentsAndTrimsTrailingPunctuation() {
        val segs = SafeUrlValidator.splitIntoSegments("Check https://example.com/test, and file:///tmp/a.")
        val safeLinks = segs.mapNotNull { it.safeUrl }
        assertEquals(listOf("https://example.com/test"), safeLinks)
    }
}
