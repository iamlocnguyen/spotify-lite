//! Spotify Web right-hand Queue Drawer (`Danh sách chờ`):
//! displays the currently playing track and upcoming queue items (respecting
//! active Shuffle traversal), with click-to-jump, remove, and clear-upcoming actions.

use iced::widget::{Column, Space, button, column, container, row, rule, scrollable, text};
use iced::{Alignment, Element, Length};

use crate::app::{AppMsg, PlayerApp};
use crate::domain::format_duration;
use crate::ui::theme;
use crate::ui::track_table::badge_color_for;

/// Renders the right-hand Queue Drawer (`280px` docked or overlay panel).
pub fn view<'a>(app: &'a PlayerApp, width: f32) -> Element<'a, AppMsg> {
    let header = row![
        text("Danh sách chờ").size(14).color(theme::TEXT),
        Space::new().width(Length::Fill),
        button(text("×").size(16).color(theme::MUTED))
            .padding([2, 8])
            .style(theme::ghost_btn(theme::MUTED))
            .on_press(AppMsg::ToggleQueue),
    ]
    .align_y(Alignment::Center);

    let mut body = Column::new().spacing(10);

    // 1. Currently playing item
    body = body.push(text("Đang phát").size(12).color(theme::MUTED));
    if let Some((cur_idx, item)) = app
        .spotify_queue_idx
        .and_then(|i| app.spotify_queue.get(i).map(|t| (i, t)))
    {
        body = body.push(queue_row(item, cur_idx, true));
    } else if let Some(item) = &app.now_playing_item {
        body = body.push(queue_row(item, 0, true));
    } else {
        body = body.push(
            container(
                text("Chưa có bài hát nào đang phát.")
                    .size(12)
                    .color(theme::MUTED),
            )
            .padding([8, 4]),
        );
    }

    body = body.push(rule::horizontal(1));

    // 2. Upcoming queue indices (respecting shuffle traversal order if active)
    let upcoming = app.upcoming_queue_indices();
    let mut next_header = row![
        text(format!("Tiếp theo ({})", upcoming.len()))
            .size(12)
            .color(theme::MUTED),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);
    if !upcoming.is_empty() {
        next_header = next_header.push(
            button(text("Xoá chờ").size(11).color(theme::MUTED))
                .padding([3, 8])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::ClearUpcomingQueue),
        );
    }
    body = body.push(next_header);

    if upcoming.is_empty() {
        body = body.push(
            container(
                text("Hàng đợi trống. Bấm '+' ở bài hát bất kỳ để thêm vào hàng đợi.")
                    .size(12)
                    .color(theme::MUTED),
            )
            .padding([8, 4]),
        );
    } else {
        for q_idx in upcoming {
            if let Some(item) = app.spotify_queue.get(q_idx) {
                body = body.push(queue_row(item, q_idx, false));
            }
        }
    }

    container(
        column![
            header,
            scrollable(body)
                .height(Length::Fill)
                .style(theme::dark_scrollable),
        ]
        .spacing(10)
        .padding(12)
        .height(Length::Fill),
    )
    .width(width)
    .height(Length::Fill)
    .style(theme::panel_style(theme::PANEL))
    .into()
}

fn queue_row<'a>(
    item: &'a crate::domain::PlayableItem,
    queue_idx: usize,
    is_current: bool,
) -> Element<'a, AppMsg> {
    let title = item.title();
    let initial = title
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "♪".into());

    let tile = container(text(initial).size(12).color(theme::TEXT))
        .width(34)
        .height(34)
        .center_x(34)
        .center_y(34)
        .style(theme::cover_badge_style(badge_color_for(title)));

    let info = column![
        container(
            text(title.to_owned())
                .size(12)
                .color(if is_current { theme::GREEN } else { theme::TEXT })
                .wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
        container(
            text(format!(
                "{} • {}",
                item.artist_display(),
                format_duration(item.duration_secs())
            ))
            .size(10)
            .color(theme::MUTED)
            .wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(2)
    .width(Length::Fill);

    let play_btn = button(
        row![tile, info]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([5, 6])
    .width(Length::Fill)
    .style(theme::row_btn(is_current))
    .on_press(AppMsg::JumpQueueIndex(queue_idx));

    if is_current {
        play_btn.into()
    } else {
        let rm_btn = button(text("×").size(13))
            .padding([6, 6])
            .style(theme::ghost_btn(theme::MUTED))
            .on_press(AppMsg::RemoveFromQueue(queue_idx));
        row![play_btn, rm_btn]
            .spacing(2)
            .align_y(Alignment::Center)
            .into()
    }
}
