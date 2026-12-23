//! Sidecar subtitles (`Movie.srt`, `Movie.en.vtt`, ...) served as WebVTT.

use crate::api::ApiError;
use crate::AppState;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, LazyLock};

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
}

/// What a sidecar's name says after the video's name: "Movie.en.sdh.srt" -> en, SDH.
#[derive(Debug, Default, PartialEq)]
struct NameInfo {
    lang: String,
    lang_name: Option<String>,
    sdh: bool,
    cc: bool,
    forced: bool,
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
/// language, then the full subtitles, SDH, and forced last, so the first in a language is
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
        (i.lang.to_lowercase(), i.forced, i.sdh || i.cc, p.clone())
    });
    found
}

pub fn list(media_path: &str) -> Vec<SubtitleTrack> {
    let stem_len = FsPath::new(media_path).file_stem().map_or(0, |s| s.len());
    find(media_path)
        .into_iter()
        .enumerate()
        .map(|(index, p)| {
            let info = name_info(&extra_of(&p, stem_len));
            SubtitleTrack { index, label: info.label(index), sdh: info.sdh || info.cc, forced: info.forced, lang: info.lang }
        })
        .collect()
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
    let file = find(&m.path).into_iter().nth(idx).ok_or(ApiError::NotFound)?;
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
        let text = lines[arrow + 1..].join("\n");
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
        for f in ["Movie.mkv", "Movie.en.forced.srt", "Movie.en.sdh.srt", "Movie.en.srt", "Movie.fr.srt", "Movie.fr.forced.srt", "Other.en.srt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let tracks = list(dir.join("Movie.mkv").to_str().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        let labels: Vec<_> = tracks.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(labels, ["English", "English (SDH)", "English (Forced)", "French", "French (Forced)"]);
        assert!(tracks[1].sdh && !tracks[1].forced && tracks[2].forced);
    }

    #[test]
    fn srt_to_vtt_with_offset() {
        let srt = "1\r\n00:00:05,000 --> 00:00:07,500\r\nHello\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\nWorld\r\n";
        assert_eq!(
            to_vtt(srt, 10.0),
            "WEBVTT\n\n00:00:50.000 --> 00:00:52.000\nWorld\n\n"
        );
        assert!(to_vtt(srt, 0.0).contains("00:00:05.000 --> 00:00:07.500\nHello"));
    }
}
