//! Responsive 4-zone Spotify Web (`open.spotify.com`) UI layout:
//! Global Top Bar + [Library Sidebar | Main Content | Optional Queue Drawer] + Player Bar,
//! plus `stack` overlays for narrow-window Queue Drawer and isolated modals.

pub mod main_view;
pub mod player_bar;
pub mod queue_panel;
pub mod sidebar;
pub mod theme;
pub mod top_bar;
pub mod track_table;

use iced::widget::{Space, column, container, mouse_area, responsive, row, stack};
use iced::{Element, Length, Size};

use crate::app::{AppMsg, PlayerApp};

/// Renders the dedicated Spotify Login gate while unauthenticated, or the responsive
/// 4-zone Spotify Web layout once logged in (`~26–30 MB` RAM with `tiny-skia`).
pub fn view(app: &PlayerApp) -> Element<'_, AppMsg> {
    if !app.is_logged_in() {
        return main_view::view_fullscreen_login_gate(app);
    }

    responsive(move |size| {
        let top_h = 50.0;
        let player_h = 82.0;
        let body_h = (size.height - top_h - player_h - 32.0).max(180.0);

        let side_w = if size.width < 760.0 || app.sidebar_collapsed {
            72.0
        } else if size.width < 1060.0 {
            204.0
        } else {
            240.0
        };

        let show_docked_queue = app.show_queue && size.width >= 900.0;
        let queue_w = if show_docked_queue { 280.0 } else { 0.0 };
        let gaps = if show_docked_queue { 32.0 } else { 24.0 };
        let main_size = Size::new((size.width - side_w - queue_w - gaps).max(240.0), body_h);

        let mut mid = row![
            sidebar::view(app, side_w),
            main_view::view(app, main_size),
        ]
        .spacing(8)
        .height(Length::Fill);

        if show_docked_queue {
            mid = mid.push(queue_panel::view(app, 280.0));
        }

        let shell = container(
            column![
                top_bar::view(app, size.width),
                mid,
                player_bar::view(app, size.width),
            ]
            .spacing(8),
        )
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::panel_style(theme::BG));

        let mut layers: Vec<Element<'_, AppMsg>> = vec![shell.into()];

        // Narrow window (<900px): render Queue Drawer as a right-aligned overlay over a scrim
        if app.show_queue && size.width < 900.0 {
            let drawer = mouse_area(queue_panel::view(app, 280.0));
            let scrim = mouse_area(
                container(
                    row![Space::new().width(Length::Fill), drawer]
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(8)
                .style(theme::scrim_style()),
            )
            .on_press(AppMsg::ToggleQueue);
            layers.push(scrim.into());
        }

        if let Some(modal) = main_view::view_modal_overlay(app) {
            layers.push(modal);
        }

        if layers.len() == 1 {
            layers.pop().unwrap()
        } else {
            stack(layers).width(Length::Fill).height(Length::Fill).into()
        }
    })
    .into()
}
