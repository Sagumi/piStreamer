package dev.pistream.tv

import android.content.Context

/** Server address, login and a few playback choices, kept on the device. */
class Prefs(context: Context) {
    private val sp = context.applicationContext.getSharedPreferences("pistream", Context.MODE_PRIVATE)

    init {
        // The server from server.properties (built into the app) is used on first launch, and
        // again whenever the file changes. "Change server" in Settings lasts until then.
        // Stored as a number: Android's preferences file doesn't give line breaks back as written.
        val configured = listOf(BuildConfig.SERVER, BuildConfig.SERVER_USER, BuildConfig.SERVER_PASSWORD)
            .joinToString("\u0000").hashCode().toString()
        if (BuildConfig.SERVER.isNotBlank() && sp.getString("configured", null) != configured) {
            sp.edit()
                .putString("server", Api.normalize(BuildConfig.SERVER))
                .putString("user", BuildConfig.SERVER_USER)
                .putString("password", BuildConfig.SERVER_PASSWORD)
                .putString("configured", configured)
                .apply()
        }
    }

    var server: String
        get() = sp.getString("server", "").orEmpty()
        set(v) = sp.edit().putString("server", v).apply()
    var user: String
        get() = sp.getString("user", "").orEmpty()
        set(v) = sp.edit().putString("user", v).apply()
    var password: String
        get() = sp.getString("password", "").orEmpty()
        set(v) = sp.edit().putString("password", v).apply()

    /** Off: always let the server convert (for a TV whose decoders claim more than they can do). */
    var directPlay: Boolean
        get() = sp.getBoolean("direct_play", true)
        set(v) = sp.edit().putBoolean("direct_play", v).apply()

    /** Language of the last subtitles picked ("" = off), chosen again for the next video. */
    var subtitleLang: String
        get() = sp.getString("subtitle_lang", "").orEmpty()
        set(v) = sp.edit().putString("subtitle_lang", v).apply()

    /** Language of the last audio track picked ("" = none yet), chosen again for the next video. */
    var audioLang: String
        get() = sp.getString("audio_lang", "").orEmpty()
        set(v) = sp.edit().putString("audio_lang", v).apply()

    /** How a library's cards are sorted, as saved by [dev.pistream.tv.ui.SortOrder.encode] ("" = A–Z). */
    fun sort(library: String): String = sp.getString("sort:$library", "").orEmpty()
    fun setSort(library: String, value: String) = sp.edit().putString("sort:$library", value).apply()

    /** The genres a library is filtered by (empty = all). */
    fun genres(library: String): Set<String> = sp.getStringSet("genres:$library", null)?.toSet().orEmpty()
    fun setGenres(library: String, value: Set<String>) = sp.edit().putStringSet("genres:$library", value).apply()

    fun api(): Api? = server.takeIf { it.isNotBlank() }?.let { Api(it, user, password) }
}

object BuildConfigInfo {
    fun versionName(context: Context): String =
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty()
}
