package dev.pistream.tv.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.tv.material3.Button
import androidx.tv.material3.ButtonDefaults
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import java.text.DateFormat
import java.util.Date

/** What a library's cards can be sorted by, and which way each goes first. */
enum class SortBy(val descFirst: Boolean) {
    Title(false),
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

/** A row of choices above a library's cards. */
@Composable
fun SortBar(order: SortOrder, mem: ScreenMemory, prefix: String, onChange: (SortOrder) -> Unit) {
    Row(
        Modifier.padding(start = SidePadding, end = SidePadding, top = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BarLabel("Sort")
        SortBy.entries.forEach { b ->
            Choice(order.label(b), b == order.by, Modifier.remembered(mem, "$prefix:sort:${b.name}")) { onChange(order.press(b)) }
        }
    }
}

/** A scrolling row of genres under the sort bar: "All", then each genre in the library. */
@Composable
fun GenreBar(genres: List<String>, selected: String, mem: ScreenMemory, prefix: String, onChange: (String) -> Unit) {
    Row(Modifier.padding(start = SidePadding, top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        BarLabel("Genre")
        LazyRow(
            state = mem.list("$prefix:genres"),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            // Room for the focused button to grow, and to scroll the last one clear of the edge.
            contentPadding = PaddingValues(start = 10.dp, end = SidePadding, top = 4.dp, bottom = 4.dp),
        ) {
            items(listOf("") + genres, key = { it }) { g ->
                Choice(g.ifEmpty { "All" }, g == selected, Modifier.remembered(mem, "$prefix:genre:$g")) { onChange(g) }
            }
        }
    }
}

@Composable
private fun BarLabel(text: String) {
    // Same width for both bars, so their buttons line up.
    Text(text, color = Pi.muted, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.width(48.dp))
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
