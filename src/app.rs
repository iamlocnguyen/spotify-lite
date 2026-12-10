//! Minimalist, fast (~25 MB RAM) `iced 0.14` UI focused on searching and
//! playing any song or artist immediately with 0% ads.

use std::path::PathBuf;
use std::time::Duration;

use iced::widget::{
    Column, Space, button, column, container, row, rule, scrollable, slider, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Size, Subscription, Task, Theme, time, window};

use crate::audio::{AudioCmd, AudioEvent, AudioHandle};
use crate::domain::{ActiveTab, QueueState, Track, clamp_volume, format_duration};
use crate::library::{self, UserLibrary};
use crate::provider;
use crate::setup::{self, SetupReport};
use crate::tray::{TrayAction, TrayHandle};

const BG_DARK: Color = Color::from_rgb(0.067, 0.071, 0.082);
const SURFACE: Color = Color::from_rgb(0.102, 0.110, 0.129);
const SURFACE_HOVER: Color = Color::from_rgb(0.157, 0.169, 0.196);
const GREEN: Color = Color::from_rgb(0.114, 0.725, 0.329);
const TEXT_WHITE: Color = Color::from_rgb(0.95, 0.96, 0.97);
const TEXT_MUTED: Color = Color::from_rgb(0.64, 0.67, 0.72);
const ERR_RED: Color = Color::from_rgb(0.94, 0.27, 0.27);

/// Messages driving the minimalist `Spotify Lite` player.
#[derive(Debug, Clone)]
pub enum AppMsg {
    QueryChanged(String),
    SubmitSearch,
    SearchDone(Result<Vec<Track>, String>),
    SwitchTab(ActiveTab),
    PlayList(Vec<Track>, usize),
    AudioReady(u64, Track, Result<PathBuf, String>),
    TogglePause,
    NextTrack,
    PrevTrack,
    SeekTo(f32),
    VolumeChanged(f32),
    ToggleLike(Track),
    DownloadYtDlp,
    YtDlpDone(Result<PathBuf, String>),
    RunSetup,
    SetupDone(SetupReport),
    WindowCloseRequested(window::Id),
    RestoreWindow(Option<window::Id>),
    Tick,
}

/// Application state for `Spotify Lite`.
pub struct PlayerApp {
    query: String,
    searching: bool,
    search_results: Vec<Track>,
    tab: ActiveTab,
    library: UserLibrary,
    library_path: Option<PathBuf>,
    queue: QueueState,
    is_playing: bool,
    loading_track: bool,
    position_secs: u64,
    duration_secs: u64,
    volume: f32,
    ytdlp_ready: bool,
    downloading_ytdlp: bool,
    installing_setup: bool,
    status_text: String,
    status_error: bool,
    play_gen: u64,
    download_abort: Option<iced::task::Handle>,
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
            size: Size::new(820.0, 620.0),
            min_size: Some(Size::new(640.0, 460.0)),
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
        let ytdlp_ready = provider::resolve_ytdlp_binary().is_some();

        let status_text = if ytdlp_ready {
            "Gõ tên bài hát hoặc ca sĩ rồi nhấn Enter để nghe ngay (0% quảng cáo).".into()
        } else {
            "Bấm 'Tải yt-dlp' 1 lần để bắt đầu tìm & nghe nhạc miễn phí.".into()
        };

        let tray = match TrayHandle::new() {
            Ok(t) => Some(t),
            Err(err) => {
                tracing::warn!("System tray unavailable, falling back to normal close: {err}");
                None
            }
        };

        (
            Self {
                query: String::new(),
                searching: false,
                search_results: Vec::new(),
                tab: ActiveTab::Search,
                library,
                library_path,
                queue: QueueState::default(),
                is_playing: false,
                loading_track: false,
                position_secs: 0,
                duration_secs: 0,
                volume: 0.8,
                ytdlp_ready,
                downloading_ytdlp: false,
                installing_setup: false,
                status_text,
                status_error: false,
                play_gen: 0,
                download_abort: None,
                audio: AudioHandle::spawn(),
                tray,
                window_id: None,
            },
            Task::none(),
        )
    }

    fn subscription(&self) -> Subscription<AppMsg> {
        Subscription::batch([
            time::every(Duration::from_millis(150)).map(|_| AppMsg::Tick),
            window::close_requests().map(AppMsg::WindowCloseRequested),
        ])
    }

    fn save_lib(&self) {
        if let Some(p) = &self.library_path {
            let _ = library::save_library(p, &self.library);
        }
    }

    /// Starts loading and playing `track`, stopping any active audio immediately
    /// and aborting any superseded in-flight download task.
    fn start_track(&mut self, track: Track) -> Task<AppMsg> {
        self.play_gen = self.play_gen.wrapping_add(1);
        let gen_id = self.play_gen;
        // Stop old audio immediately so it cannot keep playing or emit stale state while loading.
        self.audio.send(AudioCmd::Stop { gen_id });
        // Drop previous abort-on-drop handle to cancel any abandoned yt-dlp download.
        self.download_abort = None;
        self.loading_track = true;
        self.is_playing = false;
        self.position_secs = 0;
        self.duration_secs = track.duration_secs;
        self.status_error = false;
        self.status_text = format!("Đang tải: {} — {}...", track.title, track.artist);
        self.library.record_recent(&track);
        self.save_lib();

        let (task, handle) = Task::perform(
            async move {
                let res = provider::ensure_track_audio_cached(&track)
                    .await
                    .map_err(|e| e.to_string());
                (gen_id, track, res)
            },
            |(g, t, r)| AppMsg::AudioReady(g, t, r),
        )
        .abortable();
        self.download_abort = Some(handle.abort_on_drop());
        task
    }

    fn update(&mut self, msg: AppMsg) -> Task<AppMsg> {
        match msg {
            AppMsg::QueryChanged(q) => {
                self.query = q;
                Task::none()
            }
            AppMsg::SubmitSearch => {
                if self.searching {
                    return Task::none();
                }
                let q = self.query.trim().to_owned();
                if q.is_empty() {
                    self.status_error = true;
                    self.status_text = "Hãy nhập tên bài hát hoặc ca sĩ.".into();
                    return Task::none();
                }
                self.tab = ActiveTab::Search;
                self.searching = true;
                self.status_error = false;
                self.status_text = format!("Đang tìm '{q}'...");
                Task::perform(
                    async move {
                        provider::search_tracks(&q, 15)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    AppMsg::SearchDone,
                )
            }
            AppMsg::SearchDone(res) => {
                self.searching = false;
                match res {
                    Ok(tracks) => {
                        self.status_error = false;
                        self.status_text = format!("Tìm thấy {} bài hát. Bấm vào bài để phát.", tracks.len());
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
                self.tab = tab;
                Task::none()
            }
            AppMsg::PlayList(tracks, idx) => {
                if let Some(track) = self.queue.set_queue(tracks, idx) {
                    self.start_track(track)
                } else {
                    Task::none()
                }
            }
            AppMsg::AudioReady(gen_id, track, res) => {
                if gen_id != self.play_gen {
                    return Task::none();
                }
                // Only clear the abort handle for the active generation so we never cancel a newer download.
                self.download_abort = None;
                self.loading_track = false;
                match res {
                    Ok(path) => {
                        self.status_error = false;
                        self.status_text = format!("Đang phát: {} — {}", track.title, track.artist);
                        self.audio.send(AudioCmd::LoadAndPlay {
                            gen_id,
                            path,
                            duration_secs: track.duration_secs,
                        });
                    }
                    Err(err) => {
                        self.is_playing = false;
                        self.status_error = true;
                        self.status_text = err;
                    }
                }
                Task::none()
            }
            AppMsg::TogglePause => {
                if !self.loading_track {
                    self.audio.send(AudioCmd::TogglePause);
                }
                Task::none()
            }
            AppMsg::NextTrack => {
                if let Some(next) = self.queue.next_track() {
                    self.start_track(next)
                } else {
                    Task::none()
                }
            }
            AppMsg::PrevTrack => {
                if self.position_secs > 3 {
                    self.position_secs = 0;
                    self.audio.send(AudioCmd::Seek(Duration::ZERO));
                    Task::none()
                } else if let Some(prev) = self.queue.prev_track() {
                    self.start_track(prev)
                } else {
                    Task::none()
                }
            }
            AppMsg::SeekTo(secs) => {
                if self.loading_track {
                    return Task::none();
                }
                let target = secs.max(0.0).round() as u64;
                self.position_secs = target;
                self.audio.send(AudioCmd::Seek(Duration::from_secs(target)));
                Task::none()
            }
            AppMsg::VolumeChanged(v) => {
                self.volume = clamp_volume(v);
                self.audio.send(AudioCmd::SetVolume(self.volume));
                Task::none()
            }
            AppMsg::ToggleLike(track) => {
                let liked = self.library.toggle_like(&track);
                self.save_lib();
                self.status_error = false;
                self.status_text = if liked {
                    format!("Đã thích: {}", track.title)
                } else {
                    format!("Đã bỏ thích: {}", track.title)
                };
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
                        self.status_text = "Đã cài xong yt-dlp! Giờ gõ tên bài/ca sĩ để nghe ngay.".into();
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
                    // Hide window to System Tray so music keeps playing in the background.
                    window::set_mode(id, window::Mode::Hidden)
                } else {
                    self.download_abort = None;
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
                                if !self.loading_track {
                                    self.audio.send(AudioCmd::TogglePause);
                                }
                            }
                            TrayAction::NextTrack => {
                                if let Some(next) = self.queue.next_track() {
                                    tasks.push(self.start_track(next));
                                }
                            }
                            TrayAction::Quit => {
                                self.download_abort = None;
                                self.audio.shutdown();
                                self.tray = None;
                                return iced::exit();
                            }
                        }
                    }
                }

                let mut advance = false;
                for ev in self.audio.drain_events() {
                    // Ignore any queued events belonging to an older track generation.
                    if ev.gen_id() != self.play_gen {
                        continue;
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
                        }
                        AudioEvent::TrackEnded { .. } => {
                            self.is_playing = false;
                            advance = true;
                        }
                        AudioEvent::Error { message, .. } => {
                            self.is_playing = false;
                            self.status_error = true;
                            self.status_text = message;
                        }
                    }
                }
                if advance && let Some(next) = self.queue.next_track() {
                    tasks.push(self.start_track(next));
                }
                Task::batch(tasks)
            }
        }
    }

    fn view(&self) -> Element<'_, AppMsg> {
        // 1. Top Search & Tab Bar
        let search_input = text_input("Tìm bài hát hoặc ca sĩ (vd: Sơn Tùng M-TP, Đen Vâu)...", &self.query)
            .on_input(AppMsg::QueryChanged)
            .on_submit(AppMsg::SubmitSearch)
            .padding([10, 14])
            .size(14)
            .width(Length::Fill);

        let mut search_btn = button(text(if self.searching { "Đang tìm..." } else { "Tìm" }).size(13))
            .padding([10, 18])
            .style(green_btn);
        if !self.searching {
            search_btn = search_btn.on_press(AppMsg::SubmitSearch);
        }

        let engine_elem: Element<'_, AppMsg> = if self.ytdlp_ready {
            text("● Sẵn sàng").size(12).color(GREEN).into()
        } else {
            let mut dl = button(
                text(if self.downloading_ytdlp { "Đang tải..." } else { "Tải yt-dlp" }).size(12),
            )
            .padding([8, 12])
            .style(green_btn);
            if !self.downloading_ytdlp && !self.installing_setup {
                dl = dl.on_press(AppMsg::DownloadYtDlp);
            }
            dl.into()
        };

        let mut setup_btn = button(
            text(if self.installing_setup { "Đang cài..." } else { "Cài đặt" }).size(12),
        )
        .padding([8, 12])
        .style(surface_btn);
        if !self.installing_setup && !self.downloading_ytdlp {
            setup_btn = setup_btn.on_press(AppMsg::RunSetup);
        }

        let top_bar = row![search_input, search_btn, setup_btn, engine_elem]
            .spacing(10)
            .align_y(Alignment::Center);

        let tabs = row![
            tab_btn(
                format!("Kết quả ({})", self.search_results.len()),
                self.tab == ActiveTab::Search,
                AppMsg::SwitchTab(ActiveTab::Search),
            ),
            tab_btn(
                format!("Đã thích ({})", self.library.liked.len()),
                self.tab == ActiveTab::Liked,
                AppMsg::SwitchTab(ActiveTab::Liked),
            ),
            tab_btn(
                format!("Gần đây ({})", self.library.recent.len()),
                self.tab == ActiveTab::Recent,
                AppMsg::SwitchTab(ActiveTab::Recent),
            ),
            Space::new().width(Length::Fill),
            text(&self.status_text)
                .size(12)
                .color(if self.status_error { ERR_RED } else { TEXT_MUTED }),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        // 2. Track list
        let tracks: &[Track] = match self.tab {
            ActiveTab::Search => &self.search_results,
            ActiveTab::Liked => &self.library.liked,
            ActiveTab::Recent => &self.library.recent,
        };

        let current_id = self.queue.current().map(|t| t.id.as_str());
        let mut list_col = Column::new().spacing(4).padding([4, 2]);
        if tracks.is_empty() {
            list_col = list_col.push(
                container(
                    text("Chưa có bài hát nào. Nhập tên bài hoặc ca sĩ ở ô trên rồi nhấn Enter.")
                        .size(13)
                        .color(TEXT_MUTED),
                )
                .padding(20),
            );
        } else {
            for (idx, track) in tracks.iter().enumerate() {
                let is_cur = current_id == Some(track.id.as_str());
                let liked = self.library.is_liked(&track.id);

                let row_btn = button(
                    row![
                        text(if is_cur { "▶".to_owned() } else { format!("{}", idx + 1) })
                            .size(13)
                            .color(if is_cur { GREEN } else { TEXT_MUTED })
                            .width(28),
                        column![
                            text(&track.title).size(13).color(if is_cur { GREEN } else { TEXT_WHITE }),
                            text(&track.artist).size(11).color(TEXT_MUTED),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        text(format_duration(track.duration_secs))
                            .size(12)
                            .color(TEXT_MUTED)
                            .width(50),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(row_btn_style(is_cur))
                .on_press(AppMsg::PlayList(tracks.to_vec(), idx));

                let like_btn = button(text(if liked { "♥" } else { "♡" }).size(15))
                    .padding([8, 10])
                    .style(ghost_btn(if liked { GREEN } else { TEXT_MUTED }))
                    .on_press(AppMsg::ToggleLike(track.clone()));

                list_col = list_col.push(row![row_btn, like_btn].spacing(4).align_y(Alignment::Center));
            }
        }

        let main_list = container(scrollable(list_col).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(6)
            .style(panel_box);

        // 3. Bottom Player Bar
        let now_playing = match self.queue.current() {
            Some(t) => column![
                text(&t.title).size(13).color(TEXT_WHITE),
                text(if self.loading_track { "Đang tải âm thanh..." } else { t.artist.as_str() })
                    .size(11)
                    .color(TEXT_MUTED),
            ]
            .spacing(2)
            .width(Length::FillPortion(3)),
            None => column![
                text("Chưa phát bài nào").size(13).color(TEXT_MUTED),
                text("Spotify Lite • Native Rust").size(11).color(TEXT_MUTED),
            ]
            .spacing(2)
            .width(Length::FillPortion(3)),
        };

        let has_track = self.queue.current().is_some();
        let mut prev = button(text("⏮").size(15)).padding([6, 10]).style(ghost_btn(TEXT_MUTED));
        let mut play = button(text(if self.is_playing { "❚❚" } else { "▶" }).size(14))
            .padding([8, 14])
            .style(green_btn);
        let mut next = button(text("⏭").size(15)).padding([6, 10]).style(ghost_btn(TEXT_MUTED));
        if has_track {
            prev = prev.on_press(AppMsg::PrevTrack);
            play = play.on_press(AppMsg::TogglePause);
            next = next.on_press(AppMsg::NextTrack);
        }

        let max_s = self.duration_secs.max(1) as f32;
        let cur_s = self.position_secs.min(self.duration_secs.max(1)) as f32;
        let center = column![
            row![prev, play, next].spacing(10).align_y(Alignment::Center),
            row![
                text(format_duration(self.position_secs)).size(11).color(TEXT_MUTED).width(36),
                slider(0.0..=max_s, cur_s, AppMsg::SeekTo).width(Length::Fill),
                text(format_duration(self.duration_secs)).size(11).color(TEXT_MUTED).width(36),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .align_x(Alignment::Center)
        .width(Length::FillPortion(5));

        let vol_pct = (self.volume * 100.0).round() as u32;
        let right = row![
            Space::new().width(Length::Fill),
            text(format!("{vol_pct}%")).size(11).color(TEXT_MUTED),
            slider(0.0..=1.0, self.volume, AppMsg::VolumeChanged)
                .step(0.02_f32)
                .width(95),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(2));

        let player_bar = container(
            row![now_playing, center, right]
                .spacing(12)
                .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(panel_box);

        container(
            column![top_bar, tabs, rule::horizontal(1), main_list, player_bar]
                .spacing(10)
                .padding(14)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(BG_DARK)),
            text_color: Some(TEXT_WHITE),
            ..Default::default()
        })
        .into()
    }
}

fn panel_box(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(SURFACE)),
        border: Border {
            color: Color::from_rgb(0.18, 0.19, 0.22),
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

fn green_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb(0.14, 0.82, 0.38),
        button::Status::Disabled => SURFACE_HOVER,
        _ => GREEN,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::BLACK,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn tab_btn(label: String, active: bool, msg: AppMsg) -> Element<'static, AppMsg> {
    button(text(label).size(12))
        .padding([6, 12])
        .style(move |_theme, status| {
            let bg = if active {
                SURFACE_HOVER
            } else if matches!(status, button::Status::Hovered) {
                SURFACE
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: if active { GREEN } else { TEXT_MUTED },
                border: Border {
                    radius: 6.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}

fn row_btn_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered => SURFACE_HOVER,
            _ if active => Color::from_rgb(0.11, 0.16, 0.13),
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { GREEN } else { TEXT_WHITE },
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn surface_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => SURFACE_HOVER,
        button::Status::Disabled => BG_DARK,
        _ => SURFACE,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            TEXT_MUTED
        } else {
            TEXT_WHITE
        },
        border: Border {
            color: Color::from_rgb(0.22, 0.24, 0.28),
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

fn ghost_btn(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: if matches!(status, button::Status::Hovered) {
            TEXT_WHITE
        } else {
            color
        },
        ..Default::default()
    }
}
