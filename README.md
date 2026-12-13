# Spotify Lite v0.3 (Minimalist Native Rust Player)

Ultra-lightweight **100% Native Rust** music player for Windows (**~25 MB total RAM**, **0% ads**, no Spotify Premium required).

Type any song or artist name, press Enter, click a track, and listen immediately via native Windows WASAPI (`rodio` + `symphonia-mp3`).

## Features
- **~25 MB Total RAM Automatically:** Defaults `ICED_BACKEND=tiny-skia` inside `main()` so even double-clicking `spotify-lite.exe` directly stays ultra-lightweight (zero Chromium/WebView2 child processes).
- **Search Any Song or Artist (0% Ads):** Uses `yt-dlp` (with 1-click HTTPS download if missing) + `ffmpeg` MP3 extraction for 100% reliable `rodio` playback and instant seeking.
- **Simple, Fast UI:** Search bar, results list, Liked Songs, Recently Played, Play/Pause, Next/Prev, Seekbar, and Volume slider.
- **Background Playback (System Tray):** Clicking `X` hides the window to the Windows System Tray while music keeps playing. Click the green tray icon to reopen, or right-click for **Mở Spotify Lite / Phát-Tạm dừng / Bài tiếp theo / Thoát hẳn**.

## Install & Run (1-Click)
Double-click `cai_dat.bat` to automatically build the release binary, install all runtime tools (`yt-dlp`, `ffmpeg`, `ffprobe`, `Deno`, and app icon) into the local `env/` folder, and create the `Spotify Lite` Desktop shortcut.

You can also click the **"Cài đặt"** button inside the app at any time, or launch `target\release\spotify-lite.exe` / `launch_spotify_lite.vbs` directly.

## Verification
```powershell
cargo run -- --self-check
cargo run -- --live-audio-check
```
