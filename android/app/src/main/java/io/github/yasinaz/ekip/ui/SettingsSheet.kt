package io.github.yasinaz.ekip.ui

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
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.data.NonSecretSettings
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.ui.theme.NordicFrost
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
    var draft by remember(state.settings) { mutableStateOf(state.settings) }

    // Guarantee Mic Test is stopped and microphone is released when Settings closes.
    DisposableEffect(Unit) {
        onDispose {
            onSetMicTest(false)
        }
    }

    ModalBottomSheet(
        onDismissRequest = {
            onSetMicTest(false)
            onSaveSettings(draft)
            onDismiss()
        },
        containerColor = NordicFrost.Surface
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text(
                text = "Settings",
                color = NordicFrost.TextPrimary,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold
            )

            // Audio Section
            SectionTitle("Audio")
            Text("Bitrate Preset", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.labelMedium)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AndroidBitratePreset.entries.forEach { preset ->
                    FilterChip(
                        selected = draft.bitratePreset == preset,
                        onClick = {
                            draft = draft.copy(bitratePreset = preset)
                            onSaveSettings(draft)
                        },
                        label = { Text(preset.name.lowercase().replaceFirstChar(Char::titlecase)) }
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

            Text("Spatial Audio", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.labelMedium)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AndroidSpatialAudioMode.entries.forEach { mode ->
                    FilterChip(
                        selected = draft.spatialMode == mode,
                        onClick = {
                            draft = draft.copy(spatialMode = mode)
                            onSaveSettings(draft)
                        },
                        label = { Text(mode.name.lowercase().replaceFirstChar(Char::titlecase)) }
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
                    color = NordicFrost.Accent,
                    trackColor = NordicFrost.Background,
                    modifier = Modifier.fillMaxWidth()
                )
            }

            // Privacy & Network
            SectionTitle("Privacy & Network")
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
                    focusedBorderColor = NordicFrost.Accent,
                    unfocusedBorderColor = NordicFrost.Border,
                    focusedTextColor = NordicFrost.TextPrimary,
                    unfocusedTextColor = NordicFrost.TextPrimary,
                    focusedContainerColor = NordicFrost.Background,
                    unfocusedContainerColor = NordicFrost.Background
                )
            )

            // Access Lists
            SectionTitle("Access Lists")
            Text("Trusted Peers", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.labelMedium)
            if (state.trustedPeers.isEmpty()) {
                Text("None", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.bodySmall)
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

            Text("Banned Peers", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.labelMedium)
            if (state.bannedPeers.isEmpty()) {
                Text("None", color = NordicFrost.TextSecondary, style = MaterialTheme.typography.bodySmall)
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

            // About
            SectionTitle("About")
            Text(
                text = "Ekip v${state.appVersion} (Android) · Protocol v${state.protocolVersion}",
                color = NordicFrost.TextSecondary,
                style = MaterialTheme.typography.bodySmall
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End
            ) {
                OutlinedButton(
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
private fun SectionTitle(title: String) {
    Text(
        text = title,
        color = NordicFrost.Accent,
        style = MaterialTheme.typography.titleSmall,
        fontWeight = FontWeight.SemiBold
    )
}

@Composable
private fun ToggleRow(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(text = label, color = NordicFrost.TextPrimary, style = MaterialTheme.typography.bodyMedium)
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}

@Composable
private fun AccessListRow(
    name: String,
    nodeId: String,
    actionLabel: String,
    onAction: () -> Unit
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = NordicFrost.Background),
        border = BorderStroke(1.dp, NordicFrost.Border),
        shape = RoundedCornerShape(10.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(name, color = NordicFrost.TextPrimary, style = MaterialTheme.typography.bodySmall)
                Text(
                    nodeId.take(14) + "…",
                    color = NordicFrost.TextSecondary,
                    style = MaterialTheme.typography.labelSmall
                )
            }
            TextButton(onClick = onAction) {
                Text(actionLabel, color = NordicFrost.Accent)
            }
        }
    }
}
