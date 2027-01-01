package dev.pistream.tv

import android.util.Base64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.Locale

/** One file in the library, as `/api/media` and `/api/home` return it. */
data class Media(
    val id: Long,
    val library: String,
    val kind: String, // movie | episode | video | track
    val title: String,
    val show: String?,
    val season: Int?,
    val episode: Int?,
    /** The last episode, for a file holding several ("S01E01-E02"). */
    val episodeEnd: Int? = null,
    /** For a song: the album's artist (what albums are grouped by). */
    val artist: String?,
    /** A song's own artist, when its tags give one (may differ from the album's). */
    val trackArtist: String? = null,
    /** For a song on an album in several parts: which one, and what it's called ("Disc 2"). */
    val disc: Int? = null,
    val discName: String? = null,
    val album: String?,
    val track: Int?,
    val year: Int?,
    val container: String?,
    val duration: Double?,
    val videoCodec: String?,
    val audioCodec: String?,
    val width: Int?,
    val height: Int?,
    val position: Double?,
    val watched: Boolean,
    val tmdbTitle: String?,
    val tmdbYear: Int?,
    /** When the server first saw the file (Unix seconds). */
    val addedAt: Long? = null,
    /** TMDB genres (an episode has its show's). */
    val genres: List<String> = emptyList(),
    /** A favorite: this movie, or for an episode, its show. */
    val favorite: Boolean = false,
    /** Search results only: what matched ("title", "show", "artist", "album"). */
    val matches: List<String> = emptyList(),
) {
    /** Movies use the matched TMDB title (the file name may be "movie.mp4"). */
    val displayTitle: String get() = if (kind == "movie" && tmdbTitle != null) tmdbTitle else title
    /** Episodes: the show's TMDB name once matched, else the folder name. */
    val showTitle: String? get() = if (show != null) tmdbTitle ?: show else null
    val displayYear: Int? get() = if (kind == "movie") tmdbYear ?: year else year
    val isAudio: Boolean get() = kind == "track"
    /** Who sings this song: its own artist, else the album's. */
    val songArtist: String? get() = trackArtist ?: artist
    val isEpisodeLike: Boolean get() = kind == "episode" || (kind == "video" && show != null)

    val epCode: String
        get() = if (season != null && episode != null) String.format(Locale.ROOT, "S%02dE%02d", season, episode) +
            (episodeEnd?.let { String.format(Locale.ROOT, "–E%02d", it) } ?: "")
        else if (episode != null) "E$episode" else ""

    /** The line under a card's title. */
    val subtitle: String
        get() = when (kind) {
            "episode" -> listOfNotNull(showTitle, epCode.ifEmpty { null }).joinToString(" · ")
            "track" -> songArtist ?: ""
            else -> displayYear?.toString() ?: ""
        }

    val progress: Float
        get() {
            val p = position ?: return 0f
            val d = duration ?: return 0f
            return if (d > 0) (p / d).toFloat().coerceIn(0f, 1f) else 0f
        }

    val resolution: String?
        get() {
            val w = width ?: return null
            val h = height ?: return null
            return when {
                w >= 3200 || h >= 2000 -> "4K"
                w >= 1800 || h >= 1000 -> "1080p"
                w >= 1200 || h >= 700 -> "720p"
                else -> "${h}p"
            }
        }
}

data class Library(val name: String, val kind: String, val count: Int, val online: Boolean)
/** [favorites]: movies, and for each favorite show one of its episodes standing for it. */
data class Home(val continueWatching: List<Media>, val recent: List<Media>, val favorites: List<Media> = emptyList())
/** A subtitle file next to a video. [sdh]: also describes sounds; [forced]: only the foreign lines or signs. */
/** [embedded]: a text subtitle stream inside the video file, served by PiStream like a sidecar file. */
data class Subtitle(
    val index: Int, val label: String, val lang: String, val sdh: Boolean = false, val forced: Boolean = false,
    val embedded: Boolean = false, val commentary: Boolean = false,
)
/** An audio track of a video file; [index] is its position among the file's audio tracks. */
data class AudioTrack(val index: Int, val label: String, val lang: String, val default: Boolean, val commentary: Boolean = false)
data class Meta(
    val title: String?, val overview: String?, val year: Int?, val rating: Double?, val hasBackdrop: Boolean,
    /** The TMDB page. */
    val url: String?,
    val directors: List<Person> = emptyList(),
    /** A show's creators (shows have no single director). */
    val creators: List<Person> = emptyList(),
    /** Top-billed cast, in billing order. */
    val cast: List<Role> = emptyList(),
)
/** `photo`: a full URL on the server, or null. */
data class Person(val name: String, val photo: String?)
data class Role(val name: String, val character: String?, val photo: String?)
data class Detail(
    val media: Media, val subtitles: List<Subtitle>, val audio: List<AudioTrack>, val next: Long?, val meta: Meta?, val ffmpeg: Boolean,
    /** Where an episode's intro is (seconds), when the server found it. */
    val intro: Intro? = null,
)
data class Intro(val start: Double, val end: Double)
data class Status(val version: String, val items: Int, val scanning: Boolean, val ffmpeg: Boolean, val tmdb: Boolean)
data class HlsSession(val session: String, val playlist: String, val start: Double)

class ApiException(message: String, val code: Int = 0) : Exception(message)

/** Talks to a PiStream server. All calls run on the IO dispatcher. */
class Api(base: String, user: String?, password: String?) {
    val base: String = base.trimEnd('/')

    /** Basic auth header value, if the server needs a login. */
    val authorization: String? =
        if (user.isNullOrBlank()) null
        else "Basic " + Base64.encodeToString("$user:${password.orEmpty()}".toByteArray(), Base64.NO_WRAP)

    fun url(path: String) = if (path.startsWith("http")) path else base + path

    fun thumb(id: Long, wide: Boolean = false, poster: Boolean = false) =
        url("/api/media/$id/thumb" + when {
            wide -> "?wide=true"
            poster -> "?poster=true"
            else -> ""
        })

    fun backdrop(id: Long) = url("/api/media/$id/backdrop")

    private fun people(o: JSONObject, k: String) =
        o.optJSONArray(k)?.objects()?.map { Person(it.optString("name"), it.stringOrNull("photo")?.let(::url)) }.orEmpty()

    fun direct(id: Long) = url("/api/media/$id/direct")
    fun subtitle(id: Long, index: Int, offset: Double) =
        url("/api/media/$id/subtitles/$index" + if (offset > 0) "?offset=${"%.3f".format(Locale.ROOT, offset)}" else "")

    suspend fun status(): Status = JSONObject(get("/api/status")).run {
        Status(optString("version"), optInt("items"), optBoolean("scanning"), optBoolean("ffmpeg"), optBoolean("tmdb"))
    }

    suspend fun libraries(): List<Library> = JSONArray(get("/api/libraries")).objects().map {
        Library(it.getString("name"), it.getString("kind"), it.optInt("count"), it.optBoolean("online", true))
    }

    suspend fun home(): Home = JSONObject(get("/api/home")).run {
        Home(
            getJSONArray("continue").objects().map(::media),
            getJSONArray("recent").objects().map(::media),
            optJSONArray("favorites")?.objects()?.map(::media).orEmpty(),
        )
    }

    suspend fun library(name: String): List<Media> =
        JSONArray(get("/api/media?library=${enc(name)}")).objects().map(::media)

    suspend fun search(q: String): List<Media> =
        JSONArray(get("/api/media?q=${enc(q)}")).objects().map(::media)

    suspend fun detail(id: Long): Detail = JSONObject(get("/api/media/$id")).run {
        Detail(
            media = media(getJSONObject("media")),
            subtitles = optJSONArray("subtitles")?.objects()?.map {
                Subtitle(it.getInt("index"), it.optString("label"), it.optString("lang"), it.optBoolean("sdh"), it.optBoolean("forced"), it.optBoolean("embedded"), it.optBoolean("commentary"))
            }.orEmpty(),
            audio = optJSONArray("audio")?.objects()?.map {
                AudioTrack(it.getInt("index"), it.optString("label"), it.optString("lang"), it.optBoolean("default"), it.optBoolean("commentary"))
            }.orEmpty(),
            next = longOrNull("next"),
            meta = optJSONObject("meta")?.let {
                Meta(it.stringOrNull("title"), it.stringOrNull("overview"), it.intOrNull("year"),
                    it.doubleOrNull("rating"), it.optBoolean("has_backdrop"), it.stringOrNull("url"),
                    directors = people(it, "directors"), creators = people(it, "creators"),
                    cast = it.optJSONArray("cast")?.objects()?.map { c ->
                        Role(c.optString("name"), c.stringOrNull("character")?.ifBlank { null }, c.stringOrNull("photo")?.let(::url))
                    }.orEmpty())
            },
            ffmpeg = optBoolean("ffmpeg", true),
            intro = optJSONObject("intro")?.let { Intro(it.optDouble("start"), it.optDouble("end")) }
                ?.takeIf { !it.start.isNaN() && !it.end.isNaN() && it.end > it.start },
        )
    }

    /** The keyframe at or before [t]: where a copied (remuxed) video can actually start. */
    suspend fun keyframe(id: Long, t: Double): Double =
        JSONObject(get("/api/media/$id/keyframe?t=${"%.3f".format(Locale.ROOT, t)}")).optDouble("start", t)

    suspend fun createHls(id: Long, mode: String, start: Double, replace: String?, audio: Int = 0): HlsSession {
        val q = "mode=$mode&start=${"%.3f".format(Locale.ROOT, start)}" + (replace?.let { "&replace=$it" } ?: "") +
            (if (audio > 0) "&audio=$audio" else "")
        return JSONObject(request("POST", "/api/media/$id/hls?$q", null)).run {
            HlsSession(getString("session"), url(getString("playlist")), optDouble("start", start))
        }
    }

    suspend fun stopHls(session: String) {
        runCatching { request("POST", "/api/hls/$session/stop", null) }
    }

    suspend fun saveProgress(id: Long, position: Double, duration: Double?, watched: Boolean? = null) {
        val body = JSONObject().put("position", position)
        if (duration != null && duration > 0) body.put("duration", duration)
        if (watched != null) body.put("watched", watched)
        request("PUT", "/api/media/$id/progress", body.toString())
    }

    /** Adds a movie to the favorites, or takes it out. */
    suspend fun setFavorite(mediaId: Long, favorite: Boolean) {
        request("PUT", "/api/favorites", JSONObject().put("media_id", mediaId).put("favorite", favorite).toString())
    }

    /** Adds a whole show to the favorites, or takes it out. */
    suspend fun setFavorite(library: String, show: String, favorite: Boolean) {
        request("PUT", "/api/favorites", JSONObject().put("library", library).put("show", show).put("favorite", favorite).toString())
    }

    suspend fun scan() {
        request("POST", "/api/scan", null)
    }

    private suspend fun get(path: String) = request("GET", path, null)

    private suspend fun request(method: String, path: String, body: String?): String = withContext(Dispatchers.IO) {
        val c = try {
            URL(url(path)).openConnection() as HttpURLConnection
        } catch (e: Exception) {
            throw ApiException("Invalid server address")
        }
        try {
            c.requestMethod = method
            c.connectTimeout = 8_000
            c.readTimeout = 60_000 // starting a transcode can take a while on a Pi
            authorization?.let { c.setRequestProperty("Authorization", it) }
            c.setRequestProperty("Accept", "application/json")
            if (body != null) {
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toByteArray()) }
            }
            val code = c.responseCode
            val text = (if (code < 400) c.inputStream else c.errorStream)?.bufferedReader()?.use { it.readText() }.orEmpty()
            when {
                code == 401 -> throw ApiException("This server needs a username and password", 401)
                code >= 400 -> throw ApiException(
                    runCatching { JSONObject(text).getString("error") }.getOrDefault("Server error ($code)"), code)
            }
            text
        } catch (e: ApiException) {
            throw e
        } catch (e: java.net.SocketTimeoutException) {
            throw ApiException("The server took too long to answer")
        } catch (e: java.io.IOException) {
            throw ApiException("Can't reach the server (${e.message ?: e.javaClass.simpleName})")
        } finally {
            c.disconnect()
        }
    }

    companion object {
        fun enc(s: String): String = URLEncoder.encode(s, "UTF-8")

        /**
         * "192.168.1.20" → "http://192.168.1.20:8096" (PiStream's default port). An address
         * typed with its scheme ("https://media.example.com") is kept as is: it may sit behind
         * a reverse proxy on the standard port.
         */
        fun normalize(input: String): String {
            val s = input.trim().trimEnd('/')
            if (s.isEmpty() || s.contains("://")) return s
            val host = s.substringBefore('/')
            val hasPort = if (host.startsWith("[")) host.contains("]:") else host.contains(':')
            return "http://" + (if (hasPort) host else "$host:8096") + s.removePrefix(host)
        }

        private fun media(o: JSONObject) = Media(
            id = o.getLong("id"),
            library = o.optString("library"),
            kind = o.optString("kind"),
            title = o.optString("title"),
            show = o.stringOrNull("show"),
            season = o.intOrNull("season"),
            episode = o.intOrNull("episode"),
            episodeEnd = o.intOrNull("episode_end"),
            artist = o.stringOrNull("artist"),
            trackArtist = o.stringOrNull("track_artist"),
            disc = o.intOrNull("disc"),
            discName = o.stringOrNull("disc_name"),
            album = o.stringOrNull("album"),
            track = o.intOrNull("track"),
            year = o.intOrNull("year"),
            container = o.stringOrNull("container"),
            duration = o.doubleOrNull("duration"),
            videoCodec = o.stringOrNull("video_codec"),
            audioCodec = o.stringOrNull("audio_codec"),
            width = o.intOrNull("width"),
            height = o.intOrNull("height"),
            position = o.doubleOrNull("position"),
            watched = o.optBoolean("watched"),
            tmdbTitle = o.stringOrNull("tmdb_title"),
            tmdbYear = o.intOrNull("tmdb_year"),
            addedAt = o.optLong("added_at", 0L).takeIf { it > 0 },
            favorite = o.optBoolean("favorite"),
            genres = o.optJSONArray("genres")?.let { a -> (0 until a.length()).map { a.optString(it) }.filter { it.isNotBlank() } }.orEmpty(),
            matches = o.optJSONArray("matches")?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty(),
        )
    }
}

private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }
private fun JSONObject.stringOrNull(k: String): String? = if (isNull(k)) null else optString(k)
private fun JSONObject.intOrNull(k: String): Int? = if (isNull(k)) null else optInt(k)
private fun JSONObject.longOrNull(k: String): Long? = if (isNull(k)) null else optLong(k)
private fun JSONObject.doubleOrNull(k: String): Double? = if (isNull(k)) null else optDouble(k).takeIf { !it.isNaN() }
