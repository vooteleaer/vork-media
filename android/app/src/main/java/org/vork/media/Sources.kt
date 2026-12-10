package org.vork.media

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.LruCache
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.FileDataSource
import androidx.media3.datasource.TransferListener
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.withContext
import java.io.IOException
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * A file's bytes from vØrk storage (`vork://file?ns=…&cap=…`), in pieces read
 * ahead of the player: while it plays one piece the next ones are on their
 * way, each on its own connection, so a film from another node streams at
 * the network's pace rather than one round trip per piece. A seek starts
 * reading ahead from there.
 */
@OptIn(UnstableApi::class)
class VorkDataSource : BaseDataSource(true) {
    private var uri: Uri? = null
    private var ns = ""
    private var cap = ""
    private var size = 0L
    private var position = 0L
    private var remaining = 0L
    private var opened = false
    /** Pieces read or on their way, by number. */
    private val pieces = HashMap<Long, Future<ByteArray?>>()
    private var current: ByteArray? = null
    private var currentAt = -1L
    /** The file the pieces are of. */
    private var readingCap = ""

    override fun open(dataSpec: DataSpec): Long {
        transferInitializing(dataSpec)
        val u = dataSpec.uri
        ns = u.getQueryParameter("ns") ?: throw IOException("not a vØrk storage file: $u")
        cap = u.getQueryParameter("cap") ?: throw IOException("not a vØrk storage file: $u")
        size = cap.substringAfterLast(':').toLongOrNull() ?: throw IOException("no size in $cap")
        if (cap != readingCap) {
            pieces.values.forEach { it.cancel(false) }
            pieces.clear()
            readingCap = cap
        }
        if (dataSpec.position > size) throw DataSourceException(PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE)
        uri = u
        position = dataSpec.position
        remaining = if (dataSpec.length != C.LENGTH_UNSET.toLong()) minOf(dataSpec.length, size - position) else size - position
        opened = true
        transferStarted(dataSpec)
        return remaining
    }

    /** Piece `n`, waiting for it; asks for the ones after it meanwhile. */
    private fun piece(n: Long): ByteArray {
        val last = (size - 1) / PIECE
        // Drop what's behind, keep reading ahead (a short read ahead for small files and audio).
        val ahead = if (size > BIG) AHEAD else 2
        pieces.keys.filter { it < n || it > n + ahead }.forEach { pieces.remove(it)?.cancel(false) }
        for (i in n..minOf(last, n + ahead)) {
            if (i !in pieces) {
                val at = i * PIECE
                val len = minOf(PIECE, size - at)
                pieces[i] = pool.submit<ByteArray?> { Core.readRange(ns, cap, at, len, WAIT_MS) }
            }
        }
        val f = pieces[n]!!
        val data = try {
            f.get(WAIT_MS + 5_000, TimeUnit.MILLISECONDS)
        } catch (e: TimeoutException) {
            null
        } catch (e: ExecutionException) {
            null
        }
        if (data == null) {
            pieces.remove(n)
            throw IOException(if (Vork.problem != null) "vØrk storage isn't reachable" else "this file isn't reachable now (no node that has it answered)")
        }
        return data
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (remaining <= 0) return C.RESULT_END_OF_INPUT
        val n = position / PIECE
        var p = current
        if (p == null || currentAt != n) {
            p = piece(n)
            current = p
            currentAt = n
        }
        val from = (position - n * PIECE).toInt()
        if (from >= p.size) return C.RESULT_END_OF_INPUT
        val count = minOf(length.toLong(), remaining, (p.size - from).toLong()).toInt()
        System.arraycopy(p, from, buffer, offset, count)
        position += count
        remaining -= count
        bytesTransferred(count)
        return count
    }

    override fun getUri(): Uri? = uri

    override fun close() {
        // The pieces stay on their way: a seek nearby or the next open uses them.
        current = null
        currentAt = -1
        uri = null
        if (opened) {
            opened = false
            transferEnded()
        }
    }

    companion object {
        /** What one read asks vorkd for. */
        const val PIECE = 1L shl 20
        /** How many pieces to read ahead of the one playing (a big file). */
        const val AHEAD = 12L
        /** A file this big is a video: read further ahead. */
        const val BIG = 64L shl 20
        /** How long a piece may take to come from another node. */
        const val WAIT_MS = 60_000L
        /** The readers: each thread keeps its own connection to vorkd. */
        val pool = Executors.newFixedThreadPool(8)
    }
}

/** Plays a downloaded file from this device's storage, anything else from vØrk storage. */
@OptIn(UnstableApi::class)
class Sources : DataSource {
    private val listeners = mutableListOf<TransferListener>()
    private var open: DataSource? = null

    override fun addTransferListener(transferListener: TransferListener) {
        listeners.add(transferListener)
    }

    override fun open(dataSpec: DataSpec): Long {
        val s = if (dataSpec.uri.scheme == MediaFile.SCHEME) VorkDataSource() else FileDataSource()
        listeners.forEach { s.addTransferListener(it) }
        open = s
        return s.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int = open!!.read(buffer, offset, length)

    override fun getUri(): Uri? = open?.uri

    override fun close() {
        open?.close()
        open = null
    }

    class Factory : DataSource.Factory {
        override fun createDataSource(): DataSource = Sources()
    }
}

/**
 * Pictures as bitmaps: read through the core, decoded no bigger than
 * shown, kept in memory while there's room.
 */
object Images {
    private const val MAX = 16L shl 20

    private val cache = object : LruCache<String, Bitmap>((Runtime.getRuntime().maxMemory() / 1024 / 8).toInt()) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.byteCount / 1024
    }
    private val missing = HashSet<String>()

    @kotlin.OptIn(ExperimentalCoroutinesApi::class)
    private val reads = Dispatchers.IO.limitedParallelism(4)

    private fun key(i: Img, side: Int) = "${i.full}@$side"

    fun cached(i: Img, side: Int): Bitmap? = cache.get(key(i, side))

    /** The picture at about `side` pixels: its small block when that's enough, else the whole picture. */
    suspend fun load(i: Img, side: Int): Bitmap? {
        cache.get(key(i, side))?.let { return it }
        if (key(i, side) in missing) return null
        val caps = if (side <= 400) listOf(i.thumb, i.full) else listOf(i.full, i.thumb)
        for (cap in caps.distinct()) {
            val bytes = withContext(reads) { Core.read(i.ns, cap, MAX) } ?: continue
            val b = withContext(Dispatchers.Default) { decode(bytes, side) } ?: continue
            cache.put(key(i, side), b)
            return b
        }
        missing.add(key(i, side))
        return null
    }

    /** Blocking, for the player's notification (off the main thread). */
    fun loadNow(i: Img, side: Int): Bitmap? {
        cache.get(key(i, side))?.let { return it }
        for (cap in listOf(i.full, i.thumb).distinct()) {
            val bytes = Core.read(i.ns, cap, MAX) ?: continue
            val b = decode(bytes, side) ?: continue
            cache.put(key(i, side), b)
            return b
        }
        return null
    }

    fun decode(bytes: ByteArray, side: Int): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth <= 0) return null
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= side) sample *= 2
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    /** `vork://image?ns=…&thumb=…&full=…`, for the player's notification. */
    fun uri(i: Img): Uri = Uri.Builder().scheme(MediaFile.SCHEME).authority("image").appendQueryParameter("ns", i.ns)
        .appendQueryParameter("thumb", i.thumb).appendQueryParameter("full", i.full).build()

    fun of(u: Uri): Img? {
        if (u.scheme != MediaFile.SCHEME || u.authority != "image") return null
        return Img(u.getQueryParameter("ns") ?: return null, u.getQueryParameter("thumb") ?: return null, u.getQueryParameter("full") ?: return null)
    }
}
