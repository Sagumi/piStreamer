//! Reads codec / duration / tag information with `ffprobe`.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Default)]
pub struct ProbeInfo {
    pub duration: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Output {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    channels: Option<i64>,
    #[serde(default)]
    disposition: HashMap<String, i64>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

pub async fn probe(ffprobe: &str, path: &str) -> Result<ProbeInfo> {
    let fut = Command::new(ffprobe)
        .args(["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(60), fut)
        .await
        .context("ffprobe timed out")??;
    if !out.status.success() {
        anyhow::bail!("ffprobe failed with {}", out.status);
    }
    let parsed: Output = serde_json::from_slice(&out.stdout).context("bad ffprobe output")?;

    let mut info = ProbeInfo::default();
    if let Some(f) = parsed.format {
        info.duration = f.duration.and_then(|d| d.parse().ok());
        for (k, v) in f.tags {
            info.tags.insert(k.to_ascii_lowercase(), v);
        }
    }
    for s in parsed.streams {
        match s.codec_type.as_deref() {
            // Cover art in music files shows up as a video stream; ignore it.
            Some("video") if s.disposition.get("attached_pic").copied().unwrap_or(0) == 0 => {
                if info.video_codec.is_none() {
                    info.video_codec = s.codec_name;
                    info.width = s.width;
                    info.height = s.height;
                }
            }
            Some("audio") if info.audio_codec.is_none() => {
                info.audio_codec = s.codec_name;
                // Ogg/Opus files keep their tags on the stream.
                for (k, v) in s.tags {
                    info.tags.entry(k.to_ascii_lowercase()).or_insert(v);
                }
            }
            _ => {}
        }
    }
    Ok(info)
}

/// One audio stream of a video file, for the player's "Audio" choice.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioTrack {
    /// Position among the file's audio streams (ffmpeg's `0:a:N`).
    pub index: usize,
    /// e.g. "French · 5.1 · AC3" or "English · Commentary · Stereo · AAC".
    pub label: String,
    /// ISO 639 code from the file ("eng", "fre", ...), "" if not tagged.
    pub lang: String,
    /// Marked as the default track in the file.
    pub default: bool,
}

/// Audio tracks per (file, modification time): reading them takes ffprobe a moment, and
/// a file's details are asked for every time it is opened or played.
type AudioCache = HashMap<(String, i64), Vec<AudioTrack>>;
static AUDIO_CACHE: std::sync::LazyLock<std::sync::Mutex<AudioCache>> = std::sync::LazyLock::new(Default::default);

pub async fn audio_tracks(ffprobe: &str, path: &str, mtime: i64) -> Vec<AudioTrack> {
    let key = (path.to_string(), mtime);
    if let Some(t) = AUDIO_CACHE.lock().unwrap().get(&key) {
        return t.clone();
    }
    let fut = Command::new(ffprobe)
        .args(["-v", "quiet", "-print_format", "json", "-show_streams", "-select_streams", "a"])
        .arg(path)
        .kill_on_drop(true)
        .output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(20), fut).await else { return vec![] };
    if !out.status.success() {
        return vec![];
    }
    let Ok(parsed) = serde_json::from_slice::<Output>(&out.stdout) else { return vec![] };
    let tracks: Vec<AudioTrack> = parsed.streams.into_iter().enumerate().map(|(index, s)| audio_track(index, s)).collect();
    let mut cache = AUDIO_CACHE.lock().unwrap();
    if cache.len() > 2000 {
        cache.clear();
    }
    cache.insert(key, tracks.clone());
    tracks
}

fn audio_track(index: usize, s: Stream) -> AudioTrack {
    let tag = |k: &str| s.tags.iter().find(|(key, _)| key.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string());
    let lang = tag("language").filter(|l| !l.is_empty() && l != "und").unwrap_or_default();
    let lang_name = language_name(&lang);
    let mut parts = vec![lang_name.clone().unwrap_or_else(|| format!("Track {}", index + 1))];
    // The title often just repeats the language; keep it when it says more ("Commentary").
    if let Some(title) = tag("title").filter(|t| !t.is_empty())
        && lang_name.as_deref().is_none_or(|n| !title.eq_ignore_ascii_case(n))
    {
        parts.push(title);
    }
    if s.disposition.get("comment").copied().unwrap_or(0) == 1 && !parts.iter().any(|p| p.to_lowercase().contains("comment")) {
        parts.push("Commentary".into());
    }
    if let Some(ch) = s.channels {
        parts.push(match ch {
            1 => "Mono".into(),
            2 => "Stereo".into(),
            6 => "5.1".into(),
            8 => "7.1".into(),
            n => format!("{n} channels"),
        });
    }
    if let Some(c) = s.codec_name.as_deref() {
        parts.push(codec_name(c));
    }
    AudioTrack {
        index,
        label: parts.join(" · "),
        lang,
        default: s.disposition.get("default").copied().unwrap_or(0) == 1,
    }
}

fn codec_name(c: &str) -> String {
    match c {
        "ac3" => "Dolby Digital".into(),
        "eac3" => "Dolby Digital Plus".into(),
        "truehd" => "Dolby TrueHD".into(),
        "dts" => "DTS".into(),
        "aac" => "AAC".into(),
        "mp3" => "MP3".into(),
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "flac" => "FLAC".into(),
        c if c.starts_with("pcm_") => "PCM".into(),
        c => c.to_uppercase(),
    }
}

/// English name of an ISO 639-1/639-2 language code, for the common ones.
pub fn language_name(code: &str) -> Option<String> {
    let name = match code.to_ascii_lowercase().as_str() {
        "en" | "eng" => "English",
        "fr" | "fre" | "fra" => "French",
        "es" | "spa" => "Spanish",
        "de" | "ger" | "deu" => "German",
        "it" | "ita" => "Italian",
        "pt" | "por" => "Portuguese",
        "nl" | "dut" | "nld" => "Dutch",
        "ja" | "jpn" => "Japanese",
        "ko" | "kor" => "Korean",
        "zh" | "chi" | "zho" => "Chinese",
        "ru" | "rus" => "Russian",
        "ar" | "ara" => "Arabic",
        "hi" | "hin" => "Hindi",
        "sv" | "swe" => "Swedish",
        "no" | "nor" | "nob" | "nb" => "Norwegian",
        "da" | "dan" => "Danish",
        "fi" | "fin" => "Finnish",
        "pl" | "pol" => "Polish",
        "cs" | "cze" | "ces" => "Czech",
        "hu" | "hun" => "Hungarian",
        "el" | "gre" | "ell" => "Greek",
        "tr" | "tur" => "Turkish",
        "he" | "heb" => "Hebrew",
        "th" | "tha" => "Thai",
        "uk" | "ukr" => "Ukrainian",
        "ro" | "rum" | "ron" => "Romanian",
        "ca" | "cat" => "Catalan",
        "vi" | "vie" => "Vietnamese",
        "id" | "ind" => "Indonesian",
        _ => return None,
    };
    Some(name.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(json: serde_json::Value) -> Stream {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn audio_labels() {
        let t = audio_track(0, stream(serde_json::json!({"codec_name": "ac3", "channels": 6,
            "tags": {"language": "fre"}, "disposition": {"default": 1}})));
        assert_eq!((t.label.as_str(), t.lang.as_str(), t.default), ("French · 5.1 · Dolby Digital", "fre", true));

        let t = audio_track(1, stream(serde_json::json!({"codec_name": "aac", "channels": 2,
            "tags": {"language": "eng", "title": "Director's Commentary"}})));
        assert_eq!(t.label, "English · Director's Commentary · Stereo · AAC");

        // A title that only repeats the language is dropped; untagged tracks are numbered.
        let t = audio_track(2, stream(serde_json::json!({"codec_name": "dts", "channels": 8,
            "tags": {"LANGUAGE": "eng", "title": "English"}, "disposition": {"comment": 0}})));
        assert_eq!(t.label, "English · 7.1 · DTS");
        let t = audio_track(3, stream(serde_json::json!({"codec_name": "eac3", "tags": {"language": "und"}})));
        assert_eq!((t.label.as_str(), t.lang.as_str()), ("Track 4 · Dolby Digital Plus", ""));
    }
}
