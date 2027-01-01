package dev.pistream.tv.player

import android.content.Context
import android.media.audiofx.LoudnessEnhancer
import android.net.Uri
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackGroup
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.SeekParameters
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import dev.pistream.tv.Api
import dev.pistream.tv.AudioTrack
import dev.pistream.tv.Detail
import dev.pistream.tv.Media
import dev.pistream.tv.Prefs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.Locale
import kotlin.math.abs

/** A subtitle choice: a file next to the video ("sub0"), or a track inside it. */
data class TextChoice(
    val key: String, val label: String, val lang: String?, val group: TrackGroup, val track: Int,
    val forced: Boolean = false, val commentary: Boolean = false,
)

/**
 * Plays a queue of library items. Direct play when the TV can decode the file; otherwise
 * the server converts it to HLS (remux or transcode), starting at the requested time. In
 * HLS modes a seek starts a new server session, so positions are `offset` (where the
 * session started in the file) plus the player's own position.
 */
@OptIn(UnstableApi::class)
class PlayerController(
    private val context: Context,
    private val api: Api,
    private val prefs: Prefs,
    private val scope: CoroutineScope,
    private val queue: List<Long>,
    private var index: Int,
    private val onFinished: () -> Unit,
) : Player.Listener {

    /** For calls that must finish even as the player closes (saving progress, stopping a session). */
    private val background = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val http = DefaultHttpDataSource.Factory()
        .setConnectTimeoutMs(15_000)
        .setReadTimeoutMs(60_000) // the server holds the first playlist until enough is ready
        .setAllowCrossProtocolRedirects(true)
        .apply { api.authorization?.let { setDefaultRequestProperties(mapOf("Authorization" to it)) } }

    val player: ExoPlayer = ExoPlayer.Builder(context)
        .setMediaSourceFactory(DefaultMediaSourceFactory(http))
        .setRenderersFactory(DefaultRenderersFactory(context).setEnableDecoderFallback(true))
        .setAudioAttributes(AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(), true)
        .build()
        .also {
            it.addListener(this)
            // Subtitles stay off unless chosen.
            it.trackSelectionParameters = it.trackSelectionParameters.buildUpon().setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).build()
        }

    /**
     * Twice the volume (+6 dB), as films mixed down from 5.1 to stereo come out quiet. The
     * effect's limiter keeps loud scenes from distorting. It works on sound the TV decodes:
     * Dolby audio passed through to a soundbar or receiver is out of an app's reach.
     */
    private val boost: LoudnessEnhancer? = runCatching {
        val sessionId = Util.generateAudioSessionIdV21(context)
        player.setAudioSessionId(sessionId)
        LoudnessEnhancer(sessionId).apply {
            setTargetGain(VOLUME_BOOST_MB)
            enabled = true
        }
    }.getOrNull() // some TVs don't offer the effect: play at the normal volume

    var detail by mutableStateOf<Detail?>(null); private set
    var mode by mutableStateOf(Mode.Direct); private set
    var playing by mutableStateOf(false); private set
    var buffering by mutableStateOf(true); private set
    /** Where a pending seek (or the start of a load) is heading; shown instead of the clock. */
    var pendingSeek by mutableStateOf<Double?>(null); private set
    var message by mutableStateOf<String?>(null); private set
    var fatal by mutableStateOf<String?>(null); private set
    var textChoices by mutableStateOf<List<TextChoice>>(emptyList()); private set
    var textSelected by mutableStateOf<String?>(null); private set
    /** The audio track playing: its index among the file's audio tracks (the server's numbering). */
    var audioSelected by mutableIntStateOf(0); private set
    val audioChoices: List<AudioTrack> get() = detail?.audio.orEmpty()
    /** Fast forward (> 0) or rewind (< 0) at this many times normal speed; 0 when not scanning. */
    var scanSpeed by mutableIntStateOf(0); private set
    var upNext by mutableStateOf<Media?>(null); private set
    var upNextIn by mutableIntStateOf(0); private set

    val media: Media? get() = detail?.media
    val hasNext: Boolean get() = index + 1 < queue.size || detail?.next != null
    /** Playing a list (an album): show previous/next track buttons. */
    val isQueue: Boolean get() = queue.size > 1

    private var offset = 0.0
    private var session: String? = null
    private var loadToken = 0
    private var loading = false
    private var ready = false
    private var retried = false
    private var retriedAt = 0.0
    private var textInitFor = -1L
    /** The server converts the audio only because the chosen track can't be played directly. */
    private var remuxForAudio = false
    /** The track was picked (now, or by language last time) rather than being the file's default. */
    private var audioChosen = false
    private var pausedAt = 0L
    private var seekJob: Job? = null
    private var scanJob: Job? = null
    /** While scanning: the position shown, and where the scan started (Back returns there). */
    private var scanAt: Double? = null
    private var scanFrom = 0.0
    private var upNextJob: Job? = null
    private var messageJob: Job? = null
    private var lastSave = 0L

    fun position(): Double = scanAt ?: pendingSeek ?: (offset + player.currentPosition.coerceAtLeast(0) / 1000.0)

    fun duration(): Double {
        media?.duration?.takeIf { it > 0 }?.let { return it }
        val d = player.duration
        return if (mode == Mode.Direct && d != C.TIME_UNSET && d > 0) d / 1000.0 else 0.0
    }

    /** Opens a library item; [start] null resumes where it was left. */
    fun open(id: Long, start: Double?) {
        save()
        cancelUpNext(finish = false)
        scope.launch {
            val token = ++loadToken
            fatal = null
            buffering = true
            val d = try {
                api.detail(id)
            } catch (e: Exception) {
                fatal = e.message
                return@launch
            }
            if (token != loadToken) return@launch
            detail = d
            textChoices = emptyList()
            remuxForAudio = false
            // The language picked last time, else the file's default track: never a commentary
            // track, unless there is nothing else.
            val main = d.audio.filter { !it.commentary }
            val byLang = prefs.audioLang.takeIf { it.isNotEmpty() }?.let { lang -> main.firstOrNull { it.lang == lang } }
            audioChosen = byLang != null
            audioSelected = (byLang ?: main.firstOrNull { it.default } ?: main.firstOrNull() ?: d.audio.firstOrNull())?.index ?: 0
            val from = start ?: d.media.position?.takeIf { !d.media.watched } ?: 0.0
            val m = Playback.choose(context, d.media, prefs.directPlay, d.ffmpeg)
            load(m, from)
        }
    }

    private suspend fun load(m: Mode, startAt: Double) {
        val d = detail ?: return
        val token = ++loadToken
        val id = d.media.id
        stopScan()
        mode = m
        ready = false
        loading = true
        pendingSeek = startAt
        buffering = true
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon().clearOverridesOfType(C.TRACK_TYPE_AUDIO).build()
        if (m == Mode.Direct) {
            endSession()
            offset = 0.0
            player.setMediaItem(item(api.direct(id), null, 0.0), (startAt * 1000).toLong())
        } else {
            // The old session is about to be replaced: stop reading from it first.
            player.stop()
            var s = startAt
            // A copied video can only start on a keyframe: ask where that is, so the clock and
            // subtitles line up with what is shown. ffmpeg needs a small margin past it.
            if (m == Mode.Remux && s > 0 && d.media.videoCodec != null) {
                s = runCatching { api.keyframe(id, s) }.getOrDefault(s)
                if (token != loadToken) return
            }
            val pad = if (m == Mode.Remux && s > 0) 0.25 else 0.0
            val old = session
            session = null
            val r = try {
                api.createHls(id, m.api, s + pad, old, audioSelected)
            } catch (e: Exception) {
                if (token == loadToken) { loading = false; fatal = e.message }
                return
            }
            if (token != loadToken) {
                background.launch { api.stopHls(r.session) }
                return
            }
            session = r.session
            offset = s
            pendingSeek = s
            player.setMediaItem(item(r.playlist, MimeTypes.APPLICATION_M3U8, s), 0L)
        }
        player.prepare()
        player.play()
        loading = false
    }

    private fun item(uri: String, mime: String?, subtitleOffset: Double): MediaItem {
        val d = requireNotNull(detail)
        val m = d.media
        val b = MediaItem.Builder().setUri(uri).setMediaId(m.id.toString())
        if (mime != null) {
            b.setMimeType(mime)
            // The server's playlist grows as it converts (a "live" EVENT playlist): play it at
            // normal speed rather than letting the player chase the live edge.
            b.setLiveConfiguration(MediaItem.LiveConfiguration.Builder().setMinPlaybackSpeed(1f).setMaxPlaybackSpeed(1f).build())
        }
        if (!m.isAudio) {
            b.setSubtitleConfigurations(d.subtitles.map { s ->
                MediaItem.SubtitleConfiguration.Builder(Uri.parse(api.subtitle(m.id, s.index, subtitleOffset)))
                    .setMimeType(MimeTypes.TEXT_VTT)
                    .setLanguage(s.lang.ifEmpty { null })
                    .setLabel(s.label.ifEmpty { "Subtitles ${s.index + 1}" })
                    .setId("sub${s.index}")
                    .build()
            })
        }
        b.setMediaMetadata(MediaMetadata.Builder().setTitle(m.displayTitle).setArtist(m.songArtist ?: m.showTitle).build())
        return b.build()
    }

    private fun endSession() {
        session?.let { sid -> background.launch { api.stopHls(sid) } }
        session = null
    }

    // ---- controls ----

    fun toggle() {
        when {
            scanSpeed != 0 -> endScan()
            player.isPlaying -> player.pause()
            player.playbackState == Player.STATE_ENDED -> seekTo(0.0)
            // The server drops a session nobody has read from for 3 minutes.
            mode != Mode.Direct && pausedAt > 0 && SystemClock.elapsedRealtime() - pausedAt > 150_000 ->
                scope.launch { load(mode, position()) }
            else -> player.play()
        }
    }

    /** −10 / +30 s. Repeated presses add up; in HLS modes the server restarts once they stop. */
    fun skip(delta: Double) = seekTo(position() + delta)

    /** Whether [pos] is in the episode's intro (the "Skip intro" button shows). */
    fun inIntro(pos: Double): Boolean {
        val i = detail?.intro ?: return false
        return scanSpeed == 0 && upNext == null && fatal == null && pos >= i.start && pos < i.end - 1
    }

    /** Jumps to the end of the intro, at once (no waiting for more presses). */
    fun skipIntro() {
        val i = detail?.intro ?: return
        seekTo(i.end, immediate = true)
    }

    fun seekTo(target: Double, immediate: Boolean = false) {
        val d = duration()
        val t = if (d > 0) target.coerceIn(0.0, (d - 2).coerceAtLeast(0.0)) else target.coerceAtLeast(0.0)
        val scanned = stopScan()
        if (mode == Mode.Direct) {
            pendingSeek = null
            player.seekTo((t * 1000).toLong())
            if (scanned) player.play()
            return
        }
        pendingSeek = t
        seekJob?.cancel()
        seekJob = scope.launch {
            // Repeated skips: restart the server once they stop. The end of a scan: at once.
            if (!scanned && !immediate) delay(700)
            load(mode, t)
        }
    }

    /**
     * The remote's fast forward / rewind: the first press scans at ×2, each further press goes
     * faster, the other button turns back at ×2. Play/OK plays from there, Back returns to
     * where the scan started. The video is paused meanwhile: in direct play the picture
     * follows (a keyframe twice a second, which costs the Pi only a few reads); converted
     * streams only move the clock, so the server restarts just once, where the scan stops.
     */
    fun scan(forward: Boolean) {
        if (media == null || fatal != null || duration() <= 0) return
        val dir = if (forward) 1 else -1
        val cur = scanSpeed
        val speed = if (cur * dir > 0) SCAN_SPEEDS.getOrElse(SCAN_SPEEDS.indexOf(abs(cur)) + 1) { abs(cur) } else SCAN_SPEEDS[0]
        if (cur == 0) {
            seekJob?.cancel()
            scanFrom = position()
            scanAt = scanFrom
            pendingSeek = null
            player.pause()
            if (mode == Mode.Direct) player.setSeekParameters(SeekParameters.CLOSEST_SYNC)
        }
        scanSpeed = speed * dir
        if (scanJob?.isActive == true) return
        scanJob = scope.launch {
            var last = SystemClock.elapsedRealtime()
            var lastFrame = 0L
            while (true) {
                delay(100)
                val now = SystemClock.elapsedRealtime()
                val d = duration()
                val end = if (d > 0) (d - 2).coerceAtLeast(0.0) else Double.MAX_VALUE
                val p = ((scanAt ?: return@launch) + scanSpeed * (now - last) / 1000.0).coerceIn(0.0, end)
                last = now
                scanAt = p
                // Reached the start or the end: play from there.
                if (p <= 0.0 || p >= end) { endScan(); return@launch }
                if (mode == Mode.Direct && now - lastFrame >= 500 && player.playbackState != Player.STATE_BUFFERING) {
                    lastFrame = now
                    player.seekTo((p * 1000).toLong())
                }
            }
        }
    }

    /** Stop scanning and play from where it got to. */
    fun endScan() {
        val t = scanAt ?: return
        seekTo(t)
    }

    /** Stop scanning and go back to where it started. */
    fun cancelScan() {
        if (scanAt == null) return
        seekTo(scanFrom)
    }

    /** Leaves scan mode, if it was on (returns true); the caller decides where to go. */
    private fun stopScan(): Boolean {
        if (scanAt == null && scanSpeed == 0) return false
        scanJob?.cancel()
        scanJob = null
        scanAt = null
        scanSpeed = 0
        player.setSeekParameters(SeekParameters.DEFAULT)
        return true
    }

    fun next() {
        if (index + 1 < queue.size) open(queue[++index], 0.0)
        else detail?.next?.let { open(it, null) }
    }

    fun prev() {
        if (position() > 5 || index == 0) seekTo(0.0) else open(queue[--index], 0.0)
    }

    /** Switch mode by hand (from the settings panel), keeping the position. */
    fun switchMode(m: Mode) {
        if (m == mode) return
        remuxForAudio = false
        val p = position()
        scope.launch { load(m, p) }
    }

    fun selectAudio(index: Int) {
        if (index == audioSelected) return
        audioSelected = index
        audioChosen = true
        audioChoices.firstOrNull { it.index == index }?.lang?.takeIf { it.isNotEmpty() }?.let { prefs.audioLang = it }
        when {
            // Direct play: the player switches tracks itself (or hands over to the server).
            mode == Mode.Direct -> applyAudio(player.currentTracks)
            // Converting only for the old track's sake: try direct play again.
            remuxForAudio -> { remuxForAudio = false; val p = position(); scope.launch { load(Mode.Direct, p) } }
            // The server converts the file: restart it with the other track.
            else -> { val p = position(); scope.launch { load(mode, p) } }
        }
    }

    /**
     * Direct play: makes the player use the chosen audio track. If this TV can't decode it,
     * the server converts the audio instead (returns true: the item is being reloaded).
     */
    private fun applyAudio(tracks: Tracks): Boolean {
        val server = audioChoices
        if (server.size < 2) return false
        val groups = tracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
        if (groups.isEmpty()) return false
        // The player lists a file's audio tracks in the file's order, like the server. If it
        // shows a different number of them, they can't be matched up safely.
        val g = groups.getOrNull(audioSelected)?.takeIf { groups.size == server.size }
        if (g != null && g.isTrackSupported(0)) {
            if (!g.isSelected) {
                player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                    .setOverrideForType(TrackSelectionOverride(g.mediaTrackGroup, 0)).build()
            }
            return false
        }
        // Unmatched and nobody asked for a particular track: leave the player's own choice.
        if (g == null && !audioChosen && audioSelected == (server.firstOrNull { it.default } ?: server.first()).index) return false
        if (detail?.ffmpeg != true) return false
        val p = position()
        showMessage("Converting this audio track on the server")
        remuxForAudio = true
        scope.launch { load(Mode.Remux, p) }
        return true
    }

    fun selectText(choice: TextChoice?) {
        textSelected = choice?.key
        prefs.subtitleLang = choice?.lang ?: ""
        applyText()
    }

    private fun applyText() {
        val c = textChoices.find { it.key == textSelected }
        val p = player.trackSelectionParameters.buildUpon()
        if (c == null) p.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).clearOverridesOfType(C.TRACK_TYPE_TEXT)
        else p.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false).setOverrideForType(TrackSelectionOverride(c.group, c.track))
        player.trackSelectionParameters = p.build()
    }

    // ---- progress ----

    fun save() {
        val m = media ?: return
        if (!ready || pendingSeek != null || scanAt != null) return
        val p = position()
        val d = duration().takeIf { it > 0 }
        lastSave = SystemClock.elapsedRealtime()
        background.launch { runCatching { api.saveProgress(m.id, p, d) } }
    }

    /** Called a few times a second by the UI. */
    fun tick() {
        if (player.isPlaying && SystemClock.elapsedRealtime() - lastSave > 10_000) save()
        if (retried && position() > retriedAt + 15) retried = false
    }

    private fun showMessage(text: String) {
        message = text
        messageJob?.cancel()
        messageJob = scope.launch { delay(4000); message = null }
    }

    // ---- end of an item ----

    private fun ended() {
        val m = media ?: return
        val d = duration().takeIf { it > 0 }
        background.launch { runCatching { api.saveProgress(m.id, d ?: 0.0, d, watched = true) } }
        ready = false // nothing more to save for this one
        when {
            index + 1 < queue.size -> open(queue[++index], 0.0)
            detail?.next != null -> startUpNext(requireNotNull(detail?.next))
            else -> onFinished()
        }
    }

    private fun startUpNext(id: Long) {
        upNextJob?.cancel()
        upNextJob = scope.launch {
            val next = runCatching { api.detail(id).media }.getOrNull() ?: run { onFinished(); return@launch }
            upNext = next
            for (s in 10 downTo 1) {
                upNextIn = s
                delay(1000)
            }
            upNext = null
            open(id, null)
        }
    }

    fun playUpNext() {
        val n = upNext ?: return
        cancelUpNext(finish = false)
        open(n.id, null)
    }

    fun cancelUpNext(finish: Boolean = true) {
        val wasShowing = upNext != null
        upNextJob?.cancel()
        upNext = null
        if (finish && wasShowing) onFinished()
    }

    // ---- player events ----

    override fun onIsPlayingChanged(isPlaying: Boolean) {
        playing = isPlaying
        if (!isPlaying) {
            pausedAt = SystemClock.elapsedRealtime()
            if (player.playbackState == Player.STATE_READY) save()
        }
    }

    override fun onPlaybackStateChanged(state: Int) {
        buffering = state == Player.STATE_BUFFERING || (state == Player.STATE_IDLE && loading)
        when (state) {
            Player.STATE_READY -> {
                ready = true
                if (seekJob?.isActive != true) pendingSeek = null
            }
            Player.STATE_ENDED -> if (ready) ended()
        }
    }

    override fun onTracksChanged(tracks: Tracks) {
        val m = media ?: return
        // Direct play of a stream this TV turns out not to decode: let the server convert it
        // (ExoPlayer would otherwise play the picture without sound, or sound without picture).
        if (mode == Mode.Direct && !m.isAudio && detail?.ffmpeg == true) {
            val videoBad = tracks.containsType(C.TRACK_TYPE_VIDEO) && !tracks.isTypeSupported(C.TRACK_TYPE_VIDEO)
            val audioBad = tracks.containsType(C.TRACK_TYPE_AUDIO) && !tracks.isTypeSupported(C.TRACK_TYPE_AUDIO)
            if (videoBad || audioBad) {
                val p = position()
                showMessage(if (videoBad) "This TV can't decode the video: the server is converting it" else "Converting the audio on the server")
                scope.launch { load(if (videoBad) Mode.Transcode else Mode.Remux, p) }
                return
            }
            if (applyAudio(tracks)) return
        }
        val choices = mutableListOf<TextChoice>()
        // The server already serves the text subtitles inside the file (in every playback
        // mode): hide the player's own copies of them. Picture ones (DVD, PGS) stay.
        val serverHasEmbedded = detail?.subtitles?.any { it.embedded } == true
        for (g in tracks.groups) {
            if (g.type != C.TRACK_TYPE_TEXT) continue
            for (i in 0 until g.length) {
                if (!g.isTrackSupported(i)) continue
                val f = g.getTrackFormat(i)
                val sidecar = f.id?.substringAfterLast(':')?.takeIf { it.startsWith("sub") }
                if (sidecar == null && serverHasEmbedded && isTextSubtitle(f)) continue
                val key = sidecar ?: "emb:${f.id ?: choices.size}"
                val lang = f.language?.takeIf { it.isNotBlank() && it != "und" }
                val langName = lang?.let { Locale.forLanguageTag(it).displayLanguage.takeIf { n -> n.isNotBlank() } }
                if (sidecar != null) {
                    // The server's label already says SDH or Forced.
                    val s = detail?.subtitles?.find { "sub${it.index}" == sidecar }
                    val label = f.label?.takeIf { it.isNotBlank() } ?: langName ?: "Track ${choices.size + 1}"
                    choices += TextChoice(key, label, lang, g.mediaTrackGroup, i, forced = s?.forced == true, commentary = s?.commentary == true)
                } else {
                    // In the file: the track's title, else its language. Matroska's "forced" flag
                    // reaches the player (its hearing-impaired one doesn't: name the track "… SDH").
                    val forced = f.selectionFlags and C.SELECTION_FLAG_FORCED != 0
                    val label = f.label?.takeIf { it.isNotBlank() } ?: langName ?: "Track ${choices.size + 1}"
                    val sayForced = forced && !label.contains("forced", ignoreCase = true)
                    val commentary = f.roleFlags and C.ROLE_FLAG_COMMENTARY != 0
                    choices += TextChoice(key, label + if (sayForced) " (Forced, in file)" else " (in file)", lang, g.mediaTrackGroup, i, forced, commentary)
                }
            }
        }
        // Sidecar files first, like the web UI lists them.
        textChoices = choices.sortedBy { if (it.key.startsWith("sub")) 0 else 1 }
        if (textInitFor != m.id) {
            // First tracks for this item: pick subtitles in the language chosen last time.
            textInitFor = m.id
            val lang = prefs.subtitleLang
            // Full subtitles over forced ones (those only cover the foreign lines), and never
            // a commentary track's.
            val inLang = textChoices.filter { it.lang == lang && !it.commentary }
            textSelected = if (lang.isEmpty()) null else (inLang.firstOrNull { !it.forced } ?: inLang.firstOrNull())?.key
        }
        val c = textChoices.find { it.key == textSelected }
        val selectedNow = tracks.groups.any { it.type == C.TRACK_TYPE_TEXT && it.isSelected }
        if ((c == null && selectedNow) || (c != null && !tracks.groups.any { it.mediaTrackGroup == c.group && it.isTrackSelected(c.track) })) {
            applyText()
        }
    }

    override fun onPlayerError(error: PlaybackException) {
        if (loading) return // the session being replaced went away under us
        val m = media ?: return
        val p = position()
        val code = error.errorCode
        val io = code in 2000..2999 || code == PlaybackException.ERROR_CODE_BEHIND_LIVE_WINDOW
        val canConvert = detail?.ffmpeg == true
        when {
            // A dropped connection or an expired server session: try again once, same mode.
            io && !retried -> {
                retried = true
                retriedAt = p
                scope.launch { load(mode, p) }
            }
            mode == Mode.Direct && canConvert -> {
                // Container trouble: repackaging is enough. Decoder trouble: re-encode the video.
                val decoder = code in 4000..4999
                val next = if (!decoder && !m.isAudio && m.videoCodec != null && Playback.videoOk(m.videoCodec, m.width, m.height)) Mode.Remux else Mode.Transcode
                showMessage("Direct play failed: the server is converting this file")
                scope.launch { load(next, p) }
            }
            mode == Mode.Remux -> {
                showMessage("Switching to full transcoding")
                scope.launch { load(Mode.Transcode, p) }
            }
            else -> fatal = when {
                !canConvert -> "This TV can't play this file, and the server has no ffmpeg to convert it. (${error.errorCodeName})"
                else -> "Playback failed: ${error.errorCodeName}"
            }
        }
    }

    fun release() {
        save()
        seekJob?.cancel()
        scanJob?.cancel()
        upNextJob?.cancel()
        endSession()
        player.removeListener(this)
        player.release()
        boost?.release()
    }

    private companion object {
        val SCAN_SPEEDS = intArrayOf(2, 4, 8, 16, 32, 64)
        /** In millibels: +600 mB ≈ 2× the amplitude. */
        const val VOLUME_BOOST_MB = 600
    }
}

/**
 * A text subtitle track (SubRip, SSA/ASS, WebVTT, MP4 text), as opposed to a picture one
 * (DVD, PGS, DVB). Subtitles parsed while the file is read show up as Media3 cues, with
 * the original format in `codecs`.
 */
private fun isTextSubtitle(f: androidx.media3.common.Format): Boolean {
    val mime = if (f.sampleMimeType == MimeTypes.APPLICATION_MEDIA3_CUES) f.codecs else f.sampleMimeType
    return mime in setOf(
        MimeTypes.APPLICATION_SUBRIP, MimeTypes.TEXT_SSA, MimeTypes.TEXT_VTT,
        MimeTypes.APPLICATION_TX3G, MimeTypes.APPLICATION_MP4VTT,
    )
}
