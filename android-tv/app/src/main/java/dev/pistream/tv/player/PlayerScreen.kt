package dev.pistream.tv.player

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.annotation.OptIn
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableDoubleStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.util.UnstableApi
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import androidx.media3.ui.SubtitleView
import androidx.tv.material3.Button
import androidx.tv.material3.ButtonDefaults
import androidx.tv.material3.Icon
import androidx.tv.material3.IconButton
import androidx.tv.material3.IconButtonDefaults
import androidx.tv.material3.ListItem
import androidx.tv.material3.ListItemDefaults
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import dev.pistream.tv.Api
import dev.pistream.tv.Media
import dev.pistream.tv.ui.Artwork
import dev.pistream.tv.ui.Pi
import dev.pistream.tv.ui.PiIcons
import dev.pistream.tv.ui.PrimaryButton
import dev.pistream.tv.ui.SecondaryButton
import dev.pistream.tv.ui.SkipIcon
import dev.pistream.tv.ui.Spinner
import dev.pistream.tv.ui.clock
import kotlinx.coroutines.delay

private const val BACK = 10.0
private const val FORWARD = 30.0

/**
 * The remote, with the controls hidden: ← / → skip back 10 s / forward 30 s (and show the
 * seek bar, where ← / → keep skipping), OK pauses/plays, ↑ / ↓ show the controls.
 * Back hides the controls, then leaves. Media keys work all the time: fast forward / rewind
 * scan at ×2, ×4 … ×64 (each press faster), and Play/OK plays from there.
 */
@OptIn(UnstableApi::class)
@Composable
fun PlayerScreen(c: PlayerController, api: Api, onExit: () -> Unit) {
    var controls by remember { mutableStateOf(true) }
    var panel by remember { mutableStateOf(false) }
    var lastInput by remember { mutableLongStateOf(0L) }
    var pos by remember { mutableDoubleStateOf(0.0) }
    var dur by remember { mutableDoubleStateOf(0.0) }
    val root = remember { FocusRequester() }
    val playBtn = remember { FocusRequester() }
    val seekBar = remember { FocusRequester() }
    val settingsBtn = remember { FocusRequester() }
    var focusTarget by remember { mutableStateOf(playBtn) }
    var focusNonce by remember { mutableIntStateOf(0) }
    var swallowUp by remember { mutableStateOf<Key?>(null) }

    fun show(target: FocusRequester) {
        focusTarget = target
        focusNonce++
        controls = true
        lastInput = SystemClock.uptimeMillis()
    }

    LaunchedEffect(Unit) {
        while (true) {
            pos = c.position()
            dur = c.duration()
            c.tick()
            delay(250)
        }
    }
    // Hide the controls after 5 s without a key press while playing.
    LaunchedEffect(controls, lastInput, c.playing, panel) {
        if (controls && c.playing && !panel) {
            delay(5000)
            controls = false
        }
    }
    LaunchedEffect(controls, panel, focusNonce) {
        withFrameNanos { }
        if (!panel) runCatching { (if (controls) focusTarget else root).requestFocus() }
    }

    BackHandler {
        when {
            panel -> { panel = false; show(settingsBtn) }
            c.scanSpeed != 0 -> { c.cancelScan(); show(playBtn) }
            c.upNext != null -> c.cancelUpNext()
            controls && c.fatal == null -> controls = false
            else -> onExit()
        }
    }

    Box(
        Modifier
            .fillMaxSize()
            .background(Color.Black)
            .onPreviewKeyEvent { ev ->
                val k = ev.key
                if (ev.type == KeyEventType.KeyUp) {
                    if (swallowUp == k) { swallowUp = null; return@onPreviewKeyEvent true }
                    return@onPreviewKeyEvent false
                }
                if (ev.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                lastInput = SystemClock.uptimeMillis()
                when (k) {
                    Key.MediaPlayPause -> { c.toggle(); return@onPreviewKeyEvent true }
                    Key.MediaPlay -> { if (!c.playing || c.scanSpeed != 0) c.toggle(); return@onPreviewKeyEvent true }
                    Key.MediaPause -> { if (c.playing || c.scanSpeed != 0) c.toggle(); return@onPreviewKeyEvent true }
                    Key.MediaFastForward -> { c.scan(forward = true); show(seekBar); return@onPreviewKeyEvent true }
                    Key.MediaRewind -> { c.scan(forward = false); show(seekBar); return@onPreviewKeyEvent true }
                    Key.MediaNext -> { if (c.hasNext) c.next(); return@onPreviewKeyEvent true }
                    Key.MediaPrevious -> { c.prev(); return@onPreviewKeyEvent true }
                }
                // Scanning: OK plays from here, Back returns to where the scan started, wherever
                // the focus is (left to the focus system, the first Back would only clear it).
                if (c.scanSpeed != 0 && !panel) {
                    when (k) {
                        Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> c.endScan()
                        Key.Back -> c.cancelScan()
                        else -> null
                    }?.let { show(playBtn); swallowUp = k; return@onPreviewKeyEvent true }
                }
                if (controls || panel || c.fatal != null || c.upNext != null) return@onPreviewKeyEvent false
                // During the intro, with the controls hidden, OK presses "Skip intro".
                if (c.inIntro(pos) && (k == Key.DirectionCenter || k == Key.Enter || k == Key.NumPadEnter)) {
                    c.skipIntro()
                    swallowUp = k
                    return@onPreviewKeyEvent true
                }
                val handled = when (k) {
                    Key.DirectionLeft -> { c.skip(-BACK); show(seekBar); true }
                    Key.DirectionRight -> { c.skip(FORWARD); show(seekBar); true }
                    Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> { c.toggle(); show(playBtn); true }
                    Key.DirectionUp, Key.DirectionDown -> { show(playBtn); true }
                    else -> false
                }
                if (handled) swallowUp = k
                handled
            }
            .focusRequester(root)
            .focusable(),
    ) {
        AndroidView(
            factory = { ctx ->
                PlayerView(ctx).apply {
                    useController = false
                    player = c.player
                    resizeMode = AspectRatioFrameLayout.RESIZE_MODE_FIT
                    setShutterBackgroundColor(android.graphics.Color.BLACK)
                    // Keep the last picture while a seek starts a new server session.
                    setKeepContentOnPlayerReset(true)
                    subtitleView?.setFractionalTextSize(SubtitleView.DEFAULT_TEXT_SIZE_FRACTION * 1.1f)
                    isFocusable = false
                }
            },
            onRelease = { it.player = null },
            modifier = Modifier.fillMaxSize(),
        )

        val m = c.media
        if (m?.isAudio == true) AudioArt(m, api)

        if (c.buffering && c.scanSpeed == 0 && c.fatal == null && c.upNext == null) {
            Box(Modifier.align(Alignment.Center)) { Spinner(56.dp, Color.White) }
        }

        AnimatedVisibility(controls && c.fatal == null && m != null, enter = fadeIn(), exit = fadeOut()) {
            if (m != null) {
                Controls(c, m, pos, dur, playBtn, seekBar, settingsBtn, onPanel = { panel = true })
            }
        }

        // Controls hidden: a "Skip intro" that OK presses (the controls have their own button).
        AnimatedVisibility(
            !controls && !panel && c.inIntro(pos),
            modifier = Modifier.align(Alignment.BottomEnd),
            enter = fadeIn(),
            exit = fadeOut(),
        ) {
            Row(
                Modifier.padding(end = 48.dp, bottom = 48.dp).background(Color.White, RoundedCornerShape(10.dp))
                    .padding(horizontal = 22.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(PiIcons.next, null, Modifier.size(22.dp), tint = Color.Black)
                Spacer(Modifier.width(10.dp))
                Text("Skip intro", color = Color.Black, style = MaterialTheme.typography.titleMedium)
            }
        }

        c.message?.let {
            Text(
                it,
                modifier = Modifier.align(Alignment.TopCenter).padding(top = 28.dp)
                    .background(Pi.panel.copy(alpha = 0.92f), RoundedCornerShape(8.dp)).padding(horizontal = 18.dp, vertical = 10.dp),
            )
        }

        c.upNext?.let { UpNext(c, it) }
        c.fatal?.let { Fatal(it, onExit) }
        if (panel) PlaybackPanel(c)
    }
}

@Composable
private fun AudioArt(m: Media, api: Api) {
    Box(Modifier.fillMaxSize().background(Pi.bg), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.offset(y = (-40).dp)) {
            Box(
                Modifier.size(300.dp).clip(RoundedCornerShape(14.dp)).background(Pi.panel),
                contentAlignment = Alignment.Center,
            ) {
                Text("🎵", fontSize = 64.sp)
                Artwork(api.thumb(m.id, poster = true), 1f)
            }
            Spacer(Modifier.height(20.dp))
            Text(m.title, style = MaterialTheme.typography.headlineSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(listOfNotNull(m.songArtist, m.album).joinToString(" · "), color = Pi.muted)
        }
    }
}

@Composable
private fun Controls(
    c: PlayerController,
    m: Media,
    pos: Double,
    dur: Double,
    playBtn: FocusRequester,
    seekBar: FocusRequester,
    settingsBtn: FocusRequester,
    onPanel: () -> Unit,
) {
    Box(Modifier.fillMaxSize()) {
        Column(
            Modifier.align(Alignment.TopStart).fillMaxWidth()
                .background(Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.75f), Color.Transparent)))
                .padding(start = 48.dp, end = 48.dp, top = 32.dp, bottom = 56.dp),
        ) {
            if (m.kind == "episode") {
                Text(listOfNotNull(m.showTitle, m.epCode.ifEmpty { null }).joinToString(" · "), color = Pi.muted)
            }
            Text(if (m.isAudio) m.title else m.displayTitle, style = MaterialTheme.typography.headlineSmall, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
            Text(c.mode.label, color = Pi.muted, style = MaterialTheme.typography.bodySmall)
        }
        Column(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth()
                .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.85f))))
                .padding(start = 48.dp, end = 48.dp, top = 64.dp, bottom = 28.dp),
        ) {
            if (c.scanSpeed != 0) {
                val back = c.scanSpeed < 0
                Text(
                    "${if (back) "◀◀" else "▶▶"}  ×${kotlin.math.abs(c.scanSpeed)}",
                    modifier = Modifier.align(Alignment.CenterHorizontally).padding(bottom = 10.dp)
                        .background(Pi.panel.copy(alpha = 0.92f), RoundedCornerShape(8.dp)).padding(horizontal = 16.dp, vertical = 6.dp),
                    color = Pi.accent, style = MaterialTheme.typography.titleMedium,
                )
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(clock(pos), modifier = Modifier.width(84.dp), color = if (c.pendingSeek != null || c.scanSpeed != 0) Pi.accent else Pi.text)
                SeekBar(pos, dur, seekBar, onSkip = { c.skip(it) }, modifier = Modifier.weight(1f))
                Text(if (dur > 0) clock(dur) else "--:--", modifier = Modifier.width(84.dp).padding(start = 16.dp))
            }
            Spacer(Modifier.height(12.dp))
            Box(Modifier.fillMaxWidth()) {
                Row(Modifier.align(Alignment.Center), horizontalArrangement = Arrangement.spacedBy(18.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (c.isQueue) CtlButton({ c.prev() }) { Icon(PiIcons.prev, "Previous", Modifier.size(26.dp)) }
                    CtlButton({ c.skip(-BACK) }) { SkipIcon(BACK.toInt(), forward = false, size = 30.dp) }
                    CtlButton({ c.toggle() }, Modifier.focusRequester(playBtn), size = 68.dp) {
                        Icon(if (c.playing) PiIcons.pause else PiIcons.play, if (c.playing) "Pause" else "Play", Modifier.size(34.dp))
                    }
                    CtlButton({ c.skip(FORWARD) }) { SkipIcon(FORWARD.toInt(), forward = true, size = 30.dp) }
                    if (c.hasNext) CtlButton({ c.next() }) { Icon(PiIcons.next, "Next", Modifier.size(26.dp)) }
                }
                if (c.inIntro(pos)) {
                    Button(
                        onClick = { c.skipIntro() },
                        modifier = Modifier.align(Alignment.CenterStart),
                        colors = ButtonDefaults.colors(
                            containerColor = Color.White.copy(alpha = 0.10f), contentColor = Color.White,
                            focusedContainerColor = Color.White, focusedContentColor = Color.Black,
                        ),
                    ) {
                        Icon(PiIcons.next, null, Modifier.size(20.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Skip intro")
                    }
                }
                CtlButton(onPanel, Modifier.align(Alignment.CenterEnd).focusRequester(settingsBtn)) {
                    Icon(PiIcons.settings, "Audio, subtitles and playback", Modifier.size(26.dp))
                }
            }
        }
    }
}

@Composable
private fun CtlButton(onClick: () -> Unit, modifier: Modifier = Modifier, size: Dp = 54.dp, content: @Composable () -> Unit) {
    IconButton(
        onClick = onClick,
        modifier = modifier.size(size),
        colors = IconButtonDefaults.colors(
            containerColor = Color.White.copy(alpha = 0.10f), contentColor = Color.White,
            focusedContainerColor = Color.White, focusedContentColor = Color.Black,
        ),
        scale = IconButtonDefaults.scale(focusedScale = 1.1f),
    ) { content() }
}

/** The progress bar. Focused, ← / → skip back 10 s / forward 30 s. */
@Composable
private fun SeekBar(pos: Double, dur: Double, fr: FocusRequester, onSkip: (Double) -> Unit, modifier: Modifier) {
    var focused by remember { mutableStateOf(false) }
    val frac = if (dur > 0) (pos / dur).toFloat().coerceIn(0f, 1f) else 0f
    Box(
        modifier
            .height(30.dp)
            .focusRequester(fr)
            .onFocusChanged { focused = it.isFocused }
            .onKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown) return@onKeyEvent false
                when (e.key) {
                    Key.DirectionLeft -> { onSkip(-BACK); true }
                    Key.DirectionRight -> { onSkip(FORWARD); true }
                    else -> false
                }
            }
            .focusable(),
        contentAlignment = Alignment.CenterStart,
    ) {
        val h = if (focused) 8.dp else 5.dp
        Box(Modifier.fillMaxWidth().height(h).clip(CircleShape).background(Color.White.copy(alpha = 0.25f)))
        Box(Modifier.fillMaxWidth(frac).height(h).clip(CircleShape).background(Pi.accent))
        if (focused) {
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                Box(Modifier.offset(x = maxWidth * frac - 9.dp).size(18.dp).background(Color.White, CircleShape))
            }
        }
    }
}

/** Audio track, subtitles and playback mode. */
@Composable
private fun PlaybackPanel(c: PlayerController) {
    val first = remember { FocusRequester() }
    Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.35f))) {
        LazyColumn(
            Modifier.align(Alignment.CenterEnd).fillMaxHeight().width(400.dp).background(Pi.panel),
            contentPadding = PaddingValues(24.dp),
        ) {
            val audio = c.audioChoices
            if (audio.size > 1) {
                item { PanelHeading("Audio") }
                items(audio, key = { "audio${it.index}" }) { t ->
                    Option(t.label, c.audioSelected == t.index, if (t.index == audio.first().index) Modifier.focusRequester(first) else Modifier) {
                        c.selectAudio(t.index)
                    }
                }
                item { Spacer(Modifier.height(18.dp)) }
            }
            item { PanelHeading("Subtitles") }
            item { Option("Off", c.textSelected == null, if (audio.size > 1) Modifier else Modifier.focusRequester(first)) { c.selectText(null) } }
            items(c.textChoices, key = { it.key }) { t -> Option(t.label, c.textSelected == t.key) { c.selectText(t) } }
            if (c.textChoices.isEmpty()) {
                item { Text("No subtitles for this one.", color = Pi.muted, modifier = Modifier.padding(12.dp)) }
            }
            if (c.detail?.ffmpeg == true) {
                item { Spacer(Modifier.height(18.dp)); PanelHeading("Playback") }
                val modes = if (c.media?.isAudio == true) listOf(Mode.Direct, Mode.Transcode) else Mode.entries
                items(modes, key = { it.name }) { mode ->
                    Option(
                        when (mode) {
                            Mode.Direct -> "Direct play"
                            Mode.Remux -> "Convert audio only"
                            Mode.Transcode -> "Transcode everything"
                        },
                        c.mode == mode,
                    ) { c.switchMode(mode) }
                }
                item {
                    Text(
                        "Direct play costs the Pi nothing. Converting helps when a file plays without sound or picture.",
                        color = Pi.muted, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(12.dp),
                    )
                }
            }
        }
    }
    LaunchedEffect(Unit) {
        withFrameNanos { }
        runCatching { first.requestFocus() }
    }
}

@Composable
private fun PanelHeading(text: String) {
    Text(text, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(start = 12.dp, bottom = 8.dp))
}

@Composable
private fun Option(label: String, selected: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    ListItem(
        selected = selected,
        onClick = onClick,
        modifier = modifier,
        colors = ListItemDefaults.colors(
            selectedContainerColor = Pi.panel2, selectedContentColor = Pi.text,
            focusedContainerColor = Pi.text, focusedContentColor = Pi.onAccent,
        ),
        trailingContent = { if (selected) Icon(PiIcons.check, null, Modifier.size(20.dp)) },
        headlineContent = { Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
    )
}

@Composable
private fun UpNext(c: PlayerController, next: Media) {
    val play = remember { FocusRequester() }
    Box(Modifier.fillMaxSize()) {
        Column(
            Modifier.align(Alignment.BottomEnd).padding(48.dp).widthIn(max = 460.dp)
                .background(Pi.panel.copy(alpha = 0.95f), RoundedCornerShape(12.dp)).padding(22.dp),
        ) {
            Text("Up next in ${c.upNextIn} s", color = Pi.muted)
            Text(next.title, style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(listOfNotNull(next.showTitle, next.epCode.ifEmpty { null }).joinToString(" · "), color = Pi.muted)
            Spacer(Modifier.height(16.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                PrimaryButton("Play now", Modifier.focusRequester(play), icon = PiIcons.play) { c.playUpNext() }
                SecondaryButton("Stop") { c.cancelUpNext() }
            }
        }
    }
    LaunchedEffect(next.id) {
        withFrameNanos { }
        runCatching { play.requestFocus() }
    }
}

@Composable
private fun Fatal(message: String, onExit: () -> Unit) {
    val back = remember { FocusRequester() }
    Box(Modifier.fillMaxSize().background(Pi.bg.copy(alpha = 0.92f)), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.widthIn(max = 640.dp).padding(24.dp)) {
            Text("Can't play this", style = MaterialTheme.typography.headlineSmall)
            Spacer(Modifier.height(10.dp))
            Text(message, color = Pi.muted)
            Spacer(Modifier.height(22.dp))
            SecondaryButton("Back", Modifier.focusRequester(back)) { onExit() }
        }
    }
    LaunchedEffect(Unit) {
        withFrameNanos { }
        runCatching { back.requestFocus() }
    }
}
