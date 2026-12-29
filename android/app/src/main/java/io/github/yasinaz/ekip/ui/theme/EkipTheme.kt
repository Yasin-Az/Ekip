package io.github.yasinaz.ekip.ui.theme

import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SelectableChipColors
import androidx.compose.material3.SwitchColors
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import io.github.yasinaz.ekip.data.EkipThemeId
import kotlin.math.abs

data class EkipPalette(
    val isLight: Boolean,
    val background: Color,
    val surface: Color,
    val surfaceElevated: Color,
    val border: Color,
    val accent: Color,
    val accentContainer: Color,
    val onAccentContainer: Color,
    val accentAlt: Color,
    val voiceGreen: Color,
    val danger: Color,
    val warning: Color,
    val textPrimary: Color,
    val textSecondary: Color,
    val onAccent: Color,
    val bubbleOwn: Color,
    val bubbleOwnText: Color,
    val bubblePeer: Color,
    val bubblePeerText: Color
)

val NordicFrostPalette = EkipPalette(
    isLight = false,
    background = Color(0xFF0D131A),
    surface = Color(0xFF151E29),
    surfaceElevated = Color(0xFF1D2937),
    border = Color(0xFF243242),
    accent = Color(0xFF2DD4BF),
    accentContainer = Color(0xFF12363C),
    onAccentContainer = Color(0xFF99F6E4),
    accentAlt = Color(0xFF38BDF8),
    voiceGreen = Color(0xFF10B981),
    danger = Color(0xFFEF4444),
    warning = Color(0xFFF59E0B),
    textPrimary = Color(0xFFECF1F7),
    textSecondary = Color(0xFF90A0B4),
    onAccent = Color(0xFF06201E),
    bubbleOwn = Color(0xFF132D42),
    bubbleOwnText = Color(0xFFECF1F7),
    bubblePeer = Color(0xFF1A2431),
    bubblePeerText = Color(0xFFECF1F7)
)

val MidnightVioletPalette = EkipPalette(
    isLight = false,
    background = Color(0xFF0D0C14),
    surface = Color(0xFF151323),
    surfaceElevated = Color(0xFF201C33),
    border = Color(0xFF332C4D),
    accent = Color(0xFF8B5CF6),
    accentContainer = Color(0xFF2B1F54),
    onAccentContainer = Color(0xFFDDD6FE),
    accentAlt = Color(0xFFC4B5FD),
    voiceGreen = Color(0xFF10B981),
    danger = Color(0xFFEF4444),
    warning = Color(0xFFF59E0B),
    textPrimary = Color(0xFFEEECF5),
    textSecondary = Color(0xFF9A95B2),
    onAccent = Color(0xFFFAF9FF),
    bubbleOwn = Color(0xFF261B47),
    bubbleOwnText = Color(0xFFEEECF5),
    bubblePeer = Color(0xFF1B182B),
    bubblePeerText = Color(0xFFEEECF5)
)

val PureBlackPalette = EkipPalette(
    isLight = false,
    background = Color(0xFF000000),
    surface = Color(0xFF0E0E10),
    surfaceElevated = Color(0xFF1A1A1E),
    border = Color(0xFF27272A),
    accent = Color(0xFFE5E5E5),
    accentContainer = Color(0xFF27272A),
    onAccentContainer = Color(0xFFF5F5F5),
    accentAlt = Color(0xFF38BDF8),
    voiceGreen = Color(0xFF22C55E),
    danger = Color(0xFFF87171),
    warning = Color(0xFFF59E0B),
    textPrimary = Color(0xFFF5F5F5),
    textSecondary = Color(0xFFA3A3A3),
    onAccent = Color(0xFF09090B),
    bubbleOwn = Color(0xFF1E1E22),
    bubbleOwnText = Color(0xFFF5F5F5),
    bubblePeer = Color(0xFF121214),
    bubblePeerText = Color(0xFFF5F5F5)
)

val DaylightPalette = EkipPalette(
    isLight = true,
    background = Color(0xFFF3F5F8),
    surface = Color(0xFFFFFFFF),
    surfaceElevated = Color(0xFFE8EEF5),
    border = Color(0xFFCBD5E1),
    accent = Color(0xFF2563EB),
    accentContainer = Color(0xFFDBEAFE),
    onAccentContainer = Color(0xFF1E3A8A),
    accentAlt = Color(0xFF0284C7),
    voiceGreen = Color(0xFF059669),
    danger = Color(0xFFDC2626),
    warning = Color(0xFFB45309),
    textPrimary = Color(0xFF0F172A),
    textSecondary = Color(0xFF475569),
    onAccent = Color(0xFFFFFFFF),
    bubbleOwn = Color(0xFF2563EB),
    bubbleOwnText = Color(0xFFFFFFFF),
    bubblePeer = Color(0xFFFFFFFF),
    bubblePeerText = Color(0xFF0F172A)
)

fun paletteForTheme(themeId: EkipThemeId): EkipPalette = when (themeId) {
    EkipThemeId.NORDIC_FROST -> NordicFrostPalette
    EkipThemeId.MIDNIGHT_VIOLET -> MidnightVioletPalette
    EkipThemeId.PURE_BLACK -> PureBlackPalette
    EkipThemeId.DAYLIGHT -> DaylightPalette
}

val LocalEkipPalette = staticCompositionLocalOf { NordicFrostPalette }

private val AvatarColors = listOf(
    Color(0xFF2DD4BF),
    Color(0xFF38BDF8),
    Color(0xFFA78BFA),
    Color(0xFFF472B6),
    Color(0xFFFB923C),
    Color(0xFF4ADE80),
    Color(0xFFFACC15),
    Color(0xFF60A5FA)
)

fun peerAccentColor(seed: String): Color {
    val idx = abs(seed.hashCode()) % AvatarColors.size
    return AvatarColors[idx]
}

@Composable
fun ekipFilterChipColors(palette: EkipPalette = LocalEkipPalette.current): SelectableChipColors {
    return FilterChipDefaults.filterChipColors(
        containerColor = palette.surface,
        labelColor = palette.textPrimary,
        iconColor = palette.textSecondary,
        selectedContainerColor = palette.accentContainer,
        selectedLabelColor = palette.onAccentContainer,
        selectedLeadingIconColor = palette.onAccentContainer
    )
}

@Composable
fun ekipSwitchColors(palette: EkipPalette = LocalEkipPalette.current): SwitchColors {
    return SwitchDefaults.colors(
        checkedThumbColor = palette.onAccent,
        checkedTrackColor = palette.accent,
        checkedBorderColor = palette.accent,
        uncheckedThumbColor = palette.textSecondary,
        uncheckedTrackColor = palette.surfaceElevated,
        uncheckedBorderColor = palette.border
    )
}

@Composable
fun EkipTheme(
    themeId: EkipThemeId = EkipThemeId.NORDIC_FROST,
    content: @Composable () -> Unit
) {
    val p = paletteForTheme(themeId)
    val colorScheme = if (p.isLight) {
        lightColorScheme(
            primary = p.accent,
            onPrimary = p.onAccent,
            primaryContainer = p.accentContainer,
            onPrimaryContainer = p.onAccentContainer,
            secondary = p.accentAlt,
            onSecondary = Color.White,
            secondaryContainer = p.accentContainer,
            onSecondaryContainer = p.onAccentContainer,
            tertiary = p.accentAlt,
            onTertiary = Color.White,
            tertiaryContainer = p.surfaceElevated,
            onTertiaryContainer = p.textPrimary,
            background = p.background,
            onBackground = p.textPrimary,
            surface = p.surface,
            onSurface = p.textPrimary,
            surfaceVariant = p.surfaceElevated,
            onSurfaceVariant = p.textSecondary,
            surfaceContainerLowest = p.surface,
            surfaceContainerLow = p.surface,
            surfaceContainer = p.surface,
            surfaceContainerHigh = p.surfaceElevated,
            surfaceContainerHighest = p.surfaceElevated,
            outline = p.border,
            outlineVariant = p.border,
            error = p.danger,
            onError = Color.White,
            errorContainer = p.danger.copy(alpha = 0.14f),
            onErrorContainer = p.danger
        )
    } else {
        darkColorScheme(
            primary = p.accent,
            onPrimary = p.onAccent,
            primaryContainer = p.accentContainer,
            onPrimaryContainer = p.onAccentContainer,
            secondary = p.accentAlt,
            onSecondary = p.onAccent,
            secondaryContainer = p.accentContainer,
            onSecondaryContainer = p.onAccentContainer,
            tertiary = p.accentAlt,
            onTertiary = p.onAccent,
            tertiaryContainer = p.surfaceElevated,
            onTertiaryContainer = p.textPrimary,
            background = p.background,
            onBackground = p.textPrimary,
            surface = p.surface,
            onSurface = p.textPrimary,
            surfaceVariant = p.surfaceElevated,
            onSurfaceVariant = p.textSecondary,
            surfaceContainerLowest = p.background,
            surfaceContainerLow = p.surface,
            surfaceContainer = p.surface,
            surfaceContainerHigh = p.surfaceElevated,
            surfaceContainerHighest = p.surfaceElevated,
            outline = p.border,
            outlineVariant = p.border,
            error = p.danger,
            onError = Color.White,
            errorContainer = p.danger.copy(alpha = 0.18f),
            onErrorContainer = p.danger
        )
    }

    CompositionLocalProvider(LocalEkipPalette provides p) {
        MaterialTheme(
            colorScheme = colorScheme,
            content = content
        )
    }
}
