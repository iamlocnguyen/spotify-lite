//! Spotify Web (`open.spotify.com`) Global Top Bar (`56px` height):
//! Brand disc, `<` `>` Back/Forward navigation, Home circle, centered pill Search
//! with clear `×` button, engine/setup controls, and white-pill Account badge.

use iced::widget::{Space, button, container, row, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{AppMsg, PlayerApp};
use crate::auth::AuthStatus;
use crate::domain::ActiveTab;
use crate::ui::theme;

/// Renders the full-width Spotify Web top navigation and search header.
pub fn view<'a>(app: &'a PlayerApp, width: f32) -> Element<'a, AppMsg> {
    let compact = width < 820.0;
    let very_compact = width < 720.0;

    // 1. Left: Spotify green disc + Back / Forward history circles
    let brand = row![theme::spotify_logo(30.0)].align_y(Alignment::Center);

    let mut back_btn = button(
        container(text("\u{E76B}").font(theme::ICONS).size(13))
            .width(32)
            .height(32)
            .center_x(32)
            .center_y(32),
    )
    .padding(0)
    .style(theme::circle_icon_btn(false));
    if app.nav.can_go_back() {
        back_btn = back_btn.on_press(AppMsg::GoBack);
    }

    let mut fwd_btn = button(
        container(text("\u{E76C}").font(theme::ICONS).size(13))
            .width(32)
            .height(32)
            .center_x(32)
            .center_y(32),
    )
    .padding(0)
    .style(theme::circle_icon_btn(false));
    if app.nav.can_go_forward() {
        fwd_btn = fwd_btn.on_press(AppMsg::GoForward);
    }

    let mut left_group = row![brand].spacing(8).align_y(Alignment::Center);
    if !very_compact {
        left_group = left_group.push(
            text("Spotify Lite")
                .size(14)
                .color(theme::TEXT)
                .wrapping(text::Wrapping::None),
        );
    }
    left_group = left_group.push(row![back_btn, fwd_btn].spacing(6).align_y(Alignment::Center));

    // 2. Center: Circular Home button + Pill Search bar (#242424)
    let on_home = app.tab == ActiveTab::Home;
    let home_btn = button(
        container(text("\u{E80F}").font(theme::ICONS).size(16))
            .width(38)
            .height(38)
            .center_x(38)
            .center_y(38),
    )
    .padding(0)
    .style(theme::circle_icon_btn(on_home))
    .on_press(AppMsg::NavigateHome);

    let search_placeholder = if app.is_logged_in() {
        "Bạn muốn phát nội dung gì? (Ctrl+K)"
    } else {
        "Đăng nhập Spotify để tìm & nghe nhạc..."
    };

    let search_input = text_input(search_placeholder, &app.query)
        .id("global_search")
        .on_input(AppMsg::QueryChanged)
        .on_submit(AppMsg::SubmitSearch)
        .style(theme::pill_search_input)
        .padding([7, 4])
        .size(13)
        .width(Length::Fill);

    let mut search_inner = row![
        text("\u{E721}")
            .font(theme::ICONS)
            .size(15)
            .color(theme::MUTED),
        search_input,
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if !app.query.is_empty() {
        search_inner = search_inner.push(
            button(text("×").size(16).color(theme::MUTED))
                .padding([2, 6])
                .style(theme::ghost_btn(theme::MUTED))
                .on_press(AppMsg::ClearSearch),
        );
    }

    let mut go_btn = button(
        text(if app.searching { "..." } else { "Tìm" }).size(12),
    )
    .padding([6, 12])
    .style(theme::green_pill_btn);
    if !app.searching {
        go_btn = go_btn.on_press(AppMsg::SubmitSearch);
    }
    search_inner = search_inner.push(go_btn);

    let search_pill = container(search_inner)
        .padding(iced::Padding {
            top: 2.0,
            right: 4.0,
            bottom: 2.0,
            left: 14.0,
        })
        .width(Length::Fill)
        .max_width(480)
        .style(theme::search_pill_container());

    let center_group = row![home_btn, search_pill]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    // 3. Right: yt-dlp / Setup + Spotify Account Pill (White pill when Guest)
    let mut right_group = row![].spacing(8).align_y(Alignment::Center);

    if !app.ytdlp_ready {
        let mut dl = button(
            text(if app.downloading_ytdlp {
                "Đang tải..."
            } else {
                "Tải yt-dlp"
            })
            .size(11),
        )
        .padding([7, 12])
        .style(theme::green_pill_btn);
        if !app.downloading_ytdlp && !app.installing_setup {
            dl = dl.on_press(AppMsg::DownloadYtDlp);
        }
        right_group = right_group.push(dl);
    } else if !compact {
        right_group = right_group.push(text("● Sẵn sàng").size(11).color(theme::GREEN));
    }

    if !compact {
        let mut setup_btn = button(
            text(if app.installing_setup {
                "Đang cài..."
            } else {
                "Cài đặt"
            })
            .size(11),
        )
        .padding([7, 12])
        .style(theme::dark_pill_btn);
        if !app.installing_setup && !app.downloading_ytdlp {
            setup_btn = setup_btn.on_press(AppMsg::RunSetup);
        }
        right_group = right_group.push(setup_btn);
    }

    let account_elem: Element<'a, AppMsg> = match &app.auth_status {
        AuthStatus::Guest => button(text("Đăng nhập").size(12))
            .padding([8, 16])
            .style(theme::white_pill_btn)
            .on_press(AppMsg::ClickLoginButton)
            .into(),
        AuthStatus::NeedsReauth => button(text("Đăng nhập lại").size(12).color(theme::BG))
            .padding([8, 14])
            .style(theme::white_pill_btn)
            .on_press(AppMsg::ClickLoginButton)
            .into(),
        AuthStatus::LoggingIn => row![
            text("Đang chờ...").size(11).color(theme::WARN_AMBER),
            button(text("Huỷ").size(11))
                .padding([6, 10])
                .style(theme::dark_pill_btn)
                .on_press(AppMsg::CancelLogin),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        AuthStatus::LoggedIn { display_name } => {
            let initial = display_name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "S".into());
            let avatar = container(text(initial).size(12).color(theme::BG))
                .width(26)
                .height(26)
                .center_x(26)
                .center_y(26)
                .style(theme::cover_badge_style(theme::GREEN));
            let badge = if compact {
                container(avatar).padding(2)
            } else {
                container(
                    row![
                        avatar,
                        text(display_name)
                            .size(12)
                            .color(theme::TEXT)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([3, 10])
            }
            .style(theme::panel_style(theme::ELEVATED));

            row![
                badge,
                button(text("Đăng xuất").size(11))
                    .padding([7, 12])
                    .style(theme::dark_pill_btn)
                    .on_press(AppMsg::LogoutSpotify),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        }
    };
    right_group = right_group.push(account_elem);

    container(
        row![
            left_group,
            Space::new().width(8),
            center_group,
            Space::new().width(8),
            right_group,
        ]
        .align_y(Alignment::Center),
    )
    .height(50)
    .padding([4, 6])
    .width(Length::Fill)
    .style(theme::panel_style(theme::BG))
    .into()
}
