//! Local persistent library (`Liked`, `Recent`, and `LocalPlaylist` collections)
//! stored safely via atomic temp-file writes in `library.json`.

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::domain::{PlayableItem, Track, validate_playlist_name};
use crate::error::AppError;

const MAX_RECENT: usize = 30;
const MAX_LOCAL_PLAYLISTS: usize = 100;

/// User-created local playlist persisted inside `library.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalPlaylist {
    pub id: String,
    pub name: String,
    pub entries: Vec<PlayableItem>,
    pub created_at_unix: u64,
}

/// User library persisted at `%APPDATA%\spotify-lite\spotify-lite\config\library.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserLibrary {
    pub liked: Vec<Track>,
    pub recent: Vec<Track>,
    pub playlists: Vec<LocalPlaylist>,
}

impl UserLibrary {
    /// Returns `true` if `track_id` is in `Liked`.
    pub fn is_liked(&self, track_id: &str) -> bool {
        self.liked.iter().any(|t| t.id == track_id)
    }

    /// Toggles `track` in `Liked` (idempotent). Returns the new liked state.
    pub fn toggle_like(&mut self, track: &Track) -> bool {
        if let Some(pos) = self.liked.iter().position(|t| t.id == track.id) {
            self.liked.remove(pos);
            false
        } else {
            self.liked.insert(0, track.clone());
            true
        }
    }

    /// Records `track` at the front of `Recent` (deduplicated, capped at 30).
    pub fn record_recent(&mut self, track: &Track) {
        self.recent.retain(|t| t.id != track.id);
        self.recent.insert(0, track.clone());
        if self.recent.len() > MAX_RECENT {
            self.recent.truncate(MAX_RECENT);
        }
    }

    /// Looks up a local playlist by its immutable ID.
    pub fn playlist(&self, playlist_id: &str) -> Option<&LocalPlaylist> {
        self.playlists.iter().find(|p| p.id == playlist_id)
    }

    /// Creates a new local playlist with a validated, unique name and returns its ID.
    ///
    /// # Errors
    /// Returns [`AppError::InvalidInput`] if the name is invalid, duplicated
    /// (case-insensitive), or the playlist cap (`100`) has been reached.
    pub fn create_playlist(&mut self, raw_name: &str, now_unix: u64) -> Result<String, AppError> {
        let name = validate_playlist_name(raw_name)?;
        if self.playlists.len() >= MAX_LOCAL_PLAYLISTS {
            return Err(AppError::InvalidInput(format!(
                "Tối đa {MAX_LOCAL_PLAYLISTS} playlist cục bộ."
            )));
        }
        let lower = name.to_lowercase();
        if self
            .playlists
            .iter()
            .any(|p| p.name.to_lowercase() == lower)
        {
            return Err(AppError::InvalidInput(format!(
                "Playlist '{name}' đã tồn tại."
            )));
        }

        // Generate a collision-free ASCII ID that never matches path separators.
        let mut seq = self.playlists.len() + 1;
        let id = loop {
            let cand = format!("pl_{now_unix}_{seq}");
            if !self.playlists.iter().any(|p| p.id == cand) {
                break cand;
            }
            seq += 1;
        };

        self.playlists.insert(
            0,
            LocalPlaylist {
                id: id.clone(),
                name,
                entries: Vec::new(),
                created_at_unix: now_unix,
            },
        );
        Ok(id)
    }

    /// Renames an existing local playlist after validating uniqueness.
    ///
    /// # Errors
    /// Returns [`AppError::InvalidInput`] if the name is invalid, collides with
    /// another playlist, or `playlist_id` does not exist.
    pub fn rename_playlist(&mut self, playlist_id: &str, raw_name: &str) -> Result<String, AppError> {
        let name = validate_playlist_name(raw_name)?;
        let lower = name.to_lowercase();
        if self
            .playlists
            .iter()
            .any(|p| p.id != playlist_id && p.name.to_lowercase() == lower)
        {
            return Err(AppError::InvalidInput(format!(
                "Playlist '{name}' đã tồn tại."
            )));
        }
        let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return Err(AppError::InvalidInput("Không tìm thấy playlist.".into()));
        };
        pl.name = name.clone();
        Ok(name)
    }

    /// Deletes a local playlist by ID, returning `true` if one was removed.
    pub fn delete_playlist(&mut self, playlist_id: &str) -> bool {
        let before = self.playlists.len();
        self.playlists.retain(|p| p.id != playlist_id);
        self.playlists.len() != before
    }

    /// Appends `item` to `playlist_id` if not already present (deduplicated by track ID).
    ///
    /// Returns `Ok(true)` if added, `Ok(false)` if already in the playlist.
    ///
    /// # Errors
    /// Returns [`AppError::InvalidInput`] if `playlist_id` does not exist.
    pub fn add_item_to_playlist(
        &mut self,
        playlist_id: &str,
        item: &PlayableItem,
    ) -> Result<bool, AppError> {
        let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return Err(AppError::InvalidInput("Không tìm thấy playlist.".into()));
        };
        if pl.entries.iter().any(|t| t.id() == item.id()) {
            return Ok(false);
        }
        pl.entries.push(item.clone());
        Ok(true)
    }

    /// Removes `track_id` from `playlist_id`, returning `true` if removed.
    pub fn remove_item_from_playlist(&mut self, playlist_id: &str, track_id: &str) -> bool {
        let Some(pl) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return false;
        };
        let before = pl.entries.len();
        pl.entries.retain(|t| t.id() != track_id);
        pl.entries.len() != before
    }
}

/// Resolves the default `library.json` path.
pub fn default_library_path() -> Result<PathBuf, AppError> {
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("could not resolve OS config dir".into()))?;
    Ok(dirs.config_dir().join("library.json"))
}

/// Loads [`UserLibrary`] from disk, gracefully returning defaults if missing or corrupt.
pub fn load_library(path: &Path) -> UserLibrary {
    let Ok(raw) = fs::read_to_string(path) else {
        return UserLibrary::default();
    };
    match serde_json::from_str::<UserLibrary>(&raw) {
        Ok(lib) => lib,
        Err(err) => {
            tracing::warn!(
                "Corrupted library.json at '{}', starting fresh: {err}",
                path.display()
            );
            UserLibrary::default()
        }
    }
}

/// Saves [`UserLibrary`] to disk atomically via a temporary sibling file + rename,
/// preventing truncated JSON if the app is closed mid-write.
///
/// # Errors
/// Returns [`AppError::Io`] or [`AppError::InvalidInput`] if serialization or write fails.
pub fn save_library(path: &Path, lib: &UserLibrary) -> Result<(), AppError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::io(format!("creating '{}'", parent.display()), e))?;
    }
    let json = serde_json::to_string_pretty(lib)
        .map_err(|e| AppError::InvalidInput(format!("serializing library: {e}")))?;

    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json)
        .map_err(|e| AppError::io(format!("writing '{}'", tmp_path.display()), e))?;

    // On Windows `rename` replaces existing destination on modern std, with cleanup on error.
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::io(format!("renaming '{}'", path.display()), err));
    }
    Ok(())
}
