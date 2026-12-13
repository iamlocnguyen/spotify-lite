//! Fixed Spotify Web bottom player bar (`#000000`, `82px` height) with Shuffle,
//! Prev, Circular White Play/Pause, Next, Repeat (Off/All/One), `on_release` seek,
//! Queue drawer toggle, and clickable Mute/Unmute + volume slider.

use iced::widget::{Space, button, column, container, row, slider, text};
use iced::{Alignment, Element, Length};

use crate::app::{AppMsg, PlayerApp};
use crate::domain::{PlayableItem, RepeatMode, format_duration};
use crate::ui::theme;
use crate::ui::track_table::badge_color_for;

/// Renders the fixed bottom Spotify Web playback bar.
pub fn view<'a>(app: &'a PlayerApp, window_width: f32) -> Element<'a, AppMsg> {
    let compact = window_width < 780.0;
    let vol_w = if compact {
        64.0
    } else if window_width < 1040.0 {
        86.0
    } else {
        110.0
    };

    // 1. Left: Now Playing + ♥ + +PL + optional "Đổi bản" / "Spotify ↗"
    let left: Element<'a, AppMsg> = match &app.now_playing_item {
        Some(item) => {
            let title = item.title();
            let artist = if app.loading_track {
                "Đang tải âm thanh...".to_owned()
            } else {
                item.artist_display()
            };
            let initial = title
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "♪".into());
            let tile = container(text(initial).size(16).color(theme::TEXT))
                .width(50)
                .height(50)
                .center_x(50)
                .center_y(50)
                .style(theme::cover_badge_style(badge_color_for(title)));

            let mut meta = column![
                container(
                    text(title.to_owned())
                        .size(13)
                        .color(theme::TEXT)
                        .wrapping(text::Wrapping::None)
                )
                .width(Length::Fill)
                .clip(true),
                container(
                    text(artist)
                        .size(11)
                        .color(theme::MUTED)
                        .wrapping(text::Wrapping::None)
                )
                .width(Length::Fill)
                .clip(true),
            ]
            .spacing(2)
            .width(Length::Fill);

            if let PlayableItem::Spotify(sp) = item {
                let mut action_row = row![
                    button(text("Đổi bản").size(10).color(theme::MUTED))
                        .padding([1, 4])
                        .style(theme::ghost_btn(theme::MUTED))
                        .on_press(AppMsg::OpenCandidatePicker(sp.clone())),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                if let Some(ext) = sp.external_url.as_deref()
                    && !compact
                {
                    action_row = action_row.push(
                        button(text("Spotify ↗").size(10).color(theme::GREEN))
                            .padding([1, 4])
                            .style(theme::ghost_btn(theme::GREEN))
                            .on_press(AppMsg::OpenExternalUrl(ext.to_owned())),
                    );
                }
                meta = meta.push(action_row);
            }

            let like_elem: Element<'a, AppMsg> = match item {
                PlayableItem::Local(t) => {
                    let liked = app.library.is_liked(&t.id);
                    button(text(if liked { "♥" } else { "♡" }).size(15))
                        .padding([4, 6])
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
                    button(text(if liked { "♥" } else { "♡" }).size(15))
                        .padding([4, 6])
                        .style(theme::ghost_btn(if liked {
                            theme::GREEN
                        } else {
                            theme::MUTED
                        }))
                        .on_press(AppMsg::ToggleLikeSpotify(sp.clone()))
                        .into()
                }
            };

            let add_pl_btn = button(text("+PL").size(10))
                .padding([4, 5])
                .style(theme::ghost_btn(theme::MUTED))
                .on_press(AppMsg::OpenAddToPlaylist(item.clone()));

            row![tile, meta, like_elem, add_pl_btn]
                .spacing(8)
                .align_y(Alignment::Center)
                .width(Length::FillPortion(3))
                .into()
        }
        None => {
            let sub = if app.is_logged_in() {
                "Chọn một bài hát để phát"
            } else {
                "Đăng nhập Spotify để nghe nhạc"
            };
            row![
                container(text("♫").size(17).color(theme::MUTED))
                    .width(50)
                    .height(50)
                    .center_x(50)
                    .center_y(50)
                    .style(theme::cover_badge_style(theme::CARD)),
                column![
                    text("Chưa phát bài nào").size(13).color(theme::MUTED),
                    text(sub).size(11).color(theme::MUTED),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::FillPortion(3))
            .into()
        }
    };

    // 2. Center: Shuffle + Prev + Circular White Play/Pause + Next + Repeat, and Seek slider
    let has_track = app.now_playing_item.is_some();

    let shuffle_color = if app.shuffle {
        theme::GREEN
    } else {
        theme::MUTED
    };
    let shuffle_btn = button(
        text("\u{E8B1}")
            .font(theme::ICONS)
            .size(14)
            .color(shuffle_color),
    )
    .padding([6, 8])
    .style(theme::ghost_btn(shuffle_color))
    .on_press(AppMsg::ToggleShuffle);

    let mut prev = button(
        text("\u{E892}")
            .font(theme::ICONS)
            .size(15)
            .color(theme::MUTED),
    )
    .padding([6, 8])
    .style(theme::ghost_btn(theme::MUTED));

    let play_glyph = if app.is_playing {
        "\u{E769}"
    } else {
        "\u{E768}"
    };
    let mut play = button(
        container(text(play_glyph).font(theme::ICONS).size(15).color(theme::BG))
            .width(36)
            .height(36)
            .center_x(36)
            .center_y(36),
    )
    .width(36)
    .height(36)
    .padding(0)
    .style(theme::circular_play_btn);

    let mut next = button(
        text("\u{E893}")
            .font(theme::ICONS)
            .size(15)
            .color(theme::MUTED),
    )
    .padding([6, 8])
    .style(theme::ghost_btn(theme::MUTED));

    if has_track || !app.is_logged_in() {
        play = play.on_press(AppMsg::TogglePause);
    }
    if has_track {
        prev = prev.on_press(AppMsg::PrevTrack);
        next = next.on_press(AppMsg::NextTrack);
    }

    let (repeat_glyph, repeat_color) = match app.repeat {
        RepeatMode::Off => ("\u{E8EE}", theme::MUTED),
        RepeatMode::All => ("\u{E8EE}", theme::GREEN),
        RepeatMode::One => ("\u{E8ED}", theme::GREEN),
    };
    let repeat_btn = button(
        text(repeat_glyph)
            .font(theme::ICONS)
            .size(14)
            .color(repeat_color),
    )
    .padding([6, 8])
    .style(theme::ghost_btn(repeat_color))
    .on_press(AppMsg::CycleRepeat);

    let pos = app.seek_preview.unwrap_or(app.position_secs as f32);
    let max_s = app.duration_secs.max(1) as f32;
    let cur_s = pos.clamp(0.0, max_s);

    let controls = row![shuffle_btn, prev, play, next, repeat_btn]
        .spacing(10)
        .align_y(Alignment::Center);

    let progress = row![
        text(format_duration(cur_s.round() as u64))
            .size(11)
            .color(theme::MUTED)
            .width(36),
        slider(0.0..=max_s, cur_s, AppMsg::SeekPreview)
            .step(1.0_f32)
            .on_release(AppMsg::SeekCommit)
            .style(theme::green_slider)
            .width(Length::Fill),
        text(format_duration(app.duration_secs))
            .size(11)
            .color(theme::MUTED)
            .width(36),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let center = column![controls, progress]
        .spacing(4)
        .align_x(Alignment::Center)
        .width(Length::FillPortion(4));

    // 3. Right: Queue drawer toggle + Mute/Unmute icon + Volume slider + %
    let queue_color = if app.show_queue {
        theme::GREEN
    } else {
        theme::MUTED
    };
    let queue_btn = button(
        text("\u{E90B}")
            .font(theme::ICONS)
            .size(15)
            .color(queue_color),
    )
    .padding([6, 8])
    .style(theme::ghost_btn(queue_color))
    .on_press(AppMsg::ToggleQueue);

    let vol_pct = (app.volume * 100.0).round() as u32;
    let vol_glyph = if app.volume <= 0.001 {
        "\u{E74F}"
    } else {
        "\u{E767}"
    };
    let mute_btn = button(
        text(vol_glyph)
            .font(theme::ICONS)
            .size(15)
            .color(if app.volume <= 0.001 {
                theme::WARN_AMBER
            } else {
                theme::MUTED
            }),
    )
    .padding([6, 6])
    .style(theme::ghost_btn(theme::MUTED))
    .on_press(AppMsg::ToggleMute);

    let mut right_row = row![
        Space::new().width(Length::Fill),
        queue_btn,
        mute_btn,
        slider(0.0..=1.0, app.volume, AppMsg::VolumeChanged)
            .step(0.02_f32)
            .width(vol_w)
            .style(theme::green_slider),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if !compact {
        right_row = right_row.push(
            text(format!("{vol_pct}%"))
                .size(11)
                .color(theme::MUTED)
                .width(32),
        );
    }

    let right = right_row.width(Length::FillPortion(3));

    container(
        row![left, center, right]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .height(82)
    .padding([6, 12])
    .width(Length::Fill)
    .style(theme::panel_style(theme::BG))
    .into()
}
