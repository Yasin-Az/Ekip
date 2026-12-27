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
import io.github.yasinaz.ekip.session.AudioOutputRoute
import uniffi.ekip_android.EkipAndroidEngine
import java.util.concurrent.atomic.AtomicBoolean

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
    private val captureRunning = AtomicBoolean(false)
    private val playbackRunning = AtomicBoolean(false)

    private var captureThread: Thread? = null
    private var playbackThread: Thread? = null
    private var audioRecord: AudioRecord? = null
    private var echoCanceler: AcousticEchoCanceler? = null
    private var noiseSuppressor: NoiseSuppressor? = null
    private var audioTrack: AudioTrack? = null

    @Volatile
    private var quietMicBoost: Boolean = false

    @Volatile
    private var currentRoute: AudioOutputRoute = AudioOutputRoute.SPEAKER

    @Volatile
    private var inCallAudioMode: Boolean = false

    fun setQuietMicBoost(enabled: Boolean) {
        quietMicBoost = enabled
        synchronized(lock) {
            noiseSuppressor?.enabled = !enabled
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
                startPlaybackLocked()
            } else {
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
            if (needed && hasMicPermission) {
                startPlaybackLocked()
                startCaptureLocked()
            } else {
                stopCaptureLocked()
                if (!inCallAudioMode) {
                    stopPlaybackLocked()
                }
            }
        }
    }

    fun stopAll() {
        synchronized(lock) {
            inCallAudioMode = false
            stopCaptureLocked()
            stopPlaybackLocked()
            restoreAudioModeLocked()
        }
    }

    @SuppressLint("MissingPermission")
    private fun startCaptureLocked() {
        if (captureRunning.get()) return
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
        if (AcousticEchoCanceler.isAvailable()) {
            echoCanceler = runCatching {
                AcousticEchoCanceler.create(sessionId)?.apply { enabled = true }
            }.getOrNull()
        }
        if (NoiseSuppressor.isAvailable()) {
            noiseSuppressor = runCatching {
                NoiseSuppressor.create(sessionId)?.apply { enabled = !quietMicBoost }
            }.getOrNull()
        }

        audioRecord = record
        captureRunning.set(true)
        record.startRecording()

        captureThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val pcmBuffer = ByteArray(CAPTURE_FRAME_BYTES)
            while (captureRunning.get()) {
                val read = record.read(pcmBuffer, 0, pcmBuffer.size, AudioRecord.READ_BLOCKING)
                if (read > 0) {
                    if (read == pcmBuffer.size) {
                        engine.pushCapturePcm16Le(pcmBuffer)
                    } else {
                        engine.pushCapturePcm16Le(pcmBuffer.copyOf(read))
                    }
                }
            }
        }, "ekip-android-capture").apply {
            isDaemon = true
            start()
        }
    }

    private fun stopCaptureLocked() {
        captureRunning.set(false)
        val record = audioRecord
        audioRecord = null
        runCatching { record?.stop() }
        val t = captureThread
        captureThread = null
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(250) }
        }
        runCatching { echoCanceler?.release() }
        echoCanceler = null
        runCatching { noiseSuppressor?.release() }
        noiseSuppressor = null
        runCatching { record?.release() }
    }

    private fun startPlaybackLocked() {
        if (playbackRunning.get()) return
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

        audioTrack = track
        playbackRunning.set(true)
        track.play()

        playbackThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val silence = ByteArray(PLAYBACK_FRAME_BYTES)
            while (playbackRunning.get()) {
                val frame = runCatching {
                    engine.pullPlaybackPcm16Le(FRAME_SAMPLES.toUInt())
                }.getOrDefault(silence)
                if (frame.isNotEmpty()) {
                    track.write(frame, 0, frame.size, AudioTrack.WRITE_BLOCKING)
                }
            }
        }, "ekip-android-playback").apply {
            isDaemon = true
            start()
        }
    }

    private fun stopPlaybackLocked() {
        playbackRunning.set(false)
        val track = audioTrack
        audioTrack = null
        runCatching { track?.pause() }
        runCatching { track?.flush() }
        val t = playbackThread
        playbackThread = null
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(250) }
        }
        runCatching { track?.stop() }
        runCatching { track?.release() }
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
        const val SAMPLE_RATE_HZ = 48_000
        const val FRAME_SAMPLES = 960 // 20 ms at 48 kHz
        const val CAPTURE_FRAME_BYTES = FRAME_SAMPLES * 2 // mono PCM16
        const val PLAYBACK_FRAME_BYTES = FRAME_SAMPLES * 4 // stereo PCM16
    }
}
