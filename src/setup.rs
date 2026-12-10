//! One-click Windows environment setup and Desktop shortcut generator.
//!
//! Populates a self-contained portable `<app_root>\env\` folder (`env\bin\` with
//! `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`, `deno.exe`, plus `env\spotify-lite.ico`),
//! falling back to `%LOCALAPPDATA%\spotify-lite\spotify-lite\data` if `<app_root>`
//! is read-only, and creates `Spotify Lite.lnk` on the user's real Windows Desktop.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use directories::{ProjectDirs, UserDirs};

use crate::error::AppError;
use crate::provider::{self, TOOL_DENO, TOOL_FFMPEG, TOOL_FFPROBE, TOOL_YTDLP, ToolSpec};
use crate::tray;

/// Windows creation flag so `winget`, `powershell.exe`, and version probes never flash a console.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Monotonic counter isolating temporary `.exe` staging files inside `env\bin`.
static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// RAII guard that removes a staged `.tmp-*` binary if installation fails before rename.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Result of running [`run_one_click_setup`], capturing each independent step so
/// an optional dependency failure never blocks Desktop shortcut creation.
#[derive(Debug, Clone)]
pub struct SetupReport {
    pub env_dir: Option<PathBuf>,
    pub ytdlp_ok: bool,
    pub ffmpeg_ok: bool,
    pub deno_ok: bool,
    pub shortcut_path: Result<PathBuf, String>,
    pub ytdlp_error: Option<String>,
}

impl SetupReport {
    /// Returns `true` when core playback (`yt-dlp`) and the Desktop shortcut succeeded.
    pub fn is_core_ok(&self) -> bool {
        self.ytdlp_ok && self.shortcut_path.is_ok()
    }

    /// Formats a concise Vietnamese status summary for the UI status bar.
    pub fn summary_text(&self) -> String {
        let yt = if self.ytdlp_ok {
            "yt-dlp ✓"
        } else {
            "yt-dlp ✗"
        };
        let ff = if self.ffmpeg_ok {
            "ffmpeg ✓"
        } else {
            "ffmpeg ✗ (dùng .m4a)"
        };
        let dn = if self.deno_ok {
            "Deno ✓"
        } else {
            "Deno ✗"
        };
        let sc = match &self.shortcut_path {
            Ok(_) => "Shortcut Desktop ✓".to_owned(),
            Err(err) => format!("Shortcut ✗ ({err})"),
        };
        let loc = self
            .env_dir
            .as_deref()
            .map(|d| format!(" ({})", d.display()))
            .unwrap_or_default();
        if let Some(err) = &self.ytdlp_error {
            format!("Cài đặt xong{loc}: {yt} ({err}) · {ff} · {dn} · {sc}")
        } else {
            format!("Cài đặt xong{loc}: {yt} · {ff} · {dn} · {sc}")
        }
    }
}

/// Encodes one or more top-down RGBA images (1..=256 px) into a standard
/// 32-bit BGRA Windows `.ico` container without external image crates.
///
/// Returns `None` if `images` is empty or any image has invalid dimensions or
/// mismatched RGBA buffer length.
pub fn encode_ico(images: &[(Vec<u8>, u32, u32)]) -> Option<Vec<u8>> {
    let count = u16::try_from(images.len()).ok().filter(|&n| n > 0)?;
    let mut dir = Vec::new();
    let mut data = Vec::new();

    // ICONDIR header: reserved = 0, type = 1 (ICO), image count.
    for v in [0u16, 1, count] {
        dir.extend(v.to_le_bytes());
    }
    let first_offset = 6 + 16 * u32::from(count);

    for (rgba, w, h) in images {
        let (w, h) = (*w, *h);
        if !(1..=256).contains(&w)
            || !(1..=256).contains(&h)
            || rgba.len() != (w * h * 4) as usize
        {
            return None;
        }
        // 1-bpp AND mask rows must be 4-byte aligned.
        let mask_stride = w.div_ceil(32) * 4;
        let xor_bytes = w * h * 4;
        let and_bytes = mask_stride * h;
        let offset = first_offset + data.len() as u32;

        // BITMAPINFOHEADER (40 bytes); biHeight is doubled for XOR + AND masks.
        for v in [40u32, w, h * 2] {
            data.extend(v.to_le_bytes());
        }
        data.extend(1u16.to_le_bytes()); // biPlanes
        data.extend(32u16.to_le_bytes()); // biBitCount (BGRA)
        for v in [0u32, xor_bytes + and_bytes, 0, 0, 0, 0] {
            data.extend(v.to_le_bytes());
        }

        // XOR bitmap: bottom-up BGRA pixels.
        let row_len = (w * 4) as usize;
        for row in rgba.chunks_exact(row_len).rev() {
            for px in row.as_chunks::<4>().0 {
                data.extend([px[2], px[1], px[0], px[3]]);
            }
        }

        // AND mask: bottom-up 1-bpp MSB-first transparency mask (1 = transparent).
        for row in rgba.chunks_exact(row_len).rev() {
            let mut mask_row = vec![0u8; mask_stride as usize];
            for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
                if px[3] == 0 {
                    mask_row[x / 8] |= 0x80 >> (x % 8);
                }
            }
            data.extend(mask_row);
        }

        // ICONDIRENTRY (16 bytes); 256 encodes as 0u8 in ICO spec.
        dir.extend([w as u8, h as u8, 0, 0]);
        dir.extend(1u16.to_le_bytes());
        dir.extend(32u16.to_le_bytes());
        dir.extend((40 + xor_bytes + and_bytes).to_le_bytes());
        dir.extend(offset.to_le_bytes());
    }

    dir.extend(data);
    Some(dir)
}

/// Resolves the user's real Desktop shortcut path (`Spotify Lite.lnk`) via
/// Windows Known Folders so OneDrive-redirected Desktops are handled properly.
pub fn desktop_shortcut_path() -> Result<PathBuf, AppError> {
    UserDirs::new()
        .and_then(|u| u.desktop_dir().map(|d| d.join("Spotify Lite.lnk")))
        .ok_or_else(|| AppError::InvalidInput("Không tìm thấy thư mục Desktop của Windows".into()))
}

/// Checks real write access to `dir` by creating and deleting a tiny probe file.
fn is_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-probe-{}", std::process::id()));
    let ok = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
        .is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

/// Resolves the writable environment directory: prefers `<app_root>\env`, falling
/// back to `%LOCALAPPDATA%\spotify-lite\spotify-lite\data` if `<app_root>` is read-only.
pub fn resolve_writable_env_dir() -> Result<PathBuf, AppError> {
    if let Some(local_env) = provider::local_env_dir()
        && is_dir_writable(&local_env)
    {
        return Ok(local_env);
    }
    let dirs = ProjectDirs::from("io", "spotify-lite", "spotify-lite")
        .ok_or_else(|| AppError::InvalidInput("could not resolve local data dir".into()))?;
    let fallback = dirs.data_local_dir().to_path_buf();
    fs::create_dir_all(&fallback)
        .map_err(|e| AppError::io("creating fallback local data dir", e))?;
    Ok(fallback)
}

/// Runs `path` with `tool.version_arg` under a minimal `PATH=System32` so shims
/// or builds missing DLLs fail validation immediately.
fn runs_isolated(path: &Path, tool: ToolSpec) -> bool {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let system32 = PathBuf::from(sys_root).join("System32");

    let mut cmd = Command::new(path);
    cmd.arg(tool.version_arg)
        .env("PATH", &system32)
        .current_dir(&system32)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Removes any leftover `.tmp-*` files in `bin_dir` from an earlier interrupted setup.
fn cleanup_stale_tmp_files(bin_dir: &Path) {
    let Ok(entries) = fs::read_dir(bin_dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(".tmp-"))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Stages a single binary into `bin_dir`, verifies byte count, `MZ` header,
/// and isolated version execution before returning the temp guard.
#[allow(clippy::permissions_set_readonly_false)]
fn stage_binary(src: &Path, bin_dir: &Path, tool: ToolSpec) -> io::Result<TempFileGuard> {
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    // Keep `.exe` extension so Windows allows executing the staged file during verification.
    let tmp = TempFileGuard(bin_dir.join(format!(
        ".tmp-{}-{seq}-{}",
        std::process::id(),
        tool.file
    )));

    let src_len = fs::metadata(src)?.len();
    let copied = fs::copy(src, &tmp.0)?;
    // Clear inherited read-only attribute so future upgrades can overwrite cleanly.
    let mut perm = fs::metadata(&tmp.0)?.permissions();
    perm.set_readonly(false);
    fs::set_permissions(&tmp.0, perm)?;
    OpenOptions::new().write(true).open(&tmp.0)?.sync_all()?;

    if copied != src_len
        || !provider::is_plausible_exe(&tmp.0, tool)
        || !runs_isolated(&tmp.0, tool)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} failed verification (truncated, shim, or missing DLL)", tool.file),
        ));
    }
    Ok(tmp)
}

/// Renames `from` to `to` with brief retries to tolerate Windows Defender scans.
fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut last_err = None;
    for attempt in 0..=5 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200 * attempt));
        }
        if to.exists() {
            let _ = fs::remove_file(to);
        }
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
}

/// Atomically stages, verifies, and commits a group of related binaries (e.g.,
/// `ffmpeg.exe` + `ffprobe.exe`) into `bin_dir`.
///
/// If all targets in `bin_dir` are already plausible and executable, returns `Ok(())`
/// immediately without copying.
pub fn install_group_blocking(bin_dir: &Path, items: &[(PathBuf, ToolSpec)]) -> Result<(), AppError> {
    let healthy = |tool: ToolSpec| {
        let dest = bin_dir.join(tool.file);
        provider::is_plausible_exe(&dest, tool) && runs_isolated(&dest, tool)
    };
    if items.iter().all(|(_, tool)| healthy(*tool)) {
        return Ok(());
    }

    fs::create_dir_all(bin_dir)
        .map_err(|e| AppError::io(format!("creating '{}'", bin_dir.display()), e))?;
    cleanup_stale_tmp_files(bin_dir);

    let mut staged = Vec::with_capacity(items.len());
    for (src, tool) in items {
        let guard = stage_binary(src, bin_dir, *tool)
            .map_err(|e| AppError::io(format!("staging {}", tool.file), e))?;
        staged.push((guard, *tool));
    }

    for (guard, tool) in &staged {
        rename_with_retry(&guard.0, &bin_dir.join(tool.file))
            .map_err(|e| AppError::io(format!("committing {}", tool.file), e))?;
    }
    Ok(())
}

/// Async wrapper around [`install_group_blocking`] using `spawn_blocking` so
/// copying large binaries (~220 MB `ffmpeg.exe`) never stalls the async runtime.
async fn install_tools_into_bin(
    bin_dir: PathBuf,
    items: Vec<(PathBuf, ToolSpec)>,
) -> Result<(), AppError> {
    tokio::task::spawn_blocking(move || install_group_blocking(&bin_dir, &items))
        .await
        .map_err(|e| AppError::Provider(format!("setup worker join error: {e}")))?
}

/// Writes our multi-size (16/32/48/256 px) Spotify-green `.ico` atomically into
/// `<env_dir>\spotify-lite.ico`.
pub fn write_app_icon_in(env_dir: &Path) -> Result<PathBuf, AppError> {
    fs::create_dir_all(env_dir)
        .map_err(|e| AppError::io("creating env dir for icon", e))?;

    let frames: Vec<(Vec<u8>, u32, u32)> = [16u32, 32, 48, 256]
        .into_iter()
        .map(tray::build_spotify_green_rgba_sized)
        .collect();
    let bytes = encode_ico(&frames)
        .ok_or_else(|| AppError::Provider("failed to encode spotify-lite.ico".into()))?;

    let dest = env_dir.join("spotify-lite.ico");
    let tmp = dest.with_extension("ico.tmp");
    if let Err(err) = fs::write(&tmp, &bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io("writing temporary spotify-lite.ico", err));
    }
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    fs::rename(&tmp, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::io("finalizing spotify-lite.ico", e)
    })?;
    Ok(dest)
}

/// Resolves the executable path that the Desktop shortcut should launch.
///
/// In debug builds (`cargo run`), prefers a sibling `target\release\spotify-lite.exe`
/// if present so testing setup in dev does not point the Desktop shortcut to a debug binary.
pub fn resolve_shortcut_target_exe() -> Result<PathBuf, AppError> {
    let current = std::env::current_exe()
        .map_err(|e| AppError::io("resolving current executable path", e))?;
    if cfg!(debug_assertions)
        && let Some(target_dir) = current.parent().and_then(Path::parent)
    {
        let release_exe = target_dir.join("release").join("spotify-lite.exe");
        if release_exe.is_file() {
            return Ok(release_exe);
        }
    }
    Ok(current)
}

/// Creates or updates `Spotify Lite.lnk` on the user's Desktop pointing directly
/// to `exe_path` with `icon_path`.
///
/// All paths are passed exclusively via environment variables so spaces, quotes,
/// or `$` characters in user paths can never cause PowerShell command injection.
pub async fn create_desktop_shortcut(
    exe_path: &Path,
    icon_path: &Path,
) -> Result<PathBuf, AppError> {
    let shortcut_path = desktop_shortcut_path()?;
    let work_dir = exe_path.parent().unwrap_or_else(|| Path::new("."));

    // Explicitly clear Arguments because WScript.Shell reloads existing .lnk fields.
    const PS_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
$ws = New-Object -ComObject WScript.Shell; \
$sc = $ws.CreateShortcut($env:SL_LNK); \
$sc.TargetPath = $env:SL_EXE; \
$sc.Arguments = ''; \
$sc.WorkingDirectory = $env:SL_DIR; \
$sc.IconLocation = ($env:SL_ICO + ',0'); \
$sc.Description = 'Spotify Lite - Native Rust Music Player'; \
$sc.Save()";

    let ps_exe = std::env::var_os("SystemRoot")
        .map(|root| {
            PathBuf::from(root)
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
        })
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("powershell.exe"));

    let mut cmd = tokio::process::Command::new(&ps_exe);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        PS_SCRIPT,
    ])
    .env("SL_LNK", &shortcut_path)
    .env("SL_EXE", exe_path)
    .env("SL_DIR", work_dir)
    .env("SL_ICO", icon_path)
    .stdin(Stdio::null())
    .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| AppError::Provider("Tạo shortcut quá thời gian (30s)".into()))?
        .map_err(|e| AppError::io("spawning powershell for shortcut", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Provider(
            stderr
                .lines()
                .next()
                .unwrap_or("Không tạo được shortcut Desktop")
                .to_owned(),
        ));
    }

    if !shortcut_path.is_file() {
        return Err(AppError::Provider(
            "PowerShell chạy xong nhưng không thấy file Spotify Lite.lnk".into(),
        ));
    }

    Ok(shortcut_path)
}

/// Runs `winget install` silently in the background with non-interactive flags.
///
/// Callers must treat re-resolving the actual binary as the source of truth,
/// since `winget` returns non-zero codes when a package is already installed.
async fn winget_install(package_id: &str) {
    let mut cmd = tokio::process::Command::new("winget");
    cmd.args([
        "install",
        "--id",
        package_id,
        "-e",
        "--source",
        "winget",
        "--silent",
        "--disable-interactivity",
        "--accept-source-agreements",
        "--accept-package-agreements",
    ])
    .stdin(Stdio::null())
    .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match tokio::time::timeout(Duration::from_secs(900), cmd.output()).await {
        Ok(Ok(out)) => {
            tracing::debug!(
                package = package_id,
                code = ?out.status.code(),
                "winget install finished"
            );
        }
        Ok(Err(err)) => {
            tracing::warn!(package = package_id, error = %err, "winget unavailable");
        }
        Err(_) => {
            tracing::warn!(package = package_id, "winget install timed out");
        }
    }
}

/// Runs the full 1-click setup asynchronously into `<app_root>\env\` (or
/// `%LOCALAPPDATA%` fallback if `<app_root>` is read-only):
/// 1. Populates `env\bin\yt-dlp.exe` (copies external or downloads over HTTPS)
/// 2. Populates `env\bin\ffmpeg.exe` + `ffprobe.exe` (copies external or installs via `winget`)
/// 3. Populates `env\bin\deno.exe` (copies external or installs via `winget`)
/// 4. Writes multi-size `env\spotify-lite.ico` and creates Desktop `Spotify Lite.lnk`
pub async fn run_one_click_setup() -> SetupReport {
    let env_dir = match resolve_writable_env_dir() {
        Ok(dir) => dir,
        Err(err) => {
            return SetupReport {
                env_dir: None,
                ytdlp_ok: provider::resolve_ytdlp_binary().is_some(),
                ffmpeg_ok: provider::resolve_ffmpeg_dir().is_some(),
                deno_ok: provider::resolve_deno_binary().is_some(),
                shortcut_path: Err(err.to_string()),
                ytdlp_error: None,
            };
        }
    };
    let bin_dir = env_dir.join("bin");

    // 1. yt-dlp inside env\bin
    let ytdlp_dest = bin_dir.join(TOOL_YTDLP.file);
    let (ytdlp_ok, ytdlp_error) = if provider::is_plausible_exe(&ytdlp_dest, TOOL_YTDLP) {
        (true, None)
    } else if let Some(ext_ytdlp) = provider::resolve_external_ytdlp_binary() {
        match install_tools_into_bin(bin_dir.clone(), vec![(ext_ytdlp, TOOL_YTDLP)]).await {
            Ok(()) => (true, None),
            Err(_) => match provider::download_ytdlp_to(&ytdlp_dest).await {
                Ok(_) => (true, None),
                Err(err) => (provider::resolve_ytdlp_binary().is_some(), Some(err.to_string())),
            },
        }
    } else {
        match provider::download_ytdlp_to(&ytdlp_dest).await {
            Ok(_) => (true, None),
            Err(err) => (provider::resolve_ytdlp_binary().is_some(), Some(err.to_string())),
        }
    };

    // 2. ffmpeg + ffprobe inside env\bin
    let ffmpeg_ok = if provider::is_valid_ffmpeg_dir(&bin_dir) {
        true
    } else {
        let ext_dir = match provider::resolve_external_ffmpeg_dir() {
            Some(d) => Some(d),
            None => {
                winget_install("Gyan.FFmpeg").await;
                provider::resolve_external_ffmpeg_dir()
            }
        };
        if let Some(src_dir) = ext_dir {
            let items = vec![
                (src_dir.join(TOOL_FFMPEG.file), TOOL_FFMPEG),
                (src_dir.join(TOOL_FFPROBE.file), TOOL_FFPROBE),
            ];
            let _ = install_tools_into_bin(bin_dir.clone(), items).await;
        }
        provider::resolve_ffmpeg_dir().is_some()
    };

    // 3. Deno inside env\bin
    let deno_ok = if provider::is_plausible_exe(&bin_dir.join(TOOL_DENO.file), TOOL_DENO) {
        true
    } else {
        let ext_deno = match provider::resolve_external_deno_binary() {
            Some(p) => Some(p),
            None => {
                winget_install("DenoLand.Deno").await;
                provider::resolve_external_deno_binary()
            }
        };
        if let Some(src_deno) = ext_deno {
            let _ = install_tools_into_bin(bin_dir.clone(), vec![(src_deno, TOOL_DENO)]).await;
        }
        provider::resolve_deno_binary().is_some()
    };

    // 4. Crisp multi-size icon in env\ + Desktop shortcut
    let shortcut_path = match (write_app_icon_in(&env_dir), resolve_shortcut_target_exe()) {
        (Ok(icon), Ok(exe)) => create_desktop_shortcut(&exe, &icon)
            .await
            .map_err(|e| e.to_string()),
        (Err(e), _) | (_, Err(e)) => Err(e.to_string()),
    };

    SetupReport {
        env_dir: Some(env_dir),
        ytdlp_ok,
        ffmpeg_ok,
        deno_ok,
        shortcut_path,
        ytdlp_error,
    }
}
