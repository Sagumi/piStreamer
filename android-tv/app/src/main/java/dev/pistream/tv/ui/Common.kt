package dev.pistream.tv.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.tv.material3.Button
import androidx.tv.material3.ButtonDefaults
import androidx.tv.material3.Icon
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import kotlinx.coroutines.CancellationException
import java.util.Locale

/** The state of something loaded from the server. */
sealed interface Load<out T> {
    data object Loading : Load<Nothing>
    data class Ok<T>(val value: T) : Load<T>
    data class Failed(val message: String) : Load<Nothing>
}

/**
 * Runs [block] whenever [keys] change. A reload keeps showing the old data until the new
 * data arrives, and keeps it if the reload fails (the screen doesn't flash an error).
 */
@Composable
fun <T> load(vararg keys: Any?, block: suspend () -> T): Load<T> {
    val state = remember { mutableStateOf<Load<T>>(Load.Loading) }
    LaunchedEffect(*keys) {
        state.value = try {
            Load.Ok(block())
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (state.value is Load.Ok) state.value else Load.Failed(e.message ?: "Something went wrong")
        }
    }
    return state.value
}

/** Shows the loading or error state, or the content once loaded. */
@Composable
fun <T> Loaded(state: Load<T>, onRetry: () -> Unit, content: @Composable (T) -> Unit) {
    when (state) {
        is Load.Loading -> Centered { Spinner() }
        is Load.Failed -> ErrorPanel(state.message, onRetry)
        is Load.Ok -> content(state.value)
    }
}

@Composable
fun Centered(content: @Composable () -> Unit) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { content() }
}

@Composable
fun ErrorPanel(message: String, onRetry: (() -> Unit)?, extra: (@Composable RowScope.() -> Unit)? = null) {
    Centered {
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.widthIn(max = 560.dp)) {
            Text(message, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
            Row(Modifier.padding(top = 20.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (onRetry != null) PrimaryButton("Try again", onClick = onRetry)
                extra?.invoke(this)
            }
        }
    }
}

@Composable
fun Spinner(size: Dp = 44.dp, color: Color = Pi.accent) {
    val angle by rememberInfiniteTransition(label = "spin").animateFloat(
        0f, 360f, infiniteRepeatable(tween(900, easing = LinearEasing), RepeatMode.Restart), label = "angle",
    )
    Canvas(Modifier.size(size)) {
        val w = size.toPx() * 0.1f
        rotate(angle) {
            drawArc(color, 0f, 270f, false, Offset(w / 2, w / 2), Size(this.size.width - w, this.size.height - w),
                style = Stroke(w, cap = StrokeCap.Round))
        }
    }
}

/** Amber button for the main action (Play, Connect…). */
@Composable
fun PrimaryButton(label: String, modifier: Modifier = Modifier, icon: ImageVector? = null, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier,
        colors = ButtonDefaults.colors(
            containerColor = Pi.accent, contentColor = Pi.onAccent,
            focusedContainerColor = Color(0xFFFFC23A), focusedContentColor = Pi.onAccent,
            pressedContainerColor = Pi.accent, pressedContentColor = Pi.onAccent,
        ),
        contentPadding = PaddingValues(horizontal = 22.dp, vertical = 10.dp),
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(20.dp).padding(end = 2.dp))
        if (icon != null) Box(Modifier.size(8.dp))
        Text(label, style = MaterialTheme.typography.titleSmall, maxLines = 1, softWrap = false)
    }
}

@Composable
fun SecondaryButton(label: String, modifier: Modifier = Modifier, icon: ImageVector? = null, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier,
        colors = ButtonDefaults.colors(
            containerColor = Pi.panel2, contentColor = Pi.text,
            focusedContainerColor = Pi.text, focusedContentColor = Pi.onAccent,
        ),
        contentPadding = PaddingValues(horizontal = 22.dp, vertical = 10.dp),
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(20.dp))
        if (icon != null) Box(Modifier.size(8.dp))
        Text(label, style = MaterialTheme.typography.titleSmall, maxLines = 1, softWrap = false)
    }
}

/** 0:42, 12:05, 1:52:10 */
fun clock(seconds: Double): String {
    val s = seconds.coerceAtLeast(0.0).toLong()
    val h = s / 3600
    val m = s % 3600 / 60
    val sec = s % 60
    return if (h > 0) String.format(Locale.ROOT, "%d:%02d:%02d", h, m, sec) else String.format(Locale.ROOT, "%d:%02d", m, sec)
}

/** 1 h 52 min, 23 min */
fun runtime(seconds: Double?): String? {
    val s = seconds?.takeIf { it > 0 } ?: return null
    val min = Math.round(s / 60).toInt()
    return if (min >= 60) "${min / 60} h ${min % 60} min" else "${maxOf(min, 1)} min"
}
