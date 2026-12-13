//! Virtualized Spotify Web track table (`#`, `TIÊU ĐỀ`, `ALBUM`, `THAO TÁC`, `THỜI LƯỢNG`)
//! rendering only visible rows (`ROW_HEIGHT = 52.0`) so large libraries keep minimal RAM.

use iced::widget::{Column, Space, button, column, container, row, rule, scrollable, text};
use iced::{Alignment, Color, Element, Length, Size};

use crate::app::{AppMsg, PlayerApp};
use crate::domain::{PlayableItem, Track, format_duration};
use crate::spotify::SpotifyTrack;
use crate::ui::theme;

/// Fixed logical height per track row used for viewport virtualization math.
pub const ROW_HEIGHT: f32 = 52.0;

/// Renders the Spotify Web table header (`# | TIÊU ĐỀ | ALBUM | ◷`).
pub fn table_header<'a>(show_album: bool, has_remove: bool) -> Element<'a, AppMsg> {
    let mut header = row![
        text("#").size(11).color(theme::MUTED).width(28),
        text("TIÊU ĐỀ")
            .size(11)
            .color(theme::MUTED)
            .width(Length::FillPortion(5)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    if show_album {
        header = header.push(
            text("ALBUM")
                .size(11)
                .color(theme::MUTED)
                .width(Length::FillPortion(3)),
        );
    }

    let actions_w = if has_remove { 120 } else { 94 };
    header = header
        .push(Space::new().width(actions_w))
        .push(text("◷").size(12).color(theme::MUTED).width(44));

    column![
        container(header).padding([6, 12]),
        rule::horizontal(1),
    ]
    .into()
}

/// Renders a virtualized list of local `yt-dlp` tracks inside the main scrollable container.
pub fn push_virtual_local_rows<'a>(
    app: &'a PlayerApp,
    col: Column<'a, AppMsg>,
    tracks: &[Track],
    size: Size,
    head_height: f32,
) -> Column<'a, AppMsg> {
    let items: Vec<PlayableItem> = tracks.iter().cloned().map(PlayableItem::Local).collect();
    push_virtual_owned_playable_rows(app, col, items, size, head_height, None)
}

/// Renders a virtualized list of Spotify Web API tracks inside the main scrollable container.
pub fn push_virtual_spotify_rows<'a>(
    app: &'a PlayerApp,
    col: Column<'a, AppMsg>,
    tracks: &[SpotifyTrack],
    size: Size,
    head_height: f32,
) -> Column<'a, AppMsg> {
    let items: Vec<PlayableItem> = tracks.iter().cloned().map(PlayableItem::Spotify).collect();
    push_virtual_owned_playable_rows(app, col, items, size, head_height, None)
}

/// Renders a virtualized list of unified [`PlayableItem`] entries (used by Local Playlists).
pub fn push_virtual_playable_rows<'a>(
    app: &'a PlayerApp,
    col: Column<'a, AppMsg>,
    items: Vec<PlayableItem>,
    size: Size,
    head_height: f32,
    remove_from_playlist: Option<String>,
) -> Column<'a, AppMsg> {
    push_virtual_owned_playable_rows(app, col, items, size, head_height, remove_from_playlist)
}

fn push_virtual_owned_playable_rows<'a>(
    app: &'a PlayerApp,
    mut col: Column<'a, AppMsg>,
    items: Vec<PlayableItem>,
    size: Size,
    head_height: f32,
    remove_from_playlist: Option<String>,
) -> Column<'a, AppMsg> {
    let show_album = size.width >= 640.0;
    let current_id = app.now_playing_item.as_ref().map(PlayableItem::id);
    let (first, last) = visible_range(app.scroll_y, head_height, size.height, items.len());

    col = col.push(table_header(show_album, remove_from_playlist.is_some()));
    if first > 0 {
        col = col.push(Space::new().height(first as f32 * ROW_HEIGHT));
    }

    for offset in 0..(last.saturating_sub(first)) {
        let idx = first + offset;
        let item = &items[idx];
        let is_cur = current_id == Some(item.id());
        let tile_bg = badge_color_for(item.title());
        let artists = item.artist_display();

        let mut r = row![
            index_cell(idx, is_cur),
            title_artist_cell(item.title(), &artists, is_cur, tile_bg),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        if show_album {
            r = r.push(muted_cell(item.album_display(), 3));
        }

        let row_btn = button(r)
            .height(ROW_HEIGHT)
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::row_btn(is_cur))
            .on_press(AppMsg::PlayPlayableList(items.clone(), idx));

        let like_btn: Element<'a, AppMsg> = match item {
            PlayableItem::Local(t) => {
                let liked = app.library.is_liked(&t.id);
                button(text(if liked { "♥" } else { "♡" }).size(14))
                    .padding([8, 6])
                    .style(theme::ghost_btn(if liked {
                        theme::GREEN
                    } else {
                        theme::MUTED
                    }))
                    .on_press(AppMsg::ToggleLikeLocal(t.clone()))
                    .into()
            }
            PlayableItem::Spotify(sp) => {
                let liked = app.spotify_liked_ids.contains(&sp.id);
                button(text(if liked { "♥" } else { "♡" }).size(14))
                    .padding([8, 6])
                    .style(theme::ghost_btn(if liked {
                        theme::GREEN
                    } else {
                        theme::MUTED
                    }))
                    .on_press(AppMsg::ToggleLikeSpotify(sp.clone()))
                    .into()
            }
        };

        let queue_btn = button(text("+").size(14))
            .padding([8, 6])
            .style(theme::ghost_btn(theme::MUTED))
            .on_press(AppMsg::AddToQueue(item.clone()));

        let add_pl_btn = button(text("+PL").size(10))
            .padding([8, 5])
            .style(theme::ghost_btn(theme::MUTED))
            .on_press(AppMsg::OpenAddToPlaylist(item.clone()));

        let mut action_row = row![row_btn, like_btn, queue_btn, add_pl_btn]
            .height(ROW_HEIGHT)
            .spacing(2)
            .align_y(Alignment::Center);

        if let Some(pl_id) = remove_from_playlist.as_deref() {
            action_row = action_row.push(
                button(text("×").size(14))
                    .padding([8, 6])
                    .style(theme::ghost_btn(theme::MUTED))
                    .on_press(AppMsg::RemoveItemFromLocalPlaylist(
                        pl_id.to_owned(),
                        item.id().to_owned(),
                    )),
            );
        }

        action_row = action_row.push(
            text(format_duration(item.duration_secs()))
                .size(12)
                .color(theme::MUTED)
                .width(44),
        );

        col = col.push(action_row);
    }

    if last < items.len() {
        col = col.push(Space::new().height((items.len() - last) as f32 * ROW_HEIGHT));
    }
    col
}

/// Wraps the main content column in the standardized scrollable viewport tracking `scroll_y`.
pub fn wrap_main_scroll<'a>(col: Column<'a, AppMsg>) -> Element<'a, AppMsg> {
    scrollable(col.padding(iced::Padding {
        top: 8.0,
        right: 14.0,
        bottom: 18.0,
        left: 14.0,
    }))
    .id("main_content")
    .height(Length::Fill)
    .style(theme::dark_scrollable)
    .on_scroll(|vp| AppMsg::Scrolled(vp.absolute_offset().y))
    .into()
}

fn visible_range(scroll_y: f32, head_height: f32, viewport_h: f32, len: usize) -> (usize, usize) {
    if len == 0 {
        return (0, 0);
    }
    let first = (((scroll_y - head_height) / ROW_HEIGHT).floor().max(0.0) as usize)
        .saturating_sub(3)
        .min(len);
    let visible_count = (viewport_h / ROW_HEIGHT).ceil().max(1.0) as usize + 8;
    let last = (first + visible_count).min(len);
    (first, last)
}

fn index_cell<'a>(idx: usize, is_cur: bool) -> Element<'a, AppMsg> {
    text(if is_cur {
        "▶".to_owned()
    } else {
        format!("{}", idx + 1)
    })
    .size(13)
    .color(if is_cur { theme::GREEN } else { theme::MUTED })
    .width(24)
    .into()
}

fn title_artist_cell<'a>(
    title: &str,
    artist: &str,
    is_cur: bool,
    tile_bg: Color,
) -> Element<'a, AppMsg> {
    let initial = title
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "♪".into());

    let mini_tile = container(text(initial).size(12).color(theme::TEXT))
        .width(34)
        .height(34)
        .center_x(34)
        .center_y(34)
        .style(theme::cover_badge_style(tile_bg));

    let text_col = column![
        container(
            text(title.to_owned())
                .size(13)
                .color(if is_cur { theme::GREEN } else { theme::TEXT })
                .wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
        container(
            text(artist.to_owned())
                .size(11)
                .color(theme::MUTED)
                .wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(2)
    .width(Length::Fill);

    row![mini_tile, text_col]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(5))
        .into()
}

fn muted_cell<'a>(label: &str, portion: u16) -> Element<'a, AppMsg> {
    container(
        text(label.to_owned())
            .size(12)
            .color(theme::MUTED)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::FillPortion(portion))
    .clip(true)
    .into()
}

/// Deterministically derives a pleasant dark Spotify-card color from a track/playlist name.
pub fn badge_color_for(name: &str) -> Color {
    const PALETTE: &[(u8, u8, u8)] = &[
        (30, 81, 56),
        (56, 48, 107),
        (29, 78, 95),
        (109, 46, 70),
        (84, 67, 42),
        (42, 74, 102),
    ];
    let hash = name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_add(b as usize));
    let (r, g, b) = PALETTE[hash % PALETTE.len()];
    Color::from_rgb8(r, g, b)
}
