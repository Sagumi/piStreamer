package dev.pistream.tv.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.tv.material3.LocalContentColor
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.darkColorScheme

// Same palette as the web UI.
object Pi {
    val bg = Color(0xFF0F1115)
    val panel = Color(0xFF181B22)
    val panel2 = Color(0xFF20242D)
    val text = Color(0xFFE8E8EA)
    val muted = Color(0xFF9AA0AA)
    val accent = Color(0xFFE5A00D)
    val onAccent = Color(0xFF111111)
}

@Composable
fun PiTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Pi.accent,
            onPrimary = Pi.onAccent,
            background = Pi.bg,
            onBackground = Pi.text,
            surface = Pi.panel,
            onSurface = Pi.text,
            surfaceVariant = Pi.panel2,
            onSurfaceVariant = Pi.muted,
            inverseSurface = Pi.text,
            inverseOnSurface = Pi.onAccent,
            border = Pi.accent,
        ),
    ) {
        // tv-material's Text is black outside a Surface unless a content colour is provided.
        CompositionLocalProvider(LocalContentColor provides Pi.text, content = content)
    }
}
