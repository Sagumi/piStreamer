//! Online metadata from TMDB (The Movie Database): posters, backdrops, plots, ratings.
//!
//! Every movie and every show gets a `meta_key` at scan time (see `naming::meta_key`).
//! After a scan, each key without metadata is looked up once and the answer is cached
//! in the `metadata` table, including "not found" (retried after 30 days).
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
    if keys.is_empty() {
        return Ok(());
    }
    info!("fetching TMDB metadata for {} titles", keys.len());
    let (mut found, mut missing) = (0, 0);
    for key in keys {
        let Some(q) = parse_key(&key) else { continue };
        let result = match tmdb.lookup(&q).await {
            Ok(r) => r,
            Err(e) if e.is::<Unauthorized>() => {
                warn!("{e}");
                return Ok(());
            }
            Err(e) => {
                warn!("TMDB lookup for {key:?} failed, will retry after the next scan: {e:#}");
                break;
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
    Ok(())
}

pub async fn get(st: &AppState, meta_key: Option<String>) -> Result<Option<Meta>> {
    let Some(key) = meta_key else { return Ok(None) };
    st.db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT tmdb_id, media_type, title, overview, year, rating, backdrop_path IS NOT NULL \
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
    fn keys() {
        assert!(matches!(parse_key("movie|dredd|2012"), Some(Query::Movie { title: "dredd", year: Some(2012) })));
        assert!(matches!(parse_key("movie|dredd|"), Some(Query::Movie { year: None, .. })));
        assert!(matches!(parse_key("tv|tmdb:1396"), Some(Query::ById { media_type: "tv", id: 1396 })));
        assert!(matches!(parse_key("tv|breaking bad"), Some(Query::Tv { name: "breaking bad" })));
    }
}
