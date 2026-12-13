//! Central application state (`PlayerApp`), async command orchestration, and
//! `AppMsg` state transitions for the Spotify Web-styled `iced 0.14` UI.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::widget::operation::{focus, snap_to};
use iced::widget::scrollable;
use iced::{Element, Size, Subscription, Task, Theme, event, keyboard, time, window};

use crate::audio::{AudioCmd, AudioEvent, AudioEventSource, AudioHandle};
use crate::auth::store::{
    KeyringTokenStore, SpotifyAppConfig, TokenStore, default_spotify_config_path,
    load_spotify_config, save_spotify_config,
};
use crate::auth::token::TokenManager;
use crate::auth::{self, AuthStatus};
use crate::domain::{
    ActiveTab, NavHistory, NavRoute, PlayableItem, RepeatMode, Track, build_shuffle_order,
    clamp_volume, next_queue_index, prev_queue_index,
};
use crate::error::AppError;
use crate::library::{self, UserLibrary};
use crate::matcher::{self, MatchedCandidate};
use crate::provider;
use crate::setup::{self, SetupReport};
use crate::spotify::{SpotifyClient, SpotifyPage, SpotifyPlaylist, SpotifyTrack};
use crate::tray::{TrayAction, TrayHandle};
use crate::ui;

/// Sub-source shown under `Bài hát đã thích` when logged into Spotify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikedSource {
    Spotify,
    Local,
}

/// Filter chips shown at the top of the Spotify Web Home view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeFilter {
    All,
    Music,
    Playlists,
}

/// Filter chips shown in the left Library Sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarFilter {
    All,
    Playlists,
    Saved,
}

/// Messages driving `PlayerApp`.
/// Result of best-effort profile resolution after session authentication or restoration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileResolution {
    pub display_name: String,
    pub refreshed_from_api: bool,
    pub warning: Option<String>,
}

/// Resolves the user's Spotify display name via `GET /v1/me` without failing login on transient
/// `429` rate-limit or network errors once a valid session token is already held.
///
/// Propagates [`AppError::Auth`] (`401`/expired session) so invalid sessions still require re-auth.
pub(crate) async fn resolve_profile_best_effort(
    sp: &SpotifyClient,
    cached_name: Option<String>,
) -> Result<ProfileResolution, AppError> {
    match sp.get_me().await {
        Ok(me) => Ok(ProfileResolution {
            display_name: me.display_name,
            refreshed_from_api: true,
            warning: None,
        }),
        Err(AppError::Auth(msg)) => Err(AppError::Auth(msg)),
        Err(err) => {
            let fallback = cached_name
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Tài khoản Spotify".into());
            Ok(ProfileResolution {
                display_name: fallback,
                refreshed_from_api: false,
                warning: Some(err.to_string()),
            })
        }
    }
}

/// Returns `true` when an error message from [`SpotifyClient`] indicates HTTP `429` rate limiting.
pub(crate) fn is_rate_limit_429(err: &str) -> bool {
    err.contains("(429)")
}

/// Validates both the session `epoch` and search `seq` fencing tokens before applying
/// an asynchronous search response to UI state.
pub(crate) fn is_current_search_fence(
    current_epoch: u64,
    current_seq: u64,
    logged_in: bool,
    epoch: u64,
    seq: u64,
) -> bool {
    logged_in && current_epoch == epoch && current_seq == seq
}

#[derive(Debug, Clone)]
pub enum AppMsg {
    QueryChanged(String),
    ClearSearch,
    FocusSearch,
    SubmitSearch,
    SpotifySearchDone(u64, u64, String, Result<Vec<SpotifyTrack>, String>),
    YtDlpSearchDone(u64, u64, Result<Vec<Track>, String>),
    SwitchTab(ActiveTab),
    NavigateHome,
    GoBack,
    GoForward,
    OpenPlaylistsOverview,
    OpenLocalPlaylist(String),
    HomeFilterChanged(HomeFilter),
    SidebarFilterChanged(SidebarFilter),
    ToggleSidebarCollapsed,
    ListFilterChanged(String),
    SwitchLikedSource(LikedSource),
    Scrolled(f32),
    PlayLocalList(Vec<Track>, usize),
    PlayPlayableList(Vec<PlayableItem>, usize),
    PlayAllCurrent,
    AddToQueue(PlayableItem),
    JumpQueueIndex(usize),
    RemoveFromQueue(usize),
    ClearUpcomingQueue,
    ToggleQueue,
    ToggleShuffle,
    CycleRepeat,
    ToggleMute,
    OpenCreatePlaylistModal,
    CloseCreatePlaylistModal,
    PlaylistNameInputChanged(String),
    SubmitCreatePlaylist,
    StartRenameLocalPlaylist(String),
    CancelRenameLocalPlaylist,
    RenamePlaylistInputChanged(String),
    SubmitRenameLocalPlaylist,
    DeleteLocalPlaylist(String),
    OpenAddToPlaylist(PlayableItem),
    CloseAddToPlaylist,
    QuickPlaylistNameChanged(String),
    AddTargetToPlaylist(String),
    CreateAndAddTargetToPlaylist,
    RemoveItemFromLocalPlaylist(String, String),
    SpotifyResolved(u64, SpotifyTrack, Result<(Option<Track>, Vec<MatchedCandidate>), String>),
    OpenCandidatePicker(SpotifyTrack),
    CandidatesLoaded(u64, SpotifyTrack, Result<Vec<MatchedCandidate>, String>),
    PickCandidate(SpotifyTrack, Track),
    CloseCandidatePicker,
    AudioReady(u64, Track, Option<SpotifyTrack>, Result<PathBuf, String>),
    AudioEvent(AudioEvent),
    PrefetchDone(u64),
    TogglePause,
    NextTrack,
    PrevTrack,
    SeekPreview(f32),
    SeekCommit,
    VolumeChanged(f32),
    ToggleLikeLocal(Track),
    ToggleLikeSpotify(SpotifyTrack),
    SpotifyLikeSyncDone(u64, SpotifyTrack, bool, Result<(), String>),
    ClickLoginButton,
    CloseLoginPanel,
    StartWebViewLogin,
    CancelLogin,
    LoginDone(u64, Result<ProfileResolution, String>),
    SessionRestored(u64, Result<Option<ProfileResolution>, String>),
    LogoutSpotify,
    LogoutDone(u64, Result<(), String>),
    LoadMoreSpotifyLiked,
    SpotifyLikedLoaded(u64, bool, Result<SpotifyPage<SpotifyTrack>, String>),
    LoadMorePlaylists,
    SpotifyPlaylistsLoaded(u64, bool, Result<SpotifyPage<SpotifyPlaylist>, String>),
    OpenPlaylist(SpotifyPlaylist),
    BackToPlaylists,
    LoadMorePlaylistItems,
    PlaylistItemsLoaded(u64, String, bool, Result<SpotifyPage<SpotifyTrack>, String>),
    OpenExternalUrl(String),
    DownloadYtDlp,
    YtDlpDone(Result<PathBuf, String>),
    RunSetup,
    SetupDone(SetupReport),
    WindowCloseRequested(window::Id),
    RestoreWindow(Option<window::Id>),
    Tick,
}

/// Central state for `Spotify Lite`.
pub struct PlayerApp {
    pub(crate) query: String,
    pub(crate) searching: bool,
    pub(crate) search_results: Vec<Track>,
    pub(crate) spotify_search_results: Vec<SpotifyTrack>,
    pub(crate) nav: NavHistory,
    pub(crate) tab: ActiveTab,
    pub(crate) home_filter: HomeFilter,
    pub(crate) sidebar_filter: SidebarFilter,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) show_queue: bool,
    pub(crate) list_filter: String,
    pub(crate) liked_source: LikedSource,
    pub(crate) library: UserLibrary,
    library_path: Option<PathBuf>,
    match_cache_path: Option<PathBuf>,
    config_path: Option<PathBuf>,
    pub(crate) spotify_config: SpotifyAppConfig,
    pub(crate) show_login_panel: bool,
    pub(crate) restoring_session: bool,
    pub(crate) auth_status: AuthStatus,
    account_epoch: u64,
    search_seq: u64,
    tokens: TokenManager,
    spotify: SpotifyClient,
    pub(crate) spotify_liked: Vec<SpotifyTrack>,
    pub(crate) spotify_liked_ids: HashSet<String>,
    pub(crate) spotify_liked_next: Option<String>,
    pub(crate) loading_spotify_liked: bool,
    pub(crate) spotify_playlists: Vec<SpotifyPlaylist>,
    pub(crate) spotify_playlists_next: Option<String>,
    pub(crate) loading_playlists: bool,
    pub(crate) selected_playlist: Option<SpotifyPlaylist>,
    pub(crate) selected_local_playlist_id: Option<String>,
    pub(crate) playlist_tracks: Vec<SpotifyTrack>,
    pub(crate) playlist_tracks_next: Option<String>,
    pub(crate) loading_playlist_tracks: bool,
    pub(crate) show_create_playlist_modal: bool,
    pub(crate) playlist_name_input: String,
    pub(crate) renaming_playlist_id: Option<String>,
    pub(crate) rename_playlist_input: String,
    pub(crate) add_to_playlist_target: Option<PlayableItem>,
    pub(crate) quick_playlist_name: String,
    pub(crate) candidate_picker: Option<(SpotifyTrack, Vec<MatchedCandidate>)>,
    loading_candidates: bool,
    pub(crate) spotify_queue: Vec<PlayableItem>,
    pub(crate) spotify_queue_idx: Option<usize>,
    pub(crate) shuffle: bool,
    pub(crate) shuffle_order: Vec<usize>,
    pub(crate) repeat: RepeatMode,
    pub(crate) now_playing_item: Option<PlayableItem>,
    pub(crate) is_playing: bool,
    pub(crate) loading_track: bool,
    pub(crate) position_secs: u64,
    pub(crate) seek_preview: Option<f32>,
    pub(crate) duration_secs: u64,
    pub(crate) volume: f32,
    pub(crate) last_nonzero_volume: f32,
    pub(crate) scroll_y: f32,
    pub(crate) ytdlp_ready: bool,
    pub(crate) downloading_ytdlp: bool,
    pub(crate) installing_setup: bool,
    pub(crate) status_text: String,
    pub(crate) status_error: bool,
    play_gen: u64,
    search_abort: Option<iced::task::Handle>,
    download_abort: Option<iced::task::Handle>,
    prefetch_abort: Option<iced::task::Handle>,
    login_abort: Option<iced::task::Handle>,
    audio: AudioHandle,
    tray: Option<TrayHandle>,
    window_id: Option<window::Id>,
}

/// Launches the lightweight native `Spotify Lite` window.
pub fn run_gui() -> iced::Result {
    iced::application(PlayerApp::boot, PlayerApp::update, PlayerApp::view)
        .title("Spotify Lite")
        .theme(|_: &PlayerApp| Theme::Dark)
        .subscription(PlayerApp::subscription)
        .window(window::Settings {
            size: Size::new(1120.0, 720.0),
            min_size: Some(Size::new(680.0, 480.0)),
            position: window::Position::Centered,
            exit_on_close_request: false,
            ..Default::default()
        })
        .run()
}

impl PlayerApp {
    fn boot() -> (Self, Task<AppMsg>) {
        let library_path = library::default_library_path().ok();
        let library = library_path
            .as_deref()
            .map(library::load_library)
            .unwrap_or_default();
        let match_cache_path = matcher::default_match_cache_path().ok();
        let config_path = default_spotify_config_path().ok();
        let spotify_config = config_path
            .as_deref()
            .map(load_spotify_config)
            .unwrap_or_default();

        let store = Arc::new(KeyringTokenStore);
        let restoring_session = store.load().ok().flatten().is_some();
        let tokens = TokenManager::new(store);
        let spotify = SpotifyClient::new(tokens.clone());

        let ytdlp_ready = provider::resolve_ytdlp_binary().is_some();
        let status_text = if ytdlp_ready {
            String::new()
        } else {
            "Bấm 'Tải yt-dlp' 1 lần để chuẩn bị bộ phát âm thanh.".into()
        };

        let tray = match TrayHandle::new() {
            Ok(t) => Some(t),
            Err(err) => {
                tracing::warn!("System tray unavailable, falling back to normal close: {err}");
                None
            }
        };

        let mut startup_task = Task::none();
        let epoch = 1u64;
        if restoring_session {
            let tm_boot = tokens.clone();
            let sp_boot = spotify.clone();
            let cached_name = spotify_config.cached_display_name.clone();
            startup_task = Task::perform(
                async move {
                    match tm_boot.restore_from_store().await {
                        Ok(true) => {
                            let profile = resolve_profile_best_effort(&sp_boot, cached_name).await?;
                            Ok(Some(profile))
                        }
                        Ok(false) => Ok(None),
                        Err(err) => Err(err),
                    }
                },
                move |res| AppMsg::SessionRestored(epoch, res.map_err(|e| e.to_string())),
            );
        }

        (
            Self {
                query: String::new(),
                searching: false,
                search_results: Vec::new(),
                spotify_search_results: Vec::new(),
                nav: NavHistory::default(),
                tab: ActiveTab::Home,
                home_filter: HomeFilter::All,
                sidebar_filter: SidebarFilter::All,
                sidebar_collapsed: false,
                show_queue: false,
                list_filter: String::new(),
                liked_source: LikedSource::Local,
                library,
                library_path,
                match_cache_path,
                config_path,
                spotify_config,
                show_login_panel: false,
                restoring_session,
                auth_status: AuthStatus::Guest,
                account_epoch: epoch,
                search_seq: 0,
                tokens,
                spotify,
                spotify_liked: Vec::new(),
                spotify_liked_ids: HashSet::new(),
                spotify_liked_next: None,
                loading_spotify_liked: false,
                spotify_playlists: Vec::new(),
                spotify_playlists_next: None,
                loading_playlists: false,
                selected_playlist: None,
                selected_local_playlist_id: None,
                playlist_tracks: Vec::new(),
                playlist_tracks_next: None,
                loading_playlist_tracks: false,
                show_create_playlist_modal: false,
                playlist_name_input: String::new(),
                renaming_playlist_id: None,
                rename_playlist_input: String::new(),
                add_to_playlist_target: None,
                quick_playlist_name: String::new(),
                candidate_picker: None,
                loading_candidates: false,
                spotify_queue: Vec::new(),
                spotify_queue_idx: None,
                shuffle: false,
                shuffle_order: Vec::new(),
                repeat: RepeatMode::Off,
                now_playing_item: None,
                is_playing: false,
                loading_track: false,
                position_secs: 0,
                seek_preview: None,
                duration_secs: 0,
                volume: 0.8,
                last_nonzero_volume: 0.8,
                scroll_y: 0.0,
                ytdlp_ready,
                downloading_ytdlp: false,
                installing_setup: false,
                status_text,
                status_error: false,
                play_gen: 0,
                search_abort: None,
                download_abort: None,
                prefetch_abort: None,
                login_abort: None,
                audio: AudioHandle::spawn(),
                tray,
                window_id: None,
            },
            startup_task,
        )
    }

    fn subscription(&self) -> Subscription<AppMsg> {
        let mut subs = vec![
            Subscription::run_with(self.audio.event_source(), audio_event_stream),
            window::close_requests().map(AppMsg::WindowCloseRequested),
            event::listen_with(Self::handle_window_event),
        ];
        // Poll System Tray only once per second when active; audio progress/state is event-driven.
        if self.tray.is_some() {
            subs.push(time::every(Duration::from_millis(1000)).map(|_| AppMsg::Tick));
        }
        Subscription::batch(subs)
    }

    /// Maps `Ctrl+K` to Search focus and `Space` (only when not captured by any `text_input`)
    /// to Play/Pause.
    fn handle_window_event(
        ev: iced::Event,
        status: event::Status,
        _: window::Id,
    ) -> Option<AppMsg> {
        let iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat: false,
            ..
        }) = ev
        else {
            return None;
        };

        if modifiers.control()
            && matches!(&key, keyboard::Key::Character(c) if c.eq_ignore_ascii_case("k"))
        {
            return Some(AppMsg::FocusSearch);
        }

        // Only trigger Space Play/Pause if no focused widget (like Search or modal input) consumed it.
        if status == event::Status::Ignored
            && key == keyboard::Key::Named(keyboard::key::Named::Space)
        {
            return Some(AppMsg::TogglePause);
        }
        None
    }

    /// Returns `true` when authenticated with Spotify Web API.
    pub(crate) fn is_logged_in(&self) -> bool {
        matches!(self.auth_status, AuthStatus::LoggedIn { .. })
    }

    /// Enforces Approach 3's Auth Gate: playback requires an active Spotify session.
    fn require_login_for_playback(&mut self) -> bool {
        if self.is_logged_in() {
            return true;
        }
        self.show_login_panel = true;
        self.status_error = false;
        self.status_text = "Vui lòng đăng nhập tài khoản Spotify để nghe nhạc.".into();
        false
    }

    /// Returns the upcoming queue indices in active playback order (linear or shuffled).
    pub(crate) fn upcoming_queue_indices(&self) -> Vec<usize> {
        let len = self.spotify_queue.len();
        if len == 0 {
            return Vec::new();
        }
        if self.shuffle && self.shuffle_order.len() == len {
            return match self.spotify_queue_idx {
                Some(cur) => {
                    let pos = self
                        .shuffle_order
                        .iter()
                        .position(|&i| i == cur)
                        .unwrap_or(0);
                    self.shuffle_order[(pos + 1)..].to_vec()
                }
                None => self.shuffle_order.clone(),
            };
        }
        match self.spotify_queue_idx {
            Some(cur) => ((cur + 1)..len).collect(),
            None => (0..len).collect(),
        }
    }

    fn rebuild_shuffle_order(&mut self) {
        if self.shuffle {
            let seed = self
                .play_gen
                .wrapping_add(Self::current_unix_secs().unwrap_or(1));
            self.shuffle_order =
                build_shuffle_order(self.spotify_queue.len(), self.spotify_queue_idx, seed);
        } else {
            self.shuffle_order.clear();
        }
    }

    fn save_lib(&self) {
        if let Some(p) = &self.library_path {
            let _ = library::save_library(p, &self.library);
        }
    }

    fn save_lib_async(&self) {
        let Some(p) = self.library_path.clone() else {
            return;
        };
        let lib = self.library.clone();
        static SAVE_LIB_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
            std::sync::OnceLock::new();
        tokio::task::spawn_blocking(move || {
            let lock = SAVE_LIB_LOCK.get_or_init(|| std::sync::Mutex::new(()));
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = library::save_library(&p, &lib);
        });
    }

    fn save_cfg(&self) {
        if let Some(p) = &self.config_path {
            let _ = save_spotify_config(p, &self.spotify_config);
        }
    }

    fn current_unix_secs() -> Option<u64> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    }

    fn bump_epoch(&mut self) -> u64 {
        self.account_epoch = self.account_epoch.wrapping_add(1);
        self.account_epoch
    }

    fn reset_scroll_task(&mut self) -> Task<AppMsg> {
        self.scroll_y = 0.0;
        snap_to("main_content", scrollable::RelativeOffset::START)
    }

    fn apply_route(&mut self, route: NavRoute) -> Task<AppMsg> {
        self.list_filter.clear();
        self.renaming_playlist_id = None;
        match route {
            NavRoute::Home => {
                self.tab = ActiveTab::Home;
                self.reset_scroll_task()
            }
            NavRoute::Search => {
                self.tab = ActiveTab::Search;
                self.reset_scroll_task()
            }
            NavRoute::Liked => {
                self.tab = ActiveTab::Liked;
                self.reset_scroll_task()
            }
            NavRoute::Recent => {
                self.tab = ActiveTab::Recent;
                self.reset_scroll_task()
            }
            NavRoute::PlaylistsOverview => {
                self.tab = ActiveTab::Playlists;
                self.selected_playlist = None;
                self.playlist_tracks.clear();
                self.playlist_tracks_next = None;
                self.reset_scroll_task()
            }
            NavRoute::LocalPlaylist(id) => {
                if self.library.playlist(&id).is_some() {
                    self.tab = ActiveTab::LocalPlaylist;
                    self.selected_local_playlist_id = Some(id);
                } else {
                    self.tab = ActiveTab::Playlists;
                    self.selected_local_playlist_id = None;
                }
                self.reset_scroll_task()
            }
            NavRoute::SpotifyPlaylist(pl_id) => {
                if let Some(pl) = self
                    .spotify_playlists
                    .iter()
                    .find(|p| p.id == pl_id)
                    .cloned()
                {
                    self.load_spotify_playlist(pl)
                } else {
                    self.tab = ActiveTab::Playlists;
                    self.selected_playlist = None;
                    self.reset_scroll_task()
                }
            }
        }
    }

    fn navigate_to(&mut self, route: NavRoute) -> Task<AppMsg> {
        self.nav.navigate(route.clone());
        self.apply_route(route)
    }

    fn load_spotify_playlist(&mut self, pl: SpotifyPlaylist) -> Task<AppMsg> {
        let pl_id = pl.id.clone();
        self.tab = ActiveTab::Playlists;
        self.selected_playlist = Some(pl);
        self.playlist_tracks.clear();
        self.playlist_tracks_next = None;
        self.loading_playlist_tracks = true;
        let epoch = self.account_epoch;
        let sp = self.spotify.clone();
        let pid_msg = pl_id.clone();
        let snap = self.reset_scroll_task();
        let load_task = Task::perform(
            async move {
                sp.get_playlist_items_page(&pl_id, None, 30)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |res| AppMsg::PlaylistItemsLoaded(epoch, pid_msg, true, res),
        );
        Task::batch([snap, load_task])
    }

    fn stop_playback(&mut self) {
        self.play_gen = self.play_gen.wrapping_add(1);
        self.audio.send(AudioCmd::Stop {
            gen_id: self.play_gen,
        });
        self.download_abort = None;
        self.prefetch_abort = None;
        self.loading_track = false;
        self.is_playing = false;
        self.position_secs = 0;
        self.duration_secs = 0;
        self.seek_preview = None;
        self.now_playing_item = None;
    }

    fn start_resolved_track(
        &mut self,
        track: Track,
        spotify_meta: Option<SpotifyTrack>,
    ) -> Task<AppMsg> {
        self.play_gen = self.play_gen.wrapping_add(1);
        let gen_id = self.play_gen;
        self.audio.send(AudioCmd::Stop { gen_id });
        self.download_abort = None;
        self.prefetch_abort = None;
        self.loading_track = true;
        self.is_playing = false;
        self.position_secs = 0;
        self.seek_preview = None;
        self.duration_secs = spotify_meta
            .as_ref()
            .map(|s| s.duration_secs)
            .filter(|&d| d > 0)
            .unwrap_or(track.duration_secs);
        self.status_error = false;
        self.status_text = format!("Đang tải âm thanh: {} — {}...", track.title, track.artist);
        self.library.record_recent(&track);
        self.save_lib_async();

        let (task, handle) = Task::perform(
            async move {
                let res = provider::ensure_track_audio_cached(&track)
                    .await
                    .map_err(|e| e.to_string());
                (gen_id, track, spotify_meta, res)
            },
            |(g, t, sp, r)| AppMsg::AudioReady(g, t, sp, r),
        )
        .abortable();
        self.download_abort = Some(handle.abort_on_drop());
        task
    }

    fn start_spotify_track(&mut self, sp: SpotifyTrack) -> Task<AppMsg> {
        self.play_gen = self.play_gen.wrapping_add(1);
        let gen_id = self.play_gen;
        self.audio.send(AudioCmd::Stop { gen_id });
        self.download_abort = None;
        self.prefetch_abort = None;
        self.loading_track = true;
        self.is_playing = false;
        self.position_secs = 0;
        self.seek_preview = None;
        self.duration_secs = sp.duration_secs;
        self.status_error = false;
        self.status_text = format!("Đang tìm nguồn phát: {} — {}...", sp.title, sp.artists_display());
        let cache_path = self.match_cache_path.clone();

        let (task, handle) = Task::perform(
            async move {
                let res = matcher::resolve_spotify_track(&sp, cache_path.as_deref())
                    .await
                    .map_err(|e| e.to_string());
                (gen_id, sp, res)
            },
            |(g, s, r)| AppMsg::SpotifyResolved(g, s, r),
        )
        .abortable();
        self.download_abort = Some(handle.abort_on_drop());
        task
    }

    /// Pre-caches the next queued track silently while the current track plays so
    /// advancing to the next song starts instantly from local cache.
    fn schedule_next_prefetch(&mut self) -> Task<AppMsg> {
        self.prefetch_abort = None;
        if self.repeat == RepeatMode::One {
            return Task::none();
        }
        let Some(next_idx) = next_queue_index(
            self.spotify_queue.len(),
            self.spotify_queue_idx,
            &self.shuffle_order,
            self.repeat,
            false,
        ) else {
            return Task::none();
        };
        if Some(next_idx) == self.spotify_queue_idx {
            return Task::none();
        }
        let Some(next_item) = self.spotify_queue.get(next_idx).cloned() else {
            return Task::none();
        };
        let gen_id = self.play_gen;
        let cache_path = self.match_cache_path.clone();
        let (task, handle) = Task::perform(
            async move {
                match next_item {
                    PlayableItem::Local(track) => {
                        if let Err(err) = provider::ensure_track_audio_cached(&track).await {
                            tracing::debug!(id = %track.id, error = %err, "Prefetch skipped");
                        }
                    }
                    PlayableItem::Spotify(sp) => {
                        if let Ok((Some(track), _)) =
                            matcher::resolve_spotify_track(&sp, cache_path.as_deref()).await
                            && let Err(err) = provider::ensure_track_audio_cached(&track).await
                        {
                            tracing::debug!(id = %track.id, error = %err, "Prefetch skipped");
                        }
                    }
                }
                gen_id
            },
            AppMsg::PrefetchDone,
        )
        .abortable();
        self.prefetch_abort = Some(handle.abort_on_drop());
        task
    }

    fn play_queue_index(&mut self, idx: usize) -> Task<AppMsg> {
        if !self.require_login_for_playback() {
            return Task::none();
        }
        let Some(item) = self.spotify_queue.get(idx).cloned() else {
            return Task::none();
        };
        self.spotify_queue_idx = Some(idx);
        self.now_playing_item = Some(item.clone());
        match item {
            PlayableItem::Local(t) => self.start_resolved_track(t, None),
            PlayableItem::Spotify(s) => self.start_spotify_track(s),
        }
    }

    fn advance_queue(&mut self, user_initiated: bool) -> Task<AppMsg> {
        let Some(next) = next_queue_index(
            self.spotify_queue.len(),
            self.spotify_queue_idx,
            &self.shuffle_order,
            self.repeat,
            user_initiated,
        ) else {
            return Task::none();
        };
        self.play_queue_index(next)
    }

    fn step_back_queue(&mut self) -> Task<AppMsg> {
        if !self.require_login_for_playback() {
            return Task::none();
        }
        if self.position_secs > 3 {
            self.position_secs = 0;
            self.seek_preview = None;
            self.audio.send(AudioCmd::Seek(Duration::ZERO));
            return Task::none();
        }
        if let Some(prev) = prev_queue_index(
            self.spotify_queue.len(),
            self.spotify_queue_idx,
            &self.shuffle_order,
            self.repeat,
        ) {
            return self.play_queue_index(prev);
        }
        Task::none()
    }

    fn current_view_playable_items(&self) -> Vec<PlayableItem> {
        let fq = self.list_filter.trim().to_lowercase();
        let matches = |it: &PlayableItem| -> bool {
            fq.is_empty()
                || it.title().to_lowercase().contains(&fq)
                || it.artist_display().to_lowercase().contains(&fq)
                || it.album_display().to_lowercase().contains(&fq)
        };
        match self.tab {
            ActiveTab::Search => {
                if !self.spotify_search_results.is_empty() {
                    self.spotify_search_results
                        .iter()
                        .cloned()
                        .map(PlayableItem::Spotify)
                        .filter(matches)
                        .collect()
                } else {
                    self.search_results
                        .iter()
                        .cloned()
                        .map(PlayableItem::Local)
                        .filter(matches)
                        .collect()
                }
            }
            ActiveTab::Liked => {
                if self.is_logged_in() && self.liked_source == LikedSource::Spotify {
                    self.spotify_liked
                        .iter()
                        .cloned()
                        .map(PlayableItem::Spotify)
                        .filter(matches)
                        .collect()
                } else {
                    self.library
                        .liked
                        .iter()
                        .cloned()
                        .map(PlayableItem::Local)
                        .filter(matches)
                        .collect()
                }
            }
            ActiveTab::Playlists => self
                .playlist_tracks
                .iter()
                .cloned()
                .map(PlayableItem::Spotify)
                .filter(matches)
                .collect(),
            ActiveTab::LocalPlaylist => self
                .selected_local_playlist_id
                .as_deref()
                .and_then(|id| self.library.playlist(id))
                .map(|pl| {
                    pl.entries
                        .iter()
                        .filter(|it| matches(it))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            ActiveTab::Recent | ActiveTab::Home => self
                .library
                .recent
                .iter()
                .cloned()
                .map(PlayableItem::Local)
                .filter(matches)
                .collect(),
        }
    }

    /// Starts the initial Spotify library sync sequentially (Liked first, then Playlists
    /// upon completion) to avoid bursting `api.spotify.com` right after login.
    fn fetch_spotify_initial_data(&mut self) -> Task<AppMsg> {
        let epoch = self.account_epoch;
        self.loading_spotify_liked = true;
        let sp1 = self.spotify.clone();
        Task::perform(
            async move {
                sp1.get_saved_tracks_page(None, 30)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |res| AppMsg::SpotifyLikedLoaded(epoch, true, res),
        )
    }

    fn fetch_my_playlists_initial(&mut self) -> Task<AppMsg> {
        let epoch = self.account_epoch;
        self.loading_playlists = true;
        let sp2 = self.spotify.clone();
        Task::perform(
            async move {
                sp2.get_my_playlists_page(None, 30)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |res| AppMsg::SpotifyPlaylistsLoaded(epoch, true, res),
        )
    }

    fn start_webview_login(&mut self) -> Task<AppMsg> {
        if matches!(self.auth_status, AuthStatus::LoggingIn) {
            return Task::none();
        }
        self.auth_status = AuthStatus::LoggingIn;
        self.status_error = false;
        self.status_text = "Đang mở cửa sổ đăng nhập Spotify...".into();

        let epoch = self.bump_epoch();
        let tm = self.tokens.clone();
        let sp = self.spotify.clone();
        let cached_name = self.spotify_config.cached_display_name.clone();

        let (task, handle) = Task::perform(
            async move {
                auth::login_with_webview(&tm).await?;
                resolve_profile_best_effort(&sp, cached_name).await
            },
            move |res| AppMsg::LoginDone(epoch, res.map_err(|e| e.to_string())),
        )
        .abortable();

        self.login_abort = Some(handle.abort_on_drop());
        task
    }

    fn is_current_search(&self, epoch: u64, seq: u64) -> bool {
        is_current_search_fence(
            self.account_epoch,
            self.search_seq,
            self.is_logged_in(),
            epoch,
            seq,
        )
    }

    fn start_spotify_search(&mut self, epoch: u64, seq: u64, q: String) -> Task<AppMsg> {
        self.status_error = false;
        self.status_text = format!("Đang tìm '{q}' trên Spotify Web API...");
        let sp = self.spotify.clone();
        let query_ctx = q.clone();
        let (task, handle) = Task::perform(
            async move { sp.search_tracks(&q, 20).await.map_err(|e| e.to_string()) },
            move |res| AppMsg::SpotifySearchDone(epoch, seq, query_ctx.clone(), res),
        )
        .abortable();
        self.search_abort = Some(handle.abort_on_drop());
        task
    }

    fn start_ytdlp_search(&mut self, epoch: u64, seq: u64, q: String) -> Task<AppMsg> {
        self.status_error = false;
        self.status_text = format!("Spotify API giới hạn (429) — đang tìm '{q}' qua yt-dlp...");
        let (task, handle) = Task::perform(
            async move { provider::search_tracks(&q, 10).await.map_err(|e| e.to_string()) },
            move |res| AppMsg::YtDlpSearchDone(epoch, seq, res),
        )
        .abortable();
        self.search_abort = Some(handle.abort_on_drop());
        task
    }

    fn handle_auth_error_if_needed(&mut self, msg: &str) {
        if msg.contains("đăng nhập lại") || msg.contains("hết hạn") {
            self.auth_status = AuthStatus::NeedsReauth;
        }
    }

    fn update(&mut self, msg: AppMsg) -> Task<AppMsg> {
        match msg {
            AppMsg::QueryChanged(q) => {
                self.query = q;
                Task::none()
            }
            AppMsg::ClearSearch => {
                self.query.clear();
                focus("global_search")
            }
            AppMsg::FocusSearch => focus("global_search"),
            AppMsg::SubmitSearch => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                let q = self.query.trim().to_owned();
                if q.is_empty() {
                    self.status_error = true;
                    self.status_text = "Hãy nhập tên bài hát hoặc ca sĩ.".into();
                    return Task::none();
                }
                // Bump search_seq and clear both result lists immediately so stale responses
                // from superseded queries cannot overwrite or linger in the UI.
                self.search_seq = self.search_seq.wrapping_add(1);
                let epoch = self.account_epoch;
                let seq = self.search_seq;
                self.search_abort = None;
                self.spotify_search_results.clear();
                self.search_results.clear();
                self.searching = true;

                let nav_task = self.navigate_to(NavRoute::Search);
                let search_task = if self.spotify.remaining_cooldown().is_some() {
                    self.start_ytdlp_search(epoch, seq, q)
                } else {
                    self.start_spotify_search(epoch, seq, q)
                };
                Task::batch([nav_task, search_task])
            }
            AppMsg::SpotifySearchDone(epoch, seq, q, res) => {
                if !self.is_current_search(epoch, seq) {
                    return Task::none();
                }
                match res {
                    Ok(tracks) => {
                        self.search_abort = None;
                        self.searching = false;
                        self.status_error = false;
                        self.status_text = format!("Spotify trả về {} bài hát.", tracks.len());
                        self.spotify_search_results = tracks;
                    }
                    Err(err) if is_rate_limit_429(&err) => {
                        return self.start_ytdlp_search(epoch, seq, q);
                    }
                    Err(err) => {
                        self.search_abort = None;
                        self.searching = false;
                        self.handle_auth_error_if_needed(&err);
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::YtDlpSearchDone(epoch, seq, res) => {
                if !self.is_current_search(epoch, seq) {
                    return Task::none();
                }
                self.search_abort = None;
                self.searching = false;
                match res {
                    Ok(tracks) => {
                        self.ytdlp_ready = true;
                        self.status_error = false;
                        self.status_text = if tracks.is_empty() {
                            "Không tìm thấy bài hát nào qua yt-dlp.".into()
                        } else {
                            format!(
                                "Spotify API giới hạn (429) — tìm thấy {} bài qua yt-dlp.",
                                tracks.len()
                            )
                        };
                        self.search_results = tracks;
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::SwitchTab(tab) => {
                let route = match tab {
                    ActiveTab::Home => NavRoute::Home,
                    ActiveTab::Search => NavRoute::Search,
                    ActiveTab::Liked => NavRoute::Liked,
                    ActiveTab::Playlists => NavRoute::PlaylistsOverview,
                    ActiveTab::Recent => NavRoute::Recent,
                    ActiveTab::LocalPlaylist => self
                        .selected_local_playlist_id
                        .clone()
                        .map(NavRoute::LocalPlaylist)
                        .unwrap_or(NavRoute::PlaylistsOverview),
                };
                self.navigate_to(route)
            }
            AppMsg::NavigateHome => self.navigate_to(NavRoute::Home),
            AppMsg::GoBack => {
                if let Some(route) = self.nav.go_back() {
                    self.apply_route(route)
                } else {
                    Task::none()
                }
            }
            AppMsg::GoForward => {
                if let Some(route) = self.nav.go_forward() {
                    self.apply_route(route)
                } else {
                    Task::none()
                }
            }
            AppMsg::OpenPlaylistsOverview => self.navigate_to(NavRoute::PlaylistsOverview),
            AppMsg::OpenLocalPlaylist(id) => self.navigate_to(NavRoute::LocalPlaylist(id)),
            AppMsg::HomeFilterChanged(f) => {
                self.home_filter = f;
                Task::none()
            }
            AppMsg::SidebarFilterChanged(f) => {
                self.sidebar_filter = f;
                Task::none()
            }
            AppMsg::ToggleSidebarCollapsed => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                Task::none()
            }
            AppMsg::ListFilterChanged(f) => {
                self.list_filter = f;
                self.reset_scroll_task()
            }
            AppMsg::SwitchLikedSource(src) => {
                self.liked_source = src;
                self.reset_scroll_task()
            }
            AppMsg::Scrolled(y) => {
                self.scroll_y = y.max(0.0);
                Task::none()
            }
            AppMsg::PlayLocalList(tracks, idx) => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                self.spotify_queue = tracks.into_iter().map(PlayableItem::Local).collect();
                self.spotify_queue_idx = Some(idx);
                self.rebuild_shuffle_order();
                self.play_queue_index(idx)
            }
            AppMsg::PlayPlayableList(items, idx) => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                self.spotify_queue = items;
                self.spotify_queue_idx = Some(idx);
                self.rebuild_shuffle_order();
                self.play_queue_index(idx)
            }
            AppMsg::PlayAllCurrent => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                let items = self.current_view_playable_items();
                if items.is_empty() {
                    return Task::none();
                }
                self.spotify_queue = items;
                self.spotify_queue_idx = None;
                self.rebuild_shuffle_order();
                let start_idx = if self.shuffle {
                    self.shuffle_order.first().copied().unwrap_or(0)
                } else {
                    0
                };
                self.play_queue_index(start_idx)
            }
            AppMsg::AddToQueue(item) => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                let title = item.title().to_owned();
                self.spotify_queue.push(item);
                if self.shuffle {
                    let new_idx = self.spotify_queue.len() - 1;
                    self.shuffle_order.push(new_idx);
                }
                self.status_error = false;
                self.status_text = format!("Đã thêm '{title}' vào hàng đợi.");
                Task::none()
            }
            AppMsg::JumpQueueIndex(idx) => self.play_queue_index(idx),
            AppMsg::RemoveFromQueue(idx) => {
                if idx >= self.spotify_queue.len() || self.spotify_queue_idx == Some(idx) {
                    return Task::none();
                }
                self.spotify_queue.remove(idx);
                if let Some(cur) = self.spotify_queue_idx
                    && idx < cur
                {
                    self.spotify_queue_idx = Some(cur - 1);
                }
                self.rebuild_shuffle_order();
                Task::none()
            }
            AppMsg::ClearUpcomingQueue => {
                if let Some(cur_idx) = self.spotify_queue_idx {
                    if let Some(cur_item) = self.spotify_queue.get(cur_idx).cloned() {
                        self.spotify_queue = vec![cur_item];
                        self.spotify_queue_idx = Some(0);
                    }
                } else {
                    self.spotify_queue.clear();
                }
                self.rebuild_shuffle_order();
                Task::none()
            }
            AppMsg::ToggleQueue => {
                self.show_queue = !self.show_queue;
                Task::none()
            }
            AppMsg::ToggleShuffle => {
                self.shuffle = !self.shuffle;
                self.rebuild_shuffle_order();
                self.status_error = false;
                self.status_text = if self.shuffle {
                    "Đã bật phát ngẫu nhiên.".into()
                } else {
                    "Đã tắt phát ngẫu nhiên.".into()
                };
                Task::none()
            }
            AppMsg::CycleRepeat => {
                self.repeat = self.repeat.cycle();
                self.status_error = false;
                self.status_text = match self.repeat {
                    RepeatMode::Off => "Lặp lại: Tắt".into(),
                    RepeatMode::All => "Lặp lại: Tất cả danh sách".into(),
                    RepeatMode::One => "Lặp lại: 1 bài".into(),
                };
                Task::none()
            }
            AppMsg::ToggleMute => {
                if self.volume > 0.001 {
                    self.last_nonzero_volume = self.volume;
                    self.volume = 0.0;
                } else {
                    self.volume = clamp_volume(if self.last_nonzero_volume > 0.05 {
                        self.last_nonzero_volume
                    } else {
                        0.8
                    });
                }
                self.audio.send(AudioCmd::SetVolume(self.volume));
                Task::none()
            }
            AppMsg::OpenCreatePlaylistModal => {
                self.show_create_playlist_modal = true;
                self.playlist_name_input.clear();
                focus("create_playlist_input")
            }
            AppMsg::CloseCreatePlaylistModal => {
                self.show_create_playlist_modal = false;
                self.playlist_name_input.clear();
                Task::none()
            }
            AppMsg::PlaylistNameInputChanged(v) => {
                self.playlist_name_input = v;
                Task::none()
            }
            AppMsg::SubmitCreatePlaylist => {
                let now = Self::current_unix_secs().unwrap_or(1);
                match self.library.create_playlist(&self.playlist_name_input, now) {
                    Ok(new_id) => {
                        self.save_lib();
                        self.show_create_playlist_modal = false;
                        self.playlist_name_input.clear();
                        self.status_error = false;
                        self.status_text = "Đã tạo playlist mới.".into();
                        self.navigate_to(NavRoute::LocalPlaylist(new_id))
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err.to_string();
                        Task::none()
                    }
                }
            }
            AppMsg::StartRenameLocalPlaylist(pl_id) => {
                if let Some(pl) = self.library.playlist(&pl_id) {
                    self.rename_playlist_input = pl.name.clone();
                    self.renaming_playlist_id = Some(pl_id);
                }
                Task::none()
            }
            AppMsg::CancelRenameLocalPlaylist => {
                self.renaming_playlist_id = None;
                self.rename_playlist_input.clear();
                Task::none()
            }
            AppMsg::RenamePlaylistInputChanged(v) => {
                self.rename_playlist_input = v;
                Task::none()
            }
            AppMsg::SubmitRenameLocalPlaylist => {
                let Some(pl_id) = self.renaming_playlist_id.clone() else {
                    return Task::none();
                };
                match self
                    .library
                    .rename_playlist(&pl_id, &self.rename_playlist_input)
                {
                    Ok(new_name) => {
                        self.save_lib();
                        self.renaming_playlist_id = None;
                        self.rename_playlist_input.clear();
                        self.status_error = false;
                        self.status_text = format!("Đã đổi tên playlist thành '{new_name}'.");
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err.to_string();
                    }
                }
                Task::none()
            }
            AppMsg::DeleteLocalPlaylist(pl_id) => {
                if self.library.delete_playlist(&pl_id) {
                    self.save_lib();
                    self.nav.prune_local_playlist(&pl_id);
                    if self.selected_local_playlist_id.as_deref() == Some(pl_id.as_str()) {
                        self.selected_local_playlist_id = None;
                    }
                    self.status_error = false;
                    self.status_text = "Đã xoá playlist.".into();
                    return self.navigate_to(NavRoute::PlaylistsOverview);
                }
                Task::none()
            }
            AppMsg::OpenAddToPlaylist(item) => {
                self.add_to_playlist_target = Some(item);
                self.quick_playlist_name.clear();
                Task::none()
            }
            AppMsg::CloseAddToPlaylist => {
                self.add_to_playlist_target = None;
                self.quick_playlist_name.clear();
                Task::none()
            }
            AppMsg::QuickPlaylistNameChanged(v) => {
                self.quick_playlist_name = v;
                Task::none()
            }
            AppMsg::AddTargetToPlaylist(pl_id) => {
                let Some(target) = self.add_to_playlist_target.take() else {
                    return Task::none();
                };
                match self.library.add_item_to_playlist(&pl_id, &target) {
                    Ok(true) => {
                        self.save_lib();
                        self.status_error = false;
                        self.status_text = format!("Đã thêm '{}' vào playlist.", target.title());
                    }
                    Ok(false) => {
                        self.status_error = false;
                        self.status_text =
                            format!("'{}' đã có sẵn trong playlist.", target.title());
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err.to_string();
                    }
                }
                Task::none()
            }
            AppMsg::CreateAndAddTargetToPlaylist => {
                let Some(target) = self.add_to_playlist_target.clone() else {
                    return Task::none();
                };
                let now = Self::current_unix_secs().unwrap_or(1);
                match self.library.create_playlist(&self.quick_playlist_name, now) {
                    Ok(pl_id) => {
                        let _ = self.library.add_item_to_playlist(&pl_id, &target);
                        self.save_lib();
                        self.add_to_playlist_target = None;
                        self.quick_playlist_name.clear();
                        self.status_error = false;
                        self.status_text =
                            format!("Đã tạo playlist và thêm '{}'.", target.title());
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err.to_string();
                    }
                }
                Task::none()
            }
            AppMsg::RemoveItemFromLocalPlaylist(pl_id, track_id) => {
                if self.library.remove_item_from_playlist(&pl_id, &track_id) {
                    self.save_lib();
                    self.status_error = false;
                    self.status_text = "Đã gỡ bài hát khỏi playlist.".into();
                }
                Task::none()
            }
            AppMsg::SpotifyResolved(gen_id, sp, res) => {
                if gen_id != self.play_gen {
                    return Task::none();
                }
                self.download_abort = None;
                match res {
                    Ok((Some(track), _)) => {
                        return self.start_resolved_track(track, Some(sp));
                    }
                    Ok((None, candidates)) => {
                        self.loading_track = false;
                        self.is_playing = false;
                        if candidates.is_empty() {
                            self.status_error = true;
                            self.status_text =
                                format!("Không tìm thấy nguồn phát cho '{}'.", sp.title);
                        } else {
                            self.status_error = false;
                            self.status_text = format!(
                                "Chưa chắc chắn bản khớp cho '{}'. Hãy chọn 1 bản bên dưới:",
                                sp.title
                            );
                            self.candidate_picker = Some((sp, candidates));
                        }
                    }
                    Err(err) => {
                        self.loading_track = false;
                        self.is_playing = false;
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::OpenCandidatePicker(sp) => {
                if self.loading_candidates {
                    return Task::none();
                }
                self.loading_candidates = true;
                self.status_error = false;
                self.status_text = format!("Đang tìm các bản khác cho '{}'...", sp.title);
                let gen_id = self.play_gen;
                Task::perform(
                    async move {
                        let res = matcher::search_candidates_for_spotify_track(&sp)
                            .await
                            .map_err(|e| e.to_string());
                        (gen_id, sp, res)
                    },
                    |(g, s, r)| AppMsg::CandidatesLoaded(g, s, r),
                )
            }
            AppMsg::CandidatesLoaded(gen_id, sp, res) => {
                if gen_id != self.play_gen {
                    return Task::none();
                }
                self.loading_candidates = false;
                match res {
                    Ok(cands) => {
                        self.status_error = false;
                        self.status_text = format!("Chọn bản âm thanh cho '{}':", sp.title);
                        self.candidate_picker = Some((sp, cands));
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::PickCandidate(sp, chosen) => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                self.candidate_picker = None;
                if let Some(cache_path) = &self.match_cache_path {
                    let _ = matcher::override_match_cache(cache_path, &sp.id, &chosen);
                }
                self.now_playing_item = Some(PlayableItem::Spotify(sp.clone()));
                self.start_resolved_track(chosen, Some(sp))
            }
            AppMsg::CloseCandidatePicker => {
                self.candidate_picker = None;
                Task::none()
            }
            AppMsg::AudioReady(gen_id, track, spotify_meta, res) => {
                if gen_id != self.play_gen {
                    return Task::none();
                }
                self.download_abort = None;
                self.loading_track = false;
                match res {
                    Ok(path) => {
                        self.status_error = false;
                        self.status_text.clear();
                        self.is_playing = true;
                        let dur = spotify_meta
                            .as_ref()
                            .map(|s| s.duration_secs)
                            .filter(|&d| d > 0)
                            .unwrap_or(track.duration_secs);
                        self.audio.send(AudioCmd::LoadAndPlay {
                            gen_id,
                            path,
                            duration_secs: dur,
                        });
                        return self.schedule_next_prefetch();
                    }
                    Err(err) => {
                        self.is_playing = false;
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::AudioEvent(ev) => self.handle_audio_event(ev),
            AppMsg::PrefetchDone(gen_id) => {
                if gen_id == self.play_gen {
                    self.prefetch_abort = None;
                }
                Task::none()
            }
            AppMsg::TogglePause => {
                if !self.require_login_for_playback() {
                    return Task::none();
                }
                if !self.loading_track && self.now_playing_item.is_some() {
                    // Optimistic update so button icon reacts instantly without waiting for worker.
                    self.is_playing = !self.is_playing;
                    self.audio.send(AudioCmd::TogglePause);
                }
                Task::none()
            }
            AppMsg::NextTrack => self.advance_queue(true),
            AppMsg::PrevTrack => self.step_back_queue(),
            AppMsg::SeekPreview(secs) => {
                if !self.loading_track {
                    self.seek_preview = Some(secs.max(0.0));
                }
                Task::none()
            }
            AppMsg::SeekCommit => {
                if self.loading_track {
                    self.seek_preview = None;
                    return Task::none();
                }
                if let Some(secs) = self.seek_preview.take() {
                    let target = secs.max(0.0).round() as u64;
                    self.position_secs = target;
                    self.audio.send(AudioCmd::Seek(Duration::from_secs(target)));
                }
                Task::none()
            }
            AppMsg::VolumeChanged(v) => {
                self.volume = clamp_volume(v);
                if self.volume > 0.001 {
                    self.last_nonzero_volume = self.volume;
                }
                self.audio.send(AudioCmd::SetVolume(self.volume));
                Task::none()
            }
            AppMsg::ToggleLikeLocal(track) => {
                let liked = self.library.toggle_like(&track);
                self.save_lib();
                self.status_error = false;
                self.status_text = if liked {
                    format!("Đã thích (máy): {}", track.title)
                } else {
                    format!("Đã bỏ thích (máy): {}", track.title)
                };
                Task::none()
            }
            AppMsg::ToggleLikeSpotify(sp) => {
                if !self.is_logged_in() {
                    self.show_login_panel = true;
                    return Task::none();
                }
                let was_liked = self.spotify_liked_ids.contains(&sp.id);
                let target_liked = !was_liked;

                if target_liked {
                    self.spotify_liked_ids.insert(sp.id.clone());
                    if !self.spotify_liked.iter().any(|t| t.id == sp.id) {
                        self.spotify_liked.insert(0, sp.clone());
                    }
                } else {
                    self.spotify_liked_ids.remove(&sp.id);
                    self.spotify_liked.retain(|t| t.id != sp.id);
                }

                let epoch = self.account_epoch;
                let client = self.spotify.clone();
                let sp_clone = sp.clone();
                Task::perform(
                    async move {
                        let uris = vec![sp_clone.uri.clone()];
                        if target_liked {
                            client.save_tracks_to_library(&uris).await
                        } else {
                            client.remove_tracks_from_library(&uris).await
                        }
                    },
                    move |res| {
                        AppMsg::SpotifyLikeSyncDone(
                            epoch,
                            sp,
                            target_liked,
                            res.map_err(|e| e.to_string()),
                        )
                    },
                )
            }
            AppMsg::SpotifyLikeSyncDone(epoch, sp, target_liked, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => {
                        self.status_error = false;
                        self.status_text = if target_liked {
                            format!("Đã lưu vào Spotify: {}", sp.title)
                        } else {
                            format!("Đã xoá khỏi Spotify: {}", sp.title)
                        };
                    }
                    Err(err) => {
                        if target_liked {
                            self.spotify_liked_ids.remove(&sp.id);
                            self.spotify_liked.retain(|t| t.id != sp.id);
                        } else {
                            self.spotify_liked_ids.insert(sp.id.clone());
                            if !self.spotify_liked.iter().any(|t| t.id == sp.id) {
                                self.spotify_liked.insert(0, sp);
                            }
                        }
                        self.handle_auth_error_if_needed(&err);
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::ClickLoginButton => {
                self.show_login_panel = true;
                self.start_webview_login()
            }
            AppMsg::CloseLoginPanel => {
                if !matches!(self.auth_status, AuthStatus::LoggingIn) {
                    self.show_login_panel = false;
                }
                Task::none()
            }
            AppMsg::StartWebViewLogin => self.start_webview_login(),
            AppMsg::CancelLogin => {
                self.login_abort = None;
                self.restoring_session = false;
                self.bump_epoch();
                self.auth_status = AuthStatus::Guest;
                self.status_error = false;
                self.status_text = "Đã huỷ đăng nhập Spotify.".into();
                Task::none()
            }
            AppMsg::LoginDone(epoch, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                self.login_abort = None;
                self.restoring_session = false;
                match res {
                    Ok(profile) => {
                        self.spotify_config.authorized_at_unix = Self::current_unix_secs();
                        if profile.refreshed_from_api {
                            self.spotify_config.cached_display_name =
                                Some(profile.display_name.clone());
                        }
                        self.save_cfg();
                        self.auth_status = AuthStatus::LoggedIn {
                            display_name: profile.display_name.clone(),
                        };
                        self.show_login_panel = false;
                        self.liked_source = LikedSource::Spotify;
                        if let Some(warn) = profile.warning {
                            self.status_error = true;
                            self.status_text = format!(
                                "Đã đăng nhập Spotify nhưng tạm chưa tải được hồ sơ: {warn}"
                            );
                            return Task::none();
                        }
                        self.status_error = false;
                        self.status_text = format!(
                            "Đã đăng nhập Spotify ({})! Bạn đã có thể nghe nhạc.",
                            profile.display_name
                        );
                        return self.fetch_spotify_initial_data();
                    }
                    Err(err) => {
                        self.auth_status = AuthStatus::Guest;
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::SessionRestored(epoch, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                self.restoring_session = false;
                match res {
                    Ok(Some(profile)) => {
                        if profile.refreshed_from_api {
                            self.spotify_config.cached_display_name =
                                Some(profile.display_name.clone());
                            self.save_cfg();
                        }
                        self.auth_status = AuthStatus::LoggedIn {
                            display_name: profile.display_name.clone(),
                        };
                        self.liked_source = LikedSource::Spotify;
                        if let Some(warn) = profile.warning {
                            self.status_error = true;
                            self.status_text = format!(
                                "Đã khôi phục phiên Spotify nhưng tạm chưa tải được hồ sơ: {warn}"
                            );
                            return Task::none();
                        }
                        self.status_error = false;
                        self.status_text =
                            format!("Đã kết nối Spotify ({}).", profile.display_name);
                        return self.fetch_spotify_initial_data();
                    }
                    Ok(None) => {}
                    Err(err) => {
                        self.auth_status = AuthStatus::NeedsReauth;
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::LogoutSpotify => {
                self.login_abort = None;
                self.search_abort = None;
                self.searching = false;
                self.restoring_session = false;
                let epoch = self.bump_epoch();
                self.search_seq = self.search_seq.wrapping_add(1);
                self.spotify.clear_cooldown();
                self.stop_playback();
                self.spotify_queue.clear();
                self.spotify_queue_idx = None;
                self.shuffle_order.clear();
                self.auth_status = AuthStatus::Guest;
                self.liked_source = LikedSource::Local;
                self.search_results.clear();
                self.spotify_search_results.clear();
                self.spotify_liked.clear();
                self.spotify_liked_ids.clear();
                self.spotify_liked_next = None;
                self.spotify_playlists.clear();
                self.spotify_playlists_next = None;
                self.selected_playlist = None;
                self.playlist_tracks.clear();
                self.playlist_tracks_next = None;
                self.candidate_picker = None;
                self.nav.clear_spotify_routes();
                if self.tab == ActiveTab::Playlists {
                    self.tab = ActiveTab::Home;
                }
                self.spotify_config.authorized_at_unix = None;
                self.spotify_config.cached_display_name = None;
                self.save_cfg();
                self.status_error = false;
                self.status_text = "Đang đăng xuất và xoá token Spotify...".into();
                let tm = self.tokens.clone();
                Task::perform(
                    async move { auth::logout_and_wipe(&tm).await.map_err(|e| e.to_string()) },
                    move |res| AppMsg::LogoutDone(epoch, res),
                )
            }
            AppMsg::LogoutDone(epoch, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => {
                        self.status_error = false;
                        self.status_text =
                            "Đã đăng xuất Spotify. Hãy đăng nhập lại để tiếp tục nghe nhạc.".into();
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::LoadMoreSpotifyLiked => {
                if self.loading_spotify_liked || !self.is_logged_in() {
                    return Task::none();
                }
                let Some(next) = self.spotify_liked_next.clone() else {
                    return Task::none();
                };
                self.loading_spotify_liked = true;
                let epoch = self.account_epoch;
                let sp = self.spotify.clone();
                Task::perform(
                    async move {
                        sp.get_saved_tracks_page(Some(&next), 30)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |res| AppMsg::SpotifyLikedLoaded(epoch, false, res),
                )
            }
            AppMsg::SpotifyLikedLoaded(epoch, reset, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                self.loading_spotify_liked = false;
                match res {
                    Ok(page) => {
                        if reset {
                            self.spotify_liked.clear();
                            self.spotify_liked_ids.clear();
                        }
                        for t in page.items {
                            if self.spotify_liked_ids.insert(t.id.clone()) {
                                self.spotify_liked.push(t);
                            }
                        }
                        self.spotify_liked_next = page.next;
                        if reset {
                            return self.fetch_my_playlists_initial();
                        }
                    }
                    Err(err) => {
                        self.handle_auth_error_if_needed(&err);
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::LoadMorePlaylists => {
                if self.loading_playlists || !self.is_logged_in() {
                    return Task::none();
                }
                let Some(next) = self.spotify_playlists_next.clone() else {
                    return Task::none();
                };
                self.loading_playlists = true;
                let epoch = self.account_epoch;
                let sp = self.spotify.clone();
                Task::perform(
                    async move {
                        sp.get_my_playlists_page(Some(&next), 30)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |res| AppMsg::SpotifyPlaylistsLoaded(epoch, false, res),
                )
            }
            AppMsg::SpotifyPlaylistsLoaded(epoch, reset, res) => {
                if epoch != self.account_epoch {
                    return Task::none();
                }
                self.loading_playlists = false;
                match res {
                    Ok(page) => {
                        if reset {
                            self.spotify_playlists.clear();
                        }
                        self.spotify_playlists.extend(page.items);
                        self.spotify_playlists_next = page.next;
                    }
                    Err(err) => {
                        self.handle_auth_error_if_needed(&err);
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::OpenPlaylist(pl) => {
                if !self.is_logged_in() {
                    self.show_login_panel = true;
                    return Task::none();
                }
                let pl_id = pl.id.clone();
                self.nav.navigate(NavRoute::SpotifyPlaylist(pl_id));
                self.list_filter.clear();
                self.load_spotify_playlist(pl)
            }
            AppMsg::BackToPlaylists => self.navigate_to(NavRoute::PlaylistsOverview),
            AppMsg::LoadMorePlaylistItems => {
                if self.loading_playlist_tracks || !self.is_logged_in() {
                    return Task::none();
                }
                let Some(pl) = &self.selected_playlist else {
                    return Task::none();
                };
                let Some(next) = self.playlist_tracks_next.clone() else {
                    return Task::none();
                };
                let pl_id = pl.id.clone();
                let pid_msg = pl_id.clone();
                self.loading_playlist_tracks = true;
                let epoch = self.account_epoch;
                let sp = self.spotify.clone();
                Task::perform(
                    async move {
                        sp.get_playlist_items_page(&pl_id, Some(&next), 30)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |res| AppMsg::PlaylistItemsLoaded(epoch, pid_msg, false, res),
                )
            }
            AppMsg::PlaylistItemsLoaded(epoch, pl_id, reset, res) => {
                if epoch != self.account_epoch
                    || self.selected_playlist.as_ref().map(|p| p.id.as_str())
                        != Some(pl_id.as_str())
                {
                    return Task::none();
                }
                self.loading_playlist_tracks = false;
                match res {
                    Ok(page) => {
                        if reset {
                            self.playlist_tracks.clear();
                        }
                        self.playlist_tracks.extend(page.items);
                        self.playlist_tracks_next = page.next;
                    }
                    Err(err) => {
                        self.handle_auth_error_if_needed(&err);
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::OpenExternalUrl(url) => {
                if url.starts_with("https://open.spotify.com/") {
                    let _ = open::that_detached(url);
                }
                Task::none()
            }
            AppMsg::DownloadYtDlp => {
                if self.downloading_ytdlp || self.installing_setup {
                    return Task::none();
                }
                self.downloading_ytdlp = true;
                self.status_error = false;
                self.status_text = "Đang tải yt-dlp.exe chính thức qua HTTPS...".into();
                Task::perform(
                    async { provider::download_ytdlp().await.map_err(|e| e.to_string()) },
                    AppMsg::YtDlpDone,
                )
            }
            AppMsg::YtDlpDone(res) => {
                self.downloading_ytdlp = false;
                match res {
                    Ok(_) => {
                        self.ytdlp_ready = true;
                        self.status_error = false;
                        self.status_text =
                            "Đã cài xong yt-dlp! Hãy đăng nhập Spotify để bắt đầu nghe nhạc."
                                .into();
                    }
                    Err(err) => {
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::RunSetup => {
                if self.installing_setup || self.downloading_ytdlp {
                    return Task::none();
                }
                self.installing_setup = true;
                self.status_error = false;
                self.status_text =
                    "Đang cài đặt môi trường (yt-dlp, ffmpeg, Deno) & tạo shortcut Desktop..."
                        .into();
                Task::perform(setup::run_one_click_setup(), AppMsg::SetupDone)
            }
            AppMsg::SetupDone(report) => {
                self.installing_setup = false;
                if report.ytdlp_ok {
                    self.ytdlp_ready = true;
                }
                self.status_error = !report.is_core_ok();
                self.status_text = report.summary_text();
                Task::none()
            }
            AppMsg::WindowCloseRequested(id) => {
                self.window_id = Some(id);
                if self.tray.is_some() {
                    window::set_mode(id, window::Mode::Hidden)
                } else {
                    self.login_abort = None;
                    self.search_abort = None;
                    self.download_abort = None;
                    self.prefetch_abort = None;
                    self.audio.shutdown();
                    iced::exit()
                }
            }
            AppMsg::RestoreWindow(Some(id)) => {
                self.window_id = Some(id);
                Task::batch([
                    window::set_mode(id, window::Mode::Windowed),
                    window::gain_focus(id),
                ])
            }
            AppMsg::RestoreWindow(None) => Task::none(),
            AppMsg::Tick => {
                let mut tasks: Vec<Task<AppMsg>> = Vec::new();

                if let Some(tray) = &self.tray {
                    for action in tray.poll_actions() {
                        match action {
                            TrayAction::ShowWindow => {
                                if let Some(id) = self.window_id {
                                    tasks.push(window::set_mode(id, window::Mode::Windowed));
                                    tasks.push(window::gain_focus(id));
                                } else {
                                    tasks.push(window::oldest().map(AppMsg::RestoreWindow));
                                }
                            }
                            TrayAction::TogglePause => {
                                if self.is_logged_in()
                                    && !self.loading_track
                                    && self.now_playing_item.is_some()
                                {
                                    self.is_playing = !self.is_playing;
                                    self.audio.send(AudioCmd::TogglePause);
                                }
                            }
                            TrayAction::NextTrack => {
                                if self.is_logged_in() {
                                    tasks.push(self.advance_queue(true));
                                }
                            }
                            TrayAction::Quit => {
                                self.login_abort = None;
                                self.search_abort = None;
                                self.download_abort = None;
                                self.prefetch_abort = None;
                                self.audio.shutdown();
                                self.tray = None;
                                return iced::exit();
                            }
                        }
                    }
                }

                Task::batch(tasks)
            }
        }
    }

    fn handle_audio_event(&mut self, ev: AudioEvent) -> Task<AppMsg> {
        if ev.gen_id() != self.play_gen {
            return Task::none();
        }
        match ev {
            AudioEvent::StateChanged {
                is_playing,
                position_secs,
                duration_secs,
                ..
            } => {
                self.is_playing = is_playing;
                self.position_secs = position_secs;
                if duration_secs > 0 {
                    self.duration_secs = duration_secs;
                }
                Task::none()
            }
            AudioEvent::TrackEnded { .. } => {
                self.is_playing = false;
                if self.is_logged_in() {
                    self.advance_queue(false)
                } else {
                    Task::none()
                }
            }
            AudioEvent::Error { message, .. } => {
                self.is_playing = false;
                self.status_error = true;
                self.status_text = message;
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, AppMsg> {
        ui::view(self)
    }
}

fn audio_event_stream(
    src: &AudioEventSource,
) -> iced::futures::stream::BoxStream<'static, AppMsg> {
    let rx_slot = src.rx.clone();
    Box::pin(iced::stream::channel(64, async move |mut output| {
        use iced::futures::SinkExt;
        let rx = rx_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut rx) = rx {
            while let Some(ev) = rx.recv().await {
                let _ = output.send(AppMsg::AudioEvent(ev)).await;
            }
        } else {
            std::future::pending::<()>().await;
        }
    }))
}
