//! Ad-free song/artist search and reliable MP3/M4A audio caching via `yt-dlp`.
//!
//! When `ffmpeg` is available on `PATH`, `yt-dlp` extracts standard `.mp3`
//! files so `rodio` (`symphonia-mp3`) decodes and seeks with 100% reliability.
//! Falls back to `.m4a` when `ffmpeg` is absent.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use directories::ProjectDirs;
use serde::Deserialize;
use url::Url;

use crate::domain::{Track, validate_track_id};
use crate::error::AppError;

/// Official HTTPS release URL for `yt-dlp.exe` on Windows.
pub const YTDLP_WINDOWS_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";

/// Maximum cached audio files retained in `%LOCALAPPDATA%\spotify-lite\...\cache`.
const MAX_CACHED_FILES: usize = 20;

/// Windows creation flag so `yt-dlp` never flashes a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Deserialize)]
struct YtDlpEntry {
    id: Option<String>,
    title: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    duration: Option<f64>,
    url: Option<String>,
    webpage_url: Option<String>,
}

/// Resolves `%LOCALAPPDATA%\spotify-lite\spotify-lite\data\bin\yt-dlp.exe`.
pub fn managed_ytdlp_path() -> Result<PathBuf, AppError> {
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("could not resolve local data dir".into()))?;
    Ok(dirs.data_local_dir().join("bin").join("yt-dlp.exe"))
}

/// Resolves `%LOCALAPPDATA%\spotify-lite\spotify-lite\data\cache`.
pub fn default_cache_dir() -> Result<PathBuf, AppError> {
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("could not resolve local data dir".into()))?;
    let dir = dirs.data_local_dir().join("cache");
    fs::create_dir_all(&dir)
        .map_err(|e| AppError::io(format!("creating cache dir '{}'", dir.display()), e))?;
    Ok(dir)
}

/// Locates `yt-dlp.exe` in the managed app `bin` folder first, then on `PATH`.
pub fn resolve_ytdlp_binary() -> Option<PathBuf> {
    if let Ok(managed) = managed_ytdlp_path()
        && managed.is_file()
    {
        return Some(managed);
    }
    find_on_path("yt-dlp")
}

/// Checks whether `ffmpeg` is available on `PATH` for clean MP3 extraction.
pub fn resolve_ffmpeg_binary() -> Option<PathBuf> {
    find_on_path("ffmpeg")
}

fn find_on_path(base_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let exe = dir.join(format!("{base_name}.exe"));
        if exe.is_file() {
            return Some(exe);
        }
        let plain = dir.join(base_name);
        if plain.is_file() {
            return Some(plain);
        }
    }
    None
}

/// Validates that a URL uses `https://` with a non-empty host.
pub fn validate_https_url(raw: &str) -> Result<Url, AppError> {
    let parsed = Url::parse(raw.trim())
        .map_err(|e| AppError::InvalidInput(format!("invalid URL: {e}")))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(AppError::InvalidInput(format!(
            "only https:// URLs are allowed (got '{}')",
            parsed.scheme()
        )));
    }
    Ok(parsed)
}

/// Downloads official `yt-dlp.exe` over HTTPS into `%LOCALAPPDATA%\spotify-lite\...\bin\`.
pub async fn download_ytdlp() -> Result<PathBuf, AppError> {
    let url = validate_https_url(YTDLP_WINDOWS_URL)?;
    let dest = managed_ytdlp_path()?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::io("creating bin directory for yt-dlp", e))?;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent("spotify-lite/0.3")
        .build()
        .map_err(|e| AppError::Network(e.to_string()))?;

    let resp = client
        .get(url.as_str())
        .send()
        .await
        .map_err(|e| AppError::Network(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(AppError::Network(format!("HTTP {}", resp.status())));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AppError::Network(e.to_string()))?;
    if bytes.len() < 100_000 {
        return Err(AppError::Network("downloaded yt-dlp.exe looks corrupted".into()));
    }

    let tmp = dest.with_extension("exe.tmp");
    if let Err(err) = fs::write(&tmp, &bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io("writing temporary yt-dlp.exe", err));
    }
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    fs::rename(&tmp, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::io("finalizing yt-dlp.exe", e)
    })?;

    Ok(dest)
}

/// Parses newline-delimited JSON output from `yt-dlp --dump-json --flat-playlist`.
pub fn parse_ytdlp_lines(stdout: &[u8]) -> Vec<Track> {
    let text = String::from_utf8_lossy(stdout);
    let mut tracks = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<YtDlpEntry>(trimmed) else {
            continue;
        };
        let Some(raw_id) = entry.id.as_deref() else {
            continue;
        };
        let Ok(safe_id) = validate_track_id(raw_id) else {
            continue;
        };
        let title = entry
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Unknown Track".into());
        let artist = entry
            .channel
            .or(entry.uploader)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Unknown Artist".into());
        let duration_secs = entry
            .duration
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as u64)
            .unwrap_or(0);
        let source_url = entry
            .webpage_url
            .or(entry.url)
            .filter(|u| validate_https_url(u).is_ok())
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={safe_id}"));

        tracks.push(Track {
            id: safe_id.to_owned(),
            title,
            artist,
            duration_secs,
            source_url,
        });
    }

    tracks
}

/// Searches songs or artists via `yt-dlp` (`ytsearchN:<query>`) safely without a shell.
pub async fn search_tracks(query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
    let clean = query.trim();
    if clean.is_empty() {
        return Err(AppError::InvalidInput(
            "Nhập tên bài hát hoặc ca sĩ để tìm kiếm".into(),
        ));
    }
    let ytdlp = resolve_ytdlp_binary().ok_or(AppError::MissingYtDlp)?;
    let clamped_limit = limit.clamp(1, 25);
    let search_arg = format!("ytsearch{clamped_limit}:{clean}");

    let mut cmd = tokio::process::Command::new(&ytdlp);
    cmd.args([
        "--dump-json",
        "--flat-playlist",
        "--no-warnings",
        "--skip-download",
        "--",
        &search_arg,
    ]);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(25), cmd.output())
        .await
        .map_err(|_| AppError::Provider("Tìm kiếm quá thời gian (25s)".into()))?
        .map_err(|e| AppError::io("spawning yt-dlp search", e))?;

    if !output.status.success() && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Provider(
            stderr.lines().next().unwrap_or("yt-dlp search failed").to_owned(),
        ));
    }

    Ok(parse_ytdlp_lines(&output.stdout))
}

/// Downloads and caches `track` locally as a `rodio`-compatible `.mp3` (when
/// `ffmpeg` is present) or `.m4a` file, pruning old files beyond [`MAX_CACHED_FILES`].
pub async fn ensure_track_audio_cached(track: &Track) -> Result<PathBuf, AppError> {
    let safe_id = validate_track_id(&track.id)?;
    let cache_dir = default_cache_dir()?;

    for ext in ["mp3", "m4a", "ogg"] {
        let candidate = cache_dir.join(format!("{safe_id}.{ext}"));
        if candidate.is_file() && fs::metadata(&candidate).is_ok_and(|m| m.len() > 1024) {
            return Ok(candidate);
        }
    }

    let ytdlp = resolve_ytdlp_binary().ok_or(AppError::MissingYtDlp)?;
    let validated_url = validate_https_url(&track.source_url)?;
    let out_template = cache_dir.join(format!("{safe_id}.%(ext)s"));
    let out_str = out_template.to_string_lossy().into_owned();

    let mut cmd = tokio::process::Command::new(&ytdlp);
    if resolve_ffmpeg_binary().is_some() {
        // Extracting to standard MP3 via ffmpeg guarantees 100% reliable
        // symphonia decoding + instant seeking in rodio.
        cmd.args([
            "-f",
            "bestaudio[ext=m4a]/bestaudio",
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            "5",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "-o",
            &out_str,
            "--",
            validated_url.as_str(),
        ]);
    } else {
        cmd.args([
            "-f",
            "bestaudio[ext=m4a]/bestaudio[ext=mp3]/bestaudio",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "-o",
            &out_str,
            "--",
            validated_url.as_str(),
        ]);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| AppError::Provider("Tải nhạc quá thời gian (60s)".into()))?
        .map_err(|e| AppError::io("spawning yt-dlp audio download", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Provider(
            stderr.lines().next().unwrap_or("Không tải được âm thanh").to_owned(),
        ));
    }

    prune_cache_dir(&cache_dir, MAX_CACHED_FILES);

    for ext in ["mp3", "m4a", "ogg"] {
        let candidate = cache_dir.join(format!("{safe_id}.{ext}"));
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(AppError::Provider(
        "yt-dlp chạy xong nhưng không tạo được file âm thanh hợp lệ".into(),
    ))
}

/// Removes the oldest cached audio files when `cache_dir` exceeds `max_files`.
pub fn prune_cache_dir(cache_dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((e.path(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
        })
        .collect();

    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(_, time)| *time);
    let to_remove = files.len() - max_files;
    for (path, _) in files.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
}
