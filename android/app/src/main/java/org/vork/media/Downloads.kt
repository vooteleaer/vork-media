package org.vork.media

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.StatFs
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.RandomAccessFile
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit

/**
 * Films, episodes, albums and books kept on this device, to watch where the
 * network is slow or missing (a 4K film from another house, a train). A
 * download is the file's bytes from vØrk storage in this app's own storage,
 * with its subtitles; it plays from there. It goes on where it stopped
 * (`.part`), and runs in a foreground service while the screen is off.
 * Each download keeps its item beside it (`<id>.json`): the list of
 * downloads, its screens and the player need no vorkd read, so they work
 * offline.
 */
object Downloads {
    private lateinit var context: Context
    private lateinit var dir: File
    /** Done ones by item ID: 1f; ones on their way: how far, 0..1. */
    val progress = mutableStateMapOf<String, Float>()
    /** The items downloaded or on their way, as kept beside their files. */
    private val items = mutableStateMapOf<String, Item>()
    /** Finished downloads without their item (made before items were kept): by their file, until the item is seen. */
    private val placeholders = mutableStateMapOf<String, Item>()
    /** Waiting, in order. */
    private val queue = ArrayDeque<String>()
    var error by mutableStateOf("")

    fun start(context: Context) {
        this.context = context.applicationContext
        dir = (context.getExternalFilesDir("downloads") ?: File(context.filesDir, "downloads")).apply { mkdirs() }
        val names = dir.list().orEmpty().toList()
        for (id in keptItemIds(names)) {
            runCatching { Item.of(org.json.JSONObject(File(dir, "$id.json").readText())) }.getOrNull()?.let { items[id] = it }
        }
        for (id in downloadedIds(names)) {
            progress[id] = 1f
            if (id !in items) names.firstOrNull { it.substringBefore('.') == id && downloadedIds(listOf(it)).isNotEmpty() }
                ?.let { n -> placeholders[id] = placeholderItem(n, File(dir, n).length()) }
        }
    }

    /** A finished download listed by its file only, if [id] is one. */
    fun placeholder(id: String): Item? = placeholders[id]

    /** An item seen (a screen, a read): kept beside its finished download if that has none yet, or none with subtitles. */
    fun noted(item: Item) {
        if (!::dir.isInitialized || item.id in placeholders && item.file?.ns.isNullOrEmpty()) return
        if (shouldKeep(items[item.id], item, isDone(item))) {
            keep(item)
            placeholders.remove(item.id)
        }
    }

    /** A downloaded item (or one on its way) as kept with its file; null if none. */
    fun kept(id: String): Item? = items[id]

    /** Keeps [item] beside its download. */
    private fun keep(item: Item) {
        items[item.id] = item
        runCatching { File(dir, "${item.id}.json").writeText(item.json().toString()) }
    }

    private fun name(item: Item) = "${item.id}.${item.file?.container?.ifEmpty { "bin" } ?: "bin"}"

    /** The downloaded file of `item`, if it's all here. */
    fun file(item: Item): File? = File(dir, name(item)).takeIf { progress[item.id] == 1f && it.exists() }

    fun subtitle(item: Item, i: Int): File? = File(dir, "${item.id}.sub$i.${item.subtitles.getOrNull(i)?.format}").takeIf { it.exists() && progress[item.id] == 1f }

    fun isDone(item: Item) = progress[item.id] == 1f

    private fun playable(items: List<Item>): List<Item> = items.filter { it.kind.playable && it.file != null }

    /** Whether an item is downloaded or on its way (how far), null if neither. */
    fun state(item: Item): Float? = state(listOf(item))

    /** Whether [items] (a season's episodes, an album's tracks shown) are downloaded or on their way, all together. */
    fun state(items: List<Item>): Float? {
        val all = playable(items)
        if (all.isEmpty()) return null
        val known = all.mapNotNull { progress[it.id] }
        if (known.isEmpty()) return null
        return known.sum() / all.size
    }

    fun download(item: Item) = download(listOf(item))

    fun download(items: List<Item>) {
        error = ""
        for (it in playable(items)) {
            if (progress[it.id] == null) {
                keep(it)
                progress[it.id] = 0f
                queue.addLast(it.id)
            }
        }
        val intent = Intent(context, DownloadService::class.java)
        if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
    }

    fun remove(item: Item) = remove(listOf(item))

    fun remove(items: List<Item>) {
        for (it in playable(items)) {
            queue.remove(it.id)
            progress.remove(it.id)
            this.items.remove(it.id)
            placeholders.remove(it.id)
            dir.listFiles { f -> f.name.startsWith(it.id + ".") }?.forEach { f -> f.delete() }
        }
    }

    /** Everything downloaded or on its way. */
    fun items(): List<Item> = progress.keys.mapNotNull { items[it] ?: placeholders[it] }

    fun next(): String? = queue.removeFirstOrNull()

    fun waiting(): Int = queue.size

    /** Fetches one item's file and subtitles. */
    suspend fun fetch(id: String, onProgress: (Float) -> Unit) = withContext(Dispatchers.IO) {
        val had = items[id] ?: return@withContext
        // A video read whole (its folder's subtitles: a season's row has none), and kept so.
        val item = had.file?.takeIf { had.kind.video }?.let { f ->
            runCatching { Core.item(f.ns, id).trim() }.getOrNull()?.takeIf { it.startsWith("{") }
                ?.let { org.json.JSONObject(it) }?.takeIf { !it.has("error") }?.let { Item.of(it) }
        }?.also { keep(it) } ?: had
        val f = item.file ?: return@withContext
        val size = f.cap.substringAfterLast(':').toLongOrNull() ?: return@withContext
        val part = File(dir, name(item) + ".part")
        val piece = 2L shl 20
        val have = (if (part.exists()) part.length() else 0L) / piece * piece
        val free = StatFs(dir.path).availableBytes
        if (free < size - have + (256L shl 20)) {
            error = tr(R.string.no_room, item.name, (size - have) shr 20, free shr 20)
            progress.remove(id)
            return@withContext
        }
        RandomAccessFile(part, "rw").use { out ->
            out.setLength(have)
            out.seek(have)
            val count = (size + piece - 1) / piece
            val ahead = HashMap<Long, Future<ByteArray?>>()
            var n = have / piece
            while (n < count && isActive && progress[id] != null) {
                for (i in n until minOf(count, n + 6)) {
                    if (i !in ahead) ahead[i] = reads.submit<ByteArray?> { Core.readRange(f.ns, f.cap, i * piece, minOf(piece, size - i * piece), 120_000) }
                }
                val data = runCatching { ahead.remove(n)!!.get(130, TimeUnit.SECONDS) }.getOrNull()
                if (data == null || data.isEmpty()) {
                    ahead.values.forEach { it.cancel(false) }
                    error = tr(R.string.download_stopped, item.name)
                    progress.remove(id)
                    return@withContext
                }
                out.write(data)
                n++
                onProgress(n.toFloat() / count)
                progress[id] = (n.toFloat() / count).coerceAtMost(0.999f)
            }
            ahead.values.forEach { it.cancel(false) }
            if (n < count) return@withContext
        }
        item.subtitles.forEachIndexed { i, s ->
            Core.read(s.file.ns, s.file.cap, 8L shl 20)?.let { File(dir, "${item.id}.sub$i.${s.format}").writeBytes(it) }
        }
        part.renameTo(File(dir, name(item)))
        progress[id] = 1f
    }

    private val reads = Executors.newFixedThreadPool(6)
}

/** Keeps downloading while the screen is off, with a notification that says how far. */
class DownloadService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var job: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val nm = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= 26) nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.downloads), NotificationManager.IMPORTANCE_LOW))
        val first = notification(getString(R.string.downloading_dots), 0f)
        if (Build.VERSION.SDK_INT >= 29) startForeground(ID, first, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(ID, first)
        if (job?.isActive != true) job = scope.launch {
            while (true) {
                val id = Downloads.next() ?: break
                val name = Downloads.kept(id)?.name ?: "…"
                var last = -1
                Downloads.fetch(id) { p ->
                    val pct = (p * 100).toInt()
                    if (pct != last) {
                        last = pct
                        nm.notify(ID, notification(name + if (Downloads.waiting() > 0) " (+${Downloads.waiting()})" else "", p))
                    }
                }
            }
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun notification(text: String, p: Float): Notification {
        val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL) else @Suppress("DEPRECATION") Notification.Builder(this)
        return b.setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(getString(R.string.downloading))
            .setContentText(text)
            .setProgress(1000, (p * 1000).toInt(), false)
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    companion object {
        const val CHANNEL = "downloads"
        const val ID = 2
    }
}
