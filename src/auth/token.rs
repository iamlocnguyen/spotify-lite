//! Single-flight Spotify Web Session [`TokenManager`] preventing refresh races,
//! guarding logout ordering, and masking tokens from logs or aborted UI tasks.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::auth::store::TokenStore;
use crate::auth::{SecretString, WebSessionPayload};
use crate::error::AppError;

/// Safety margin before `expires_at_ms` to proactively refresh an access token.
const EXPIRY_MARGIN_MS: u64 = 60_000;

/// Future returned by a pluggable [`SessionRefresher`].
pub type RefreshFuture = Pin<Box<dyn Future<Output = Result<WebSessionPayload, AppError>> + Send>>;

/// Callback invoked single-flight when an access token is expired or rejected with `401`.
pub type SessionRefresher = Arc<dyn Fn() -> RefreshFuture + Send + Sync>;

/// Active bearer credentials attached to Spotify Web API requests.
#[derive(Debug, Clone)]
pub struct SessionCredentials {
    pub access_token: SecretString,
    pub client_token: Option<SecretString>,
}

#[derive(Debug)]
struct Session {
    access: SecretString,
    client_token: Option<SecretString>,
    expires_at_ms: u64,
    generation: u64,
}

#[derive(Debug, Default)]
struct ManagerState {
    session: Option<Session>,
    logout_seq: u64,
}

#[derive(Serialize, Deserialize)]
struct PersistedSession {
    access_token: String,
    expires_at_ms: u64,
    #[serde(default)]
    client_token: Option<String>,
}

/// Manages Spotify Web Session tokens with single-flight locking and atomic logout fencing.
#[derive(Clone)]
pub struct TokenManager {
    inner: Arc<TokenManagerInner>,
}

struct TokenManagerInner {
    state: Mutex<ManagerState>,
    refresh_mutex: AsyncMutex<()>,
    store: Arc<dyn TokenStore>,
    refresher: SessionRefresher,
}

impl TokenManager {
    /// Creates a [`TokenManager`] backed by `--auth-webview --silent` for background refresh.
    pub fn new(store: Arc<dyn TokenStore>) -> Self {
        Self::with_refresher(
            store,
            Arc::new(|| Box::pin(crate::auth::refresh_web_session_silent())),
        )
    }

    /// Creates a [`TokenManager`] with a custom refresher callback (used by `--self-check`).
    pub fn with_refresher(store: Arc<dyn TokenStore>, refresher: SessionRefresher) -> Self {
        Self {
            inner: Arc::new(TokenManagerInner {
                state: Mutex::new(ManagerState::default()),
                refresh_mutex: AsyncMutex::new(()),
                store,
                refresher,
            }),
        }
    }

    /// Persists a newly captured interactive web session and marks it active in memory.
    ///
    /// Saves to [`TokenStore`] *before* committing in-memory state so a storage failure
    /// never leaves the app falsely authenticated.
    pub async fn apply_login_session(&self, payload: WebSessionPayload) -> Result<(), AppError> {
        let now_ms = current_unix_ms();
        if payload.access_token.trim().is_empty()
            || payload.access_token.contains(['\r', '\n'])
            || payload.expires_at_ms <= now_ms
        {
            return Err(AppError::Auth(
                "Phiên đăng nhập Spotify trả về không hợp lệ hoặc đã hết hạn.".into(),
            ));
        }

        let persisted = serialize_session(&payload)?;
        self.inner.store.save(&persisted)?;

        let mut guard = self
            .inner
            .state
            .lock()
            .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
        let next_gen = guard
            .session
            .as_ref()
            .map_or(1, |s| s.generation.wrapping_add(1).max(1));
        guard.session = Some(Session {
            access: SecretString::new(payload.access_token),
            client_token: payload.client_token.map(SecretString::new),
            expires_at_ms: payload.expires_at_ms,
            generation: next_gen,
        });
        Ok(())
    }

    /// Restores a previously stored session from [`TokenStore`], silently refreshing if expired.
    ///
    /// Returns `Ok(false)` when no stored session exists (fresh guest user).
    pub async fn restore_from_store(&self) -> Result<bool, AppError> {
        let Some(raw) = self.inner.store.load()? else {
            return Ok(false);
        };
        let Ok(parsed) = serde_json::from_str::<PersistedSession>(raw.expose()) else {
            let _ = self.inner.store.delete();
            return Ok(false);
        };
        if parsed.access_token.trim().is_empty() {
            let _ = self.inner.store.delete();
            return Ok(false);
        }

        {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
            guard.session = Some(Session {
                access: SecretString::new(parsed.access_token),
                client_token: parsed.client_token.map(SecretString::new),
                expires_at_ms: parsed.expires_at_ms,
                generation: 1,
            });
        }

        self.access(None).await?;
        Ok(true)
    }

    /// Returns valid `(SessionCredentials, generation)`, refreshing single-flight if expired
    /// or if `rejected_gen` matches the active generation (after HTTP `401`).
    ///
    /// Runs inside an independent `tokio::spawn` so cancelling an `iced` UI task never
    /// abandons an in-flight refresh.
    pub async fn access(
        &self,
        rejected_gen: Option<u64>,
    ) -> Result<(SessionCredentials, u64), AppError> {
        let this = self.clone();
        tokio::spawn(async move { this.access_single_flight(rejected_gen).await })
            .await
            .map_err(|_| AppError::Auth("Tác vụ làm mới phiên Spotify bị gián đoạn.".into()))?
    }

    async fn access_single_flight(
        &self,
        rejected_gen: Option<u64>,
    ) -> Result<(SessionCredentials, u64), AppError> {
        let (gen_before, logout_seq_before) = {
            let guard = self
                .inner
                .state
                .lock()
                .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
            let session = guard
                .session
                .as_ref()
                .ok_or_else(|| AppError::Auth("Bạn chưa đăng nhập Spotify.".into()))?;
            if is_fresh(session.expires_at_ms) && rejected_gen != Some(session.generation) {
                return Ok((
                    SessionCredentials {
                        access_token: session.access.clone(),
                        client_token: session.client_token.clone(),
                    },
                    session.generation,
                ));
            }
            (session.generation, guard.logout_seq)
        };

        let _refresh_guard = self.inner.refresh_mutex.lock().await;

        // Re-check after acquiring the single-flight lock: another caller may have refreshed
        // already, or the user may have logged out while we waited.
        {
            let guard = self
                .inner
                .state
                .lock()
                .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
            if guard.logout_seq != logout_seq_before {
                return Err(AppError::Auth("Bạn đã đăng xuất Spotify.".into()));
            }
            if let Some(session) = &guard.session
                && is_fresh(session.expires_at_ms)
                && rejected_gen != Some(session.generation)
                && session.generation != gen_before
            {
                return Ok((
                    SessionCredentials {
                        access_token: session.access.clone(),
                        client_token: session.client_token.clone(),
                    },
                    session.generation,
                ));
            }
        }

        // Perform slow I/O without holding `state` so `logout()` is never blocked.
        let refreshed = match (self.inner.refresher)().await {
            Ok(payload) => payload,
            Err(err) => {
                // Wipe stale stored credentials if the web session itself expired.
                if err.to_string().contains("hết hạn") || err.to_string().contains("đăng nhập lại")
                {
                    let _ = self.inner.store.delete();
                    if let Ok(mut guard) = self.inner.state.lock()
                        && guard.logout_seq == logout_seq_before
                    {
                        guard.session = None;
                    }
                }
                return Err(err);
            }
        };

        let persisted = serialize_session(&refreshed)?;

        let mut guard = self
            .inner
            .state
            .lock()
            .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
        if guard.logout_seq != logout_seq_before {
            return Err(AppError::Auth("Bạn đã đăng xuất Spotify.".into()));
        }

        self.inner.store.save(&persisted)?;

        let next_gen = guard
            .session
            .as_ref()
            .map_or(gen_before.wrapping_add(1), |s| s.generation.wrapping_add(1))
            .max(1);
        let creds = SessionCredentials {
            access_token: SecretString::new(refreshed.access_token),
            client_token: refreshed.client_token.map(SecretString::new),
        };
        guard.session = Some(Session {
            access: creds.access_token.clone(),
            client_token: creds.client_token.clone(),
            expires_at_ms: refreshed.expires_at_ms,
            generation: next_gen,
        });

        Ok((creds, next_gen))
    }

    /// Invalidates any in-flight refresh via `logout_seq`, clears memory, and deletes stored credentials.
    pub async fn logout(&self) -> Result<(), AppError> {
        {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| AppError::Auth("TokenManager state poisoned".into()))?;
            guard.logout_seq = guard.logout_seq.wrapping_add(1);
            guard.session = None;
        }
        self.inner.store.delete()
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_fresh(expires_at_ms: u64) -> bool {
    expires_at_ms > current_unix_ms().saturating_add(EXPIRY_MARGIN_MS)
}

fn serialize_session(payload: &WebSessionPayload) -> Result<SecretString, AppError> {
    let body = PersistedSession {
        access_token: payload.access_token.clone(),
        expires_at_ms: payload.expires_at_ms,
        client_token: payload.client_token.clone(),
    };
    let json = serde_json::to_string(&body)
        .map_err(|e| AppError::Auth(format!("Không thể mã hoá phiên Spotify: {e}")))?;
    Ok(SecretString::new(json))
}
