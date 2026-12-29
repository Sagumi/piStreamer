use anyhow::Result;
use rusqlite::{Connection, Row};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS media (
    id          INTEGER PRIMARY KEY,
    library     TEXT NOT NULL,
    kind        TEXT NOT NULL,          -- movie | episode | track | video
    path        TEXT NOT NULL UNIQUE,
    title       TEXT NOT NULL,
    show        TEXT,
    season      INTEGER,
    episode     INTEGER,
    artist      TEXT,
    album       TEXT,
    track       INTEGER,
    year        INTEGER,
    size        INTEGER NOT NULL,
    mtime       INTEGER NOT NULL,
    container   TEXT,
    duration    REAL,
    video_codec TEXT,
    audio_codec TEXT,
    width       INTEGER,
    height      INTEGER,
    probed      INTEGER NOT NULL DEFAULT 0,
    added_at    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS media_library ON media(library);
CREATE INDEX IF NOT EXISTS media_added ON media(added_at);

CREATE TABLE IF NOT EXISTS metadata (
    key           TEXT PRIMARY KEY,     -- media.meta_key
    tmdb_id       INTEGER,              -- NULL: looked up, not found
    media_type    TEXT,                 -- movie | tv
    title         TEXT,
    overview      TEXT,
    year          INTEGER,
    rating        REAL,
    poster_path   TEXT,
    backdrop_path TEXT,
    fetched_at    INTEGER NOT NULL
);

-- Episode names from TMDB, by show (metadata.tmdb_id), season and episode number.
-- name NULL: TMDB has the episode but no real name for it yet ("Episode 3", "TBA").
CREATE TABLE IF NOT EXISTS tv_episode (
    tv_id   INTEGER NOT NULL,
    season  INTEGER NOT NULL,
    episode INTEGER NOT NULL,
    name    TEXT,
    PRIMARY KEY (tv_id, season, episode)
);
-- When each season's episode list was last fetched (also when TMDB doesn't have it).
CREATE TABLE IF NOT EXISTS tv_season (
    tv_id      INTEGER NOT NULL,
    season     INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (tv_id, season)
);

-- Album covers found online (see covers.rs), by album (key: artist|album, simplified).
-- file NULL: none found, or the album has art of its own (source 'own').
CREATE TABLE IF NOT EXISTS album_cover (
    key        TEXT PRIMARY KEY,
    source     TEXT,                    -- musicbrainz | deezer | own | NULL
    file       TEXT,                    -- under data_dir/meta/covers/
    fetched_at INTEGER NOT NULL
);

-- Where an episode's intro is (see intro.rs). start NULL: looked, none found.
CREATE TABLE IF NOT EXISTS intro (
    media_id    INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    mtime       INTEGER NOT NULL,       -- of the file analysed
    start       REAL,
    end         REAL,
    source      TEXT NOT NULL,          -- chapter | audio | none | alone | chapters
    analyzed_at INTEGER NOT NULL
);
-- Audio fingerprints of episodes' opening minutes, to compare new episodes with.
CREATE TABLE IF NOT EXISTS fingerprint (
    media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    mtime    INTEGER NOT NULL,
    data     BLOB NOT NULL               -- little-endian u32 values
);

-- Favorites, shown on the home screen: a movie (media_id), or a whole show (library + show
-- folder name, as the show pages group episodes).
CREATE TABLE IF NOT EXISTS favorite (
    id        INTEGER PRIMARY KEY,
    media_id  INTEGER UNIQUE REFERENCES media(id) ON DELETE CASCADE,
    library   TEXT,
    show      TEXT,
    added_at  INTEGER NOT NULL,
    UNIQUE (library, show)
);

CREATE TABLE IF NOT EXISTS progress (
    media_id   INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    position   REAL NOT NULL,
    watched    INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
"#;

/// A tiny wrapper that runs blocking SQLite work off the async runtime.
/// One connection behind a mutex is plenty for a home server on a Pi.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        conn.execute_batch(SCHEMA)?;
        // Added after the first release: which movie/show a file belongs to, for TMDB.
        let has_meta_key = conn
            .prepare("SELECT 1 FROM pragma_table_info('media') WHERE name = 'meta_key'")?
            .exists([])?;
        if !has_meta_key {
            conn.execute_batch(
                "ALTER TABLE media ADD COLUMN meta_key TEXT; \
                 CREATE INDEX IF NOT EXISTS media_meta_key ON media(meta_key);",
            )?;
        }
        // Added later: director/creators and top-billed cast, as JSON (see metadata::People).
        let has_people = conn
            .prepare("SELECT 1 FROM pragma_table_info('metadata') WHERE name = 'people'")?
            .exists([])?;
        if !has_people {
            conn.execute_batch("ALTER TABLE metadata ADD COLUMN people TEXT;")?;
        }
        // And genres, as a JSON array of names, fetched along with the people.
        let has_genres = conn
            .prepare("SELECT 1 FROM pragma_table_info('metadata') WHERE name = 'genres'")?
            .exists([])?;
        if !has_genres {
            conn.execute_batch("ALTER TABLE metadata ADD COLUMN genres TEXT;")?;
        }
        // And the last episode of files holding several ("S01E01-E02"), filled in from
        // the file names of what was scanned before (files that haven't changed aren't parsed again).
        let has_episode_end = conn
            .prepare("SELECT 1 FROM pragma_table_info('media') WHERE name = 'episode_end'")?
            .exists([])?;
        if !has_episode_end {
            conn.execute_batch("ALTER TABLE media ADD COLUMN episode_end INTEGER;")?;
            let rows: Vec<(i64, String)> = conn
                .prepare("SELECT id, path FROM media WHERE episode IS NOT NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, path) in rows {
                if let Some(end) = crate::naming::episode_end(Path::new(&path)) {
                    conn.execute("UPDATE media SET episode_end = ?1 WHERE id = ?2", rusqlite::params![end, id])?;
                }
            }
        }
        // And a song's own artist, when the album's (`artist`) is another (compilations).
        let has_track_artist = conn
            .prepare("SELECT 1 FROM pragma_table_info('media') WHERE name = 'track_artist'")?
            .exists([])?;
        if !has_track_artist {
            conn.execute_batch("ALTER TABLE media ADD COLUMN track_artist TEXT;")?;
        }
        // Albums in several parts ("X (Disc 1)", "X (Disc 2)", or CD1/CD2 folders) shown as
        // one: the title as tagged (`album_full`) and disc as tagged (`disc_no`) are kept;
        // `album`, `disc` and `disc_name` are what's shown (see scanner::merge_parts).
        let has_disc = conn.prepare("SELECT 1 FROM pragma_table_info('media') WHERE name = 'disc'")?.exists([])?;
        if !has_disc {
            conn.execute_batch(
                "ALTER TABLE media ADD COLUMN album_full TEXT; ALTER TABLE media ADD COLUMN disc_no INTEGER; \
                 ALTER TABLE media ADD COLUMN disc INTEGER; ALTER TABLE media ADD COLUMN disc_name TEXT;",
            )?;
        }
        // Version 1: people gained photos; 2: TMDB person ids; 3: genres.
        // Fetch them all again (once, after the next scan).
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 3 {
            conn.execute_batch("UPDATE metadata SET people = NULL; PRAGMA user_version = 3;")?;
        }
        // Version 4: songs in Artist/Album folders belong to the folder's artist: read
        // every song's tags again (once, at the next scan).
        if version < 4 {
            conn.execute_batch("UPDATE media SET probed = 0 WHERE kind = 'track'; PRAGMA user_version = 4;")?;
        }
        // Version 5: discs. Read every song's folders and tags again (once, at the next scan).
        if version < 5 {
            conn.execute_batch("UPDATE media SET size = -1 WHERE kind = 'track'; PRAGMA user_version = 5;")?;
        }
        Ok(Self(Arc::new(Mutex::new(conn))))
    }

    pub async fn call<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&mut Connection) -> Result<R> + Send + 'static,
        R: Send + 'static,
    {
        let conn = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut guard)
        })
        .await?
    }

    pub async fn get(&self, id: i64) -> Result<Option<Media>> {
        self.call(move |c| {
            let sql = format!("SELECT {MEDIA_COLS} {MEDIA_FROM} WHERE m.id = ?1");
            let mut stmt = c.prepare_cached(&sql)?;
            let mut rows = stmt.query_map([id], Media::from_row)?;
            Ok(rows.next().transpose()?)
        })
        .await
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Media {
    pub id: i64,
    pub library: String,
    pub kind: String,
    #[serde(skip)]
    pub path: String,
    pub filename: String,
    pub title: String,
    pub show: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    /// The last episode, for a file holding several ("S01E01-E02"); else null.
    pub episode_end: Option<i64>,
    /// For a song: the album's artist (what albums are grouped by).
    pub artist: Option<String>,
    /// A song's own artist, from its tags (may differ from the album's).
    pub track_artist: Option<String>,
    /// For a song on an album in several parts: which one, and what it's called ("Disc 2").
    pub disc: Option<i64>,
    pub disc_name: Option<String>,
    /// A favorite: this movie, or for an episode, its show.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    pub album: Option<String>,
    pub track: Option<i64>,
    pub year: Option<i64>,
    pub size: i64,
    pub mtime: i64,
    pub container: Option<String>,
    pub duration: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub added_at: i64,
    pub position: Option<f64>,
    pub watched: bool,
    #[serde(skip)]
    pub meta_key: Option<String>,
    /// Matched TMDB title/year (for an episode: the show's).
    pub tmdb_title: Option<String>,
    pub tmdb_year: Option<i64>,
    /// TMDB genres (for an episode: the show's); empty when unknown.
    pub genres: Vec<String>,
    /// Search results only: what matched the query (see `search::rank`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<&'static str>,
}

/// An episode's title is TMDB's name for it when there is one, else the one from the file name.
/// A file holding several episodes gets their names joined: "The Boy in the Iceberg / The Avatar Returns".
pub const MEDIA_COLS: &str = "m.id, m.library, m.kind, m.path, \
    COALESCE((SELECT group_concat(e.name, ' / ' ORDER BY e.episode) FROM tv_episode e \
              WHERE d.media_type = 'tv' AND e.tv_id = d.tmdb_id AND e.season = m.season \
              AND e.episode BETWEEN m.episode AND COALESCE(m.episode_end, m.episode)), m.title), m.show, m.season, \
    m.episode, m.artist, m.album, m.track, m.year, m.size, m.mtime, m.container, m.duration, \
    m.video_codec, m.audio_codec, m.width, m.height, m.added_at, p.position, p.watched, m.meta_key, d.title, d.year, d.genres, m.episode_end, m.track_artist, m.disc, m.disc_name, \
    EXISTS(SELECT 1 FROM favorite f WHERE f.media_id = m.id \
           OR (f.show IS NOT NULL AND f.library = m.library AND f.show = m.show AND m.kind != 'track'))";
pub const MEDIA_FROM: &str = "FROM media m LEFT JOIN progress p ON p.media_id = m.id \
    LEFT JOIN metadata d ON d.key = m.meta_key AND d.tmdb_id IS NOT NULL";

impl Media {
    pub fn from_row(r: &Row) -> rusqlite::Result<Self> {
        let path: String = r.get(3)?;
        let filename = Path::new(&path)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Self {
            id: r.get(0)?,
            library: r.get(1)?,
            kind: r.get(2)?,
            path,
            filename,
            title: r.get(4)?,
            show: r.get(5)?,
            season: r.get(6)?,
            episode: r.get(7)?,
            episode_end: r.get(27)?,
            track_artist: r.get(28)?,
            disc: r.get(29)?,
            disc_name: r.get(30)?,
            favorite: r.get(31)?,
            artist: r.get(8)?,
            album: r.get(9)?,
            track: r.get(10)?,
            year: r.get(11)?,
            size: r.get(12)?,
            mtime: r.get(13)?,
            container: r.get(14)?,
            duration: r.get(15)?,
            video_codec: r.get(16)?,
            audio_codec: r.get(17)?,
            width: r.get(18)?,
            height: r.get(19)?,
            added_at: r.get(20)?,
            position: r.get(21)?,
            watched: r.get::<_, Option<i64>>(22)?.unwrap_or(0) != 0,
            meta_key: r.get(23)?,
            tmdb_title: r.get(24)?,
            tmdb_year: r.get(25)?,
            genres: r
                .get::<_, Option<String>>(26)?
                .and_then(|j| serde_json::from_str(&j).ok())
                .unwrap_or_default(),
            matches: vec![],
        })
    }

    pub fn is_audio(&self) -> bool {
        self.kind == "track"
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
