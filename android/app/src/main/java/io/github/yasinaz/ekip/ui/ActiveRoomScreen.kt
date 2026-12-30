package io.github.yasinaz.ekip.ui

import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.ClickableText
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.BluetoothAudio
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Headset
import androidx.compose.material.icons.filled.HeadsetOff
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.InsertDriveFile
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.PhoneInTalk
import androidx.compose.material.icons.filled.QrCode2
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import io.github.yasinaz.ekip.session.AudioOutputRoute
import io.github.yasinaz.ekip.session.ChatMessageUi
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.PeerUi
import io.github.yasinaz.ekip.session.PendingKnockUi
import io.github.yasinaz.ekip.session.RoomTab
import io.github.yasinaz.ekip.ui.theme.LocalEkipPalette
import io.github.yasinaz.ekip.ui.theme.ekipSwitchColors
import io.github.yasinaz.ekip.ui.theme.peerAccentColor
import io.github.yasinaz.ekip.util.AttachmentHelper
import io.github.yasinaz.ekip.util.SafeUrlValidator
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.ekip_android.AndroidAttachmentKind
import uniffi.ekip_android.AndroidKnockDecision
import uniffi.ekip_android.AndroidSessionState
import uniffi.ekip_android.AndroidSpatialAudioMode
import uniffi.ekip_android.QrMatrixData
import java.io.File
import java.io.FileInputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

@Composable
fun ActiveRoomScreen(
    state: EkipUiState,
    renderInviteQr: (includeRoomKey: Boolean) -> QrMatrixData?,
    onOpenSettings: () -> Unit,
    onCopyEkipId: () -> Unit,
    onCopyRoomKey: () -> Unit,
    onToggleLock: () -> Unit,
    onDecideKnock: (ULong, AndroidKnockDecision) -> Unit,
    onSelectTab: (RoomTab) -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onCycleAudioRoute: () -> Unit,
    onDisconnect: () -> Unit,
    onSendChat: (String) -> Unit,
    onSendAttachment: (String, ByteArray) -> Unit,
    onError: (String) -> Unit,
    onBanner: (String) -> Unit,
    onPeerVolume: (UShort, Int) -> Unit,
    onPeerMuted: (UShort, Boolean) -> Unit,
    onPeerRxEnhance: (UShort, Boolean) -> Unit,
    onWhisperTarget: (UShort?, Boolean) -> Unit,
    onKickPeer: (UShort, Boolean) -> Unit
) {
    val palette = LocalEkipPalette.current
    val density = LocalDensity.current
    val imeVisible = WindowInsets.ime.getBottom(density) > 0
    var showSafetyDialog by remember { mutableStateOf(false) }
    var showInviteSheet by remember { mutableStateOf(false) }
    var selectedPeerId by remember { mutableStateOf<UShort?>(null) }
    val selectedPeer = state.peers.firstOrNull { it.peerId == selectedPeerId }

    val statusColor = when (state.sessionState) {
        is AndroidSessionState.Connected, is AndroidSessionState.Hosting -> palette.voiceGreen
        is AndroidSessionState.Connecting,
        is AndroidSessionState.Authenticating,
        is AndroidSessionState.WaitingForApproval,
        is AndroidSessionState.WaitingForHost,
        is AndroidSessionState.Migrating -> palette.warning
        else -> palette.danger
    }

    val statusLabel = when (val s = state.sessionState) {
        is AndroidSessionState.Hosting -> "${state.peers.size} online"
        is AndroidSessionState.Connected -> "${state.peers.size} online"
        is AndroidSessionState.Connecting -> "Connecting…"
        is AndroidSessionState.Authenticating -> "Authenticating…"
        is AndroidSessionState.WaitingForApproval -> "Waiting approval…"
        is AndroidSessionState.WaitingForHost -> "Reconnecting #${s.attempt}"
        is AndroidSessionState.Migrating -> "Migrating…"
        is AndroidSessionState.ReconnectPaused -> "Paused"
        is AndroidSessionState.Disconnected -> "Offline"
    }

    Scaffold(
        containerColor = palette.background,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            Surface(color = palette.surface) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .statusBarsPadding()
                ) {
                    // Row 1: Status dot + count + security pill + crisp icon actions
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 14.dp, end = 6.dp, top = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(9.dp)
                                    .clip(CircleShape)
                                    .background(statusColor)
                            )
                            Text(
                                text = statusLabel,
                                color = palette.textPrimary,
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold
                            )
                            Surface(
                                color = palette.accent.copy(alpha = 0.16f),
                                shape = RoundedCornerShape(6.dp),
                                border = BorderStroke(1.dp, palette.accent.copy(alpha = 0.45f))
                            ) {
                                Text(
                                    text = state.securityBadgeLabel,
                                    color = palette.accent,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = FontWeight.Bold,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                )
                            }
                        }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            if (state.roomCode.isNotBlank()) {
                                IconButton(onClick = { showInviteSheet = true }) {
                                    Icon(
                                        Icons.Default.QrCode2,
                                        contentDescription = "QR Invite",
                                        tint = palette.textPrimary
                                    )
                                }
                            }
                            if (state.roomKeyActive) {
                                IconButton(onClick = onCopyRoomKey) {
                                    Icon(
                                        Icons.Default.Key,
                                        contentDescription = "Copy Room Key",
                                        tint = palette.accent
                                    )
                                }
                            }
                            if (state.isHost) {
                                IconButton(onClick = onToggleLock) {
                                    Icon(
                                        if (state.roomLocked) Icons.Default.Lock else Icons.Default.LockOpen,
                                        contentDescription = if (state.roomLocked) "Unlock Room" else "Lock Room",
                                        tint = if (state.roomLocked) palette.warning else palette.textPrimary
                                    )
                                }
                            }
                            IconButton(onClick = onOpenSettings) {
                                Icon(
                                    Icons.Default.Settings,
                                    contentDescription = "Settings",
                                    tint = palette.textPrimary
                                )
                            }
                        }
                    }

                    // Row 2: Full tappable Safety Code chip + active privacy pills
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(start = 14.dp, end = 14.dp, bottom = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        if (!state.safetyCode.isNullOrBlank()) {
                            Surface(
                                color = palette.background,
                                shape = RoundedCornerShape(8.dp),
                                border = BorderStroke(1.dp, palette.border),
                                modifier = Modifier.clickable { showSafetyDialog = true }
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp)
                                ) {
                                    Icon(
                                        Icons.Default.Shield,
                                        contentDescription = null,
                                        tint = palette.accentAlt,
                                        modifier = Modifier.size(13.dp)
                                    )
                                    Text(
                                        text = state.safetyCode,
                                        color = palette.accentAlt,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace
                                    )
                                }
                            }
                        }
                        if (state.settings.trafficMasking) {
                            MiniStatusPill("Traffic Masking")
                        }
                        if (state.settings.relayOnly) {
                            MiniStatusPill("Relay-Only")
                        }
                        MiniStatusPill(
                            state.settings.bitratePreset.name.lowercase().replaceFirstChar(Char::titlecase)
                        )
                    }
                    HorizontalDivider(color = palette.border, thickness = 1.dp)
                }
            }
        },
        bottomBar = {
            if (!(state.activeRoomTab == RoomTab.CHAT && imeVisible)) {
                BottomCallBar(
                    muted = state.muted,
                    deafened = state.deafened,
                    route = state.audioRoute,
                    chatSelected = state.activeRoomTab == RoomTab.CHAT,
                    unreadCount = state.unreadChatCount,
                    onToggleMute = onToggleMute,
                    onToggleDeafen = onToggleDeafen,
                    onCycleRoute = onCycleAudioRoute,
                    onToggleChat = {
                        onSelectTab(if (state.activeRoomTab == RoomTab.CHAT) RoomTab.VOICE else RoomTab.CHAT)
                    },
                    onDisconnect = onDisconnect
                )
            }
        }
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
        ) {
            if (state.pendingKnocks.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    state.pendingKnocks.forEach { knock ->
                        KnockRequestBanner(
                            knock = knock,
                            onDecide = { decision -> onDecideKnock(knock.requestId, decision) }
                        )
                    }
                }
            }

            if (state.activeRoomTab == RoomTab.VOICE) {
                VoiceView(
                    state = state,
                    onPeerClick = { selectedPeerId = it.peerId },
                    onInviteClick = { showInviteSheet = true }
                )
            } else {
                ChatView(
                    messages = state.messages,
                    peers = state.peers,
                    localPeerId = state.localPeerId,
                    activeWhisperTarget = state.activeWhisperTarget,
                    imeVisible = imeVisible,
                    onPeerClick = { selectedPeerId = it.peerId },
                    onSendChat = onSendChat,
                    onSendAttachment = onSendAttachment,
                    onError = onError,
                    onBanner = onBanner
                )
            }
        }
    }

    if (showInviteSheet && state.roomCode.isNotBlank()) {
        QrInviteSheet(
            roomCode = state.roomCode,
            hasActiveRoomKey = state.roomKeyActive,
            renderQr = renderInviteQr,
            onCopyEkipId = onCopyEkipId,
            onDismiss = { showInviteSheet = false }
        )
    }

    if (showSafetyDialog) {
        AlertDialog(
            onDismissRequest = { showSafetyDialog = false },
            containerColor = palette.surface,
            title = { Text("Room Safety Code", color = palette.textPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = state.safetyCode ?: "Unavailable",
                        color = palette.accent,
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold
                    )
                    Text(
                        text = "Compare this Safety Code with other peers over a trusted channel to confirm your session is free of interception.",
                        color = palette.textSecondary,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { showSafetyDialog = false }) {
                    Text("Close", color = palette.accent)
                }
            }
        )
    }

    if (selectedPeer != null) {
        PeerControlSheet(
            peer = selectedPeer,
            isLocalHost = state.isHost,
            isSelf = selectedPeer.peerId == state.localPeerId,
            isWhisperActive = state.activeWhisperTarget == selectedPeer.peerId,
            onDismiss = { selectedPeerId = null },
            onVolumeChange = { onPeerVolume(selectedPeer.peerId, it) },
            onMutedChange = { onPeerMuted(selectedPeer.peerId, it) },
            onRxEnhanceChange = { onPeerRxEnhance(selectedPeer.peerId, it) },
            onWhisperToggle = { active ->
                onWhisperTarget(if (active) selectedPeer.peerId else null, active)
            },
            onKick = { ban ->
                onKickPeer(selectedPeer.peerId, ban)
                selectedPeerId = null
            }
        )
    }
}

@Composable
private fun MiniStatusPill(label: String) {
    val palette = LocalEkipPalette.current
    Surface(
        color = palette.surfaceElevated,
        shape = RoundedCornerShape(6.dp)
    ) {
        Text(
            text = label,
            color = palette.textSecondary,
            style = MaterialTheme.typography.labelSmall,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 3.dp)
        )
    }
}

@Composable
private fun VoiceVisualizerCard(state: EkipUiState) {
    val palette = LocalEkipPalette.current
    val actuallySpeaking = !state.muted && !state.deafened && state.localSpeaking && state.micLevelDb > -52f
    val normLevel = if (state.muted || state.deafened) {
        0f
    } else {
        ((state.micLevelDb + 65f) / 55f).coerceIn(0f, 1f)
    }
    val smoothLevel by animateFloatAsState(
        targetValue = normLevel,
        animationSpec = tween(durationMillis = 90),
        label = "mic_level"
    )
    val barFactors = remember { listOf(0.45f, 0.72f, 1.0f, 0.85f, 0.62f, 0.92f, 0.50f) }
    val barColor = when {
        state.muted || state.deafened -> palette.danger.copy(alpha = 0.7f)
        actuallySpeaking -> palette.voiceGreen
        else -> palette.accent.copy(alpha = 0.65f)
    }

    Card(
        colors = CardDefaults.cardColors(containerColor = palette.surface),
        border = BorderStroke(1.dp, palette.border),
        shape = RoundedCornerShape(14.dp)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.height(22.dp)
                ) {
                    barFactors.forEach { f ->
                        val h = (4f + 18f * (smoothLevel * f)).dp
                        Box(
                            modifier = Modifier
                                .width(4.dp)
                                .height(h)
                                .clip(RoundedCornerShape(2.dp))
                                .background(barColor)
                        )
                    }
                }
                Text(
                    text = when {
                        state.deafened -> "Deafened"
                        state.muted -> "Mic Muted"
                        actuallySpeaking -> "Speaking"
                        state.micCaptureActive -> "Mic Ready"
                        else -> "Standby"
                    },
                    color = palette.textPrimary,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium
                )
            }
            Text(
                text = "${state.micLevelDb.toInt()} dBFS",
                color = palette.textSecondary,
                style = MaterialTheme.typography.labelSmall,
                fontFamily = FontFamily.Monospace
            )
        }
    }
}

@Composable
private fun KnockRequestBanner(
    knock: PendingKnockUi,
    onDecide: (AndroidKnockDecision) -> Unit
) {
    val palette = LocalEkipPalette.current
    Card(
        colors = CardDefaults.cardColors(containerColor = palette.surfaceElevated),
        border = BorderStroke(1.dp, palette.accentAlt.copy(alpha = 0.6f)),
        shape = RoundedCornerShape(12.dp)
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text(
                text = "${knock.username} wants to join",
                color = palette.textPrimary,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onDecide(AndroidKnockDecision.ACCEPT) },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.accent,
                        contentColor = palette.onAccent
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                ) { Text("Accept") }
                OutlinedButton(
                    onClick = { onDecide(AndroidKnockDecision.ACCEPT_AND_TRUST) },
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp)
                ) { Text("Accept & Trust") }
                OutlinedButton(
                    onClick = { onDecide(AndroidKnockDecision.REJECT) },
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = palette.danger),
                    border = BorderStroke(1.dp, palette.danger.copy(alpha = 0.6f)),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp)
                ) { Text("Reject") }
            }
        }
    }
}

@Composable
private fun VoiceView(
    state: EkipUiState,
    onPeerClick: (PeerUi) -> Unit,
    onInviteClick: () -> Unit
) {
    val palette = LocalEkipPalette.current
    val remotePeers = state.peers.filter { it.peerId != state.localPeerId }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        VoiceVisualizerCard(state = state)

        if (state.peers.isEmpty()) {
            Box(modifier = Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Text(
                    text = "Connecting to room…",
                    color = palette.textSecondary,
                    style = MaterialTheme.typography.bodyMedium
                )
            }
        } else {
            LazyVerticalGrid(
                columns = GridCells.Fixed(2),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.weight(1f, fill = false)
            ) {
                itemsIndexed(state.peers, key = { _, p -> p.endpointId }) { _, peer ->
                    val spatialLabel = if (
                        state.settings.spatialMode != AndroidSpatialAudioMode.OFF &&
                        peer.peerId != state.localPeerId &&
                        remotePeers.size > 1
                    ) {
                        val pos = remotePeers.indexOfFirst { it.peerId == peer.peerId }
                        when {
                            pos <= 0 -> "Left"
                            pos >= remotePeers.lastIndex -> "Right"
                            else -> "Center"
                        }
                    } else null

                    PeerCard(
                        peer = peer,
                        isSelf = peer.peerId == state.localPeerId,
                        isWhisperTarget = state.activeWhisperTarget == peer.peerId,
                        spatialLabel = spatialLabel,
                        onClick = { onPeerClick(peer) }
                    )
                }
            }

            if (state.peers.size <= 2 && state.roomCode.isNotBlank()) {
                Card(
                    colors = CardDefaults.cardColors(containerColor = palette.surface),
                    border = BorderStroke(1.dp, palette.border),
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 14.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = if (state.peers.size == 1) "You're alone in this room" else "Room is ready",
                                color = palette.textPrimary,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium
                            )
                            Text(
                                text = "Share the EkipID or QR code to invite friends.",
                                color = palette.textSecondary,
                                style = MaterialTheme.typography.bodySmall
                            )
                        }
                        Spacer(Modifier.width(10.dp))
                        OutlinedButton(onClick = onInviteClick) {
                            Icon(Icons.Default.QrCode2, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(5.dp))
                            Text("Invite")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PeerCard(
    peer: PeerUi,
    isSelf: Boolean,
    isWhisperTarget: Boolean,
    spatialLabel: String?,
    onClick: () -> Unit
) {
    val palette = LocalEkipPalette.current
    val avatarColor = peerAccentColor(peer.endpointId)
    val borderColor = when {
        peer.whispering || isWhisperTarget -> palette.accentAlt
        peer.speaking -> palette.voiceGreen
        else -> palette.border
    }
    val initials = peer.username
        .trim()
        .split(' ')
        .filter { it.isNotEmpty() }
        .take(2)
        .joinToString("") { it.first().uppercaseChar().toString() }
        .ifEmpty { "?" }

    Card(
        colors = CardDefaults.cardColors(containerColor = palette.surface),
        border = BorderStroke(if (peer.speaking || peer.whispering || isWhisperTarget) 2.dp else 1.dp, borderColor),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 18.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Box(
                modifier = Modifier
                    .size(56.dp)
                    .clip(CircleShape)
                    .background(avatarColor.copy(alpha = 0.22f)),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = initials,
                    color = avatarColor,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold
                )
            }
            Text(
                text = peer.username,
                color = palette.textPrimary,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(5.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (peer.isHost) BadgeTag("HOST", palette.accentAlt)
                if (isSelf) BadgeTag("YOU", palette.accent)
                if (spatialLabel != null) BadgeTag(spatialLabel, palette.textSecondary)
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (peer.muted || peer.localMuted) {
                    Icon(Icons.Default.MicOff, contentDescription = "Muted", tint = palette.danger, modifier = Modifier.size(16.dp))
                }
                if (peer.deafened) {
                    Icon(Icons.Default.HeadsetOff, contentDescription = "Deafened", tint = palette.danger, modifier = Modifier.size(16.dp))
                }
                if (peer.rxEnhanced) {
                    BadgeTag("ENH", palette.voiceGreen)
                }
                if (isWhisperTarget) {
                    BadgeTag("WHISPER", palette.accentAlt)
                }
            }
        }
    }
}

@Composable
private fun BadgeTag(text: String, color: Color) {
    Surface(
        color = color.copy(alpha = 0.16f),
        shape = RoundedCornerShape(5.dp)
    ) {
        Text(
            text = text,
            color = color,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatView(
    messages: List<ChatMessageUi>,
    peers: List<PeerUi>,
    localPeerId: UShort,
    activeWhisperTarget: UShort?,
    imeVisible: Boolean,
    onPeerClick: (PeerUi) -> Unit,
    onSendChat: (String) -> Unit,
    onSendAttachment: (String, ByteArray) -> Unit,
    onError: (String) -> Unit,
    onBanner: (String) -> Unit
) {
    val palette = LocalEkipPalette.current
    var draft by remember { mutableStateOf("") }
    var showPickerSheet by remember { mutableStateOf(false) }
    var viewingImage by remember { mutableStateOf<ChatMessageUi.Attachment?>(null) }
    var pendingSaveFile by remember { mutableStateOf<ChatMessageUi.Attachment?>(null) }

    val listState = rememberLazyListState()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val timeFmt = remember { SimpleDateFormat("HH:mm", Locale.getDefault()) }

    val imagePicker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickVisualMedia()
    ) { uri: Uri? ->
        if (uri != null) {
            scope.launch {
                AttachmentHelper.readBoundedAttachment(context, uri, isImage = true)
                    .onSuccess { att -> onSendAttachment(att.fileName, att.bytes) }
                    .onFailure { err -> onError(err.message ?: "Unable to read image") }
            }
        }
    }

    val filePicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        if (uri != null) {
            scope.launch {
                AttachmentHelper.readBoundedAttachment(context, uri, isImage = false)
                    .onSuccess { att -> onSendAttachment(att.fileName, att.bytes) }
                    .onFailure { err -> onError(err.message ?: "Unable to read file") }
            }
        }
    }

    val createDocLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/octet-stream")
    ) { uri: Uri? ->
        val file = pendingSaveFile
        pendingSaveFile = null
        val cachedFile = file?.cachedFilePath?.let(::File)
        if (uri != null && file != null) {
            if (cachedFile == null || !cachedFile.isFile) {
                onError("Attachment evicted from cache")
            } else {
                scope.launch {
                    runCatching {
                        withContext(Dispatchers.IO) {
                            FileInputStream(cachedFile).use { input ->
                                context.contentResolver.openOutputStream(uri)?.use { out ->
                                    input.copyTo(out)
                                } ?: error("Unable to open destination file")
                            }
                        }
                    }.onSuccess {
                        onBanner("Saved ${file.fileName}")
                    }.onFailure {
                        onError("Failed to save ${file.fileName}")
                    }
                }
            }
        }
    }

    LaunchedEffect(messages.size) {
        if (messages.isNotEmpty()) {
            listState.animateScrollToItem(messages.lastIndex)
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .then(
                if (imeVisible) {
                    Modifier.windowInsetsPadding(WindowInsets.ime.union(WindowInsets.navigationBars))
                } else {
                    Modifier
                }
            )
    ) {
        // Compact live speakers / peers strip at top of Chat view
        if (peers.isNotEmpty()) {
            Surface(color = palette.surface) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    LazyRow(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        items(peers, key = { it.endpointId }) { peer ->
                            val avatarColor = peerAccentColor(peer.endpointId)
                            val ringColor = when {
                                peer.whispering || activeWhisperTarget == peer.peerId -> palette.accentAlt
                                peer.speaking && !peer.muted && !peer.deafened -> palette.voiceGreen
                                else -> palette.border
                            }
                            val initials = peer.username.trim().take(2).uppercase()
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                modifier = Modifier
                                    .width(48.dp)
                                    .clickable { onPeerClick(peer) }
                            ) {
                                Box(contentAlignment = Alignment.BottomEnd) {
                                    Surface(
                                        shape = CircleShape,
                                        color = avatarColor.copy(alpha = 0.22f),
                                        border = BorderStroke(
                                            if (peer.speaking && !peer.muted && !peer.deafened) 2.dp else 1.dp,
                                            ringColor
                                        ),
                                        modifier = Modifier.size(34.dp)
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Text(
                                                text = initials,
                                                color = avatarColor,
                                                style = MaterialTheme.typography.labelSmall,
                                                fontWeight = FontWeight.Bold
                                            )
                                        }
                                    }
                                    if (peer.muted || peer.localMuted) {
                                        Box(
                                            modifier = Modifier
                                                .size(12.dp)
                                                .clip(CircleShape)
                                                .background(palette.danger)
                                        )
                                    } else if (peer.isHost && peer.peerId != localPeerId) {
                                        Box(
                                            modifier = Modifier
                                                .size(10.dp)
                                                .clip(CircleShape)
                                                .background(palette.accentAlt)
                                        )
                                    }
                                }
                                Text(
                                    text = peer.username,
                                    color = if (peer.speaking && !peer.muted) palette.textPrimary else palette.textSecondary,
                                    style = MaterialTheme.typography.labelSmall,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                    }
                    HorizontalDivider(color = palette.border, thickness = 1.dp)
                }
            }
        }
        LazyColumn(
            state = listState,
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            contentPadding = PaddingValues(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            items(messages, key = { it.key }) { msg ->
                when (msg) {
                    is ChatMessageUi.System -> {
                        Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                            Surface(
                                color = palette.surface,
                                shape = RoundedCornerShape(12.dp)
                            ) {
                                Text(
                                    text = msg.text,
                                    color = palette.textSecondary,
                                    style = MaterialTheme.typography.labelSmall,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                )
                            }
                        }
                    }

                    is ChatMessageUi.User -> {
                        val align = if (msg.isSelf) Alignment.End else Alignment.Start
                        val bubbleColor = if (msg.isSelf) palette.bubbleOwn else palette.bubblePeer
                        val bubbleText = if (msg.isSelf) palette.bubbleOwnText else palette.bubblePeerText
                        val senderColor = peerAccentColor(msg.senderNodeId.ifEmpty { msg.senderName })
                        val bubbleShape = if (msg.isSelf) {
                            RoundedCornerShape(16.dp, 4.dp, 16.dp, 16.dp)
                        } else {
                            RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp)
                        }

                        val annotated = remember(msg.text, msg.isSelf, palette.isLight) {
                            buildAnnotatedString {
                                SafeUrlValidator.splitIntoSegments(msg.text).forEach { seg ->
                                    val url = seg.safeUrl
                                    if (url != null) {
                                        val start = length
                                        append(seg.text)
                                        addStyle(
                                            SpanStyle(
                                                color = if (msg.isSelf && palette.isLight) bubbleText else palette.accentAlt,
                                                textDecoration = TextDecoration.Underline
                                            ),
                                            start,
                                            length
                                        )
                                        addStringAnnotation("URL", url, start, length)
                                    } else {
                                        append(seg.text)
                                    }
                                }
                            }
                        }

                        Column(modifier = Modifier.fillMaxWidth(), horizontalAlignment = align) {
                            Card(
                                colors = CardDefaults.cardColors(containerColor = bubbleColor),
                                border = BorderStroke(1.dp, palette.border),
                                shape = bubbleShape,
                                modifier = Modifier.widthIn(max = 300.dp)
                            ) {
                                Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        Text(
                                            text = msg.senderName,
                                            color = if (msg.isSelf && palette.isLight) bubbleText.copy(alpha = 0.85f) else senderColor,
                                            style = MaterialTheme.typography.labelSmall,
                                            fontWeight = FontWeight.SemiBold
                                        )
                                        Text(
                                            text = timeFmt.format(Date(msg.sentAtUnixMs.toLong())),
                                            color = if (msg.isSelf && palette.isLight) bubbleText.copy(alpha = 0.7f) else palette.textSecondary,
                                            style = MaterialTheme.typography.labelSmall
                                        )
                                    }
                                    Spacer(Modifier.height(2.dp))
                                    @Suppress("DEPRECATION")
                                    ClickableText(
                                        text = annotated,
                                        style = MaterialTheme.typography.bodyMedium.copy(color = bubbleText),
                                        onClick = { offset ->
                                            annotated.getStringAnnotations("URL", offset, offset)
                                                .firstOrNull()?.let { ann ->
                                                    SafeUrlValidator.sanitizeLink(ann.item)?.let { safe ->
                                                        runCatching {
                                                            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safe)))
                                                        }
                                                    }
                                                }
                                        }
                                    )
                                }
                            }
                        }
                    }

                    is ChatMessageUi.Attachment -> {
                        val align = if (msg.isSelf) Alignment.End else Alignment.Start
                        val bubbleColor = if (msg.isSelf) palette.bubbleOwn else palette.bubblePeer
                        val attText = if (msg.isSelf) palette.bubbleOwnText else palette.bubblePeerText
                        val attSecondary = if (msg.isSelf && palette.isLight) attText.copy(alpha = 0.78f) else palette.textSecondary
                        val attAccent = if (msg.isSelf && palette.isLight) attText else palette.accent
                        val attSender = if (msg.isSelf && palette.isLight) attText.copy(alpha = 0.88f) else peerAccentColor(msg.senderNodeId.ifEmpty { msg.senderName })
                        Column(modifier = Modifier.fillMaxWidth(), horizontalAlignment = align) {
                            Card(
                                colors = CardDefaults.cardColors(containerColor = bubbleColor),
                                border = BorderStroke(1.dp, palette.border),
                                shape = RoundedCornerShape(14.dp),
                                modifier = Modifier.widthIn(max = 280.dp)
                            ) {
                                Column(
                                    modifier = Modifier.padding(10.dp),
                                    verticalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    Text(
                                        text = msg.senderName,
                                        color = attSender,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontWeight = FontWeight.SemiBold
                                    )
                                    val cachedFile = msg.cachedFilePath?.let(::File)
                                    val hasCachedFile = cachedFile?.isFile == true
                                    if (msg.kind == AndroidAttachmentKind.IMAGE && hasCachedFile) {
                                        var thumb by remember(msg.transferId, msg.cachedFilePath) { mutableStateOf<Bitmap?>(null) }
                                        LaunchedEffect(msg.transferId, msg.cachedFilePath) {
                                            thumb = AttachmentHelper.decodeThumbnail(
                                                cacheKey = "att-${msg.transferId}",
                                                file = cachedFile
                                            )
                                        }
                                        if (thumb != null) {
                                            Image(
                                                bitmap = thumb!!.asImageBitmap(),
                                                contentDescription = msg.fileName,
                                                contentScale = ContentScale.Crop,
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .height(180.dp)
                                                    .clip(RoundedCornerShape(10.dp))
                                                    .clickable { viewingImage = msg }
                                            )
                                        } else {
                                            Text(
                                                text = "Decoding image…",
                                                color = attSecondary,
                                                style = MaterialTheme.typography.bodySmall
                                            )
                                        }
                                    } else {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                                        ) {
                                            Icon(
                                                if (msg.kind == AndroidAttachmentKind.IMAGE) Icons.Default.Image else Icons.Default.InsertDriveFile,
                                                contentDescription = null,
                                                tint = attAccent,
                                                modifier = Modifier.size(28.dp)
                                            )
                                            Column(modifier = Modifier.weight(1f)) {
                                                Text(
                                                    text = msg.fileName,
                                                    color = attText,
                                                    style = MaterialTheme.typography.bodySmall,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                                Text(
                                                    text = if (msg.isComplete && !hasCachedFile) {
                                                        "Attachment evicted from cache"
                                                    } else {
                                                        AttachmentHelper.formatBytes(msg.totalBytes)
                                                    },
                                                    color = attSecondary,
                                                    style = MaterialTheme.typography.labelSmall
                                                )
                                            }
                                            if (msg.isComplete && hasCachedFile) {
                                                IconButton(onClick = {
                                                    if (!cachedFile.isFile) {
                                                        onError("Attachment evicted from cache")
                                                        return@IconButton
                                                    }
                                                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                                                        scope.launch {
                                                            val ok = AttachmentHelper.saveFileToDownloads(
                                                                context, msg.fileName, msg.mimeType, cachedFile
                                                            )
                                                            if (ok) onBanner("Saved ${msg.fileName} to Downloads/Ekip")
                                                            else onError("Failed to save ${msg.fileName}")
                                                        }
                                                    } else {
                                                        pendingSaveFile = msg
                                                        createDocLauncher.launch(msg.fileName)
                                                    }
                                                }) {
                                                    Icon(
                                                        Icons.Default.Download,
                                                        contentDescription = "Save file",
                                                        tint = attAccent
                                                    )
                                                }
                                            }
                                        }
                                    }

                                    if (msg.failedReason != null) {
                                        if (msg.isSelf && palette.isLight) {
                                            Surface(
                                                color = Color.White.copy(alpha = 0.92f),
                                                shape = RoundedCornerShape(6.dp)
                                            ) {
                                                Text(
                                                    text = "Failed: ${msg.failedReason}",
                                                    color = palette.danger,
                                                    style = MaterialTheme.typography.labelSmall,
                                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                                )
                                            }
                                        } else {
                                            Text(
                                                text = "Failed: ${msg.failedReason}",
                                                color = palette.danger,
                                                style = MaterialTheme.typography.labelSmall
                                            )
                                        }
                                    } else if (!msg.isComplete && msg.totalBytes > 0L) {
                                        val pct = (msg.bytesTransferred.toFloat() / msg.totalBytes.toFloat()).coerceIn(0f, 1f)
                                        LinearProgressIndicator(
                                            progress = { pct },
                                            color = if (msg.isSelf && palette.isLight) attText else palette.accent,
                                            trackColor = if (msg.isSelf && palette.isLight) attText.copy(alpha = 0.28f) else palette.background,
                                            modifier = Modifier.fillMaxWidth()
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Modern pill-shaped composer bar with '+' attachment picker
        Surface(color = palette.surface) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                IconButton(
                    onClick = { showPickerSheet = true },
                    modifier = Modifier
                        .size(40.dp)
                        .clip(CircleShape)
                        .background(palette.surfaceElevated)
                ) {
                    Icon(Icons.Default.Add, contentDescription = "Attach", tint = palette.accent)
                }
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("Encrypted message…") },
                    maxLines = 4,
                    shape = RoundedCornerShape(22.dp),
                    modifier = Modifier.weight(1f),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = palette.accent,
                        unfocusedBorderColor = palette.border,
                        focusedTextColor = palette.textPrimary,
                        unfocusedTextColor = palette.textPrimary,
                        focusedContainerColor = palette.background,
                        unfocusedContainerColor = palette.background
                    )
                )
                FilledIconButton(
                    onClick = {
                        if (draft.isNotBlank()) {
                            onSendChat(draft)
                            draft = ""
                        }
                    },
                    modifier = Modifier.size(44.dp),
                    colors = IconButtonDefaults.filledIconButtonColors(
                        containerColor = palette.accent,
                        contentColor = palette.onAccent
                    )
                ) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Send")
                }
            }
        }
    }

    if (showPickerSheet) {
        ModalBottomSheet(
            onDismissRequest = { showPickerSheet = false },
            containerColor = palette.surface,
            contentColor = palette.textPrimary
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Text(
                    text = "Share Attachment",
                    color = palette.textPrimary,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold
                )
                OutlinedButton(
                    onClick = {
                        showPickerSheet = false
                        imagePicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Icon(Icons.Default.Image, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text("Photo / Image (max 8 MB)")
                }
                OutlinedButton(
                    onClick = {
                        showPickerSheet = false
                        filePicker.launch(arrayOf("*/*"))
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Icon(Icons.Default.InsertDriveFile, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text("File (max 50 MB)")
                }
                Spacer(Modifier.height(14.dp))
            }
        }
    }

    viewingImage?.let { imgMsg ->
        ImageViewerDialog(
            attachment = imgMsg,
            onSave = {
                val cachedFile = imgMsg.cachedFilePath?.let(::File)?.takeIf { it.isFile }
                if (cachedFile == null) {
                    onError("Attachment evicted from cache")
                    return@ImageViewerDialog
                }
                scope.launch {
                    val ok = AttachmentHelper.saveImageToGallery(
                        context, imgMsg.fileName, imgMsg.mimeType, cachedFile
                    )
                    if (ok) onBanner("Saved ${imgMsg.fileName} to Gallery")
                    else onError("Failed to save image")
                }
            },
            onDismiss = { viewingImage = null }
        )
    }
}

@Composable
private fun ImageViewerDialog(
    attachment: ChatMessageUi.Attachment,
    onSave: () -> Unit,
    onDismiss: () -> Unit
) {
    var bitmap by remember(attachment.transferId, attachment.cachedFilePath) { mutableStateOf<Bitmap?>(null) }
    var evicted by remember(attachment.transferId, attachment.cachedFilePath) { mutableStateOf(false) }
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }

    LaunchedEffect(attachment.transferId, attachment.cachedFilePath) {
        val file = attachment.cachedFilePath?.let(::File)
        if (file == null || !file.isFile) {
            evicted = true
            return@LaunchedEffect
        }
        evicted = false
        bitmap = AttachmentHelper.decodeFullImage(file)
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false)
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black)
                .pointerInput(Unit) {
                    detectTransformGestures { _, pan, zoom, _ ->
                        scale = (scale * zoom).coerceIn(1f, 5f)
                        offset = if (scale > 1f) offset + pan else Offset.Zero
                    }
                }
        ) {
            if (evicted) {
                Text(
                    text = "Attachment evicted from cache",
                    color = Color.White.copy(alpha = 0.85f),
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.align(Alignment.Center)
                )
            } else bitmap?.let { bmp ->
                Image(
                    bitmap = bmp.asImageBitmap(),
                    contentDescription = attachment.fileName,
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer(
                            scaleX = scale,
                            scaleY = scale,
                            translationX = offset.x,
                            translationY = offset.y
                        )
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(16.dp)
                    .align(Alignment.TopCenter),
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                IconButton(
                    onClick = onDismiss,
                    modifier = Modifier.background(Color.Black.copy(alpha = 0.6f), CircleShape)
                ) {
                    Icon(Icons.Default.Close, contentDescription = "Close", tint = Color.White)
                }
                IconButton(
                    onClick = onSave,
                    modifier = Modifier.background(Color.Black.copy(alpha = 0.6f), CircleShape)
                ) {
                    Icon(Icons.Default.Download, contentDescription = "Save to Gallery", tint = Color.White)
                }
            }
        }
    }
}

@Composable
private fun BottomCallBar(
    muted: Boolean,
    deafened: Boolean,
    route: AudioOutputRoute,
    chatSelected: Boolean,
    unreadCount: Int,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onCycleRoute: () -> Unit,
    onToggleChat: () -> Unit,
    onDisconnect: () -> Unit
) {
    val palette = LocalEkipPalette.current
    Surface(color = palette.surface) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
        ) {
            HorizontalDivider(color = palette.border, thickness = 1.dp)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
                verticalAlignment = Alignment.CenterVertically
            ) {
                CallBarAction(
                    label = if (muted) "Unmute" else "Mute",
                    active = muted,
                    activeColor = palette.danger,
                    onClick = onToggleMute
                ) {
                    Icon(if (muted) Icons.Default.MicOff else Icons.Default.Mic, contentDescription = null)
                }
                CallBarAction(
                    label = "Deafen",
                    active = deafened,
                    activeColor = palette.danger,
                    onClick = onToggleDeafen
                ) {
                    Icon(if (deafened) Icons.Default.HeadsetOff else Icons.Default.Headset, contentDescription = null)
                }
                CallBarAction(
                    label = route.label,
                    active = false,
                    activeColor = palette.accent,
                    onClick = onCycleRoute
                ) {
                    Icon(
                        when (route) {
                            AudioOutputRoute.SPEAKER -> Icons.AutoMirrored.Filled.VolumeUp
                            AudioOutputRoute.EARPIECE -> Icons.Default.PhoneInTalk
                            AudioOutputRoute.HEADSET_BT -> Icons.Default.BluetoothAudio
                        },
                        contentDescription = null,
                        tint = palette.accent
                    )
                }
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    BadgedBox(
                        badge = {
                            if (unreadCount > 0) {
                                Badge(containerColor = palette.accent) {
                                    Text(
                                        text = if (unreadCount > 99) "99+" else unreadCount.toString(),
                                        color = palette.onAccent
                                    )
                                }
                            }
                        }
                    ) {
                        FilledIconButton(
                            onClick = onToggleChat,
                            colors = IconButtonDefaults.filledIconButtonColors(
                                containerColor = if (chatSelected) palette.accent else palette.surfaceElevated,
                                contentColor = if (chatSelected) palette.onAccent else palette.textPrimary
                            )
                        ) {
                            Icon(Icons.AutoMirrored.Filled.Chat, contentDescription = "Chat")
                        }
                    }
                    Text(
                        text = "Chat",
                        color = palette.textSecondary,
                        style = MaterialTheme.typography.labelSmall
                    )
                }
                CallBarAction(
                    label = "Leave",
                    active = true,
                    activeColor = palette.danger,
                    onClick = onDisconnect
                ) {
                    Icon(Icons.Default.CallEnd, contentDescription = null)
                }
            }
        }
    }
}

@Composable
private fun CallBarAction(
    label: String,
    active: Boolean,
    activeColor: Color,
    onClick: () -> Unit,
    icon: @Composable () -> Unit
) {
    val palette = LocalEkipPalette.current
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        FilledIconButton(
            onClick = onClick,
            colors = IconButtonDefaults.filledIconButtonColors(
                containerColor = if (active) activeColor else palette.surfaceElevated,
                contentColor = if (active) Color.White else palette.textPrimary
            ),
            content = icon
        )
        Text(
            text = label,
            color = palette.textSecondary,
            style = MaterialTheme.typography.labelSmall
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PeerControlSheet(
    peer: PeerUi,
    isLocalHost: Boolean,
    isSelf: Boolean,
    isWhisperActive: Boolean,
    onDismiss: () -> Unit,
    onVolumeChange: (Int) -> Unit,
    onMutedChange: (Boolean) -> Unit,
    onRxEnhanceChange: (Boolean) -> Unit,
    onWhisperToggle: (Boolean) -> Unit,
    onKick: (Boolean) -> Unit
) {
    val palette = LocalEkipPalette.current
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        contentColor = palette.textPrimary
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = peer.username,
                color = palette.textPrimary,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )
            Text(
                text = "Volume: ${peer.volumePct}%",
                color = palette.textSecondary,
                style = MaterialTheme.typography.labelMedium
            )
            Slider(
                value = peer.volumePct.toFloat(),
                onValueChange = { onVolumeChange(it.toInt()) },
                valueRange = 0f..200f
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("Local Mute", color = palette.textPrimary)
                Switch(
                    checked = peer.localMuted,
                    onCheckedChange = onMutedChange,
                    colors = ekipSwitchColors(palette)
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("RX Voice Enhance", color = palette.textPrimary)
                Switch(
                    checked = peer.rxEnhanced,
                    onCheckedChange = onRxEnhanceChange,
                    colors = ekipSwitchColors(palette)
                )
            }
            if (!isSelf) {
                OutlinedButton(
                    onClick = { onWhisperToggle(!isWhisperActive) },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(if (isWhisperActive) "Stop Whisper" else "Whisper to ${peer.username}")
                }
            }
            if (isLocalHost && !isSelf) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    OutlinedButton(
                        onClick = { onKick(false) },
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = palette.warning)
                    ) { Text("Kick") }
                    Button(
                        onClick = { onKick(true) },
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = palette.danger,
                            contentColor = Color.White
                        )
                    ) { Text("Ban") }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}
