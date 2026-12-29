package io.github.yasinaz.ekip.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.data.EkipThemeId
import io.github.yasinaz.ekip.data.NonSecretSettings
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.ui.theme.LocalEkipPalette
import io.github.yasinaz.ekip.ui.theme.ekipFilterChipColors
import io.github.yasinaz.ekip.ui.theme.ekipSwitchColors
import io.github.yasinaz.ekip.util.SafeUrlValidator
import uniffi.ekip_android.AndroidBitratePreset
import uniffi.ekip_android.AndroidSpatialAudioMode

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsSheet(
    state: EkipUiState,
    onDismiss: () -> Unit,
    onSaveSettings: (NonSecretSettings) -> Unit,
    onSetMicTest: (Boolean) -> Unit,
    onRevokeTrusted: (String) -> Unit,
    onUnbanPeer: (String) -> Unit
) {
    val palette = LocalEkipPalette.current
    val context = LocalContext.current
    var draft by remember(state.settings) { mutableStateOf(state.settings) }

    DisposableEffect(Unit) {
        onDispose { onSetMicTest(false) }
    }

    ModalBottomSheet(
        onDismissRequest = {
            onSetMicTest(false)
            onSaveSettings(draft)
            onDismiss()
        },
        containerColor = palette.surface,
        contentColor = palette.textPrimary
    ) {
        val chipColors = ekipFilterChipColors(palette)
        val buttonBorder = BorderStroke(1.dp, palette.border)
        val outlinedColors = ButtonDefaults.outlinedButtonColors(contentColor = palette.textPrimary)

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 18.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "Settings",
                color = palette.textPrimary,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold
            )

            // Appearance (4 Themes in a clean 2x2 grid — never clipped)
            SettingsSectionCard("Appearance") {
                val themeRows = EkipThemeId.entries.chunked(2)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    themeRows.forEach { rowItems ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            rowItems.forEach { theme ->
                                val selected = draft.themeId == theme
                                FilterChip(
                                    selected = selected,
                                    onClick = {
                                        draft = draft.copy(themeId = theme)
                                        onSaveSettings(draft)
                                    },
                                    colors = chipColors,
                                    border = FilterChipDefaults.filterChipBorder(
                                        enabled = true,
                                        selected = selected,
                                        borderColor = palette.border,
                                        selectedBorderColor = palette.accent
                                    ),
                                    modifier = Modifier.weight(1f),
                                    label = {
                                        Text(
                                            text = theme.label,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            textAlign = TextAlign.Center,
                                            modifier = Modifier.fillMaxWidth()
                                        )
                                    }
                                )
                            }
                        }
                    }
                }
            }

            // Audio & Mic Test
            SettingsSectionCard("Audio & Mic Test") {
                Text("Bitrate Preset", color = palette.textSecondary, style = MaterialTheme.typography.labelMedium)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    AndroidBitratePreset.entries.forEach { preset ->
                        val selected = draft.bitratePreset == preset
                        FilterChip(
                            selected = selected,
                            onClick = {
                                draft = draft.copy(bitratePreset = preset)
                                onSaveSettings(draft)
                            },
                            colors = chipColors,
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = true,
                                selected = selected,
                                borderColor = palette.border,
                                selectedBorderColor = palette.accent
                            ),
                            modifier = Modifier.weight(1f),
                            label = {
                                Text(
                                    text = preset.name.lowercase().replaceFirstChar(Char::titlecase),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    textAlign = TextAlign.Center,
                                    modifier = Modifier.fillMaxWidth()
                                )
                            }
                        )
                    }
                }

                ToggleRow(
                    label = "Quiet Mic Boost (Raw Mode)",
                    checked = draft.quietMicBoost,
                    onCheckedChange = {
                        draft = draft.copy(quietMicBoost = it)
                        onSaveSettings(draft)
                    }
                )

                Text("Spatial Audio", color = palette.textSecondary, style = MaterialTheme.typography.labelMedium)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    AndroidSpatialAudioMode.entries.forEach { mode ->
                        val selected = draft.spatialMode == mode
                        FilterChip(
                            selected = selected,
                            onClick = {
                                draft = draft.copy(spatialMode = mode)
                                onSaveSettings(draft)
                            },
                            colors = chipColors,
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = true,
                                selected = selected,
                                borderColor = palette.border,
                                selectedBorderColor = palette.accent
                            ),
                            modifier = Modifier.weight(1f),
                            label = {
                                Text(
                                    text = mode.name.lowercase().replaceFirstChar(Char::titlecase),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    textAlign = TextAlign.Center,
                                    modifier = Modifier.fillMaxWidth()
                                )
                            }
                        )
                    }
                }

                ToggleRow(
                    label = "Mic Test (Loopback)",
                    checked = state.micTestEnabled,
                    onCheckedChange = onSetMicTest
                )
                if (state.micTestEnabled) {
                    val normalized = ((state.micLevelDb + 65f) / 65f).coerceIn(0f, 1f)
                    LinearProgressIndicator(
                        progress = { normalized },
                        color = palette.voiceGreen,
                        trackColor = palette.background,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            }

            // Privacy & Network
            SettingsSectionCard("Privacy & Network") {
                ToggleRow(
                    label = "Traffic Masking",
                    checked = draft.trafficMasking,
                    onCheckedChange = {
                        draft = draft.copy(trafficMasking = it)
                        onSaveSettings(draft)
                    }
                )
                ToggleRow(
                    label = "Hide IP (Relay-Only)",
                    checked = draft.relayOnly,
                    onCheckedChange = {
                        draft = draft.copy(relayOnly = it)
                        onSaveSettings(draft)
                    }
                )
                OutlinedTextField(
                    value = draft.customRelayUrl,
                    onValueChange = { draft = draft.copy(customRelayUrl = it) },
                    label = { Text("Custom Relay URL (optional)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = palette.accent,
                        unfocusedBorderColor = palette.border,
                        focusedLabelColor = palette.accent,
                        unfocusedLabelColor = palette.textSecondary,
                        cursorColor = palette.accent,
                        focusedTextColor = palette.textPrimary,
                        unfocusedTextColor = palette.textPrimary,
                        focusedContainerColor = palette.background,
                        unfocusedContainerColor = palette.background
                    )
                )
            }

            // Access Lists
            SettingsSectionCard("Access Lists") {
                Text("Trusted Peers", color = palette.textSecondary, style = MaterialTheme.typography.labelMedium)
                if (state.trustedPeers.isEmpty()) {
                    Text("None", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                } else {
                    state.trustedPeers.forEach { peer ->
                        AccessListRow(
                            name = peer.displayName,
                            nodeId = peer.nodeId,
                            actionLabel = "Revoke",
                            onAction = { onRevokeTrusted(peer.nodeId) }
                        )
                    }
                }
                Text("Banned Peers", color = palette.textSecondary, style = MaterialTheme.typography.labelMedium)
                if (state.bannedPeers.isEmpty()) {
                    Text("None", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                } else {
                    state.bannedPeers.forEach { peer ->
                        AccessListRow(
                            name = peer.displayName,
                            nodeId = peer.nodeId,
                            actionLabel = "Unban",
                            onAction = { onUnbanPeer(peer.nodeId) }
                        )
                    }
                }
            }

            // About & Updates
            SettingsSectionCard("About") {
                Text(
                    text = "Ekip v${state.appVersion} (Android) · Protocol v${state.protocolVersion}",
                    color = palette.textPrimary,
                    style = MaterialTheme.typography.bodySmall,
                    fontWeight = FontWeight.Medium
                )
                Text(
                    text = "Created by Yasin (Yasin-Az)",
                    color = palette.textSecondary,
                    style = MaterialTheme.typography.bodySmall
                )
                Text(
                    text = "Open-source · GPL-3.0",
                    color = palette.textSecondary,
                    style = MaterialTheme.typography.bodySmall
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    OutlinedButton(
                        onClick = {
                            SafeUrlValidator.sanitizeLink("https://github.com/Yasin-Az/Ekip")?.let { safe ->
                                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safe))) }
                            }
                        },
                        border = buttonBorder,
                        colors = outlinedColors,
                        modifier = Modifier.weight(1f)
                    ) {
                        Text("GitHub · Yasin-Az/Ekip", maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    OutlinedButton(
                        onClick = {
                            SafeUrlValidator.sanitizeLink("https://github.com/Yasin-Az/Ekip/releases/latest")?.let { safe ->
                                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safe))) }
                            }
                        },
                        border = buttonBorder,
                        colors = outlinedColors,
                        modifier = Modifier.weight(1f)
                    ) {
                        Text("Check for Updates", maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                OutlinedButton(
                    border = buttonBorder,
                    colors = outlinedColors,
                    onClick = {
                        onSetMicTest(false)
                        onSaveSettings(draft)
                        onDismiss()
                    }
                ) {
                    Text("Done")
                }
            }
            Spacer(Modifier.height(20.dp))
        }
    }
}

@Composable
private fun SettingsSectionCard(
    title: String,
    content: @Composable () -> Unit
) {
    val palette = LocalEkipPalette.current
    Card(
        colors = CardDefaults.cardColors(containerColor = palette.background),
        border = BorderStroke(1.dp, palette.border),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text(
                text = title,
                color = palette.accent,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold
            )
            content()
        }
    }
}

@Composable
private fun ToggleRow(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit
) {
    val palette = LocalEkipPalette.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(text = label, color = palette.textPrimary, style = MaterialTheme.typography.bodyMedium)
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = ekipSwitchColors(palette)
        )
    }
}

@Composable
private fun AccessListRow(
    name: String,
    nodeId: String,
    actionLabel: String,
    onAction: () -> Unit
) {
    val palette = LocalEkipPalette.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(name, color = palette.textPrimary, style = MaterialTheme.typography.bodySmall)
            Text(
                nodeId.take(14) + "…",
                color = palette.textSecondary,
                style = MaterialTheme.typography.labelSmall
            )
        }
        TextButton(onClick = onAction) {
            Text(actionLabel, color = palette.accent)
        }
    }
}
