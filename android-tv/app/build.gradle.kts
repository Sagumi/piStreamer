import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Server to connect to on first launch: see server.properties.example.
val serverConfig = Properties().apply {
    rootProject.file("server.properties").takeIf { it.exists() }?.reader()?.use { load(it) }
}
fun serverValue(key: String): String =
    "\"" + serverConfig.getProperty(key, "").trim().replace("\\", "\\\\").replace("\"", "\\\"") + "\""

android {
    namespace = "dev.pistream.tv"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.pistream.tv"
        minSdk = 23
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"

        buildConfigField("String", "SERVER", serverValue("server"))
        buildConfigField("String", "SERVER_USER", serverValue("user"))
        buildConfigField("String", "SERVER_PASSWORD", serverValue("password"))
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            // Signed with the debug key so a release build can be sideloaded right away.
            // Use your own key before publishing it anywhere.
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.06.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.tv:tv-material:1.1.0")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.core:core-ktx:1.16.0")

    // Playback: ExoPlayer plays most files directly; HLS for what the server converts.
    implementation("androidx.media3:media3-exoplayer:1.11.1")
    implementation("androidx.media3:media3-exoplayer-hls:1.11.1")
    implementation("androidx.media3:media3-ui:1.11.1")

    // Posters and backdrops. (Coil 3.5+ needs a newer Kotlin than this build uses.)
    implementation("io.coil-kt.coil3:coil-compose:3.4.0")
    implementation("io.coil-kt.coil3:coil-network-okhttp:3.4.0")
    // Honour the server's Cache-Control, so a changed poster replaces the cached one.
    implementation("io.coil-kt.coil3:coil-network-cache-control:3.4.0")
}
