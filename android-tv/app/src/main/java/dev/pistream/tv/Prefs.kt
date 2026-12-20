package dev.pistream.tv

import android.content.Context

/** Server address, login and a few playback choices, kept on the device. */
class Prefs(context: Context) {
    private val sp = context.applicationContext.getSharedPreferences("pistream", Context.MODE_PRIVATE)

    init {
        // The server from server.properties (built into the app) is used on first launch, and
        // again whenever the file changes. "Change server" in Settings lasts until then.
        val configured = listOf(BuildConfig.SERVER, BuildConfig.SERVER_USER, BuildConfig.SERVER_PASSWORD).joinToString("\n")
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

    fun api(): Api? = server.takeIf { it.isNotBlank() }?.let { Api(it, user, password) }
}

object BuildConfigInfo {
    fun versionName(context: Context): String =
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty()
}
