//! Short-lived WebView2 login & silent session refresh subprocess (`--auth-webview`).
//!
//! Runs in an isolated child process so once login/refresh finishes and this
//! process exits, Windows reclaims 100% of WebView2 DLLs and RAM, keeping the
//! main `iced` player around ~28 MB RAM.
//!
//! Protocol over `stdin`/`stdout` (never passing URLs or tokens on argv):
//! - Parent -> Child (`stdin`): `OPEN <url>\n`
//! - Child -> Parent (`stdout`):
//!   - `SESSION <json>\n` once authenticated on `https://open.spotify.com`
//!   - `AUTH_EVENT SESSION_EXPIRED\n` when silent refresh finds no active session
//! - Closing `stdin` (EOF) terminates the WebView2 window immediately.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use url::Url;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::auth::WebSessionPayload;

/// Exit code indicating Microsoft Edge WebView2 Runtime is missing on this PC.
pub const EXIT_WEBVIEW_MISSING: i32 = 10;
/// Exit code indicating the WebView window failed to initialize.
pub const EXIT_WEBVIEW_INIT_FAILED: i32 = 11;

const MAX_IPC_PAYLOAD_BYTES: usize = 16 * 1024;
const MAX_TOKEN_BYTES: usize = 4096;

/// Event parsed from the `open.spotify.com` WebView2 IPC channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcSessionEvent {
    Session(WebSessionPayload),
    SessionExpired,
}

#[derive(serde::Deserialize)]
struct RawIpcMessage {
    kind: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    expires_at_ms: i64,
    #[serde(default)]
    client_token: Option<String>,
}

/// Validates that a URL is safe to navigate inside the login WebView2 window.
///
/// Permits `https://` pages (including Spotify + Google/Apple/Facebook SSO) without
/// embedded credentials (`user:pass@`), plus `about:blank`. Rejects `http://`,
/// `file://`, `javascript:`, and `data:`.
pub fn is_allowed_auth_nav_url(raw: &str) -> bool {
    if raw == "about:blank" {
        return true;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    parsed.scheme() == "https"
}

/// Validates initial `OPEN <url>` commands accepted from the parent process.
pub fn is_allowed_open_command_url(raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_none()
        && matches!(
            parsed.host_str(),
            Some("accounts.spotify.com" | "open.spotify.com")
        )
}

/// Parses and validates an IPC message emitted strictly by `https://open.spotify.com`.
///
/// Rejects oversized messages, control/newline characters, empty/short tokens,
/// and already-expired timestamps.
pub fn parse_ipc_session_message(raw: &str) -> Option<IpcSessionEvent> {
    if raw.len() > MAX_IPC_PAYLOAD_BYTES {
        return None;
    }
    let msg: RawIpcMessage = serde_json::from_str(raw.trim()).ok()?;
    match msg.kind.as_str() {
        "session_expired" => Some(IpcSessionEvent::SessionExpired),
        "session" => {
            let token = msg.access_token.trim();
            if token.len() < 20
                || token.len() > MAX_TOKEN_BYTES
                || !token.bytes().all(|b| b.is_ascii_graphic())
            {
                return None;
            }
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let expires_at_ms = u64::try_from(msg.expires_at_ms).ok()?;
            if expires_at_ms <= now_ms {
                return None;
            }
            let client_token = msg
                .client_token
                .map(|ct| ct.trim().to_owned())
                .filter(|ct| {
                    ct.len() >= 10
                        && ct.len() <= MAX_TOKEN_BYTES
                        && ct.bytes().all(|b| b.is_ascii_graphic())
                });
            Some(IpcSessionEvent::Session(WebSessionPayload {
                access_token: token.to_owned(),
                expires_at_ms,
                client_token,
            }))
        }
        _ => None,
    }
}

/// Resolves the isolated WebView2 `UserDataFolder` under `%LOCALAPPDATA%`.
pub fn webview_auth_data_dir() -> Option<PathBuf> {
    ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .map(|d| d.data_local_dir().join("webview-auth"))
}

/// Builds the origin-locked initialization script injected into the WebView2 context.
///
/// The script exits immediately on any frame other than top-level `https://open.spotify.com`
/// so it never touches `accounts.spotify.com` or third-party SSO login pages.
fn build_capture_script(silent: bool) -> String {
    let silent_flag = if silent { "true" } else { "false" };
    format!(
        r#"(function(){{
  if (window.top !== window || window.location.origin !== 'https://open.spotify.com') return;
  var SILENT = {silent_flag};
  var sent = false;
  var accessToken = '';
  var expiresAtMs = 0;
  var clientToken = '';
  var flushTimer = null;

  function post(obj) {{
    try {{
      if (window.ipc && typeof window.ipc.postMessage === 'function') {{
        window.ipc.postMessage(JSON.stringify(obj));
      }}
    }} catch (_) {{}}
  }}

  function tryEmit(force) {{
    if (sent || !accessToken) return;
    if (!force && !clientToken) {{
      if (!flushTimer) {{
        // Give clienttoken.spotify.com a ~2.2s window to complete before emitting without it.
        flushTimer = setTimeout(function() {{ tryEmit(true); }}, 2200);
      }}
      return;
    }}
    sent = true;
    if (flushTimer) {{ clearTimeout(flushTimer); flushTimer = null; }}
    post({{
      kind: 'session',
      access_token: accessToken,
      expires_at_ms: expiresAtMs || (Date.now() + 3300000),
      client_token: clientToken || null
    }});
  }}

  function acceptTokenPayload(d) {{
    if (!d || typeof d !== 'object') return;
    if (d.isAnonymous === true) {{
      if (SILENT && !sent) {{
        sent = true;
        post({{ kind: 'session_expired' }});
      }}
      return;
    }}
    if (typeof d.accessToken === 'string' && d.accessToken.length >= 20) {{
      accessToken = d.accessToken;
      expiresAtMs = typeof d.accessTokenExpirationTimestampMs === 'number'
        ? d.accessTokenExpirationTimestampMs
        : (Date.now() + 3300000);
      tryEmit(false);
    }}
  }}

  function checkSessionTag() {{
    var el = document.getElementById('session');
    if (el && el.textContent) {{
      try {{ acceptTokenPayload(JSON.parse(el.textContent)); }} catch (_) {{}}
    }}
  }}

  if (document.readyState === 'loading') {{
    document.addEventListener('DOMContentLoaded', checkSessionTag, {{ once: true }});
  }} else {{
    checkSessionTag();
  }}
  window.addEventListener('load', checkSessionTag, {{ once: true }});

  var origFetch = window.fetch;
  if (typeof origFetch === 'function') {{
    window.fetch = function(input, init) {{
      try {{
        var reqUrl = typeof input === 'string' ? input : (input && input.url) || '';
        if (reqUrl.indexOf('api.spotify.com') !== -1 || reqUrl.indexOf('api-partner.spotify.com') !== -1) {{
          var hdrs = (init && init.headers) || (input && input.headers);
          if (hdrs) {{
            var ct = typeof hdrs.get === 'function'
              ? (hdrs.get('client-token') || hdrs.get('Client-Token'))
              : (hdrs['client-token'] || hdrs['Client-Token']);
            if (typeof ct === 'string' && ct.length >= 10) {{
              clientToken = ct;
              if (accessToken) tryEmit(true);
            }}
          }}
        }}
      }} catch (_) {{}}

      return origFetch.apply(this, arguments).then(function(resp) {{
        try {{
          var u = resp && resp.url ? resp.url : '';
          if (u.indexOf('/api/token') !== -1 || u.indexOf('/get_access_token') !== -1) {{
            resp.clone().json().then(acceptTokenPayload).catch(function() {{}});
          }} else if (u.indexOf('clienttoken.spotify.com') !== -1) {{
            resp.clone().json().then(function(d) {{
              var t = d && d.granted_token && d.granted_token.token;
              if (typeof t === 'string' && t.length >= 10) {{
                clientToken = t;
                if (accessToken) tryEmit(true);
              }}
            }}).catch(function() {{}});
          }}
        }} catch (_) {{}}
        return resp;
      }});
    }};
  }}
}})()"#
    )
}

/// Entrypoint for `--auth-webview` (and `--auth-webview --silent`): reads the initial
/// `OPEN <url>` command from `stdin`, opens an isolated WebView2 window, captures the
/// authenticated `open.spotify.com` session via IPC, and exits cleanly on `stdin` EOF.
pub fn run_auth_webview_cli() -> ! {
    let silent = std::env::args().any(|a| a == "--silent");

    let mut stdin_lock = std::io::stdin().lock();
    let mut first_line = String::new();
    if stdin_lock.read_line(&mut first_line).is_err() {
        std::process::exit(2);
    }
    drop(stdin_lock);

    let first_trimmed = first_line.trim();
    let initial_url = first_trimmed
        .strip_prefix("OPEN ")
        .unwrap_or(first_trimmed)
        .trim()
        .to_owned();
    if !is_allowed_open_command_url(&initial_url) {
        std::process::exit(2);
    }

    if wry::webview_version().is_err() {
        std::process::exit(EXIT_WEBVIEW_MISSING);
    }

    // Isolate WebView2 profile inside %LOCALAPPDATA%\spotify-lite\webview-auth so cookies
    // persist across ~1h token refreshes and never share state with the user's Edge browser.
    if let Some(dir) = webview_auth_data_dir() {
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: Called before constructing WebView2 on this single-purpose subprocess.
        unsafe {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
        }
    }

    #[derive(Debug)]
    enum WebEvent {
        ParentClosed,
        TitleHost(String),
        SilentRedirectedToLogin,
    }

    let event_loop = EventLoopBuilder::<WebEvent>::with_user_event().build();
    let cmd_proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::stdin().lock().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        // Parent closed stdin or terminated; exit immediately to avoid orphan WebView windows.
        let _ = cmd_proxy.send_event(WebEvent::ParentClosed);
    });

    let Ok(window) = WindowBuilder::new()
        .with_title("Đăng nhập Spotify")
        .with_inner_size(tao::dpi::LogicalSize::new(480.0, 720.0))
        .with_visible(!silent)
        .build(&event_loop)
    else {
        std::process::exit(EXIT_WEBVIEW_INIT_FAILED);
    };

    let nav_proxy = event_loop.create_proxy();
    let (ipc_tx, ipc_rx) = mpsc::channel::<String>();
    let init_script = build_capture_script(silent);

    let Ok(webview) = WebViewBuilder::new()
        .with_url(&initial_url)
        .with_incognito(false)
        .with_devtools(false)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_initialization_script(&init_script)
        .with_ipc_handler(move |req| {
            let _ = ipc_tx.send(req.body().clone());
        })
        .with_navigation_handler(move |next_url| {
            if !is_allowed_auth_nav_url(&next_url) {
                return false;
            }
            if let Ok(parsed) = Url::parse(&next_url)
                && let Some(host) = parsed.host_str()
            {
                if silent && host == "accounts.spotify.com" {
                    let _ = nav_proxy.send_event(WebEvent::SilentRedirectedToLogin);
                }
                let _ = nav_proxy.send_event(WebEvent::TitleHost(host.to_owned()));
            }
            true
        })
        .build(&window)
    else {
        std::process::exit(EXIT_WEBVIEW_INIT_FAILED);
    };

    let mut emitted = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));
        match event {
            Event::UserEvent(WebEvent::ParentClosed)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(WebEvent::TitleHost(host)) => {
                window.set_title(&format!("Đăng nhập Spotify — {host}"));
            }
            Event::UserEvent(WebEvent::SilentRedirectedToLogin) => {
                if !emitted {
                    emitted = true;
                    emit_auth_event("SESSION_EXPIRED");
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }

        while let Ok(raw) = ipc_rx.try_recv() {
            if emitted {
                continue;
            }
            match parse_ipc_session_message(&raw) {
                Some(IpcSessionEvent::Session(payload)) => {
                    emitted = true;
                    emit_session(&payload);
                }
                Some(IpcSessionEvent::SessionExpired) => {
                    emitted = true;
                    emit_auth_event("SESSION_EXPIRED");
                    *control_flow = ControlFlow::Exit;
                }
                None => {}
            }
        }

        if silent
            && !emitted
            && let Ok(cur) = webview.url()
            && let Ok(parsed) = Url::parse(&cur)
            && parsed.host_str() == Some("accounts.spotify.com")
        {
            emitted = true;
            emit_auth_event("SESSION_EXPIRED");
            *control_flow = ControlFlow::Exit;
        }
    })
}

fn emit_session(payload: &WebSessionPayload) {
    if let Ok(json) = serde_json::to_string(payload) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "SESSION {json}").and_then(|_| out.flush());
    }
}

fn emit_auth_event(kind: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "AUTH_EVENT {kind}").and_then(|_| out.flush());
}
