package io.github.yasinaz.ekip.service

import android.Manifest
import android.app.ForegroundServiceStartNotAllowedException
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import io.github.yasinaz.ekip.EkipApplication
import io.github.yasinaz.ekip.MainActivity
import io.github.yasinaz.ekip.R

/**
 * Foreground microphone service keeping active encrypted voice calls alive when the screen
 * locks or rotates. Never started on the Login screen; Android 14+ compliant.
 */
class EkipCallService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ensureNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val manager = (application as EkipApplication).sessionManager
        when (intent?.action) {
            ACTION_TOGGLE_MUTE -> {
                manager.toggleMute()
                updateNotification(
                    muted = manager.uiState.value.muted,
                    securityBadge = manager.uiState.value.securityBadgeLabel,
                    peerCount = manager.uiState.value.peers.size
                )
            }
            ACTION_DISCONNECT -> {
                manager.disconnect()
                stopSelf()
            }
            ACTION_UPDATE -> {
                updateNotification(
                    muted = intent.getBooleanExtra(EXTRA_MUTED, false),
                    securityBadge = intent.getStringExtra(EXTRA_SECURITY_BADGE) ?: "PQ",
                    peerCount = intent.getIntExtra(EXTRA_PEER_COUNT, 0)
                )
            }
            else -> {
                if (!hasMicPermission()) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                val notification = buildNotification(
                    muted = intent?.getBooleanExtra(EXTRA_MUTED, false) ?: false,
                    securityBadge = intent?.getStringExtra(EXTRA_SECURITY_BADGE) ?: "PQ",
                    peerCount = intent?.getIntExtra(EXTRA_PEER_COUNT, 0) ?: 0
                )
                try {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        startForeground(
                            NOTIFICATION_ID,
                            notification,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                        )
                    } else {
                        startForeground(NOTIFICATION_ID, notification)
                    }
                } catch (e: SecurityException) {
                    Log.w(TAG, "Unable to promote call service to foreground (permission denied)", e)
                    stopSelf()
                } catch (e: IllegalStateException) {
                    Log.w(TAG, "Unable to promote call service to foreground (invalid state)", e)
                    stopSelf()
                } catch (e: RuntimeException) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && e is ForegroundServiceStartNotAllowedException) {
                        Log.w(TAG, "Foreground call service start not allowed while backgrounded", e)
                        stopSelf()
                    } else {
                        throw e
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
        super.onDestroy()
    }

    private fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (nm.getNotificationChannel(CHANNEL_ID) != null) return
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.call_channel_name),
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = getString(R.string.call_channel_description)
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    private fun updateNotification(muted: Boolean, securityBadge: String, peerCount: Int) {
        try {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.notify(NOTIFICATION_ID, buildNotification(muted, securityBadge, peerCount))
        } catch (e: SecurityException) {
            Log.w(TAG, "Notification update skipped (permission revoked)", e)
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Notification update skipped (invalid state)", e)
        }
    }

    private fun buildNotification(
        muted: Boolean,
        securityBadge: String,
        peerCount: Int
    ): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val muteIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, EkipCallService::class.java).apply { action = ACTION_TOGGLE_MUTE },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val disconnectIntent = PendingIntent.getService(
            this,
            2,
            Intent(this, EkipCallService::class.java).apply { action = ACTION_DISCONNECT },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val peerLabel = if (peerCount == 1) "1 peer" else "$peerCount peers"
        val muteLabel = if (muted) "Unmute" else "Mute"

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_ekip)
            .setContentTitle("Ekip · Connected ($securityBadge)")
            .setContentText("$peerLabel · ${if (muted) "Mic muted" else "Mic active"}")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openIntent)
            .addAction(0, muteLabel, muteIntent)
            .addAction(0, "Disconnect", disconnectIntent)
            .build()
    }

    companion object {
        private const val TAG = "EkipCallService"
        private const val CHANNEL_ID = "ekip_voice_call"
        private const val NOTIFICATION_ID = 7001

        private const val ACTION_START = "io.github.yasinaz.ekip.action.START_CALL"
        private const val ACTION_UPDATE = "io.github.yasinaz.ekip.action.UPDATE_CALL"
        private const val ACTION_TOGGLE_MUTE = "io.github.yasinaz.ekip.action.TOGGLE_MUTE"
        private const val ACTION_DISCONNECT = "io.github.yasinaz.ekip.action.DISCONNECT"

        private const val EXTRA_MUTED = "muted"
        private const val EXTRA_SECURITY_BADGE = "security_badge"
        private const val EXTRA_PEER_COUNT = "peer_count"

        fun start(context: Context, muted: Boolean, securityBadge: String, peerCount: Int): Boolean {
            val hasMic = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.RECORD_AUDIO
            ) == PackageManager.PERMISSION_GRANTED
            if (!hasMic) return false
            val intent = Intent(context, EkipCallService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_MUTED, muted)
                putExtra(EXTRA_SECURITY_BADGE, securityBadge)
                putExtra(EXTRA_PEER_COUNT, peerCount)
            }
            return try {
                ContextCompat.startForegroundService(context, intent)
                true
            } catch (e: SecurityException) {
                Log.w(TAG, "startForegroundService denied", e)
                false
            } catch (e: IllegalStateException) {
                Log.w(TAG, "startForegroundService failed (illegal state)", e)
                false
            } catch (e: RuntimeException) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && e is ForegroundServiceStartNotAllowedException) {
                    Log.w(TAG, "startForegroundService blocked while backgrounded", e)
                    false
                } else {
                    throw e
                }
            }
        }

        fun update(context: Context, muted: Boolean, securityBadge: String, peerCount: Int) {
            val intent = Intent(context, EkipCallService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_MUTED, muted)
                putExtra(EXTRA_SECURITY_BADGE, securityBadge)
                putExtra(EXTRA_PEER_COUNT, peerCount)
            }
            try {
                context.startService(intent)
            } catch (e: SecurityException) {
                Log.w(TAG, "Unable to update call notification service (permission denied)", e)
            } catch (e: IllegalStateException) {
                Log.w(TAG, "Unable to update call notification service while backgrounded", e)
            }
        }

        fun stop(context: Context) {
            try {
                context.stopService(Intent(context, EkipCallService::class.java))
            } catch (e: IllegalStateException) {
                Log.w(TAG, "stopService skipped", e)
            }
        }
    }
}
