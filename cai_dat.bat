@echo off
chcp 65001 >nul
setlocal EnableDelayedExpansion
cd /d "%~dp0"

set "NO_PAUSE=0"
if /I "%~1"=="--no-pause" set "NO_PAUSE=1"

echo ==================================================
echo   Spotify Lite - Cai dat tu dong 1 cham
echo ==================================================
echo.

:: 1. Kiem tra Rust/Cargo (bo sung %USERPROFILE%\.cargo\bin vao PATH neu can)
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>&1
if errorlevel 1 (
    echo [1/3] Chua thay Rust/Cargo. Dang cai Rustup qua winget...
    where winget >nul 2>&1
    if errorlevel 1 (
        echo [LOI] Khong tim thay cargo va winget. Hay cai Rust tai https://rustup.rs roi chay lai cai_dat.bat.
        goto :fail
    )
    winget install --id Rustlang.Rustup -e --source winget --accept-source-agreements --accept-package-agreements
    set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
    where cargo >nul 2>&1
    if errorlevel 1 (
        echo [LOI] Da cai Rustup nhung PATH chua cap nhat. Hay dong cua so nay va bam dup cai_dat.bat lai 1 lan nua.
        goto :fail
    )
) else (
    echo [1/3] Da co Rust/Cargo.
)

:: 2. Build ban release (nhanh neu da build san)
echo [2/3] Dang build Spotify Lite (release)...
cargo build --release
if errorlevel 1 (
    echo [LOI] Build Spotify Lite that bai!
    goto :fail
)

set "APP_EXE=%~dp0target\release\spotify-lite.exe"
if not exist "%APP_EXE%" (
    echo [LOI] Khong tim thay "%APP_EXE%" sau khi build.
    goto :fail
)

:: 3. Cai moi truong vao thu muc env\ va tao shortcut ngoai Desktop
:: Dung "start /wait" vi ban release la Windows GUI subsystem (khong tu cho neu goi truc tiep).
echo [3/3] Dang cai moi truong vao "%~dp0env\" va tao shortcut ngoai Desktop...
echo       (Lan dau co the mat vai phut neu can tai yt-dlp / ffmpeg / Deno)
start "" /wait "%APP_EXE%" --setup
if errorlevel 1 (
    echo [LOI] Qua trinh cai dat gap loi, ma loi: !errorlevel!.
    goto :fail
)

echo.
echo ==================================================
echo   CAI DAT HOAN TAT
echo ==================================================
if exist "%~dp0env\bin\yt-dlp.exe"   (echo   [OK] env\bin\yt-dlp.exe)   else (echo   [-] Thieu env\bin\yt-dlp.exe)
if exist "%~dp0env\bin\ffmpeg.exe"   (echo   [OK] env\bin\ffmpeg.exe)   else (echo   [-] Thieu env\bin\ffmpeg.exe - dung .m4a)
if exist "%~dp0env\bin\ffprobe.exe"  (echo   [OK] env\bin\ffprobe.exe)  else (echo   [-] Thieu env\bin\ffprobe.exe)
if exist "%~dp0env\bin\deno.exe"     (echo   [OK] env\bin\deno.exe)     else (echo   [-] Thieu env\bin\deno.exe)
if exist "%~dp0env\spotify-lite.ico" (echo   [OK] env\spotify-lite.ico)
echo   [OK] Da tao shortcut "Spotify Lite" ngoai Desktop.
echo.
echo Ban co the mo Spotify Lite ngay bang bieu tuong ngoai Desktop.

if "%NO_PAUSE%"=="0" pause
exit /b 0

:fail
echo.
if "%NO_PAUSE%"=="0" pause
exit /b 1
