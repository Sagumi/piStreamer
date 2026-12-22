package dev.pistream.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import dev.pistream.tv.Meta
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.tv.material3.ListItem
import androidx.tv.material3.ListItemDefaults
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import coil3.compose.AsyncImage
import dev.pistream.tv.AppModel
import dev.pistream.tv.Media
import dev.pistream.tv.Nav
import kotlinx.coroutines.launch
import java.util.Locale

/** A backdrop picture faded into the page background on the left and at the bottom. */
@Composable
private fun BoxScope.Backdrop(url: String, heightFraction: Float = 1f) {
    Box(Modifier.fillMaxWidth().fillMaxHeight(heightFraction).align(Alignment.TopEnd)) {
        AsyncImage(url, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop, alpha = 0.55f)
        Box(Modifier.fillMaxSize().background(Brush.horizontalGradient(0f to Pi.bg, 0.45f to Pi.bg.copy(alpha = 0.75f), 1f to Color.Transparent)))
        Box(Modifier.fillMaxSize().background(Brush.verticalGradient(0.5f to Color.Transparent, 1f to Pi.bg)))
    }
}

@Composable
private fun Poster(url: String, aspect: Float, placeholder: String, width: androidx.compose.ui.unit.Dp) {
    Box(
        Modifier.width(width).aspectRatio(aspect).clip(RoundedCornerShape(12.dp)).background(Pi.panel),
        contentAlignment = Alignment.Center,
    ) {
        Text(placeholder, fontSize = 48.sp)
        Artwork(url, aspect)
    }
}

/** A movie, episode or video: artwork, details and the Play buttons. */
@Composable
fun DetailScreen(app: AppModel, nav: Nav, mem: ScreenMemory, id: Long) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    Loaded(load(app.refresh, id) { api.detail(id) }, onRetry = { app.refresh++ }) { d ->
        val m = d.media
        val meta = d.meta
        Box(Modifier.fillMaxSize()) {
            if (meta?.hasBackdrop == true) Backdrop(api.backdrop(id))
            Row(Modifier.fillMaxSize().padding(horizontal = 56.dp, vertical = 40.dp), verticalAlignment = Alignment.CenterVertically) {
                if (m.kind == "movie") Poster(api.thumb(id), 2f / 3f, "🎬", 230.dp)
                else Poster(api.thumb(id), 16f / 9f, PLACEHOLDER[m.kind] ?: "📺", 380.dp)
                Spacer(Modifier.width(44.dp))
                Column(Modifier.weight(1f)) {
                    if (m.kind == "episode") {
                        Text(listOfNotNull(m.showTitle, m.epCode.ifEmpty { null }).joinToString(" · "),
                            color = Pi.muted, style = MaterialTheme.typography.titleMedium)
                    }
                    Text(
                        if (m.kind == "movie") m.displayTitle else m.title,
                        style = MaterialTheme.typography.displaySmall, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    )
                    Spacer(Modifier.height(8.dp))
                    val info = listOfNotNull(
                        meta?.rating?.takeIf { it > 0 }?.let { String.format(Locale.ROOT, "★ %.1f", it) },
                        m.displayYear?.toString(),
                        runtime(m.duration),
                        m.resolution,
                        if (m.watched) "Watched" else null,
                    )
                    Text(info.joinToString("  ·  "), color = Pi.muted, style = MaterialTheme.typography.titleSmall)
                    meta?.overview?.let {
                        Spacer(Modifier.height(16.dp))
                        Text(it, style = MaterialTheme.typography.bodyLarge, maxLines = 6, overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 760.dp))
                    }
                    if (meta != null) People(meta)
                    Spacer(Modifier.height(28.dp))
                    val resumeAt = m.position?.takeIf { it > 5 && !m.watched }
                    Row(horizontalArrangement = Arrangement.spacedBy(14.dp), modifier = Modifier.focusRequester(mem.fallback)) {
                        PrimaryButton(
                            if (resumeAt != null) "Resume from ${clock(resumeAt)}" else "Play",
                            Modifier.remembered(mem, "play"), icon = PiIcons.play,
                        ) { app.play(ctx, listOf(id), start = resumeAt ?: 0.0) }
                        if (resumeAt != null) {
                            SecondaryButton("Start over", Modifier.remembered(mem, "restart")) { app.play(ctx, listOf(id), start = 0.0) }
                        }
                        SecondaryButton(if (m.watched) "Mark unwatched" else "Mark watched", Modifier.remembered(mem, "watched"), icon = PiIcons.check) {
                            scope.launch {
                                runCatching { api.saveProgress(id, 0.0, m.duration, watched = !m.watched) }
                                app.refresh++
                            }
                        }
                    }
                }
            }
        }
        FocusOnShow(mem)
    }
}

/** Director (a show's creators), top-billed cast with their roles, and the TMDB address. */
@Composable
private fun People(meta: Meta) {
    val crew = when {
        meta.directors.isNotEmpty() -> "Director" to meta.directors
        meta.creators.isNotEmpty() -> "Created by" to meta.creators
        else -> null
    }
    val label = SpanStyle(color = Pi.muted)
    val style = MaterialTheme.typography.bodyMedium
    val width = Modifier.widthIn(max = 760.dp)
    if (crew != null) {
        Spacer(Modifier.height(14.dp))
        Text(buildAnnotatedString {
            withStyle(label) { append(crew.first + "   ") }
            append(crew.second.joinToString(", "))
        }, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = width)
    }
    if (meta.cast.isNotEmpty()) {
        Spacer(Modifier.height(6.dp))
        Text(buildAnnotatedString {
            withStyle(label) { append("Cast   ") }
            meta.cast.forEachIndexed { i, r ->
                if (i > 0) append(",  ")
                append(r.name)
                r.character?.let { withStyle(label) { append(" ($it)") } }
            }
        }, style = style, maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = width)
    }
    // The TV can't open web pages: show the address, to type on a phone or computer.
    meta.url?.let {
        Spacer(Modifier.height(6.dp))
        Text(it.removePrefix("https://www."), color = Pi.muted, style = MaterialTheme.typography.bodySmall)
    }
}

/** A show: its overview, a Play button for the next episode, and a row per season. */
@Composable
fun ShowScreen(app: AppModel, nav: Nav, mem: ScreenMemory, library: String, show: String) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    val state = load(app.refresh, library, show) {
        val eps = app.library(library).filter { it.isEpisodeLike && it.show == show }
            .sortedWith(compareBy<Media>({ it.season ?: 0 }, { it.episode ?: 0 }, { it.title.lowercase() }))
        val meta = eps.firstOrNull()?.let { runCatching { api.detail(it.id).meta }.getOrNull() }
        eps to meta
    }
    Loaded(state, onRetry = { app.refresh++ }) { (eps, meta) ->
        if (eps.isEmpty()) {
            ErrorPanel("No episodes of $show in $library.", onRetry = null)
            return@Loaded
        }
        val nextUp = eps.firstOrNull { (it.position ?: 0.0) > 0 && !it.watched } ?: eps.firstOrNull { !it.watched } ?: eps.first()
        val seasons = eps.groupBy { it.season ?: 0 }
        Box(Modifier.fillMaxSize()) {
            if (meta?.hasBackdrop == true) Backdrop(api.backdrop(eps.first().id), 0.7f)
            LazyColumn(state = mem.list("show"), contentPadding = PaddingValues(bottom = 48.dp), modifier = Modifier.fillMaxSize()) {
                item("header") {
                    Column(Modifier.padding(start = SidePadding, end = SidePadding, top = 48.dp, bottom = 12.dp)) {
                        Text(meta?.title ?: eps.firstNotNullOfOrNull { it.tmdbTitle } ?: show, style = MaterialTheme.typography.displaySmall)
                        val info = listOfNotNull(
                            meta?.rating?.takeIf { it > 0 }?.let { String.format(Locale.ROOT, "★ %.1f", it) },
                            meta?.year?.toString(),
                            if (eps.size == 1) "1 episode" else "${eps.size} episodes",
                        )
                        Text(info.joinToString("  ·  "), color = Pi.muted, style = MaterialTheme.typography.titleSmall,
                            modifier = Modifier.padding(top = 6.dp))
                        meta?.overview?.let {
                            Text(it, maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge,
                                modifier = Modifier.padding(top = 14.dp).widthIn(max = 760.dp))
                        }
                        Spacer(Modifier.height(22.dp))
                        val label = (if ((nextUp.position ?: 0.0) > 0 && !nextUp.watched) "Resume " else "Play ") +
                            nextUp.epCode.ifEmpty { nextUp.title }
                        Box(Modifier.focusRequester(mem.fallback)) {
                            PrimaryButton(label, Modifier.remembered(mem, "playnext"), icon = PiIcons.play) {
                                app.play(ctx, listOf(nextUp.id))
                            }
                        }
                    }
                }
                seasons.forEach { (s, list) ->
                    item("season$s") {
                        val title = when {
                            s > 0 -> "Season $s"
                            seasons.size == 1 -> "Episodes"
                            else -> "Specials"
                        }
                        val tiles = list.map { e ->
                            mediaTile(app, nav, ctx, e, Shape.Wide, "ep").copy(
                                title = e.title,
                                subtitle = listOfNotNull(e.epCode.ifEmpty { null }, runtime(e.duration)).joinToString(" · "),
                            )
                        }
                        TileRow(title, tiles, Shape.Wide, mem, mem.list("season$s"))
                    }
                }
            }
        }
        FocusOnShow(mem)
    }
}

/** An album: cover, Play album, and the track list. */
@Composable
fun AlbumScreen(app: AppModel, mem: ScreenMemory, library: String, artist: String, album: String) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    val state = load(app.refresh, library, artist, album) {
        app.library(library)
            .filter { it.isAudio && (it.artist ?: "Unknown artist") == artist && (it.album ?: "Unknown album") == album }
            .sortedWith(compareBy<Media>({ it.track ?: Int.MAX_VALUE }, { it.title.lowercase() }))
    }
    Loaded(state, onRetry = { app.refresh++ }) { tracks ->
        if (tracks.isEmpty()) {
            ErrorPanel("This album is empty.", onRetry = null)
            return@Loaded
        }
        val ids = tracks.map { it.id }
        Row(Modifier.fillMaxSize().padding(horizontal = 56.dp, vertical = 40.dp)) {
            Poster(api.thumb(tracks.first().id, poster = true), 1f, "💿", 280.dp)
            Spacer(Modifier.width(44.dp))
            Column(Modifier.weight(1f)) {
                Text(album, style = MaterialTheme.typography.displaySmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val total = tracks.sumOf { it.duration ?: 0.0 }
                Text(listOfNotNull(artist, "${tracks.size} tracks", runtime(total)).joinToString("  ·  "),
                    color = Pi.muted, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(top = 6.dp))
                Spacer(Modifier.height(20.dp))
                Box(Modifier.focusRequester(mem.fallback)) {
                    PrimaryButton("Play album", Modifier.remembered(mem, "playall"), icon = PiIcons.play) { app.play(ctx, ids, 0, 0.0) }
                }
                Spacer(Modifier.height(16.dp))
                LazyColumn(state = mem.list("tracks"), contentPadding = PaddingValues(bottom = 24.dp)) {
                    itemsIndexed(tracks, key = { _, t -> t.id }) { i, t ->
                        ListItem(
                            selected = false,
                            onClick = { app.play(ctx, ids, i, 0.0) },
                            leadingContent = { Text(t.track?.toString() ?: "", color = Pi.muted, modifier = Modifier.width(28.dp)) },
                            trailingContent = { Text(t.duration?.let(::clock) ?: "", color = Pi.muted) },
                            colors = ListItemDefaults.colors(focusedContainerColor = Pi.panel2, focusedContentColor = Pi.text),
                            modifier = Modifier.remembered(mem, "t${t.id}"),
                            headlineContent = { Text(t.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        )
                    }
                }
            }
        }
        FocusOnShow(mem)
    }
}
