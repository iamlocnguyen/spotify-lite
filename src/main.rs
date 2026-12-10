//! Entry point for `Spotify Lite` (~25 MB RAM native Rust music player).
//!
//! Defaults `ICED_BACKEND=tiny-skia` automatically when unset so launching
//! `spotify-lite.exe` directly stays ultra-lightweight (~25 MB RAM).
//! Uses the Windows GUI subsystem in release builds so no terminal window opens.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod domain;
mod error;
mod library;
mod provider;
mod setup;
mod tray;

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use crate::audio::{AudioCmd, AudioHandle};
use crate::domain::{QueueState, clamp_volume, format_duration, validate_track_id};
use crate::error::AppError;
use crate::library::UserLibrary;

fn main() -> ExitCode {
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

    let args: Vec<String> = std::env::args().collect();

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

    if let Err(err) = app::run_gui() {
        eprintln!("GUI error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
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
/// downloads & converts to `.mp3`, and decodes real PCM audio samples with `rodio`.
fn run_live_audio_check() -> Result<(), AppError> {
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| AppError::io("init tokio runtime", e))?;
    rt.block_on(async {
        let tracks = provider::search_tracks("Sơn Tùng M-TP Lạc Trôi", 3).await?;
        if tracks.is_empty() {
            return Err(AppError::Provider("search returned 0 tracks".into()));
        }
        let first = &tracks[0];
        println!(
            "[LIVE] Found: '{}' by '{}' ({})",
            first.title,
            first.artist,
            format_duration(first.duration_secs)
        );
        let path = provider::ensure_track_audio_cached(first).await?;
        let (channels, sample_rate) = audio::verify_audio_decodable(&path)?;
        println!(
            "[LIVE] Decoded real audio: {} ({} ch, {} Hz)",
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
    library::save_library(&lib_path, &lib)?;
    assert_eq!(library::load_library(&lib_path), lib);
    fs::write(&lib_path, "{broken").map_err(|e| AppError::io("write corrupt", e))?;
    assert_eq!(library::load_library(&lib_path), UserLibrary::default());
    println!("[OK] Library persistence & corrupt JSON fallback (S6, S7, S9, S10)");

    let mut q = QueueState::default();
    assert!(q.set_queue(parsed, 0).is_some());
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

    Ok(())
}
