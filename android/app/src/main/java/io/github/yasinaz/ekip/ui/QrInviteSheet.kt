package io.github.yasinaz.ekip.ui

import android.content.Intent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.yasinaz.ekip.ui.theme.LocalEkipPalette
import io.github.yasinaz.ekip.ui.theme.ekipSwitchColors
import uniffi.ekip_android.QrMatrixData

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QrInviteSheet(
    roomCode: String,
    hasActiveRoomKey: Boolean,
    renderQr: (includeRoomKey: Boolean) -> QrMatrixData?,
    onCopyEkipId: () -> Unit,
    onDismiss: () -> Unit
) {
    val palette = LocalEkipPalette.current
    val context = LocalContext.current
    // Always unchecked by default and reset on dismiss
    var includeRoomKey by remember { mutableStateOf(false) }

    DisposableEffect(Unit) {
        onDispose { includeRoomKey = false }
    }

    val qrMatrix = remember(roomCode, includeRoomKey) { renderQr(includeRoomKey) }

    ModalBottomSheet(
        onDismissRequest = {
            includeRoomKey = false
            onDismiss()
        },
        containerColor = palette.surface,
        contentColor = palette.textPrimary
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp, vertical = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "Invite to Room",
                color = palette.textPrimary,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold
            )

            // High-contrast white quiet zone so cameras scan reliably across all 4 themes
            Card(
                colors = CardDefaults.cardColors(containerColor = Color.White),
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier
                    .fillMaxWidth(0.72f)
                    .aspectRatio(1f)
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .aspectRatio(1f)
                        .padding(14.dp)
                ) {
                    if (qrMatrix != null && qrMatrix.size > 0u) {
                        val n = qrMatrix.size.toInt()
                        Canvas(
                            modifier = Modifier
                                .fillMaxWidth()
                                .aspectRatio(1f)
                                .background(Color.White)
                        ) {
                            val cell = size.width / n.toFloat()
                            for (y in 0 until n) {
                                for (x in 0 until n) {
                                    val idx = y * n + x
                                    if (idx < qrMatrix.modules.size && qrMatrix.modules[idx] == 1.toByte()) {
                                        drawRect(
                                            color = Color.Black,
                                            topLeft = Offset(x * cell, y * cell),
                                            size = Size(cell + 0.5f, cell + 0.5f)
                                        )
                                    }
                                }
                            }
                        }
                    } else {
                        Text(
                            text = "Unable to generate QR code",
                            color = Color.Black,
                            modifier = Modifier.align(Alignment.Center)
                        )
                    }
                }
            }

            Text(
                text = roomCode,
                color = palette.textSecondary,
                fontFamily = FontFamily.Monospace,
                style = MaterialTheme.typography.labelSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )

            if (hasActiveRoomKey) {
                Card(
                    colors = CardDefaults.cardColors(containerColor = palette.background),
                    border = BorderStroke(
                        1.dp,
                        if (includeRoomKey) palette.warning else palette.border
                    ),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "Include Room Key (Sensitive)",
                                color = palette.textPrimary,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium
                            )
                            Switch(
                                checked = includeRoomKey,
                                onCheckedChange = { includeRoomKey = it },
                                colors = ekipSwitchColors(palette)
                            )
                        }
                        if (includeRoomKey) {
                            Text(
                                text = "Only enable for in-person/private screen scanning — do not stream.",
                                color = palette.warning,
                                style = MaterialTheme.typography.labelSmall
                            )
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Button(
                    onClick = onCopyEkipId,
                    modifier = Modifier.weight(1f),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.accent,
                        contentColor = palette.onAccent
                    )
                ) {
                    Icon(Icons.Default.ContentCopy, contentDescription = null)
                    Spacer(Modifier.width(6.dp))
                    Text("Copy EkipID")
                }
                OutlinedButton(
                    onClick = {
                        val sendIntent = Intent(Intent.ACTION_SEND).apply {
                            type = "text/plain"
                            putExtra(Intent.EXTRA_TEXT, roomCode)
                        }
                        context.startActivity(Intent.createChooser(sendIntent, "Share EkipID"))
                    },
                    modifier = Modifier.weight(1f)
                ) {
                    Icon(Icons.Default.Share, contentDescription = null)
                    Spacer(Modifier.width(6.dp))
                    Text("Share EkipID")
                }
            }

            Spacer(Modifier.height(16.dp))
        }
    }
}
