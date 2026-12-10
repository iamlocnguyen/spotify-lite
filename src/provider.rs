//! Ad-free song/artist search and reliable MP3/M4A audio caching via `yt-dlp`.
//!
//! When `ffmpeg` is available on `PATH`, `yt-dlp` extracts standard `.mp3`
//! files so `rodio` (`symphonia-mp3`) decodes and seeks with 100% reliability.
//! Falls back to `.m4a` when `ffmpeg` is absent.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Monotonic counter used to isolate concurrent temporary download directories.
static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard that removes a temporary staging directory on every exit path.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            // If a child ffmpeg process briefly holds a handle after abort on Windows,
            // leave cleanup to prune_cache_dir() rather than blocking Drop.
            tracing::debug!(
                path = %self.0.display(),
                error = %err,
                "Deferred staging directory cleanup"
            );
        }
    }
}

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

/// Validates that a cached audio file is non-trivial, decodable by `rodio`,
/// and not severely truncated relative to `expected_duration_secs`.
///
/// Rejects partial/corrupt files (e.g., a 6.8 KB / 0.18s MP3 from an interrupted
/// or failed `ffmpeg` conversion) while still allowing legitimate short clips.
pub fn is_valid_cached_audio(path: &Path, expected_duration_secs: u64) -> bool {
    let min_bytes = if expected_duration_secs >= 10 {
        16 * 1024
    } else {
        1024
    };
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < min_bytes {
        return false;
    }
    let Ok((_channels, _sample_rate, decoded_secs)) = crate::audio::inspect_audio_file(path) else {
        return false;
    };
    // Guard against truncated ffmpeg conversions (e.g. 0.18s output for a 5-minute track).
    if expected_duration_secs >= 30 && decoded_secs > 0 && decoded_secs < 5 {
        return false;
    }
    true
}

/// Runs `yt-dlp` into an isolated staging directory and returns the produced audio file.
///
/// When `extract_mp3` is `true`, uses `ffmpeg` to extract a standard `.mp3` for
/// reliable seeking; otherwise downloads the native `.m4a`/audio container directly.
async fn run_ytdlp_download(
    ytdlp: &Path,
    validated_url: &Url,
    staging_dir: &Path,
    safe_id: &str,
    extract_mp3: bool,
) -> Result<PathBuf, AppError> {
    let out_template = staging_dir.join(format!("{safe_id}.%(ext)s"));
    let out_str = out_template.to_string_lossy().into_owned();

    let mut cmd = tokio::process::Command::new(ytdlp);
    // Terminate yt-dlp immediately if the user switches tracks and aborts this task.
    cmd.kill_on_drop(true);
    if extract_mp3 {
        // Extracting to standard MP3 via ffmpeg guarantees reliable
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

    for ext in ["mp3", "m4a", "ogg"] {
        let candidate = staging_dir.join(format!("{safe_id}.{ext}"));
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(AppError::Provider(
        "yt-dlp chạy xong nhưng không tạo được file âm thanh hợp lệ".into(),
    ))
}

/// Atomically moves a validated staged audio file into `cache_dir`, replacing
/// any stale file with the same name on Windows.
fn promote_staged_audio(staged: &Path, cache_dir: &Path, safe_id: &str) -> Result<PathBuf, AppError> {
    let ext = staged
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3");
    let dest = cache_dir.join(format!("{safe_id}.{ext}"));
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    fs::rename(staged, &dest)
        .map_err(|e| AppError::io(format!("moving cached audio to '{}'", dest.display()), e))?;
    Ok(dest)
}

/// Downloads a track into an isolated temporary directory, verifies it is
/// decodable and non-truncated, and atomically promotes it into `cache_dir`.
async fn download_and_stage_track(
    ytdlp: &Path,
    validated_url: &Url,
    cache_dir: &Path,
    safe_id: &str,
    expected_duration_secs: u64,
    extract_mp3: bool,
) -> Result<PathBuf, AppError> {
    let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging_dir = cache_dir.join(format!(".tmp_{safe_id}_{}_{seq}", std::process::id()));
    fs::create_dir_all(&staging_dir)
        .map_err(|e| AppError::io("creating audio staging dir", e))?;
    let _guard = TempDirGuard(staging_dir.clone());

    let staged =
        run_ytdlp_download(ytdlp, validated_url, &staging_dir, safe_id, extract_mp3).await?;
    if !is_valid_cached_audio(&staged, expected_duration_secs) {
        return Err(AppError::Provider(
            "File âm thanh tải về bị lỗi hoặc không đầy đủ".into(),
        ));
    }
    promote_staged_audio(&staged, cache_dir, safe_id)
}

/// Downloads and caches `track` locally as a `rodio`-compatible `.mp3` (when
/// `ffmpeg` is present) or `.m4a` file, pruning old files beyond [`MAX_CACHED_FILES`].
///
/// Downloads are staged in a per-call temp directory and verified decodable
/// before moving into `cache_dir`, so interrupted or corrupt conversions never
/// poison the cache. Corrupt existing cache entries are evicted automatically.
pub async fn ensure_track_audio_cached(track: &Track) -> Result<PathBuf, AppError> {
    let safe_id = validate_track_id(&track.id)?;
    let cache_dir = default_cache_dir()?;

    for ext in ["mp3", "m4a", "ogg"] {
        let candidate = cache_dir.join(format!("{safe_id}.{ext}"));
        if candidate.is_file() {
            if is_valid_cached_audio(&candidate, track.duration_secs) {
                return Ok(candidate);
            }
            // Evict corrupt/truncated partial file so the track re-downloads cleanly.
            let _ = fs::remove_file(&candidate);
        }
    }

    let ytdlp = resolve_ytdlp_binary().ok_or(AppError::MissingYtDlp)?;
    let validated_url = validate_https_url(&track.source_url)?;
    let has_ffmpeg = resolve_ffmpeg_binary().is_some();

    let cached_path = if has_ffmpeg {
        match download_and_stage_track(
            &ytdlp,
            &validated_url,
            &cache_dir,
            safe_id,
            track.duration_secs,
            true,
        )
        .await
        {
            Ok(path) => path,
            // Some malformed AAC streams fail ffmpeg MP3 conversion; fall back to native M4A.
            Err(_) => {
                download_and_stage_track(
                    &ytdlp,
                    &validated_url,
                    &cache_dir,
                    safe_id,
                    track.duration_secs,
                    false,
                )
                .await?
            }
        }
    } else {
        download_and_stage_track(
            &ytdlp,
            &validated_url,
            &cache_dir,
            safe_id,
            track.duration_secs,
            false,
        )
        .await?
    };

    prune_cache_dir(&cache_dir, MAX_CACHED_FILES);
    Ok(cached_path)
}

/// Removes the oldest cached audio files when `cache_dir` exceeds `max_files`,
/// and cleans up any stale `.tmp_*` staging directories older than 10 minutes.
pub fn prune_cache_dir(cache_dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();

    for entry in entries.filter_map(Result::ok) {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if meta.is_dir() {
            let is_tmp = entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".tmp_"));
            let is_stale = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age > Duration::from_secs(600));
            if is_tmp && is_stale {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        }
        if meta.is_file() {
            files.push((path, meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
        }
    }

    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(_, time)| *time);
    let to_remove = files.len() - max_files;
    for (path, _) in files.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
}
