package dev.pistream.tv.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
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
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DetailScreen(app: AppModel, nav: Nav, mem: ScreenMemory, id: Long) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    Loaded(load(app.refresh, id) { api.detail(id) }, onRetry = { app.refresh++ }) { d ->
        val m = d.media
        val meta = d.meta
        val people = meta?.let(::peopleTiles).orEmpty()
        Box(Modifier.fillMaxSize()) {
            if (meta?.hasBackdrop == true) Backdrop(api.backdrop(id))
            // The details fill the screen; the cast & crew row sits below, its title peeking
            // out, and scrolls into view when the focus moves down to it.
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val screen = maxHeight
                val scroll = rememberScrollState()
                // On a TV, a scrolling column keeps the focused element ~30% down the screen,
                // which would push the title off the top. Here it only ever shows the top
                // (focus on the buttons) or the bottom (focus on the cast row), set below.
                val rowSpec = LocalBringIntoViewSpec.current
                CompositionLocalProvider(LocalBringIntoViewSpec provides NoBringIntoView) {
                    Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                        Row(
                            Modifier.fillMaxWidth().height(if (people.isEmpty()) screen else screen - 44.dp)
                                // Focus up here (the buttons): show the whole top, title included.
                                .onFocusChanged { if (it.hasFocus) scope.launch { scroll.animateScrollTo(0) } }
                                .padding(horizontal = 56.dp, vertical = 40.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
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
                                // Wraps to a second line when Resume, Start over, Mark watched and
                                // Favorites don't fit side by side.
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                                    verticalArrangement = Arrangement.spacedBy(14.dp),
                                    modifier = Modifier.focusRequester(mem.fallback),
                                ) {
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
                                    // An episode's show is a favorite from the show's page.
                                    if (!m.isEpisodeLike && !m.isAudio) {
                                        FavoriteButton(m.favorite, Modifier.remembered(mem, "fav")) {
                                            scope.launch {
                                                runCatching { api.setFavorite(id, !m.favorite) }
                                                app.refresh++
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if (people.isNotEmpty()) {
                            // The row itself still scrolls sideways to follow the focus.
                            CompositionLocalProvider(LocalBringIntoViewSpec provides rowSpec) {
                                TileRow(
                                    "Cast & crew", people, Shape.Poster, mem, mem.list("people"),
                                    Modifier.padding(bottom = 28.dp)
                                        .onFocusChanged { if (it.hasFocus) scope.launch { scroll.animateScrollTo(scroll.maxValue) } },
                                    width = 130.dp,
                                )
                            }
                        }
                    }
                }
            }
        }
        FocusOnShow(mem)
    }
}

/** Never scrolls by itself to show the focused element (see DetailScreen). */
@OptIn(ExperimentalFoundationApi::class)
private object NoBringIntoView : BringIntoViewSpec {
    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float) = 0f
}

/** Directors (a show's creators) first, then the top-billed cast; the cards do nothing when picked. */
private fun peopleTiles(meta: Meta): List<Tile> {
    fun initials(n: String) = n.split(' ').filter { it.isNotBlank() }.take(2).joinToString("") { it.take(1).uppercase() }
    val crew = meta.directors.map { Triple(it.name, "Director", it.photo) } +
        meta.creators.map { Triple(it.name, "Creator", it.photo) } +
        meta.cast.map { Triple(it.name, it.character.orEmpty(), it.photo) }
    return crew.mapIndexed { i, (name, role, photo) ->
        Tile(key = "person:$i", title = name, subtitle = role, image = photo, placeholder = initials(name), onClick = {})
    }
}

/** Director (a show's creators) at a glance, and the TMDB address. The photos are in the row below. */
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
            append(crew.second.joinToString(", ") { it.name })
        }, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = width)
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
    val scope = rememberCoroutineScope()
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
                        val favorite = eps.any { it.favorite }
                        Row(horizontalArrangement = Arrangement.spacedBy(14.dp), modifier = Modifier.focusRequester(mem.fallback)) {
                            PrimaryButton(label, Modifier.remembered(mem, "playnext"), icon = PiIcons.play) {
                                app.play(ctx, listOf(nextUp.id))
                            }
                            FavoriteButton(favorite, Modifier.remembered(mem, "fav")) {
                                scope.launch {
                                    runCatching { api.setFavorite(library, show, !favorite) }
                                    app.refresh++
                                }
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
            .sortedWith(compareBy<Media>({ it.disc ?: 0 }, { it.track ?: Int.MAX_VALUE }, { it.title.lowercase() }))
    }
    Loaded(state, onRetry = { app.refresh++ }) { tracks ->
        if (tracks.isEmpty()) {
            ErrorPanel("This album is empty.", onRetry = null)
            return@Loaded
        }
        val ids = tracks.map { it.id }
        // An album in several parts: a heading per disc, like a show's seasons.
        val discs = tracks.withIndex().groupBy { it.value.disc ?: 0 }
        Row(Modifier.fillMaxSize().padding(horizontal = 56.dp, vertical = 40.dp)) {
            Poster(api.thumb(tracks.first().id, poster = true), 1f, "💿", 280.dp)
            Spacer(Modifier.width(44.dp))
            Column(Modifier.weight(1f)) {
                Text(album, style = MaterialTheme.typography.displaySmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val total = tracks.sumOf { it.duration ?: 0.0 }
                Text(listOfNotNull(artist, if (discs.size > 1) "${discs.size} discs" else null, "${tracks.size} tracks", runtime(total)).joinToString("  ·  "),
                    color = Pi.muted, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(top = 6.dp))
                Spacer(Modifier.height(20.dp))
                Box(Modifier.focusRequester(mem.fallback)) {
                    PrimaryButton("Play album", Modifier.remembered(mem, "playall"), icon = PiIcons.play) { app.play(ctx, ids, 0, 0.0) }
                }
                Spacer(Modifier.height(16.dp))
                LazyColumn(state = mem.list("tracks"), contentPadding = PaddingValues(bottom = 24.dp)) {
                    discs.forEach { (disc, rows) ->
                    if (discs.size > 1) item("disc$disc") {
                        val first = rows.first().value
                        Text(first.discName ?: if (disc > 0) "Disc $disc" else "Other", style = MaterialTheme.typography.titleMedium,
                            modifier = Modifier.padding(start = 16.dp, top = 18.dp, bottom = 6.dp))
                    }
                    items(rows, key = { it.value.id }) { (i, t) ->
                        ListItem(
                            selected = false,
                            onClick = { app.play(ctx, ids, i, 0.0) },
                            leadingContent = { Text(t.track?.toString() ?: "", color = Pi.muted, modifier = Modifier.width(28.dp)) },
                            trailingContent = { Text(t.duration?.let(::clock) ?: "", color = Pi.muted) },
                            colors = ListItemDefaults.colors(focusedContainerColor = Pi.panel2, focusedContentColor = Pi.text),
                            modifier = Modifier.remembered(mem, "t${t.id}"),
                            headlineContent = { Text(t.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                            // On a compilation: who sings each song.
                            supportingContent = t.trackArtist?.takeIf { it != t.artist }?.let { a ->
                                { Text(a, color = Pi.muted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                            },
                        )
                    }
                    }
                }
            }
        }
        FocusOnShow(mem)
    }
}

/** Adds to the favorites (shown on the home screen), or says it's one and takes it out. */
@Composable
private fun FavoriteButton(favorite: Boolean, modifier: Modifier, onClick: () -> Unit) {
    SecondaryButton(if (favorite) "Favorite" else "Add to favorites", modifier, icon = if (favorite) PiIcons.starFilled else PiIcons.star, onClick = onClick)
}
