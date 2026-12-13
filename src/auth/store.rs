//! Credential storage (`Windows Credential Manager` via `keyring`) and
//! atomic `spotify_config.json` persistence.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::auth::SecretString;
use crate::error::AppError;

const KEYRING_SERVICE: &str = "spotify-lite";
const KEYRING_USER: &str = "spotify_web_session";
const LEGACY_KEYRING_USER: &str = "spotify_refresh_token";

/// Persistence abstraction for the serialized Spotify session payload.
pub trait TokenStore: Send + Sync {
    /// Loads the stored session payload, returning `Ok(None)` when absent.
    fn load(&self) -> Result<Option<SecretString>, AppError>;
    /// Persists a new session payload securely.
    fn save(&self, token: &SecretString) -> Result<(), AppError>;
    /// Deletes any stored session payload (`Ok(())` if already absent).
    fn delete(&self) -> Result<(), AppError>;
}

/// Stores the Spotify session payload inside Windows Credential Manager (`keyring`).
#[derive(Debug, Default)]
pub struct KeyringTokenStore;

impl KeyringTokenStore {
    fn entry(user: &str) -> Result<keyring::Entry, AppError> {
        keyring::Entry::new(KEYRING_SERVICE, user)
            .map_err(|e| AppError::Auth(format!("Không mở được Credential Manager: {e}")))
    }
}

impl TokenStore for KeyringTokenStore {
    fn load(&self) -> Result<Option<SecretString>, AppError> {
        let entry = Self::entry(KEYRING_USER)?;
        match entry.get_password() {
            Ok(secret) if !secret.trim().is_empty() => Ok(Some(SecretString::new(secret))),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(AppError::Auth(format!(
                "Không đọc được phiên đăng nhập từ Credential Manager: {err}"
            ))),
        }
    }

    fn save(&self, token: &SecretString) -> Result<(), AppError> {
        let entry = Self::entry(KEYRING_USER)?;
        entry.set_password(token.expose()).map_err(|e| {
            AppError::Auth(format!(
                "Không lưu được phiên đăng nhập vào Credential Manager: {e}"
            ))
        })
    }

    fn delete(&self) -> Result<(), AppError> {
        let entry = Self::entry(KEYRING_USER)?;
        let primary_res = match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(AppError::Auth(format!(
                "Không xoá được phiên đăng nhập khỏi Credential Manager: {err}"
            ))),
        };
        if let Ok(legacy) = Self::entry(LEGACY_KEYRING_USER) {
            let _ = legacy.delete_credential();
        }
        primary_res
    }
}

/// In-memory [`TokenStore`] used by `--self-check` without touching OS credentials.
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    slot: Mutex<Option<String>>,
}

impl TokenStore for MemoryTokenStore {
    fn load(&self) -> Result<Option<SecretString>, AppError> {
        let guard = self
            .slot
            .lock()
            .map_err(|_| AppError::Auth("MemoryTokenStore lock poisoned".into()))?;
        Ok(guard.as_ref().map(|s| SecretString::new(s.clone())))
    }

    fn save(&self, token: &SecretString) -> Result<(), AppError> {
        let mut guard = self
            .slot
            .lock()
            .map_err(|_| AppError::Auth("MemoryTokenStore lock poisoned".into()))?;
        *guard = Some(token.expose().to_owned());
        Ok(())
    }

    fn delete(&self) -> Result<(), AppError> {
        let mut guard = self
            .slot
            .lock()
            .map_err(|_| AppError::Auth("MemoryTokenStore lock poisoned".into()))?;
        *guard = None;
        Ok(())
    }
}

/// Non-secret Spotify session metadata persisted in `%APPDATA%\spotify-lite\...\spotify_config.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotifyAppConfig {
    pub authorized_at_unix: Option<u64>,
    pub cached_display_name: Option<String>,
}

/// Resolves the default `spotify_config.json` path.
pub fn default_spotify_config_path() -> Result<PathBuf, AppError> {
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("Không xác định được thư mục cấu hình OS".into()))?;
    Ok(dirs.config_dir().join("spotify_config.json"))
}

/// Loads [`SpotifyAppConfig`] gracefully, falling back to defaults if missing or corrupt.
pub fn load_spotify_config(path: &Path) -> SpotifyAppConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return SpotifyAppConfig::default();
    };
    serde_json::from_str::<SpotifyAppConfig>(&raw).unwrap_or_default()
}

/// Atomically writes [`SpotifyAppConfig`] via a temporary sibling file and rename.
pub fn save_spotify_config(path: &Path, cfg: &SpotifyAppConfig) -> Result<(), AppError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::io(format!("creating '{}'", parent.display()), e))?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| AppError::InvalidInput(format!("serializing spotify_config: {e}")))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, json).map_err(|e| AppError::io(format!("writing '{}'", tmp.display()), e))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io(format!("renaming '{}'", path.display()), err));
    }
    Ok(())
}
