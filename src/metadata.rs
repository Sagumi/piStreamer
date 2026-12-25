//! Online metadata from TMDB (The Movie Database): posters, backdrops, plots, ratings.
//!
//! Every movie and every show gets a `meta_key` at scan time (see `naming::meta_key`).
//! After a scan, each key without metadata is looked up once and the answer is cached
//! in the `metadata` table, including "not found" (retried after 30 days).
//! The director (or a show's creators) and top-billed cast come from a second request
//! per title, made once (`metadata.people`); their photos are downloaded when first shown.
//! Episode names come from one request per season of each matched show (`tv_episode`),
//! by season and episode number. A season is asked again when a file without a name was
//! added since, and at most daily while one of its episodes still has no name (a show
//! still airing).
//! Images are downloaded the first time they're shown and kept in `data_dir/meta/`.

use crate::config;
use crate::db::now;
use crate::AppState;
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use tracing::{info, warn};

const RETRY_NOT_FOUND_SECS: i64 = 30 * 24 * 3600;
/// How many cast members to keep, in billing order (TMDB's own page shows about this many).
const TOP_CAST: usize = 10;
/// How long before a season with unnamed episodes is asked again.
const RETRY_SEASON_SECS: i64 = 24 * 3600;

pub struct Tmdb {
    client: reqwest::Client,
    key: String,
    api: String,
    images: String,
    language: String,
}

#[derive(Debug, Deserialize)]
struct SearchResults {
    #[serde(default)]
    results: Vec<Item>,
}

/// The fields shared by TMDB search results and the /movie and /tv detail endpoints.
#[derive(Debug, Deserialize)]
struct Item {
    id: i64,
    title: Option<String>,
    name: Option<String>,
    original_title: Option<String>,
    original_name: Option<String>,
    overview: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    vote_average: Option<f64>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
}

impl Item {
    fn title(&self) -> Option<&str> {
        self.title.as_deref().or(self.name.as_deref())
    }
    fn year(&self) -> Option<i64> {
        self.release_date.as_deref().or(self.first_air_date.as_deref())?.get(..4)?.parse().ok()
    }
}

/// The part of /tv/{id}/season/{n} used for episode names.
#[derive(Debug, Deserialize)]
struct Season {
    #[serde(default)]
    episodes: Vec<EpisodeEntry>,
}

#[derive(Debug, Deserialize)]
struct EpisodeEntry {
    episode_number: i64,
    name: Option<String>,
}

/// TMDB's placeholder names for episodes nobody has named yet ("Episode 3", "Épisode 3",
/// "TBA"): not worth replacing the file's own title with.
fn real_episode_name(name: Option<String>) -> Option<String> {
    static PLACEHOLDER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:(?:episode|épisode|episodio|episódio|folge|aflevering|afsnit|avsnitt|jakso|odcinek|epizoda|серия|эпизод|第)\s*\d+(?:\s*話)?|\d+|tba|tbd|n/?a)$").unwrap()
    });
    let name = name?.trim().to_string();
    (!name.is_empty() && !PLACEHOLDER.is_match(&name)).then_some(name)
}

/// The parts of /movie/{id} and /tv/{id}?append_to_response=credits used for `People` and genres.
#[derive(Debug, Deserialize)]
struct Details {
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(default)]
    created_by: Vec<Named>,
    #[serde(default)]
    credits: Credits,
}

#[derive(Debug, Default, Deserialize)]
struct Credits {
    #[serde(default)]
    cast: Vec<CastEntry>,
    #[serde(default)]
    crew: Vec<CrewEntry>,
}

#[derive(Debug, Deserialize)]
struct Genre {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Named {
    id: Option<i64>,
    name: String,
    profile_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CastEntry {
    id: Option<i64>,
    name: String,
    character: Option<String>,
    order: Option<i64>,
    profile_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CrewEntry {
    id: Option<i64>,
    name: String,
    job: Option<String>,
    profile_path: Option<String>,
}

/// Who made it and who is in it; stored as JSON in `metadata.people`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct People {
    #[serde(default)]
    pub directors: Vec<Person>,
    /// A show's creators (shows have no single director).
    #[serde(default)]
    pub creators: Vec<Person>,
    #[serde(default)]
    pub cast: Vec<Role>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Person {
    /// TMDB's person id, for a link to their page.
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    /// Stored: TMDB's file name. Sent to clients: the server URL for it (see `get`).
    pub photo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Role {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    pub character: Option<String>,
    pub photo: Option<String>,
}

/// TMDB's profile_path ("/abc.jpg") as a bare file name, if it looks like one.
fn photo_name(path: Option<String>) -> Option<String> {
    let name = path?.trim_start_matches('/').to_string();
    valid_photo(&name).then_some(name)
}

/// Only plain file names: they become a path under `data_dir` and part of a TMDB URL.
pub fn valid_photo(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    !stem.is_empty()
        && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

/// The server URL clients load a photo from.
fn photo_url(name: Option<String>) -> Option<String> {
    name.map(|n| format!("/api/photo/{n}"))
}

impl People {
    fn with_urls(mut self) -> Self {
        for p in self.directors.iter_mut().chain(self.creators.iter_mut()) {
            p.photo = photo_url(p.photo.take());
        }
        for r in &mut self.cast {
            r.photo = photo_url(r.photo.take());
        }
        self
    }
}

impl Details {
    /// TMDB's genre names, in TMDB's order, in the configured language.
    fn genre_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for g in &self.genres {
            let n = g.name.trim();
            if !n.is_empty() && !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        }
        names
    }
}

impl From<Details> for People {
    fn from(d: Details) -> Self {
        let mut cast = d.credits.cast;
        cast.sort_by_key(|c| c.order.unwrap_or(i64::MAX)); // stable: TMDB's order otherwise
        let mut directors: Vec<Person> = Vec::new();
        for c in d.credits.crew {
            if c.job.as_deref() == Some("Director") && !directors.iter().any(|p| p.name == c.name) {
                directors.push(Person { id: c.id, name: c.name, photo: photo_name(c.profile_path) });
            }
        }
        People {
            directors,
            creators: d.created_by.into_iter().map(|p| Person { id: p.id, name: p.name, photo: photo_name(p.profile_path) }).collect(),
            cast: cast
                .into_iter()
                .take(TOP_CAST)
                .map(|c| Role {
                    id: c.id,
                    name: c.name,
                    character: c.character.filter(|s| !s.trim().is_empty()),
                    photo: photo_name(c.profile_path),
                })
                .collect(),
        }
    }
}

/// What the API returns for an item's metadata.
#[derive(Debug, Clone, Serialize)]
pub struct Meta {
    pub tmdb_id: i64,
    pub media_type: String,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub year: Option<i64>,
    pub rating: Option<f64>,
    pub has_backdrop: bool,
    pub url: String,
    #[serde(flatten)]
    pub people: People,
}

/// The lookup a `meta_key` describes.
enum Query<'a> {
    ById { media_type: &'a str, id: i64 },
    Movie { title: &'a str, year: Option<i64> },
    Tv { name: &'a str },
}

fn parse_key(key: &str) -> Option<Query<'_>> {
    let mut parts = key.split('|');
    let media_type = parts.next()?;
    let second = parts.next()?;
    if let Some(id) = second.strip_prefix("tmdb:") {
        let media_type = if media_type == "tv" { "tv" } else { "movie" };
        return Some(Query::ById { media_type, id: id.parse().ok()? });
    }
    match media_type {
        "movie" => Some(Query::Movie { title: second, year: parts.next().and_then(|y| y.parse().ok()) }),
        "tv" => Some(Query::Tv { name: second }),
        _ => None,
    }
}

impl Tmdb {
    pub fn new(cfg: &config::Metadata) -> Result<Option<Self>> {
        let key = cfg.tmdb_api_key.trim().to_string();
        if key.is_empty() {
            return Ok(None);
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("PiStream/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Some(Self {
            client,
            key,
            api: cfg.tmdb_api_url.trim_end_matches('/').to_string(),
            images: cfg.tmdb_image_url.trim_end_matches('/').to_string(),
            language: cfg.language.clone(),
        }))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let mut req = self
            .client
            .get(format!("{}{path}", self.api))
            .query(query)
            .query(&[("language", &self.language)]);
        // v4 read access tokens are JWTs; v3 keys are short hex strings.
        req = if self.key.starts_with("eyJ") {
            req.bearer_auth(&self.key)
        } else {
            req.query(&[("api_key", &self.key)])
        };
        let res = req.send().await.context("TMDB request failed")?;
        match res.status().as_u16() {
            200 => Ok(res.json().await.context("unexpected TMDB response")?),
            401 => bail!(Unauthorized),
            404 => bail!(NotFound),
            code => bail!("TMDB answered HTTP {code}"),
        }
    }

    /// Director/creators, cast and genres: one request.
    async fn details(&self, media_type: &str, id: i64) -> Result<(People, Vec<String>)> {
        let d: Details = self.get(&format!("/{media_type}/{id}"), &[("append_to_response", "credits".to_string())]).await?;
        let genres = d.genre_names();
        Ok((d.into(), genres))
    }

    /// Episode number to name for one season; `None` when TMDB has no such season.
    async fn season(&self, tv_id: i64, season: i64) -> Result<Option<Vec<(i64, Option<String>)>>> {
        match self.get::<Season>(&format!("/tv/{tv_id}/season/{season}"), &[]).await {
            Ok(s) => Ok(Some(s.episodes.into_iter().map(|e| (e.episode_number, real_episode_name(e.name))).collect())),
            Err(e) if e.is::<NotFound>() => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn lookup(&self, q: &Query<'_>) -> Result<Option<(String, Item)>> {
        match *q {
            Query::ById { media_type, id } => match self.get::<Item>(&format!("/{media_type}/{id}"), &[]).await {
                Ok(item) => Ok(Some((media_type.to_string(), item))),
                Err(e) if e.is::<NotFound>() => Ok(None),
                Err(e) => Err(e),
            },
            Query::Movie { title, year } => {
                let mut query = vec![("query", title.to_string())];
                if let Some(y) = year {
                    query.push(("year", y.to_string()));
                }
                let mut r: SearchResults = self.get("/search/movie", &query).await?;
                if r.results.is_empty() && year.is_some() {
                    // The file's year is sometimes off by one or a re-release date.
                    r = self.get("/search/movie", &query[..1]).await?;
                }
                Ok(best_match(r.results, title, year).map(|i| ("movie".to_string(), i)))
            }
            Query::Tv { name } => {
                let r: SearchResults = self.get("/search/tv", &[("query", name.to_string())]).await?;
                Ok(best_match(r.results, name, None).map(|i| ("tv".to_string(), i)))
            }
        }
    }
}

#[derive(Debug)]
struct Unauthorized;
impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("TMDB rejected the API key (check [metadata] tmdb_api_key)")
    }
}
impl std::error::Error for Unauthorized {}

#[derive(Debug)]
struct NotFound;
impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("not found on TMDB")
    }
}
impl std::error::Error for NotFound {}

/// TMDB already sorts by relevance; prefer an exact title (and year) match within
/// the top few results, e.g. "Dredd" (2012) over "Judge Dredd" (1995).
fn best_match(results: Vec<Item>, title: &str, year: Option<i64>) -> Option<Item> {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let wanted = norm(title);
    let exact = |i: &Item| {
        [i.title(), i.original_title.as_deref(), i.original_name.as_deref()]
            .into_iter()
            .flatten()
            .any(|t| norm(t) == wanted)
    };
    let pos = results
        .iter()
        .take(5)
        .position(|i| exact(i) && (year.is_none() || i.year() == year))
        .or_else(|| results.iter().take(5).position(exact))
        .unwrap_or(0);
    results.into_iter().nth(pos)
}

/// Looks up every movie/show that has no metadata yet. Stops at the first network
/// problem (e.g. the Pi is offline) and tries again after the next scan.
pub async fn fetch_pending(st: &AppState) -> Result<()> {
    let Some(tmdb) = &st.tmdb else { return Ok(()) };
    let cutoff = now() - RETRY_NOT_FOUND_SECS;
    let keys: Vec<String> = st
        .db
        .call(move |c| {
            Ok(c.prepare(
                "SELECT DISTINCT m.meta_key FROM media m LEFT JOIN metadata d ON d.key = m.meta_key \
                 WHERE m.meta_key IS NOT NULL AND (d.key IS NULL OR (d.tmdb_id IS NULL AND d.fetched_at < ?1))",
            )?
            .query_map([cutoff], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    if !keys.is_empty() && !lookup_all(st, tmdb, keys).await? {
        return Ok(());
    }
    fetch_people(st, tmdb).await?;
    fetch_seasons(st, tmdb).await
}

/// Returns false when it stopped early (bad key, network trouble).
async fn lookup_all(st: &AppState, tmdb: &Tmdb, keys: Vec<String>) -> Result<bool> {
    info!("fetching TMDB metadata for {} titles", keys.len());
    let (mut found, mut missing) = (0, 0);
    for key in keys {
        let Some(q) = parse_key(&key) else { continue };
        let result = match tmdb.lookup(&q).await {
            Ok(r) => r,
            Err(e) if e.is::<Unauthorized>() => {
                warn!("{e}");
                return Ok(false);
            }
            Err(e) => {
                warn!("TMDB lookup for {key:?} failed, will retry after the next scan: {e:#}");
                return Ok(false);
            }
        };
        if result.is_some() { found += 1 } else { missing += 1 }
        st.db
            .call(move |c| {
                let (media_type, item) = match result {
                    Some((t, i)) => (Some(t), Some(i)),
                    None => (None, None),
                };
                let item = item.as_ref();
                c.execute(
                    "INSERT OR REPLACE INTO metadata (key, tmdb_id, media_type, title, overview, year, \
                     rating, poster_path, backdrop_path, fetched_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        key,
                        item.map(|i| i.id),
                        media_type,
                        item.and_then(|i| i.title()),
                        item.and_then(|i| i.overview.as_deref()).filter(|s| !s.is_empty()),
                        item.and_then(|i| i.year()),
                        item.and_then(|i| i.vote_average).filter(|&v| v > 0.0),
                        item.and_then(|i| i.poster_path.as_deref()),
                        item.and_then(|i| i.backdrop_path.as_deref()),
                        now()
                    ],
                )?;
                Ok(())
            })
            .await?;
        // Stay far below TMDB's rate limit.
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    info!("TMDB: {found} matched, {missing} not found");
    Ok(true)
}

/// Fetches director/creators, cast and genres for every matched title that has none yet
/// (new matches, and everything matched before this was added).
async fn fetch_people(st: &AppState, tmdb: &Tmdb) -> Result<()> {
    let todo: Vec<(String, String, i64)> = st
        .db
        .call(|c| {
            Ok(c.prepare("SELECT key, media_type, tmdb_id FROM metadata WHERE tmdb_id IS NOT NULL AND people IS NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    if todo.is_empty() {
        return Ok(());
    }
    info!("fetching TMDB cast, crew and genres for {} titles", todo.len());
    for (key, media_type, id) in todo {
        let (people, genres) = match tmdb.details(&media_type, id).await {
            Ok(d) => d,
            // Gone from TMDB: store nothing, so it isn't asked again.
            Err(e) if e.is::<NotFound>() => (People::default(), vec![]),
            Err(e) => {
                warn!("TMDB cast and crew for {key:?} failed, will retry after the next scan: {e:#}");
                break;
            }
        };
        let json = serde_json::to_string(&people)?;
        let genres = serde_json::to_string(&genres)?;
        st.db
            .call(move |c| {
                c.execute("UPDATE metadata SET people = ?1, genres = ?2 WHERE key = ?3", params![json, genres, key])?;
                Ok(())
            })
            .await?;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    Ok(())
}

/// Fetches the episode names of every season the library has episodes of, for matched
/// shows: seasons never fetched, and seasons in which one of the library's episodes has no
/// name yet, when that file is newer than the fetch or the fetch is over a day old.
async fn fetch_seasons(st: &AppState, tmdb: &Tmdb) -> Result<()> {
    let cutoff = now() - RETRY_SEASON_SECS;
    let todo: Vec<(i64, i64)> = st
        .db
        .call(move |c| {
            Ok(c.prepare(
                "SELECT DISTINCT d.tmdb_id, m.season FROM media m \
                 JOIN metadata d ON d.key = m.meta_key AND d.media_type = 'tv' AND d.tmdb_id IS NOT NULL \
                 LEFT JOIN tv_season s ON s.tv_id = d.tmdb_id AND s.season = m.season \
                 LEFT JOIN tv_episode e ON e.tv_id = d.tmdb_id AND e.season = m.season AND e.episode = m.episode \
                 WHERE m.season IS NOT NULL AND m.episode IS NOT NULL \
                 AND (s.tv_id IS NULL OR (e.name IS NULL AND (s.fetched_at < ?1 OR m.added_at > s.fetched_at))) \
                 ORDER BY d.tmdb_id, m.season",
            )?
            .query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    if todo.is_empty() {
        return Ok(());
    }
    info!("fetching TMDB episode names for {} seasons", todo.len());
    for (tv_id, season) in todo {
        let episodes = match tmdb.season(tv_id, season).await {
            Ok(e) => e.unwrap_or_default(),
            Err(e) => {
                warn!("TMDB episodes of show {tv_id} season {season} failed, will retry after the next scan: {e:#}");
                break;
            }
        };
        st.db
            .call(move |c| {
                let tx = c.transaction()?;
                // A name TMDB had before stays when TMDB now has none (it never removes one on purpose).
                for (episode, name) in episodes {
                    tx.execute(
                        "INSERT INTO tv_episode (tv_id, season, episode, name) VALUES (?1,?2,?3,?4) \
                         ON CONFLICT DO UPDATE SET name = COALESCE(excluded.name, name)",
                        params![tv_id, season, episode, name],
                    )?;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO tv_season (tv_id, season, fetched_at) VALUES (?1,?2,?3)",
                    params![tv_id, season, now()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    Ok(())
}

pub async fn get(st: &AppState, meta_key: Option<String>) -> Result<Option<Meta>> {
    let Some(key) = meta_key else { return Ok(None) };
    st.db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT tmdb_id, media_type, title, overview, year, rating, backdrop_path IS NOT NULL, people \
                 FROM metadata WHERE key = ?1 AND tmdb_id IS NOT NULL",
                [&key],
                |r| {
                    let tmdb_id: i64 = r.get(0)?;
                    let media_type: String = r.get(1)?;
                    Ok(Meta {
                        url: format!("https://www.themoviedb.org/{media_type}/{tmdb_id}"),
                        tmdb_id,
                        media_type,
                        title: r.get(2)?,
                        overview: r.get(3)?,
                        year: r.get(4)?,
                        rating: r.get(5)?,
                        has_backdrop: r.get(6)?,
                        people: r
                            .get::<_, Option<String>>(7)?
                            .and_then(|j| serde_json::from_str::<People>(&j).ok())
                            .unwrap_or_default()
                            .with_urls(),
                    })
                },
            )
            .optional()?)
        })
        .await
}

#[derive(Clone, Copy, PartialEq)]
pub enum Image {
    Poster,
    Backdrop,
}

/// Local path of the TMDB poster/backdrop for this key, downloading it on first use.
pub async fn image(st: &AppState, meta_key: Option<String>, which: Image) -> Option<PathBuf> {
    let key = meta_key?;
    let (media_type, id, remote): (String, i64, Option<String>) = st
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT media_type, tmdb_id, poster_path, backdrop_path FROM metadata \
                 WHERE key = ?1 AND tmdb_id IS NOT NULL",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?, if which == Image::Poster { r.get(2)? } else { r.get(3)? })),
            )
            .optional()?)
        })
        .await
        .ok()??;
    let remote = remote?;
    let (name, size) = match which {
        Image::Poster => ("poster", "w500"),
        Image::Backdrop => ("backdrop", "w1280"),
    };
    let file = st.cfg.data_dir.join("meta").join(format!("{media_type}-{id}-{name}.jpg"));
    if file.is_file() {
        return Some(file);
    }
    let tmdb = st.tmdb.as_ref()?;
    let url = format!("{}/{size}{remote}", tmdb.images);
    match download(&tmdb.client, &url, &file).await {
        Ok(()) => Some(file),
        Err(e) => {
            warn!("download {url}: {e:#}");
            None
        }
    }
}

/// Local path of a cast or crew photo (a file name from `People`), downloading it on first use.
pub async fn photo(st: &AppState, name: &str) -> Option<PathBuf> {
    if !valid_photo(name) {
        return None;
    }
    let file = st.cfg.data_dir.join("meta").join("people").join(name);
    if file.is_file() {
        return Some(file);
    }
    let tmdb = st.tmdb.as_ref()?;
    let url = format!("{}/w185/{name}", tmdb.images);
    match download(&tmdb.client, &url, &file).await {
        Ok(()) => Some(file),
        Err(e) => {
            warn!("download {url}: {e:#}");
            None
        }
    }
}

async fn download(client: &reqwest::Client, url: &str, dest: &PathBuf) -> Result<()> {
    let res = client.get(url).send().await?.error_for_status()?;
    let bytes = res.bytes().await?;
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    // Write then rename so a half-written file is never served.
    let tmp = dest.with_extension(format!("tmp{}", std::process::id()));
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, dest).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, title: &str, date: &str) -> Item {
        Item {
            id,
            title: Some(title.into()),
            name: None,
            original_title: None,
            original_name: None,
            overview: None,
            release_date: Some(date.into()),
            first_air_date: None,
            vote_average: None,
            poster_path: None,
            backdrop_path: None,
        }
    }

    #[test]
    fn prefers_exact_title_and_year() {
        let r = vec![item(1, "Judge Dredd", "1995-06-30"), item(2, "Dredd", "2012-09-07")];
        assert_eq!(best_match(r, "Dredd", Some(2012)).unwrap().id, 2);
        let r = vec![item(1, "Alien", "1979-05-25"), item(2, "Alien", "2030-01-01")];
        assert_eq!(best_match(r, "Alien", Some(2030)).unwrap().id, 2);
        let r = vec![item(7, "Something Else", "2001-01-01")];
        assert_eq!(best_match(r, "No Exact Match", None).unwrap().id, 7);
    }

    #[test]
    fn people_from_credits() {
        let d: Details = serde_json::from_str(
            r#"{"id": 1, "genres": [{"id": 28, "name": "Action"}, {"id": 878, "name": " Science Fiction "}, {"id": 28, "name": "Action"}],
                "credits": {
                "cast": [{"name": "B", "character": "Second", "order": 1}, {"id": 7, "name": "A", "character": "First", "order": 0, "profile_path": "/a1.jpg"},
                         {"name": "C", "character": "", "order": 2}],
                "crew": [{"name": "D1", "job": "Director", "profile_path": "/../etc/passwd"}, {"name": "W", "job": "Writer"}, {"name": "D1", "job": "Director"},
                         {"name": "D2", "job": "Director"}]}}"#,
        )
        .unwrap();
        assert_eq!(d.genre_names(), ["Action", "Science Fiction"]);
        let p = People::from(d);
        let names = |v: &[Person]| v.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&p.directors), ["D1", "D2"]);
        assert_eq!(p.directors[0].photo, None); // not a plain file name: dropped
        assert!(p.creators.is_empty());
        assert_eq!(p.cast[0].photo.as_deref(), Some("a1.jpg"));
        assert_eq!((p.cast[0].id, p.cast[1].id), (Some(7), None));
        assert_eq!(p.clone().with_urls().cast[0].photo.as_deref(), Some("/api/photo/a1.jpg"));
        let cast: Vec<_> = p.cast.iter().map(|r| (r.name.as_str(), r.character.as_deref())).collect();
        assert_eq!(cast, [("A", Some("First")), ("B", Some("Second")), ("C", None)]);
        // A show: creators, no credits block at all.
        let p = People::from(serde_json::from_str::<Details>(r#"{"created_by": [{"name": "V"}]}"#).unwrap());
        assert_eq!(names(&p.creators), ["V"]);
        assert!(valid_photo("x-Y_9.jpg") && !valid_photo("a/b.jpg") && !valid_photo(".jpg") && !valid_photo("a.txt"));
    }

    #[test]
    fn episode_names() {
        let n = |s: &str| real_episode_name(Some(s.to_string()));
        assert_eq!(n("Pilot").as_deref(), Some("Pilot"));
        assert_eq!(n(" Ozymandias ").as_deref(), Some("Ozymandias"));
        assert_eq!(n("Episode 3"), None);
        assert_eq!(n("Épisode 12"), None);
        assert_eq!(n("TBA"), None);
        assert_eq!(n(""), None);
        assert_eq!(n("Episode 3: The Return").as_deref(), Some("Episode 3: The Return"));
        assert_eq!(n("Chapter 1").as_deref(), Some("Chapter 1"));
        assert_eq!(real_episode_name(None), None);
    }

    #[test]
    fn keys() {
        assert!(matches!(parse_key("movie|dredd|2012"), Some(Query::Movie { title: "dredd", year: Some(2012) })));
        assert!(matches!(parse_key("movie|dredd|"), Some(Query::Movie { year: None, .. })));
        assert!(matches!(parse_key("tv|tmdb:1396"), Some(Query::ById { media_type: "tv", id: 1396 })));
        assert!(matches!(parse_key("tv|breaking bad"), Some(Query::Tv { name: "breaking bad" })));
    }
}
