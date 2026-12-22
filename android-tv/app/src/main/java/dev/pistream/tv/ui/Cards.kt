package dev.pistream.tv.ui

import android.os.Build
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusRestorer
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.tv.material3.Border
import androidx.tv.material3.Card
import androidx.tv.material3.CardDefaults
import androidx.tv.material3.Icon
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import coil3.compose.AsyncImage
import kotlinx.coroutines.delay
import kotlin.math.max

/**
 * What a screen remembers while another screen is on top of it: which card had focus and
 * how far each list was scrolled, so coming back puts you where you were.
 */
class ScreenMemory {
    var focused: String? = null
    /** Set when the screen is (re)shown: the remembered card, or the first one, takes focus. */
    var restorePending = true
    val fallback = FocusRequester()
    val values = HashMap<String, Any>()
    private val lists = HashMap<String, LazyListState>()
    private val grids = HashMap<String, LazyGridState>()
    fun list(key: String) = lists.getOrPut(key) { LazyListState() }
    fun grid(key: String) = grids.getOrPut(key) { LazyGridState() }
}

/** Remembers focus on this element, and gives it back when the screen is shown again. */
@Composable
fun Modifier.remembered(mem: ScreenMemory, key: String): Modifier {
    val fr = remember { FocusRequester() }
    LaunchedEffect(Unit) {
        if (mem.restorePending && mem.focused == key) {
            mem.restorePending = false
            runCatching { fr.requestFocus() }
        }
    }
    return this.focusRequester(fr).onFocusChanged { if (it.isFocused) mem.focused = key }
}

/**
 * Put once the screen's content is shown: if no remembered element took focus, focus goes
 * to the first focusable element inside the one carrying `mem.fallback`.
 */
@Composable
fun FocusOnShow(mem: ScreenMemory) {
    LaunchedEffect(Unit) {
        delay(150)
        if (mem.restorePending) {
            mem.restorePending = false
            runCatching { mem.fallback.requestFocus() }
        }
    }
}

enum class Shape(val width: Dp, val aspect: Float) {
    Poster(150.dp, 2f / 3f),
    Wide(260.dp, 16f / 9f),
    Square(170.dp, 1f),
}

/** One card in a row or grid. */
data class Tile(
    val key: String,
    val title: String,
    val subtitle: String,
    val image: String?,
    val placeholder: String,
    val progress: Float = 0f,
    val watched: Boolean = false,
    val onClick: () -> Unit,
)

val PLACEHOLDER = mapOf("movie" to "🎬", "episode" to "📺", "video" to "📺", "track" to "🎵", "show" to "📺", "album" to "💿")

/**
 * The picture for a slot of the given shape. If the picture's shape is very different (a
 * widescreen frame in a poster slot), it is shown whole over a blurred copy of itself
 * rather than cropped to a strip, like the web UI.
 */
@Composable
fun Artwork(url: String?, slotAspect: Float, modifier: Modifier = Modifier) {
    if (url == null) return
    var fit by remember(url) { mutableStateOf(false) }
    Box(modifier.fillMaxSize()) {
        if (fit) {
            val blur = if (Build.VERSION.SDK_INT >= 31) Modifier.blur(20.dp) else Modifier
            AsyncImage(url, null, Modifier.fillMaxSize().then(blur).alpha(0.55f), contentScale = ContentScale.Crop)
        }
        AsyncImage(
            model = url,
            contentDescription = null,
            modifier = Modifier.fillMaxSize(),
            contentScale = if (fit) ContentScale.Fit else ContentScale.Crop,
            onSuccess = { state ->
                val img = state.result.image
                if (img.height > 0) {
                    val r = img.width.toFloat() / img.height
                    if (max(r / slotAspect, slotAspect / r) >= 1.4f) fit = true
                }
            },
        )
    }
}

private val CardShapeR = RoundedCornerShape(10.dp)

@Composable
fun TileCard(tile: Tile, shape: Shape, mem: ScreenMemory, modifier: Modifier = Modifier, width: Dp? = shape.width) {
    Column(if (width != null) modifier.width(width) else modifier.fillMaxWidth()) {
        Card(
            onClick = tile.onClick,
            modifier = Modifier.fillMaxWidth().aspectRatio(shape.aspect).remembered(mem, tile.key),
            shape = CardDefaults.shape(CardShapeR),
            colors = CardDefaults.colors(containerColor = Pi.panel, focusedContainerColor = Pi.panel),
            scale = CardDefaults.scale(focusedScale = 1.06f),
            border = CardDefaults.border(focusedBorder = Border(BorderStroke(3.dp, Pi.accent), shape = CardShapeR)),
        ) {
            Box(Modifier.fillMaxSize()) {
                Text(tile.placeholder, fontSize = 34.sp, modifier = Modifier.align(Alignment.Center))
                Artwork(tile.image, shape.aspect)
                if (tile.progress > 0f) {
                    Box(Modifier.align(Alignment.BottomStart).fillMaxWidth().height(4.dp).background(Pi.bg.copy(alpha = 0.6f)))
                    Box(Modifier.align(Alignment.BottomStart).fillMaxWidth(tile.progress).height(4.dp).background(Pi.accent))
                }
                if (tile.watched) {
                    Box(
                        Modifier.align(Alignment.TopEnd).padding(8.dp).size(26.dp).background(Pi.accent, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) { Icon(PiIcons.check, null, tint = Pi.onAccent, modifier = Modifier.size(18.dp)) }
                }
            }
        }
        Spacer(Modifier.height(8.dp))
        Text(tile.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold,
            style = MaterialTheme.typography.bodyMedium)
        if (tile.subtitle.isNotEmpty()) {
            Text(tile.subtitle, maxLines = 1, overflow = TextOverflow.Ellipsis, color = Pi.muted,
                style = MaterialTheme.typography.bodySmall)
        }
    }
}

val SidePadding = 48.dp

/** A titled, horizontally scrolling row of cards. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun TileRow(
    title: String, tiles: List<Tile>, shape: Shape, mem: ScreenMemory, state: LazyListState, modifier: Modifier = Modifier,
    width: Dp = shape.width,
) {
    Column(modifier) {
        Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(start = SidePadding, top = 8.dp))
        LazyRow(
            state = state,
            contentPadding = PaddingValues(horizontal = SidePadding, vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(22.dp),
            // Coming back into the row (up/down) lands on the card you left, not the nearest one.
            modifier = Modifier.focusRestorer(),
        ) {
            items(tiles, key = { it.key }) { TileCard(it, shape, mem, width = width) }
        }
    }
}
