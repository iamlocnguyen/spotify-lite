//! Normal-user Spotify authentication module using a short-lived WebView2
//! subprocess (`--auth-webview`) against `accounts.spotify.com` -> `open.spotify.com`.

pub mod store;
pub mod token;
pub mod webview;

use std::fmt;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::error::AppError;

/// Standard Spotify login URL redirecting to the Spotify Web Player.
pub const SPOTIFY_WEB_LOGIN_URL: &str =
    "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F";
/// Spotify Web Player URL used for silent background token refresh.
pub const SPOTIFY_WEB_PLAYER_URL: &str = "https://open.spotify.com/";

const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const SILENT_REFRESH_TIMEOUT: Duration = Duration::from_secs(20);

/// Wrapper for secret strings (access tokens, serialized credentials) that masks contents
/// as `***` in `Debug` output, never implements `Display` or `Serialize`, and zeroes bytes on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a raw secret string.
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    /// Exposes the underlying secret strictly at HTTP/storage boundaries.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        // SAFETY: `0u8` is valid UTF-8, and `self` is being dropped so no references remain.
        unsafe {
            self.0.as_bytes_mut().fill(0);
        }
        self.0.clear();
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// Authenticated Spotify web-player session payload received from `--auth-webview`.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebSessionPayload {
    pub access_token: String,
    pub expires_at_ms: u64,
    #[serde(default)]
    pub client_token: Option<String>,
}

impl fmt::Debug for WebSessionPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSessionPayload")
            .field("access_token", &"***")
            .field("expires_at_ms", &self.expires_at_ms)
            .field(
                "client_token",
                &self.client_token.as_ref().map(|_| "***"),
            )
            .finish()
    }
}

/// Current Spotify account authentication state displayed in the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStatus {
    Guest,
    LoggingIn,
    LoggedIn { display_name: String },
    NeedsReauth,
}

/// Opens the normal Spotify login page inside `--auth-webview`, captures the authenticated
/// web-player session once login completes, closes WebView2 immediately, and persists it.
pub async fn login_with_webview(tokens: &token::TokenManager) -> Result<(), AppError> {
    let payload = run_webview_session(false, SPOTIFY_WEB_LOGIN_URL, LOGIN_TIMEOUT).await?;
    tokens.apply_login_session(payload).await
}

/// Silently refreshes the web-player access token via a hidden `--auth-webview --silent`
/// subprocess using the persisted isolated WebView2 session cookies.
pub async fn refresh_web_session_silent() -> Result<WebSessionPayload, AppError> {
    run_webview_session(true, SPOTIFY_WEB_PLAYER_URL, SILENT_REFRESH_TIMEOUT).await
}

async fn run_webview_session(
    silent: bool,
    target_url: &str,
    wait_limit: Duration,
) -> Result<WebSessionPayload, AppError> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::io("resolving current executable for WebView login", e))?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--auth-webview");
    if silent {
        cmd.arg("--silent");
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::io("spawning --auth-webview subprocess", e))?;

    let mut child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| AppError::Auth("Không mở được pipe gửi lệnh tới WebView2.".into()))?;
    let child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Auth("Không mở được pipe nhận kết quả từ WebView2.".into()))?;

    child_stdin
        .write_all(format!("OPEN {target_url}\n").as_bytes())
        .await
        .map_err(|e| AppError::io("writing OPEN URL to WebView2 stdin", e))?;
    child_stdin
        .flush()
        .await
        .map_err(|e| AppError::io("flushing WebView2 stdin", e))?;

    let mut lines = BufReader::new(child_stdout).lines();
    let read_res = timeout(wait_limit, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(json) = line.strip_prefix("SESSION ") {
                if let Ok(payload) = serde_json::from_str::<WebSessionPayload>(json.trim()) {
                    return Ok(Some(payload));
                }
            } else if line.trim() == "AUTH_EVENT SESSION_EXPIRED" {
                return Err(AppError::Auth(
                    "Phiên đăng nhập Spotify đã hết hạn. Hãy đăng nhập lại.".into(),
                ));
            }
        }
        Ok(None)
    })
    .await;

    // Close stdin immediately so the WebView2 child exits and releases 100% of its RAM.
    drop(child_stdin);

    match read_res {
        Ok(Ok(Some(payload))) => {
            let _ = timeout(Duration::from_secs(2), child.wait()).await;
            Ok(payload)
        }
        Ok(Ok(None)) => {
            let status = timeout(Duration::from_secs(2), child.wait())
                .await
                .ok()
                .and_then(|r| r.ok())
                .and_then(|s| s.code());
            match status {
                Some(webview::EXIT_WEBVIEW_MISSING) => Err(AppError::Auth(
                    "Máy thiếu Microsoft Edge WebView2 Runtime nên không mở được cửa sổ đăng nhập."
                        .into(),
                )),
                Some(webview::EXIT_WEBVIEW_INIT_FAILED) => Err(AppError::Auth(
                    "Không khởi tạo được cửa sổ đăng nhập WebView2.".into(),
                )),
                _ if silent => Err(AppError::Auth(
                    "Phiên đăng nhập Spotify đã hết hạn. Hãy đăng nhập lại.".into(),
                )),
                _ => Err(AppError::AuthCancelled),
            }
        }
        Ok(Err(err)) => {
            let _ = timeout(Duration::from_secs(1), child.wait()).await;
            Err(err)
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = timeout(Duration::from_secs(1), child.wait()).await;
            if silent {
                Err(AppError::Auth(
                    "Phiên đăng nhập Spotify đã hết hạn. Hãy đăng nhập lại.".into(),
                ))
            } else {
                Err(AppError::Auth(
                    "Hết thời gian chờ đăng nhập (5 phút).".into(),
                ))
            }
        }
    }
}

/// Logs out of Spotify and deletes stored credentials, Spotify caches, and WebView2 profile data.
pub async fn logout_and_wipe(tokens: &token::TokenManager) -> Result<(), AppError> {
    tokens.logout().await?;
    if let Some(wv_dir) = webview::webview_auth_data_dir()
        && wv_dir.exists()
    {
        // Retry briefly in case an exiting WebView2 child is still releasing file handles.
        for _ in 0..5 {
            if std::fs::remove_dir_all(&wv_dir).is_ok() || !wv_dir.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if let Some(dirs) = directories::ProjectDirs::from("io", "spotify-lite", "spotify-lite") {
        let _ = std::fs::remove_file(dirs.data_local_dir().join("match_cache.json"));
        let _ = std::fs::remove_file(dirs.data_local_dir().join("spotify_cache.json"));
    }
    Ok(())
}
