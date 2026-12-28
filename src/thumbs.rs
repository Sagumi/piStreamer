//! Artwork: sidecar images (poster.jpg, cover.jpg, ...), TMDB art, a frame grabbed by
//! ffmpeg (or a song's embedded cover), or an album cover found online (covers.rs).

use crate::api::ApiError;
use crate::db::Media;
use crate::{covers, metadata, AppState};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use serde::Deserialize;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tower::ServiceExt;
use tower_http::services::ServeFile;

#[derive(Deserialize)]
pub struct ThumbQuery {
    /// Prefer the show / album artwork over the per-file image.
    #[serde(default)]
    poster: bool,
    /// Landscape artwork for wide (16:9) cards such as "Continue watching".
    #[serde(default)]
    wide: bool,
}

const IMG_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// The image files in a folder, by lowercase name ("Folder.JPG" is found as "folder.jpg").
fn images_in(dir: &FsPath) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let ext = name.rsplit_once('.')?.1;
            (IMG_EXTS.contains(&ext) && e.path().is_file()).then(|| (name, e.path()))
        })
        .collect();
    found.sort(); // the same choice every time
    found
}

/// The first of `names` (without extension, any case) that exists in `dir` as an image.
fn first_existing(dir: &FsPath, names: &[String]) -> Option<PathBuf> {
    let images = images_in(dir);
    names.iter().find_map(|name| {
        let name = name.to_lowercase();
        IMG_EXTS.iter().find_map(|ext| {
            let wanted = format!("{name}.{ext}");
            images.iter().find(|(n, _)| *n == wanted).map(|(_, p)| p.clone())
        })
    })
}

/// The image of a song's album: in its folder, or for a song in a CD1-like folder, the
/// album's folder above it.
pub fn song_album_image(song: &FsPath) -> Option<PathBuf> {
    let dir = song.parent()?;
    album_image(dir).or_else(|| {
        let name = dir.file_name()?.to_string_lossy();
        crate::naming::disc_dir(&name).and_then(|_| album_image(dir.parent()?))
    })
}

/// An album's own image in its folder, any case: cover, folder, front, album or poster;
/// then Windows Media Player's AlbumArt…Large / AlbumArtSmall; then the folder's only image.
pub fn album_image(dir: &FsPath) -> Option<PathBuf> {
    let names: Vec<String> = ["cover", "folder", "front", "album", "poster"].iter().map(|s| s.to_string()).collect();
    if let Some(p) = first_existing(dir, &names) {
        return Some(p);
    }
    let images = images_in(dir);
    let wmp = |small: bool| {
        images.iter().find(|(n, _)| {
            let stem = n.rsplit_once('.').map_or(n.as_str(), |s| s.0);
            if small { stem == "albumartsmall" } else { stem.starts_with("albumart") && stem.ends_with("large") }
        })
    };
    if let Some((_, p)) = wmp(false).or_else(|| wmp(true)) {
        return Some(p.clone());
    }
    match images.as_slice() {
        [(_, only)] => Some(only.clone()),
        _ => None,
    }
}

/// Landscape images next to a movie: `Movie-fanart.jpg`, `fanart.jpg`, `backdrop.jpg`…
fn sidecar_wide(m: &Media) -> Option<PathBuf> {
    let path = FsPath::new(&m.path);
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let names = [format!("{stem}-fanart"), format!("{stem}-backdrop"), "fanart".into(), "backdrop".into(), "background".into(), "art".into()];
    first_existing(dir, &names)
}

fn sidecar(m: &Media, poster: bool) -> Option<PathBuf> {
    let path = FsPath::new(&m.path);
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let generic = s(&["poster", "folder", "cover", "front"]);
    match m.kind.as_str() {
        "track" => song_album_image(path),
        "episode" | "video" if poster => {
            // Show posters usually live in the show folder, one level above "Season N".
            first_existing(dir, &generic).or_else(|| first_existing(dir.parent()?, &generic))
        }
        "episode" | "video" => first_existing(dir, &[stem.clone(), format!("{stem}-thumb")]),
        _ => first_existing(dir, &[stem.clone(), format!("{stem}-poster")])
            .or_else(|| first_existing(dir, &generic)),
    }
}

pub async fn thumb(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(q): Query<ThumbQuery>,
    req: Request,
) -> Result<Response, ApiError> {
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;

    // Wide cards want landscape art: for a movie that's a fanart/backdrop image you
    // provided, the TMDB backdrop, or a frame from the film; never the tall poster,
    // which would be cropped to a strip. (Episode images are already landscape.)
    if q.wide && m.kind == "movie" {
        let mut file = sidecar_wide(&m);
        if file.is_none() {
            file = metadata::image(&st, m.meta_key.clone(), metadata::Image::Backdrop).await;
        }
        if file.is_none() {
            file = generate(&st, &m).await;
        }
        if let Some(f) = file {
            return serve_image(f, req).await;
        }
        // Nothing landscape available: fall through to the poster (the page fits it).
    }

    // 1. Images you put next to your files always win.
    // 2. TMDB artwork: the movie poster, or the show poster for a show card.
    //    (Single episodes keep a frame from the episode itself.)
    // 3. A frame grabbed from the video / embedded cover art.
    // 4. For a song: its album's cover found online.
    let wants_tmdb_poster = m.kind == "movie" || (q.poster && m.kind != "track");
    let mut file = sidecar(&m, q.poster);
    if file.is_none() && wants_tmdb_poster {
        file = metadata::image(&st, m.meta_key.clone(), metadata::Image::Poster).await;
    }
    if file.is_none() {
        file = generate(&st, &m).await;
    }
    if file.is_none() && m.is_audio() {
        file = covers::file(&st, &m).await;
    }
    let file = file.ok_or(ApiError::NotFound)?;
    serve_image(file, req).await
}

/// GET /api/media/{id}/backdrop: wide TMDB background art (404 if none).
pub async fn backdrop(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    req: Request,
) -> Result<Response, ApiError> {
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
    let file = metadata::image(&st, m.meta_key.clone(), metadata::Image::Backdrop)
        .await
        .ok_or(ApiError::NotFound)?;
    serve_image(file, req).await
}

/// GET /api/photo/{name}: a cast or crew member's photo (see `metadata::People`).
pub async fn photo(
    State(st): State<Arc<AppState>>,
    Path(name): Path<String>,
    req: Request,
) -> Result<Response, ApiError> {
    let file = metadata::photo(&st, &name).await.ok_or(ApiError::NotFound)?;
    let Ok(mut res) = ServeFile::new(file).oneshot(req).await;
    // TMDB gives every new picture a new file name: this one never changes.
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=2592000, immutable"));
    Ok(res.map(Body::new))
}

async fn serve_image(file: PathBuf, req: Request) -> Result<Response, ApiError> {
    let Ok(mut res) = ServeFile::new(file).oneshot(req).await;
    // Short cache: the best available image can change (e.g. TMDB match arrives later).
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    Ok(res.map(Body::new))
}

/// Grabs a frame (video) or the embedded cover (audio), cached on disk.
async fn generate(st: &AppState, m: &Media) -> Option<PathBuf> {
    let dir = st.cfg.data_dir.join("thumbs");
    // "v2": representative-frame grabs (older caches used a single arbitrary frame).
    let out = dir.join(format!("{}-{}-v2.jpg", m.id, m.mtime));
    let failed = dir.join(format!("{}-{}-v2.none", m.id, m.mtime));
    if out.is_file() {
        return Some(out);
    }
    if failed.exists() || !st.ffmpeg_ok {
        return None;
    }

    // One at a time: a page full of posters must not spawn 50 ffmpegs on a Pi.
    let _permit = st.thumb_slots.acquire().await.ok()?;
    if out.is_file() {
        return Some(out);
    }

    let mut cmd = Command::new(&st.cfg.transcode.ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    if m.is_audio() {
        // Only audio files with embedded cover art have a video stream to grab.
        if m.video_codec.is_none() && !has_cover_art(&st.cfg.transcode.ffprobe, &m.path).await {
            let _ = tokio::fs::write(&failed, b"").await;
            return None;
        }
        cmd.arg("-i").arg(&m.path).args(["-an", "-frames:v", "1", "-vf", "scale=300:-2"]);
    } else {
        // Past opening titles, then let ffmpeg's `thumbnail` filter pick the most
        // representative of ~50 frames (avoids black, blurry and transition frames).
        let at = m.duration.map_or(60.0, |d| (d * 0.25).clamp(0.0, 1200.0));
        cmd.args(["-ss", &format!("{at:.1}")])
            .arg("-i")
            .arg(&m.path)
            .args(["-an", "-sn", "-frames:v", "1", "-vf", "thumbnail=50,scale=480:-2"]);
    }
    cmd.args(["-q:v", "4"]).arg(&out).kill_on_drop(true);

    let ok = matches!(
        tokio::time::timeout(Duration::from_secs(30), cmd.status()).await,
        Ok(Ok(s)) if s.success()
    ) && out.is_file();
    if ok {
        Some(out)
    } else {
        let _ = tokio::fs::remove_file(&out).await;
        let _ = tokio::fs::write(&failed, b"").await;
        None
    }
}

pub async fn has_cover_art(ffprobe: &str, path: &str) -> bool {
    let out = Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(path)
        .kill_on_drop(true)
        .output();
    matches!(tokio::time::timeout(Duration::from_secs(10), out).await,
             Ok(Ok(o)) if o.status.success() && !o.stdout.trim_ascii().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[&str]) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pistream-art-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        dir
    }

    fn pick(files: &[&str]) -> Option<String> {
        let dir = folder(files);
        let got = album_image(&dir).map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        let _ = std::fs::remove_dir_all(&dir);
        got
    }

    #[test]
    fn finds_album_art_whatever_its_case_or_name() {
        assert_eq!(pick(&["01 a.mp3", "Folder.jpg"]).as_deref(), Some("Folder.jpg"));
        assert_eq!(pick(&["01 a.mp3", "COVER.JPG", "back.jpg"]).as_deref(), Some("COVER.JPG"));
        assert_eq!(pick(&["01 a.mp3", "folder.jpg", "cover.png"]).as_deref(), Some("cover.png")); // cover first
        assert_eq!(pick(&["01 a.flac", "album.jpg"]).as_deref(), Some("album.jpg"));
        assert_eq!(
            pick(&["a.wma", "AlbumArtSmall.jpg", "AlbumArt_{1234-ABCD}_Large.jpg", "AlbumArt_{1234-ABCD}_Small.jpg"]).as_deref(),
            Some("AlbumArt_{1234-ABCD}_Large.jpg")
        );
        assert_eq!(pick(&["a.wma", "AlbumArtSmall.jpg", "x.png"]).as_deref(), Some("AlbumArtSmall.jpg"));
        assert_eq!(pick(&["01 a.mp3", "Tiësto - Elements of Life.jpg"]).as_deref(), Some("Tiësto - Elements of Life.jpg"));
        assert_eq!(pick(&["01 a.mp3", "scan1.jpg", "scan2.jpg"]), None); // which one? none
        assert_eq!(pick(&["01 a.mp3", "notes.txt"]), None);
    }
}
