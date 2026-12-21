//! Playback: direct file serving (with HTTP range support) and on-the-fly
//! remuxing / transcoding through ffmpeg into fragmented MP4.

use crate::api::ApiError;
use crate::db::Media;
use crate::config::Transcode;
use crate::{naming, AppState};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::io::ReaderStream;
use tower::ServiceExt;
use tower_http::services::ServeFile;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Send the file as-is; the browser decodes it.
    Direct,
    /// Copy the video stream, re-encode audio to AAC, wrap in MP4. Cheap.
    Remux,
    /// Re-encode video (and audio). Expensive on a Pi.
    Transcode,
}

#[derive(Serialize)]
pub struct Decision {
    pub mode: Mode,
    pub reason: String,
}

const BROWSER_VIDEO_CONTAINERS: &[&str] = &["mp4", "m4v", "webm"];
const BROWSER_VIDEO_CODECS: &[&str] = &["h264", "vp8", "vp9", "av1"];
const BROWSER_AUDIO_CODECS: &[&str] = &["aac", "mp3", "opus", "vorbis", "flac"];
const BROWSER_AUDIO_CONTAINERS: &[&str] = &["mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav"];

/// Decide how a typical modern browser can play this file.
pub fn decide(m: &Media) -> Decision {
    let ext = m.container.clone().unwrap_or_default();
    let d = |mode, reason: &str| Decision { mode, reason: reason.to_string() };

    if m.is_audio() || (m.video_codec.is_none() && naming::is_audio_ext(&ext)) {
        return if BROWSER_AUDIO_CONTAINERS.contains(&ext.as_str()) {
            d(Mode::Direct, "browser-compatible audio")
        } else {
            d(Mode::Transcode, "audio format needs conversion")
        };
    }

    let Some(vc) = m.video_codec.as_deref() else {
        // Not probed (yet, or ffprobe missing): guess from the container.
        return if BROWSER_VIDEO_CONTAINERS.contains(&ext.as_str()) {
            d(Mode::Direct, "not probed yet; guessing from container")
        } else {
            d(Mode::Remux, "not probed yet; assuming H.264 in a non-browser container")
        };
    };
    let video_ok = BROWSER_VIDEO_CODECS.contains(&vc);
    let audio_ok = m.audio_codec.as_deref().is_none_or(|a| BROWSER_AUDIO_CODECS.contains(&a));

    if video_ok && audio_ok && BROWSER_VIDEO_CONTAINERS.contains(&ext.as_str()) {
        d(Mode::Direct, "browser-compatible file")
    } else if video_ok {
        d(Mode::Remux, "video is compatible; repackaging container/audio")
    } else {
        d(Mode::Transcode, &format!("{vc} video is not supported by browsers"))
    }
}

async fn load(st: &AppState, id: i64) -> Result<Media, ApiError> {
    st.db.get(id).await?.ok_or(ApiError::NotFound)
}

pub async fn direct(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    req: Request,
) -> Result<Response, ApiError> {
    let m = load(&st, id).await?;
    let Ok(res) = ServeFile::new(&m.path).oneshot(req).await;
    Ok(res.map(Body::new))
}

#[derive(Deserialize)]
pub struct StreamQuery {
    mode: Option<Mode>,
    /// Start offset in seconds (seeking in a transcoded stream restarts ffmpeg).
    start: Option<f64>,
    /// Which audio track to play (`index` from the media details); the first by default.
    audio: Option<usize>,
}

/// A response body that owns the ffmpeg process: when the client disconnects the
/// body is dropped, which kills ffmpeg and frees the session slot.
struct ProcessStream {
    inner: ReaderStream<ChildStdout>,
    _child: Child,
    _permit: OwnedSemaphorePermit,
}

impl futures_core::Stream for ProcessStream {
    type Item = std::io::Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

#[derive(Deserialize)]
pub struct KeyframeQuery {
    t: f64,
}

/// When the video is copied (remux), ffmpeg can only start at a keyframe. This returns
/// the keyframe at or before `t` so the player knows exactly where the stream begins.
pub async fn keyframe(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(q): Query<KeyframeQuery>,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    let m = load(&st, id).await?;
    let t = q.t.max(0.0);
    let mut best = None;
    if st.ffprobe_ok && t > 0.0 {
        // Look back up to 60s; long GOPs are rare beyond that.
        let interval = format!("{:.3}%{:.3}", (t - 60.0).max(0.0), t + 0.5);
        let fut = Command::new(&st.cfg.transcode.ffprobe)
            .args(["-v", "error", "-read_intervals", &interval, "-select_streams", "v:0",
                   "-skip_frame", "nokey", "-show_entries", "frame=pts_time", "-of", "csv=p=0"])
            .arg(&m.path)
            .kill_on_drop(true)
            .output();
        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), fut).await {
            best = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok())
                .filter(|&k| k <= t + 0.001)
                .reduce(f64::max);
        }
    }
    Ok(axum::Json(serde_json::json!({ "start": best.unwrap_or(t) })))
}

pub fn is_audio_only(m: &Media) -> bool {
    m.is_audio() || m.video_codec.is_none() && m.container.as_deref().is_some_and(naming::is_audio_ext)
}

/// Waits briefly for a free ffmpeg slot. A seek starts a new session while the old
/// one is still closing, so failing immediately would be too strict.
pub async fn acquire_slot(st: &AppState, mode: Mode, audio_only: bool) -> Result<OwnedSemaphorePermit, ApiError> {
    let sem = if mode == Mode::Remux && !audio_only { &st.remux_slots } else { &st.transcode_slots };
    tokio::time::timeout(Duration::from_secs(5), sem.clone().acquire_owned())
        .await
        .map_err(|_| ApiError::Busy("all transcoding slots are busy; try again shortly".into()))?
        .map_err(|e| ApiError::Internal(e.into()))
}

pub fn input_args(start: f64, path: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].map(String::from).into();
    if start > 0.0 {
        args.extend(["-ss".into(), format!("{start:.3}")]);
    }
    args.extend(["-i".into(), path.to_string()]);
    args
}

/// Stream selection + video codec options for a video file (not audio-only).
pub fn video_args(tc: &Transcode, m: &Media, mode: Mode, hls: bool, audio: usize) -> Vec<String> {
    let mut args: Vec<String> = vec!["-map".into(), "0:v:0".into(), "-map".into(), format!("0:a:{audio}?"), "-sn".into(), "-dn".into()];
    if mode == Mode::Remux {
        args.extend(["-c:v", "copy"].map(String::from));
        if m.video_codec.as_deref() == Some("hevc") {
            // Apple devices only accept HEVC tagged as hvc1.
            args.extend(["-tag:v", "hvc1"].map(String::from));
        }
        return args;
    }
    let br = tc.video_bitrate_kbps;
    let h = tc.max_height;
    args.extend([
        "-vf".into(),
        format!("scale=-2:'trunc(min({h},ih)/2)*2',format=yuv420p"),
        "-c:v".into(),
        tc.video_encoder.clone(),
        "-b:v".into(),
        format!("{br}k"),
        "-maxrate".into(),
        format!("{br}k"),
        "-bufsize".into(),
        format!("{}k", br * 2),
        "-g".into(),
        "60".into(),
    ]);
    if tc.video_encoder == "libx264" {
        args.extend(["-preset", "veryfast", "-profile:v", "main"].map(String::from));
        if hls {
            // Clean segment boundaries every HLS_SEGMENT seconds.
            args.extend(["-force_key_frames".into(), format!("expr:gte(t,n_forced*{})", crate::hls::SEGMENT_SECS)]);
        }
    }
    args.extend(tc.extra_video_args.iter().cloned());
    args
}

pub fn log_stderr(child: &mut Child, label: String) -> Arc<std::sync::Mutex<String>> {
    let last = Arc::new(std::sync::Mutex::new(String::new()));
    if let Some(stderr) = child.stderr.take() {
        let last = last.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!("ffmpeg {label}: {line}");
                *last.lock().unwrap() = line;
            }
        });
    }
    last
}

pub async fn stream(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(q): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    if !st.ffmpeg_ok {
        return Err(ApiError::Bad("ffmpeg is not installed on the server".into()));
    }
    let m = load(&st, id).await?;
    let audio_only = is_audio_only(&m);
    let mode = match q.mode.unwrap_or(Mode::Transcode) {
        Mode::Direct => Mode::Remux,
        other => other,
    };
    let start = q.start.unwrap_or(0.0).max(0.0);
    let permit = acquire_slot(&st, mode, audio_only).await?;

    let tc = &st.cfg.transcode;
    let mut args = input_args(start, &m.path);
    let content_type;
    if audio_only {
        content_type = "audio/mpeg";
        args.extend(
            ["-map", "0:a:0", "-vn", "-c:a", "libmp3lame", "-b:a", "256k", "-f", "mp3", "pipe:1"]
                .map(String::from),
        );
    } else {
        content_type = "video/mp4";
        args.extend(video_args(tc, &m, mode, false, q.audio.unwrap_or(0)));
        args.extend(
            [
                "-c:a", "aac", "-ac", "2", "-b:a", "160k",
                "-movflags", "frag_keyframe+empty_moov+default_base_moof",
                "-f", "mp4", "pipe:1",
            ]
            .map(String::from),
        );
    }

    tracing::info!("{mode:?} #{id} from {start:.0}s: {}", m.filename);
    let mut child = Command::new(&tc.ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("failed to start ffmpeg: {e}")))?;
    log_stderr(&mut child, format!("#{id}"));
    let stdout = child.stdout.take().expect("piped stdout");
    let body = Body::from_stream(ProcessStream {
        inner: ReaderStream::with_capacity(stdout, 64 * 1024),
        _child: child,
        _permit: permit,
    });
    Ok((
        [(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "no-store")],
        body,
    )
        .into_response())
}
