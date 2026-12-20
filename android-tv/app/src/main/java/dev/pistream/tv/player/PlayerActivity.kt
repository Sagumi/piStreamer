package dev.pistream.tv.player

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.lifecycleScope
import dev.pistream.tv.Prefs
import dev.pistream.tv.ui.PiTheme

/** Full-screen playback of one item or a queue (an album). */
class PlayerActivity : ComponentActivity() {
    private var controller: PlayerController? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = Prefs(this)
        val api = prefs.api()
        val ids = intent.getLongArrayExtra(EXTRA_IDS)?.toList().orEmpty()
        if (api == null || ids.isEmpty()) {
            finish()
            return
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        val index = intent.getIntExtra(EXTRA_INDEX, 0).coerceIn(0, ids.lastIndex)
        val start = intent.getDoubleExtra(EXTRA_START, -1.0).takeIf { it >= 0 }
        val c = PlayerController(this, api, prefs, lifecycleScope, ids, index, onFinished = { finish() })
        controller = c
        c.open(ids[index], start)
        setContent { PiTheme { PlayerScreen(c, api, onExit = { finish() }) } }
    }

    override fun onStop() {
        super.onStop()
        // Leaving the app (Home button): pause and remember where we were.
        controller?.let {
            it.save()
            it.player.pause()
        }
    }

    override fun onDestroy() {
        controller?.release()
        controller = null
        super.onDestroy()
    }

    companion object {
        private const val EXTRA_IDS = "ids"
        private const val EXTRA_INDEX = "index"
        private const val EXTRA_START = "start"

        /** [start] null resumes where the item was left. */
        fun start(context: Context, ids: List<Long>, index: Int = 0, start: Double? = null) {
            context.startActivity(
                Intent(context, PlayerActivity::class.java)
                    .putExtra(EXTRA_IDS, ids.toLongArray())
                    .putExtra(EXTRA_INDEX, index)
                    .putExtra(EXTRA_START, start ?: -1.0),
            )
        }
    }
}
