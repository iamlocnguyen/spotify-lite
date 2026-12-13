//! Ad-free song/artist search and reliable MP3/M4A audio caching via `yt-dlp`.
//!
//! When `ffmpeg` is available on `PATH`, `yt-dlp` extracts standard `.mp3`
//! files so `rodio` (`symphonia-mp3`) decodes and seeks with 100% reliability.
//! Falls back to `.m4a` when `ffmpeg` is absent.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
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
const MAX_CACHED_FILES: usize = 50;

/// Monotonic counter used to isolate concurrent temporary download directories.
static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

static CACHED_YTDLP_BIN: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static CACHED_FFMPEG_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static CACHED_DENO_BIN: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static IN_FLIGHT_TRACKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn cached_path_or_resolve(
    slot: &OnceLock<Mutex<Option<PathBuf>>>,
    is_valid: impl Fn(&Path) -> bool,
    resolve: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let lock = slot.get_or_init(|| Mutex::new(None));
    {
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = guard.as_ref()
            && is_valid(p)
        {
            return Some(p.clone());
        }
    }
    let found = resolve();
    if let Some(p) = &found {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(p.clone());
    }
    found
}

fn track_download_mutex(safe_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let lock = IN_FLIGHT_TRACKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = lock.lock().unwrap_or_else(|e| e.into_inner());
    // Opportunistically prune idle entries so long-running sessions keep bounded memory.
    if map.len() > 64 {
        map.retain(|_, m| Arc::strong_count(m) > 1);
    }
    map.entry(safe_id.to_owned())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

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

/// Minimum size & version-check metadata for each managed runtime binary.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub file: &'static str,
    pub min_len: u64,
    pub version_arg: &'static str,
}

pub const TOOL_YTDLP: ToolSpec = ToolSpec {
    file: "yt-dlp.exe",
    min_len: 5_000_000,
    version_arg: "--version",
};
pub const TOOL_FFMPEG: ToolSpec = ToolSpec {
    file: "ffmpeg.exe",
    min_len: 20_000_000,
    version_arg: "-version",
};
pub const TOOL_FFPROBE: ToolSpec = ToolSpec {
    file: "ffprobe.exe",
    min_len: 20_000_000,
    version_arg: "-version",
};
pub const TOOL_DENO: ToolSpec = ToolSpec {
    file: "deno.exe",
    min_len: 30_000_000,
    version_arg: "--version",
};

/// Fast structural check used by binary resolvers: verifies `path` is a regular
/// file meeting `tool.min_len` and starting with a Windows PE `MZ` header.
pub fn is_plausible_exe(path: &Path, tool: ToolSpec) -> bool {
    let size_ok = fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() >= tool.min_len);
    let mut magic = [0u8; 2];
    size_ok
        && File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
        && &magic == b"MZ"
}

/// Checks whether `dir` is the `spotify-lite` Cargo repository root.
fn is_our_repo_root(dir: &Path) -> bool {
    fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|s| {
        s.lines()
            .any(|l| l.split_whitespace().collect::<String>() == r#"name="spotify-lite""#)
    })
}

/// Resolves the portable application root directory from an executable path.
///
/// When running from `<repo>\target\{release,debug}\spotify-lite.exe` (or
/// `target\<triple>\release\...`), resolves to `<repo>`; otherwise uses the
/// executable's own directory for standalone distribution.
pub fn app_root_from_exe(exe: &Path) -> PathBuf {
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    exe_dir
        .ancestors()
        .filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target")))
        .filter_map(Path::parent)
        .find(|repo| is_our_repo_root(repo))
        .unwrap_or(exe_dir)
        .to_path_buf()
}

/// Resolves the portable application root directory for the running executable.
pub fn app_root_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().map(|p| app_root_from_exe(&p))
}

/// Resolves the local portable environment directory (`<app_root>\env`).
pub fn local_env_dir() -> Option<PathBuf> {
    Some(app_root_dir()?.join("env"))
}

/// Resolves the local portable binary directory (`<app_root>\env\bin`).
pub fn local_env_bin_dir() -> Option<PathBuf> {
    Some(local_env_dir()?.join("bin"))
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

/// Locates `yt-dlp.exe` outside `<app_root>\env\bin` (`%LOCALAPPDATA%` then `PATH`),
/// used as a copy source during setup so setup never copies a file onto itself.
pub fn resolve_external_ytdlp_binary() -> Option<PathBuf> {
    if let Ok(managed) = managed_ytdlp_path()
        && is_plausible_exe(&managed, TOOL_YTDLP)
    {
        return Some(managed);
    }
    find_on_path("yt-dlp").filter(|p| is_plausible_exe(p, TOOL_YTDLP))
}

/// Locates `yt-dlp.exe` with priority `<app_root>\env\bin` -> `%LOCALAPPDATA%` -> `PATH`.
pub fn resolve_ytdlp_binary() -> Option<PathBuf> {
    cached_path_or_resolve(
        &CACHED_YTDLP_BIN,
        |p| is_plausible_exe(p, TOOL_YTDLP),
        || {
            if let Some(local) = local_env_bin_dir().map(|d| d.join(TOOL_YTDLP.file))
                && is_plausible_exe(&local, TOOL_YTDLP)
            {
                return Some(local);
            }
            resolve_external_ytdlp_binary()
        },
    )
}

/// Checks whether `dir` contains valid `ffmpeg.exe` and `ffprobe.exe` binaries.
pub fn is_valid_ffmpeg_dir(dir: &Path) -> bool {
    is_plausible_exe(&dir.join(TOOL_FFMPEG.file), TOOL_FFMPEG)
        && is_plausible_exe(&dir.join(TOOL_FFPROBE.file), TOOL_FFPROBE)
}

/// Resolves a directory containing both `ffmpeg.exe` and `ffprobe.exe` outside
/// `<app_root>\env\bin` (`PATH`, `WinGet\Links`, `WinGet\Packages\Gyan.FFmpeg*`).
pub fn resolve_external_ffmpeg_dir() -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH")
        && let Some(dir) =
            std::env::split_paths(&path_var).find(|d| d.is_absolute() && is_valid_ffmpeg_dir(d))
    {
        return Some(dir);
    }

    let winget_root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WinGet");
    let links = winget_root.join("Links");
    if is_valid_ffmpeg_dir(&links) {
        return Some(links);
    }

    let subdirs = |p: &Path| -> Vec<PathBuf> {
        fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    subdirs(&winget_root.join("Packages"))
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("Gyan.FFmpeg"))
        })
        .flat_map(|p| subdirs(&p))
        .map(|p| p.join("bin"))
        .filter(|p| is_valid_ffmpeg_dir(p))
        .max_by_key(|p| {
            fs::metadata(p.join("ffmpeg.exe"))
                .and_then(|m| m.modified())
                .ok()
        })
}

/// Resolves a directory containing both `ffmpeg.exe` and `ffprobe.exe`,
/// prioritizing `<app_root>\env\bin` before `PATH` and WinGet.
pub fn resolve_ffmpeg_dir() -> Option<PathBuf> {
    cached_path_or_resolve(&CACHED_FFMPEG_DIR, is_valid_ffmpeg_dir, || {
        if let Some(local) = local_env_bin_dir()
            && is_valid_ffmpeg_dir(&local)
        {
            return Some(local);
        }
        resolve_external_ffmpeg_dir()
    })
}

/// Resolves `deno.exe` outside `<app_root>\env\bin` (`PATH` and WinGet).
pub fn resolve_external_deno_binary() -> Option<PathBuf> {
    if let Some(found) = find_on_path("deno").filter(|p| is_plausible_exe(p, TOOL_DENO)) {
        return Some(found);
    }

    let winget_root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WinGet");
    let link_exe = winget_root.join("Links").join("deno.exe");
    if is_plausible_exe(&link_exe, TOOL_DENO) {
        return Some(link_exe);
    }

    let pkg_root = winget_root.join("Packages");
    fs::read_dir(pkg_root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("DenoLand.Deno"))
        })
        .map(|p| p.join("deno.exe"))
        .find(|exe| is_plausible_exe(exe, TOOL_DENO))
}

/// Resolves `deno.exe` with priority `<app_root>\env\bin` -> `PATH` -> WinGet.
pub fn resolve_deno_binary() -> Option<PathBuf> {
    cached_path_or_resolve(
        &CACHED_DENO_BIN,
        |p| is_plausible_exe(p, TOOL_DENO),
        || {
            if let Some(local) = local_env_bin_dir().map(|d| d.join(TOOL_DENO.file))
                && is_plausible_exe(&local, TOOL_DENO)
            {
                return Some(local);
            }
            resolve_external_deno_binary()
        },
    )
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

/// Downloads official `yt-dlp.exe` over HTTPS atomically into `dest`,
/// verifying PE `MZ` magic and minimum size before replacing the target file.
pub async fn download_ytdlp_to(dest: &Path) -> Result<PathBuf, AppError> {
    let url = validate_https_url(YTDLP_WINDOWS_URL)?;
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
    if bytes.len() < TOOL_YTDLP.min_len as usize || !bytes.starts_with(b"MZ") {
        return Err(AppError::Network(
            "downloaded yt-dlp.exe looks corrupted".into(),
        ));
    }

    let tmp = dest.with_extension("exe.tmp");
    if let Err(err) = fs::write(&tmp, &bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io("writing temporary yt-dlp.exe", err));
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::io("finalizing yt-dlp.exe", e)
    })?;

    Ok(dest.to_path_buf())
}

/// Downloads official `yt-dlp.exe` into `<app_root>\env\bin\yt-dlp.exe` when
/// writable, falling back to `%LOCALAPPDATA%\spotify-lite\...\bin\yt-dlp.exe`.
pub async fn download_ytdlp() -> Result<PathBuf, AppError> {
    if let Some(local_bin) = local_env_bin_dir() {
        let local_dest = local_bin.join(TOOL_YTDLP.file);
        if let Ok(path) = download_ytdlp_to(&local_dest).await {
            return Ok(path);
        }
    }
    let fallback = managed_ytdlp_path()?;
    download_ytdlp_to(&fallback).await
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
    // Flat playlist search only fetches metadata and never executes player JS, so skip Deno here.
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

/// Runs `yt-dlp` into an isolated staging directory to produce a `rodio`-compatible audio file.
///
/// When `ffmpeg` is available, extracts standard `.mp3` (`-q:a 6`) because `rodio 0.20.1`'s
/// `symphonia-isomp4` panics on fragmented YouTube `.m4a` streams.
async fn run_ytdlp_download(
    ytdlp: &Path,
    validated_url: &Url,
    staging_dir: &Path,
    safe_id: &str,
    ffmpeg_dir: Option<&Path>,
) -> Result<PathBuf, AppError> {
    let out_template = staging_dir.join(format!("{safe_id}.%(ext)s"));
    let out_str = out_template.to_string_lossy().into_owned();

    let mut cmd = tokio::process::Command::new(ytdlp);
    // Terminate yt-dlp immediately if the user switches tracks and aborts this task.
    cmd.kill_on_drop(true);
    if let Some(ff_dir) = ffmpeg_dir {
        cmd.args([
            "-f",
            "bestaudio[ext=m4a]/bestaudio",
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            "6",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "--ffmpeg-location",
        ])
        .arg(ff_dir);
    } else {
        cmd.args([
            "-f",
            "bestaudio[ext=mp3]/bestaudio[ext=m4a]/bestaudio",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
        ]);
    }
    if let Some(deno) = resolve_deno_binary() {
        cmd.arg("--js-runtimes")
            .arg(format!("deno:{}", deno.display()));
    }
    cmd.args(["-o", &out_str, "--", validated_url.as_str()]);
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

/// Downloads a track into an isolated staging directory, validates it via `spawn_blocking`,
/// and atomically promotes it into `cache_dir`.
async fn download_and_stage_track(
    ytdlp: &Path,
    validated_url: &Url,
    cache_dir: &Path,
    safe_id: &str,
    expected_duration_secs: u64,
    ffmpeg_dir: Option<&Path>,
) -> Result<PathBuf, AppError> {
    let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging_dir = cache_dir.join(format!(".tmp_{safe_id}_{}_{seq}", std::process::id()));
    fs::create_dir_all(&staging_dir)
        .map_err(|e| AppError::io("creating audio staging dir", e))?;
    let _guard = TempDirGuard(staging_dir.clone());

    let staged =
        run_ytdlp_download(ytdlp, validated_url, &staging_dir, safe_id, ffmpeg_dir).await?;
    let staged_check = staged.clone();
    let valid = tokio::task::spawn_blocking(move || {
        is_valid_cached_audio(&staged_check, expected_duration_secs)
    })
    .await
    .map_err(|e| AppError::Provider(format!("audio validation task failed: {e}")))?;
    if !valid {
        return Err(AppError::Provider(
            "File âm thanh tải về bị lỗi hoặc không đầy đủ".into(),
        ));
    }
    promote_staged_audio(&staged, cache_dir, safe_id)
}

fn find_valid_cached_audio(
    cache_dir: &Path,
    safe_id: &str,
    expected_duration_secs: u64,
) -> Option<PathBuf> {
    for ext in ["mp3", "m4a", "ogg"] {
        let candidate = cache_dir.join(format!("{safe_id}.{ext}"));
        if candidate.is_file() {
            if is_valid_cached_audio(&candidate, expected_duration_secs) {
                return Some(candidate);
            }
            // Evict corrupt/truncated partial file so the track re-downloads cleanly.
            let _ = fs::remove_file(&candidate);
        }
    }
    None
}

/// Downloads and caches `track` locally as a `rodio`-compatible `.mp3` (when `ffmpeg` is
/// present) or `.m4a` fallback, using per-track locking to coalesce foreground + prefetch
/// requests and pruning old entries beyond [`MAX_CACHED_FILES`].
pub async fn ensure_track_audio_cached(track: &Track) -> Result<PathBuf, AppError> {
    let safe_id = validate_track_id(&track.id)?;
    let cache_dir = default_cache_dir()?;

    // Serialize concurrent requests for the same track ID so prefetch + direct play share work.
    let per_track_lock = track_download_mutex(safe_id);
    let _in_flight_guard = per_track_lock.lock().await;

    let cache_dir_chk = cache_dir.clone();
    let safe_id_chk = safe_id.to_owned();
    let dur = track.duration_secs;
    if let Ok(Some(hit)) = tokio::task::spawn_blocking(move || {
        find_valid_cached_audio(&cache_dir_chk, &safe_id_chk, dur)
    })
    .await
    {
        return Ok(hit);
    }

    let ytdlp = resolve_ytdlp_binary().ok_or(AppError::MissingYtDlp)?;
    let validated_url = validate_https_url(&track.source_url)?;
    let ffmpeg_dir = resolve_ffmpeg_dir();

    let cached_path = download_and_stage_track(
        &ytdlp,
        &validated_url,
        &cache_dir,
        safe_id,
        track.duration_secs,
        ffmpeg_dir.as_deref(),
    )
    .await?;

    let prune_dir = cache_dir.clone();
    let _ = tokio::task::spawn_blocking(move || prune_cache_dir(&prune_dir, MAX_CACHED_FILES)).await;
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
