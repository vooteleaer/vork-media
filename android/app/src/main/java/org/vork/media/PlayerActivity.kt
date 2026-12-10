package org.vork.media

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.annotation.OptIn
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import androidx.media3.ui.PlayerView
import com.google.common.util.concurrent.ListenableFuture

/**
 * The player's screen. A film or an episode plays here, full screen, with
 * the next episodes after it; music and audiobooks play in [PlaybackService]
 * (on with the screen off) and this screen shows it. Started without items,
 * it shows what the service plays.
 */
@OptIn(UnstableApi::class)
class PlayerActivity : ComponentActivity() {
    private lateinit var view: PlayerView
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
            setFullscreenButtonClickListener { }
        }
        setContentView(view)
        val ids = intent.getStringArrayListExtra(IDS).orEmpty()
        val items = ids.mapNotNull { Media.item(it) }.filter { it.file != null }
        val start = intent.getLongExtra(POSITION, 0)
        if (items.firstOrNull()?.kind?.video == true) playVideo(items, start) else playAudio(items, start)
    }

    private fun playVideo(items: List<Item>, start: Long) {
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
        video = p
        tracker = PlayTracker(p)
        view.player = p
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
            if (items.isNotEmpty()) {
                c.setMediaItems(items.map { Playlist.mediaItem(it) }, 0, start)
                c.prepare()
                c.play()
            }
            view.player = c
            view.showController()
        }, mainExecutor)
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

        /** Plays `item` from where it was left (or `from`), then what follows it. */
        fun play(context: Context, item: Item, from: Long? = null, queue: List<Item>? = null) {
            val list = queue ?: (listOf(item) + Media.following(item))
            context.startActivity(
                Intent(context, PlayerActivity::class.java)
                    .putStringArrayListExtra(IDS, ArrayList(list.map { it.id }))
                    .putExtra(POSITION, from ?: Media.startAt(item)),
            )
        }

        /** What's playing in the background (music, an audiobook). */
        fun nowPlaying(context: Context) {
            context.startActivity(Intent(context, PlayerActivity::class.java))
        }
    }
}
