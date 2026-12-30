package io.github.yasinaz.ekip.util

import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.LruCache
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.Locale

/**
 * Safe attachment validation, disk-backed bounded session cache, off-thread image decoding,
 * and streaming MediaStore savers.
 */
object AttachmentHelper {
    const val MAX_IMAGE_BYTES = 8L * 1024L * 1024L
    const val MAX_FILE_BYTES = 50L * 1024L * 1024L
    const val MAX_IMAGE_DIMENSION = 4096
    const val MAX_SESSION_CACHE_BYTES = 150L * 1024L * 1024L
    private const val SESSION_CACHE_DIR = "ekip_session_att"

    // Bounded in-memory thumbnail cache so scrolling chat never blows RAM
    private val thumbnailCache = LruCache<String, Bitmap>(24)

    private data class SessionFileEntry(
        val transferId: ULong,
        val file: File,
        val sizeBytes: Long
    )

    private val sessionCacheLock = Any()
    private val sessionFiles = LinkedHashMap<ULong, SessionFileEntry>(16, 0.75f, true)
    private var sessionTotalBytes = 0L

    data class ReadAttachment(
        val fileName: String,
        val bytes: ByteArray
    )

    fun validateSize(sizeBytes: Long, isImage: Boolean): String? {
        if (sizeBytes <= 0L) return "Cannot send an empty file."
        val limit = if (isImage) MAX_IMAGE_BYTES else MAX_FILE_BYTES
        if (sizeBytes > limit) {
            val label = if (isImage) "8 MB" else "50 MB"
            return "File exceeds the $label limit (${formatBytes(sizeBytes)})."
        }
        return null
    }

    fun formatBytes(bytes: Long): String {
        val b = bytes.coerceAtLeast(0L).toDouble()
        return when {
            b >= 1024.0 * 1024.0 -> String.format(Locale.US, "%.1f MB", b / (1024.0 * 1024.0))
            b >= 1024.0 -> String.format(Locale.US, "%.1f KB", b / 1024.0)
            else -> "$bytes B"
        }
    }

    fun resolveDisplayName(context: Context, uri: Uri, fallback: String): String {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) {
                        val name = cursor.getString(idx)
                        if (!name.isNullOrBlank()) return name
                    }
                }
            }
        return fallback
    }

    fun resolveFileSize(context: Context, uri: Uri): Long? {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (idx >= 0 && !cursor.isNull(idx)) {
                        return cursor.getLong(idx)
                    }
                }
            }
        return null
    }

    suspend fun readBoundedAttachment(
        context: Context,
        uri: Uri,
        isImage: Boolean
    ): Result<ReadAttachment> = withContext(Dispatchers.IO) {
        runCatching {
            val fallback = if (isImage) "image.jpg" else "attachment.bin"
            val name = resolveDisplayName(context, uri, fallback)
            val knownSize = resolveFileSize(context, uri)
            if (knownSize != null) {
                validateSize(knownSize, isImage)?.let { throw IllegalArgumentException(it) }
            }
            val limit = if (isImage) MAX_IMAGE_BYTES else MAX_FILE_BYTES
            val bytes = context.contentResolver.openInputStream(uri)?.use { input ->
                val buffer = ByteArray(16 * 1024)
                val out = java.io.ByteArrayOutputStream()
                var total = 0L
                while (true) {
                    val n = input.read(buffer)
                    if (n <= 0) break
                    total += n
                    if (total > limit) {
                        val label = if (isImage) "8 MB" else "50 MB"
                        throw IllegalArgumentException("File exceeds the $label limit.")
                    }
                    out.write(buffer, 0, n)
                }
                out.toByteArray()
            } ?: throw IllegalStateException("Unable to open selected file.")

            validateSize(bytes.size.toLong(), isImage)?.let { throw IllegalArgumentException(it) }
            ReadAttachment(fileName = name, bytes = bytes)
        }
    }

    /**
     * Persists a completed session attachment under `cacheDir/ekip_session_att` inside a
     * bounded 150 MiB FIFO/LRU cache, evicting and deleting the oldest files first.
     */
    fun putSessionFile(context: Context, transferId: ULong, bytes: ByteArray): String? {
        val size = bytes.size.toLong()
        if (size <= 0L || size > MAX_SESSION_CACHE_BYTES) return null
        val dir = File(context.cacheDir, SESSION_CACHE_DIR)
        synchronized(sessionCacheLock) {
            if (!dir.exists() && !dir.mkdirs()) return null
            sessionFiles.remove(transferId)?.let { prev ->
                sessionTotalBytes = (sessionTotalBytes - prev.sizeBytes).coerceAtLeast(0L)
                thumbnailCache.remove("att-$transferId")
                runCatching { prev.file.delete() }
            }
            val iter = sessionFiles.entries.iterator()
            while (sessionTotalBytes + size > MAX_SESSION_CACHE_BYTES && iter.hasNext()) {
                val oldest = iter.next().value
                iter.remove()
                sessionTotalBytes = (sessionTotalBytes - oldest.sizeBytes).coerceAtLeast(0L)
                thumbnailCache.remove("att-${oldest.transferId}")
                runCatching { oldest.file.delete() }
            }
            val tmpFile = File(dir, "att-$transferId.tmp")
            val destFile = File(dir, "att-$transferId.bin")
            val wrote = runCatching {
                FileOutputStream(tmpFile).use { out ->
                    out.write(bytes)
                    out.flush()
                }
                if (destFile.exists()) {
                    destFile.delete()
                }
                if (!tmpFile.renameTo(destFile)) {
                    FileInputStream(tmpFile).use { input ->
                        FileOutputStream(destFile).use { out -> input.copyTo(out) }
                    }
                    tmpFile.delete()
                }
                true
            }.getOrElse {
                runCatching { tmpFile.delete() }
                runCatching { destFile.delete() }
                false
            }
            if (!wrote) return null
            sessionFiles[transferId] = SessionFileEntry(transferId, destFile, size)
            sessionTotalBytes += size
            return destFile.absolutePath
        }
    }

    /**
     * Decodes a thumbnail bitmap strictly off the main thread from a cached file on disk.
     */
    suspend fun decodeThumbnail(
        cacheKey: String,
        file: File,
        maxSidePx: Int = 720
    ): Bitmap? = withContext(Dispatchers.Default) {
        thumbnailCache.get(cacheKey)?.let { return@withContext it }
        val bmp = decodeBoundedBitmap(file, maxSidePx) ?: return@withContext null
        thumbnailCache.put(cacheKey, bmp)
        bmp
    }

    suspend fun decodeFullImage(file: File, maxSidePx: Int = 2048): Bitmap? =
        withContext(Dispatchers.Default) {
            decodeBoundedBitmap(file, maxSidePx)
        }

    private fun decodeBoundedBitmap(file: File, maxSidePx: Int): Bitmap? {
        if (!file.isFile) return null
        val len = file.length()
        if (len <= 0L || len > MAX_IMAGE_BYTES) return null
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.absolutePath, bounds)
        val w = bounds.outWidth
        val h = bounds.outHeight
        if (w <= 0 || h <= 0 || w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION) {
            return null
        }
        var sample = 1
        while (w / sample > maxSidePx || h / sample > maxSidePx) {
            sample *= 2
        }
        val opts = BitmapFactory.Options().apply {
            inSampleSize = sample
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        return runCatching { BitmapFactory.decodeFile(file.absolutePath, opts) }.getOrNull()
    }

    suspend fun saveImageToGallery(
        context: Context,
        fileName: String,
        mimeType: String,
        file: File
    ): Boolean = withContext(Dispatchers.IO) {
        if (!file.isFile) return@withContext false
        runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, fileName)
                put(MediaStore.Images.Media.MIME_TYPE, mimeType.ifBlank { "image/jpeg" })
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Ekip")
                    put(MediaStore.Images.Media.IS_PENDING, 1)
                }
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
                ?: return@runCatching false
            val wrote = runCatching {
                FileInputStream(file).use { input ->
                    resolver.openOutputStream(uri)?.use { out ->
                        input.copyTo(out)
                        true
                    } ?: false
                }
            }.getOrDefault(false)
            if (wrote) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    values.clear()
                    values.put(MediaStore.Images.Media.IS_PENDING, 0)
                    resolver.update(uri, values, null, null)
                }
            } else {
                runCatching { resolver.delete(uri, null, null) }
            }
            wrote
        }.getOrDefault(false)
    }

    suspend fun saveFileToDownloads(
        context: Context,
        fileName: String,
        mimeType: String,
        file: File
    ): Boolean = withContext(Dispatchers.IO) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || !file.isFile) return@withContext false
        runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, fileName)
                put(MediaStore.Downloads.MIME_TYPE, mimeType.ifBlank { "application/octet-stream" })
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Ekip")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: return@runCatching false
            val wrote = runCatching {
                FileInputStream(file).use { input ->
                    resolver.openOutputStream(uri)?.use { out ->
                        input.copyTo(out)
                        true
                    } ?: false
                }
            }.getOrDefault(false)
            if (wrote) {
                values.clear()
                values.put(MediaStore.Downloads.IS_PENDING, 0)
                resolver.update(uri, values, null, null)
            } else {
                runCatching { resolver.delete(uri, null, null) }
            }
            wrote
        }.getOrDefault(false)
    }

    fun clearSessionCache(context: Context) {
        thumbnailCache.evictAll()
        val dir = File(context.cacheDir, SESSION_CACHE_DIR)
        synchronized(sessionCacheLock) {
            sessionFiles.clear()
            sessionTotalBytes = 0L
            dir.listFiles()?.forEach { f ->
                runCatching { f.delete() }
            }
        }
    }

    fun clearCache() {
        thumbnailCache.evictAll()
    }
}
