package io.github.yasinaz.ekip

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalView
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.yasinaz.ekip.data.EkipThemeId
import io.github.yasinaz.ekip.session.RoomTab
import io.github.yasinaz.ekip.ui.ActiveRoomScreen
import io.github.yasinaz.ekip.ui.ConnectScreen
import io.github.yasinaz.ekip.ui.QrScannerScreen
import io.github.yasinaz.ekip.ui.SettingsSheet
import io.github.yasinaz.ekip.ui.theme.EkipTheme
import io.github.yasinaz.ekip.ui.theme.paletteForTheme

class MainActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val manager = (application as EkipApplication).sessionManager

        setContent {
            val state by manager.uiState.collectAsStateWithLifecycle()
            val palette = paletteForTheme(state.settings.themeId)
            val view = LocalView.current
            SideEffect {
                val isLight = state.settings.themeId == EkipThemeId.DAYLIGHT
                val insetsController = WindowCompat.getInsetsController(window, view)
                insetsController.isAppearanceLightStatusBars = isLight
                insetsController.isAppearanceLightNavigationBars = isLight
                @Suppress("DEPRECATION")
                window.statusBarColor = palette.background.toArgb()
                @Suppress("DEPRECATION")
                window.navigationBarColor = palette.background.toArgb()
            }
            EkipTheme(themeId = state.settings.themeId) {
                var showSettings by remember { mutableStateOf(false) }
                var showQrScanner by remember { mutableStateOf(false) }
                var scannedRoomCode by remember { mutableStateOf<String?>(null) }
                var scannedRoomKey by remember { mutableStateOf<String?>(null) }
                var pendingAction by remember { mutableStateOf<(() -> Unit)?>(null) }

                val permissionLauncher = rememberLauncherForActivityResult(
                    ActivityResultContracts.RequestMultiplePermissions()
                ) { results ->
                    val micGranted = results[Manifest.permission.RECORD_AUDIO] == true ||
                        hasPermission(Manifest.permission.RECORD_AUDIO)
                    val action = pendingAction
                    pendingAction = null
                    if (micGranted) {
                        action?.invoke()
                    } else {
                        Toast.makeText(
                            this,
                            "Microphone permission is required for voice calls.",
                            Toast.LENGTH_LONG
                        ).show()
                    }
                }

                val cameraPermissionLauncher = rememberLauncherForActivityResult(
                    ActivityResultContracts.RequestPermission()
                ) { granted ->
                    if (granted) {
                        showQrScanner = true
                    } else {
                        Toast.makeText(
                            this,
                            "Camera permission is required to scan QR codes.",
                            Toast.LENGTH_LONG
                        ).show()
                    }
                }

                fun ensurePermissionsThen(block: () -> Unit) {
                    val missing = mutableListOf<String>()
                    if (!hasPermission(Manifest.permission.RECORD_AUDIO)) {
                        missing += Manifest.permission.RECORD_AUDIO
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        !hasPermission(Manifest.permission.POST_NOTIFICATIONS)
                    ) {
                        missing += Manifest.permission.POST_NOTIFICATIONS
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                        !hasPermission(Manifest.permission.BLUETOOTH_CONNECT)
                    ) {
                        missing += Manifest.permission.BLUETOOTH_CONNECT
                    }
                    if (missing.isEmpty()) {
                        block()
                    } else {
                        pendingAction = block
                        permissionLauncher.launch(missing.toTypedArray())
                    }
                }

                LaunchedEffect(state.statusBanner) {
                    val banner = state.statusBanner
                    if (!banner.isNullOrBlank()) {
                        Toast.makeText(this@MainActivity, banner, Toast.LENGTH_SHORT).show()
                        manager.clearBanner()
                    }
                }

                val initialRoomKey = remember { manager.loadRememberedRoomKey().orEmpty() }

                if (showQrScanner) {
                    QrScannerScreen(
                        onScanned = { raw ->
                            val parsed = manager.parseInviteQr(raw)
                            showQrScanner = false
                            if (parsed != null) {
                                scannedRoomCode = parsed.roomCode
                                scannedRoomKey = parsed.roomKey
                                Toast.makeText(this, "QR code loaded", Toast.LENGTH_SHORT).show()
                            } else {
                                Toast.makeText(this, "Invalid Ekip QR code", Toast.LENGTH_SHORT).show()
                            }
                        },
                        onClose = { showQrScanner = false }
                    )
                } else if (state.isInRoom) {
                    ActiveRoomScreen(
                        state = state,
                        renderInviteQr = { includeKey -> manager.renderInviteQr(includeKey) },
                        onOpenSettings = { showSettings = true },
                        onCopyEkipId = { manager.copyToClipboard("EkipID", state.roomCode) },
                        onCopyRoomKey = { manager.copyActiveRoomKey() },
                        onToggleLock = { manager.setRoomLocked(!state.roomLocked) },
                        onDecideKnock = { reqId, decision -> manager.decideKnock(reqId, decision) },
                        onSelectTab = { tab: RoomTab -> manager.setActiveRoomTab(tab) },
                        onToggleMute = { manager.toggleMute() },
                        onToggleDeafen = { manager.toggleDeafen() },
                        onCycleAudioRoute = { manager.cycleOutputRoute() },
                        onDisconnect = { manager.disconnect() },
                        onSendChat = { manager.sendChat(it) },
                        onSendAttachment = { name, bytes -> manager.sendAttachment(name, bytes) },
                        onError = { manager.showError(it) },
                        onBanner = { manager.showBanner(it) },
                        onPeerVolume = { pid, vol -> manager.setPeerVolume(pid, vol) },
                        onPeerMuted = { pid, muted -> manager.setPeerMuted(pid, muted) },
                        onPeerRxEnhance = { pid, enh -> manager.setPeerRxEnhance(pid, enh) },
                        onWhisperTarget = { pid, active -> manager.setWhisperTarget(pid, active) },
                        onKickPeer = { pid, ban -> manager.kickPeer(pid, ban) }
                    )
                } else {
                    ConnectScreen(
                        state = state,
                        initialRoomKey = initialRoomKey,
                        scannedRoomCode = scannedRoomCode,
                        scannedRoomKey = scannedRoomKey,
                        onClearScanned = {
                            scannedRoomCode = null
                            scannedRoomKey = null
                        },
                        onOpenSettings = { showSettings = true },
                        onOpenQrScanner = {
                            if (hasPermission(Manifest.permission.CAMERA)) {
                                showQrScanner = true
                            } else {
                                cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
                            }
                        },
                        onPasteClipboard = { manager.readClipboardText() },
                        onGenerateRoomKey = { manager.generateRoomKey() },
                        onCopyRoomKey = { manager.copyToClipboard("Room Key", it) },
                        onRememberRoomKeyChanged = { manager.setRememberRoomKey(it) },
                        onJoinRoom = { ekipId, displayName, roomKey ->
                            ensurePermissionsThen { manager.joinRoom(ekipId, displayName, roomKey) }
                        },
                        onHostRoom = { displayName, mode, roomKey ->
                            ensurePermissionsThen { manager.hostRoom(displayName, mode, roomKey) }
                        }
                    )
                }

                if (showSettings) {
                    SettingsSheet(
                        state = state,
                        onDismiss = { showSettings = false },
                        onSaveSettings = { manager.updateSettings(it) },
                        onSetMicTest = { enabled ->
                            if (enabled) {
                                ensurePermissionsThen { manager.setMicTest(true) }
                            } else {
                                manager.setMicTest(false)
                            }
                        },
                        onRevokeTrusted = { manager.revokeTrusted(it) },
                        onUnbanPeer = { manager.unbanPeer(it) }
                    )
                }
            }
        }
    }

    private fun hasPermission(permission: String): Boolean {
        return ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED
    }
}
