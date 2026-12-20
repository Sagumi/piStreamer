package dev.pistream.tv.player

import android.content.Context
import android.media.MediaCodecList
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioCapabilities
import dev.pistream.tv.Media

/** How a file reaches the TV. Mirrors the server's playback modes. */
enum class Mode(val api: String, val label: String) {
    /** The file as it is, with seeking by byte ranges. Costs the Pi nothing. */
    Direct("direct", "Direct play"),
    /** Video copied, audio converted to AAC, sent as HLS. Cheap. */
    Remux("remux", "Converting audio"),
    /** Video re-encoded too. Hard work for a Pi. */
    Transcode("transcode", "Transcoding"),
}

/**
 * Picks the cheapest mode this TV can play, from the codecs ffprobe found and the decoders
 * the TV has. Unlike a browser, ExoPlayer reads MKV, AVI, TS… and most TVs decode HEVC and
 * pass Dolby audio to the receiver, so far fewer files need converting than on the web.
 */
object Playback {
    // Containers ExoPlayer can read itself.
    private val VIDEO_CONTAINERS = setOf("mp4", "m4v", "mov", "mkv", "webm", "ts", "avi", "flv", "3gp", "ogv")
    private val AUDIO_CONTAINERS = setOf("mp3", "m4a", "m4b", "aac", "ogg", "oga", "opus", "flac", "wav", "mka")

    // ffprobe codec name → MediaCodec MIME type.
    private val VIDEO_MIME = mapOf(
        "h264" to "video/avc", "hevc" to "video/hevc", "vp9" to "video/x-vnd.on2.vp9",
        "vp8" to "video/x-vnd.on2.vp8", "av1" to "video/av01", "mpeg2video" to "video/mpeg2",
        "mpeg4" to "video/mp4v-es",
    )
    private val AUDIO_MIME = mapOf(
        "aac" to "audio/mp4a-latm", "mp3" to "audio/mpeg", "mp2" to "audio/mpeg-L2", "opus" to "audio/opus",
        "vorbis" to "audio/vorbis", "flac" to "audio/flac", "ac3" to "audio/ac3", "eac3" to "audio/eac3",
        "dts" to "audio/vnd.dts", "truehd" to "audio/true-hd", "alac" to "audio/alac",
    )

    // Dolby/DTS: fine without a decoder if the TV can send them on to an HDMI receiver.
    @OptIn(UnstableApi::class)
    private val PASSTHROUGH = mapOf(
        "ac3" to C.ENCODING_AC3, "eac3" to C.ENCODING_E_AC3, "dts" to C.ENCODING_DTS, "truehd" to C.ENCODING_DOLBY_TRUEHD,
    )

    private val decoders by lazy {
        MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
    }

    fun choose(context: Context, m: Media, allowDirect: Boolean, serverCanConvert: Boolean): Mode {
        if (!serverCanConvert) return Mode.Direct // nothing else to try
        val ext = m.container?.lowercase().orEmpty()
        val audioOnly = m.isAudio || (m.videoCodec == null && ext in AUDIO_CONTAINERS)
        if (audioOnly) {
            return if (allowDirect && ext in AUDIO_CONTAINERS && audioOk(context, m.audioCodec)) Mode.Direct else Mode.Transcode
        }
        // Not probed yet: try it as it is; a failure falls back to the server.
        val vc = m.videoCodec ?: return if (allowDirect && ext in VIDEO_CONTAINERS) Mode.Direct else Mode.Remux
        val video = videoOk(vc, m.width, m.height)
        val audio = m.audioCodec == null || audioOk(context, m.audioCodec)
        return when {
            allowDirect && video && audio && ext in VIDEO_CONTAINERS -> Mode.Direct
            video -> Mode.Remux
            else -> Mode.Transcode
        }
    }

    fun videoOk(codec: String, width: Int?, height: Int?): Boolean {
        val mime = VIDEO_MIME[codec] ?: return false
        return decoders.any { info ->
            info.supportedTypes.any { it.equals(mime, ignoreCase = true) } && runCatching {
                val caps = info.getCapabilitiesForType(mime).videoCapabilities
                caps == null || width == null || height == null || caps.isSizeSupported(width, height) ||
                    caps.isSizeSupported(height, width)
            }.getOrDefault(true)
        }
    }

    @OptIn(UnstableApi::class)
    fun audioOk(context: Context, codec: String?): Boolean {
        if (codec == null || codec.startsWith("pcm_")) return true
        val mime = AUDIO_MIME[codec] ?: return false
        if (decoders.any { info -> info.supportedTypes.any { it.equals(mime, ignoreCase = true) } }) return true
        val encoding = PASSTHROUGH[codec] ?: return false
        return runCatching {
            AudioCapabilities.getCapabilities(context, AudioAttributes.DEFAULT, null).supportsEncoding(encoding)
        }.getOrDefault(false)
    }
}
