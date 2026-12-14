package org.vork.media

import android.app.PendingIntent
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.MimeTypes
import androidx.media3.common.Player
import androidx.media3.common.util.BitmapLoader
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.session.CacheBitmapLoader
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import android.content.Context
import java.io.IOException
import java.util.Locale
import java.util.concurrent.Executors

/** What the player plays: an item from vØrk storage, or its download, with its subtitles. */
object Playlist {
    fun mediaItem(item: Item): MediaItem {
        val local = Downloads.file(item)
        val uri = local?.let { Uri.fromFile(it) } ?: item.file!!.uri()
        val subs = item.subtitles.mapIndexedNotNull { i, s ->
            val mime = when (s.format) {
                "srt" -> MimeTypes.APPLICATION_SUBRIP
                "vtt" -> MimeTypes.TEXT_VTT
                "ass", "ssa" -> MimeTypes.TEXT_SSA
                else -> return@mapIndexedNotNull null
            }
            val su = Downloads.subtitle(item, i)?.let { Uri.fromFile(it) } ?: s.file.uri()
            MediaItem.SubtitleConfiguration.Builder(su)
                .setMimeType(mime)
                .setLanguage(s.language)
                .setLabel(s.label)
                .setSelectionFlags(if (s.forced) C.SELECTION_FLAG_FORCED else 0)
                .setRoleFlags(if (s.hearingImpaired) C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND else 0)
                .build()
        }
        val meta = MediaMetadata.Builder()
            .setTitle(item.name)
            .setArtist(item.artistName ?: item.seriesName)
            .setAlbumTitle(item.albumName ?: item.seasonName)
            .setTrackNumber(item.index)
            .setDiscNumber(item.parentIndex)
            .setReleaseYear(item.year)
            .setArtworkUri(item.image?.let { Images.uri(it) })
            .setIsPlayable(true)
            .setIsBrowsable(false)
            .setMediaType(
                when (item.kind) {
                    Kind.MOVIE -> MediaMetadata.MEDIA_TYPE_MOVIE
                    Kind.EPISODE -> MediaMetadata.MEDIA_TYPE_TV_SHOW
                    Kind.BOOK -> MediaMetadata.MEDIA_TYPE_AUDIO_BOOK
                    Kind.VIDEO -> MediaMetadata.MEDIA_TYPE_VIDEO
                    else -> MediaMetadata.MEDIA_TYPE_MUSIC
                },
            )
            .build()
        val clip = item.clipStartMs?.let { start ->
            MediaItem.ClippingConfiguration.Builder()
                .setStartPositionMs(start)
                .setEndPositionMs(item.clipEndMs ?: C.TIME_END_OF_SOURCE)
                .build()
        }
        return MediaItem.Builder()
            .setMediaId(item.id)
            .setUri(uri)
            .setMimeType(item.file?.mime)
            .setSubtitleConfigurations(subs)
            .apply { if (clip != null) setClippingConfiguration(clip) }
            .setMediaMetadata(meta)
            .setRequestMetadata(MediaItem.RequestMetadata.Builder().setMediaUri(uri).build())
            .build()
    }

    /** A player that reads from vØrk storage (or a download), buffering further ahead than usual. */
    @OptIn(UnstableApi::class)
    fun player(context: Context, speech: Boolean): ExoPlayer {
        val extractors = DefaultExtractorsFactory().setConstantBitrateSeekingEnabled(true)
        val load = DefaultLoadControl.Builder()
            // A minute ahead, half a minute before it starts again after running dry.
            .setBufferDurationsMs(30_000, 60_000, 2_500, 5_000)
            .build()
        // The device's own decoders first, FFmpeg's for sound they don't know (AC-3, DTS…).
        val renderers = DefaultRenderersFactory(context)
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_ON)
            .setEnableDecoderFallback(true)
        return ExoPlayer.Builder(context, renderers)
            .setMediaSourceFactory(DefaultMediaSourceFactory(Sources.Factory(), extractors))
            .setLoadControl(load)
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA)
                    .setContentType(if (speech) C.AUDIO_CONTENT_TYPE_SPEECH else C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                true,
            )
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .build()
            .apply {
                // Subtitles in the language last picked, else the device's; never
                // just because a file marks a track default (only forced ones show
                // unasked), and none at all once they were turned off.
                val lang = Media.subtitleLanguage
                trackSelectionParameters = trackSelectionParameters.buildUpon()
                    .setIgnoredTextSelectionFlags(C.SELECTION_FLAG_DEFAULT)
                    .setPreferredTextLanguage(if (lang == "") null else lang ?: Locale.getDefault().language)
                    .build()
            }
    }
}

/** A player's list as [fillQueue] sees it: the IDs in it, and items put at its end. */
interface QueueTarget {
    fun ids(): List<String>
    fun append(items: List<Item>)
}

/** [this] player as a [QueueTarget]. */
fun Player.asQueueTarget(): QueueTarget = object : QueueTarget {
    override fun ids() = (0 until mediaItemCount).map { getMediaItemAt(it).mediaId }
    override fun append(items: List<Item>) = addMediaItems(items.map { Playlist.mediaItem(it) })
}

/**
 * The rest of a queue, read once playing started ([rest]), each item with
 * a file [resolve]d (noted; a finished download as kept), put at the end of
 * the list of the player [target] gives then (the session's player for
 * sound: the screen that started it may be gone), unless that player no
 * longer has [head] (something else was started meanwhile). How many went.
 */
suspend fun fillQueue(head: String, rest: suspend () -> List<Item>, resolve: (Item) -> Item, target: () -> QueueTarget?): Int {
    val more = rest().filter { it.file != null }.map(resolve)
    if (more.isEmpty()) return 0
    val t = target() ?: return 0
    if (head !in t.ids()) return 0
    t.append(more)
    return more.size
}

/**
 * Notes how far each item plays: on this device every few seconds, to vØrk
 * storage when playing pauses, stops or ends, and every five minutes.
 */
class PlayTracker(private val player: Player) : Player.Listener {
    private val handler = Handler(Looper.getMainLooper())
    private var lastFlush = SystemClock.elapsedRealtime()
    private var playing: String? = player.currentMediaItem?.mediaId
    private val tick = object : Runnable {
        override fun run() {
            if (player.isPlaying) save(false)
            handler.postDelayed(this, 10_000)
        }
    }

    init {
        player.addListener(this)
        handler.postDelayed(tick, 10_000)
    }

    private fun duration(): Long = player.duration.takeIf { it != C.TIME_UNSET && it > 0 } ?: 0

    fun save(flush: Boolean, ended: Boolean = false) {
        val item = Media.item(player.currentMediaItem?.mediaId) ?: return
        val now = SystemClock.elapsedRealtime()
        val f = flush || now - lastFlush > 300_000
        Media.played(item, player.currentPosition, duration(), ended, f)
        if (f) lastFlush = now
    }

    override fun onIsPlayingChanged(isPlaying: Boolean) {
        if (!isPlaying && player.playbackState == Player.STATE_READY) save(true)
    }

    override fun onPlaybackStateChanged(playbackState: Int) {
        if (playbackState == Player.STATE_ENDED) save(true, ended = true)
    }

    override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
        // The one before played to its end.
        if (reason == Player.MEDIA_ITEM_TRANSITION_REASON_AUTO) {
            Media.item(playing)?.let { Media.played(it, 0, it.durationMs ?: 0, ended = true, flush = true) }
        }
        playing = mediaItem?.mediaId
    }

    fun release() {
        if (player.currentMediaItem != null && player.playbackState != Player.STATE_ENDED) save(true)
        handler.removeCallbacks(tick)
        player.removeListener(this)
    }
}

/**
 * The music and audiobook player, as a media session: it plays on with the
 * screen off, and the notification, lock screen, headset and car talk to it.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaSessionService() {
    private var session: MediaSession? = null
    private var tracker: PlayTracker? = null

    companion object {
        /** The session's player while the service runs (Main only): a queue's rest is added to it. */
        var player: Player? = null
            private set
    }

    override fun onCreate() {
        super.onCreate()
        val player = Playlist.player(this, speech = false)
        tracker = PlayTracker(player)
        Companion.player = player
        val open = PendingIntent.getActivity(this, 0, Intent(this, PlayerActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        session = MediaSession.Builder(this, player)
            .setSessionActivity(open)
            .setBitmapLoader(CacheBitmapLoader(ImageBitmapLoader()))
            .setCallback(Callback)
            .build()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = session

    /** Swiped away from the recent apps: stop unless it's playing. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        val p = session?.player
        if (p == null || !p.playWhenReady || p.mediaItemCount == 0) stopSelf()
    }

    override fun onDestroy() {
        Companion.player = null
        tracker?.release()
        session?.run {
            player.release()
            release()
        }
        session = null
        super.onDestroy()
    }

    /** Items come from a controller without where they are (Media3 leaves that out): put it back. */
    private object Callback : MediaSession.Callback {
        override fun onAddMediaItems(mediaSession: MediaSession, controller: MediaSession.ControllerInfo, mediaItems: MutableList<MediaItem>): ListenableFuture<MutableList<MediaItem>> =
            Futures.immediateFuture(
                mediaItems.map { item ->
                    Media.item(item.mediaId)?.let { Playlist.mediaItem(it) }
                        ?: item.requestMetadata.mediaUri?.let { item.buildUpon().setUri(it).build() } ?: item
                }.toMutableList(),
            )
    }
}

/** Covers for the notification and lock screen (`vork://image?…`). */
@OptIn(UnstableApi::class)
class ImageBitmapLoader : BitmapLoader {
    private val pool = MoreExecutors.listeningDecorator(Executors.newFixedThreadPool(2))

    override fun supportsMimeType(mimeType: String): Boolean = Util.isBitmapFactorySupportedMimeType(mimeType)

    override fun decodeBitmap(data: ByteArray): ListenableFuture<Bitmap> =
        pool.submit<Bitmap> { Images.decode(data, SIDE) ?: throw IOException("not a picture") }

    override fun loadBitmap(uri: Uri): ListenableFuture<Bitmap> =
        pool.submit<Bitmap> { Images.of(uri)?.let { Images.loadNow(it, SIDE) } ?: throw IOException("no picture at $uri") }

    companion object {
        const val SIDE = 720
    }
}
