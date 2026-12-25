//! Library search: case- and accent-insensitive, and tolerant of a few typos.
//!
//! The search text is looked for anywhere inside the title, show, artist, album and TMDB
//! title (like a "contains" search), allowing a number of typos (a letter missing, extra
//! or wrong, or two letters swapped) that grows with the length of what was typed. A home library
//! is a few thousand rows, so checking every one is quick even on a Pi.

use crate::db::Media;

/// Lowercase without accents, so a search for "amelie" finds "Amélie" and "COEUR" finds
/// "cœur": decompose (é = e + ´), drop the accent marks, and spell out ligatures.
pub fn fold(s: &str) -> String {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    let mut out = String::with_capacity(s.len());
    for c in s.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase) {
        match c {
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            'ø' => out.push('o'),
            'đ' | 'ð' => out.push('d'),
            'ł' => out.push('l'),
            'ı' => out.push('i'),
            _ => out.push(c),
        }
    }
    out
}

/// How many typos a search of this many letters may contain. Short searches must be
/// exact, or "dune" would also find every "done" and "june".
fn allowed_typos(len: usize) -> usize {
    match len {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// The fewest typos that make `needle` appear somewhere in `text`, or None if it takes
/// more than `max`. A typo is a letter missing, extra or wrong, or two neighbouring
/// letters swapped ("matirx" for "matrix").
///
/// This is Levenshtein distance with swaps (the "optimal string alignment" variant), where
/// the match may start and end anywhere in `text` (Sellers' algorithm): the first row is
/// all zeros, and the answer is the best value in the last row. Only the last two columns
/// of the table are kept.
fn typos_within(needle: &[char], text: &[char], max: usize) -> Option<usize> {
    let m = needle.len();
    // cur[i] = typos to match needle[..i] ending at the current position of text;
    // prev and prev2 are the same for the one and two positions before.
    let mut prev2: Vec<usize> = (0..=m).collect();
    let mut prev = prev2.clone();
    let mut cur = vec![0; m + 1];
    let mut best = prev[m];
    for (j, &t) in text.iter().enumerate() {
        cur[0] = 0; // the match may start here
        for i in 1..=m {
            cur[i] = (prev[i - 1] + usize::from(needle[i - 1] != t)) // same or changed letter
                .min(prev[i] + 1) // extra letter in the text
                .min(cur[i - 1] + 1); // letter missing from the text
            if i > 1 && j > 0 && needle[i - 1] == text[j - 1] && needle[i - 2] == t {
                cur[i] = cur[i].min(prev2[i - 2] + 1); // two letters swapped
            }
        }
        best = best.min(cur[m]);
        if best == 0 {
            break;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    (best <= max).then_some(best)
}

/// Keeps the items matching `query` (best matches first, then A–Z), at most `limit`.
pub fn rank(items: Vec<Media>, query: &str, limit: usize) -> Vec<Media> {
    let needle: Vec<char> = fold(query.trim()).chars().collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let max = allowed_typos(needle.len());
    let mut hits: Vec<(usize, String, Media)> = items
        .into_iter()
        .filter_map(|m| {
            let fields = [Some(&m.title), m.show.as_ref(), m.artist.as_ref(), m.album.as_ref(), m.tmdb_title.as_ref()];
            let typos = fields
                .into_iter()
                .flatten()
                .filter_map(|f| typos_within(&needle, &fold(f).chars().collect::<Vec<_>>(), max))
                .min()?;
            Some((typos, fold(&m.title), m))
        })
        .collect();
    hits.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    hits.truncate(limit);
    hits.into_iter().map(|(_, _, m)| m).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typos(needle: &str, text: &str) -> Option<usize> {
        let n: Vec<char> = fold(needle).chars().collect();
        typos_within(&n, &fold(text).chars().collect::<Vec<_>>(), allowed_typos(n.len()))
    }

    #[test]
    fn fold_ignores_case_and_accents() {
        assert_eq!(fold("Amélie"), "amelie");
        assert_eq!(fold("CŒUR"), "coeur");
        assert_eq!(fold("Mötley Crüe"), "motley crue");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Ça ﬁnit"), "ca finit"); // ﬁ ligature
        assert_eq!(fold("Søren Łódź"), "soren lodz");
        assert_eq!(fold("千と千尋"), "千と千尋");
    }

    #[test]
    fn exact_and_accent_free_matches_need_no_typos() {
        assert_eq!(typos("matrix", "The Matrix"), Some(0));
        assert_eq!(typos("amelie", "Le Fabuleux Destin d'Amélie Poulain"), Some(0));
        assert_eq!(typos("coeur", "Cœur de pirate"), Some(0));
        assert_eq!(typos("50%", "50% off"), Some(0));
    }

    #[test]
    fn tolerates_typos() {
        assert_eq!(typos("matrx", "The Matrix"), Some(1)); // missing letter
        assert_eq!(typos("matriix", "The Matrix"), Some(1)); // extra letter
        assert_eq!(typos("metrix", "The Matrix"), Some(1)); // wrong letter
        assert_eq!(typos("interstelar", "Interstellar"), Some(1));
        assert_eq!(typos("breking bed", "Breaking Bad"), Some(2));
        assert_eq!(typos("matirx", "The Matrix"), Some(1)); // swapped letters
        assert_eq!(typos("teh matrix", "The Matrix"), Some(1));
        assert_eq!(typos("amleie", "Amélie"), Some(1)); // swap next to an accent
        assert_eq!(typos("intrestelar", "Interstellar"), Some(2)); // swap + missing letter
        assert_eq!(typos("amelie poulin", "Le Fabuleux Destin d'Amélie Poulain"), Some(1));
    }

    #[test]
    fn rejects_too_many_typos_and_short_fuzzy_matches() {
        assert_eq!(typos("dune", "June"), Some(1)); // 4 letters: one typo allowed
        assert_eq!(typos("up", "Us"), None); // short: must be exact
        assert_eq!(typos("mtrx", "The Matrix"), None); // 2 typos in 4 letters
        assert_eq!(typos("zoolander", "Arrival"), None);
        assert_eq!(typos("amtirx", "The Matrix"), None); // two swaps in 6 letters
    }

    fn media(id: i64, title: &str) -> Media {
        Media {
            id,
            library: "Movies".into(),
            kind: "movie".into(),
            path: format!("/m/{title}.mkv"),
            filename: format!("{title}.mkv"),
            title: title.into(),
            show: None,
            season: None,
            episode: None,
            episode_end: None,
            artist: None,
            album: None,
            track: None,
            year: None,
            size: 0,
            mtime: 0,
            container: None,
            duration: None,
            video_codec: None,
            audio_codec: None,
            width: None,
            height: None,
            added_at: 0,
            position: None,
            watched: false,
            meta_key: None,
            tmdb_title: None,
            tmdb_year: None,
            genres: vec![],
        }
    }

    #[test]
    fn ranks_exact_matches_first() {
        let items = vec![media(1, "The Metrix Reloaded"), media(2, "The Matrix"), media(3, "Arrival")];
        let ids: Vec<i64> = rank(items, "matrix", 10).iter().map(|m| m.id).collect();
        assert_eq!(ids, [2, 1]);
    }
}
