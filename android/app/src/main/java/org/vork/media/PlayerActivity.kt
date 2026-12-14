package org.vork.media

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import android.view.Gravity
import android.widget.FrameLayout
import android.content.pm.PackageManager
import android.view.View
import android.widget.ImageButton
import android.widget.TextView
import android.widget.Toast
import androidx.media3.common.MediaMetadata
import androidx.activity.ComponentActivity
import androidx.annotation.OptIn
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import androidx.media3.ui.PlayerView
import androidx.lifecycle.lifecycleScope
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.launch

/**
 * The player's screen. A film or an episode plays here, full screen, with
 * the next episodes after it; music and audiobooks play in [PlaybackService]
 * (on with the screen off) and this screen shows it. Started without items,
 * it shows what the service plays.
 */
@OptIn(UnstableApi::class)
class PlayerActivity : ComponentActivity() {
    private lateinit var view: PlayerView
    private lateinit var title: TextView
    private var video: ExoPlayer? = null
    private var tracker: PlayTracker? = null
    private var controller: ListenableFuture<MediaController>? = null

    private val errors = object : Player.Listener {
        override fun onPlayerError(error: PlaybackException) {
            val why = generateSequence(error as Throwable) { it.cause }.lastOrNull { !it.message.isNullOrEmpty() }?.message ?: error.errorCodeName
            Toast.makeText(this@PlayerActivity, why, Toast.LENGTH_LONG).show()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        view = PlayerView(this).apply {
            setShowSubtitleButton(true)
            setShowNextButton(true)
            setShowPreviousButton(true)
            keepScreenOn = true
        }
        // What plays, over the player: a song has no picture of its own to show it.
        title = TextView(this).apply {
            setTextColor(android.graphics.Color.WHITE)
            textSize = 22f
            gravity = Gravity.CENTER
            setPadding(48, 96, 48, 0)
        }
        // Back, top left with the controls: a phone with only gestures has no
        // button for it (a TV's remote has one, so none there).
        val dp = resources.displayMetrics.density
        val back = ImageButton(this).apply {
            setImageResource(R.drawable.ic_back)
            contentDescription = getString(R.string.back)
            setBackgroundResource(android.R.color.transparent)
            setPadding((12 * dp).toInt(), (12 * dp).toInt(), (12 * dp).toInt(), (12 * dp).toInt())
            setOnClickListener { finish() }
        }
        setContentView(FrameLayout(this).apply {
            addView(view)
            addView(title, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP))
        })
        // Inside the controls' own layer, so it shows and hides with them.
        if (packageManager.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            view.findViewById<FrameLayout>(androidx.media3.ui.R.id.exo_controller)?.addView(
                back,
                FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP or Gravity.START).apply {
                    val m = (16 * dp).toInt()
                    setMargins(m, m, m, m)
                },
            )
        }
        val ids = intent.getStringArrayListExtra(IDS).orEmpty()
        val items = ids.mapNotNull { Media.item(it) }.filter { it.file != null }
        val start = intent.getLongExtra(POSITION, 0)
        rest = intent.getStringExtra(REST)?.let { pending.remove(it) }
        if (items.firstOrNull()?.kind?.video == true) playVideo(items, start) else playAudio(items, start)
    }

    /** What plays after the first items, read once playing has started ([play]'s `rest`). */
    private var rest: (suspend () -> List<Item>)? = null

    /**
     * Reads [rest] and puts it at the end of the list that plays [head]: a
     * video's here (it ends with this screen); sound's in [PlaybackService],
     * read in the app's scope, so it arrives after this screen is left.
     */
    private fun fillQueue(head: String, audio: Boolean) {
        val r = rest ?: return
        rest = null
        val resolve = { it: Item -> Media.note(it).let { n -> Media.item(n.id) ?: n } }
        if (audio) Media.scope.launch { fillQueue(head, r, resolve) { PlaybackService.player?.asQueueTarget() } }
        else lifecycleScope.launch { fillQueue(head, r, resolve) { video?.asQueueTarget() } }
    }

    private fun playVideo(items: List<Item>, start: Long) {
        // A phone turns sideways for a film; either side up.
        requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, view).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val p = Playlist.player(this, speech = false)
        p.addListener(errors)
        p.setMediaItems(items.map { Playlist.mediaItem(it) }, 0, start)
        p.prepare()
        p.playWhenReady = true
        p.addListener(object : Player.Listener {
            // The subtitle language picked here is the one the next video starts with.
            override fun onTrackSelectionParametersChanged(parameters: androidx.media3.common.TrackSelectionParameters) {
                val picked = parameters.overrides.values.firstOrNull { it.type == C.TRACK_TYPE_TEXT }
                val off = C.TRACK_TYPE_TEXT in parameters.disabledTrackTypes ||
                    // The player's "None" ignores every flag but forced (default is
                    // always ignored here, so it tells nothing).
                    (picked == null && parameters.ignoredTextSelectionFlags and C.SELECTION_FLAG_AUTOSELECT != 0)
                if (off) {
                    Media.subtitleLanguage = ""
                    return
                }
                if (picked == null) return
                picked.trackIndices.firstOrNull()?.let { picked.mediaTrackGroup.getFormat(it).language }
                    ?.let { Media.subtitleLanguage = it }
            }
            // The last video over: back to where it was started from.
            override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_ENDED) finish()
            }
        })
        video = p
        tracker = PlayTracker(p)
        view.player = p
        items.firstOrNull()?.let { fillQueue(it.id, audio = false) }
    }

    private fun playAudio(items: List<Item>, start: Long) {
        view.controllerShowTimeoutMs = 0
        view.controllerHideOnTouch = false
        val token = SessionToken(this, ComponentName(this, PlaybackService::class.java))
        val f = MediaController.Builder(this, token).buildAsync()
        controller = f
        f.addListener({
            val c = runCatching { f.get() }.getOrNull() ?: return@addListener
            c.addListener(errors)
            c.addListener(object : Player.Listener {
                override fun onMediaMetadataChanged(m: MediaMetadata) = showTitle(m)
            })
            showTitle(c.mediaMetadata)
            if (items.isNotEmpty()) {
                c.setMediaItems(items.map { Playlist.mediaItem(it) }, 0, start)
                c.prepare()
                c.play()
                fillQueue(items[0].id, audio = true)
            }
            view.player = c
            view.showController()
        }, mainExecutor)
    }

    private fun showTitle(m: MediaMetadata) {
        title.text = listOfNotNull(m.title, listOfNotNull(m.artist, m.albumTitle).joinToString(" · ").takeIf { it.isNotEmpty() })
            .joinToString("\n")
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        // A TV remote's play/pause, and the controls on any key while they're hidden.
        val p = view.player
        if (p != null && (keyCode == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE || keyCode == KeyEvent.KEYCODE_MEDIA_PLAY || keyCode == KeyEvent.KEYCODE_MEDIA_PAUSE)) {
            if (keyCode == KeyEvent.KEYCODE_MEDIA_PAUSE || (keyCode == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE && p.isPlaying)) p.pause() else p.play()
            view.showController()
            return true
        }
        if (!view.isControllerFullyVisible && keyCode in listOf(KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN)) {
            view.showController()
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onStop() {
        super.onStop()
        // A video stops with its screen (a phone's home button, the TV's): where it was is kept.
        video?.let { v ->
            tracker?.save(true)
            v.pause()
        }
    }

    override fun onDestroy() {
        tracker?.release()
        video?.release()
        video = null
        controller?.let { MediaController.releaseFuture(it) }
        super.onDestroy()
    }

    companion object {
        private const val IDS = "ids"
        private const val POSITION = "position"

        private const val REST = "rest"
        /** The rests asked for, by a token in their intent (taken by the player that starts). */
        private val pending = HashMap<String, suspend () -> List<Item>>()

        /**
         * Plays `item` from where it was left (or `from`), then the rest of
         * [queue] (it first), then what [rest] reads once playing has started.
         * Each is noted, so the player finds it by its ID.
         */
        fun play(context: Context, item: Item, from: Long? = null, queue: List<Item>? = null, rest: (suspend () -> List<Item>)? = null) {
            val list = (queue ?: listOf(item)).map { Media.note(it) }
            val intent = Intent(context, PlayerActivity::class.java)
                .putStringArrayListExtra(IDS, ArrayList(list.map { it.id }))
                .putExtra(POSITION, from ?: Media.startAt(item))
            if (rest != null) {
                val token = java.util.UUID.randomUUID().toString()
                pending[token] = rest
                intent.putExtra(REST, token)
            }
            context.startActivity(intent)
        }

        /** What's playing in the background (music, an audiobook). */
        fun nowPlaying(context: Context) {
            context.startActivity(Intent(context, PlayerActivity::class.java))
        }
    }
}
