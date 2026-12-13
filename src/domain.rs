//! Core domain models: tracks, navigation history, playback queue, shuffle/repeat,
//! active destination, and safe validators.

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::spotify::SpotifyTrack;

/// Maximum allowed length for a user-created local playlist name.
pub const MAX_PLAYLIST_NAME_CHARS: usize = 80;

/// A playable track returned by search or stored in the local library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Safe unique identifier (alphanumeric, `-`, `_`).
    pub id: String,
    /// Song title.
    pub title: String,
    /// Artist or channel name.
    pub artist: String,
    /// Track length in seconds (`0` if unknown).
    pub duration_secs: u64,
    /// Validated HTTPS watch URL for `yt-dlp`.
    pub source_url: String,
}

/// Unified queue or playlist entry representing either a direct `yt-dlp` track
/// or a Spotify Web API track resolved on demand via `matcher`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayableItem {
    Local(Track),
    Spotify(SpotifyTrack),
}

impl PlayableItem {
    /// Returns the track ID (`yt-dlp` video ID or Spotify track ID).
    pub fn id(&self) -> &str {
        match self {
            Self::Local(t) => &t.id,
            Self::Spotify(s) => &s.id,
        }
    }

    /// Returns the song title.
    pub fn title(&self) -> &str {
        match self {
            Self::Local(t) => &t.title,
            Self::Spotify(s) => &s.title,
        }
    }

    /// Returns formatted artist name(s).
    pub fn artist_display(&self) -> String {
        match self {
            Self::Local(t) => t.artist.clone(),
            Self::Spotify(s) => s.artists_display(),
        }
    }

    /// Returns album label (`"—"` for direct `yt-dlp` tracks).
    pub fn album_display(&self) -> &str {
        match self {
            Self::Local(_) => "—",
            Self::Spotify(s) => {
                if s.album.is_empty() {
                    "—"
                } else {
                    s.album.as_str()
                }
            }
        }
    }

    /// Returns track duration in seconds.
    pub fn duration_secs(&self) -> u64 {
        match self {
            Self::Local(t) => t.duration_secs,
            Self::Spotify(s) => s.duration_secs,
        }
    }
}

/// Active navigation destination in the Spotify Web UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Home,
    Search,
    Liked,
    Playlists,
    LocalPlaylist,
    Recent,
}

/// Navigable route stored inside Back/Forward browser-style history.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NavRoute {
    #[default]
    Home,
    Search,
    Liked,
    PlaylistsOverview,
    SpotifyPlaylist(String),
    LocalPlaylist(String),
    Recent,
}

/// Browser-like Back/Forward navigation stack (`<` and `>` in the Global Top Bar).
#[derive(Debug, Clone, Default)]
pub struct NavHistory {
    back: Vec<NavRoute>,
    forward: Vec<NavRoute>,
    pub current: NavRoute,
}

impl NavHistory {
    /// Navigates to `target`, pushing the previous route onto `back` and clearing `forward`.
    ///
    /// No-ops if `target` already equals [`Self::current`].
    pub fn navigate(&mut self, target: NavRoute) {
        if self.current == target {
            return;
        }
        let prev = std::mem::replace(&mut self.current, target);
        self.back.push(prev);
        // Cap history depth to keep memory bounded over long listening sessions.
        if self.back.len() > 64 {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// Returns `true` when there is a previous route to return to.
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Returns `true` when there is a forward route to advance to.
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Steps back to the previous route if available and returns the new active route.
    pub fn go_back(&mut self) -> Option<NavRoute> {
        let prev = self.back.pop()?;
        let cur = std::mem::replace(&mut self.current, prev.clone());
        self.forward.push(cur);
        Some(prev)
    }

    /// Steps forward to the next route if available and returns the new active route.
    pub fn go_forward(&mut self) -> Option<NavRoute> {
        let next = self.forward.pop()?;
        let cur = std::mem::replace(&mut self.current, next.clone());
        self.back.push(cur);
        Some(next)
    }

    /// Removes references to a deleted local playlist so Back/Forward never lands on dead IDs.
    pub fn prune_local_playlist(&mut self, playlist_id: &str) {
        self.back
            .retain(|r| !matches!(r, NavRoute::LocalPlaylist(id) if id == playlist_id));
        self.forward
            .retain(|r| !matches!(r, NavRoute::LocalPlaylist(id) if id == playlist_id));
        if matches!(&self.current, NavRoute::LocalPlaylist(id) if id == playlist_id) {
            self.current = NavRoute::Home;
        }
    }

    /// Removes Spotify-account playlist routes on logout while keeping local routes intact.
    pub fn clear_spotify_routes(&mut self) {
        self.back
            .retain(|r| !matches!(r, NavRoute::SpotifyPlaylist(_)));
        self.forward
            .retain(|r| !matches!(r, NavRoute::SpotifyPlaylist(_)));
        if matches!(self.current, NavRoute::SpotifyPlaylist(_)) {
            self.current = NavRoute::PlaylistsOverview;
        }
    }
}

/// Spotify Web repeat modes (`Off -> All -> One`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Cycles through `Off -> All -> One -> Off`.
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// Playback queue supporting Next / Previous navigation.
#[derive(Debug, Clone, Default)]
pub struct QueueState {
    pub tracks: Vec<Track>,
    pub current_index: Option<usize>,
}

impl QueueState {
    /// Replaces the queue and selects `start_index`.
    pub fn set_queue(&mut self, tracks: Vec<Track>, start_index: usize) -> Option<Track> {
        if start_index >= tracks.len() {
            return None;
        }
        self.tracks = tracks;
        self.current_index = Some(start_index);
        self.tracks.get(start_index).cloned()
    }

    /// Returns the currently selected track.
    pub fn current(&self) -> Option<&Track> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    /// Advances to the next track in the queue.
    pub fn next_track(&mut self) -> Option<Track> {
        let idx = self.current_index?;
        let next = idx + 1;
        if next < self.tracks.len() {
            self.current_index = Some(next);
            self.tracks.get(next).cloned()
        } else {
            None
        }
    }

    /// Moves back to the previous track in the queue.
    pub fn prev_track(&mut self) -> Option<Track> {
        let idx = self.current_index?;
        if idx > 0 {
            let prev = idx - 1;
            self.current_index = Some(prev);
            self.tracks.get(prev).cloned()
        } else {
            None
        }
    }
}

/// Builds a Fisher-Yates permutation of `0..len` without modifying the source list.
///
/// When `anchor_idx` is within `0..len`, it is placed at position `0` so the active
/// track stays first in the shuffled traversal and is never immediately repeated.
pub fn build_shuffle_order(len: usize, anchor_idx: Option<usize>, seed: u64) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..len).collect();
    // SplitMix64 step gives a fast, dependency-free PRNG for UI queue shuffling.
    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    for i in (1..len).rev() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let j = (z as usize) % (i + 1);
        order.swap(i, j);
    }

    if let Some(anchor) = anchor_idx
        && anchor < len
        && let Some(pos) = order.iter().position(|&v| v == anchor)
    {
        order.swap(0, pos);
    }
    order
}

/// Computes the next queue index respecting `shuffle_order` and `repeat` semantics.
///
/// - When `user_initiated` is `false` (natural track completion) and `repeat == RepeatMode::One`,
///   returns the current index so the active track replays seamlessly.
/// - When `user_initiated` is `true` (explicit Next click), advances past the current track
///   and wraps around if `repeat == RepeatMode::All`.
pub fn next_queue_index(
    len: usize,
    current_idx: Option<usize>,
    shuffle_order: &[usize],
    repeat: RepeatMode,
    user_initiated: bool,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let cur = current_idx.filter(|&i| i < len)?;
    if !user_initiated && repeat == RepeatMode::One {
        return Some(cur);
    }

    if shuffle_order.len() == len {
        let pos = shuffle_order.iter().position(|&i| i == cur)?;
        return if pos + 1 < shuffle_order.len() {
            Some(shuffle_order[pos + 1])
        } else if repeat == RepeatMode::All {
            shuffle_order.first().copied()
        } else {
            None
        };
    }

    if cur + 1 < len {
        Some(cur + 1)
    } else if repeat == RepeatMode::All {
        Some(0)
    } else {
        None
    }
}

/// Computes the previous queue index respecting `shuffle_order` and `repeat` semantics.
pub fn prev_queue_index(
    len: usize,
    current_idx: Option<usize>,
    shuffle_order: &[usize],
    repeat: RepeatMode,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let cur = current_idx.filter(|&i| i < len)?;

    if shuffle_order.len() == len {
        let pos = shuffle_order.iter().position(|&i| i == cur)?;
        return if pos > 0 {
            Some(shuffle_order[pos - 1])
        } else if repeat == RepeatMode::All {
            shuffle_order.last().copied()
        } else {
            None
        };
    }

    if cur > 0 {
        Some(cur - 1)
    } else if repeat == RepeatMode::All {
        Some(len - 1)
    } else {
        None
    }
}

/// Validates that a track ID is safe for cache filenames (blocks `..`, slashes, spaces).
///
/// # Errors
/// Returns [`AppError::InvalidInput`] if empty, >64 chars, or contains unsafe bytes.
pub fn validate_track_id(id: &str) -> Result<&str, AppError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(AppError::InvalidInput("track ID must be 1..=64 chars".into()));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(AppError::InvalidInput(format!(
            "track ID contains unsafe characters: '{trimmed}'"
        )));
    }
    Ok(trimmed)
}

/// Validates and normalizes a user-created local playlist name.
///
/// Rejects empty names, names exceeding [`MAX_PLAYLIST_NAME_CHARS`], and control characters
/// while preserving Unicode Vietnamese letters.
///
/// # Errors
/// Returns [`AppError::InvalidInput`] on invalid playlist names.
pub fn validate_playlist_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Tên playlist không được để trống.".into(),
        ));
    }
    if trimmed.chars().count() > MAX_PLAYLIST_NAME_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Tên playlist tối đa {MAX_PLAYLIST_NAME_CHARS} ký tự."
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Tên playlist chứa ký tự điều khiển không hợp lệ.".into(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Clamps playback volume to `[0.0, 1.0]`, replacing NaN/infinite values with `0.8`.
pub fn clamp_volume(raw: f32) -> f32 {
    if !raw.is_finite() {
        return 0.8;
    }
    raw.clamp(0.0, 1.0)
}

/// Formats seconds as `m:ss` (or `h:mm:ss` for tracks >= 1 hour).
pub fn format_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}
