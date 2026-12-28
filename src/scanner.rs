//! Walks library folders, keeps the database in sync and probes new files.

use crate::config::Library;
use crate::db::now;
use crate::{naming, probe, AppState};
use anyhow::Result;
use rusqlite::params;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tracing::{info, warn};

struct FileInfo {
    path: PathBuf,
    size: i64,
    mtime: i64,
}

fn walk(lib: &Library) -> Vec<FileInfo> {
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(&lib.path).follow_links(true) {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                warn!("scan: {e}");
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy();
        if name.starts_with('.') || !entry.file_type().is_file() || !naming::is_media(entry.path()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push(FileInfo { path: entry.path().to_path_buf(), size: meta.len() as i64, mtime });
    }
    out
}

/// Clears the "scanning" flag even if the scan errors out.
struct ScanGuard<'a>(&'a AppState);
impl Drop for ScanGuard<'_> {
    fn drop(&mut self) {
        self.0.scanning.store(false, Ordering::SeqCst);
    }
}

pub async fn scan(state: Arc<AppState>) -> Result<()> {
    if state.scanning.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let _guard = ScanGuard(&state);
    let started = std::time::Instant::now();

    // Forget libraries that were removed from the config.
    let configured: Vec<String> = state.cfg.libraries.iter().map(|l| l.name.clone()).collect();
    state
        .db
        .call(move |c| {
            let existing: Vec<String> = c
                .prepare("SELECT DISTINCT library FROM media")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for lib in existing.iter().filter(|l| !configured.contains(l)) {
                c.execute("DELETE FROM media WHERE library = ?1", [lib])?;
                info!("removed library {lib:?} from database");
            }
            Ok(())
        })
        .await?;

    for lib in state.cfg.libraries.clone() {
        if !lib.path.is_dir() {
            // Don't wipe the library when e.g. a USB drive isn't mounted.
            warn!("library {:?}: {} is not a directory, skipping", lib.name, lib.path.display());
            continue;
        }
        let lib_name = lib.name.clone();
        let lib2 = lib.clone();
        let files = tokio::task::spawn_blocking(move || walk(&lib2)).await?;
        let (added, updated, removed) = state
            .db
            .call(move |c| {
                let tx = c.transaction()?;
                let mut existing: HashMap<String, (i64, i64, i64)> = tx
                    .prepare("SELECT path, id, size, mtime FROM media WHERE library = ?1")?
                    .query_map([&lib.name], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
                    .collect::<rusqlite::Result<_>>()?;
                let (mut added, mut updated) = (0, 0);
                for f in &files {
                    let path_str = f.path.to_string_lossy().into_owned();
                    let prev = existing.remove(&path_str);
                    if matches!(prev, Some((_, s, m)) if s == f.size && m == f.mtime) {
                        continue;
                    }
                    let p = naming::parse(&f.path, &lib.path, lib.kind);
                    let ext = naming::extension(&f.path);
                    match prev {
                        Some((id, _, _)) => {
                            tx.execute(
                                "UPDATE media SET kind=?2, title=?3, show=?4, season=?5, episode=?6, \
                                 artist=?7, album=?8, track=?9, year=?10, size=?11, mtime=?12, \
                                 container=?13, probed=0, meta_key=NULL, episode_end=?14, \
                                 album_full=?8, disc_no=?15, disc=?15, disc_name=NULL WHERE id=?1",
                                params![id, p.kind, p.title, p.show, p.season, p.episode, p.artist,
                                        p.album, p.track, p.year, f.size, f.mtime, ext, p.episode_end, p.disc],
                            )?;
                            updated += 1;
                        }
                        None => {
                            tx.execute(
                                "INSERT INTO media (library, kind, path, title, show, season, episode, \
                                 artist, album, track, year, size, mtime, container, added_at, episode_end, \
                                 album_full, disc_no, disc) \
                                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?9,?17,?17)",
                                params![lib.name, p.kind, path_str, p.title, p.show, p.season,
                                        p.episode, p.artist, p.album, p.track, p.year, f.size,
                                        f.mtime, ext, now(), p.episode_end, p.disc],
                            )?;
                            added += 1;
                        }
                    }
                }
                let removed = existing.len();
                for (_, (id, _, _)) in existing {
                    tx.execute("DELETE FROM media WHERE id = ?1", [id])?;
                }
                tx.commit()?;
                Ok((added, updated, removed))
            })
            .await?;
        if added + updated + removed > 0 {
            info!("library {lib_name:?}: {added} added, {updated} changed, {removed} removed");
        }
    }

    assign_meta_keys(&state).await?;
    if state.ffprobe_ok {
        probe_pending(&state).await?;
    }
    merge_parts(&state).await?;
    if let Err(e) = crate::metadata::fetch_pending(&state).await {
        warn!("metadata: {e:#}");
    }
    info!("scan finished in {:.1}s", started.elapsed().as_secs_f64());
    state.intros_requested.notify_one();
    state.covers_requested.notify_one();
    Ok(())
}

/// Gives every new or changed movie/episode the key that links it to online metadata.
async fn assign_meta_keys(state: &AppState) -> Result<()> {
    state
        .db
        .call(|c| {
            let rows: Vec<(i64, String, String, Option<String>, Option<i64>, String)> = c
                .prepare("SELECT id, kind, title, show, year, path FROM media WHERE meta_key IS NULL AND kind != 'track'")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let tx = c.transaction()?;
            for (id, kind, title, show, year, path) in rows {
                let key = naming::meta_key(&kind, &title, show.as_deref(), year, std::path::Path::new(&path));
                tx.execute("UPDATE media SET meta_key = ?2 WHERE id = ?1", params![id, key])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
}

async fn probe_pending(state: &AppState) -> Result<()> {
    let pending: Vec<(i64, String, String, String)> = state
        .db
        .call(|c| {
            Ok(c.prepare("SELECT id, path, kind, library FROM media WHERE probed = 0")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    if pending.is_empty() {
        return Ok(());
    }
    info!("probing {} new files", pending.len());
    for (i, (id, path, kind, library)) in pending.into_iter().enumerate() {
        let folder_artist = state
            .cfg
            .library(&library)
            .and_then(|l| naming::folder_artist(std::path::Path::new(&path), &l.path));
        let info = match probe::probe(&state.cfg.transcode.ffprobe, &path).await {
            Ok(i) => i,
            Err(e) => {
                warn!("probe {path}: {e:#}");
                probe::ProbeInfo::default()
            }
        };
        state
            .db
            .call(move |c| {
                c.execute(
                    "UPDATE media SET duration=?2, video_codec=?3, audio_codec=?4, width=?5, \
                     height=?6, probed=1 WHERE id=?1",
                    params![id, info.duration, info.video_codec, info.audio_codec, info.width, info.height],
                )?;
                if kind == "track" {
                    let tag = |k: &str| info.tags.get(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                    // "3" or "3/12"
                    let number = |k: &str| -> Option<i64> { tag(k).and_then(|t| t.split('/').next().and_then(|n| n.trim().parse().ok())) };
                    let track = number("track");
                    let disc = number("disc").filter(|&d| d > 0);
                    // The album's artist: its tag, else the Artist/Album folder it's filed in,
                    // else the song's own artist (so a compilation's songs stay one album).
                    let album_artist = tag("album_artist").or(folder_artist).or(tag("artist"));
                    c.execute(
                        "UPDATE media SET title=COALESCE(?2, title), \
                         artist=COALESCE(?3, artist), album_full=COALESCE(?4, album_full), \
                         track=COALESCE(?5, track), track_artist=?6, disc_no=COALESCE(?7, disc_no) WHERE id=?1",
                        params![id, tag("title"), album_artist, tag("album"), track, tag("artist"), disc],
                    )?;
                }
                Ok(())
            })
            .await?;
        if (i + 1) % 50 == 0 {
            info!("probed {} files", i + 1);
        }
    }
    Ok(())
}

/// One album in several parts, shown as one: "X (Disc 1)" and "X (Disc 2)" by the same artist
/// become album "X" with discs 1 and 2 ("Disc 1", "Disc 2" on the album's page). A single
/// "X (Part 2)" with no other part keeps its whole title. Albums whose parts are CD1/CD2
/// folders or disc tags already share a title: they keep that disc number.
async fn merge_parts(state: &AppState) -> Result<()> {
    type Row = (i64, String, Option<String>, Option<String>, Option<i64>, Option<String>, Option<i64>, Option<String>);
    let changed = state
        .db
        .call(|c| {
            let rows: Vec<Row> = c
                .prepare("SELECT id, library, artist, album_full, disc_no, album, disc, disc_name FROM media WHERE kind = 'track'")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let key = |lib: &str, artist: &Option<String>, title: &str| {
                format!("{lib}\0{}\0{}", artist.as_deref().unwrap_or(""), crate::search::fold(title.trim()))
            };
            // The parts each album has, by its title without the part.
            let mut parts: HashMap<String, (String, std::collections::HashSet<i64>)> = HashMap::new();
            for (_, lib, artist, full, ..) in &rows {
                if let Some((base, n, _)) = full.as_deref().and_then(naming::album_part) {
                    parts.entry(key(lib, artist, &base)).or_insert_with(|| (base, Default::default())).1.insert(n);
                }
            }
            let tx = c.transaction()?;
            let mut changed = 0;
            for (id, lib, artist, full, disc_no, album, disc, disc_name) in rows {
                let Some(full) = full else { continue };
                let split = naming::album_part(&full);
                let k = key(&lib, &artist, split.as_ref().map_or(full.as_str(), |s| s.0.as_str()));
                let want = match parts.get(&k).filter(|(_, ns)| ns.len() >= 2) {
                    Some((base, _)) => match split {
                        Some((_, n, label)) => (Some(base.clone()), Some(n), Some(label)),
                        // "X" next to "X (Disc 2)"…: first, under its own title.
                        None => (Some(base.clone()), Some(0), Some(full.clone())),
                    },
                    None => (Some(full.clone()), disc_no, None),
                };
                if want != (album, disc, disc_name) {
                    tx.execute("UPDATE media SET album = ?2, disc = ?3, disc_name = ?4 WHERE id = ?1", params![id, want.0, want.1, want.2])?;
                    changed += 1;
                }
            }
            tx.commit()?;
            Ok(changed)
        })
        .await?;
    if changed > 0 {
        info!("albums in parts: {changed} songs regrouped");
    }
    Ok(())
}
