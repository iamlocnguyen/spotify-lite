//! Unicode-aware Vietnamese/English track matcher mapping a [`SpotifyTrack`]
//! to an ad-free `yt-dlp` playable [`Track`] with persistent `match_cache.json`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::domain::{Track, validate_track_id};
use crate::error::AppError;
use crate::provider;
use crate::spotify::SpotifyTrack;

/// Minimum score required to auto-select a candidate without user intervention.
pub const AUTO_MATCH_MIN_SCORE: i32 = 70;
const MAX_DURATION_DIFF_SECS: u64 = 30;
const VERSION_TAGS: &[&str] = &[
    "live",
    "cover",
    "remix",
    "karaoke",
    "instrumental",
    "sped up",
    "slowed",
    "nightcore",
    "8d",
    "lofi",
    "beat",
    "acoustic",
];

/// Candidate `yt-dlp` track paired with its heuristic confidence score (`None` if rejected).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedCandidate {
    pub track: Track,
    pub score: Option<i32>,
}

/// Persistent mapping from `spotify_track_id -> Track` stored under `%LOCALAPPDATA%`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchCache {
    pub entries: HashMap<String, Track>,
}

/// Resolves the default `match_cache.json` path.
pub fn default_match_cache_path() -> Result<PathBuf, AppError> {
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("Không xác định được thư mục data OS".into()))?;
    Ok(dirs.data_local_dir().join("match_cache.json"))
}

/// Loads [`MatchCache`] from disk, gracefully returning empty defaults if missing/corrupt.
pub fn load_match_cache(path: &Path) -> MatchCache {
    let Ok(raw) = fs::read_to_string(path) else {
        return MatchCache::default();
    };
    serde_json::from_str::<MatchCache>(&raw).unwrap_or_default()
}

/// Atomically writes [`MatchCache`] to disk.
pub fn save_match_cache(path: &Path, cache: &MatchCache) -> Result<(), AppError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::io(format!("creating '{}'", parent.display()), e))?;
    }
    let json = serde_json::to_string_pretty(cache)
        .map_err(|e| AppError::InvalidInput(format!("serializing match_cache: {e}")))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, json).map_err(|e| AppError::io(format!("writing '{}'", tmp.display()), e))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io(format!("renaming '{}'", path.display()), err));
    }
    Ok(())
}

/// Normalizes text to NFC lowercase alphanumeric space-separated tokens.
fn normalize_tokens(s: &str) -> String {
    s.nfc()
        .collect::<String>()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Folds Vietnamese/Latin diacritics to ASCII-like base letters (`đ` -> `d`) for fuzzy matching.
fn fold_diacritics(s: &str) -> String {
    normalize_tokens(s)
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .replace('đ', "d")
}

fn contains_phrase(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {haystack} ").contains(&format!(" {needle} "))
}

/// Strips trailing `" - Remastered..."` / `"(Remastered...)"` metadata noise while
/// keeping meaningful version tags such as `Remix`, `Live`, and `Acoustic`.
pub fn strip_remaster_suffix(title: &str) -> String {
    let mut cleaned = title.trim().to_owned();
    let lower = cleaned.to_lowercase();
    for marker in [" - remaster", " (remaster", " [remaster"] {
        if let Some(idx) = lower.find(marker) {
            cleaned.truncate(idx);
            break;
        }
    }
    cleaned.trim().to_owned()
}

/// Computes a confidence score (`>= 70` recommended) for matching a Spotify track
/// against a `yt-dlp` search candidate. Returns `None` if duration or core tokens mismatch.
pub fn score_candidate(
    spotify_title: &str,
    spotify_artist: &str,
    expected_secs: u64,
    candidate_title: &str,
    candidate_channel: &str,
    candidate_secs: u64,
) -> Option<i32> {
    if expected_secs == 0 || candidate_secs == 0 {
        return None;
    }
    let diff = candidate_secs.abs_diff(expected_secs);
    if diff > MAX_DURATION_DIFF_SECS {
        return None;
    }

    let clean_title = strip_remaster_suffix(spotify_title);
    let title_fold = fold_diacritics(&clean_title);
    let artist_fold = fold_diacritics(spotify_artist);
    let cand_title_fold = fold_diacritics(candidate_title);
    let cand_chan_fold = fold_diacritics(candidate_channel);

    let words: Vec<&str> = title_fold.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    let hit = words
        .iter()
        .filter(|w| contains_phrase(&cand_title_fold, w))
        .count();
    if hit * 10 < words.len() * 6 {
        return None;
    }

    // Require artist match in either candidate title or channel name (or word-level for multi-word artists).
    let artist_words: Vec<&str> = artist_fold.split_whitespace().collect();
    let artist_ok = contains_phrase(&cand_title_fold, &artist_fold)
        || contains_phrase(&cand_chan_fold, &artist_fold)
        || (!artist_words.is_empty()
            && artist_words.iter().all(|w| {
                contains_phrase(&cand_title_fold, w) || contains_phrase(&cand_chan_fold, w)
            }));
    if !artist_ok {
        return None;
    }

    let mut score = (40 * hit as i32) / words.len() as i32 + 25 + (30 - diff as i32);
    if contains_phrase(&normalize_tokens(candidate_title), &normalize_tokens(&clean_title)) {
        score += 10;
    }
    if cand_chan_fold.ends_with(" topic") || contains_phrase(&cand_title_fold, "official audio") {
        score += 10;
    }
    for tag in VERSION_TAGS {
        if contains_phrase(&cand_title_fold, tag) != contains_phrase(&title_fold, tag) {
            score -= 30;
        }
    }

    (score >= AUTO_MATCH_MIN_SCORE).then_some(score)
}

/// Queries `yt-dlp` for up to 8 candidate streams matching `spotify_track` and ranks them.
pub async fn search_candidates_for_spotify_track(
    sp: &SpotifyTrack,
) -> Result<Vec<MatchedCandidate>, AppError> {
    let clean_title = strip_remaster_suffix(&sp.title);
    let query = if sp.artists.is_empty() {
        clean_title
    } else {
        format!("{} - {}", sp.primary_artist(), clean_title)
    };
    let raw_candidates = provider::search_tracks(&query, 8).await?;
    let mut ranked: Vec<MatchedCandidate> = raw_candidates
        .into_iter()
        .map(|track| {
            let score = score_candidate(
                &sp.title,
                sp.primary_artist(),
                sp.duration_secs,
                &track.title,
                &track.artist,
                track.duration_secs,
            );
            MatchedCandidate { track, score }
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.score
            .unwrap_or(i32::MIN)
            .cmp(&a.score.unwrap_or(i32::MIN))
            .then_with(|| {
                a.track
                    .duration_secs
                    .abs_diff(sp.duration_secs)
                    .cmp(&b.track.duration_secs.abs_diff(sp.duration_secs))
            })
    });
    Ok(ranked)
}

/// Resolves a playable `yt-dlp` [`Track`] for `sp`, checking `match_cache.json` first.
///
/// Returns `(Option<best_track>, all_candidates)` so the UI can either play immediately
/// or present candidate choices when automatic confidence is below [`AUTO_MATCH_MIN_SCORE`].
pub async fn resolve_spotify_track(
    sp: &SpotifyTrack,
    cache_path: Option<&Path>,
) -> Result<(Option<Track>, Vec<MatchedCandidate>), AppError> {
    validate_track_id(&sp.id)?;
    if let Some(path) = cache_path {
        let cache = load_match_cache(path);
        if let Some(cached) = cache.entries.get(&sp.id)
            && validate_track_id(&cached.id).is_ok()
        {
            return Ok((Some(cached.clone()), Vec::new()));
        }
    }

    let candidates = search_candidates_for_spotify_track(sp).await?;
    let best = candidates
        .first()
        .filter(|c| c.score.is_some())
        .map(|c| c.track.clone());

    if let (Some(best_track), Some(path)) = (&best, cache_path) {
        let mut cache = load_match_cache(path);
        cache.entries.insert(sp.id.clone(), best_track.clone());
        let _ = save_match_cache(path, &cache);
    }

    Ok((best, candidates))
}

/// Records a user-chosen override in `match_cache.json` for a Spotify track ID.
pub fn override_match_cache(
    cache_path: &Path,
    spotify_track_id: &str,
    chosen: &Track,
) -> Result<(), AppError> {
    let safe_sp_id = validate_track_id(spotify_track_id)?;
    validate_track_id(&chosen.id)?;
    let mut cache = load_match_cache(cache_path);
    cache.entries.insert(safe_sp_id.to_owned(), chosen.clone());
    save_match_cache(cache_path, &cache)
}
