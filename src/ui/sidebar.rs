//! Spotify Web left Library Sidebar (`Thư viện của bạn`) with collapse toggle,
//! `+` Create Playlist button, filter chips (`Tất cả | Playlist | Đã lưu`),
//! Liked Songs, Recent History, Local Playlists, and synced Spotify Playlists.

use iced::widget::{Column, Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length};

use crate::app::{AppMsg, PlayerApp, SidebarFilter};
use crate::domain::ActiveTab;
use crate::ui::theme;
use crate::ui::track_table::badge_color_for;

/// Renders the collapsible Spotify Web left library sidebar.
pub fn view<'a>(app: &'a PlayerApp, sidebar_w: f32) -> Element<'a, AppMsg> {
    let compact = sidebar_w < 120.0;

    // 1. Library header with Collapse toggle + "+" Create Playlist
    let header: Element<'a, AppMsg> = if compact {
        column![
            button(
                container(text("\u{E8F1}").font(theme::ICONS).size(17))
                    .width(36)
                    .height(36)
                    .center_x(36)
                    .center_y(36),
            )
            .padding(0)
            .style(theme::circle_icon_btn(false))
            .on_press(AppMsg::ToggleSidebarCollapsed),
            button(
                container(text("+").size(18))
                    .width(36)
                    .height(36)
                    .center_x(36)
                    .center_y(36),
            )
            .padding(0)
            .style(theme::circle_icon_btn(false))
            .on_press(AppMsg::OpenCreatePlaylistModal),
        ]
        .spacing(6)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
    } else {
        row![
            button(
                row![
                    text("\u{E8F1}")
                        .font(theme::ICONS)
                        .size(16)
                        .color(theme::MUTED),
                    text("Thư viện").size(14).color(theme::TEXT),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([6, 8])
            .style(theme::ghost_btn(theme::MUTED))
            .on_press(AppMsg::ToggleSidebarCollapsed),
            Space::new().width(Length::Fill),
            button(
                container(text("+").size(17))
                    .width(30)
                    .height(30)
                    .center_x(30)
                    .center_y(30),
            )
            .padding(0)
            .style(theme::circle_icon_btn(false))
            .on_press(AppMsg::OpenCreatePlaylistModal),
        ]
        .align_y(Alignment::Center)
        .into()
    };

    // 2. Filter chips when expanded
    let mut top_col = Column::new().spacing(8).push(header);
    if !compact {
        top_col = top_col.push(
            row![
                filter_chip(
                    "Tất cả",
                    app.sidebar_filter == SidebarFilter::All,
                    AppMsg::SidebarFilterChanged(SidebarFilter::All),
                ),
                filter_chip(
                    "Playlist",
                    app.sidebar_filter == SidebarFilter::Playlists,
                    AppMsg::SidebarFilterChanged(SidebarFilter::Playlists),
                ),
                filter_chip(
                    "Đã lưu",
                    app.sidebar_filter == SidebarFilter::Saved,
                    AppMsg::SidebarFilterChanged(SidebarFilter::Saved),
                ),
            ]
            .spacing(6),
        );
    }

    // 3. Scrollable library items
    let mut items = Column::new().spacing(3);
    let show_saved = matches!(
        app.sidebar_filter,
        SidebarFilter::All | SidebarFilter::Saved
    );
    let show_playlists = matches!(
        app.sidebar_filter,
        SidebarFilter::All | SidebarFilter::Playlists
    );

    if show_saved {
        let liked_count = if app.is_logged_in() {
            app.spotify_liked.len()
        } else {
            app.library.liked.len()
        };
        items = items.push(library_item(
            "♥",
            Color::from_rgb8(91, 61, 178),
            "Bài hát đã thích",
            &format!("Danh sách phát • {liked_count} bài"),
            compact,
            app.tab == ActiveTab::Liked,
            AppMsg::SwitchTab(ActiveTab::Liked),
        ));
        items = items.push(library_item(
            "↺",
            Color::from_rgb8(29, 78, 95),
            "Nghe gần đây",
            &format!("Lịch sử • {} bài", app.library.recent.len()),
            compact,
            app.tab == ActiveTab::Recent,
            AppMsg::SwitchTab(ActiveTab::Recent),
        ));
    }

    if show_playlists {
        items = items.push(library_item(
            "♫",
            Color::from_rgb8(36, 98, 118),
            "Tất cả Playlist",
            &format!(
                "{} cục bộ • {} Spotify",
                app.library.playlists.len(),
                app.spotify_playlists.len()
            ),
            compact,
            app.tab == ActiveTab::Playlists && app.selected_playlist.is_none(),
            AppMsg::OpenPlaylistsOverview,
        ));

        for pl in &app.library.playlists {
            let is_sel = app.tab == ActiveTab::LocalPlaylist
                && app.selected_local_playlist_id.as_deref() == Some(pl.id.as_str());
            items = items.push(library_item(
                "♪",
                badge_color_for(&pl.name),
                &pl.name,
                &format!("Playlist cục bộ • {} bài", pl.entries.len()),
                compact,
                is_sel,
                AppMsg::OpenLocalPlaylist(pl.id.clone()),
            ));
        }

        if app.is_logged_in() {
            for pl in &app.spotify_playlists {
                let is_sel = app.tab == ActiveTab::Playlists
                    && app
                        .selected_playlist
                        .as_ref()
                        .is_some_and(|p| p.id == pl.id);
                items = items.push(library_item(
                    "♫",
                    badge_color_for(&pl.name),
                    &pl.name,
                    &format!("Spotify • {}", pl.owner_name),
                    compact,
                    is_sel,
                    AppMsg::OpenPlaylist(pl.clone()),
                ));
            }
        }
    }

    container(
        column![
            top_col,
            scrollable(items)
                .height(Length::Fill)
                .style(theme::dark_scrollable),
        ]
        .spacing(10)
        .padding(10)
        .height(Length::Fill),
    )
    .width(sidebar_w)
    .height(Length::Fill)
    .style(theme::panel_style(theme::PANEL))
    .into()
}

fn filter_chip<'a>(label: &'static str, active: bool, msg: AppMsg) -> Element<'a, AppMsg> {
    button(text(label).size(11))
        .padding([5, 10])
        .style(theme::chip_btn(active))
        .on_press(msg)
        .into()
}

fn library_item<'a>(
    glyph: &'static str,
    badge_bg: Color,
    title: &str,
    sub: &str,
    compact: bool,
    active: bool,
    msg: AppMsg,
) -> Element<'a, AppMsg> {
    let badge = container(text(glyph).size(14).color(theme::TEXT))
        .width(40)
        .height(40)
        .center_x(40)
        .center_y(40)
        .style(theme::cover_badge_style(badge_bg));

    let content: Element<'a, AppMsg> = if compact {
        container(badge).center_x(Length::Fill).into()
    } else {
        row![
            badge,
            column![
                container(
                    text(title.to_owned())
                        .size(13)
                        .color(if active { theme::GREEN } else { theme::TEXT })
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
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    };

    button(container(content).width(Length::Fill).clip(true))
        .padding([6, 6])
        .width(Length::Fill)
        .style(theme::nav_btn(active))
        .on_press(msg)
        .into()
}
