package io.github.yasinaz.ekip.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.ClickableText
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BluetoothAudio
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Chat
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Headset
import androidx.compose.material.icons.filled.HeadsetOff
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.PhoneInTalk
import androidx.compose.material.icons.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.VolumeUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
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
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.session.AudioOutputRoute
import io.github.yasinaz.ekip.session.ChatMessageUi
import io.github.yasinaz.ekip.session.EkipUiState
import io.github.yasinaz.ekip.session.PeerUi
import io.github.yasinaz.ekip.session.PendingKnockUi
import io.github.yasinaz.ekip.session.RoomTab
import io.github.yasinaz.ekip.ui.theme.NordicFrost
import io.github.yasinaz.ekip.util.SafeUrlValidator
import uniffi.ekip_android.AndroidKnockDecision
import uniffi.ekip_android.AndroidSessionState
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ActiveRoomScreen(
    state: EkipUiState,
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
    onPeerVolume: (UShort, Int) -> Unit,
    onPeerMuted: (UShort, Boolean) -> Unit,
    onPeerRxEnhance: (UShort, Boolean) -> Unit,
    onWhisperTarget: (UShort?, Boolean) -> Unit,
    onKickPeer: (UShort, Boolean) -> Unit
) {
    var showSafetyDialog by remember { mutableStateOf(false) }
    var selectedPeerId by remember { mutableStateOf<UShort?>(null) }
    val selectedPeer = state.peers.firstOrNull { it.peerId == selectedPeerId }

    val statusColor = when (state.sessionState) {
        is AndroidSessionState.Connected, is AndroidSessionState.Hosting -> NordicFrost.Accent
        is AndroidSessionState.Connecting,
        is AndroidSessionState.Authenticating,
        is AndroidSessionState.WaitingForApproval,
        is AndroidSessionState.WaitingForHost,
        is AndroidSessionState.Migrating -> NordicFrost.Warning
        else -> NordicFrost.Danger
    }

    val statusLabel = when (val s = state.sessionState) {
        is AndroidSessionState.Hosting -> "Hosting"
        is AndroidSessionState.Connected -> "Connected"
        is AndroidSessionState.Connecting -> "Connecting…"
        is AndroidSessionState.Authenticating -> "Authenticating…"
        is AndroidSessionState.WaitingForApproval -> "Waiting for approval…"
        is AndroidSessionState.WaitingForHost -> "Waiting for host (#${s.attempt})"
        is AndroidSessionState.Migrating -> "Migrating to ${s.targetName}…"
        is AndroidSessionState.ReconnectPaused -> "Paused: ${s.reason}"
        is AndroidSessionState.Disconnected -> "Disconnected"
    }

    Scaffold(
        containerColor = NordicFrost.Background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = NordicFrost.Surface),
                title = {
                    Column {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(9.dp)
                                    .clip(CircleShape)
                                    .background(statusColor)
                            )
                            Text(
                                text = "$statusLabel · ${state.peers.size}",
                                color = NordicFrost.TextPrimary,
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            Surface(
                                color = NordicFrost.Accent.copy(alpha = 0.16f),
                                shape = RoundedCornerShape(6.dp),
                                border = BorderStroke(1.dp, NordicFrost.Accent.copy(alpha = 0.45f))
                            ) {
                                Text(
                                    text = state.securityBadgeLabel,
                                    color = NordicFrost.Accent,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = FontWeight.Bold,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                )
                            }
                        }
                        if (!state.safetyCode.isNullOrBlank()) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier
                                    .padding(top = 2.dp)
                                    .clickable { showSafetyDialog = true }
                            ) {
                                Icon(
                                    Icons.Default.Shield,
                                    contentDescription = null,
                                    tint = NordicFrost.AccentAlt,
                                    modifier = Modifier.size(12.dp)
                                )
                                Spacer(Modifier.width(4.dp))
                                Text(
                                    text = "Safety: ${state.safetyCode.take(12)}…",
                                    color = NordicFrost.AccentAlt,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace
                                )
                            }
                        }
                    }
                },
                actions = {
                    if (state.roomCode.isNotBlank()) {
                        IconButton(onClick = onCopyEkipId) {
                            Icon(
                                Icons.Default.ContentCopy,
                                contentDescription = "Copy EkipID",
                                tint = NordicFrost.TextPrimary
                            )
                        }
                    }
                    if (state.roomKeyActive) {
                        IconButton(onClick = onCopyRoomKey) {
                            Icon(
                                Icons.Default.Key,
                                contentDescription = "Copy Key",
                                tint = NordicFrost.Accent
                            )
                        }
                    }
                    if (state.isHost) {
                        IconButton(onClick = onToggleLock) {
                            Icon(
                                if (state.roomLocked) Icons.Default.Lock else Icons.Default.LockOpen,
                                contentDescription = if (state.roomLocked) "Unlock Room" else "Lock Room",
                                tint = if (state.roomLocked) NordicFrost.Warning else NordicFrost.TextPrimary
                            )
                        }
                    }
                    IconButton(onClick = onOpenSettings) {
                        Icon(
                            Icons.Default.Settings,
                            contentDescription = "Settings",
                            tint = NordicFrost.TextPrimary
                        )
                    }
                }
            )
        },
        bottomBar = {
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
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
        ) {
            // Host Knock Banner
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
                    onPeerClick = { selectedPeerId = it.peerId }
                )
            } else {
                ChatView(
                    messages = state.messages,
                    onSendChat = onSendChat
                )
            }
        }
    }

    if (showSafetyDialog) {
        AlertDialog(
            onDismissRequest = { showSafetyDialog = false },
            containerColor = NordicFrost.Surface,
            title = { Text("Room Safety Code", color = NordicFrost.TextPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = state.safetyCode ?: "Unavailable",
                        color = NordicFrost.Accent,
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold
                    )
                    Text(
                        text = "Compare this Safety Code with other peers over a trusted channel to confirm your session is free of interception.",
                        color = NordicFrost.TextSecondary,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { showSafetyDialog = false }) {
                    Text("Close", color = NordicFrost.Accent)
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
private fun KnockRequestBanner(
    knock: PendingKnockUi,
    onDecide: (AndroidKnockDecision) -> Unit
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = NordicFrost.SurfaceElevated),
        border = BorderStroke(1.dp, NordicFrost.AccentAlt.copy(alpha = 0.6f)),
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
                color = NordicFrost.TextPrimary,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onDecide(AndroidKnockDecision.ACCEPT) },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = NordicFrost.Accent,
                        contentColor = NordicFrost.OnAccent
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                ) { Text("Accept") }
                OutlinedButton(
                    onClick = { onDecide(AndroidKnockDecision.ACCEPT_AND_TRUST) },
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp)
                ) { Text("Accept & Trust") }
                OutlinedButton(
                    onClick = { onDecide(AndroidKnockDecision.REJECT) },
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = NordicFrost.Danger),
                    border = BorderStroke(1.dp, NordicFrost.Danger.copy(alpha = 0.6f)),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp)
                ) { Text("Reject") }
            }
        }
    }
}

@Composable
private fun VoiceView(
    state: EkipUiState,
    onPeerClick: (PeerUi) -> Unit
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        // Local mic activity indicator
        val micDotColor = when {
            state.muted || state.deafened -> NordicFrost.Danger
            state.localSpeaking -> NordicFrost.Accent
            else -> NordicFrost.TextSecondary
        }
        Card(
            colors = CardDefaults.cardColors(containerColor = NordicFrost.Surface),
            border = BorderStroke(1.dp, NordicFrost.Border),
            shape = RoundedCornerShape(12.dp)
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        modifier = Modifier
                            .size(10.dp)
                            .clip(CircleShape)
                            .background(micDotColor)
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = when {
                            state.deafened -> "Deafened"
                            state.muted -> "Mic Muted"
                            state.localSpeaking -> "Speaking"
                            state.micCaptureActive -> "Mic Ready"
                            else -> "Mic Standby"
                        },
                        color = NordicFrost.TextPrimary,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
                Text(
                    text = "${state.micLevelDb.toInt()} dBFS",
                    color = NordicFrost.TextSecondary,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace
                )
            }
        }

        if (state.peers.isEmpty()) {
            Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(
                    text = "Waiting for peers…",
                    color = NordicFrost.TextSecondary,
                    style = MaterialTheme.typography.bodyMedium
                )
            }
        } else {
            LazyVerticalGrid(
                columns = GridCells.Fixed(2),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxSize()
            ) {
                items(state.peers, key = { it.endpointId }) { peer ->
                    PeerCard(peer = peer, onClick = { onPeerClick(peer) })
                }
            }
        }
    }
}

@Composable
private fun PeerCard(peer: PeerUi, onClick: () -> Unit) {
    val borderColor = when {
        peer.whispering -> NordicFrost.AccentAlt
        peer.speaking -> NordicFrost.Accent
        else -> NordicFrost.Border
    }
    val initials = peer.username
        .trim()
        .split(' ')
        .filter { it.isNotEmpty() }
        .take(2)
        .joinToString("") { it.first().uppercaseChar().toString() }
        .ifEmpty { "?" }

    Card(
        colors = CardDefaults.cardColors(containerColor = NordicFrost.Surface),
        border = BorderStroke(if (peer.speaking || peer.whispering) 2.dp else 1.dp, borderColor),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Box(
                modifier = Modifier
                    .size(48.dp)
                    .clip(CircleShape)
                    .background(NordicFrost.SurfaceElevated),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = initials,
                    color = NordicFrost.Accent,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold
                )
            }
            Text(
                text = peer.username,
                color = NordicFrost.TextPrimary,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (peer.isHost) {
                    Surface(
                        color = NordicFrost.AccentAlt.copy(alpha = 0.2f),
                        shape = RoundedCornerShape(4.dp)
                    ) {
                        Text(
                            text = "HOST",
                            color = NordicFrost.AccentAlt,
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                        )
                    }
                }
                if (peer.muted || peer.localMuted) {
                    Icon(
                        Icons.Default.MicOff,
                        contentDescription = "Muted",
                        tint = NordicFrost.Danger,
                        modifier = Modifier.size(16.dp)
                    )
                }
                if (peer.deafened) {
                    Icon(
                        Icons.Default.HeadsetOff,
                        contentDescription = "Deafened",
                        tint = NordicFrost.Danger,
                        modifier = Modifier.size(16.dp)
                    )
                }
            }
        }
    }
}

@Composable
private fun ChatView(
    messages: List<ChatMessageUi>,
    onSendChat: (String) -> Unit
) {
    var draft by remember { mutableStateOf("") }
    val listState = rememberLazyListState()
    val context = LocalContext.current
    val timeFmt = remember { SimpleDateFormat("HH:mm", Locale.getDefault()) }

    LaunchedEffect(messages.size) {
        if (messages.isNotEmpty()) {
            listState.animateScrollToItem(messages.lastIndex)
        }
    }

    Column(modifier = Modifier.fillMaxSize()) {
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
                            Text(
                                text = msg.text,
                                color = NordicFrost.TextSecondary,
                                style = MaterialTheme.typography.labelSmall,
                                modifier = Modifier.padding(vertical = 2.dp)
                            )
                        }
                    }
                    is ChatMessageUi.User -> {
                        val align = if (msg.isSelf) Alignment.End else Alignment.Start
                        val bubbleColor = if (msg.isSelf) {
                            NordicFrost.Accent.copy(alpha = 0.16f)
                        } else {
                            NordicFrost.Surface
                        }
                        val annotated = remember(msg.text) {
                            buildAnnotatedString {
                                SafeUrlValidator.splitIntoSegments(msg.text).forEach { seg ->
                                    val url = seg.safeUrl
                                    if (url != null) {
                                        val start = length
                                        append(seg.text)
                                        addStyle(
                                            SpanStyle(
                                                color = NordicFrost.AccentAlt,
                                                textDecoration = TextDecoration.Underline
                                            ),
                                            start,
                                            length
                                        )
                                        addStringAnnotation(tag = "URL", annotation = url, start = start, end = length)
                                    } else {
                                        append(seg.text)
                                    }
                                }
                            }
                        }
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalAlignment = align
                        ) {
                            Card(
                                colors = CardDefaults.cardColors(containerColor = bubbleColor),
                                border = BorderStroke(1.dp, NordicFrost.Border),
                                shape = RoundedCornerShape(12.dp)
                            ) {
                                Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        Text(
                                            text = msg.senderName,
                                            color = NordicFrost.Accent,
                                            style = MaterialTheme.typography.labelSmall,
                                            fontWeight = FontWeight.SemiBold
                                        )
                                        Text(
                                            text = timeFmt.format(Date(msg.sentAtUnixMs.toLong())),
                                            color = NordicFrost.TextSecondary,
                                            style = MaterialTheme.typography.labelSmall
                                        )
                                    }
                                    Spacer(Modifier.height(2.dp))
                                    @Suppress("DEPRECATION")
                                    ClickableText(
                                        text = annotated,
                                        style = MaterialTheme.typography.bodyMedium.copy(
                                            color = NordicFrost.TextPrimary
                                        ),
                                        onClick = { offset ->
                                            annotated.getStringAnnotations("URL", offset, offset)
                                                .firstOrNull()
                                                ?.let { ann ->
                                                    val safe = SafeUrlValidator.sanitizeLink(ann.item)
                                                    if (safe != null) {
                                                        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(safe))
                                                        runCatching { context.startActivity(intent) }
                                                    }
                                                }
                                        }
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(NordicFrost.Surface)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                placeholder = { Text("Encrypted message…") },
                singleLine = true,
                modifier = Modifier.weight(1f),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = NordicFrost.Accent,
                    unfocusedBorderColor = NordicFrost.Border,
                    focusedTextColor = NordicFrost.TextPrimary,
                    unfocusedTextColor = NordicFrost.TextPrimary,
                    focusedContainerColor = NordicFrost.Background,
                    unfocusedContainerColor = NordicFrost.Background
                )
            )
            FilledIconButton(
                onClick = {
                    if (draft.isNotBlank()) {
                        onSendChat(draft)
                        draft = ""
                    }
                },
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = NordicFrost.Accent,
                    contentColor = NordicFrost.OnAccent
                )
            ) {
                Icon(Icons.Default.Send, contentDescription = "Send")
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
    Surface(
        color = NordicFrost.Surface,
        border = BorderStroke(1.dp, NordicFrost.Border)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
            verticalAlignment = Alignment.CenterVertically
        ) {
            FilledIconButton(
                onClick = onToggleMute,
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = if (muted) NordicFrost.Danger else NordicFrost.SurfaceElevated,
                    contentColor = Color.White
                )
            ) {
                Icon(
                    if (muted) Icons.Default.MicOff else Icons.Default.Mic,
                    contentDescription = if (muted) "Unmute" else "Mute"
                )
            }
            FilledIconButton(
                onClick = onToggleDeafen,
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = if (deafened) NordicFrost.Danger else NordicFrost.SurfaceElevated,
                    contentColor = Color.White
                )
            ) {
                Icon(
                    if (deafened) Icons.Default.HeadsetOff else Icons.Default.Headset,
                    contentDescription = if (deafened) "Undeafen" else "Deafen"
                )
            }
            FilledIconButton(
                onClick = onCycleRoute,
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = NordicFrost.SurfaceElevated,
                    contentColor = NordicFrost.Accent
                )
            ) {
                Icon(
                    when (route) {
                        AudioOutputRoute.SPEAKER -> Icons.Default.VolumeUp
                        AudioOutputRoute.EARPIECE -> Icons.Default.PhoneInTalk
                        AudioOutputRoute.HEADSET_BT -> Icons.Default.BluetoothAudio
                    },
                    contentDescription = "Audio output: ${route.label}"
                )
            }
            BadgedBox(
                badge = {
                    if (unreadCount > 0) {
                        Badge(containerColor = NordicFrost.Accent) {
                            Text(
                                text = if (unreadCount > 99) "99+" else unreadCount.toString(),
                                color = NordicFrost.OnAccent
                            )
                        }
                    }
                }
            ) {
                FilledIconButton(
                    onClick = onToggleChat,
                    colors = IconButtonDefaults.filledIconButtonColors(
                        containerColor = if (chatSelected) NordicFrost.Accent else NordicFrost.SurfaceElevated,
                        contentColor = if (chatSelected) NordicFrost.OnAccent else Color.White
                    )
                ) {
                    Icon(Icons.Default.Chat, contentDescription = "Chat")
                }
            }
            FilledIconButton(
                onClick = onDisconnect,
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = NordicFrost.Danger,
                    contentColor = Color.White
                )
            ) {
                Icon(Icons.Default.CallEnd, contentDescription = "Disconnect")
            }
        }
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
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = NordicFrost.Surface
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = peer.username,
                color = NordicFrost.TextPrimary,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )

            Text(
                text = "Volume: ${peer.volumePct}%",
                color = NordicFrost.TextSecondary,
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
                Text("Local Mute", color = NordicFrost.TextPrimary)
                Switch(checked = peer.localMuted, onCheckedChange = onMutedChange)
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("RX Voice Enhance", color = NordicFrost.TextPrimary)
                Switch(checked = peer.rxEnhanced, onCheckedChange = onRxEnhanceChange)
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
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = NordicFrost.Warning)
                    ) { Text("Kick") }
                    Button(
                        onClick = { onKick(true) },
                        modifier = Modifier.weight(1f),
                        colors = ButtonDefaults.buttonColors(containerColor = NordicFrost.Danger)
                    ) { Text("Ban") }
                }
            }

            Spacer(Modifier.height(16.dp))
        }
    }
}
