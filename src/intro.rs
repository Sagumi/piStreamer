//! Finds the intro of TV episodes, for a "Skip intro" button, with no tagging by hand.
//!
//! 1. A chapter named "Intro" / "Opening" in the file, when there is one.
//! 2. Otherwise the theme song: it sounds the same in every episode of a season. ffmpeg turns
//!    the start of each episode's audio into a Chromaprint fingerprint (about 8 values a
//!    second; only the audio is decoded), and the longest stretch two episodes share is
//!    the intro. It may start at a different time in each (cold opens).
//!
//! Runs in the background after a scan, one episode at a time, and waits while the server
//! is converting a video for someone. Results are kept per file (`intro` table), so each
//! episode is analysed once; fingerprints are kept too (`fingerprint`) so that a new
//! episode is compared with its neighbours without decoding them again.

use crate::AppState;
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;
use tracing::{info, warn};

/// Seconds of audio per fingerprint value (Chromaprint: 4096-sample frames, 2/3 overlap,
/// at 11025 Hz).
const ITEM: f64 = 1365.0 / 11025.0;
/// The same sound: over a window of values (~2 s), at most this many of their 32 bits differ
/// on average. The same theme re-encoded differs by ~1; unrelated sound by ~16, and steady
/// background noise (rain, a crowd) by ~5.
const MAX_MEAN_BIT_ERRORS: u32 = 3;
const WINDOW: usize = 16;
/// A short stretch that doesn't match inside an intro (a sound effect, a voice over it).
const MAX_GAP: usize = (3.5 / ITEM) as usize;
/// Shorter: a logo or a jingle. Longer: not an intro (a recap, or the same episode twice).
const MIN_INTRO: f64 = 15.0;
const MAX_INTRO: f64 = 150.0;
/// How much of an episode is searched: its first 10 minutes, at most 40% of it.
const SEARCH_SECS: f64 = 600.0;
/// Episodes each one is compared with (the nearest ones first).
const PARTNERS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Intro {
    pub start: f64,
    pub end: f64,
}

/// The intro of an episode, if one was found for this version of the file.
pub async fn get(st: &AppState, media_id: i64, mtime: i64) -> Result<Option<Intro>> {
    st.db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT start, end FROM intro WHERE media_id = ?1 AND mtime = ?2 AND start IS NOT NULL",
                params![media_id, mtime],
                |r| Ok(Intro { start: r.get(0)?, end: r.get(1)? }),
            )
            .optional()?)
        })
        .await
}

/// Does this ffmpeg make fingerprints? (Debian's and Ubuntu's do.)
pub async fn ffmpeg_has_chromaprint(ffmpeg: &str) -> bool {
    let out = tokio::process::Command::new(ffmpeg).args(["-hide_banner", "-muxers"]).stderr(Stdio::null()).output().await;
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.split_whitespace().nth(1) == Some("chromaprint")))
}

/// Analyses every episode that hasn't been yet (new or changed files). Called after each scan.
pub async fn analyze_pending(st: &AppState) -> Result<()> {
    if !st.cfg.intros.detect || !st.ffprobe_ok {
        return Ok(());
    }
    let fingerprints = st.ffmpeg_ok && ffmpeg_has_chromaprint(&st.cfg.transcode.ffmpeg).await;
    let episodes: Vec<Episode> = st
        .db
        .call(move |c| {
            Ok(c.prepare(
                "SELECT m.id, m.path, m.mtime, m.library, m.show, m.season, m.episode, m.duration, i.mtime, i.source \
                 FROM media m LEFT JOIN intro i ON i.media_id = m.id \
                 WHERE (m.kind = 'episode' OR (m.kind = 'video' AND m.show IS NOT NULL)) AND m.duration > 120 \
                 ORDER BY m.library, m.show, m.season, m.episode, m.title",
            )?
            .query_map([], move |r| {
                let done_mtime: Option<i64> = r.get(8)?;
                let source: Option<String> = r.get(9)?;
                let mtime: i64 = r.get(2)?;
                Ok(Episode {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    mtime,
                    group: (r.get(3)?, r.get::<_, Option<String>>(4)?.unwrap_or_default()),
                    season: r.get(5)?,
                    episode: r.get(6)?,
                    duration: r.get(7)?,
                    // "alone": there was nothing to compare it with yet; "chapters": only
                    // chapters were looked at (no fingerprints then). Try again.
                    pending: done_mtime != Some(mtime)
                        || source.as_deref() == Some("alone")
                        || (fingerprints && source.as_deref() == Some("chapters")),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    let pending = episodes.iter().filter(|e| e.pending).count();
    if pending == 0 {
        return Ok(());
    }
    if !fingerprints {
        warn!("intro detection: this ffmpeg can't make audio fingerprints (chromaprint); only chapters named Intro are used");
    }
    info!("intro detection: {pending} episodes to analyse");
    let started = std::time::Instant::now();

    // Shows, each episode with its fingerprint once made.
    let mut shows: HashMap<(String, String), Vec<Episode>> = HashMap::new();
    for e in episodes {
        shows.entry(e.group.clone()).or_default().push(e);
    }
    let (mut found, mut none) = (0, 0);
    let mut cache: HashMap<i64, Option<Vec<u32>>> = HashMap::new();
    for eps in shows.values() {
        for e in eps.iter().filter(|e| e.pending) {
            let (intro, source) = match chapter_intro(st, &e.path).await {
                Some(i) => (Some(i), "chapter"),
                None if !fingerprints => (None, "chapters"),
                None => match by_audio(st, e, eps, &mut cache).await {
                    Ok(Some(i)) => (Some(i), "audio"),
                    Ok(None) if partners(e, eps).is_empty() => (None, "alone"),
                    Ok(None) => (None, "none"),
                    Err(err) => {
                        warn!("intro detection: {}: {err:#}", e.path);
                        (None, "none")
                    }
                },
            };
            if intro.is_some() { found += 1 } else { none += 1 }
            let (id, mtime) = (e.id, e.mtime);
            st.db
                .call(move |c| {
                    c.execute(
                        "INSERT OR REPLACE INTO intro (media_id, mtime, start, end, source, analyzed_at) VALUES (?1,?2,?3,?4,?5,?6)",
                        params![id, mtime, intro.map(|i| i.start), intro.map(|i| i.end), source, crate::db::now()],
                    )?;
                    Ok(())
                })
                .await?;
        }
        // Done with this show: its fingerprints can go.
        for e in eps {
            cache.remove(&e.id);
        }
    }
    info!("intro detection: {found} found, {none} without, in {:.0}s", started.elapsed().as_secs_f64());
    Ok(())
}

#[derive(Debug, Clone)]
struct Episode {
    id: i64,
    path: String,
    mtime: i64,
    group: (String, String),
    season: Option<i64>,
    episode: Option<i64>,
    duration: Option<f64>,
    pending: bool,
}

/// Who an episode is compared with: the nearest episodes of its season, else the nearest
/// of other seasons (the theme is usually the same).
fn partners<'a>(e: &Episode, eps: &'a [Episode]) -> Vec<&'a Episode> {
    let others = || eps.iter().filter(|o| o.id != e.id);
    let ep = |x: &Episode| x.episode.unwrap_or(0);
    let mut same: Vec<_> = others().filter(|o| o.season == e.season).collect();
    same.sort_by_key(|o| (ep(o) - ep(e)).abs());
    if same.is_empty() {
        let s = |x: &Episode| x.season.unwrap_or(0);
        same = others().collect();
        same.sort_by_key(|o| ((s(o) - s(e)).abs(), (ep(o) - ep(e)).abs()));
    }
    same.truncate(PARTNERS);
    same
}

async fn by_audio(st: &AppState, e: &Episode, eps: &[Episode], cache: &mut HashMap<i64, Option<Vec<u32>>>) -> Result<Option<Intro>> {
    let partners = partners(e, eps);
    if partners.is_empty() {
        return Ok(None);
    }
    let Some(a) = fingerprint_of(st, e, cache).await? else { return Ok(None) };
    let mut best: Option<(usize, usize)> = None; // start, length in a
    for p in partners {
        let Some(b) = fingerprint_of(st, p, cache).await? else { continue };
        let (a, b) = (a.clone(), b.clone());
        // ~25 M comparisons: a fraction of a second, off the async threads.
        let m = tokio::task::spawn_blocking(move || best_match(&a, &b)).await?;
        if let Some((start, _, len)) = m
            && best.is_none_or(|(_, l)| len > l)
        {
            best = Some((start, len));
        }
    }
    Ok(best.map(|(start, len)| Intro { start: round(start as f64 * ITEM), end: round((start + len) as f64 * ITEM) }))
}

fn round(t: f64) -> f64 {
    (t * 10.0).round() / 10.0
}

/// The fingerprint of an episode's opening minutes: from memory, the database, or ffmpeg.
async fn fingerprint_of(st: &AppState, e: &Episode, cache: &mut HashMap<i64, Option<Vec<u32>>>) -> Result<Option<Vec<u32>>> {
    if let Some(f) = cache.get(&e.id) {
        return Ok(f.clone());
    }
    let (id, mtime) = (e.id, e.mtime);
    let stored: Option<Vec<u8>> = st
        .db
        .call(move |c| {
            Ok(c.query_row("SELECT data FROM fingerprint WHERE media_id = ?1 AND mtime = ?2", params![id, mtime], |r| r.get(0))
                .optional()?)
        })
        .await?;
    let fp = match stored {
        Some(bytes) => Some(from_bytes(&bytes)),
        None => {
            wait_until_idle(st).await;
            let secs = (e.duration.unwrap_or(SEARCH_SECS) * 0.4).clamp(MAX_INTRO, SEARCH_SECS);
            match fingerprint(&st.cfg.transcode.ffmpeg, &e.path, secs).await {
                Ok(fp) => {
                    let bytes: Vec<u8> = fp.iter().flat_map(|v| v.to_le_bytes()).collect();
                    st.db
                        .call(move |c| {
                            c.execute(
                                "INSERT OR REPLACE INTO fingerprint (media_id, mtime, data) VALUES (?1, ?2, ?3)",
                                params![id, mtime, bytes],
                            )?;
                            Ok(())
                        })
                        .await?;
                    Some(fp)
                }
                Err(err) => {
                    warn!("intro detection: no fingerprint for {}: {err:#}", e.path);
                    None
                }
            }
        }
    };
    cache.insert(e.id, fp.clone());
    Ok(fp)
}

/// Fingerprinting takes the Pi's CPU for a few seconds: not while it converts a video.
async fn wait_until_idle(st: &AppState) {
    while st.hls.active() > 0 {
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

fn from_bytes(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Chromaprint fingerprint of the first `secs` seconds of the file's first audio track.
async fn fingerprint(ffmpeg: &str, path: &str, secs: f64) -> Result<Vec<u32>> {
    let out = tokio::process::Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "1", "-t"])
        .arg(format!("{secs:.0}"))
        .arg("-i")
        .arg(path)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn", "-ac", "1", "-ar", "11025", "-f", "chromaprint", "-fp_format", "raw", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("running ffmpeg")?;
    if !out.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let fp = from_bytes(&out.stdout);
    if fp.len() < (MIN_INTRO / ITEM) as usize {
        bail!("no audio to fingerprint");
    }
    Ok(fp)
}

/// The longest stretch the two fingerprints share, if it looks like an intro:
/// (start in `a`, start in `b`, length), in fingerprint values.
fn best_match(a: &[u32], b: &[u32]) -> Option<(usize, usize, usize)> {
    let (min, max) = ((MIN_INTRO / ITEM) as usize, (MAX_INTRO / ITEM) as usize);
    let half = WINDOW / 2;
    let mut best: Option<(usize, usize, usize)> = None;
    let mut errs: Vec<u32> = Vec::with_capacity(a.len().max(b.len()));
    // Every alignment of b against a: a[i] lines up with b[i - shift].
    for shift in -(b.len() as isize - 1)..(a.len() as isize) {
        let from = shift.max(0) as usize;
        let to = a.len().min((b.len() as isize + shift) as usize);
        if to - from < min {
            continue;
        }
        errs.clear();
        errs.extend((from..to).map(|i| (a[i] ^ b[(i as isize - shift) as usize]).count_ones()));
        let mut run: Option<(usize, usize, usize)> = None; // first, last good value (in a), informative ones
        let mut consider = |r: (usize, usize, usize)| {
            let len = r.1 + 1 - r.0;
            // Silence and constant tones match anything like them: most of the run must be
            // sound that changes. A run still going at the end of what was searched has no
            // known end: the same episode twice, not an intro.
            let open_ended = r.1 + WINDOW >= to;
            if len >= min && len <= max && r.2 * 2 >= len && !open_ended && best.is_none_or(|(_, _, l)| len > l) {
                best = Some((r.0, (r.0 as isize - shift) as usize, len));
            }
        };
        // Running sum of the errors in the window centred on each value.
        let mut sum: u32 = errs.iter().take(half).sum();
        for j in 0..errs.len() {
            if j + half < errs.len() {
                sum += errs[j + half];
            }
            if j > half {
                sum -= errs[j - half - 1];
            }
            let n = (j + half + 1).min(errs.len()) - j.saturating_sub(half);
            if sum > n as u32 * MAX_MEAN_BIT_ERRORS || errs[j] > 2 * MAX_MEAN_BIT_ERRORS {
                continue;
            }
            let i = from + j;
            let informative = (i > 0 && a[i - 1] != a[i]) as usize;
            run = match run {
                Some((s, last, k)) if i - last <= MAX_GAP => Some((s, i, k + informative)),
                Some(r) => {
                    consider(r);
                    Some((i, i, informative))
                }
                None => Some((i, i, informative)),
            };
        }
        if let Some(r) = run {
            consider(r);
        }
    }
    best
}

#[derive(Deserialize)]
struct Chapters {
    #[serde(default)]
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Chapter {
    start_time: String,
    end_time: String,
    #[serde(default)]
    tags: HashMap<String, String>,
}

/// A chapter called "Intro", "Opening", "OP"... near the start of the file.
async fn chapter_intro(st: &AppState, path: &str) -> Option<Intro> {
    let out = tokio::process::Command::new(&st.cfg.transcode.ffprobe)
        .args(["-v", "error", "-show_chapters", "-of", "json", "-i", path])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    let parsed: Chapters = serde_json::from_slice(&out.stdout).ok()?;
    parsed.chapters.iter().find_map(|c| {
        let title = c.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case("title"))?.1.trim().to_lowercase();
        let is_intro = ["intro", "opening", "op", "opening credits", "opening theme", "title sequence"].contains(&title.as_str())
            || title.starts_with("intro ")
            || title.starts_with("opening ");
        let (start, end) = (c.start_time.parse::<f64>().ok()?, c.end_time.parse::<f64>().ok()?);
        (is_intro && start < SEARCH_SECS && (5.0..=MAX_INTRO * 2.0).contains(&(end - start)))
            .then_some(Intro { start: round(start), end: round(end) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pseudo-random values standing for an episode's own sound.
    fn noise(seed: u64, n: usize) -> Vec<u32> {
        let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (x >> 32) as u32
            })
            .collect()
    }

    #[test]
    fn finds_the_shared_theme_at_different_times() {
        let theme = noise(99, 400); // ~50 s
        // Episode a: 20 s cold open; b: the theme first. A few bits differ (re-encoding).
        let mut a = noise(1, 160);
        a.extend(theme.iter().map(|v| v ^ 0b101));
        a.extend(noise(2, 2000));
        let mut b = theme.clone();
        b.extend(noise(3, 2500));
        // A few values lost in the middle of a's theme: still one intro.
        for v in &mut a[300..310] {
            *v = !*v;
        }
        let (sa, sb, len) = best_match(&a, &b).unwrap();
        assert!((160..=164).contains(&sa) && sb + 160 == sa, "{sa} {sb}");
        assert!((390..=400).contains(&len), "{len}");
    }

    #[test]
    fn ignores_silence_short_jingles_and_unrelated_episodes() {
        let (a, b) = (noise(1, 3000), noise(2, 3000));
        assert_eq!(best_match(&a, &b), None);
        // Steady background noise: ~5 bits differ everywhere.
        let near: Vec<u32> = a.iter().zip(noise(3, 3000)).map(|(x, r)| x ^ (0..6).fold(0, |m, k| m | 1 << (r >> (5 * k) & 31))).collect();
        assert!(a.iter().zip(&near).map(|(x, y)| (x ^ y).count_ones()).sum::<u32>() as usize > 4 * a.len());
        assert_eq!(best_match(&a, &near), None);
        // 60 s of the same constant value (silence) in both.
        let mut a = noise(1, 1000);
        a.extend(std::iter::repeat_n(7u32, 480));
        let mut b = std::iter::repeat_n(7u32, 480).collect::<Vec<_>>();
        b.extend(noise(2, 1000));
        assert_eq!(best_match(&a, &b), None);
        // The same episode twice (two copies): no end, not an intro.
        let a = noise(1, 1000);
        assert_eq!(best_match(&a, &a.clone()), None);
        // A 5 s logo in common: too short.
        let logo = noise(5, 40);
        let mut a = noise(1, 500);
        a.extend(&logo);
        let mut b = logo.clone();
        b.extend(noise(2, 500));
        assert_eq!(best_match(&a, &b), None);
    }
}
