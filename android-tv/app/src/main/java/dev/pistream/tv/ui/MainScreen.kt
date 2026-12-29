package dev.pistream.tv.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusRestorer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.tv.material3.Icon
import androidx.tv.material3.ListItem
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Switch
import androidx.tv.material3.Tab
import androidx.tv.material3.TabRow
import androidx.tv.material3.Text
import dev.pistream.tv.AppModel
import dev.pistream.tv.BuildConfigInfo
import dev.pistream.tv.Library
import dev.pistream.tv.Media
import dev.pistream.tv.Nav
import dev.pistream.tv.Screen
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private sealed interface TabKind {
    val label: String
    data object Home : TabKind { override val label = "Home" }
    data class Lib(val lib: Library) : TabKind { override val label = lib.name }
    data object Search : TabKind { override val label = "Search" }
    data object Settings : TabKind { override val label = "Settings" }
}

@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun MainScreen(app: AppModel, nav: Nav, mem: ScreenMemory) {
    val api = app.api ?: return
    val libs = load(app.refresh) { api.libraries() }
    // The libraries seen last, while they load again (coming back from a movie): without
    // them the tabs would be fewer for a moment, and the remembered one the wrong one.
    @Suppress("UNCHECKED_CAST")
    val libList = (libs as? Load.Ok)?.value?.also { mem.values["libs"] = it } ?: mem.values["libs"] as? List<Library>
    val tabs = buildList {
        add(TabKind.Home)
        libList?.forEach { add(TabKind.Lib(it)) }
        add(TabKind.Search)
        add(TabKind.Settings)
    }
    var tab by remember { mutableIntStateOf(mem.values["tab"] as? Int ?: 0) }
    if (tab >= tabs.size && libs !is Load.Loading) tab = 0
    if (tab >= tabs.size) return // the remembered tab is a library: wait for the list
    fun select(i: Int) {
        if (i == tab) return
        tab = i
        mem.values["tab"] = i
        mem.restorePending = false // focus stays on the tabs while browsing them
    }
    val tabsFocus = remember { FocusRequester() }
    // Back from another tab goes Home first; from Home it leaves the app.
    BackHandler(enabled = tab != 0) {
        select(0)
        runCatching { tabsFocus.requestFocus() }
    }

    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().padding(start = SidePadding, end = SidePadding, top = 24.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Logo(30.dp)
            Spacer(Modifier.width(10.dp))
            Text("PiStream", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Spacer(Modifier.width(28.dp))
            TabRow(selectedTabIndex = tab, modifier = Modifier.focusRequester(tabsFocus).focusRestorer()) {
                tabs.forEachIndexed { i, t ->
                    Tab(selected = i == tab, onFocus = { select(i) }) {
                        Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            when (t) {
                                TabKind.Search -> Icon(PiIcons.search, null, Modifier.size(18.dp).padding(end = 2.dp))
                                TabKind.Settings -> Icon(PiIcons.settings, null, Modifier.size(18.dp).padding(end = 2.dp))
                                else -> {}
                            }
                            if (t is TabKind.Search || t is TabKind.Settings) Spacer(Modifier.width(6.dp))
                            Text(t.label, style = MaterialTheme.typography.titleSmall)
                        }
                    }
                }
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (libs is Load.Failed) {
                ErrorPanel(libs.message, onRetry = { app.refresh++ }) {
                    SecondaryButton("Change server") { nav.push(Screen.Setup) }
                }
                return@Box
            }
            // key(): each tab gets its own loading state.
            key(tabs[tab]) {
                when (val t = tabs[tab]) {
                    TabKind.Home -> HomeContent(app, nav, mem)
                    is TabKind.Lib -> LibraryContent(app, nav, mem, t.lib)
                    TabKind.Search -> SearchContent(app, nav, mem)
                    TabKind.Settings -> SettingsContent(app, nav, mem)
                }
            }
        }
    }
}

/** A card for one file. Wide cards ask the server for landscape art. */
fun mediaTile(app: AppModel, nav: Nav, ctx: Context, m: Media, shape: Shape, prefix: String): Tile {
    val api = requireNotNull(app.api)
    val image = when {
        shape == Shape.Wide -> api.thumb(m.id, wide = true)
        m.kind == "episode" && shape == Shape.Poster -> api.thumb(m.id, poster = true)
        else -> api.thumb(m.id)
    }
    return Tile(
        key = "$prefix:${m.id}",
        title = m.displayTitle,
        subtitle = m.subtitle,
        image = image,
        placeholder = PLACEHOLDER[m.kind] ?: "🎬",
        progress = if (m.watched) 0f else m.progress,
        watched = m.watched,
        onClick = { if (m.isAudio) app.play(ctx, listOf(m.id)) else nav.push(Screen.Detail(m.id)) },
    )
}

private data class Section(val title: String, val shape: Shape, val tiles: List<Tile>)

/** Rows of cards, or a grid when there's only one kind of thing to show. */
@Composable
private fun Sections(sections: List<Section>, mem: ScreenMemory, prefix: String, empty: String) {
    when {
        sections.isEmpty() -> Centered { Text(empty, color = Pi.muted, style = MaterialTheme.typography.titleMedium) }
        sections.size == 1 -> {
            val s = sections[0]
            LazyVerticalGrid(
                columns = GridCells.Adaptive(s.shape.width),
                state = mem.grid("$prefix:grid"),
                contentPadding = PaddingValues(start = SidePadding, end = SidePadding, top = 16.dp, bottom = 48.dp),
                horizontalArrangement = Arrangement.spacedBy(22.dp),
                verticalArrangement = Arrangement.spacedBy(26.dp),
                modifier = Modifier.fillMaxSize().focusRequester(mem.fallback),
            ) {
                items(s.tiles, key = { it.key }) { TileCard(it, s.shape, mem, width = null) }
            }
            FocusOnShow(mem)
        }
        else -> {
            LazyColumn(
                state = mem.list("$prefix:rows"),
                contentPadding = PaddingValues(top = 8.dp, bottom = 48.dp),
                modifier = Modifier.fillMaxSize().focusRequester(mem.fallback),
            ) {
                items(sections, key = { it.title }) { s ->
                    TileRow(s.title, s.tiles, s.shape, mem, mem.list("$prefix:row:${s.title}"))
                }
            }
            FocusOnShow(mem)
        }
    }
}

@Composable
private fun HomeContent(app: AppModel, nav: Nav, mem: ScreenMemory) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    Loaded(load(app.refresh) { api.home() }, onRetry = { app.refresh++ }) { home ->
        val sections = buildList {
            if (home.continueWatching.isNotEmpty()) {
                add(Section("Continue watching", Shape.Wide, home.continueWatching.map { mediaTile(app, nav, ctx, it, Shape.Wide, "cw") }))
            }
            if (home.favorites.isNotEmpty()) {
                // A show's card opens the show; a movie's opens its details.
                add(Section("Favorites", Shape.Poster, home.favorites.map { m ->
                    val show = m.show
                    if (m.isEpisodeLike && show != null) Tile(
                        key = "fav:show:${m.library}/$show",
                        title = m.tmdbTitle ?: show,
                        subtitle = "TV show",
                        image = api.thumb(m.id, poster = true),
                        placeholder = PLACEHOLDER["show"]!!,
                        onClick = { nav.push(Screen.Show(m.library, show)) },
                    ) else mediaTile(app, nav, ctx, m, Shape.Poster, "fav")
                }))
            }
            if (home.recent.isNotEmpty()) {
                add(Section("Recently added", Shape.Poster, home.recent.map { mediaTile(app, nav, ctx, it, Shape.Poster, "new") }))
            }
        }
        // Home always uses rows, even with only one of them.
        if (sections.size == 1) {
            LazyColumn(
                contentPadding = PaddingValues(top = 8.dp, bottom = 48.dp),
                modifier = Modifier.fillMaxSize().focusRequester(mem.fallback),
            ) {
                item { TileRow(sections[0].title, sections[0].tiles, sections[0].shape, mem, mem.list("home:row")) }
            }
            FocusOnShow(mem)
        } else {
            Sections(sections, mem, "home", "Your library is empty. Add a [[library]] to the server's config.toml.")
        }
    }
}

@Composable
private fun LibraryContent(app: AppModel, nav: Nav, mem: ScreenMemory, lib: Library) {
    val ctx = LocalContext.current
    val prefix = "lib:${lib.name}"
    var order by remember { mutableStateOf(SortOrder.decode(app.prefs.sort(lib.name))) }
    var picked by remember { mutableStateOf(app.prefs.genres(lib.name)) }
    // A new order starts the cards from the top (but coming back from a movie keeps your place).
    var resorted by remember { mutableStateOf(false) }
    Loaded(load(app.refresh, lib.name) { app.library(lib.name) }, onRetry = { app.refresh++ }) { all ->
        val api = requireNotNull(app.api)
        // The genres in this library (from TMDB). Saved ones no longer in it are left out;
        // none left means all. A card shows when it has any of the picked genres.
        val genres = remember(all) { all.flatMap { it.genres }.distinct().sortedWith(String.CASE_INSENSITIVE_ORDER) }
        val shown = picked.filter { it in genres }.toSet()
        val items = if (shown.isEmpty()) all else all.filter { m -> m.genres.any { it in shown } }
        fun Media.keys() = SortKeys(displayTitle, addedAt, displayYear, duration, watched)
        fun Tile.sortedSubtitle(k: SortKeys) = order.subtitle(k)?.let { copy(subtitle = it) } ?: this

        val sections = buildList {
            val movies = items.filter { it.kind == "movie" }.sortedFor(order) { it.keys() }
            if (movies.isNotEmpty()) add(Section("Movies", Shape.Poster, movies.map {
                mediaTile(app, nav, ctx, it, Shape.Poster, prefix).sortedSubtitle(it.keys())
            }))

            val shows = items.filter { it.isEpisodeLike }.groupBy { it.show.orEmpty() }.map { (show, eps) ->
                val first = eps.minWith(compareBy({ it.season ?: 0 }, { it.episode ?: 0 }))
                val keys = SortKeys(
                    title = eps.firstNotNullOfOrNull { it.tmdbTitle } ?: show, // TMDB name, else the folder
                    added = eps.mapNotNull { it.addedAt }.maxOrNull(), // the newest episode
                    year = first.tmdbYear ?: eps.mapNotNull { it.year }.minOrNull(),
                    length = eps.sumOf { it.duration ?: 0.0 }.takeIf { it > 0 },
                    watched = eps.all { it.watched },
                )
                Triple(show, eps, keys)
            }.sortedFor(order) { it.third }
            if (shows.isNotEmpty()) add(Section("Shows", Shape.Poster, shows.map { (show, eps, keys) ->
                val first = eps.minWith(compareBy({ it.season ?: 0 }, { it.episode ?: 0 }))
                Tile(
                    key = "$prefix:show:$show",
                    title = keys.title,
                    subtitle = if (eps.size == 1) "1 episode" else "${eps.size} episodes",
                    image = api.thumb(first.id, poster = true),
                    placeholder = PLACEHOLDER["show"]!!,
                    watched = keys.watched,
                    onClick = { nav.push(Screen.Show(lib.name, show)) },
                ).sortedSubtitle(keys)
            }))

            val videos = items.filter { it.kind == "video" && it.show == null }.sortedFor(order) { it.keys() }
            if (videos.isNotEmpty()) add(Section("Videos", Shape.Wide, videos.map {
                mediaTile(app, nav, ctx, it, Shape.Wide, prefix).sortedSubtitle(it.keys())
            }))

            val albums = items.filter { it.isAudio }
                .groupBy { (it.artist ?: "Unknown artist") to (it.album ?: "Unknown album") }
                .map { (k, tracks) ->
                    val keys = SortKeys(
                        title = "${k.second} ${k.first}", // album, then artist for ties
                        added = tracks.mapNotNull { it.addedAt }.maxOrNull(),
                        year = tracks.mapNotNull { it.year }.maxOrNull(),
                        length = tracks.sumOf { it.duration ?: 0.0 }.takeIf { it > 0 },
                        watched = tracks.all { it.watched },
                        artist = k.first,
                    )
                    Triple(k, tracks, keys)
                }.sortedFor(order) { it.third }
            if (albums.isNotEmpty()) add(Section("Albums", Shape.Square, albums.map { (k, tracks, keys) ->
                val (artist, album) = k
                Tile(
                    key = "$prefix:album:$artist/$album",
                    title = album,
                    subtitle = artist,
                    image = api.thumb(tracks.first().id, poster = true),
                    placeholder = PLACEHOLDER["album"]!!,
                    onClick = { nav.push(Screen.Album(lib.name, artist, album)) },
                ).let { t -> order.subtitle(keys)?.let { t.copy(subtitle = "$artist · $it") } ?: t }
            }))
        }

        LaunchedEffect(order, shown) {
            if (!resorted) return@LaunchedEffect
            mem.grid("$prefix:grid").scrollToItem(0)
            mem.list("$prefix:rows").scrollToItem(0)
            sections.forEach { mem.list("$prefix:row:${it.title}").scrollToItem(0) }
        }

        Column(Modifier.fillMaxSize()) {
            if (all.isNotEmpty()) SortBar(
                order, mem, prefix,
                albums = all.any { it.isAudio },
                onChange = {
                    order = it
                    resorted = true
                    app.prefs.setSort(lib.name, it.encode())
                },
                trailing = {
                    if (genres.isNotEmpty()) GenreDropdown(genres, shown, mem, prefix) {
                        picked = it
                        resorted = true
                        app.prefs.setGenres(lib.name, it)
                    }
                },
            )
            Box(Modifier.weight(1f)) {
                Sections(sections, mem, prefix, if (lib.online) "Nothing in ${lib.name} yet." else "${lib.name}'s folder is offline on the server.")
            }
        }
    }
}

@Composable
private fun SearchContent(app: AppModel, nav: Nav, mem: ScreenMemory) {
    val api = app.api ?: return
    val ctx = LocalContext.current
    var query by remember { mutableStateOf(mem.values["q"] as? String ?: "") }
    // The last results are kept, so coming back from one shows them at once and the card
    // you picked can take the focus again (else it falls on the tabs, which switches tab).
    @Suppress("UNCHECKED_CAST")
    var results by remember { mutableStateOf(mem.values["q:results"] as? Load<List<Media>>) }
    LaunchedEffect(query, app.refresh) {
        mem.values["q"] = query
        if (query.isBlank()) { results = null; mem.values.remove("q:results"); return@LaunchedEffect }
        if (mem.values["q:for"] != query) delay(350) // wait for typing to pause
        val r: Load<List<Media>> = try { Load.Ok(api.search(query.trim())) } catch (e: Exception) { Load.Failed(e.message ?: "Search failed") }
        results = r
        mem.values["q:results"] = r
        mem.values["q:for"] = query
    }
    Column(Modifier.fillMaxSize()) {
        Field(
            label = "Search",
            value = query,
            onChange = { query = it },
            placeholder = "Movies, shows, artists…",
            modifier = Modifier.padding(horizontal = SidePadding, vertical = 12.dp).widthIn(max = 640.dp),
        )
        when (val r = results) {
            null -> {}
            is Load.Loading -> {}
            is Load.Failed -> Text(r.message, color = Pi.muted, modifier = Modifier.padding(SidePadding))
            is Load.Ok -> {
                val items = r.value
                // Best matches first within each section. An episode found by its show stands
                // for the show, a track found by its album or artist for the album.
                fun Media.hit(vararg fields: String) = (matches.ifEmpty { listOf("title") }).any { it in fields }
                val sections = buildList {
                    fun add(title: String, shape: Shape, tiles: List<Tile>) { if (tiles.isNotEmpty()) add(Section(title, shape, tiles)) }
                    add("Movies", Shape.Poster, items.filter { it.kind == "movie" || (it.kind == "video" && it.show == null) }
                        .map { mediaTile(app, nav, ctx, it, Shape.Poster, "q") })
                    add("TV shows", Shape.Poster, items.filter { it.isEpisodeLike && it.hit("show") }
                        .distinctBy { it.library to it.show }
                        .map { m ->
                            val show = m.show.orEmpty()
                            Tile(
                                key = "q:show:${m.library}/$show",
                                title = m.tmdbTitle ?: show,
                                subtitle = m.library,
                                image = api.thumb(m.id, poster = true),
                                placeholder = PLACEHOLDER["show"]!!,
                                onClick = { nav.push(Screen.Show(m.library, show)) },
                            )
                        })
                    add("Episodes", Shape.Wide, items.filter { it.isEpisodeLike && it.hit("title") }
                        .map { mediaTile(app, nav, ctx, it, Shape.Wide, "q") })
                    add("Albums", Shape.Square, items.filter { it.isAudio && it.hit("album", "artist") }
                        .distinctBy { Triple(it.library, it.artist, it.album) }
                        .map { m ->
                            val artist = m.artist ?: "Unknown artist"
                            val album = m.album ?: "Unknown album"
                            Tile(
                                key = "q:album:${m.library}/$artist/$album",
                                title = album,
                                subtitle = artist,
                                image = api.thumb(m.id, poster = true),
                                placeholder = PLACEHOLDER["album"]!!,
                                onClick = { nav.push(Screen.Album(m.library, artist, album)) },
                            )
                        })
                    add("Tracks", Shape.Square, items.filter { it.isAudio && it.hit("title") }
                        .map { mediaTile(app, nav, ctx, it, Shape.Square, "q") })
                }
                if (sections.isEmpty()) {
                    Text("No matches.", color = Pi.muted, modifier = Modifier.padding(horizontal = SidePadding))
                } else {
                    LazyColumn(state = mem.list("q:rows"), contentPadding = PaddingValues(bottom = 48.dp)) {
                        items(sections, key = { it.title }) { s -> TileRow(s.title, s.tiles, s.shape, mem, mem.list("q:${s.title}")) }
                    }
                }
            }
        }
    }
    // Coming back from a result: focus the card you picked (no automatic focus otherwise).
    LaunchedEffect(Unit) { if (mem.focused?.startsWith("q:") != true) mem.restorePending = false }
}

@Composable
private fun SettingsContent(app: AppModel, nav: Nav, mem: ScreenMemory) {
    val api = app.api ?: return
    val scope = rememberCoroutineScope()
    val status = load(app.refresh) { api.status() }
    var directPlay by remember { mutableStateOf(app.prefs.directPlay) }
    var note by remember { mutableStateOf<String?>(null) }

    Column(Modifier.fillMaxSize().padding(horizontal = SidePadding, vertical = 16.dp).widthIn(max = 760.dp)) {
        Text("Server", style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(6.dp))
        Text(api.base, color = Pi.muted)
        Text(
            when (status) {
                is Load.Ok -> status.value.run {
                    listOf(
                        "PiStream $version",
                        "$items items",
                        if (ffmpeg) "ffmpeg ready" else "no ffmpeg: only direct play",
                        if (tmdb) "TMDB on" else "TMDB off",
                    ).joinToString(" · ") + if (scanning) " · scanning…" else ""
                }
                is Load.Failed -> status.message
                Load.Loading -> "…"
            },
            color = Pi.muted,
        )
        Spacer(Modifier.height(18.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.focusRequester(mem.fallback)) {
            SecondaryButton("Rescan library", icon = PiIcons.rescan, modifier = Modifier.remembered(mem, "set:scan")) {
                scope.launch {
                    note = try { api.scan(); "Scanning… new files show up in a minute." } catch (e: Exception) { e.message }
                    delay(4000)
                    app.refresh++
                }
            }
            SecondaryButton("Change server", modifier = Modifier.remembered(mem, "set:server")) { nav.push(Screen.Setup) }
        }
        note?.let { Text(it, color = Pi.muted, modifier = Modifier.padding(top = 10.dp)) }
        Spacer(Modifier.height(28.dp))
        Text("Playback", style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(6.dp))
        ListItem(
            selected = false,
            onClick = { directPlay = !directPlay; app.prefs.directPlay = directPlay },
            headlineContent = { Text("Direct play") },
            supportingContent = {
                Text(
                    "Play files as they are when this TV can decode them (saves the Pi's CPU). " +
                        "Turn off if some videos stutter or show no picture.",
                    color = Pi.muted,
                )
            },
            trailingContent = { Switch(checked = directPlay, onCheckedChange = null) },
            modifier = Modifier.remembered(mem, "set:direct"),
        )
        Spacer(Modifier.height(28.dp))
        Text("PiStream for Android TV ${BuildConfigInfo.versionName(LocalContext.current)}", color = Pi.muted,
            style = MaterialTheme.typography.bodySmall)
    }
}
