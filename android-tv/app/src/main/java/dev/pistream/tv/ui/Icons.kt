package dev.pistream.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.tv.material3.Icon
import androidx.tv.material3.LocalContentColor
import androidx.tv.material3.Text

/**
 * The web UI's icon set (24-unit grid, 1.9 round strokes), so both clients look alike.
 * Each path is "d" and whether it is filled rather than stroked.
 */
private fun icon(name: String, vararg paths: Pair<String, Boolean>, flip: Boolean = false): ImageVector {
    val b = ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
    if (flip) b.addGroup(scaleX = -1f, pivotX = 12f)
    for ((d, filled) in paths) {
        b.addPath(
            pathData = PathParser().parsePathString(d).toNodes(),
            fill = if (filled) SolidColor(Color.White) else null,
            stroke = SolidColor(Color.White),
            strokeLineWidth = 1.9f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        )
    }
    if (flip) b.clearGroup()
    return b.build()
}

private const val ROUND_ARROW = "M12 4.5a8 8 0 1 1-7.2 4.5"
private const val ARROW_HEAD = "M12.6 1.8 9.4 4.5l3.2 2.7"

object PiIcons {
    val play = icon("play", "M7.5 5.2v13.6a.8.8 0 0 0 1.2.7l11-6.8a.8.8 0 0 0 0-1.4l-11-6.8a.8.8 0 0 0-1.2.7z" to true)
    val pause = icon(
        "pause",
        "M7 5h1.6a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z" to true,
        "M15.4 5H17a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1h-1.6a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z" to true,
    )
    val next = icon("next", "M5.5 6.4v11.2a.7.7 0 0 0 1.1.6l8.4-5.6a.7.7 0 0 0 0-1.2L6.6 5.8a.7.7 0 0 0-1.1.6z" to true, "M18.5 5.5v13" to false)
    val prev = icon("prev", "M18.5 6.4v11.2a.7.7 0 0 1-1.1.6L9 12.6a.7.7 0 0 1 0-1.2l8.4-5.6a.7.7 0 0 1 1.1.6z" to true, "M5.5 5.5v13" to false)
    val back = icon("back", ROUND_ARROW to false, ARROW_HEAD to false)
    val forward = icon("forward", ROUND_ARROW to false, ARROW_HEAD to false, flip = true)
    val settings = icon(
        "settings",
        "M4 6.5h3.5M11.5 6.5H20M4 12h9M17 12h3M4 17.5h1.5M9.5 17.5H20" to false,
        "M11.5 6.5a2 2 0 1 1-4 0a2 2 0 1 1 4 0z" to false,
        "M17 12a2 2 0 1 1-4 0a2 2 0 1 1 4 0z" to false,
        "M9.5 17.5a2 2 0 1 1-4 0a2 2 0 1 1 4 0z" to false,
    )
    val search = icon("search", "M10.5 4a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13z" to false, "M15.4 15.4 20 20" to false)
    val rescan = icon(
        "rescan",
        "M19.5 10.5A7.7 7.7 0 0 0 5.6 7.6L4.5 9" to false, "M4.5 4.8V9h4.2" to false,
        "M4.5 13.5a7.7 7.7 0 0 0 13.9 2.9l1.1-1.4" to false, "M19.5 19.2V15h-4.2" to false,
    )
    val check = icon("check", "M5 12.5l4.5 4.5L19 7.5" to false)
    val chevronDown = icon("chevronDown", "M6.5 9.5l5.5 5.5 5.5-5.5" to false)
    private const val STAR = "M12 3.6l2.55 5.2 5.7.83-4.12 4.02.97 5.68L12 16.65l-5.1 2.68.97-5.68L3.75 9.63l5.7-.83z"
    val star = icon("star", STAR to false)
    val starFilled = icon("starFilled", STAR to true)
}

/** The round "back 10 s" / "forward 30 s" arrow with the number inside. */
@Composable
fun SkipIcon(seconds: Int, forward: Boolean, size: Dp = 30.dp) {
    Box(Modifier.size(size), contentAlignment = Alignment.Center) {
        Icon(if (forward) PiIcons.forward else PiIcons.back, contentDescription = null, modifier = Modifier.size(size))
        Text(
            seconds.toString(),
            color = LocalContentColor.current,
            fontSize = (size.value * 0.3f).sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.offset(y = size * 0.09f),
        )
    }
}

/** The PiStream mark: amber rounded square with the play triangle. */
@Composable
fun Logo(size: Dp = 30.dp) {
    Box(
        Modifier.size(size).background(Pi.accent, RoundedCornerShape(size / 4)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(PiIcons.play, contentDescription = null, tint = Pi.onAccent, modifier = Modifier.size(size * 0.62f).offset(x = size * 0.03f))
    }
}
