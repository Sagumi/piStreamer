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
