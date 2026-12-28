use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Address to listen on, e.g. "0.0.0.0:8096".
    #[serde(default = "default_bind")]
    pub bind: String,
    /// Where the database and thumbnail cache are stored.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// Minutes between automatic library rescans (0 = only at startup / on demand).
    #[serde(default = "default_rescan")]
    pub rescan_minutes: u64,
    #[serde(default)]
    pub auth: Option<Auth>,
    #[serde(default)]
    pub transcode: Transcode,
    #[serde(default)]
    pub metadata: Metadata,
    #[serde(default)]
    pub intros: Intros,
    #[serde(default)]
    pub covers: Covers,
    #[serde(default, rename = "library")]
    pub libraries: Vec<Library>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Library {
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub kind: LibraryKind,
}

#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LibraryKind {
    Movies,
    Shows,
    Music,
    #[default]
    Mixed,
}

impl LibraryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LibraryKind::Movies => "movies",
            LibraryKind::Shows => "shows",
            LibraryKind::Music => "music",
            LibraryKind::Mixed => "mixed",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Auth {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Transcode {
    pub ffmpeg: String,
    pub ffprobe: String,
    /// "libx264" (software) or "h264_v4l2m2m" (Raspberry Pi 4 hardware encoder).
    pub video_encoder: String,
    /// Maximum output height for full transcodes.
    pub max_height: u32,
    pub video_bitrate_kbps: u32,
    /// Simultaneous full transcodes (CPU heavy; keep at 1 on a Pi).
    pub max_transcodes: usize,
    /// Simultaneous remux sessions (cheap: video is copied, only audio is re-encoded).
    pub max_remuxes: usize,
    /// Extra arguments inserted after the video encoder options.
    pub extra_video_args: Vec<String>,
}

impl Default for Transcode {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            video_encoder: "libx264".into(),
            max_height: 720,
            video_bitrate_kbps: 3000,
            max_transcodes: 1,
            max_remuxes: 4,
            extra_video_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Metadata {
    /// TMDB API key (v3 "API Key" or v4 "API Read Access Token"). Empty = disabled.
    pub tmdb_api_key: String,
    /// Language for titles and plots, e.g. "en-US", "fr-FR".
    pub language: String,
    // Overridable for tests / proxies.
    pub tmdb_api_url: String,
    pub tmdb_image_url: String,
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            tmdb_api_key: String::new(),
            language: "en-US".into(),
            tmdb_api_url: "https://api.themoviedb.org/3".into(),
            tmdb_image_url: "https://image.tmdb.org/t/p".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Intros {
    /// Find TV episodes' intros (for "Skip intro") by comparing the episodes' audio.
    pub detect: bool,
}

impl Default for Intros {
    fn default() -> Self {
        Self { detect: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Covers {
    /// Find covers online (MusicBrainz, then Deezer) for albums with no image of their own.
    pub fetch: bool,
    /// Ask Deezer for albums MusicBrainz doesn't have a cover for.
    pub deezer: bool,
    /// An email or web address MusicBrainz can reach you at (it asks every client for one,
    /// and may refuse clients that don't give it). Sent in the User-Agent only.
    pub contact: Option<String>,
    // Overridable for tests / proxies.
    pub musicbrainz_url: String,
    pub coverart_url: String,
    pub deezer_url: String,
}

impl Default for Covers {
    fn default() -> Self {
        Self {
            fetch: true,
            deezer: true,
            contact: None,
            musicbrainz_url: "https://musicbrainz.org".into(),
            coverart_url: "https://coverartarchive.org".into(),
            deezer_url: "https://api.deezer.com".into(),
        }
    }
}

fn default_bind() -> String {
    "0.0.0.0:8096".into()
}
fn default_data_dir() -> PathBuf {
    "./data".into()
}
fn default_rescan() -> u64 {
    30
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| {
            format!(
                "could not read config file {} (copy config.example.toml to get started)",
                path.display()
            )
        })?;
        let cfg: Config = toml::from_str(&text)
            .with_context(|| format!("invalid config file {}", path.display()))?;
        let mut names = std::collections::HashSet::new();
        for lib in &cfg.libraries {
            if !names.insert(lib.name.as_str()) {
                anyhow::bail!("duplicate library name {:?}", lib.name);
            }
        }
        if cfg.libraries.is_empty() {
            tracing::warn!("no [[library]] entries configured; nothing will be scanned");
        }
        Ok(cfg)
    }

    pub fn library(&self, name: &str) -> Option<&Library> {
        self.libraries.iter().find(|l| l.name == name)
    }
}
