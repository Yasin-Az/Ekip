package io.github.yasinaz.ekip.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object NordicFrost {
    val Background = Color(0xFF0F141B)
    val Surface = Color(0xFF18202B)
    val SurfaceElevated = Color(0xFF1F2A38)
    val Border = Color(0xFF253141)
    val Accent = Color(0xFF2DD4BF)
    val AccentAlt = Color(0xFF38BDF8)
    val Danger = Color(0xFFEF4444)
    val Warning = Color(0xFFF59E0B)
    val TextPrimary = Color(0xFFE6EDF3)
    val TextSecondary = Color(0xFF8B9AB0)
    val OnAccent = Color(0xFF06201E)
}

private val EkipDarkColorScheme = darkColorScheme(
    primary = NordicFrost.Accent,
    onPrimary = NordicFrost.OnAccent,
    secondary = NordicFrost.AccentAlt,
    onSecondary = Color(0xFF061B29),
    background = NordicFrost.Background,
    onBackground = NordicFrost.TextPrimary,
    surface = NordicFrost.Surface,
    onSurface = NordicFrost.TextPrimary,
    surfaceVariant = NordicFrost.SurfaceElevated,
    onSurfaceVariant = NordicFrost.TextSecondary,
    outline = NordicFrost.Border,
    error = NordicFrost.Danger,
    onError = Color.White
)

@Composable
fun EkipTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = EkipDarkColorScheme,
        content = content
    )
}
