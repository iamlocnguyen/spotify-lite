//! Defensive Spotify Web API models handling optional/null fields, local files,
//! and the 2026 `/playlists/{id}/items` (`item` vs legacy `track`) schema.

use serde::{Deserialize, Serialize};

use crate::domain::validate_track_id;

/// Current authenticated Spotify user profile (`GET /v1/me`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyUserProfile {
    pub id: String,
    pub display_name: String,
}

/// Normalized track metadata returned by Spotify Web API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyTrack {
    pub id: String,
    pub uri: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_secs: u64,
    pub external_url: Option<String>,
}

impl SpotifyTrack {
    /// Returns the primary artist name, falling back to `"Nghệ sĩ chưa rõ"`.
    pub fn primary_artist(&self) -> &str {
        self.artists
            .first()
            .map(String::as_str)
            .unwrap_or("Nghệ sĩ chưa rõ")
    }

    /// Formats all artists separated by `", "`.
    pub fn artists_display(&self) -> String {
        if self.artists.is_empty() {
            "Nghệ sĩ chưa rõ".into()
        } else {
            self.artists.join(", ")
        }
    }
}

/// Normalized Spotify playlist summary (`GET /v1/me/playlists`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyPlaylist {
    pub id: String,
    pub name: String,
    pub owner_name: String,
    pub total_items: usize,
    pub external_url: Option<String>,
}

/// Paginated response returned by Spotify collection endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyPage<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
    pub total: usize,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawProfile {
    pub id: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawExternalUrls {
    pub spotify: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawArtist {
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawAlbum {
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawTrack {
    pub id: Option<String>,
    pub uri: Option<String>,
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub is_local: Option<bool>,
    pub duration_ms: Option<u64>,
    pub artists: Option<Vec<Option<RawArtist>>>,
    pub album: Option<RawAlbum>,
    pub external_urls: Option<RawExternalUrls>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawSearchResponse {
    pub tracks: Option<RawPaging<Option<RawTrack>>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPaging<T> {
    #[serde(default)]
    pub items: Vec<T>,
    pub next: Option<String>,
    pub total: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawSavedTrackEntry {
    #[serde(alias = "item")]
    pub track: Option<RawTrack>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistItemEntry {
    pub is_local: Option<bool>,
    #[serde(alias = "track")]
    pub item: Option<RawTrack>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistOwner {
    pub display_name: Option<String>,
    pub id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylistItemsCount {
    pub total: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawPlaylist {
    pub id: Option<String>,
    pub name: Option<String>,
    pub owner: Option<RawPlaylistOwner>,
    #[serde(alias = "tracks")]
    pub items: Option<RawPlaylistItemsCount>,
    pub external_urls: Option<RawExternalUrls>,
}

impl From<RawProfile> for SpotifyUserProfile {
    fn from(raw: RawProfile) -> Self {
        let id = raw.id.unwrap_or_else(|| "spotify_user".into());
        let display_name = raw
            .display_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        Self { id, display_name }
    }
}

/// Converts a raw Spotify track JSON object into [`SpotifyTrack`], filtering out
/// `null` entries, local files, podcasts/episodes, and malformed IDs.
pub(crate) fn parse_raw_track(raw: RawTrack, outer_is_local: Option<bool>) -> Option<SpotifyTrack> {
    if outer_is_local == Some(true) || raw.is_local == Some(true) {
        return None;
    }
    if let Some(kind) = raw.item_type.as_deref()
        && kind != "track"
    {
        return None;
    }

    let raw_id = raw.id?;
    let safe_id = validate_track_id(&raw_id).ok()?.to_owned();
    let title = raw.name.filter(|s| !s.trim().is_empty())?;
    let uri = raw
        .uri
        .filter(|u| u.starts_with("spotify:track:"))
        .unwrap_or_else(|| format!("spotify:track:{safe_id}"));

    let artists: Vec<String> = raw
        .artists
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|a| a.name)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    let album = raw
        .album
        .and_then(|a| a.name)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();

    let duration_secs = raw.duration_ms.map(|ms| (ms + 500) / 1000).unwrap_or(0);
    let external_url = raw
        .external_urls
        .and_then(|u| u.spotify)
        .filter(|u| u.starts_with("https://open.spotify.com/"));

    Some(SpotifyTrack {
        id: safe_id,
        uri,
        title,
        artists,
        album,
        duration_secs,
        external_url,
    })
}

pub(crate) fn parse_raw_playlist(raw: RawPlaylist) -> Option<SpotifyPlaylist> {
    let raw_id = raw.id?;
    let safe_id = validate_track_id(&raw_id).ok()?.to_owned();
    let name = raw
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Playlist chưa đặt tên".into());
    let owner_name = raw
        .owner
        .and_then(|o| o.display_name.or(o.id))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Spotify".into());
    let total_items = raw.items.and_then(|i| i.total).unwrap_or(0);
    let external_url = raw
        .external_urls
        .and_then(|u| u.spotify)
        .filter(|u| u.starts_with("https://open.spotify.com/"));

    Some(SpotifyPlaylist {
        id: safe_id,
        name,
        owner_name,
        total_items,
        external_url,
    })
}
