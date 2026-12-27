package dev.pistream.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.tv.material3.Button
import androidx.tv.material3.ButtonDefaults
import androidx.tv.material3.Icon
import androidx.tv.material3.ListItem
import androidx.tv.material3.ListItemDefaults
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import java.text.DateFormat
import java.util.Date

/** What a library's cards can be sorted by, and which way each goes first. */
enum class SortBy(val descFirst: Boolean) {
    Title(false),
    /** Albums only. */
    Artist(false),
    Added(true),
    Year(true),
    Length(true),
    Unwatched(false),
}

data class SortOrder(val by: SortBy, val desc: Boolean) {
    fun encode() = "${by.name}:${if (desc) "desc" else "asc"}"

    /** Pressing the selected option again reverses it; another option starts its usual way. */
    fun press(b: SortBy) = if (b == by) copy(desc = !desc) else SortOrder(b, b.descFirst)

    fun label(b: SortBy): String {
        val selected = b == by
        return when (b) {
            SortBy.Title -> if (selected && desc) "Z–A" else "A–Z"
            SortBy.Unwatched -> if (selected && desc) "Watched first" else "Unwatched first"
            SortBy.Artist -> if (selected && desc) "Artist name Z–A" else "Artist name"
            else -> {
                val name = when (b) { SortBy.Added -> "Date added"; SortBy.Year -> "Year"; else -> "Length" }
                if (selected) name + if (desc) " ↓" else " ↑" else name
            }
        }
    }

    companion object {
        val Default = SortOrder(SortBy.Title, false)

        fun decode(s: String): SortOrder {
            val by = SortBy.entries.firstOrNull { it.name == s.substringBefore(':') } ?: return Default
            return SortOrder(by, s.substringAfter(':', "") == "desc")
        }
    }
}

/** What sorting looks at for one card: a movie, or a whole show or album. */
class SortKeys(
    val title: String,
    val added: Long?,
    val year: Int?,
    val length: Double?,
    val watched: Boolean,
    /** An album's artist (null for anything else). */
    val artist: String? = null,
)

/** Sorted by [order]; cards missing the value go last either way, ties go A–Z. */
fun <T> List<T>.sortedFor(order: SortOrder, keys: (T) -> SortKeys): List<T> {
    val byTitle = compareBy<SortKeys, String>(String.CASE_INSENSITIVE_ORDER) { it.title }
    fun <K : Comparable<K>> by(value: (SortKeys) -> K?) = Comparator<SortKeys> { a, b ->
        val x = value(a)
        val y = value(b)
        when {
            x == null && y == null -> 0
            x == null -> 1
            y == null -> -1
            order.desc -> y.compareTo(x)
            else -> x.compareTo(y)
        }
    }
    val primary = when (order.by) {
        SortBy.Title -> if (order.desc) byTitle.reversed() else byTitle
        SortBy.Artist -> Comparator<SortKeys> { a, b ->
            val x = a.artist
            val y = b.artist
            when {
                x == null && y == null -> 0
                x == null -> 1
                y == null -> -1
                order.desc -> String.CASE_INSENSITIVE_ORDER.compare(y, x)
                else -> String.CASE_INSENSITIVE_ORDER.compare(x, y)
            }
        }
        SortBy.Added -> by { it.added }
        SortBy.Year -> by { it.year }
        SortBy.Length -> by { it.length }
        SortBy.Unwatched -> by { it.watched }
    }
    val cmp = primary.then(byTitle)
    return map { it to keys(it) }.sortedWith { a, b -> cmp.compare(a.second, b.second) }.map { it.first }
}

/** The line under a card when it shows what the cards are sorted by, or null to keep the usual one. */
fun SortOrder.subtitle(k: SortKeys): String? = when (by) {
    SortBy.Added -> k.added?.let { "Added " + DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(it * 1000)) }
    SortBy.Length -> runtime(k.length)
    else -> null
}

/**
 * A row of choices above a library's cards; [trailing] goes at its end (the genre filter).
 * [albums]: the library has albums, so "Artist name" is offered.
 */
@Composable
fun SortBar(order: SortOrder, mem: ScreenMemory, prefix: String, onChange: (SortOrder) -> Unit, albums: Boolean = false, trailing: @Composable () -> Unit = {}) {
    Row(
        Modifier.padding(start = SidePadding, end = SidePadding, top = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BarLabel("Sort")
        SortBy.entries.filter { it != SortBy.Artist || albums }.forEach { b ->
            Choice(order.label(b), b == order.by, Modifier.remembered(mem, "$prefix:sort:${b.name}")) { onChange(order.press(b)) }
        }
        trailing()
    }
}

/** What the genre button says: "All genres", one or two names, or how many. */
fun genresLabel(selected: Set<String>): String = when {
    selected.isEmpty() -> "All genres"
    selected.size <= 2 -> selected.sortedWith(String.CASE_INSENSITIVE_ORDER).joinToString(", ")
    else -> "${selected.size} genres"
}

/**
 * The genre filter: a button that drops down a list of the library's genres to tick,
 * any number of them (a card shows when it has any of the ticked genres). Back closes it.
 */
@Composable
fun GenreDropdown(genres: List<String>, selected: Set<String>, mem: ScreenMemory, prefix: String, onChange: (Set<String>) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Button(
            onClick = { open = true },
            modifier = Modifier.padding(start = 14.dp).remembered(mem, "$prefix:genres"),
            colors = ButtonDefaults.colors(
                containerColor = if (selected.isNotEmpty()) Pi.accent else Pi.panel2,
                contentColor = if (selected.isNotEmpty()) Pi.onAccent else Pi.text,
                focusedContainerColor = Pi.text,
                focusedContentColor = Pi.onAccent,
            ),
            scale = ButtonDefaults.scale(focusedScale = 1.05f),
            contentPadding = PaddingValues(start = 16.dp, end = 10.dp, top = 6.dp, bottom = 6.dp),
        ) {
            Text(genresLabel(selected), style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 220.dp))
            Icon(PiIcons.chevronDown, null, Modifier.padding(start = 4.dp).size(20.dp))
        }
        if (open) {
            val first = remember { FocusRequester() }
            Popup(
                // Just under the button, lined up with its left edge.
                offset = IntOffset(0, with(LocalDensity.current) { 48.dp.roundToPx() }),
                onDismissRequest = { open = false },
                properties = PopupProperties(focusable = true),
            ) {
                LazyColumn(
                    Modifier.width(280.dp).heightIn(max = 340.dp)
                        .shadow(12.dp, RoundedCornerShape(12.dp)).background(Pi.panel, RoundedCornerShape(12.dp)),
                    contentPadding = PaddingValues(8.dp),
                ) {
                    item(key = "") {
                        GenreOption("All genres", selected.isEmpty(), Modifier.focusRequester(first)) { onChange(emptySet()) }
                    }
                    items(genres, key = { it }) { g ->
                        GenreOption(g, g in selected) { onChange(if (g in selected) selected - g else selected + g) }
                    }
                }
                LaunchedEffect(Unit) {
                    withFrameNanos { }
                    runCatching { first.requestFocus() }
                }
            }
        }
    }
}

@Composable
private fun GenreOption(label: String, checked: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    ListItem(
        selected = checked,
        onClick = onClick,
        modifier = modifier,
        colors = ListItemDefaults.colors(
            selectedContainerColor = Pi.panel2, selectedContentColor = Pi.text,
            focusedContainerColor = Pi.text, focusedContentColor = Pi.onAccent,
        ),
        trailingContent = { if (checked) Icon(PiIcons.check, null, Modifier.size(20.dp)) },
        headlineContent = { Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
    )
}

@Composable
private fun BarLabel(text: String) {
    Text(text, color = Pi.muted, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(end = 4.dp))
}

@Composable
private fun Choice(text: String, selected: Boolean, modifier: Modifier, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier,
        colors = ButtonDefaults.colors(
            containerColor = if (selected) Pi.accent else Pi.panel2,
            contentColor = if (selected) Pi.onAccent else Pi.text,
            focusedContainerColor = Pi.text,
            focusedContentColor = Pi.onAccent,
        ),
        scale = ButtonDefaults.scale(focusedScale = 1.05f),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
    ) {
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}
