//! Local persistent library (`Liked` & `Recent` tracks) stored as JSON.

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::domain::Track;
use crate::error::AppError;

const MAX_RECENT: usize = 30;

/// User library persisted at `%APPDATA%\spotify-lite\spotify-lite\config\library.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserLibrary {
    pub liked: Vec<Track>,
    pub recent: Vec<Track>,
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
            tracing::warn!("Corrupted library.json at '{}', starting fresh: {err}", path.display());
            UserLibrary::default()
        }
    }
}

/// Saves [`UserLibrary`] to disk as pretty JSON.
pub fn save_library(path: &Path, lib: &UserLibrary) -> Result<(), AppError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::io(format!("creating '{}'", parent.display()), e))?;
    }
    let json = serde_json::to_string_pretty(lib)
        .map_err(|e| AppError::InvalidInput(format!("serializing library: {e}")))?;
    fs::write(path, json).map_err(|e| AppError::io(format!("writing '{}'", path.display()), e))
}
