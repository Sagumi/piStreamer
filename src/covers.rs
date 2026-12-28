//! Album covers from the internet, for albums with no image of their own (no cover.jpg,
//! folder.jpg… next to the tracks and no art inside the files).
//!
//! After a scan, in the background, each such album is looked up once on MusicBrainz;
//! a match's cover comes from the Cover Art Archive. Albums MusicBrainz doesn't have, or
//! has no cover for, are looked up on Deezer. The image is downloaded right away into
//! `data_dir/meta/covers/`, and the answer is kept in `album_cover`, "not found" included
//! (asked again after 30 days). MusicBrainz allows one request a second; this stays below.

use crate::config;
use crate::db::{now, Media};
use crate::search::fold;
use crate::AppState;
use anyhow::{Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

const RETRY_SECS: i64 = 30 * 24 * 3600;
/// MusicBrainz's limit is one request a second per client.
const MUSICBRAINZ_GAP: Duration = Duration::from_millis(1100);
/// How long to wait before asking MusicBrainz again after an HTTP 503 ("slow down").
const MUSICBRAINZ_BUSY_WAIT: Duration = Duration::from_secs(5);

/// A service answered with an error status.
#[derive(Debug)]
struct HttpStatus {
    url: String,
    code: u16,
}

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} answered HTTP {}", self.url, self.code)?;
        if self.code == 503 {
            write!(f, " (too many requests or busy; setting [covers] contact may help)")?;
        }
        Ok(())
    }
}

impl std::error::Error for HttpStatus {}

/// What one album's lookup came to.
enum Found {
    Cover(&'static str),
    /// Looked up everywhere: there is none.
    Nothing,
    /// Not found, but MusicBrainz couldn't be asked: try again after the next scan.
    Unsure,
}

pub struct Covers {
    client: reqwest::Client,
    musicbrainz: String,
    coverart: String,
    deezer: Option<String>,
}

/// Album titles and artists compared without case, accents, spaces or punctuation.
fn norm(s: &str) -> String {
    fold(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The `album_cover` key: the album as the library groups it (artist, then album).
fn key(artist: Option<&str>, album: &str) -> String {
    format!("{}|{}", norm(artist.unwrap_or("")), norm(album))
}

/// A quoted term for MusicBrainz's search (Lucene syntax).
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[derive(Debug, Deserialize)]
struct MbSearch {
    #[serde(default, rename = "release-groups")]
    release_groups: Vec<MbReleaseGroup>,
}

#[derive(Debug, Deserialize)]
struct MbReleaseGroup {
    id: String,
    #[serde(default)]
    score: i64,
    title: String,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<MbCredit>,
}

#[derive(Debug, Deserialize)]
struct MbCredit {
    name: String,
}

#[derive(Debug, Deserialize)]
struct DeezerSearch {
    #[serde(default)]
    data: Vec<DeezerAlbum>,
}

#[derive(Debug, Deserialize)]
struct DeezerAlbum {
    title: String,
    cover_xl: Option<String>,
    cover_big: Option<String>,
    artist: Option<DeezerArtist>,
}

#[derive(Debug, Deserialize)]
struct DeezerArtist {
    name: String,
}

/// Same artist: equal, or one contains the other ("Queen" / "Queen & David Bowie").
fn artist_matches(wanted: &str, got: &str) -> bool {
    let (w, g) = (norm(wanted), norm(got));
    w.is_empty() || (!g.is_empty() && (w == g || g.contains(&w) || w.contains(&g)))
}

/// Same album: equal, or the found one adds an edition ("Rumours (Super Deluxe)").
fn album_matches(wanted: &str, got: &str) -> bool {
    let (w, g) = (norm(wanted), norm(got));
    !w.is_empty() && (w == g || g.starts_with(&w))
}

fn best_release_group(found: Vec<MbReleaseGroup>, artist: &str, album: &str) -> Option<String> {
    let ok = |r: &MbReleaseGroup| {
        let credit: String = r.artist_credit.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" ");
        r.score >= 80 && album_matches(album, &r.title) && artist_matches(artist, &credit)
    };
    // An exact title first, then one with an edition added.
    let exact = found.iter().position(|r| ok(r) && norm(&r.title) == norm(album));
    let pos = exact.or_else(|| found.iter().position(ok))?;
    found.into_iter().nth(pos).map(|r| r.id)
}

fn best_deezer(found: Vec<DeezerAlbum>, artist: &str, album: &str) -> Option<String> {
    let ok = |a: &DeezerAlbum| {
        album_matches(album, &a.title) && a.artist.as_ref().is_some_and(|x| artist_matches(artist, &x.name))
    };
    let exact = found.iter().position(|a| ok(a) && norm(&a.title) == norm(album));
    let pos = exact.or_else(|| found.iter().position(ok))?;
    let a = found.into_iter().nth(pos)?;
    a.cover_xl.or(a.cover_big).filter(|u| !u.is_empty())
}

impl Covers {
    pub fn new(cfg: &config::Covers) -> Result<Option<Self>> {
        if !cfg.fetch {
            return Ok(None);
        }
        // MusicBrainz asks every client to name itself and give a way to reach its owner.
        let contact = cfg.contact.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or("self-hosted media server");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(format!("PiStream/{} ( {contact} )", env!("CARGO_PKG_VERSION")))
            .build()?;
        let url = |s: &str| s.trim_end_matches('/').to_string();
        Ok(Some(Self {
            client,
            musicbrainz: url(&cfg.musicbrainz_url),
            coverart: url(&cfg.coverart_url),
            deezer: cfg.deezer.then(|| url(&cfg.deezer_url)),
        }))
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str, query: &[(&str, String)]) -> Result<T> {
        let res = self.client.get(url).query(query).send().await.context("request failed")?;
        match res.status().as_u16() {
            200 => Ok(res.json().await.context("unexpected answer")?),
            code => Err(HttpStatus { url: url.to_string(), code }.into()),
        }
    }

    /// The MusicBrainz release group (the album, all editions) for this artist and album.
    async fn musicbrainz(&self, artist: &str, album: &str) -> Result<Option<String>> {
        let mut q = format!("releasegroup:{}", quoted(album));
        if !artist.is_empty() {
            q += &format!(" AND artist:{}", quoted(artist));
        }
        let url = format!("{}/ws/2/release-group/", self.musicbrainz);
        let query = [("query", q), ("fmt", "json".into()), ("limit", "10".into())];
        // Busy (503): wait a little and ask once more.
        let found: MbSearch = match self.json(&url, &query).await {
            Err(e) if e.downcast_ref::<HttpStatus>().is_some_and(|s| s.code == 503) => {
                tokio::time::sleep(MUSICBRAINZ_BUSY_WAIT).await;
                self.json(&url, &query).await?
            }
            r => r?,
        };
        Ok(best_release_group(found.release_groups, artist, album))
    }

    async fn deezer(&self, base: &str, artist: &str, album: &str) -> Result<Option<String>> {
        let mut q = format!("album:{}", quoted(album));
        if !artist.is_empty() {
            q = format!("artist:{} {q}", quoted(artist));
        }
        let found: DeezerSearch = self.json(&format!("{base}/search/album"), &[("q", q)]).await?;
        Ok(best_deezer(found.data, artist, album))
    }

    /// Downloads an image; `None` when there is none at that address (404).
    async fn image(&self, url: &str, dest: &Path) -> Result<bool> {
        let res = self.client.get(url).send().await.context("request failed")?;
        if res.status().as_u16() == 404 {
            return Ok(false);
        }
        let res = res.error_for_status()?;
        let is_image = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.starts_with("image/"));
        let bytes = res.bytes().await?;
        if !is_image || bytes.len() < 512 {
            return Ok(false);
        }
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let tmp = dest.with_extension(format!("tmp{}", std::process::id()));
        tokio::fs::write(&tmp, &bytes).await?;
        tokio::fs::rename(&tmp, dest).await?;
        Ok(true)
    }

    /// Finds and downloads one album's cover. When MusicBrainz or the Cover Art Archive
    /// fails, `musicbrainz_up` turns false (left alone until the next scan) and Deezer
    /// carries on alone; a Deezer failure is an error (stop, try again after the next scan).
    async fn find(&self, artist: &str, album: &str, dest: &Path, musicbrainz_up: &mut bool) -> Result<Found> {
        let mut sure = *musicbrainz_up;
        if *musicbrainz_up {
            let group = self.musicbrainz(artist, album).await;
            tokio::time::sleep(MUSICBRAINZ_GAP).await;
            match group {
                Ok(Some(id)) => match self.image(&format!("{}/release-group/{id}/front-500", self.coverart), dest).await {
                    Ok(true) => return Ok(Found::Cover("musicbrainz")),
                    Ok(false) => {}
                    Err(e) => {
                        warn!("Cover Art Archive failed for {album:?}, trying Deezer: {e:#}");
                        sure = false;
                    }
                },
                Ok(None) => {}
                Err(e) => {
                    warn!("MusicBrainz failed, using {} until the next scan: {e:#}", if self.deezer.is_some() { "Deezer only" } else { "nothing" });
                    *musicbrainz_up = false;
                    sure = false;
                }
            }
        }
        if let Some(base) = &self.deezer {
            if let Some(url) = self.deezer(base, artist, album).await? {
                if self.image(&url, dest).await? {
                    return Ok(Found::Cover("deezer"));
                }
            }
        }
        Ok(if sure { Found::Nothing } else { Found::Unsure })
    }
}

/// An image of its own next to the album's tracks (the same one the cards show).
fn has_image_file(track: &Path) -> bool {
    crate::thumbs::song_album_image(track).is_some()
}

fn file_name(key: &str) -> String {
    // FNV-1a: a short, stable file name for the key.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}.jpg")
}

fn covers_dir(st: &AppState) -> PathBuf {
    st.cfg.data_dir.join("meta").join("covers")
}

/// Looks up every album that has no cover of its own and wasn't looked up recently.
/// Stops at the first network problem and tries again after the next scan.
pub async fn fetch_pending(st: &AppState) -> Result<()> {
    let Some(covers) = &st.covers else { return Ok(()) };
    let cutoff = now() - RETRY_SECS;
    // One track per album, as the library groups them; and what was looked up before.
    let (albums, known): (Vec<(Option<String>, String, String)>, HashMap<String, (bool, i64)>) = st
        .db
        .call(|c| {
            let albums = c
                .prepare(
                    "SELECT artist, album, MIN(path) FROM media WHERE kind = 'track' AND album IS NOT NULL \
                     AND trim(album) != '' GROUP BY artist, album",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let known = c
                .prepare("SELECT key, file IS NOT NULL, fetched_at FROM album_cover")?
                .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((albums, known))
        })
        .await?;
    let mut todo = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (artist, album, path) in albums {
        let k = key(artist.as_deref(), &album);
        let fresh = known.get(&k).is_some_and(|&(found, at)| found || at >= cutoff);
        if !fresh && seen.insert(k.clone()) {
            todo.push((k, artist, album, path));
        }
    }
    if todo.is_empty() {
        return Ok(());
    }
    let (mut found, mut own, mut missing, mut later) = (0, 0, 0, 0);
    let mut musicbrainz_up = true;
    info!("looking up covers for {} albums", todo.len());
    for (k, artist, album, path) in todo {
        if !musicbrainz_up && covers.deezer.is_none() {
            break; // nowhere left to ask
        }
        // Albums with art of their own don't need one (it wins anyway); check again in 30 days.
        let own_art = has_image_file(Path::new(&path))
            || (st.ffprobe_ok && crate::thumbs::has_cover_art(&st.cfg.transcode.ffprobe, &path).await);
        let (source, file) = if own_art {
            own += 1;
            (Some("own"), None)
        } else {
            let name = file_name(&k);
            match covers.find(artist.as_deref().unwrap_or(""), &album, &covers_dir(st).join(&name), &mut musicbrainz_up).await {
                Ok(Found::Cover(source)) => {
                    found += 1;
                    (Some(source), Some(name))
                }
                Ok(Found::Nothing) => {
                    missing += 1;
                    (None, None)
                }
                Ok(Found::Unsure) => {
                    later += 1;
                    continue; // not saved: looked up again after the next scan
                }
                Err(e) => {
                    warn!("cover lookup for {album:?} failed, will retry after the next scan: {e:#}");
                    break;
                }
            }
        };
        st.db
            .call(move |c| {
                c.execute(
                    "INSERT OR REPLACE INTO album_cover (key, source, file, fetched_at) VALUES (?1, ?2, ?3, ?4)",
                    params![k, source, file, now()],
                )?;
                Ok(())
            })
            .await?;
    }
    info!("covers: {found} found, {missing} not found, {own} with their own art, {later} to try again after the next scan");
    Ok(())
}

/// The downloaded cover for a track's album, if there is one.
pub async fn file(st: &AppState, m: &Media) -> Option<PathBuf> {
    let k = key(m.artist.as_deref(), m.album.as_deref()?);
    let name: Option<String> = st
        .db
        .call(move |c| {
            Ok(c.query_row("SELECT file FROM album_cover WHERE key = ?1", [k], |r| r.get(0))
                .optional()?
                .flatten())
        })
        .await
        .ok()?;
    let path = covers_dir(st).join(name?);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rg(id: &str, score: i64, title: &str, artist: &str) -> MbReleaseGroup {
        MbReleaseGroup { id: id.into(), score, title: title.into(), artist_credit: vec![MbCredit { name: artist.into() }] }
    }

    #[test]
    fn picks_the_same_album_by_the_same_artist() {
        let found = vec![
            rg("tribute", 100, "Dr. Feelgood: A Tribute", "Various Artists"),
            rg("deluxe", 95, "Dr. Feelgood (Deluxe)", "Mötley Crüe"),
            rg("album", 90, "Dr. Feelgood", "Motley Crue"),
        ];
        assert_eq!(best_release_group(found, "Mötley Crüe", "Dr. Feelgood").as_deref(), Some("album"));
        let found = vec![rg("deluxe", 95, "Dr. Feelgood (Deluxe)", "Mötley Crüe")];
        assert_eq!(best_release_group(found, "Mötley Crüe", "Dr. Feelgood").as_deref(), Some("deluxe"));
        let found = vec![rg("other", 100, "Dr. Feelgood", "Dr. Feelgood")];
        assert_eq!(best_release_group(found, "Mötley Crüe", "Dr. Feelgood"), None);
        let found = vec![rg("weak", 40, "Dr. Feelgood", "Mötley Crüe")];
        assert_eq!(best_release_group(found, "Mötley Crüe", "Dr. Feelgood"), None);
    }

    #[test]
    fn deezer_needs_the_album_and_artist_too() {
        let a = |title: &str, artist: &str, cover: &str| DeezerAlbum {
            title: title.into(),
            cover_xl: Some(cover.into()),
            cover_big: None,
            artist: Some(DeezerArtist { name: artist.into() }),
        };
        let found = vec![a("Rumours Live", "Someone", "x"), a("Rumours (Super Deluxe)", "Fleetwood Mac", "deluxe"), a("Rumours", "Fleetwood Mac", "album")];
        assert_eq!(best_deezer(found, "Fleetwood Mac", "Rumours").as_deref(), Some("album"));
        assert_eq!(best_deezer(vec![a("Other", "Fleetwood Mac", "x")], "Fleetwood Mac", "Rumours"), None);
    }

    #[test]
    fn keys_ignore_case_accents_and_punctuation() {
        assert_eq!(key(Some("Mötley Crüe"), "Dr. Feelgood"), key(Some("motley crue"), "Dr Feelgood"));
        assert_ne!(key(Some("A"), "Album"), key(Some("B"), "Album"));
        assert_eq!(quoted(r#"Say "Hi" \o/"#), r#""Say \"Hi\" \\o/""#);
    }
}
