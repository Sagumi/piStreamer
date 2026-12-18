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
    pub label: String,
    pub lang: String,
}

/// Finds subtitle files next to the media file whose name starts with its stem.
fn find(media_path: &str) -> Vec<PathBuf> {
    let path = FsPath::new(media_path);
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem()) else { return vec![] };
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
    found.sort();
    found
}

pub fn list(media_path: &str) -> Vec<SubtitleTrack> {
    let stem_len = FsPath::new(media_path).file_stem().map_or(0, |s| s.len());
    find(media_path)
        .into_iter()
        .enumerate()
        .map(|(index, p)| {
            // "Movie.en.forced.srt" -> "en forced"
            let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let extra = name.get(stem_len..).unwrap_or("").trim_matches(|c: char| !c.is_alphanumeric());
            let label = extra.replace(['.', '_'], " ");
            let lang = extra.split(['.', '_', ' ']).next().unwrap_or("").to_string();
            SubtitleTrack {
                index,
                label: if label.is_empty() { format!("Subtitle {}", index + 1) } else { label },
                lang,
            }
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
    fn srt_to_vtt_with_offset() {
        let srt = "1\r\n00:00:05,000 --> 00:00:07,500\r\nHello\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\nWorld\r\n";
        assert_eq!(
            to_vtt(srt, 10.0),
            "WEBVTT\n\n00:00:50.000 --> 00:00:52.000\nWorld\n\n"
        );
        assert!(to_vtt(srt, 0.0).contains("00:00:05.000 --> 00:00:07.500\nHello"));
    }
}
