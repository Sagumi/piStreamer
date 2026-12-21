package dev.pistream.tv

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import coil3.ImageLoader
import coil3.SingletonImageLoader
import coil3.annotation.ExperimentalCoilApi
import coil3.network.cachecontrol.CacheControlCacheStrategy
import coil3.network.okhttp.OkHttpNetworkFetcherFactory
import coil3.request.crossfade
import dev.pistream.tv.player.PlayerActivity
import dev.pistream.tv.ui.AlbumScreen
import dev.pistream.tv.ui.DetailScreen
import dev.pistream.tv.ui.MainScreen
import dev.pistream.tv.ui.Pi
import dev.pistream.tv.ui.PiTheme
import dev.pistream.tv.ui.ScreenMemory
import dev.pistream.tv.ui.SetupScreen
import dev.pistream.tv.ui.ShowScreen
import okhttp3.OkHttpClient

/** The images' Authorization header, read by the image loader for every request. */
object Auth {
    @Volatile var header: String? = null
}

/** App-wide state: the server connection, a refresh counter and a library cache. */
class AppModel(val prefs: Prefs) {
    var api by mutableStateOf(prefs.api())
        private set

    /** Bumped when the app comes back to the front (after playing something, say): screens reload. */
    var refresh by mutableIntStateOf(0)

    private val libCache = HashMap<String, Pair<Int, List<Media>>>()

    init {
        Auth.header = api?.authorization
    }

    suspend fun library(name: String): List<Media> {
        libCache[name]?.let { (stamp, items) -> if (stamp == refresh) return items }
        val items = requireNotNull(api).library(name)
        libCache[name] = refresh to items
        return items
    }

    fun connect(server: String, user: String, password: String) {
        prefs.server = server
        prefs.user = user
        prefs.password = password
        libCache.clear()
        api = prefs.api()
        Auth.header = api?.authorization
    }

    fun play(context: Context, ids: List<Long>, index: Int = 0, start: Double? = null) =
        PlayerActivity.start(context, ids, index, start)
}

sealed interface Screen {
    data object Setup : Screen
    data object Main : Screen
    data class Show(val library: String, val show: String) : Screen
    data class Album(val library: String, val artist: String, val album: String) : Screen
    data class Detail(val id: Long) : Screen
}

class Entry(val screen: Screen) {
    val mem = ScreenMemory()
}

class Nav(start: Screen) {
    val stack = mutableStateListOf(Entry(start))

    fun push(s: Screen) {
        stack.last().mem.restorePending = true
        stack.add(Entry(s))
    }

    fun pop() {
        if (stack.size > 1) stack.removeAt(stack.lastIndex)
    }

    /** Start over at [s] (after connecting to a server). */
    fun reset(s: Screen) {
        stack.clear()
        stack.add(Entry(s))
    }
}

class MainActivity : ComponentActivity() {
    private lateinit var app: AppModel

    @OptIn(ExperimentalCoilApi::class, kotlin.time.ExperimentalTime::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        app = AppModel(Prefs(this))
        SingletonImageLoader.setSafe { ctx ->
            val client = OkHttpClient.Builder()
                .addInterceptor { chain ->
                    val h = Auth.header
                    chain.proceed(if (h == null) chain.request() else chain.request().newBuilder().header("Authorization", h).build())
                }
                .build()
            ImageLoader.Builder(ctx)
                // By default Coil keeps a downloaded image forever and ignores the server's
                // Cache-Control: a poster that changed on the server (new TMDB match, or a
                // rebuilt library reusing ids) stayed wrong on the TV. Follow the server's rules,
                // like the browser does.
                .components {
                    add(OkHttpNetworkFetcherFactory(callFactory = { client }, cacheStrategy = { CacheControlCacheStrategy() }))
                }
                .crossfade(true)
                .build()
        }
        setContent { PiTheme { Root(app) } }
    }

    override fun onResume() {
        super.onResume()
        app.refresh++
    }
}

@Composable
private fun Root(app: AppModel) {
    val nav = remember { Nav(if (app.api == null) Screen.Setup else Screen.Main) }
    val entry = nav.stack.last()
    BackHandler(enabled = nav.stack.size > 1) { nav.pop() }
    Box(Modifier.fillMaxSize().background(Pi.bg)) {
        // key(): each screen on the stack gets its own state.
        key(entry) {
            when (val s = entry.screen) {
                Screen.Setup -> SetupScreen(app, nav, entry.mem)
                Screen.Main -> MainScreen(app, nav, entry.mem)
                is Screen.Show -> ShowScreen(app, nav, entry.mem, s.library, s.show)
                is Screen.Album -> AlbumScreen(app, entry.mem, s.library, s.artist, s.album)
                is Screen.Detail -> DetailScreen(app, nav, entry.mem, s.id)
            }
        }
    }
}
