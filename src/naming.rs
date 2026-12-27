//! Turns file names like `The.Matrix.1999.1080p.mkv` or `Show S01E02 Title.mp4`
//! into structured metadata.

use crate::config::LibraryKind;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

pub const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "ogv",
];
pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "flac", "ogg", "oga", "opus", "wav", "wma", "alac", "aiff",
];

static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    // Groups 4/5: the last episode of a double one, "S01E01E02", "S01E01-E02" or "S01E01-02".
    Regex::new(r"(?i)^(.*?)[\s._\-\[\(]*\bs(\d{1,2})[\s._\-]*e(\d{1,3})(?:[\s._\-]*e(\d{1,3})|-(\d{2,3})\b)*").unwrap()
});
static EPISODE_X: LazyLock<Regex> = LazyLock::new(|| {
    // Group 4: "1x01-02" or "1x01-1x02".
    Regex::new(r"(?i)^(.*?)[\s._\-]*\b(\d{1,2})x(\d{2,3})\b(?:-(?:\d{1,2}x)?(\d{2,3})\b)?").unwrap()
});
static YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.*)[\s._\-\(\[]+((?:19|20)\d{2})(?:[\s._\-\)\]]|$)").unwrap()
});
static JUNK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[\s._\-\[\(]+(2160p|1080p|720p|576p|480p|4k|uhd|hdr|bluray|blu-ray|brrip|bdrip|web-?dl|webrip|hdtv|hdrip|dvdrip|dvd|x264|x265|h\.?264|h\.?265|hevc|xvid|aac|ac3|dts|remux|proper|repack|extended|unrated|multi)\b.*$",
    )
    .unwrap()
});
/// `{tmdb-603}`, `[tmdbid-603]`, `(tmdb=603)` in a file or folder name pins the TMDB match.
static TMDB_HINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[\[{(]tmdb(?:id)?[-=: ]?(\d+)[\]})]").unwrap());
static TRACK_NO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\d{1,2}[-.])?(\d{1,3})(?:[\s.\-_]+)(.+)$").unwrap());
static SEASON_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^((season|series|saison|staffel|s)[\s._\-]*\d+|specials)$").unwrap()
});

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Parsed {
    pub kind: &'static str,
    pub title: String,
    pub show: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    /// The last episode a file holds, when it holds several ("S01E01-E02").
    pub episode_end: Option<i64>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track: Option<i64>,
    pub year: Option<i64>,
}

pub fn extension(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase())
}

pub fn is_media(path: &Path) -> bool {
    extension(path).is_some_and(|e| VIDEO_EXTS.contains(&e.as_str()) || AUDIO_EXTS.contains(&e.as_str()))
}

pub fn is_audio_ext(ext: &str) -> bool {
    AUDIO_EXTS.contains(&ext)
}

/// Replace `.`/`_` separators with spaces (only when the name has no real spaces),
/// collapse whitespace and trim leftover punctuation.
pub fn clean(s: &str) -> String {
    let s = if s.contains(' ') { s.replace('_', " ") } else { s.replace(['.', '_'], " ") };
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.trim_matches(|c: char| c == '-' || c == '[' || c == '(' || c.is_whitespace())
        .to_string()
}

fn strip_junk(s: &str) -> &str {
    match JUNK.find(s) {
        Some(m) if m.start() > 0 => &s[..m.start()],
        _ => s,
    }
}

/// Directory names between the library root and the file (excluding the file itself).
fn dirs_within(path: &Path, root: &Path) -> Vec<String> {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut comps: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    comps.pop();
    comps
}

/// The artist folder of a song filed as `Artist/Album/Track`: the album's artist,
/// whatever each track's own artist tag says (compilations, "feat." tracks).
pub fn folder_artist(path: &Path, root: &Path) -> Option<String> {
    let dirs = dirs_within(path, root);
    (dirs.len() >= 2).then(|| dirs[dirs.len() - 2].clone())
}

pub fn parse(path: &Path, root: &Path, lib_kind: LibraryKind) -> Parsed {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirs = dirs_within(path, root);
    let audio = extension(path).is_some_and(|e| is_audio_ext(&e));

    match lib_kind {
        LibraryKind::Music => parse_track(&stem, &dirs),
        LibraryKind::Movies => parse_movie(&stem),
        LibraryKind::Shows => parse_episode(&stem, &dirs, true).unwrap_or_else(|| {
            let mut p = parse_movie(&stem);
            p.kind = "video";
            p.show = dirs.first().map(|d| clean(d));
            p
        }),
        LibraryKind::Mixed => {
            if audio {
                parse_track(&stem, &dirs)
            } else {
                parse_episode(&stem, &dirs, false).unwrap_or_else(|| parse_movie(&stem))
            }
        }
    }
}

fn parse_episode(stem: &str, dirs: &[String], prefer_dir: bool) -> Option<Parsed> {
    let caps = EPISODE.captures(stem).or_else(|| EPISODE_X.captures(stem))?;
    let episode_end = last_episode(&caps);
    let prefix = clean(strip_junk(caps.get(1).map_or("", |m| m.as_str())));
    let season: i64 = caps[2].parse().ok()?;
    let episode: i64 = caps[3].parse().ok()?;

    // Show name: top-level folder in a shows library, otherwise the filename prefix,
    // falling back to the nearest folder that is not a "Season N" folder.
    let dir_show = dirs
        .iter()
        .rev()
        .find(|d| !SEASON_DIR.is_match(d.trim()))
        .map(|d| clean(d));
    let top_show = dirs.first().filter(|d| !SEASON_DIR.is_match(d.trim())).map(|d| clean(d));
    let show = if prefer_dir {
        top_show.or(Some(prefix.clone()).filter(|s| !s.is_empty())).or(dir_show)
    } else {
        Some(prefix.clone()).filter(|s| !s.is_empty()).or(dir_show)
    }
    .unwrap_or_else(|| "Unknown show".into());

    let rest = &stem[caps.get(0).unwrap().end()..];
    let ep_title = clean(strip_junk(rest));
    let title = if ep_title.is_empty() || JUNK.is_match(&format!(" {ep_title}")) {
        format!("Episode {episode}")
    } else {
        ep_title
    };
    Some(Parsed {
        kind: "episode",
        title,
        show: Some(show),
        season: Some(season),
        episode: Some(episode),
        episode_end,
        ..Default::default()
    })
}

/// The last episode of a double (or longer) episode, if the name gives one that follows.
fn last_episode(caps: &regex::Captures) -> Option<i64> {
    let first: i64 = caps[3].parse().ok()?;
    let end = [4, 5].iter().filter_map(|&i| caps.get(i)?.as_str().parse::<i64>().ok()).max()?;
    (end > first && end - first <= 10).then_some(end)
}

/// `last_episode` for a file name alone (to fill in files scanned before it existed).
pub fn episode_end(path: &Path) -> Option<i64> {
    let stem = path.file_stem()?.to_string_lossy();
    let caps = EPISODE.captures(&stem).or_else(|| EPISODE_X.captures(&stem))?;
    last_episode(&caps)
}

fn parse_movie(stem: &str) -> Parsed {
    let (title, year) = match YEAR.captures(stem) {
        Some(c) if !c[1].trim().is_empty() => (clean(strip_junk(&c[1])), c[2].parse().ok()),
        _ => (clean(strip_junk(stem)), None),
    };
    Parsed {
        kind: "movie",
        title: if title.is_empty() { stem.to_string() } else { title },
        year,
        ..Default::default()
    }
}

fn parse_track(stem: &str, dirs: &[String]) -> Parsed {
    let (track, title) = match TRACK_NO.captures(stem) {
        Some(c) => (c[1].parse().ok(), c[2].to_string()),
        None => (None, stem.to_string()),
    };
    let mut title = title.trim().to_string();
    let mut artist = (dirs.len() >= 2).then(|| dirs[dirs.len() - 2].clone());
    // "Artist - Title" file names
    if artist.is_none() {
        if let Some((a, t)) = title.split_once(" - ") {
            artist = Some(a.trim().to_string());
            title = t.trim().to_string();
        }
    }
    Parsed {
        kind: "track",
        title,
        artist,
        album: dirs.last().cloned(),
        track,
        ..Default::default()
    }
}

/// Identifies the movie / show this file belongs to, for online metadata.
/// Every episode of a show shares one key. Music has none.
pub fn meta_key(kind: &str, title: &str, show: Option<&str>, year: Option<i64>, path: &Path) -> Option<String> {
    let hint = TMDB_HINT.captures(&path.to_string_lossy()).map(|c| c[1].to_string());
    let norm = |s: &str| s.trim().to_lowercase().replace('|', " ");
    match (kind, show) {
        ("track", _) => None,
        ("episode" | "video", Some(show)) => Some(match hint {
            Some(id) => format!("tv|tmdb:{id}"),
            None => format!("tv|{}", norm(show)),
        }),
        _ => Some(match hint {
            Some(id) => format!("movie|tmdb:{id}"),
            None => format!("movie|{}|{}", norm(title), year.map(|y| y.to_string()).unwrap_or_default()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(path: &str, kind: LibraryKind) -> Parsed {
        parse(Path::new(path), Path::new("/lib"), kind)
    }

    #[test]
    fn movies() {
        let m = p("/lib/The.Matrix.1999.1080p.BluRay.x264.mkv", LibraryKind::Movies);
        assert_eq!((m.title.as_str(), m.year), ("The Matrix", Some(1999)));
        let m = p("/lib/Blade Runner 2049 (2017)/Blade Runner 2049 (2017).mkv", LibraryKind::Movies);
        assert_eq!((m.title.as_str(), m.year), ("Blade Runner 2049", Some(2017)));
        let m = p("/lib/1917.mp4", LibraryKind::Movies);
        assert_eq!((m.title.as_str(), m.year), ("1917", None));
        let m = p("/lib/Mr. Nobody (2009).mp4", LibraryKind::Movies);
        assert_eq!(m.title, "Mr. Nobody");
    }

    #[test]
    fn episodes() {
        let e = p("/lib/Breaking Bad/Season 1/Breaking.Bad.S01E02.Cat's.in.the.Bag.720p.mkv", LibraryKind::Shows);
        assert_eq!(e.show.as_deref(), Some("Breaking Bad"));
        assert_eq!((e.season, e.episode), (Some(1), Some(2)));
        assert_eq!(e.title, "Cat's in the Bag");

        let e = p("/lib/Season 2/s02e10.mkv", LibraryKind::Mixed);
        assert_eq!(e.show.as_deref(), Some("Unknown show"));
        assert_eq!(e.title, "Episode 10");

        let e = p("/lib/stuff/The Office 3x05 1080p.mp4", LibraryKind::Mixed);
        assert_eq!(e.show.as_deref(), Some("The Office"));
        assert_eq!((e.season, e.episode), (Some(3), Some(5)));
        assert_eq!(e.episode_end, None);
    }

    #[test]
    fn double_episodes() {
        let range = |path: &str| {
            let e = p(path, LibraryKind::Shows);
            (e.episode, e.episode_end, e.title)
        };
        let t = |s: &str| s.to_string();
        assert_eq!(range("/lib/Avatar/Season 1/Avatar S01E01-E02 - The Avatar Returns [Part 1 & 2].m4v"),
                   (Some(1), Some(2), t("The Avatar Returns [Part 1 & 2]")));
        assert_eq!(range("/lib/X/X.S02E05E06.Two.Parter.mkv"), (Some(5), Some(6), t("Two Parter")));
        assert_eq!(range("/lib/X/X S02E05-06 - Two Parter.mkv"), (Some(5), Some(6), t("Two Parter")));
        assert_eq!(range("/lib/X/X 2x05-2x06 Two Parter.mkv"), (Some(5), Some(6), t("Two Parter")));
        assert_eq!(range("/lib/X/X S01E05 - 24 Hours.mkv"), (Some(5), None, t("24 Hours")));
        assert_eq!(range("/lib/X/X S01E05-04.mkv").1, None); // not a range that goes forward
        assert_eq!(episode_end(Path::new("/x/X S01E19-E20 - Siege.mp4")), Some(20));
    }

    #[test]
    fn meta_keys() {
        let k = |kind, title, show, year, path: &str| meta_key(kind, title, show, year, Path::new(path));
        assert_eq!(k("movie", "Dredd", None, Some(2012), "/m/Dredd (2012) [1080p]/x.mp4").as_deref(), Some("movie|dredd|2012"));
        assert_eq!(k("movie", "Dredd", None, Some(2012), "/m/Dredd (2012) {tmdb-49049}/x.mp4").as_deref(), Some("movie|tmdb:49049"));
        assert_eq!(k("episode", "Pilot", Some("Breaking Bad"), None, "/tv/Breaking Bad [tmdbid-1396]/S1/x.mkv").as_deref(), Some("tv|tmdb:1396"));
        assert_eq!(k("episode", "Pilot", Some("Breaking Bad"), None, "/tv/x.mkv").as_deref(), Some("tv|breaking bad"));
        assert_eq!(k("track", "Song", None, None, "/music/x.mp3"), None);
    }

    #[test]
    fn tracks() {
        let t = p("/lib/Daft Punk/Discovery/01 - One More Time.flac", LibraryKind::Music);
        assert_eq!(t.artist.as_deref(), Some("Daft Punk"));
        assert_eq!(t.album.as_deref(), Some("Discovery"));
        assert_eq!((t.track, t.title.as_str()), (Some(1), "One More Time"));
    }
}
