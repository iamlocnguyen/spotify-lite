//! Official Spotify Web API HTTP client (`https://api.spotify.com/v1`) with
//! strict host validation, `401` single-retry token refresh, and `429` backoff.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Method;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use serde::de::DeserializeOwned;
use url::Url;

use crate::auth::token::TokenManager;
use crate::domain::validate_track_id;
use crate::error::AppError;
use crate::spotify::models::{
    RawPaging, RawPlaylist, RawPlaylistItemEntry, RawProfile, RawSavedTrackEntry,
    RawSearchResponse, SpotifyPage, SpotifyPlaylist, SpotifyTrack, SpotifyUserProfile,
    parse_raw_playlist, parse_raw_track,
};

const OFFICIAL_API_BASE: &str = "https://api.spotify.com/v1";
const INLINE_RETRY_MAX_SECS: u64 = 10;
const DEFAULT_RETRY_AFTER_SECS: u64 = 5;
const MAX_COOLDOWN_SECS: u64 = 300;
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Authenticated client for Spotify Web API endpoints with shared `429` cooldown.
#[derive(Clone)]
pub struct SpotifyClient {
    tokens: TokenManager,
    http: reqwest::Client,
    api_base: Url,
    cooldown_until: Arc<Mutex<Option<Instant>>>,
}

impl SpotifyClient {
    /// Creates a client bound to the official `https://api.spotify.com/v1` base URL.
    pub fn new(tokens: TokenManager) -> Self {
        Self::with_base_url(tokens, OFFICIAL_API_BASE)
            .expect("static official Spotify API URL must parse")
    }

    /// Creates a client with a custom base URL (used by `--self-check` with local mock HTTP).
    pub fn with_base_url(tokens: TokenManager, base: &str) -> Result<Self, AppError> {
        let api_base = Url::parse(base)
            .map_err(|e| AppError::InvalidInput(format!("URL Spotify API không hợp lệ: {e}")))?;

        let mut default_headers = HeaderMap::new();
        default_headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        default_headers.insert(ORIGIN, HeaderValue::from_static("https://open.spotify.com"));
        default_headers.insert(REFERER, HeaderValue::from_static("https://open.spotify.com/"));
        default_headers.insert(USER_AGENT, HeaderValue::from_static(BROWSER_USER_AGENT));

        let http = reqwest::Client::builder()
            .https_only(api_base.scheme() == "https")
            .redirect(reqwest::redirect::Policy::none())
            .default_headers(default_headers)
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| AppError::Network(e.without_url().to_string()))?;

        Ok(Self {
            tokens,
            http,
            api_base,
            cooldown_until: Arc::new(Mutex::new(None)),
        })
    }

    /// Clears any active `429` rate-limit cooldown (for example on account logout).
    pub fn clear_cooldown(&self) {
        let mut guard = self
            .cooldown_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    /// Returns the remaining `429` cooldown duration if Spotify recently rate-limited this client.
    pub fn remaining_cooldown(&self) -> Option<Duration> {
        let mut guard = self
            .cooldown_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let until = (*guard)?;
        let now = Instant::now();
        if until > now {
            Some(until.duration_since(now))
        } else {
            *guard = None;
            None
        }
    }

    fn set_cooldown(&self, duration: Duration) {
        let new_until = Instant::now() + duration;
        let mut guard = self
            .cooldown_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(match *guard {
            Some(existing) if existing > new_until => existing,
            _ => new_until,
        });
    }

    fn parse_retry_after_secs(headers: &HeaderMap) -> u64 {
        headers
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_RETRY_AFTER_SECS)
            .clamp(1, MAX_COOLDOWN_SECS)
    }

    /// Validates that `target` strictly matches the trusted API scheme, host, and port
    /// before attaching a `Bearer` token (blocks SSRF or token leakage via tampered `next` URLs).
    fn validate_api_url(&self, target: &Url) -> Result<(), AppError> {
        if target.scheme() != self.api_base.scheme()
            || target.host_str() != self.api_base.host_str()
            || target.port_or_known_default() != self.api_base.port_or_known_default()
        {
            return Err(AppError::InvalidInput(
                "Từ chối gửi token tới URL không thuộc máy chủ Spotify API.".into(),
            ));
        }
        Ok(())
    }

    fn endpoint(&self, path: &str) -> Result<Url, AppError> {
        let base = self.api_base.as_str().trim_end_matches('/');
        let rel = path.trim_start_matches('/');
        Url::parse(&format!("{base}/{rel}"))
            .map_err(|e| AppError::InvalidInput(format!("Tạo URL Spotify API lỗi: {e}")))
    }

    /// Executes an authenticated request with shared `429` cooldown enforcement,
    /// single-retry on `401`, and bounded inline retry for short `Retry-After <= 10s`.
    async fn send_checked(&self, method: Method, url: Url) -> Result<Option<Vec<u8>>, AppError> {
        self.validate_api_url(&url)?;
        let mut rejected_gen = None;

        for attempt in 0..3 {
            // Fail fast during an active 429 cooldown so retries do not extend Spotify's lockout.
            if let Some(rem) = self.remaining_cooldown() {
                let secs = rem.as_secs().max(1);
                return Err(AppError::SpotifyApi(format!(
                    "Spotify đang giới hạn tần suất (429). Vui lòng thử lại sau {secs}s."
                )));
            }

            let (creds, gen_id) = self.tokens.access(rejected_gen).await?;
            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(creds.access_token.expose());
            if let Some(ct) = &creds.client_token {
                req = req.header("client-token", ct.expose());
            }
            let resp = req
                .send()
                .await
                .map_err(|e| AppError::Network(e.without_url().to_string()))?;

            match resp.status().as_u16() {
                200 | 201 => {
                    let body = resp
                        .bytes()
                        .await
                        .map_err(|e| AppError::Network(e.without_url().to_string()))?
                        .to_vec();
                    return Ok(Some(body));
                }
                204 => return Ok(None),
                401 if rejected_gen.is_none() => {
                    rejected_gen = Some(gen_id);
                }
                401 => {
                    return Err(AppError::Auth(
                        "Phiên đăng nhập Spotify hết hiệu lực (401). Hãy đăng nhập lại.".into(),
                    ));
                }
                403 => {
                    return Err(AppError::Auth(
                        "403 Từ chối truy cập: Tài khoản Spotify hiện tại không có quyền thực hiện thao tác này."
                            .into(),
                    ));
                }
                429 => {
                    let wait = Self::parse_retry_after_secs(resp.headers());
                    if attempt < 2 && wait <= INLINE_RETRY_MAX_SECS {
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    } else {
                        self.set_cooldown(Duration::from_secs(wait));
                        return Err(AppError::SpotifyApi(format!(
                            "Spotify đang giới hạn tần suất (429). Vui lòng thử lại sau {wait}s."
                        )));
                    }
                }
                status => {
                    return Err(AppError::SpotifyApi(format!(
                        "Spotify API trả mã lỗi HTTP {status}."
                    )));
                }
            }
        }

        Err(AppError::SpotifyApi(
            "Không thể hoàn tất yêu cầu tới Spotify API sau nhiều lần thử.".into(),
        ))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T, AppError> {
        let bytes = self
            .send_checked(Method::GET, url)
            .await?
            .ok_or_else(|| AppError::SpotifyApi("Spotify API trả phản hồi rỗng.".into()))?;
        serde_json::from_slice::<T>(&bytes).map_err(|e| {
            AppError::SpotifyApi(format!("Không đọc được dữ liệu JSON từ Spotify: {e}"))
        })
    }

    /// Fetches the current authenticated user's profile (`GET /v1/me`).
    pub async fn get_me(&self) -> Result<SpotifyUserProfile, AppError> {
        let url = self.endpoint("me")?;
        let raw: RawProfile = self.get_json(url).await?;
        Ok(raw.into())
    }

    /// Searches tracks on Spotify (`GET /v1/search?type=track`, clamped to `1..=10`).
    pub async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SpotifyTrack>, AppError> {
        let clean = query.trim();
        if clean.is_empty() {
            return Err(AppError::InvalidInput(
                "Hãy nhập tên bài hát hoặc ca sĩ để tìm trên Spotify.".into(),
            ));
        }
        let mut url = self.endpoint("search")?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", clean);
            qp.append_pair("type", "track");
            qp.append_pair("limit", &limit.clamp(1, 10).to_string());
        }
        let raw: RawSearchResponse = self.get_json(url).await?;
        let items = raw.tracks.map(|p| p.items).unwrap_or_default();
        Ok(items
            .into_iter()
            .flatten()
            .filter_map(|t| parse_raw_track(t, None))
            .collect())
    }

    /// Fetches one page of the user's Saved Tracks (`GET /v1/me/tracks`).
    pub async fn get_saved_tracks_page(
        &self,
        next_url: Option<&str>,
        limit: usize,
    ) -> Result<SpotifyPage<SpotifyTrack>, AppError> {
        let url = match next_url {
            Some(next) => Url::parse(next)
                .map_err(|_| AppError::InvalidInput("URL phân trang Spotify không hợp lệ.".into()))?,
            None => {
                let mut u = self.endpoint("me/tracks")?;
                u.query_pairs_mut()
                    .append_pair("limit", &limit.clamp(1, 50).to_string());
                u
            }
        };
        let raw: RawPaging<Option<RawSavedTrackEntry>> = self.get_json(url).await?;
        let items = raw
            .items
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.track.and_then(|t| parse_raw_track(t, None)))
            .collect();
        Ok(SpotifyPage {
            items,
            next: raw.next,
            total: raw.total.unwrap_or(0),
        })
    }

    /// Fetches one page of the user's Playlists (`GET /v1/me/playlists`).
    pub async fn get_my_playlists_page(
        &self,
        next_url: Option<&str>,
        limit: usize,
    ) -> Result<SpotifyPage<SpotifyPlaylist>, AppError> {
        let url = match next_url {
            Some(next) => Url::parse(next)
                .map_err(|_| AppError::InvalidInput("URL phân trang playlist không hợp lệ.".into()))?,
            None => {
                let mut u = self.endpoint("me/playlists")?;
                u.query_pairs_mut()
                    .append_pair("limit", &limit.clamp(1, 50).to_string());
                u
            }
        };
        let raw: RawPaging<Option<RawPlaylist>> = self.get_json(url).await?;
        let items = raw
            .items
            .into_iter()
            .flatten()
            .filter_map(parse_raw_playlist)
            .collect();
        Ok(SpotifyPage {
            items,
            next: raw.next,
            total: raw.total.unwrap_or(0),
        })
    }

    /// Fetches one page of items in a playlist (`GET /v1/playlists/{id}/items`).
    ///
    /// Skips `null` entries, local files (`is_local: true`), and non-track items.
    pub async fn get_playlist_items_page(
        &self,
        playlist_id: &str,
        next_url: Option<&str>,
        limit: usize,
    ) -> Result<SpotifyPage<SpotifyTrack>, AppError> {
        let url = match next_url {
            Some(next) => Url::parse(next)
                .map_err(|_| AppError::InvalidInput("URL phân trang playlist không hợp lệ.".into()))?,
            None => {
                let safe_id = validate_track_id(playlist_id)?;
                let mut u = self.endpoint(&format!("playlists/{safe_id}/items"))?;
                u.query_pairs_mut()
                    .append_pair("limit", &limit.clamp(1, 50).to_string());
                u
            }
        };
        let raw: RawPaging<Option<RawPlaylistItemEntry>> = self.get_json(url).await?;
        let items = raw
            .items
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let outer_local = entry.is_local;
                entry
                    .item
                    .and_then(|t| parse_raw_track(t, outer_local))
            })
            .collect();
        Ok(SpotifyPage {
            items,
            next: raw.next,
            total: raw.total.unwrap_or(0),
        })
    }

    /// Saves one or more Spotify URIs to the user's library (`PUT /v1/me/library`).
    pub async fn save_tracks_to_library(&self, uris: &[String]) -> Result<(), AppError> {
        self.mutate_library(Method::PUT, uris).await
    }

    /// Removes one or more Spotify URIs from the user's library (`DELETE /v1/me/library`).
    pub async fn remove_tracks_from_library(&self, uris: &[String]) -> Result<(), AppError> {
        self.mutate_library(Method::DELETE, uris).await
    }

    async fn mutate_library(&self, method: Method, uris: &[String]) -> Result<(), AppError> {
        if uris.is_empty() || uris.len() > 40 {
            return Err(AppError::InvalidInput(
                "Số lượng URI thư viện Spotify phải từ 1..=40.".into(),
            ));
        }
        for uri in uris {
            let Some(id_part) = uri.strip_prefix("spotify:track:") else {
                return Err(AppError::InvalidInput(format!(
                    "URI bài hát Spotify không hợp lệ: '{uri}'"
                )));
            };
            validate_track_id(id_part)?;
        }

        let mut url = self.endpoint("me/library")?;
        url.query_pairs_mut().append_pair("uris", &uris.join(","));
        let _ = self.send_checked(method, url).await?;
        Ok(())
    }
}
