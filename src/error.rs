//! Unified error types for `spotify-lite` (native Rust music player).

use thiserror::Error;

/// Top-level error enum returned by search, audio caching, playback, and library modules.
#[derive(Debug, Error)]
pub enum AppError {
    /// Input query, track ID, or URL failed validation.
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    /// `yt-dlp` binary was not found locally or on `PATH`.
    #[error("Chưa có yt-dlp. Hãy bấm 'Tải yt-dlp' ở góc trên để cài tự động 1 lần.")]
    MissingYtDlp,

    /// Search, metadata parsing, or audio stream download failed (`yt-dlp` / `ffmpeg`).
    #[error("Lỗi tải nhạc: {0}")]
    Provider(String),

    /// Spotify Web API HTTP, rate-limit, or JSON payload failure.
    #[error("Lỗi Spotify API: {0}")]
    SpotifyApi(String),

    /// Audio output device or decoder (`rodio` / `symphonia`) failed.
    #[error("Lỗi phát âm thanh: {0}")]
    Audio(String),

    /// Network download failed.
    #[error("Lỗi mạng: {0}")]
    Network(String),

    /// Spotify OAuth / session error or cancellation.
    #[error("Lỗi đăng nhập: {0}")]
    Auth(String),

    /// User cancelled login flow intentionally.
    #[error("Đã huỷ đăng nhập.")]
    AuthCancelled,

    /// Filesystem I/O failure with context.
    #[error("Lỗi đọc/ghi ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
}

impl AppError {
    /// Wraps a `std::io::Error` with a short contextual description.
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}
