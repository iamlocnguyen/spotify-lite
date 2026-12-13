//! Official Spotify Web API client and defensive JSON models.

pub mod client;
pub mod models;

pub use client::SpotifyClient;
pub use models::{SpotifyPage, SpotifyPlaylist, SpotifyTrack};
