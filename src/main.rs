mod api;
mod auth;
mod config;
mod db;
mod naming;
mod probe;
mod scanner;
mod stream;
mod subs;
mod thumbs;

use anyhow::{Context, Result};
use config::Config;
use db::Db;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tracing::{info, warn};

pub struct AppState {
    pub cfg: Config,
    pub db: Db,
    pub ffmpeg_ok: bool,
    pub ffprobe_ok: bool,
    pub transcode_slots: Arc<Semaphore>,
    pub remux_slots: Arc<Semaphore>,
    pub thumb_slots: Semaphore,
    pub scanning: AtomicBool,
    pub scan_requested: Notify,
}

async fn tool_works(bin: &str) -> bool {
    tokio::process::Command::new(bin)
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pistream=info,tower_http=warn".into()),
        )
        .init();

    let config_path: PathBuf = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("PISTREAM_CONFIG").ok())
        .unwrap_or_else(|| "config.toml".into())
        .into();
    let cfg = Config::load(&config_path)?;

    std::fs::create_dir_all(cfg.data_dir.join("thumbs"))
        .with_context(|| format!("cannot create data dir {}", cfg.data_dir.display()))?;
    let db = Db::open(&cfg.data_dir.join("library.db"))?;

    let ffmpeg_ok = tool_works(&cfg.transcode.ffmpeg).await;
    let ffprobe_ok = tool_works(&cfg.transcode.ffprobe).await;
    if !ffmpeg_ok {
        warn!("ffmpeg not found: only direct play will work, no thumbnails");
    }
    if !ffprobe_ok {
        warn!("ffprobe not found: codecs/durations will not be detected");
    }

    let state = Arc::new(AppState {
        transcode_slots: Arc::new(Semaphore::new(cfg.transcode.max_transcodes.max(1))),
        remux_slots: Arc::new(Semaphore::new(cfg.transcode.max_remuxes.max(1))),
        thumb_slots: Semaphore::new(1),
        scanning: AtomicBool::new(false),
        scan_requested: Notify::new(),
        ffmpeg_ok,
        ffprobe_ok,
        db,
        cfg,
    });

    // Background scanner: once at startup, then periodically or when asked via the API.
    let scan_state = state.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = scanner::scan(scan_state.clone()).await {
                warn!("scan failed: {e:#}");
            }
            let minutes = scan_state.cfg.rescan_minutes;
            if minutes == 0 {
                scan_state.scan_requested.notified().await;
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(minutes * 60)) => {}
                    _ = scan_state.scan_requested.notified() => {}
                }
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(&state.cfg.bind)
        .await
        .with_context(|| format!("cannot listen on {}", state.cfg.bind))?;
    info!("PiStream listening on http://{}", state.cfg.bind);
    axum::serve(listener, api::router(state))
        .with_graceful_shutdown(async {
            let ctrl_c = tokio::signal::ctrl_c();
            #[cfg(unix)]
            {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("signal handler");
                tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = ctrl_c.await;
            info!("shutting down");
        })
        .await?;
    Ok(())
}
