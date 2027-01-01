//! Subtitles served as WebVTT: sidecar files (`Movie.srt`, `Movie.en.vtt`, ...) first, then
//! the text subtitle streams inside the video file (extracted once with ffmpeg, then kept).

use crate::api::ApiError;
use crate::db::Media;
use crate::probe::SubtitleStream;
use crate::AppState;
use anyhow::Context;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tracing::{info, warn};

#[derive(Serialize)]
pub struct SubtitleTrack {
    pub index: usize,
    /// e.g. "English", "English (SDH)", "French (Forced)".
    pub label: String,
    pub lang: String,
    /// For deaf and hard-of-hearing viewers: also describes sounds and music (SDH, CC).
    pub sdh: bool,
    /// Only the lines in another language, or signs: not the whole dialogue.
    pub forced: bool,
    /// Subtitles of a commentary track: never picked on their own for a language.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub commentary: bool,
    /// A subtitle stream inside the video file, not a file next to it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub embedded: bool,
}

/// What a sidecar's name says after the video's name: "Movie.en.sdh.srt" -> en, SDH.
#[derive(Debug, Default, PartialEq)]
struct NameInfo {
    lang: String,
    lang_name: Option<String>,
    sdh: bool,
    cc: bool,
    forced: bool,
    commentary: bool,
    /// Other words, kept in the label ("Commentary").
    other: Vec<String>,
}

fn name_info(extra: &str) -> NameInfo {
    let mut info = NameInfo::default();
    for (i, word) in extra.split(['.', '_', ' ']).filter(|w| !w.is_empty()).enumerate() {
        let w = word.to_ascii_lowercase();
        // The language comes first. "hi" there is Hindi; after a language it means SDH.
        if i == 0 {
            // "pt-BR": the name of "pt".
            if let Some(name) = crate::probe::language_name(w.split('-').next().unwrap_or(&w)) {
                info.lang = word.to_string();
                info.lang_name = Some(name);
                continue;
            }
        }
        match w.as_str() {
            "sdh" | "hi" | "hoh" | "deaf" => info.sdh = true,
            "cc" => info.cc = true,
            "forced" | "foreign" => info.forced = true,
            "commentary" | "comment" | "commentaire" | "commentaires" => {
                info.commentary = true;
                info.other.push("Commentary".into());
            }
            // Says nothing to a viewer.
            "default" | "full" | "subs" | "subtitles" => {}
            _ => info.other.push(word.to_string()),
        }
    }
    info
}

impl NameInfo {
    fn label(&self, index: usize) -> String {
        let mut label = self.lang_name.clone().unwrap_or_else(|| format!("Subtitles {}", index + 1));
        for w in &self.other {
            label.push(' ');
            label.push_str(w);
        }
        let mut flags = vec![];
        if self.sdh {
            flags.push("SDH");
        } else if self.cc {
            flags.push("CC");
        }
        if self.forced {
            flags.push("Forced");
        }
        if !flags.is_empty() {
            label.push_str(&format!(" ({})", flags.join(", ")));
        }
        label
    }
}

/// The part of a sidecar's name after the video's: "Movie.en.forced.srt" -> "en.forced".
fn extra_of(p: &FsPath, stem_len: usize) -> String {
    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    name.get(stem_len..).unwrap_or("").trim_matches(|c: char| !c.is_alphanumeric()).to_string()
}

/// Finds subtitle files next to the media file whose name starts with its stem. Ordered by
/// language, then the full subtitles, SDH, forced, and commentary last, so the first in a language is
/// the one to pick by default. `serve` finds them in the same order.
fn find(media_path: &str) -> Vec<PathBuf> {
    let path = FsPath::new(media_path);
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem()) else { return vec![] };
    let stem_len = stem.len();
    let stem = stem.to_string_lossy().to_lowercase();
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            name.starts_with(&stem) && (name.ends_with(".srt") || name.ends_with(".vtt"))
        })
        .collect();
    found.sort_by_cached_key(|p| {
        let i = name_info(&extra_of(p, stem_len));
        (i.lang.to_lowercase(), i.commentary, i.forced, i.sdh || i.cc, p.clone())
    });
    found
}

fn sidecars(media_path: &str) -> Vec<SubtitleTrack> {
    let stem_len = FsPath::new(media_path).file_stem().map_or(0, |s| s.len());
    find(media_path)
        .into_iter()
        .enumerate()
        .map(|(index, p)| {
            let info = name_info(&extra_of(&p, stem_len));
            SubtitleTrack {
                index,
                label: info.label(index),
                sdh: info.sdh || info.cc,
                forced: info.forced,
                commentary: info.commentary,
                lang: info.lang,
                embedded: false,
            }
        })
        .collect()
}

/// What a stream's language tag, title and flags say: "English SDH" -> English, SDH.
fn stream_info(s: &SubtitleStream) -> NameInfo {
    let lang_name = crate::probe::language_name(&s.lang);
    let mut info = NameInfo { lang: s.lang.clone(), lang_name: lang_name.clone(), sdh: s.sdh, forced: s.forced, ..Default::default() };
    if crate::probe::mentions_commentary(&s.title) {
        info.commentary = true;
    }
    for word in s.title.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-')).filter(|w| !w.is_empty()) {
        let w = word.to_lowercase();
        match w.as_str() {
            "sdh" | "hi" | "hoh" | "deaf" => info.sdh = true,
            "cc" => info.cc = true,
            "forced" | "foreign" => info.forced = true,
            "default" | "full" | "subs" | "subtitles" | "subtitle" => {}
            // The title often only repeats the language.
            _ if lang_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&w)) || w == s.lang.to_lowercase() => {}
            _ => info.other.push(word.to_string()),
        }
    }
    // Flagged in the file but not named: say so.
    if s.commentary && !info.commentary {
        info.commentary = true;
        info.other.push("Commentary".into());
    }
    info
}

/// The subtitle streams inside the file that can be served (text ones), in the file's order.
async fn embedded_streams(st: &AppState, m: &Media) -> Vec<SubtitleStream> {
    if !st.ffprobe_ok || !st.ffmpeg_ok || crate::stream::is_audio_only(m) {
        return vec![];
    }
    crate::probe::subtitle_streams(&st.cfg.transcode.ffprobe, &m.path, m.mtime)
        .await
        .into_iter()
        .filter(|s| s.is_text())
        .collect()
}

/// Every subtitle track of a video: its sidecar files, then the text streams in the file.
pub async fn list(st: &AppState, m: &Media) -> Vec<SubtitleTrack> {
    let mut tracks = sidecars(&m.path);
    for s in embedded_streams(st, m).await {
        let info = stream_info(&s);
        let index = tracks.len();
        tracks.push(SubtitleTrack {
            index,
            label: info.label(index),
            sdh: info.sdh || info.cc,
            forced: info.forced,
            commentary: info.commentary,
            lang: info.lang,
            embedded: true,
        });
    }
    tracks
}

/// Starts extracting a video's text subtitle streams in the background, so they are ready
/// by the time the player asks for them.
pub fn prefetch(st: Arc<AppState>, m: Media) {
    tokio::spawn(async move {
        let streams = embedded_streams(&st, &m).await;
        if !streams.is_empty()
            && let Err(e) = extracted(&st, &m, &streams).await
        {
            warn!("subtitles in {}: {e:#}", m.path);
        }
    });
}

fn cache_file(st: &AppState, m: &Media, position: usize) -> PathBuf {
    st.cfg.data_dir.join("subs").join(format!("{}-{}-{position}.srt", m.id, m.mtime))
}

/// One extraction at a time per file: the player may ask for several tracks at once.
static EXTRACTING: LazyLock<Mutex<HashMap<(i64, i64), Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

/// Makes sure every text subtitle stream of the file is in the cache. All of them are
/// extracted in one pass, as ffmpeg has to read the whole file for any one of them.
async fn extracted(st: &AppState, m: &Media, streams: &[SubtitleStream]) -> anyhow::Result<()> {
    let missing = |streams: &[SubtitleStream]| streams.iter().any(|s| !cache_file(st, m, s.position).exists());
    if !missing(streams) {
        return Ok(());
    }
    let lock = EXTRACTING.lock().unwrap().entry((m.id, m.mtime)).or_default().clone();
    let _guard = lock.lock().await;
    if !missing(streams) {
        return Ok(());
    }
    let dir = st.cfg.data_dir.join("subs");
    tokio::fs::create_dir_all(&dir).await?;
    // Older extractions of this file (it has changed since).
    let prefix = format!("{}-", m.id);
    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && !name.starts_with(&format!("{prefix}{}-", m.mtime)) {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    let started = std::time::Instant::now();
    let mut cmd = tokio::process::Command::new(&st.cfg.transcode.ffmpeg);
    cmd.args(["-nostdin", "-v", "error", "-y", "-i"]).arg(&m.path);
    let tmp = |s: &SubtitleStream| cache_file(st, m, s.position).with_extension("srt.part");
    for s in streams {
        cmd.args(["-map", &format!("0:s:{}", s.position), "-f", "srt"]).arg(tmp(s));
    }
    // Run apart from the request, so a player that gives up doesn't kill the extraction.
    let run = tokio::spawn(async move {
        let fut = cmd.kill_on_drop(true).output();
        tokio::time::timeout(Duration::from_secs(600), fut).await
    });
    let out = run.await?.context("ffmpeg took too long")??;
    if !out.status.success() {
        for s in streams {
            let _ = tokio::fs::remove_file(tmp(s)).await;
        }
        anyhow::bail!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    for s in streams {
        tokio::fs::rename(tmp(s), cache_file(st, m, s.position)).await?;
    }
    info!("subtitles: {} tracks from {} in {:.1}s", streams.len(), m.path, started.elapsed().as_secs_f64());
    EXTRACTING.lock().unwrap().remove(&(m.id, m.mtime));
    Ok(())
}

#[derive(Deserialize)]
pub struct SubQuery {
    /// Shift cues earlier by this many seconds (used when a transcode started mid-file).
    offset: Option<f64>,
}

pub async fn serve(
    State(st): State<Arc<AppState>>,
    Path((id, idx)): Path<(i64, usize)>,
    Query(q): Query<SubQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
    let files = find(&m.path);
    let file = match files.get(idx) {
        Some(f) => f.clone(),
        None => {
            let streams = embedded_streams(&st, &m).await;
            let s = streams.get(idx - files.len()).ok_or(ApiError::NotFound)?;
            extracted(&st, &m, &streams).await?;
            cache_file(&st, &m, s.position)
        }
    };
    let bytes = tokio::fs::read(&file).await.map_err(|e| ApiError::Internal(e.into()))?;
    let text = decode(&bytes);
    Ok(([(header::CONTENT_TYPE, "text/vtt; charset=utf-8")], to_vtt(&text, q.offset.unwrap_or(0.0))))
}

/// UTF-8 (with or without BOM), falling back to Latin-1 which is common for old .srt files.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

static TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:(\d+):)?(\d{1,2}):(\d{2})[,.](\d{1,3})").unwrap());

/// ASS positioning codes ("{\an8}") and <font> tags, which WebVTT doesn't have: they would
/// show as text, or be dropped by some players and not others.
static ASS_CODES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\{\\[^}]*\}|</?font\b[^>]*>").unwrap());

fn parse_ts(c: &regex::Captures) -> f64 {
    let n = |i| c.get(i).map_or(0.0, |m| m.as_str().parse::<f64>().unwrap_or(0.0));
    let ms = c.get(4).map_or(0.0, |m| {
        let s = m.as_str();
        s.parse::<f64>().unwrap_or(0.0) / 10f64.powi(s.len() as i32)
    });
    n(1) * 3600.0 + n(2) * 60.0 + n(3) + ms
}

fn fmt_ts(t: f64) -> String {
    let ms = (t * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Converts SRT or VTT to VTT, optionally shifting every cue by `offset` seconds.
pub fn to_vtt(src: &str, offset: f64) -> String {
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::from("WEBVTT\n\n");
    for block in src.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(arrow) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let times: Vec<_> = TIMESTAMP.captures_iter(lines[arrow]).take(2).collect();
        if times.len() < 2 {
            continue;
        }
        let settings = lines[arrow][times[1].get(0).unwrap().end()..].trim();
        let (start, end) = (parse_ts(&times[0]) - offset, parse_ts(&times[1]) - offset);
        if end <= 0.0 {
            continue;
        }
        let text = ASS_CODES.replace_all(&lines[arrow + 1..].join("\n"), "").into_owned();
        if text.trim().is_empty() {
            continue;
        }
        out.push_str(&format!("{} --> {}", fmt_ts(start.max(0.0)), fmt_ts(end)));
        if !settings.is_empty() {
            out.push(' ');
            out.push_str(settings);
        }
        out.push('\n');
        out.push_str(&text);
        out.push_str("\n\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_labels() {
        let label = |extra: &str| name_info(extra).label(0);
        assert_eq!(label("en"), "English");
        assert_eq!(label("en.sdh"), "English (SDH)");
        assert_eq!(label("eng.HI"), "English (SDH)");
        assert_eq!(label("en.cc"), "English (CC)");
        assert_eq!(label("fr.forced"), "French (Forced)");
        assert_eq!(label("en.sdh.forced"), "English (SDH, Forced)");
        assert_eq!(label("hi"), "Hindi"); // first: a language
        assert_eq!(label("pt-BR"), "Portuguese");
        assert_eq!(label("en.Commentary"), "English Commentary");
        assert_eq!(label("en.commentary"), "English Commentary");
        assert!(name_info("fr.commentaire").commentary && !name_info("fr").commentary);
        assert_eq!(label("forced"), "Subtitles 1 (Forced)");
        assert_eq!(label(""), "Subtitles 1");
        assert_eq!(label("Director_cut"), "Subtitles 1 Director cut");
        let i = name_info("en.hi");
        assert_eq!((i.lang.as_str(), i.sdh, i.forced), ("en", true, false));
    }

    #[test]
    fn sidecar_order() {
        let dir = std::env::temp_dir().join(format!("pistream-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["Movie.mkv", "Movie.en.commentary.srt", "Movie.en.forced.srt", "Movie.en.sdh.srt", "Movie.en.srt", "Movie.fr.srt", "Movie.fr.forced.srt", "Other.en.srt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let tracks = sidecars(dir.join("Movie.mkv").to_str().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        let labels: Vec<_> = tracks.iter().map(|t| t.label.as_str()).collect();
        // Commentary last in its language, even though "commentary" sorts before "srt".
        assert_eq!(labels, ["English", "English (SDH)", "English (Forced)", "English Commentary", "French", "French (Forced)"]);
        assert!(tracks[1].sdh && !tracks[1].forced && tracks[2].forced && tracks[3].commentary && !tracks[0].commentary);
    }

    #[test]
    fn srt_to_vtt_with_offset() {
        let srt = "1\r\n00:00:05,000 --> 00:00:07,500\r\nHello\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\nWorld\r\n";
        assert_eq!(
            to_vtt(srt, 10.0),
            "WEBVTT\n\n00:00:50.000 --> 00:00:52.000\nWorld\n\n"
        );
        assert!(to_vtt(srt, 0.0).contains("00:00:05.000 --> 00:00:07.500\nHello"));
        let positioned = "1\n00:00:01,000 --> 00:00:02,000\n{\\an8}<font size=\"20\"><i>Up here</i></FONT>\n";
        assert!(to_vtt(positioned, 0.0).ends_with("00:00:01.000 --> 00:00:02.000\n<i>Up here</i>\n\n"));
    }

    #[test]
    fn embedded_labels() {
        let s = |lang: &str, title: &str, sdh, forced| SubtitleStream {
            position: 0, codec: "subrip".into(), lang: lang.into(), title: title.into(), sdh, forced, commentary: false,
        };
        let label = |s: SubtitleStream| stream_info(&s).label(3);
        assert_eq!(label(s("eng", "", false, false)), "English");
        assert_eq!(label(s("eng", "English", false, false)), "English");
        assert_eq!(label(s("eng", "English SDH", false, false)), "English (SDH)");
        assert_eq!(label(s("eng", "", true, false)), "English (SDH)");
        assert_eq!(label(s("fre", "Forced", false, false)), "French (Forced)");
        assert_eq!(label(s("fre", "", false, true)), "French (Forced)");
        assert_eq!(label(s("eng", "Director's Commentary", false, false)), "English Director's Commentary");
        assert_eq!(label(s("", "", false, false)), "Subtitles 4");
        // Commentary: from the title, or from the file's flag when the track has no title.
        assert!(stream_info(&s("eng", "Director's Commentary", false, false)).commentary);
        let flagged = SubtitleStream { commentary: true, ..s("fre", "", false, false) };
        assert_eq!((stream_info(&flagged).label(0), stream_info(&flagged).commentary), ("French Commentary".into(), true));
        assert!(!stream_info(&s("eng", "English SDH", false, false)).commentary);
    }
}
