package io.github.yasinaz.ekip.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.AssistChip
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
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.R
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.HostAccessChoice
import io.github.yasinaz.ekip.ui.theme.LocalEkipPalette
import io.github.yasinaz.ekip.ui.theme.ekipFilterChipColors
import io.github.yasinaz.ekip.ui.theme.ekipSwitchColors
import io.github.yasinaz.ekip.util.SafeUrlValidator

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectScreen(
    state: EkipUiState,
    initialRoomKey: String,
    scannedRoomCode: String?,
    scannedRoomKey: String?,
    onClearScanned: () -> Unit,
    onOpenSettings: () -> Unit,
    onOpenQrScanner: () -> Unit,
    onPasteClipboard: () -> String,
    onGenerateRoomKey: () -> String?,
    onCopyRoomKey: (String) -> Unit,
    onRememberRoomKeyChanged: (Boolean) -> Unit,
    onJoinRoom: (ekipId: String, displayName: String, roomKey: String?) -> Unit,
    onHostRoom: (displayName: String, mode: HostAccessChoice, roomKey: String?) -> Unit
) {
    val palette = LocalEkipPalette.current
    val context = LocalContext.current
    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var displayName by rememberSaveable { mutableStateOf(state.settings.displayName) }
    var ekipId by rememberSaveable { mutableStateOf(state.settings.recentEkipIds.firstOrNull().orEmpty()) }
    var joinRoomKey by rememberSaveable { mutableStateOf(initialRoomKey) }
    var showJoinKey by rememberSaveable { mutableStateOf(false) }

    var hostAccessMode by rememberSaveable { mutableStateOf(HostAccessChoice.ROOM_KEY) }
    var hostRoomKey by remember { mutableStateOf(initialRoomKey) }

    LaunchedEffect(scannedRoomCode, scannedRoomKey) {
        if (scannedRoomCode != null || scannedRoomKey != null) {
            selectedTab = 0
            if (!scannedRoomCode.isNullOrBlank()) ekipId = scannedRoomCode
            if (!scannedRoomKey.isNullOrBlank()) joinRoomKey = scannedRoomKey
            onClearScanned()
        }
    }

    val fieldColors = OutlinedTextFieldDefaults.colors(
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

    Scaffold(
        containerColor = palette.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = palette.background),
                title = {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Image(
                            painter = painterResource(id = R.drawable.ekip_logo),
                            contentDescription = "Ekip logo",
                            modifier = Modifier
                                .size(34.dp)
                                .clip(RoundedCornerShape(8.dp))
                        )
                        Column {
                            Text(
                                text = "Ekip",
                                color = palette.textPrimary,
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.Bold
                            )
                            Text(
                                text = "v${state.appVersion} · Protocol v${state.protocolVersion}",
                                color = palette.textSecondary,
                                style = MaterialTheme.typography.labelSmall
                            )
                        }
                    }
                },
                actions = {
                    IconButton(onClick = onOpenSettings) {
                        Icon(
                            Icons.Default.Settings,
                            contentDescription = "Settings",
                            tint = palette.textPrimary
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
            Spacer(Modifier.height(2.dp))

            state.errorMessage?.let { err ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = palette.danger.copy(alpha = 0.14f)),
                    border = BorderStroke(1.dp, palette.danger.copy(alpha = 0.5f)),
                    shape = RoundedCornerShape(12.dp)
                ) {
                    Text(
                        text = err,
                        color = palette.textPrimary,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(12.dp)
                    )
                }
            }

            Card(
                colors = CardDefaults.cardColors(containerColor = palette.surface),
                border = BorderStroke(1.dp, palette.border),
                shape = RoundedCornerShape(18.dp)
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
                        containerColor = palette.background,
                        contentColor = palette.accent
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
                                        tint = palette.accent
                                    )
                                }
                            }
                        )

                        if (state.settings.recentEkipIds.isNotEmpty()) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                state.settings.recentEkipIds.take(4).forEach { recent ->
                                    AssistChip(
                                        onClick = { ekipId = recent },
                                        label = {
                                            Text(
                                                text = recent.take(14) + "…",
                                                fontFamily = FontFamily.Monospace,
                                                style = MaterialTheme.typography.labelSmall
                                            )
                                        }
                                    )
                                }
                            }
                        }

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
                                        tint = palette.textSecondary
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
                                color = palette.textPrimary,
                                style = MaterialTheme.typography.bodyMedium
                            )
                            Switch(
                                checked = state.settings.rememberRoomKey,
                                onCheckedChange = onRememberRoomKeyChanged,
                                colors = ekipSwitchColors(palette)
                            )
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            OutlinedButton(
                                onClick = onOpenQrScanner,
                                modifier = Modifier.height(48.dp),
                                shape = RoundedCornerShape(12.dp)
                            ) {
                                Icon(
                                    Icons.Default.QrCodeScanner,
                                    contentDescription = "Scan QR",
                                    tint = palette.accent
                                )
                                Spacer(Modifier.width(6.dp))
                                Text("Scan QR", color = palette.textPrimary)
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
                                    .weight(1f)
                                    .height(48.dp),
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = palette.accent,
                                    contentColor = palette.onAccent
                                )
                            ) {
                                Text("Join Room", fontWeight = FontWeight.SemiBold)
                            }
                        }
                    } else {
                        Text(
                            text = "Access Mode",
                            color = palette.textSecondary,
                            style = MaterialTheme.typography.labelMedium
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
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
                                    colors = ekipFilterChipColors(palette),
                                    border = FilterChipDefaults.filterChipBorder(
                                        enabled = true,
                                        selected = hostAccessMode == mode,
                                        borderColor = palette.border,
                                        selectedBorderColor = palette.accent
                                    )
                                )
                            }
                        }

                        if (hostAccessMode != HostAccessChoice.APPROVAL) {
                            Card(
                                colors = CardDefaults.cardColors(containerColor = palette.background),
                                border = BorderStroke(1.dp, palette.border),
                                shape = RoundedCornerShape(12.dp),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Column(
                                    modifier = Modifier.padding(12.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Icon(
                                            Icons.Default.Key,
                                            contentDescription = null,
                                            tint = palette.accent,
                                            modifier = Modifier.size(18.dp)
                                        )
                                        Spacer(Modifier.width(8.dp))
                                        Text(
                                            text = if (hostRoomKey.isNotBlank()) "256-bit Room Key ready (hidden)" else "No Room Key",
                                            color = palette.textPrimary,
                                            style = MaterialTheme.typography.bodySmall
                                        )
                                    }
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        OutlinedButton(
                                            onClick = { hostRoomKey = onGenerateRoomKey().orEmpty() },
                                            modifier = Modifier.weight(1f)
                                        ) {
                                            Icon(
                                                Icons.Default.Refresh,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp)
                                            )
                                            Spacer(Modifier.width(4.dp))
                                            Text("Generate")
                                        }
                                        OutlinedButton(
                                            enabled = hostRoomKey.isNotBlank(),
                                            onClick = { onCopyRoomKey(hostRoomKey) },
                                            modifier = Modifier.weight(1f)
                                        ) {
                                            Icon(
                                                Icons.Default.ContentCopy,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp)
                                            )
                                            Spacer(Modifier.width(4.dp))
                                            Text("Copy Key")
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
                                containerColor = palette.accent,
                                contentColor = palette.onAccent
                            )
                        ) {
                            Text("Create Room", fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }

            // Security footer pill
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.Center
            ) {
                Surface(
                    color = palette.surface,
                    border = BorderStroke(1.dp, palette.border),
                    shape = RoundedCornerShape(20.dp)
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Icon(
                            Icons.Default.Shield,
                            contentDescription = null,
                            tint = palette.accent,
                            modifier = Modifier.size(14.dp)
                        )
                        Text(
                            text = "Post-Quantum X25519 + ML-KEM-768",
                            color = palette.textSecondary,
                            style = MaterialTheme.typography.labelSmall
                        )
                    }
                }
            }

            Text(
                text = "Microphone and camera stay off until explicitly used.",
                color = palette.textSecondary,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.align(Alignment.CenterHorizontally)
            )
            Text(
                text = "Built by Yasin-Az · GitHub",
                color = palette.textSecondary.copy(alpha = 0.72f),
                style = MaterialTheme.typography.labelSmall,
                modifier = Modifier
                    .align(Alignment.CenterHorizontally)
                    .clickable {
                        SafeUrlValidator.sanitizeLink("https://github.com/Yasin-Az/Ekip")?.let { safe ->
                            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safe))) }
                        }
                    }
                    .padding(horizontal = 8.dp, vertical = 4.dp)
            )
            Spacer(Modifier.height(16.dp))
        }
    }
}
