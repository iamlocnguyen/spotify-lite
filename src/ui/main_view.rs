//! Spotify Web main content panel: Home filter chips + Quick Access Grid + Card Shelves,
//! Hero gradient + Action Bar (`Play All`, `Shuffle`, in-list filter), Local & Spotify Playlists,
//! Auth Gate banner, and isolated modal overlays (Login, Candidate Picker, Create/Add Playlist).

use iced::widget::{
    Column, Space, button, column, container, mouse_area, row, scrollable, text, text_input,
};
use iced::{Alignment, Color, Element, Length, Size};

use crate::app::{AppMsg, HomeFilter, LikedSource, PlayerApp};
use crate::auth::AuthStatus;
use crate::domain::{ActiveTab, PlayableItem, Track};
use crate::matcher::MatchedCandidate;
use crate::spotify::SpotifyTrack;
use crate::ui::theme;
use crate::ui::track_table::{
    badge_color_for, push_virtual_local_rows, push_virtual_playable_rows,
    push_virtual_spotify_rows, wrap_main_scroll,
};

/// Renders the central Spotify Web panel (`#121212`).
pub fn view<'a>(app: &'a PlayerApp, size: Size) -> Element<'a, AppMsg> {
    let mut panel_col = Column::new().spacing(6).height(Length::Fill);

    if !app.status_text.is_empty() {
        panel_col = panel_col.push(
            container(
                text(&app.status_text)
                    .size(11)
                    .color(if app.status_error {
                        theme::ERR_RED
                    } else {
                        theme::MUTED
                    })
                    .wrapping(text::Wrapping::None),
            )
            .padding(iced::Padding {
                top: 8.0,
                right: 14.0,
                bottom: 0.0,
                left: 14.0,
            })
            .width(Length::Fill)
            .clip(true),
        );
    }

    if !app.is_logged_in() {
        panel_col = panel_col.push(view_auth_gate_banner(app));
    }

    let banner_h = if size.height < 520.0 { 92.0 } else { 132.0 };
    panel_col = panel_col.push(view_active_destination(app, size, banner_h));

    container(panel_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(theme::panel_style(theme::PANEL))
        .into()
}

/// Renders isolated modal overlays (Login, Candidate Picker, Create Playlist, Add-to-Playlist)
/// outside the main scrollable viewport so table virtualization never jumps.
pub fn view_modal_overlay<'a>(app: &'a PlayerApp) -> Option<Element<'a, AppMsg>> {
    if app.show_login_panel {
        return Some(modal_backdrop(view_login_modal(app), AppMsg::CloseLoginPanel));
    }
    if let Some((sp, cands)) = &app.candidate_picker {
        return Some(modal_backdrop(
            view_candidate_picker(sp, cands),
            AppMsg::CloseCandidatePicker,
        ));
    }
    if app.show_create_playlist_modal {
        return Some(modal_backdrop(
            view_create_playlist_modal(app),
            AppMsg::CloseCreatePlaylistModal,
        ));
    }
    if let Some(target) = &app.add_to_playlist_target {
        return Some(modal_backdrop(
            view_add_to_playlist_modal(app, target),
            AppMsg::CloseAddToPlaylist,
        ));
    }
    None
}

fn modal_backdrop<'a>(card: Element<'a, AppMsg>, close_msg: AppMsg) -> Element<'a, AppMsg> {
    let card_box = mouse_area(
        container(card)
            .width(Length::Fill)
            .max_width(580)
            .padding(18)
            .style(theme::modal_panel_style()),
    );

    mouse_area(
        container(card_box)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(20)
            .style(theme::scrim_style()),
    )
    .on_press(close_msg)
    .into()
}

fn view_auth_gate_banner<'a>(app: &'a PlayerApp) -> Element<'a, AppMsg> {
    let msg = match &app.auth_status {
        AuthStatus::LoggingIn => "Đang chờ xác thực Spotify...",
        AuthStatus::NeedsReauth => "Phiên Spotify đã hết hạn — hãy đăng nhập lại để tiếp tục nghe nhạc.",
        _ => "Bắt buộc đăng nhập Spotify để tìm kiếm & phát nhạc (0% quảng cáo).",
    };
    container(
        container(
            row![
                text("🔒").size(14).color(theme::GREEN),
                text(msg)
                    .size(12)
                    .color(theme::TEXT)
                    .width(Length::Fill),
                button(text("Đăng nhập Spotify").size(12))
                    .padding([7, 16])
                    .style(theme::white_pill_btn)
                    .on_press(AppMsg::ClickLoginButton),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::panel_style(Color::from_rgb8(21, 56, 36))),
    )
    .padding(iced::Padding {
        top: 8.0,
        right: 14.0,
        bottom: 0.0,
        left: 14.0,
    })
    .into()
}

fn view_active_destination<'a>(
    app: &'a PlayerApp,
    size: Size,
    banner_h: f32,
) -> Element<'a, AppMsg> {
    let mut col = Column::new().spacing(12);

    match app.tab {
        ActiveTab::Home => {
            col = push_home_view(app, col, size, banner_h);
        }
        ActiveTab::Search => {
            let filter_q = app.list_filter.trim().to_lowercase();
            let filtered_sp: Vec<SpotifyTrack> = app
                .spotify_search_results
                .iter()
                .filter(|t| matches_spotify_filter(t, &filter_q))
                .cloned()
                .collect();
            let filtered_local: Vec<Track> = app
                .search_results
                .iter()
                .filter(|t| matches_local_filter(t, &filter_q))
                .cloned()
                .collect();
            let using_ytdlp_fallback = app.is_logged_in()
                && app.spotify_search_results.is_empty()
                && !app.search_results.is_empty();
            let count = if !app.is_logged_in() || using_ytdlp_fallback {
                filtered_local.len()
            } else {
                filtered_sp.len()
            };
            let source_lbl = if !app.is_logged_in() {
                "YÊU CẦU ĐĂNG NHẬP"
            } else if using_ytdlp_fallback {
                "YT-DLP (SPOTIFY 429 FALLBACK)"
            } else {
                "SPOTIFY WEB API"
            };
            col = col.push(view_hero(
                Color::from_rgb8(32, 48, 40),
                "⌕",
                Color::from_rgb8(30, 81, 56),
                source_lbl,
                "Kết quả tìm kiếm",
                &format!("{count} bài hát"),
                banner_h,
            ));
            col = col.push(view_action_bar(app, count > 0, None));
            let head_h = banner_h + 72.0;

            if !app.is_logged_in() {
                col = col.push(empty_hint(
                    "Vui lòng bấm 'Đăng nhập Spotify' ở thanh trên cùng để tìm kiếm và phát nhạc.",
                ));
            } else if using_ytdlp_fallback {
                if filtered_local.is_empty() {
                    col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc hiện tại."));
                } else {
                    col = push_virtual_local_rows(app, col, &filtered_local, size, head_h);
                }
            } else if app.searching && app.spotify_search_results.is_empty() {
                col = col.push(empty_hint("Đang tìm kiếm bài hát..."));
            } else if app.spotify_search_results.is_empty() {
                col = col.push(empty_hint(
                    "Nhập tên bài hát hoặc ca sĩ vào thanh tìm kiếm phía trên rồi nhấn Enter.",
                ));
            } else if filtered_sp.is_empty() {
                col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc hiện tại."));
            } else {
                col = push_virtual_spotify_rows(app, col, &filtered_sp, size, head_h);
            }
        }
        ActiveTab::Liked => {
            let using_sp = app.is_logged_in() && app.liked_source == LikedSource::Spotify;
            let filter_q = app.list_filter.trim().to_lowercase();
            let filtered_sp: Vec<SpotifyTrack> = app
                .spotify_liked
                .iter()
                .filter(|t| matches_spotify_filter(t, &filter_q))
                .cloned()
                .collect();
            let filtered_local: Vec<Track> = app
                .library
                .liked
                .iter()
                .filter(|t| matches_local_filter(t, &filter_q))
                .cloned()
                .collect();

            let count = if using_sp {
                filtered_sp.len()
            } else {
                filtered_local.len()
            };
            col = col.push(view_hero(
                Color::from_rgb8(70, 46, 138),
                "♥",
                Color::from_rgb8(91, 61, 178),
                "DANH SÁCH PHÁT",
                "Bài hát đã thích",
                &format!("{count} bài hát"),
                banner_h,
            ));

            let mut head_h = banner_h + 72.0;
            if app.is_logged_in() {
                head_h += 40.0;
                col = col.push(
                    row![
                        source_pill(
                            format!("Spotify ({})", app.spotify_liked.len()),
                            app.liked_source == LikedSource::Spotify,
                            AppMsg::SwitchLikedSource(LikedSource::Spotify),
                        ),
                        source_pill(
                            format!("Trên máy ({})", app.library.liked.len()),
                            app.liked_source == LikedSource::Local,
                            AppMsg::SwitchLikedSource(LikedSource::Local),
                        ),
                    ]
                    .spacing(8),
                );
            }

            col = col.push(view_action_bar(app, count > 0, None));

            if using_sp {
                if app.spotify_liked.is_empty() {
                    col = col.push(empty_hint(if app.loading_spotify_liked {
                        "Đang tải danh sách bài hát đã thích từ Spotify..."
                    } else {
                        "Danh sách bài hát đã thích trên Spotify đang trống."
                    }));
                } else if filtered_sp.is_empty() {
                    col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc."));
                } else {
                    col = push_virtual_spotify_rows(app, col, &filtered_sp, size, head_h);
                    if app.spotify_liked_next.is_some() {
                        col = col.push(load_more_btn(
                            app.loading_spotify_liked,
                            "Tải thêm bài đã thích",
                            AppMsg::LoadMoreSpotifyLiked,
                        ));
                    }
                }
            } else if app.library.liked.is_empty() {
                col = col.push(empty_hint("Chưa có bài hát nào trong mục Đã thích trên máy."));
            } else if filtered_local.is_empty() {
                col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc."));
            } else {
                col = push_virtual_local_rows(app, col, &filtered_local, size, head_h);
            }
        }
        ActiveTab::Playlists => {
            col = push_playlists_tab(app, col, size, banner_h);
        }
        ActiveTab::LocalPlaylist => {
            col = push_local_playlist_detail(app, col, size, banner_h);
        }
        ActiveTab::Recent => {
            let filter_q = app.list_filter.trim().to_lowercase();
            let filtered: Vec<Track> = app
                .library
                .recent
                .iter()
                .filter(|t| matches_local_filter(t, &filter_q))
                .cloned()
                .collect();
            col = col.push(view_hero(
                Color::from_rgb8(29, 78, 95),
                "↺",
                Color::from_rgb8(42, 98, 120),
                "LỊCH SỬ",
                "Nghe gần đây",
                &format!("{} bài hát", filtered.len()),
                banner_h,
            ));
            col = col.push(view_action_bar(app, !filtered.is_empty(), None));
            let head_h = banner_h + 72.0;
            if app.library.recent.is_empty() {
                col = col.push(empty_hint("Chưa có bài hát nào được phát gần đây."));
            } else if filtered.is_empty() {
                col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc."));
            } else {
                col = push_virtual_local_rows(app, col, &filtered, size, head_h);
            }
        }
    }

    wrap_main_scroll(col)
}

fn push_home_view<'a>(
    app: &'a PlayerApp,
    mut col: Column<'a, AppMsg>,
    size: Size,
    banner_h: f32,
) -> Column<'a, AppMsg> {
    let greeting = match &app.auth_status {
        AuthStatus::LoggedIn { display_name } => format!("Xin chào, {display_name}"),
        _ => "Chào mừng đến với Spotify Lite".into(),
    };

    col = col.push(view_hero(
        Color::from_rgb8(19, 78, 42),
        "♫",
        theme::GREEN,
        "SPOTIFY WEB STYLE",
        &greeting,
        "Bố cục Spotify Web • Hàng đợi, Phát ngẫu nhiên, Lặp lại & Playlist cá nhân",
        banner_h,
    ));

    // Spotify Web Home filter chips
    col = col.push(
        row![
            home_chip(
                "Tất cả",
                app.home_filter == HomeFilter::All,
                AppMsg::HomeFilterChanged(HomeFilter::All),
            ),
            home_chip(
                "Âm nhạc",
                app.home_filter == HomeFilter::Music,
                AppMsg::HomeFilterChanged(HomeFilter::Music),
            ),
            home_chip(
                "Playlist",
                app.home_filter == HomeFilter::Playlists,
                AppMsg::HomeFilterChanged(HomeFilter::Playlists),
            ),
            Space::new().width(Length::Fill),
            button(text("+ Tạo playlist").size(11))
                .padding([6, 12])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::OpenCreatePlaylistModal),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    // Quick Access Grid (2 cols narrow, 3 cols wide)
    let grid_cols = if size.width >= 780.0 { 3 } else { 2 };
    let liked_count = if app.is_logged_in() {
        app.spotify_liked.len()
    } else {
        app.library.liked.len()
    };

    let mut quick_items: Vec<Element<'a, AppMsg>> = vec![
        quick_tile(
            "♥",
            Color::from_rgb8(91, 61, 178),
            "Bài hát đã thích",
            &format!("{liked_count} bài"),
            AppMsg::SwitchTab(ActiveTab::Liked),
        ),
        quick_tile(
            "↺",
            Color::from_rgb8(29, 78, 95),
            "Nghe gần đây",
            &format!("{} bài", app.library.recent.len()),
            AppMsg::SwitchTab(ActiveTab::Recent),
        ),
    ];

    for pl in app.library.playlists.iter().take(2) {
        quick_items.push(quick_tile(
            "♪",
            badge_color_for(&pl.name),
            &pl.name,
            &format!("{} bài", pl.entries.len()),
            AppMsg::OpenLocalPlaylist(pl.id.clone()),
        ));
    }
    for pl in app.spotify_playlists.iter().take(4) {
        if quick_items.len() >= 6 {
            break;
        }
        quick_items.push(quick_tile(
            "♫",
            badge_color_for(&pl.name),
            &pl.name,
            &format!("{} bài", pl.total_items),
            AppMsg::OpenPlaylist(pl.clone()),
        ));
    }

    // Build Quick Access Grid rows cleanly from moved Vec
    col = push_element_grid(col, quick_items, grid_cols);

    // Shelf 1: Local & Spotify Playlists cards
    if matches!(app.home_filter, HomeFilter::All | HomeFilter::Playlists) {
        let shelf_cols = if size.width >= 820.0 { 4 } else if size.width >= 560.0 { 3 } else { 2 };
        let mut cards: Vec<Element<'a, AppMsg>> = Vec::new();
        for pl in app.library.playlists.iter().take(4) {
            cards.push(shelf_card(
                "♪",
                badge_color_for(&pl.name),
                &pl.name,
                &format!("Playlist của bạn • {} bài", pl.entries.len()),
                AppMsg::OpenLocalPlaylist(pl.id.clone()),
            ));
        }
        for pl in app.spotify_playlists.iter().take(4) {
            cards.push(shelf_card(
                "♫",
                badge_color_for(&pl.name),
                &pl.name,
                &format!("Spotify • {}", pl.owner_name),
                AppMsg::OpenPlaylist(pl.clone()),
            ));
        }
        if !cards.is_empty() {
            col = col.push(text("Dành cho bạn").size(16).color(theme::TEXT));
            col = push_element_grid(col, cards, shelf_cols);
        }
    }

    // Shelf 2: Recent tracks (cards + quick play)
    if matches!(app.home_filter, HomeFilter::All | HomeFilter::Music) {
        if !app.library.recent.is_empty() {
            let shelf_cols = if size.width >= 820.0 { 4 } else if size.width >= 560.0 { 3 } else { 2 };
            col = col.push(text("Phát lại gần đây").size(16).color(theme::TEXT));
            let recent_cards: Vec<Element<'a, AppMsg>> = app
                .library
                .recent
                .iter()
                .take(shelf_cols)
                .enumerate()
                .map(|(i, tr)| {
                    shelf_card(
                        "▶",
                        badge_color_for(&tr.title),
                        &tr.title,
                        &tr.artist,
                        AppMsg::PlayLocalList(app.library.recent.clone(), i),
                    )
                })
                .collect();
            col = push_element_grid(col, recent_cards, shelf_cols);
        } else {
            col = col.push(empty_hint(
                "Gõ tên bài hát vào thanh tìm kiếm phía trên hoặc bấm 'Đăng nhập' để bắt đầu nghe nhạc.",
            ));
        }
    }

    col
}

fn push_playlists_tab<'a>(
    app: &'a PlayerApp,
    mut col: Column<'a, AppMsg>,
    size: Size,
    banner_h: f32,
) -> Column<'a, AppMsg> {
    if let Some(pl) = &app.selected_playlist {
        let filter_q = app.list_filter.trim().to_lowercase();
        let filtered: Vec<SpotifyTrack> = app
            .playlist_tracks
            .iter()
            .filter(|t| matches_spotify_filter(t, &filter_q))
            .cloned()
            .collect();
        col = col.push(view_hero(
            badge_color_for(&pl.name),
            "♫",
            badge_color_for(&pl.owner_name),
            "PLAYLIST SPOTIFY",
            &pl.name,
            &format!("{} • {} bài hát", pl.owner_name, pl.total_items),
            banner_h,
        ));
        col = col.push(
            row![
                button(text("← Tất cả Playlist").size(12))
                    .padding([6, 12])
                    .style(theme::dark_pill_btn)
                    .on_press(AppMsg::BackToPlaylists),
            ]
            .spacing(8),
        );
        col = col.push(view_action_bar(app, !filtered.is_empty(), None));
        let head_h = banner_h + 112.0;

        if app.playlist_tracks.is_empty() {
            col = col.push(empty_hint(if app.loading_playlist_tracks {
                "Đang tải bài hát trong playlist..."
            } else {
                "Không đọc được bài hát nào (Spotify Personal Tier chỉ trả bài trong playlist bạn sở hữu hoặc cộng tác)."
            }));
        } else if filtered.is_empty() {
            col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc."));
        } else {
            col = push_virtual_spotify_rows(app, col, &filtered, size, head_h);
            if app.playlist_tracks_next.is_some() {
                col = col.push(load_more_btn(
                    app.loading_playlist_tracks,
                    "Tải thêm bài trong playlist",
                    AppMsg::LoadMorePlaylistItems,
                ));
            }
        }
        return col;
    }

    col = col.push(view_hero(
        Color::from_rgb8(27, 73, 88),
        "♫",
        Color::from_rgb8(36, 98, 118),
        "THƯ VIỆN",
        "Tất cả Playlist",
        &format!(
            "{} playlist cục bộ • {} playlist Spotify",
            app.library.playlists.len(),
            app.spotify_playlists.len()
        ),
        banner_h,
    ));

    col = col.push(
        row![
            button(text("+ Tạo playlist mới").size(12))
                .padding([8, 14])
                .style(theme::green_pill_btn)
                .on_press(AppMsg::OpenCreatePlaylistModal),
        ]
        .spacing(8),
    );

    if !app.library.playlists.is_empty() {
        col = col.push(text("Playlist của bạn (Trên máy)").size(15).color(theme::TEXT));
        for pl in &app.library.playlists {
            col = col.push(
                button(
                    row![
                        container(text("♪").size(14).color(theme::TEXT))
                            .width(40)
                            .height(40)
                            .center_x(40)
                            .center_y(40)
                            .style(theme::cover_badge_style(badge_color_for(&pl.name))),
                        column![
                            text(&pl.name).size(13).color(theme::TEXT),
                            text(format!("Playlist cục bộ • {} bài", pl.entries.len()))
                                .size(11)
                                .color(theme::MUTED),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        text("Mở ▶").size(12).color(theme::GREEN),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .width(Length::Fill)
                .style(theme::row_btn(false))
                .on_press(AppMsg::OpenLocalPlaylist(pl.id.clone())),
            );
        }
    }

    col = col.push(text("Playlist trên Spotify").size(15).color(theme::TEXT));
    if !app.is_logged_in() {
        col = col.push(empty_hint(
            "Đăng nhập Spotify ở góc trên để đồng bộ danh sách Playlist từ tài khoản Spotify.",
        ));
    } else if app.spotify_playlists.is_empty() {
        col = col.push(empty_hint(if app.loading_playlists {
            "Đang tải Playlist từ Spotify..."
        } else {
            "Không tìm thấy Playlist nào trên tài khoản này."
        }));
    } else {
        for pl in &app.spotify_playlists {
            col = col.push(
                button(
                    row![
                        container(text("♫").size(14).color(theme::TEXT))
                            .width(40)
                            .height(40)
                            .center_x(40)
                            .center_y(40)
                            .style(theme::cover_badge_style(badge_color_for(&pl.name))),
                        column![
                            text(&pl.name).size(13).color(theme::TEXT),
                            text(format!("{} • {} bài", pl.owner_name, pl.total_items))
                                .size(11)
                                .color(theme::MUTED),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        text("Mở ▶").size(12).color(theme::GREEN),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .width(Length::Fill)
                .style(theme::row_btn(false))
                .on_press(AppMsg::OpenPlaylist(pl.clone())),
            );
        }
        if app.spotify_playlists_next.is_some() {
            col = col.push(load_more_btn(
                app.loading_playlists,
                "Tải thêm Playlist",
                AppMsg::LoadMorePlaylists,
            ));
        }
    }
    col
}

fn push_local_playlist_detail<'a>(
    app: &'a PlayerApp,
    mut col: Column<'a, AppMsg>,
    size: Size,
    banner_h: f32,
) -> Column<'a, AppMsg> {
    let Some(pl_id) = app.selected_local_playlist_id.as_deref() else {
        return col.push(empty_hint("Chưa chọn playlist."));
    };
    let Some(pl) = app.library.playlist(pl_id) else {
        return col.push(empty_hint("Playlist không tồn tại hoặc đã bị xoá."));
    };

    let filter_q = app.list_filter.trim().to_lowercase();
    let filtered: Vec<PlayableItem> = pl
        .entries
        .iter()
        .filter(|it| matches_playable_filter(it, &filter_q))
        .cloned()
        .collect();

    col = col.push(view_hero(
        badge_color_for(&pl.name),
        "♪",
        badge_color_for(&pl.id),
        "PLAYLIST CỦA BẠN",
        &pl.name,
        &format!("{} bài hát • Lưu cục bộ", pl.entries.len()),
        banner_h,
    ));

    if app.renaming_playlist_id.as_deref() == Some(pl.id.as_str()) {
        col = col.push(
            row![
                text_input("Tên playlist mới...", &app.rename_playlist_input)
                    .on_input(AppMsg::RenamePlaylistInputChanged)
                    .on_submit(AppMsg::SubmitRenameLocalPlaylist)
                    .style(theme::dark_text_input)
                    .padding([7, 10])
                    .size(12)
                    .width(Length::Fill),
                button(text("Lưu").size(12))
                    .padding([7, 14])
                    .style(theme::green_pill_btn)
                    .on_press(AppMsg::SubmitRenameLocalPlaylist),
                button(text("Huỷ").size(12))
                    .padding([7, 12])
                    .style(theme::dark_pill_btn)
                    .on_press(AppMsg::CancelRenameLocalPlaylist),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    col = col.push(view_action_bar(app, !filtered.is_empty(), Some(&pl.id)));
    let head_h = banner_h + if app.renaming_playlist_id.is_some() { 114.0 } else { 72.0 };

    if pl.entries.is_empty() {
        col = col.push(empty_hint(
            "Playlist đang trống. Bấm '+PL' ở bất kỳ bài hát nào để thêm vào đây.",
        ));
    } else if filtered.is_empty() {
        col = col.push(empty_hint("Không có bài hát nào khớp bộ lọc."));
    } else {
        col = push_virtual_playable_rows(
            app,
            col,
            filtered,
            size,
            head_h,
            Some(pl.id.clone()),
        );
    }
    col
}

fn view_action_bar<'a>(
    app: &'a PlayerApp,
    has_tracks: bool,
    local_pl_id: Option<&'a str>,
) -> Element<'a, AppMsg> {
    let mut play_all = button(
        container(text("\u{E768}").font(theme::ICONS).size(18).color(theme::BG))
            .width(44)
            .height(44)
            .center_x(44)
            .center_y(44),
    )
    .width(44)
    .height(44)
    .padding(0)
    .style(theme::large_green_play_btn);
    if has_tracks {
        play_all = play_all.on_press(AppMsg::PlayAllCurrent);
    }

    let shuffle_btn = button(
        container(
            text("\u{E8B1}")
                .font(theme::ICONS)
                .size(17)
                .color(if app.shuffle {
                    theme::GREEN
                } else {
                    theme::MUTED
                }),
        )
        .width(36)
        .height(36)
        .center_x(36)
        .center_y(36),
    )
    .padding(0)
    .style(theme::circle_icon_btn(app.shuffle))
    .on_press(AppMsg::ToggleShuffle);

    let mut bar = row![play_all, shuffle_btn]
        .spacing(10)
        .align_y(Alignment::Center);

    if let Some(pl_id) = local_pl_id {
        bar = bar
            .push(
                button(text("Đổi tên").size(11))
                    .padding([6, 12])
                    .style(theme::dark_pill_btn)
                    .on_press(AppMsg::StartRenameLocalPlaylist(pl_id.to_owned())),
            )
            .push(
                button(text("Xoá").size(11))
                    .padding([6, 12])
                    .style(theme::danger_pill_btn)
                    .on_press(AppMsg::DeleteLocalPlaylist(pl_id.to_owned())),
            );
    }

    bar = bar.push(Space::new().width(Length::Fill));

    let filter_box = text_input("Tìm trong danh sách...", &app.list_filter)
        .on_input(AppMsg::ListFilterChanged)
        .style(theme::dark_text_input)
        .padding([6, 10])
        .size(12)
        .width(200);
    bar = bar.push(filter_box);

    if !app.list_filter.is_empty() {
        bar = bar.push(
            button(text("×").size(14))
                .padding([4, 8])
                .style(theme::ghost_btn(theme::MUTED))
                .on_press(AppMsg::ListFilterChanged(String::new())),
        );
    }

    bar.into()
}

/// Renders a minimal Spotify Web (`accounts.spotify.com`) full-page Login screen
/// with only the Spotify brand emblem, heading, and a single normal-user Login CTA.
pub fn view_fullscreen_login_gate<'a>(app: &'a PlayerApp) -> Element<'a, AppMsg> {
    let is_logging = matches!(app.auth_status, AuthStatus::LoggingIn);

    let mut card_col = Column::new()
        .spacing(16)
        .align_x(Alignment::Center)
        .width(Length::Fill);

    card_col = card_col.push(theme::spotify_logo(56.0));
    card_col = card_col.push(
        text("Đăng nhập vào Spotify")
            .size(26)
            .color(theme::TEXT),
    );

    if app.restoring_session {
        card_col = card_col.push(
            text("Đang khôi phục phiên đăng nhập...")
                .size(13)
                .color(theme::GREEN),
        );
    } else if app.status_error && !app.status_text.is_empty() {
        card_col = card_col.push(
            container(text(&app.status_text).size(12).color(theme::ERR_RED))
                .padding([8, 12])
                .width(Length::Fill)
                .center_x(Length::Fill)
                .style(theme::panel_style(theme::ELEVATED)),
        );
    } else {
        card_col = card_col.push(
            text("Nghe nhạc chất lượng cao • 0% quảng cáo")
                .size(13)
                .color(theme::MUTED),
        );
    }

    card_col = card_col.push(Space::new().height(4));

    if is_logging {
        card_col = card_col.push(
            column![
                full_pill_btn("Đang chờ đăng nhập...", 46.0, theme::spotify_cta_btn, None),
                full_pill_btn(
                    "Huỷ",
                    40.0,
                    theme::outlined_pill_btn,
                    Some(AppMsg::CancelLogin),
                ),
            ]
            .spacing(10)
            .width(Length::Fill),
        );
    } else if !app.restoring_session {
        card_col = card_col.push(full_pill_btn(
            "Đăng nhập Spotify",
            48.0,
            theme::spotify_cta_btn,
            Some(AppMsg::StartWebViewLogin),
        ));
    }

    let card = container(card_col)
        .width(Length::Fill)
        .max_width(420)
        .padding([36, 40])
        .style(theme::login_card_style());

    let centered = container(card)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .padding(24);

    container(
        scrollable(centered)
            .height(Length::Fill)
            .style(theme::dark_scrollable),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_y(Length::Fill)
    .style(theme::login_page_gradient())
    .into()
}

fn full_pill_btn<'a>(
    label: &'static str,
    height: f32,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    on_press: Option<AppMsg>,
) -> Element<'a, AppMsg> {
    let mut b = button(
        container(text(label).size(14))
            .width(Length::Fill)
            .height(height)
            .center_x(Length::Fill)
            .center_y(height),
    )
    .padding(0)
    .width(Length::Fill)
    .style(style);
    if let Some(msg) = on_press {
        b = b.on_press(msg);
    }
    b.into()
}

fn view_login_modal<'a>(app: &'a PlayerApp) -> Element<'a, AppMsg> {
    let is_logging = matches!(app.auth_status, AuthStatus::LoggingIn);
    let mut col = Column::new().spacing(12);

    col = col.push(
        row![
            text("Đăng nhập tài khoản Spotify").size(16).color(theme::TEXT),
            Space::new().width(Length::Fill),
            button(text("Đóng").size(11))
                .padding([5, 12])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::CloseLoginPanel),
        ]
        .align_y(Alignment::Center),
    );

    col = col.push(
        text("Đăng nhập bằng tài khoản Spotify của bạn để tìm kiếm, đồng bộ Bài hát đã thích, Playlist và nghe nhạc.")
            .size(12)
            .color(theme::MUTED),
    );

    if is_logging {
        col = col.push(
            row![
                button(text("Đang chờ đăng nhập...").size(12))
                    .padding([9, 16])
                    .style(theme::green_pill_btn),
                button(text("Huỷ").size(12))
                    .padding([9, 14])
                    .style(theme::dark_pill_btn)
                    .on_press(AppMsg::CancelLogin),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    } else {
        col = col.push(
            button(text("Đăng nhập Spotify").size(12))
                .padding([9, 18])
                .style(theme::green_pill_btn)
                .on_press(AppMsg::StartWebViewLogin),
        );
    }

    col.into()
}

fn view_candidate_picker<'a>(
    sp: &'a SpotifyTrack,
    candidates: &'a [MatchedCandidate],
) -> Element<'a, AppMsg> {
    let mut col = Column::new().spacing(6).push(
        row![
            text(format!(
                "Đổi nguồn phát: {} — {} ({})",
                sp.title,
                sp.artists_display(),
                crate::domain::format_duration(sp.duration_secs)
            ))
            .size(13)
            .color(theme::GREEN)
            .width(Length::Fill),
            button(text("Đóng").size(11))
                .padding([5, 10])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::CloseCandidatePicker),
        ]
        .align_y(Alignment::Center),
    );

    for cand in candidates.iter().take(6) {
        let score_txt = match cand.score {
            Some(s) => format!("Điểm: {s}"),
            None => "Khớp thấp".into(),
        };
        col = col.push(
            button(
                row![
                    text(&cand.track.title)
                        .size(12)
                        .color(theme::TEXT)
                        .width(Length::Fill),
                    text(&cand.track.artist).size(11).color(theme::MUTED),
                    text(crate::domain::format_duration(cand.track.duration_secs))
                        .size(11)
                        .color(theme::MUTED),
                    text(score_txt).size(11).color(theme::GREEN),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([8, 10])
            .width(Length::Fill)
            .style(theme::row_btn(false))
            .on_press(AppMsg::PickCandidate(sp.clone(), cand.track.clone())),
        );
    }

    col.into()
}

fn view_create_playlist_modal<'a>(app: &'a PlayerApp) -> Element<'a, AppMsg> {
    column![
        row![
            text("Tạo playlist mới").size(16).color(theme::TEXT),
            Space::new().width(Length::Fill),
            button(text("×").size(16))
                .padding([2, 8])
                .style(theme::ghost_btn(theme::MUTED))
                .on_press(AppMsg::CloseCreatePlaylistModal),
        ]
        .align_y(Alignment::Center),
        text("Playlist cục bộ được lưu bền vững vào thư viện trên máy của bạn.")
            .size(12)
            .color(theme::MUTED),
        text_input("Ví dụ: Chill tối muộn, Nhạc Việt...", &app.playlist_name_input)
            .id("create_playlist_input")
            .on_input(AppMsg::PlaylistNameInputChanged)
            .on_submit(AppMsg::SubmitCreatePlaylist)
            .style(theme::dark_text_input)
            .padding([9, 12])
            .size(13)
            .width(Length::Fill),
        row![
            Space::new().width(Length::Fill),
            button(text("Huỷ").size(12))
                .padding([8, 14])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::CloseCreatePlaylistModal),
            button(text("Tạo playlist").size(12))
                .padding([8, 16])
                .style(theme::green_pill_btn)
                .on_press(AppMsg::SubmitCreatePlaylist),
        ]
        .spacing(8),
    ]
    .spacing(12)
    .into()
}

fn view_add_to_playlist_modal<'a>(
    app: &'a PlayerApp,
    target: &'a PlayableItem,
) -> Element<'a, AppMsg> {
    let mut list_col = Column::new().spacing(4);
    if app.library.playlists.is_empty() {
        list_col = list_col.push(
            text("Chưa có playlist cục bộ nào. Tạo nhanh bên dưới:")
                .size(12)
                .color(theme::MUTED),
        );
    } else {
        for pl in &app.library.playlists {
            let already = pl.entries.iter().any(|e| e.id() == target.id());
            list_col = list_col.push(
                button(
                    row![
                        container(text("♪").size(12).color(theme::TEXT))
                            .width(30)
                            .height(30)
                            .center_x(30)
                            .center_y(30)
                            .style(theme::cover_badge_style(badge_color_for(&pl.name))),
                        text(&pl.name)
                            .size(13)
                            .color(theme::TEXT)
                            .width(Length::Fill),
                        text(if already {
                            "Đã có"
                        } else {
                            "+ Thêm"
                        })
                        .size(11)
                        .color(if already { theme::MUTED } else { theme::GREEN }),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::row_btn(false))
                .on_press(AppMsg::AddTargetToPlaylist(pl.id.clone())),
            );
        }
    }

    column![
        row![
            column![
                text("Thêm vào playlist").size(15).color(theme::TEXT),
                text(format!("{} — {}", target.title(), target.artist_display()))
                    .size(11)
                    .color(theme::MUTED),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(text("×").size(16))
                .padding([2, 8])
                .style(theme::ghost_btn(theme::MUTED))
                .on_press(AppMsg::CloseAddToPlaylist),
        ]
        .align_y(Alignment::Center),
        container(
            scrollable(list_col)
                .height(Length::Shrink)
                .style(theme::dark_scrollable),
        )
        .max_height(220),
        row![
            text_input("Hoặc tạo playlist mới...", &app.quick_playlist_name)
                .on_input(AppMsg::QuickPlaylistNameChanged)
                .on_submit(AppMsg::CreateAndAddTargetToPlaylist)
                .style(theme::dark_text_input)
                .padding([7, 10])
                .size(12)
                .width(Length::Fill),
            button(text("Tạo & Thêm").size(12))
                .padding([7, 14])
                .style(theme::green_pill_btn)
                .on_press(AppMsg::CreateAndAddTargetToPlaylist),
        ]
        .spacing(8),
    ]
    .spacing(10)
    .into()
}

fn view_hero<'a>(
    top_color: Color,
    badge_glyph: &str,
    badge_bg: Color,
    kind: &str,
    title: &str,
    subtitle: &str,
    height: f32,
) -> Element<'a, AppMsg> {
    let compact = height < 105.0;
    let sq = if compact { 60.0 } else { 96.0 };
    let title_sz = if compact { 20.0 } else { 28.0 };

    let badge = container(
        text(badge_glyph.to_owned())
            .size(if compact { 24 } else { 36 })
            .color(theme::TEXT),
    )
    .width(sq)
    .height(sq)
    .center_x(sq)
    .center_y(sq)
    .style(theme::cover_badge_style(badge_bg));

    let meta = column![
        text(kind.to_owned()).size(10).color(theme::TEXT),
        container(
            text(title.to_owned())
                .size(title_sz)
                .color(theme::TEXT)
                .wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
        text(subtitle.to_owned()).size(12).color(theme::MUTED),
    ]
    .spacing(4)
    .width(Length::Fill);

    container(
        row![badge, meta]
            .spacing(16)
            .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .height(height)
    .width(Length::Fill)
    .style(theme::hero_gradient(top_color))
    .into()
}

fn push_element_grid<'a>(
    mut col: Column<'a, AppMsg>,
    items: Vec<Element<'a, AppMsg>>,
    cols: usize,
) -> Column<'a, AppMsg> {
    let cols = cols.max(1);
    let mut row_items: Vec<Element<'a, AppMsg>> = Vec::with_capacity(cols);
    for item in items {
        row_items.push(item);
        if row_items.len() == cols {
            col = col.push(row(row_items).spacing(10));
            row_items = Vec::with_capacity(cols);
        }
    }
    if !row_items.is_empty() {
        while row_items.len() < cols {
            row_items.push(Space::new().width(Length::Fill).into());
        }
        col = col.push(row(row_items).spacing(10));
    }
    col
}

fn quick_tile<'a>(
    glyph: &str,
    badge_bg: Color,
    title: &str,
    sub: &str,
    msg: AppMsg,
) -> Element<'a, AppMsg> {
    button(
        row![
            container(text(glyph.to_owned()).size(16).color(theme::TEXT))
                .width(48)
                .height(48)
                .center_x(48)
                .center_y(48)
                .style(theme::cover_badge_style(badge_bg)),
            column![
                container(
                    text(title.to_owned())
                        .size(13)
                        .color(theme::TEXT)
                        .wrapping(text::Wrapping::None)
                )
                .width(Length::Fill)
                .clip(true),
                text(sub.to_owned()).size(11).color(theme::MUTED),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(iced::Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 0.0,
    })
    .width(Length::Fill)
    .style(theme::quick_card_btn)
    .on_press(msg)
    .into()
}

fn shelf_card<'a>(
    glyph: &str,
    badge_bg: Color,
    title: &str,
    sub: &str,
    msg: AppMsg,
) -> Element<'a, AppMsg> {
    let art = container(text(glyph.to_owned()).size(28).color(theme::TEXT))
        .width(Length::Fill)
        .height(92)
        .center_x(Length::Fill)
        .center_y(92)
        .style(theme::cover_badge_style(badge_bg));

    button(
        column![
            art,
            container(
                text(title.to_owned())
                    .size(13)
                    .color(theme::TEXT)
                    .wrapping(text::Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true),
            container(
                text(sub.to_owned())
                    .size(11)
                    .color(theme::MUTED)
                    .wrapping(text::Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true),
        ]
        .spacing(6),
    )
    .padding(10)
    .width(Length::Fill)
    .style(theme::card_btn)
    .on_press(msg)
    .into()
}

fn home_chip<'a>(label: &'static str, active: bool, msg: AppMsg) -> Element<'a, AppMsg> {
    button(text(label).size(12))
        .padding([6, 14])
        .style(theme::chip_btn(active))
        .on_press(msg)
        .into()
}

fn source_pill<'a>(label: String, active: bool, msg: AppMsg) -> Element<'a, AppMsg> {
    button(text(label).size(12))
        .padding([6, 14])
        .style(theme::chip_btn(active))
        .on_press(msg)
        .into()
}

fn load_more_btn<'a>(loading: bool, label: &'static str, msg: AppMsg) -> Element<'a, AppMsg> {
    let mut b = button(text(if loading { "Đang tải..." } else { label }).size(12))
        .padding([8, 16])
        .style(theme::dark_pill_btn);
    if !loading {
        b = b.on_press(msg);
    }
    container(b).padding([8, 0]).into()
}

fn empty_hint<'a>(msg: &'static str) -> Element<'a, AppMsg> {
    container(text(msg).size(13).color(theme::MUTED)).padding([16, 4]).into()
}

fn matches_local_filter(t: &Track, q: &str) -> bool {
    q.is_empty()
        || t.title.to_lowercase().contains(q)
        || t.artist.to_lowercase().contains(q)
}

fn matches_spotify_filter(t: &SpotifyTrack, q: &str) -> bool {
    q.is_empty()
        || t.title.to_lowercase().contains(q)
        || t.artists_display().to_lowercase().contains(q)
        || t.album.to_lowercase().contains(q)
}

fn matches_playable_filter(item: &PlayableItem, q: &str) -> bool {
    match item {
        PlayableItem::Local(t) => matches_local_filter(t, q),
        PlayableItem::Spotify(s) => matches_spotify_filter(s, q),
    }
}
