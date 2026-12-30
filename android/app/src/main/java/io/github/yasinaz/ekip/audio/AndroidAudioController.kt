package io.github.yasinaz.ekip.audio

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Process
import android.util.Log
import io.github.yasinaz.ekip.session.AudioOutputRoute
import uniffi.ekip_android.EkipAndroidEngine
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Low-latency, zero-boxing 48 kHz PCM16-LE audio controller bridging Android's
 * [AudioRecord] / [AudioTrack] to Rust's ring buffers in [EkipAndroidEngine].
 *
 * Enforces strict on-demand microphone privacy: [AudioRecord] is opened and held
 * ONLY while [EkipAndroidEngine.isMicCaptureNeeded] is true AND `RECORD_AUDIO` is granted.
 */
class AndroidAudioController(
    context: Context,
    private val engine: EkipAndroidEngine
) {
    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager

    private val lock = Any()
    private val captureRecoveryGen = AtomicLong(0L)
    private val playbackRecoveryGen = AtomicLong(0L)
    private val captureRetryCount = AtomicInteger(0)
    private val playbackRetryCount = AtomicInteger(0)

    @Volatile
    private var desiredCapture: Boolean = false

    @Volatile
    private var desiredPlayback: Boolean = false

    @Volatile
    private var hasMicPermissionCached: Boolean = false

    private var captureSessionActive: AtomicBoolean? = null
    private var playbackSessionActive: AtomicBoolean? = null
    private var captureThread: Thread? = null
    private var playbackThread: Thread? = null
    private var audioRecord: AudioRecord? = null
    private var captureReleaseLock: Any? = null
    private var echoCanceler: AcousticEchoCanceler? = null
    private var noiseSuppressor: NoiseSuppressor? = null
    private var audioTrack: AudioTrack? = null
    private var playbackReleaseLock: Any? = null

    @Volatile
    private var quietMicBoost: Boolean = false

    @Volatile
    private var currentRoute: AudioOutputRoute = AudioOutputRoute.SPEAKER

    @Volatile
    private var inCallAudioMode: Boolean = false

    fun setQuietMicBoost(enabled: Boolean) {
        quietMicBoost = enabled
        synchronized(lock) {
            runCatching { noiseSuppressor?.enabled = !enabled }
        }
    }

    /**
     * Activates or releases `MODE_IN_COMMUNICATION` and output routing.
     */
    fun setInCallMode(active: Boolean) {
        synchronized(lock) {
            if (active == inCallAudioMode) return
            inCallAudioMode = active
            if (active) {
                audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
                applyOutputRouteLocked(currentRoute)
                desiredPlayback = true
                playbackRetryCount.set(0)
                startPlaybackLocked()
            } else {
                desiredCapture = false
                desiredPlayback = false
                captureRecoveryGen.incrementAndGet()
                playbackRecoveryGen.incrementAndGet()
                captureRetryCount.set(0)
                playbackRetryCount.set(0)
                stopCaptureLocked()
                stopPlaybackLocked()
                restoreAudioModeLocked()
            }
        }
    }

    fun setOutputRoute(route: AudioOutputRoute) {
        synchronized(lock) {
            currentRoute = route
            if (inCallAudioMode) {
                applyOutputRouteLocked(route)
            }
        }
    }

    fun cycleOutputRoute(): AudioOutputRoute {
        val next = when (currentRoute) {
            AudioOutputRoute.SPEAKER -> AudioOutputRoute.EARPIECE
            AudioOutputRoute.EARPIECE -> AudioOutputRoute.HEADSET_BT
            AudioOutputRoute.HEADSET_BT -> AudioOutputRoute.SPEAKER
        }
        setOutputRoute(next)
        return next
    }

    /**
     * Synchronizes [AudioRecord] lifetime strictly with `needed && hasMicPermission`.
     */
    fun syncMicCapture(needed: Boolean, hasMicPermission: Boolean) {
        synchronized(lock) {
            hasMicPermissionCached = hasMicPermission
            if (needed && hasMicPermission) {
                desiredPlayback = true
                desiredCapture = true
                if (playbackSessionActive?.get() != true) {
                    playbackRetryCount.set(0)
                    startPlaybackLocked()
                }
                if (captureSessionActive?.get() != true) {
                    captureRetryCount.set(0)
                    startCaptureLocked()
                }
            } else {
                desiredCapture = false
                captureRecoveryGen.incrementAndGet()
                captureRetryCount.set(0)
                stopCaptureLocked()
                if (!inCallAudioMode) {
                    desiredPlayback = false
                    playbackRecoveryGen.incrementAndGet()
                    playbackRetryCount.set(0)
                    stopPlaybackLocked()
                }
            }
        }
    }

    fun stopAll() {
        synchronized(lock) {
            inCallAudioMode = false
            desiredCapture = false
            desiredPlayback = false
            captureRecoveryGen.incrementAndGet()
            playbackRecoveryGen.incrementAndGet()
            captureRetryCount.set(0)
            playbackRetryCount.set(0)
            stopCaptureLocked()
            stopPlaybackLocked()
            restoreAudioModeLocked()
        }
    }

    @SuppressLint("MissingPermission")
    private fun startCaptureLocked() {
        if (captureSessionActive?.get() == true) return
        val minBuf = AudioRecord.getMinBufferSize(
            SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        if (minBuf <= 0) return
        val bufferSize = maxOf(minBuf, CAPTURE_FRAME_BYTES * 4)

        val record = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufferSize
            )
        } catch (_: Exception) {
            return
        }
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            return
        }

        // Attach hardware AEC; disable platform NS when Raw Mode (quiet_mic_boost) is active.
        val sessionId = record.audioSessionId
        val localAec = if (AcousticEchoCanceler.isAvailable()) {
            runCatching {
                AcousticEchoCanceler.create(sessionId)?.apply { enabled = true }
            }.getOrNull()
        } else null
        val localNs = if (NoiseSuppressor.isAvailable()) {
            runCatching {
                NoiseSuppressor.create(sessionId)?.apply { enabled = !quietMicBoost }
            }.getOrNull()
        } else null

        val releaseLock = Any()
        val sessionFlag = AtomicBoolean(true)
        val sessionGen = captureRecoveryGen.incrementAndGet()
        var released = false
        echoCanceler = localAec
        noiseSuppressor = localNs
        audioRecord = record
        captureReleaseLock = releaseLock
        captureSessionActive = sessionFlag
        record.startRecording()

        captureThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val pcmBuffer = ByteArray(CAPTURE_FRAME_BYTES)
            var consecutiveErrors = 0
            var failedDueToError = false
            var retryResetDone = false
            try {
                while (sessionFlag.get()) {
                    val read = record.read(pcmBuffer, 0, pcmBuffer.size, AudioRecord.READ_BLOCKING)
                    when {
                        read > 0 -> {
                            consecutiveErrors = 0
                            if (!retryResetDone && captureRecoveryGen.get() == sessionGen) {
                                captureRetryCount.set(0)
                                retryResetDone = true
                            }
                            if (read == pcmBuffer.size) {
                                engine.pushCapturePcm16Le(pcmBuffer)
                            } else {
                                engine.pushCapturePcm16Le(pcmBuffer.copyOf(read))
                            }
                        }
                        read == AudioRecord.ERROR_DEAD_OBJECT || read == AudioRecord.ERROR_INVALID_OPERATION -> {
                            Log.w(TAG, "AudioRecord fatal read error=$read; stopping capture loop")
                            failedDueToError = true
                            sessionFlag.set(false)
                            break
                        }
                        else -> {
                            consecutiveErrors++
                            if (consecutiveErrors >= MAX_CONSECUTIVE_AUDIO_ERRORS) {
                                Log.w(TAG, "AudioRecord repeated read error/empty=$read; stopping capture loop")
                                failedDueToError = true
                                sessionFlag.set(false)
                                break
                            }
                            try {
                                Thread.sleep(AUDIO_ERROR_BACKOFF_MS)
                            } catch (_: InterruptedException) {
                                break
                            }
                        }
                    }
                }
            } finally {
                synchronized(releaseLock) {
                    if (!released) {
                        released = true
                        runCatching { localAec?.release() }
                        runCatching { localNs?.release() }
                        runCatching { record.stop() }
                        runCatching { record.release() }
                    }
                }
                if (failedDueToError) {
                    scheduleCaptureRecovery(sessionGen, sessionFlag)
                }
            }
        }, "ekip-android-capture").apply {
            isDaemon = true
            start()
        }
    }

    private fun stopCaptureLocked() {
        captureSessionActive?.set(false)
        captureSessionActive = null
        val record = audioRecord
        val releaseLock = captureReleaseLock
        val t = captureThread
        audioRecord = null
        captureReleaseLock = null
        echoCanceler = null
        noiseSuppressor = null
        captureThread = null
        if (record != null && releaseLock != null) {
            synchronized(releaseLock) {
                runCatching { record.stop() }
            }
        }
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(500) }
            // Thread owns releasing `record`/effects in its `finally` block so release() never races read().
            if (t.isAlive) {
                Log.w(TAG, "Capture thread still stopping after 500ms; deferring AudioRecord release to thread exit")
            }
        }
    }

    private fun scheduleCaptureRecovery(expectedGen: Long, failedFlag: AtomicBoolean) {
        if (!desiredCapture || !hasMicPermissionCached || captureRecoveryGen.get() != expectedGen) {
            return
        }
        val attempt = captureRetryCount.getAndIncrement()
        if (attempt >= RECOVERY_BACKOFF_MS.size) {
            Log.w(TAG, "AudioRecord recovery exhausted after ${RECOVERY_BACKOFF_MS.size} attempts")
            return
        }
        val delayMs = RECOVERY_BACKOFF_MS[attempt]
        Log.i(TAG, "Scheduling AudioRecord recovery attempt ${attempt + 1} in ${delayMs}ms")
        Thread({
            try {
                Thread.sleep(delayMs)
            } catch (_: InterruptedException) {
                return@Thread
            }
            synchronized(lock) {
                if (!desiredCapture || !hasMicPermissionCached || captureRecoveryGen.get() != expectedGen) {
                    return@Thread
                }
                if (captureSessionActive === failedFlag) {
                    captureSessionActive = null
                    audioRecord = null
                    captureReleaseLock = null
                    echoCanceler = null
                    noiseSuppressor = null
                    captureThread = null
                }
                startCaptureLocked()
            }
        }, "ekip-capture-recovery").apply {
            isDaemon = true
            start()
        }
    }

    private fun startPlaybackLocked() {
        if (playbackSessionActive?.get() == true) return
        val minBuf = AudioTrack.getMinBufferSize(
            SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_OUT_STEREO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        if (minBuf <= 0) return
        val bufferSize = maxOf(minBuf, PLAYBACK_FRAME_BYTES * 3)

        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build()
        val format = AudioFormat.Builder()
            .setSampleRate(SAMPLE_RATE_HZ)
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
            .build()

        val track = try {
            AudioTrack.Builder()
                .setAudioAttributes(attrs)
                .setAudioFormat(format)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bufferSize)
                .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
                .build()
        } catch (_: Exception) {
            return
        }
        if (track.state != AudioTrack.STATE_INITIALIZED) {
            track.release()
            return
        }

        val releaseLock = Any()
        val sessionFlag = AtomicBoolean(true)
        val sessionGen = playbackRecoveryGen.incrementAndGet()
        var released = false
        audioTrack = track
        playbackReleaseLock = releaseLock
        playbackSessionActive = sessionFlag
        track.play()

        playbackThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val silence = ByteArray(PLAYBACK_FRAME_BYTES)
            var consecutiveErrors = 0
            var failedDueToError = false
            var retryResetDone = false
            try {
                while (sessionFlag.get()) {
                    val frame = runCatching {
                        engine.pullPlaybackPcm16Le(FRAME_SAMPLES.toUInt())
                    }.getOrDefault(silence)
                    if (frame.isEmpty()) {
                        try {
                            Thread.sleep(AUDIO_ERROR_BACKOFF_MS)
                        } catch (_: InterruptedException) {
                            break
                        }
                        continue
                    }
                    val written = track.write(frame, 0, frame.size, AudioTrack.WRITE_BLOCKING)
                    when {
                        written > 0 -> {
                            consecutiveErrors = 0
                            if (!retryResetDone && playbackRecoveryGen.get() == sessionGen) {
                                playbackRetryCount.set(0)
                                retryResetDone = true
                            }
                        }
                        written == AudioTrack.ERROR_DEAD_OBJECT || written == AudioTrack.ERROR_INVALID_OPERATION -> {
                            Log.w(TAG, "AudioTrack fatal write error=$written; stopping playback loop")
                            failedDueToError = true
                            sessionFlag.set(false)
                            break
                        }
                        else -> {
                            consecutiveErrors++
                            if (consecutiveErrors >= MAX_CONSECUTIVE_AUDIO_ERRORS) {
                                Log.w(TAG, "AudioTrack repeated write error/empty=$written; stopping playback loop")
                                failedDueToError = true
                                sessionFlag.set(false)
                                break
                            }
                            try {
                                Thread.sleep(AUDIO_ERROR_BACKOFF_MS)
                            } catch (_: InterruptedException) {
                                break
                            }
                        }
                    }
                }
            } finally {
                synchronized(releaseLock) {
                    if (!released) {
                        released = true
                        runCatching { track.pause() }
                        runCatching { track.flush() }
                        runCatching { track.stop() }
                        runCatching { track.release() }
                    }
                }
                if (failedDueToError) {
                    schedulePlaybackRecovery(sessionGen, sessionFlag)
                }
            }
        }, "ekip-android-playback").apply {
            isDaemon = true
            start()
        }
    }

    private fun stopPlaybackLocked() {
        playbackSessionActive?.set(false)
        playbackSessionActive = null
        val track = audioTrack
        val releaseLock = playbackReleaseLock
        val t = playbackThread
        audioTrack = null
        playbackReleaseLock = null
        playbackThread = null
        if (track != null && releaseLock != null) {
            synchronized(releaseLock) {
                runCatching { track.pause() }
                runCatching { track.flush() }
                runCatching { track.stop() }
            }
        }
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(500) }
            // Thread owns releasing `track` in its `finally` block so release() never races write().
            if (t.isAlive) {
                Log.w(TAG, "Playback thread still stopping after 500ms; deferring AudioTrack release to thread exit")
            }
        }
    }

    private fun schedulePlaybackRecovery(expectedGen: Long, failedFlag: AtomicBoolean) {
        if (!desiredPlayback || playbackRecoveryGen.get() != expectedGen) {
            return
        }
        val attempt = playbackRetryCount.getAndIncrement()
        if (attempt >= RECOVERY_BACKOFF_MS.size) {
            Log.w(TAG, "AudioTrack recovery exhausted after ${RECOVERY_BACKOFF_MS.size} attempts")
            return
        }
        val delayMs = RECOVERY_BACKOFF_MS[attempt]
        Log.i(TAG, "Scheduling AudioTrack recovery attempt ${attempt + 1} in ${delayMs}ms")
        Thread({
            try {
                Thread.sleep(delayMs)
            } catch (_: InterruptedException) {
                return@Thread
            }
            synchronized(lock) {
                if (!desiredPlayback || playbackRecoveryGen.get() != expectedGen) {
                    return@Thread
                }
                if (playbackSessionActive === failedFlag) {
                    playbackSessionActive = null
                    audioTrack = null
                    playbackReleaseLock = null
                    playbackThread = null
                }
                startPlaybackLocked()
            }
        }, "ekip-playback-recovery").apply {
            isDaemon = true
            start()
        }
    }

    private fun applyOutputRouteLocked(route: AudioOutputRoute) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val devices = audioManager.availableCommunicationDevices
            val target = when (route) {
                AudioOutputRoute.SPEAKER -> devices.firstOrNull {
                    it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
                }
                AudioOutputRoute.EARPIECE -> devices.firstOrNull {
                    it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
                }
                AudioOutputRoute.HEADSET_BT -> devices.firstOrNull {
                    it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                        it.type == AudioDeviceInfo.TYPE_BLE_HEADSET ||
                        it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET ||
                        it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                        it.type == AudioDeviceInfo.TYPE_USB_HEADSET
                } ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
            }
            if (target != null) {
                audioManager.setCommunicationDevice(target)
            }
        } else {
            @Suppress("DEPRECATION")
            when (route) {
                AudioOutputRoute.SPEAKER -> {
                    audioManager.stopBluetoothSco()
                    audioManager.isBluetoothScoOn = false
                    audioManager.isSpeakerphoneOn = true
                }
                AudioOutputRoute.EARPIECE -> {
                    audioManager.stopBluetoothSco()
                    audioManager.isBluetoothScoOn = false
                    audioManager.isSpeakerphoneOn = false
                }
                AudioOutputRoute.HEADSET_BT -> {
                    audioManager.isSpeakerphoneOn = false
                    audioManager.startBluetoothSco()
                    audioManager.isBluetoothScoOn = true
                }
            }
        }
    }

    private fun restoreAudioModeLocked() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            runCatching { audioManager.clearCommunicationDevice() }
        } else {
            @Suppress("DEPRECATION")
            runCatching {
                audioManager.stopBluetoothSco()
                audioManager.isBluetoothScoOn = false
                audioManager.isSpeakerphoneOn = false
            }
        }
        runCatching { audioManager.mode = AudioManager.MODE_NORMAL }
    }

    companion object {
        private const val TAG = "AndroidAudioController"
        private const val AUDIO_ERROR_BACKOFF_MS = 15L
        private const val MAX_CONSECUTIVE_AUDIO_ERRORS = 25
        private val RECOVERY_BACKOFF_MS = longArrayOf(250L, 500L, 1000L, 1500L, 2000L)
        const val SAMPLE_RATE_HZ = 48_000
        const val FRAME_SAMPLES = 960 // 20 ms at 48 kHz
        const val CAPTURE_FRAME_BYTES = FRAME_SAMPLES * 2 // mono PCM16
        const val PLAYBACK_FRAME_BYTES = FRAME_SAMPLES * 4 // stereo PCM16
    }
}
