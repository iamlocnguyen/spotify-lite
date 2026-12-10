//! Core domain models: tracks, playback queue, active tab, and safe validators.

use serde::{Deserialize, Serialize};

use crate::error::AppError;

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

/// Active tab in the minimalist player UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Search,
    Liked,
    Recent,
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
