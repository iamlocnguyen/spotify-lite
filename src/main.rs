//! Entry point for `Spotify Lite` (~25 MB RAM native Rust music player).
//!
//! Defaults `ICED_BACKEND=tiny-skia` automatically when unset so launching
//! `spotify-lite.exe` directly stays ultra-lightweight (~25 MB RAM).
//! Uses the Windows GUI subsystem in release builds so no terminal window opens.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod auth;
mod domain;
mod error;
mod library;
mod matcher;
mod provider;
mod setup;
mod spotify;
mod tray;
mod ui;

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use crate::audio::{AudioCmd, AudioHandle};
use crate::domain::{QueueState, Track, clamp_volume, format_duration, validate_track_id};
use crate::error::AppError;
use crate::library::UserLibrary;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // Handle the short-lived WebView2 login subprocess BEFORE initializing iced,
    // tray icons, or single-instance locks so it stays isolated and exits cleanly.
    if args.iter().any(|a| a == "--auth-webview") {
        auth::webview::run_auth_webview_cli();
    }

    // Force lightweight CPU renderer by default before iced initializes any threads,
    // preventing wgpu GPU driver allocations (~230 MB) when opened directly.
    if std::env::var_os("ICED_BACKEND").is_none() {
        // SAFETY: Called at the very start of `main()` before spawning any worker threads.
        unsafe {
            std::env::set_var("ICED_BACKEND", "tiny-skia");
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    if args.iter().any(|a| a == "--self-check") {
        return match run_self_check() {
            Ok(()) => {
                println!("[SELF-CHECK] ALL CHECKS PASSED.");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("[SELF-CHECK] FAILED: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--live-audio-check") {
        return match run_live_audio_check() {
            Ok(()) => {
                println!("[LIVE-AUDIO-CHECK] REAL SEARCH + DOWNLOAD + RODIO DECODE PASSED.");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("[LIVE-AUDIO-CHECK] FAILED: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--setup") {
        return match run_cli_setup() {
            Ok(summary) => {
                println!("[SETUP] {summary}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("[SETUP] FAILED: {err}");
                ExitCode::FAILURE
            }
        };
    }

    // Guard GUI mode with a single-instance named mutex so launching a second copy
    // activates the existing window (including from System Tray) without racing token refresh.
    let _instance_guard = match acquire_gui_single_instance() {
        Some(guard) => guard,
        None => {
            activate_existing_gui_window();
            return ExitCode::SUCCESS;
        }
    };

    if let Err(err) = app::run_gui() {
        eprintln!("GUI error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Holds the Windows named mutex for the main GUI process lifetime.
struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: isize,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            // SAFETY: `self.handle` is a valid Win32 mutex handle returned by `CreateMutexW`.
            unsafe {
                win32_instance::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
mod win32_instance {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateMutexW(
            attrs: *const core::ffi::c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> isize;
        pub fn GetLastError() -> u32;
        pub fn CloseHandle(handle: isize) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn FindWindowW(class_name: *const u16, window_name: *const u16) -> isize;
        pub fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
        pub fn SetForegroundWindow(hwnd: isize) -> i32;
    }
}

fn acquire_gui_single_instance() -> Option<SingleInstanceGuard> {
    #[cfg(windows)]
    {
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let name: Vec<u16> = "Local\\SpotifyLiteMainGuiMutex\0".encode_utf16().collect();
        // SAFETY: `name` is null-terminated UTF-16.
        let handle = unsafe { win32_instance::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle == 0 {
            return Some(SingleInstanceGuard { handle: 0 });
        }
        // SAFETY: Checked immediately after `CreateMutexW`.
        if unsafe { win32_instance::GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: Close duplicate handle before exiting.
            unsafe {
                win32_instance::CloseHandle(handle);
            }
            return None;
        }
        Some(SingleInstanceGuard { handle })
    }
    #[cfg(not(windows))]
    {
        Some(SingleInstanceGuard {})
    }
}

fn activate_existing_gui_window() {
    #[cfg(windows)]
    {
        const SW_SHOW: i32 = 5;
        const SW_RESTORE: i32 = 9;
        let title: Vec<u16> = "Spotify Lite\0".encode_utf16().collect();
        // SAFETY: `title` is null-terminated UTF-16.
        let hwnd = unsafe { win32_instance::FindWindowW(std::ptr::null(), title.as_ptr()) };
        if hwnd != 0 {
            // SAFETY: Valid HWND from `FindWindowW`.
            unsafe {
                win32_instance::ShowWindow(hwnd, SW_SHOW);
                win32_instance::ShowWindow(hwnd, SW_RESTORE);
                win32_instance::SetForegroundWindow(hwnd);
            }
        }
    }
}

/// Executes the 1-click setup flow from the CLI (`--setup`) for headless
/// installation or end-to-end verification.
fn run_cli_setup() -> Result<String, AppError> {
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| AppError::io("init tokio runtime", e))?;
    let report = rt.block_on(setup::run_one_click_setup());
    let summary = report.summary_text();
    if report.is_core_ok() {
        Ok(summary)
    } else {
        Err(AppError::Provider(summary))
    }
}

/// Runs a real end-to-end verification: searches a real song via `yt-dlp`,
/// downloads native audio directly (`.m4a`/`.mp3`), decodes PCM samples, and verifies seeking.
fn run_live_audio_check() -> Result<(), AppError> {
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| AppError::io("init tokio runtime", e))?;
    rt.block_on(async {
        let t_search = std::time::Instant::now();
        let tracks = provider::search_tracks("Sơn Tùng M-TP Lạc Trôi", 3).await?;
        let search_ms = t_search.elapsed().as_millis();
        if tracks.is_empty() {
            return Err(AppError::Provider("search returned 0 tracks".into()));
        }
        let first = &tracks[0];
        println!(
            "[LIVE] Found in {search_ms} ms: '{}' by '{}' ({})",
            first.title,
            first.artist,
            format_duration(first.duration_secs)
        );
        let t_dl = std::time::Instant::now();
        let path = provider::ensure_track_audio_cached(first).await?;
        let dl_ms = t_dl.elapsed().as_millis();
        let (channels, sample_rate) = audio::verify_audio_decodable(&path)?;
        let seek_target = std::time::Duration::from_secs((first.duration_secs / 2).max(1));
        audio::verify_audio_seekable(&path, seek_target)?;
        let t_hit = std::time::Instant::now();
        let _hit = provider::ensure_track_audio_cached(first).await?;
        let hit_ms = t_hit.elapsed().as_millis();
        println!(
            "[LIVE] Decoded & seeked real audio in {dl_ms} ms (cache hit: {hit_ms} ms): {} ({} ch, {} Hz)",
            path.display(),
            channels,
            sample_rate
        );
        Ok(())
    })
}

/// Executes isolated S1–S11 checks without opening a GUI window.
fn run_self_check() -> Result<(), AppError> {
    let tmp = std::env::temp_dir().join(format!("spotify_lite_v3_chk_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let res = run_self_check_inner(&tmp);
    let _ = fs::remove_dir_all(&tmp);
    res
}

fn run_self_check_inner(tmp: &Path) -> Result<(), AppError> {
    assert!(validate_track_id("Llw9Q6akRo4").is_ok());
    assert!(validate_track_id("").is_err());
    assert!(validate_track_id("../evil").is_err());
    assert_eq!(clamp_volume(-1.0), 0.0);
    assert_eq!(clamp_volume(2.0), 1.0);
    assert_eq!(clamp_volume(f32::NAN), 0.8);
    assert_eq!(format_duration(273), "4:33");
    assert!(provider::validate_https_url("http://example.com").is_err());
    assert!(provider::validate_https_url(provider::YTDLP_WINDOWS_URL).is_ok());
    println!("[OK] Validation, clamping & HTTPS guards (S1, S2, S3)");

    let sample = r#"
{"id":"Llw9Q6akRo4","title":"Lạc Trôi","channel":"Sơn Tùng M-TP","duration":273.0}
{"id":"../bad","title":"Traversal"}
{invalid
"#
    .as_bytes();
    let parsed = provider::parse_ytdlp_lines(sample);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].title, "Lạc Trôi");
    println!("[OK] Defensive yt-dlp JSON parsing with Unicode & traversal filter (S2, S3, S8, S11)");

    let lib_path = tmp.join("lib").join("library.json");
    let mut lib = library::load_library(&lib_path);
    assert!(lib.toggle_like(&parsed[0]));
    lib.record_recent(&parsed[0]);
    // Local playlist CRUD + validation + atomic save (S1, S2, S3, S6, S9, S11)
    assert!(domain::validate_playlist_name("   ").is_err());
    assert!(domain::validate_playlist_name(&"a".repeat(81)).is_err());
    assert!(domain::validate_playlist_name("bad\nname").is_err());
    let pl_id = lib.create_playlist("Nhạc Việt Chill", 100)?;
    assert!(lib.create_playlist("nhạc việt chill", 101).is_err());
    assert!(
        lib.add_item_to_playlist(&pl_id, &domain::PlayableItem::Local(parsed[0].clone()))?
    );
    assert!(
        !lib.add_item_to_playlist(&pl_id, &domain::PlayableItem::Local(parsed[0].clone()))?
    );
    assert_eq!(lib.rename_playlist(&pl_id, "Chill Tối")?, "Chill Tối");
    library::save_library(&lib_path, &lib)?;
    assert!(!lib_path.with_extension("json.tmp").exists());
    assert_eq!(library::load_library(&lib_path), lib);
    // Backward compatibility: older library.json without `playlists` field still loads (S11)
    fs::write(&lib_path, r#"{"liked":[],"recent":[]}"#)
        .map_err(|e| AppError::io("write legacy lib", e))?;
    assert!(library::load_library(&lib_path).playlists.is_empty());
    assert!(lib.remove_item_from_playlist(&pl_id, &parsed[0].id));
    assert!(lib.delete_playlist(&pl_id));
    fs::write(&lib_path, "{broken").map_err(|e| AppError::io("write corrupt", e))?;
    assert_eq!(library::load_library(&lib_path), UserLibrary::default());
    println!("[OK] Library, local playlists & atomic JSON persistence (S1, S2, S3, S6, S7, S9, S11)");

    // NavHistory + Shuffle + RepeatMode invariants (S6, S7, S11)
    let mut nav = domain::NavHistory::default();
    nav.navigate(domain::NavRoute::Search);
    nav.navigate(domain::NavRoute::LocalPlaylist("pl_1".into()));
    assert!(nav.can_go_back());
    assert_eq!(nav.go_back(), Some(domain::NavRoute::Search));
    assert!(nav.can_go_forward());
    nav.prune_local_playlist("pl_1");
    assert!(!nav.can_go_forward());
    nav.navigate(domain::NavRoute::SpotifyPlaylist("sp_pl".into()));
    nav.clear_spotify_routes();
    assert_eq!(nav.current, domain::NavRoute::PlaylistsOverview);

    let shuf = domain::build_shuffle_order(4, Some(2), 42);
    assert_eq!(shuf.len(), 4);
    assert_eq!(shuf[0], 2);
    assert_eq!(
        domain::next_queue_index(4, Some(2), &[], domain::RepeatMode::One, false),
        Some(2)
    );
    assert_eq!(
        domain::next_queue_index(4, Some(2), &[], domain::RepeatMode::One, true),
        Some(3)
    );
    assert_eq!(
        domain::next_queue_index(4, Some(3), &[], domain::RepeatMode::All, true),
        Some(0)
    );
    assert_eq!(
        domain::next_queue_index(4, Some(3), &[], domain::RepeatMode::Off, true),
        None
    );
    assert_eq!(
        domain::prev_queue_index(4, Some(0), &[], domain::RepeatMode::All),
        Some(3)
    );
    println!("[OK] NavHistory, Shuffle & RepeatMode state transitions (S6, S7, S11)");

    let mut q = QueueState::default();
    assert!(q.set_queue(parsed, 0).is_some());
    assert!(q.current().is_some());
    assert!(q.prev_track().is_none());
    assert!(q.next_track().is_none());

    // Corrupt/truncated cache validation (S1, S2, S9)
    let empty_mp3 = tmp.join("empty.mp3");
    fs::write(&empty_mp3, b"").map_err(|e| AppError::io("write empty mp3", e))?;
    assert!(!provider::is_valid_cached_audio(&empty_mp3, 180));
    let garbage_mp3 = tmp.join("garbage.mp3");
    fs::write(&garbage_mp3, vec![0x42u8; 24 * 1024])
        .map_err(|e| AppError::io("write garbage mp3", e))?;
    assert!(!provider::is_valid_cached_audio(&garbage_mp3, 180));
    let tiny_mp3 = tmp.join("tiny.mp3");
    fs::write(&tiny_mp3, vec![0u8; 6822]).map_err(|e| AppError::io("write tiny mp3", e))?;
    assert!(!provider::is_valid_cached_audio(&tiny_mp3, 301));
    println!("[OK] Corrupt/truncated cached audio rejection (S1, S2, S9)");

    // Generation wraparound helper (S6, S7)
    assert!(audio::is_newer_or_equal_gen(2, 1));
    assert!(audio::is_newer_or_equal_gen(2, 2));
    assert!(!audio::is_newer_or_equal_gen(1, 2));
    assert!(audio::is_newer_or_equal_gen(0, u64::MAX));

    let mut audio = AudioHandle::spawn();
    // Idle TogglePause / Seek must be safe no-ops without an open WASAPI stream (S6, S10)
    audio.send(AudioCmd::TogglePause);
    audio.send(AudioCmd::Seek(std::time::Duration::from_secs(5)));
    // Stop at gen 2, then send stale LoadAndPlay at gen 1 (must be ignored), then valid gen 2 (S6, S7)
    audio.send(AudioCmd::Stop { gen_id: 2 });
    audio.send(AudioCmd::LoadAndPlay {
        gen_id: 1,
        path: tmp.join("stale_missing.mp3"),
        duration_secs: 10,
    });
    audio.send(AudioCmd::LoadAndPlay {
        gen_id: 2,
        path: tmp.join("missing.mp3"),
        duration_secs: 10,
    });
    let mut saw_gen2_err = false;
    let mut saw_stale_gen1 = false;
    for _ in 0..40 {
        for ev in audio.drain_events() {
            if ev.gen_id() == 1 {
                saw_stale_gen1 = true;
            }
            if matches!(ev, audio::AudioEvent::Error { gen_id: 2, .. }) {
                saw_gen2_err = true;
            }
        }
        if saw_gen2_err {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!saw_stale_gen1, "stale gen 1 command must be ignored");
    assert!(saw_gen2_err, "missing audio file must emit AudioEvent::Error for gen 2");
    audio.shutdown();
    println!("[OK] Audio worker gen_id guard, Stop & clean WASAPI shutdown (S6, S7, S9, S10)");

    let (rgba, w, h) = tray::build_spotify_green_rgba();
    assert_eq!(w, 32);
    assert_eq!(h, 32);
    assert_eq!(rgba.len(), 32 * 32 * 4);
    println!("[OK] System Tray 32x32 RGBA icon generation (REQ-504)");

    // Pure-Rust ICO encoder validation (S1, S2, REQ-505)
    assert!(setup::encode_ico(&[]).is_none());
    assert!(setup::encode_ico(&[(vec![0u8; 4], 0, 1)]).is_none());
    assert!(setup::encode_ico(&[(vec![0u8; 4], 257, 1)]).is_none());
    assert!(setup::encode_ico(&[(vec![0u8; 10], 32, 32)]).is_none());
    let ico_32 = setup::encode_ico(&[(rgba, w, h)]).expect("32x32 ICO must encode");
    assert_eq!(ico_32.len(), 4286);
    assert_eq!(&ico_32[0..6], &[0, 0, 1, 0, 1, 0]);
    assert!(setup::desktop_shortcut_path().is_ok());

    // Portable env root resolution, PE plausibility & safe atomic staging (S1, S2, S9, S10, REQ-505)
    let standalone_exe = tmp.join("standalone").join("spotify-lite.exe");
    assert_eq!(
        provider::app_root_from_exe(&standalone_exe),
        tmp.join("standalone")
    );
    let fake_target_exe = tmp
        .join("not_our_repo")
        .join("target")
        .join("release")
        .join("spotify-lite.exe");
    assert_eq!(
        provider::app_root_from_exe(&fake_target_exe),
        tmp.join("not_our_repo").join("target").join("release")
    );
    let bad_bin = tmp.join("bad_ytdlp.exe");
    fs::write(&bad_bin, vec![0x00u8; 6_000_000]).map_err(|e| AppError::io("write bad bin", e))?;
    assert!(!provider::is_plausible_exe(&bad_bin, provider::TOOL_YTDLP));
    let stage_bin = tmp.join("env_bin");
    fs::create_dir_all(&stage_bin).map_err(|e| AppError::io("mkdir stage_bin", e))?;
    let existing = stage_bin.join(provider::TOOL_YTDLP.file);
    fs::write(&existing, b"keep-existing").map_err(|e| AppError::io("write existing", e))?;
    assert!(setup::install_group_blocking(&stage_bin, &[(bad_bin, provider::TOOL_YTDLP)]).is_err());
    assert_eq!(
        fs::read(&existing).map_err(|e| AppError::io("read existing", e))?,
        b"keep-existing"
    );
    println!("[OK] Multi-size ICO, portable env root & verified atomic staging (S1, S2, S9, S10, REQ-505)");

    run_spotify_auth_self_checks(tmp)?;

    Ok(())
}

/// Verifies S1–S11 invariants for WebView2 URL/IPC guards, SecretString masking,
/// TokenManager single-flight/logout fencing, SpotifyClient headers/responses, and matcher scoring.
fn run_spotify_auth_self_checks(tmp: &Path) -> Result<(), AppError> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use crate::auth::WebSessionPayload;
    use crate::auth::store::TokenStore;

    let future_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
        + 3_600_000;

    // 1. SecretString & WebSessionPayload debug masking (S3 / zero-leak)
    let sec = auth::SecretString::new("super_secret_token_value".into());
    assert_eq!(format!("{sec:?}"), "***");
    let dbg_payload = format!(
        "{:?}",
        WebSessionPayload {
            access_token: "secret_access_token_1234567890".into(),
            expires_at_ms: future_ms,
            client_token: Some("secret_client_token_123456".into()),
        }
    );
    assert!(!dbg_payload.contains("secret_access_token"));
    assert!(!dbg_payload.contains("secret_client_token"));

    // 2. WebView2 navigation & OPEN command URL guards + IPC payload parser (S1, S2, S3)
    assert!(auth::webview::is_allowed_auth_nav_url("https://accounts.spotify.com/login"));
    assert!(auth::webview::is_allowed_auth_nav_url("https://open.spotify.com/"));
    assert!(auth::webview::is_allowed_auth_nav_url("about:blank"));
    assert!(!auth::webview::is_allowed_auth_nav_url("http://open.spotify.com/"));
    assert!(!auth::webview::is_allowed_auth_nav_url("file:///C:/Windows/win.ini"));
    assert!(!auth::webview::is_allowed_auth_nav_url("javascript:alert(1)"));
    assert!(!auth::webview::is_allowed_auth_nav_url("https://evil.com@open.spotify.com/"));

    assert!(auth::webview::is_allowed_open_command_url(auth::SPOTIFY_WEB_LOGIN_URL));
    assert!(auth::webview::is_allowed_open_command_url(auth::SPOTIFY_WEB_PLAYER_URL));
    assert!(!auth::webview::is_allowed_open_command_url("https://developer.spotify.com/dashboard"));
    assert!(!auth::webview::is_allowed_open_command_url("https://evil.com/"));

    let valid_ipc = format!(
        r#"{{"kind":"session","access_token":"tok_0123456789abcdefghij","expires_at_ms":{future_ms},"client_token":"ct_0123456789"}}"#
    );
    assert!(matches!(
        auth::webview::parse_ipc_session_message(&valid_ipc),
        Some(auth::webview::IpcSessionEvent::Session(_))
    ));
    assert_eq!(
        auth::webview::parse_ipc_session_message(r#"{"kind":"session_expired"}"#),
        Some(auth::webview::IpcSessionEvent::SessionExpired)
    );
    assert!(auth::webview::parse_ipc_session_message(r#"{"kind":"session","access_token":"short","expires_at_ms":9999999999999}"#).is_none());
    assert!(auth::webview::parse_ipc_session_message(r#"{"kind":"session","access_token":"tok_0123456789\nInjected","expires_at_ms":9999999999999}"#).is_none());
    assert!(auth::webview::parse_ipc_session_message(r#"{"kind":"session","access_token":"tok_0123456789abcdefghij","expires_at_ms":1000}"#).is_none());
    assert!(auth::webview::parse_ipc_session_message(&"a".repeat(20_000)).is_none());
    println!("[OK] Secret masking, WebView2 URL guards & IPC parser (S1-S3)");

    // 3. Matcher Vietnamese/English scoring + remaster/remix discrimination (S1, S2, S6, S9)
    assert!(
        matcher::score_candidate(
            "Lạc Trôi - Remastered 2024",
            "Sơn Tùng M-TP",
            273,
            "Lạc Trôi | Official Music Video | Sơn Tùng M-TP",
            "Sơn Tùng M-TP Official",
            273
        )
        .is_some()
    );
    assert!(
        matcher::score_candidate(
            "Lạc Trôi",
            "Sơn Tùng M-TP",
            273,
            "Lạc Trôi (Remix) - DJ XYZ",
            "DJ XYZ",
            273
        )
        .is_none()
    );
    assert!(
        matcher::score_candidate(
            "Lạc Trôi",
            "Sơn Tùng M-TP",
            273,
            "Lạc Trôi",
            "Sơn Tùng M-TP",
            340
        )
        .is_none()
    );
    let mcache_path = tmp.join("match_cache.json");
    let chosen = Track {
        id: "Llw9Q6akRo4".into(),
        title: "Lạc Trôi".into(),
        artist: "Sơn Tùng M-TP".into(),
        duration_secs: 273,
        source_url: "https://www.youtube.com/watch?v=Llw9Q6akRo4".into(),
    };
    matcher::override_match_cache(&mcache_path, "spTrack123", &chosen)?;
    assert_eq!(
        matcher::load_match_cache(&mcache_path).entries.get("spTrack123"),
        Some(&chosen)
    );
    println!("[OK] Track matcher & atomic match_cache persistence (S1, S2, S6, S9)");

    // 4. Async TokenManager single-flight, Keyring failure, logout race & SpotifyClient checks (S1-S9)
    let rt = tokio::runtime::Runtime::new().map_err(|e| AppError::io("init check runtime", e))?;
    rt.block_on(async {
        // 4a. Single-flight: 10 concurrent 401 callers trigger ONLY 1 refresh
        let refresh_hits = Arc::new(AtomicUsize::new(0));
        let hits_c = Arc::clone(&refresh_hits);
        let refresher: auth::token::SessionRefresher = Arc::new(move || {
            let hits = Arc::clone(&hits_c);
            Box::pin(async move {
                let n = hits.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                if n < 2 {
                    Ok(WebSessionPayload {
                        access_token: format!("refreshed_tok_{n}_0123456789"),
                        expires_at_ms: future_ms,
                        client_token: Some(format!("ct_{n}_0123456789")),
                    })
                } else {
                    Err(AppError::Auth(
                        "Phiên đăng nhập Spotify đã hết hạn. Hãy đăng nhập lại.".into(),
                    ))
                }
            })
        });

        let store = Arc::new(auth::store::MemoryTokenStore::default());
        // Seed expired session in store -> restore_from_store refreshes once
        store.save(&auth::SecretString::new(
            r#"{"access_token":"expired_tok_0123456789","expires_at_ms":1000}"#.into(),
        ))?;
        let tm = auth::token::TokenManager::with_refresher(store.clone(), refresher.clone());
        assert!(tm.restore_from_store().await?);
        assert_eq!(refresh_hits.load(Ordering::SeqCst), 1);

        // Now force 10 concurrent 401 refreshes on generation 2 -> must call refresher ONCE more (total 2)
        let mut futs = Vec::new();
        for _ in 0..10 {
            let tm_c = tm.clone();
            futs.push(tokio::spawn(async move { tm_c.access(Some(2)).await }));
        }
        for f in futs {
            let (creds, _) = f.await.unwrap()?;
            assert_eq!(creds.access_token.expose(), "refreshed_tok_1_0123456789");
        }
        assert_eq!(refresh_hits.load(Ordering::SeqCst), 2);

        // Next forced 401 hits expired error -> wipes store
        assert!(tm.access(Some(3)).await.is_err());
        assert!(store.load()?.is_none());

        // 4b. Failing TokenStore must NOT mark session authenticated (S8/S9)
        struct FailingStore;
        impl TokenStore for FailingStore {
            fn load(&self) -> Result<Option<auth::SecretString>, AppError> {
                Ok(None)
            }
            fn save(&self, _token: &auth::SecretString) -> Result<(), AppError> {
                Err(AppError::Auth("mock keyring write failure".into()))
            }
            fn delete(&self) -> Result<(), AppError> {
                Ok(())
            }
        }
        let tm_fail = auth::token::TokenManager::with_refresher(
            Arc::new(FailingStore),
            refresher.clone(),
        );
        assert!(
            tm_fail
                .apply_login_session(WebSessionPayload {
                    access_token: "good_tok_0123456789abcdef".into(),
                    expires_at_ms: future_ms,
                    client_token: None,
                })
                .await
                .is_err()
        );
        assert!(tm_fail.access(None).await.is_err());

        // 4c. Logout race: logout while refresh is in-flight must discard result and keep store empty (S7)
        let slow_refresher: auth::token::SessionRefresher = Arc::new(move || {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(80)).await;
                Ok(WebSessionPayload {
                    access_token: "stale_race_tok_0123456789".into(),
                    expires_at_ms: future_ms,
                    client_token: None,
                })
            })
        });
        let race_store = Arc::new(auth::store::MemoryTokenStore::default());
        let tm_race = auth::token::TokenManager::with_refresher(race_store.clone(), slow_refresher);
        tm_race
            .apply_login_session(WebSessionPayload {
                access_token: "init_tok_0123456789abcdef".into(),
                expires_at_ms: future_ms,
                client_token: None,
            })
            .await?;
        let tm_race_bg = tm_race.clone();
        let refresh_task = tokio::spawn(async move { tm_race_bg.access(Some(1)).await });
        tokio::time::sleep(Duration::from_millis(15)).await;
        tm_race.logout().await?;
        assert!(refresh_task.await.unwrap().is_err());
        assert!(race_store.load()?.is_none());

        // 4d. SpotifyClient forwards Bearer + client-token, filters items, and blocks tampered `next` URLs
        let api_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| AppError::io("bind mock api", e))?;
        let api_port = api_listener.local_addr().unwrap().port();
        let saw_client_token = Arc::new(AtomicUsize::new(0));
        let saw_ct_c = Arc::clone(&saw_client_token);
        let api_srv = tokio::spawn(async move {
            for idx in 0..2 {
                let Ok((mut conn, _)) = api_listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = conn.read(&mut req_buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]).to_ascii_lowercase();
                if req_str.contains("client-token: api_ct_0123456789")
                    && req_str.contains("origin: https://open.spotify.com")
                {
                    saw_ct_c.fetch_add(1, Ordering::SeqCst);
                }
                let body = if idx == 0 {
                    r#"{"items":[null,{"is_local":true,"item":{"id":"loc1","name":"Local","type":"track"}},{"is_local":false,"item":{"id":"ep1","name":"Pod","type":"episode"}},{"is_local":false,"item":{"id":"sp1","name":"Lạc Trôi","type":"track","duration_ms":273000,"artists":[{"name":"Sơn Tùng M-TP"}]}}],"next":"https://evil.example.com/steal","total":4}"#
                } else {
                    "{}"
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(http.as_bytes()).await;
            }
        });

        let store2 = Arc::new(auth::store::MemoryTokenStore::default());
        let tm2 = auth::token::TokenManager::with_refresher(store2, refresher);
        tm2.apply_login_session(WebSessionPayload {
            access_token: "api_tok_0123456789abcdef".into(),
            expires_at_ms: future_ms,
            client_token: Some("api_ct_0123456789".into()),
        })
        .await?;
        let client = spotify::SpotifyClient::with_base_url(
            tm2.clone(),
            &format!("http://127.0.0.1:{api_port}/v1"),
        )?;
        let page = client.get_playlist_items_page("pl1", None, 20).await?;
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "sp1");
        assert_eq!(saw_client_token.load(Ordering::SeqCst), 1);
        // Tampered next URL must be rejected before sending Bearer token!
        assert!(
            client
                .get_playlist_items_page("pl1", page.next.as_deref(), 20)
                .await
                .is_err()
        );
        api_srv.abort();

        // 4e. 429 shared cooldown, Retry-After inline recovery, non-fatal profile fallback, and 401 strictness
        let rl_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| AppError::io("bind mock 429 api", e))?;
        let rl_port = rl_listener.local_addr().unwrap().port();
        let rl_hits = Arc::new(AtomicUsize::new(0));
        let rl_hits_srv = Arc::clone(&rl_hits);
        let rl_srv = tokio::spawn(async move {
            for idx in 0..6 {
                let Ok((mut conn, _)) = rl_listener.accept().await else {
                    break;
                };
                rl_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut req_buf = [0u8; 2048];
                let _ = conn.read(&mut req_buf).await;
                let resp = match idx {
                    // 0: long 429 (59s) triggers shared cooldown immediately
                    0 => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 59\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                    // 1 (after clear_cooldown): absurd Retry-After clamps to 300s ceiling
                    1 => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 999999\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                    // 2 (after clear_cooldown): Retry-After: 0 clamps to 1s and retries inline
                    2 => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                    // 3 (inline retry succeeds)
                    3 => {
                        let body = r#"{"id":"u1","display_name":"Minh"}"#;
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    }
                    // 4: 500 Internal Server Error -> AppError::SpotifyApi (non-fatal for profile fallback)
                    4 => "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                    // 5: 401 -> exhausted refresher returns AppError::Auth
                    _ => "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                };
                let _ = conn.write_all(resp.as_bytes()).await;
            }
        });

        let rl_client = spotify::SpotifyClient::with_base_url(
            tm2,
            &format!("http://127.0.0.1:{rl_port}/v1"),
        )?;
        let err_429 = rl_client.get_me().await.unwrap_err();
        let err_429_msg = err_429.to_string();
        assert!(matches!(err_429, AppError::SpotifyApi(_)));
        assert!(err_429_msg.starts_with("Lỗi Spotify API:"));
        assert!(err_429_msg.contains("59s"));
        assert!(!err_429_msg.contains("Lỗi tải nhạc:"));
        assert_eq!(rl_hits.load(Ordering::SeqCst), 1);

        // During active cooldown, resolve_profile_best_effort must fail-fast with 0 extra HTTP hits
        let prof_cached = app::resolve_profile_best_effort(&rl_client, Some("  Minh  ".into())).await?;
        assert_eq!(prof_cached.display_name, "Minh");
        assert!(!prof_cached.refreshed_from_api);
        assert!(prof_cached.warning.is_some());
        assert_eq!(rl_hits.load(Ordering::SeqCst), 1);

        let prof_default = app::resolve_profile_best_effort(&rl_client, Some("   ".into())).await?;
        assert_eq!(prof_default.display_name, "Tài khoản Spotify");
        assert_eq!(rl_hits.load(Ordering::SeqCst), 1);

        // Absurd Retry-After: 999999 must clamp to 300s max ceiling (S2)
        rl_client.clear_cooldown();
        let err_clamped = rl_client.get_me().await.unwrap_err().to_string();
        assert!(err_clamped.contains("300s"));
        assert_eq!(rl_hits.load(Ordering::SeqCst), 2);

        // After clearing cooldown, Retry-After: 0 clamps to 1s and recovers inline to 200 OK
        rl_client.clear_cooldown();
        let prof_ok = app::resolve_profile_best_effort(&rl_client, None).await?;
        assert_eq!(prof_ok.display_name, "Minh");
        assert!(prof_ok.refreshed_from_api);
        assert!(prof_ok.warning.is_none());
        assert_eq!(rl_hits.load(Ordering::SeqCst), 4);

        // HTTP 500 falls back cleanly via resolve_profile_best_effort without triggering cooldown (S8)
        let prof_500 = app::resolve_profile_best_effort(&rl_client, Some("Minh".into())).await?;
        assert_eq!(prof_500.display_name, "Minh");
        assert!(!prof_500.refreshed_from_api);
        assert!(prof_500.warning.as_deref().is_some_and(|w| w.contains("HTTP 500")));
        assert!(rl_client.remaining_cooldown().is_none());
        assert_eq!(rl_hits.load(Ordering::SeqCst), 5);

        // 401 must still fail hard as AppError::Auth even in resolve_profile_best_effort (S4)
        let err_401 = app::resolve_profile_best_effort(&rl_client, Some("Minh".into()))
            .await
            .unwrap_err();
        assert!(matches!(err_401, AppError::Auth(_)));
        assert_eq!(rl_hits.load(Ordering::SeqCst), 6);
        rl_srv.abort();

        // SpotifyAppConfig backward-compatible JSON + cached_display_name persistence
        let old_cfg: auth::store::SpotifyAppConfig =
            serde_json::from_str(r#"{"authorized_at_unix":1700000000}"#).unwrap();
        assert_eq!(old_cfg.authorized_at_unix, Some(1700000000));
        assert_eq!(old_cfg.cached_display_name, None);
        let cfg_path = tmp.join("spotify_config_check.json");
        let new_cfg = auth::store::SpotifyAppConfig {
            authorized_at_unix: Some(1700000100),
            cached_display_name: Some("Minh".into()),
        };
        auth::store::save_spotify_config(&cfg_path, &new_cfg)?;
        assert_eq!(auth::store::load_spotify_config(&cfg_path), new_cfg);

        // Search 429 fallback predicate & epoch/search_seq fencing (S4, S5, S6, S7)
        assert!(app::is_rate_limit_429(&err_429_msg));
        assert!(!app::is_rate_limit_429(&err_401.to_string()));
        assert!(!app::is_rate_limit_429("Lỗi đăng nhập: 403 Từ chối truy cập"));
        assert!(!app::is_rate_limit_429("Lỗi Spotify API: Spotify API trả mã lỗi HTTP 500."));
        assert!(app::is_current_search_fence(2, 5, true, 2, 5));
        assert!(!app::is_current_search_fence(2, 6, true, 2, 5)); // superseded query
        assert!(!app::is_current_search_fence(3, 5, true, 2, 5)); // post-logout epoch
        assert!(!app::is_current_search_fence(2, 5, false, 2, 5)); // logged out

        Ok::<(), AppError>(())
    })?;
    println!("[OK] TokenManager single-flight/logout-race & SpotifyClient guards (S1-S9)");
    Ok(())
}
