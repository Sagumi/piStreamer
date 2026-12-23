//! HLS output for Safari / iOS, which can't play the progressive fragmented-MP4
//! streams (they require byte-range support).
//!
//! Each playback creates a *session*: ffmpeg writes fMP4 segments plus a growing
//! EVENT playlist into `data_dir/hls/<session>/`. To spare the Pi's SD card and
//! CPU, ffmpeg is paused (SIGSTOP) once it is far enough ahead of the player and
//! resumed when the player catches up; old segments are deleted. Seeking starts
//! a new session at the new offset, replacing the old one.
//!
//! The session id is 128 random bits and acts as a bearer token, so playlist and
//! segment requests don't need Basic auth (Apple's media stack doesn't reliably
//! send it). Creating a session does need auth.

use crate::api::ApiError;
use crate::stream::{self, Mode};
use crate::AppState;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{Notify, OwnedSemaphorePermit};
use tracing::{debug, info, warn};

pub const SEGMENT_SECS: u32 = 4;
/// Pause ffmpeg when this many segments are ready beyond what the player has asked for.
const AHEAD_MAX: i64 = 15;
/// Resume it when the lead drops below this.
const AHEAD_RESUME: i64 = 8;
/// Delete segments this far behind the player.
const KEEP_BEHIND: i64 = 20;
/// Players treat an unfinished (EVENT) playlist as live, and Chrome refuses to start
/// one that covers less than ~11s. Hold the first response until there is this much.
const MIN_START_SECS: f64 = 12.0;
/// Drop sessions nobody has touched for this long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);

pub struct HlsManager {
    root: PathBuf,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

struct Session {
    media_id: i64,
    dir: PathBuf,
    last_access: Mutex<Instant>,
    /// Highest segment index the player has requested.
    last_segment: AtomicI64,
    exited: AtomicBool,
    last_error: Arc<Mutex<String>>,
    stop: Notify,
}

impl Session {
    fn touch(&self) {
        *self.last_access.lock().unwrap() = Instant::now();
    }
}

fn new_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS random number generator");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn segment_index(name: &str) -> Option<i64> {
    name.strip_prefix("seg_")?.strip_suffix(".m4s")?.parse().ok()
}

#[cfg(unix)]
fn signal(pid: Option<u32>, sig: libc::c_int) {
    if let Some(pid) = pid {
        // SAFETY: plain kill(2) on our own child process.
        unsafe { libc::kill(pid as libc::pid_t, sig) };
    }
}

impl HlsManager {
    pub fn new(root: PathBuf) -> Self {
        // Leftovers from a previous run are useless.
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(&root);
        Self { root, sessions: Mutex::new(HashMap::new()) }
    }

    fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    /// How many conversions are running.
    pub fn active(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn stop(&self, id: &str) {
        if let Some(s) = self.sessions.lock().unwrap().remove(id) {
            debug!("hls session {id} stopped");
            s.stop.notify_one();
        }
    }

    pub fn stop_all(&self) {
        for (_, s) in self.sessions.lock().unwrap().drain() {
            s.stop.notify_one();
        }
    }

    /// Periodically stops sessions whose player went away without saying so.
    pub async fn reap_forever(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            let idle: Vec<String> = self
                .sessions
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, s)| s.last_access.lock().unwrap().elapsed() > IDLE_TIMEOUT)
                .map(|(id, _)| id.clone())
                .collect();
            for id in idle {
                info!("hls session {id} idle, stopping");
                self.stop(&id);
            }
        }
    }
}

/// Owns the ffmpeg process for one session: throttles it, notices when it exits,
/// and cleans up the segment folder once the session is stopped.
async fn supervise(sess: Arc<Session>, mut child: tokio::process::Child, permit: OwnedSemaphorePermit) {
    let pid = child.id();
    let mut permit = Some(permit);
    let mut paused = false;
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            status = child.wait(), if permit.is_some() => {
                sess.exited.store(true, Ordering::SeqCst);
                permit = None; // free the transcoding slot as soon as ffmpeg is done
                match status {
                    Ok(s) if s.success() => debug!("hls #{}: ffmpeg finished", sess.media_id),
                    other => warn!("hls #{}: ffmpeg exited ({other:?}): {}", sess.media_id, sess.last_error.lock().unwrap()),
                }
            }
            _ = sess.stop.notified() => break,
            _ = tick.tick(), if permit.is_some() => {
                let (newest, old) = scan_segments(&sess);
                let ahead = newest - sess.last_segment.load(Ordering::SeqCst);
                #[cfg(unix)]
                if !paused && ahead > AHEAD_MAX {
                    signal(pid, libc::SIGSTOP);
                    paused = true;
                } else if paused && ahead < AHEAD_RESUME {
                    signal(pid, libc::SIGCONT);
                    paused = false;
                }
                for f in old {
                    let _ = tokio::fs::remove_file(f).await;
                }
            }
        }
    }
    if permit.is_some() {
        #[cfg(unix)]
        if paused {
            signal(pid, libc::SIGCONT);
        }
        let _ = child.kill().await;
    }
    let _ = pid;
    let _ = tokio::fs::remove_dir_all(&sess.dir).await;
}

/// Returns the newest finished segment index and the segment files that are far
/// enough behind the player to delete.
fn scan_segments(sess: &Session) -> (i64, Vec<PathBuf>) {
    let floor = sess.last_segment.load(Ordering::SeqCst) - KEEP_BEHIND;
    let mut newest = -1;
    let mut old = Vec::new();
    for e in std::fs::read_dir(&sess.dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        if let Some(i) = segment_index(&name.to_string_lossy()) {
            newest = newest.max(i);
            if i < floor {
                old.push(e.path());
            }
        }
    }
    (newest, old)
}

#[derive(Deserialize)]
pub struct CreateQuery {
    mode: Option<Mode>,
    start: Option<f64>,
    /// Session this one replaces (the player seeked); stopped first to free its slot.
    replace: Option<String>,
    /// Which audio track to play (`index` from the media details); the first by default.
    audio: Option<usize>,
}

/// POST /api/media/{id}/hls → { session, playlist }
pub async fn create(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(q): Query<CreateQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !st.ffmpeg_ok {
        return Err(ApiError::Bad("ffmpeg is not installed on the server".into()));
    }
    if let Some(old) = &q.replace {
        st.hls.stop(old);
    }
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
    let audio_only = stream::is_audio_only(&m);
    let mode = match q.mode.unwrap_or(Mode::Transcode) {
        Mode::Direct => Mode::Remux,
        other => other,
    };
    let start = q.start.unwrap_or(0.0).max(0.0);
    let permit = stream::acquire_slot(&st, mode, audio_only).await?;

    let sid = new_id();
    let dir = st.hls.root.join(&sid);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| ApiError::Internal(e.into()))?;

    let tc = &st.cfg.transcode;
    let mut args = stream::input_args(start, &m.path);
    if audio_only {
        args.extend(["-map", "0:a:0", "-vn"].map(String::from));
    } else {
        args.extend(stream::video_args(tc, &m, mode, true, q.audio.unwrap_or(0)));
    }
    args.extend(["-c:a", "aac", "-ac", "2", "-b:a", "160k"].map(String::from));
    args.extend([
        "-f".into(), "hls".into(),
        "-hls_time".into(), SEGMENT_SECS.to_string(),
        "-hls_list_size".into(), "0".into(),
        "-hls_playlist_type".into(), "event".into(),
        "-hls_segment_type".into(), "fmp4".into(),
        "-hls_fmp4_init_filename".into(), "init.mp4".into(),
        "-hls_flags".into(), "independent_segments+temp_file".into(),
        "-start_number".into(), "0".into(),
        "-hls_segment_filename".into(), dir.join("seg_%05d.m4s").to_string_lossy().into_owned(),
        dir.join("index.m3u8").to_string_lossy().into_owned(),
    ]);

    info!("HLS {mode:?} #{id} from {start:.0}s, audio track {}: {}", q.audio.unwrap_or(0), m.filename);
    let mut child = Command::new(&tc.ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("failed to start ffmpeg: {e}")))?;
    let last_error = stream::log_stderr(&mut child, format!("hls #{id}"));

    let sess = Arc::new(Session {
        media_id: id,
        dir,
        last_access: Mutex::new(Instant::now()),
        last_segment: AtomicI64::new(-1),
        exited: AtomicBool::new(false),
        last_error,
        stop: Notify::new(),
    });
    st.hls.sessions.lock().unwrap().insert(sid.clone(), sess.clone());
    tokio::spawn(supervise(sess, child, permit));

    Ok(Json(json!({
        "session": sid,
        "playlist": format!("/api/hls/{sid}/index.m3u8"),
        "start": start,
    })))
}

fn playlist_secs(text: &str) -> f64 {
    text.lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .filter_map(|v| v.split(',').next()?.trim().parse::<f64>().ok())
        .sum()
}

/// GET /api/hls/{sid}/index.m3u8. Waits until there is enough to play so the player
/// doesn't get a playlist too short to start, and tells it to start at the beginning
/// (an EVENT playlist would otherwise start near its live edge).
pub async fn playlist(State(st): State<Arc<AppState>>, Path(sid): Path<String>) -> Result<Response, ApiError> {
    let sess = st.hls.get(&sid).ok_or(ApiError::NotFound)?;
    sess.touch();
    let path = sess.dir.join("index.m3u8");
    let deadline = Instant::now() + Duration::from_secs(45);
    let text = loop {
        match tokio::fs::read_to_string(&path).await {
            Ok(t) if t.contains("#EXT-X-ENDLIST") || playlist_secs(&t) >= MIN_START_SECS => break t,
            _ if sess.exited.load(Ordering::SeqCst) || Instant::now() > deadline => {
                let err = sess.last_error.lock().unwrap().clone();
                return Err(ApiError::Busy(format!("transcoder failed to start: {err}")));
            }
            _ => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    };
    let text = text.replacen("#EXTM3U\n", "#EXTM3U\n#EXT-X-START:TIME-OFFSET=0,PRECISE=YES\n", 1);
    Ok((
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl"), (header::CACHE_CONTROL, "no-store")],
        text,
    )
        .into_response())
}

/// GET /api/hls/{sid}/{file}: init.mp4 or seg_NNNNN.m4s
pub async fn segment(
    State(st): State<Arc<AppState>>,
    Path((sid, file)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let sess = st.hls.get(&sid).ok_or(ApiError::NotFound)?;
    let index = segment_index(&file);
    if file != "init.mp4" && index.is_none() {
        return Err(ApiError::NotFound);
    }
    sess.touch();
    if let Some(i) = index {
        sess.last_segment.fetch_max(i, Ordering::SeqCst);
    }
    // The playlist only lists finished segments, but a player may run slightly ahead.
    let path = sess.dir.join(&file);
    let deadline = Instant::now() + Duration::from_secs(20);
    let bytes = loop {
        match tokio::fs::read(&path).await {
            Ok(b) => break b,
            Err(_) if !sess.exited.load(Ordering::SeqCst) && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(200)).await
            }
            Err(_) => return Err(ApiError::NotFound),
        }
    };
    Ok(([(header::CONTENT_TYPE, "video/mp4"), (header::CACHE_CONTROL, "no-store")], bytes).into_response())
}

/// POST /api/hls/{sid}/stop
pub async fn stop(State(st): State<Arc<AppState>>, Path(sid): Path<String>) -> impl IntoResponse {
    st.hls.stop(&sid);
    axum::http::StatusCode::NO_CONTENT
}
