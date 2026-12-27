package io.github.yasinaz.ekip.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.HostAccessChoice
import io.github.yasinaz.ekip.ui.theme.NordicFrost

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectScreen(
    state: EkipUiState,
    initialRoomKey: String,
    onOpenSettings: () -> Unit,
    onPasteClipboard: () -> String,
    onGenerateRoomKey: () -> String?,
    onCopyRoomKey: (String) -> Unit,
    onRememberRoomKeyChanged: (Boolean) -> Unit,
    onJoinRoom: (ekipId: String, displayName: String, roomKey: String?) -> Unit,
    onHostRoom: (displayName: String, mode: HostAccessChoice, roomKey: String?) -> Unit
) {
    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var displayName by rememberSaveable { mutableStateOf(state.settings.displayName) }
    var ekipId by rememberSaveable { mutableStateOf(state.settings.recentEkipIds.firstOrNull().orEmpty()) }
    var joinRoomKey by rememberSaveable { mutableStateOf(initialRoomKey) }
    var showJoinKey by rememberSaveable { mutableStateOf(false) }

    var hostAccessMode by rememberSaveable { mutableStateOf(HostAccessChoice.ROOM_KEY) }
    var hostRoomKey by remember { mutableStateOf(initialRoomKey) }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedBorderColor = NordicFrost.Accent,
        unfocusedBorderColor = NordicFrost.Border,
        focusedTextColor = NordicFrost.TextPrimary,
        unfocusedTextColor = NordicFrost.TextPrimary,
        focusedContainerColor = NordicFrost.Background,
        unfocusedContainerColor = NordicFrost.Background
    )

    Scaffold(
        containerColor = NordicFrost.Background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = NordicFrost.Background),
                title = {
                    Column {
                        Text(
                            text = "Ekip",
                            color = NordicFrost.TextPrimary,
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.Bold
                        )
                        Text(
                            text = "v${state.appVersion} · Protocol v${state.protocolVersion}",
                            color = NordicFrost.TextSecondary,
                            style = MaterialTheme.typography.labelSmall
                        )
                    }
                },
                actions = {
                    IconButton(onClick = onOpenSettings) {
                        Icon(
                            Icons.Default.Settings,
                            contentDescription = "Settings",
                            tint = NordicFrost.TextPrimary
                        )
                    }
                }
            )
        }
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Spacer(Modifier.height(4.dp))

            state.errorMessage?.let { err ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = NordicFrost.Danger.copy(alpha = 0.16f)),
                    border = BorderStroke(1.dp, NordicFrost.Danger.copy(alpha = 0.5f)),
                    shape = RoundedCornerShape(12.dp)
                ) {
                    Text(
                        text = err,
                        color = NordicFrost.TextPrimary,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(12.dp)
                    )
                }
            }

            Card(
                colors = CardDefaults.cardColors(containerColor = NordicFrost.Surface),
                border = BorderStroke(1.dp, NordicFrost.Border),
                shape = RoundedCornerShape(16.dp)
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    OutlinedTextField(
                        value = displayName,
                        onValueChange = { displayName = it.take(24) },
                        label = { Text("Display Name") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                        colors = fieldColors
                    )

                    TabRow(
                        selectedTabIndex = selectedTab,
                        containerColor = NordicFrost.Background,
                        contentColor = NordicFrost.Accent
                    ) {
                        Tab(
                            selected = selectedTab == 0,
                            onClick = { selectedTab = 0 },
                            text = { Text("Join Room") }
                        )
                        Tab(
                            selected = selectedTab == 1,
                            onClick = { selectedTab = 1 },
                            text = { Text("Host Room") }
                        )
                    }

                    if (selectedTab == 0) {
                        OutlinedTextField(
                            value = ekipId,
                            onValueChange = { ekipId = it },
                            label = { Text("EkipID") },
                            placeholder = { Text("ekip1:...") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                            colors = fieldColors,
                            trailingIcon = {
                                IconButton(onClick = {
                                    val pasted = onPasteClipboard()
                                    if (pasted.isNotEmpty()) ekipId = pasted
                                }) {
                                    Icon(
                                        Icons.Default.ContentPaste,
                                        contentDescription = "Paste EkipID",
                                        tint = NordicFrost.Accent
                                    )
                                }
                            }
                        )

                        OutlinedTextField(
                            value = joinRoomKey,
                            onValueChange = { joinRoomKey = it },
                            label = { Text("Room Key (optional)") },
                            placeholder = { Text("ekipk1:...") },
                            singleLine = true,
                            visualTransformation = if (showJoinKey) {
                                VisualTransformation.None
                            } else {
                                PasswordVisualTransformation()
                            },
                            modifier = Modifier.fillMaxWidth(),
                            colors = fieldColors,
                            trailingIcon = {
                                IconButton(onClick = { showJoinKey = !showJoinKey }) {
                                    Icon(
                                        if (showJoinKey) Icons.Default.VisibilityOff else Icons.Default.Visibility,
                                        contentDescription = if (showJoinKey) "Hide key" else "Show key",
                                        tint = NordicFrost.TextSecondary
                                    )
                                }
                            }
                        )

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "Remember Key",
                                color = NordicFrost.TextPrimary,
                                style = MaterialTheme.typography.bodyMedium
                            )
                            Switch(
                                checked = state.settings.rememberRoomKey,
                                onCheckedChange = onRememberRoomKeyChanged
                            )
                        }

                        Button(
                            onClick = {
                                onJoinRoom(
                                    ekipId,
                                    displayName,
                                    joinRoomKey.takeIf { it.isNotBlank() }
                                )
                            },
                            enabled = displayName.isNotBlank() && ekipId.isNotBlank(),
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(48.dp),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = NordicFrost.Accent,
                                contentColor = NordicFrost.OnAccent
                            )
                        ) {
                            Text("Join Room", fontWeight = FontWeight.SemiBold)
                        }
                    } else {
                        Text(
                            text = "Access Mode",
                            color = NordicFrost.TextSecondary,
                            style = MaterialTheme.typography.labelMedium
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            HostAccessChoice.entries.forEach { mode ->
                                FilterChip(
                                    selected = hostAccessMode == mode,
                                    onClick = {
                                        hostAccessMode = mode
                                        if (mode != HostAccessChoice.APPROVAL && hostRoomKey.isBlank()) {
                                            hostRoomKey = onGenerateRoomKey().orEmpty()
                                        }
                                    },
                                    label = { Text(mode.label, maxLines = 1) },
                                    colors = FilterChipDefaults.filterChipColors(
                                        selectedContainerColor = NordicFrost.Accent.copy(alpha = 0.2f),
                                        selectedLabelColor = NordicFrost.Accent
                                    )
                                )
                            }
                        }

                        if (hostAccessMode != HostAccessChoice.APPROVAL) {
                            Card(
                                colors = CardDefaults.cardColors(containerColor = NordicFrost.Background),
                                border = BorderStroke(1.dp, NordicFrost.Border),
                                shape = RoundedCornerShape(12.dp),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Icon(
                                            Icons.Default.Key,
                                            contentDescription = null,
                                            tint = NordicFrost.Accent,
                                            modifier = Modifier.size(18.dp)
                                        )
                                        Spacer(Modifier.width(8.dp))
                                        Text(
                                            text = if (hostRoomKey.isNotBlank()) "Room Key Ready (hidden)" else "No Room Key",
                                            color = NordicFrost.TextPrimary,
                                            style = MaterialTheme.typography.bodySmall
                                        )
                                    }
                                    Row {
                                        OutlinedButton(
                                            onClick = { hostRoomKey = onGenerateRoomKey().orEmpty() }
                                        ) {
                                            Icon(
                                                Icons.Default.Refresh,
                                                contentDescription = "Generate Key",
                                                modifier = Modifier.size(16.dp)
                                            )
                                            Spacer(Modifier.width(4.dp))
                                            Text("Generate")
                                        }
                                        Spacer(Modifier.width(6.dp))
                                        OutlinedButton(
                                            enabled = hostRoomKey.isNotBlank(),
                                            onClick = { onCopyRoomKey(hostRoomKey) }
                                        ) {
                                            Icon(
                                                Icons.Default.ContentCopy,
                                                contentDescription = "Copy Key",
                                                modifier = Modifier.size(16.dp)
                                            )
                                            Spacer(Modifier.width(4.dp))
                                            Text("Copy")
                                        }
                                    }
                                }
                            }
                        }

                        Button(
                            onClick = {
                                val keyToUse = if (hostAccessMode == HostAccessChoice.APPROVAL) {
                                    null
                                } else {
                                    hostRoomKey.ifBlank {
                                        onGenerateRoomKey().orEmpty().also { hostRoomKey = it }
                                    }
                                }
                                onHostRoom(displayName, hostAccessMode, keyToUse)
                            },
                            enabled = displayName.isNotBlank(),
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(48.dp),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = NordicFrost.Accent,
                                contentColor = NordicFrost.OnAccent
                            )
                        ) {
                            Text("Create Room", fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }

            Text(
                text = "Microphone stays off until you join or host a room.",
                color = NordicFrost.TextSecondary,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 4.dp)
            )
            Spacer(Modifier.height(16.dp))
        }
    }
}
