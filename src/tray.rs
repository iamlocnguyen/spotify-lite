//! Native Windows System Tray icon and right-click menu for `Spotify Lite`.
//!
//! Must be created on the main thread owning `iced`/`winit`'s Win32 message
//! pump so tray click and context-menu messages are dispatched automatically.

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::error::AppError;

/// User actions received from the Windows System Tray icon or context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    TogglePause,
    NextTrack,
    Quit,
}

/// Owns the active Win32 `TrayIcon` and maps menu/click events to [`TrayAction`].
///
/// Dropping this handle automatically removes the icon from the System Tray.
pub struct TrayHandle {
    _tray: TrayIcon,
    show_id: MenuId,
    play_id: MenuId,
    next_id: MenuId,
    quit_id: MenuId,
}

impl TrayHandle {
    /// Creates the System Tray icon with a Spotify-green icon and 4-item menu.
    ///
    /// # Errors
    /// Returns [`AppError::Provider`] if the OS tray shell is unavailable.
    pub fn new() -> Result<Self, AppError> {
        let menu = Menu::new();
        let show_item = MenuItem::new("Mở Spotify Lite", true, None);
        let play_item = MenuItem::new("Phát / Tạm dừng", true, None);
        let next_item = MenuItem::new("Bài tiếp theo", true, None);
        let sep = PredefinedMenuItem::separator();
        let quit_item = MenuItem::new("Thoát hẳn", true, None);

        menu.append_items(&[&show_item, &play_item, &next_item, &sep, &quit_item])
            .map_err(|e| AppError::Provider(format!("tray menu error: {e}")))?;

        let (rgba, w, h) = build_spotify_green_rgba();
        let icon = Icon::from_rgba(rgba, w, h)
            .map_err(|e| AppError::Provider(format!("tray icon error: {e}")))?;

        let tray = TrayIconBuilder::new()
            .with_tooltip("Spotify Lite — Đang chạy ngầm")
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .build()
            .map_err(|e| AppError::Provider(format!("tray init error: {e}")))?;

        Ok(Self {
            _tray: tray,
            show_id: show_item.id().clone(),
            play_id: play_item.id().clone(),
            next_id: next_item.id().clone(),
            quit_id: quit_item.id().clone(),
        })
    }

    /// Drains all pending tray clicks and menu selections without blocking.
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.show_id {
                actions.push(TrayAction::ShowWindow);
            } else if ev.id == self.play_id {
                actions.push(TrayAction::TogglePause);
            } else if ev.id == self.next_id {
                actions.push(TrayAction::NextTrack);
            } else if ev.id == self.quit_id {
                actions.push(TrayAction::Quit);
            }
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            match ev {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    actions.push(TrayAction::ShowWindow);
                }
                _ => {}
            }
        }

        actions
    }
}

/// Generates a crisp `size × size` RGBA Spotify-green circle icon with 3 dark
/// soundwave arcs and anti-aliased edge so both System Tray (32×32) and Desktop
/// `.ico` (16/32/48/256) need no external icon asset when cloned.
pub fn build_spotify_green_rgba_sized(size: u32) -> (Vec<u8>, u32, u32) {
    let size = size.clamp(16, 256);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) * 0.5;
    let radius = size as f32 * 0.453_125;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > radius + 0.75 {
                continue;
            }
            // Smooth 1.5 px anti-aliasing ramp on outer circle boundary.
            let alpha_f = ((radius + 0.75 - dist) / 1.5).clamp(0.0, 1.0);
            let alpha = (alpha_f * 255.0).round() as u8;
            if alpha == 0 {
                continue;
            }

            // Three curved soundwave bars inside the Spotify green disc
            let norm_x = dx / radius;
            let wave_curve = -0.14 * norm_x * norm_x;
            let is_bar = norm_x.abs() < 0.56
                && ((dy / radius - (-0.28 - wave_curve)).abs() < 0.085
                    || (dy / radius - (0.02 - wave_curve)).abs() < 0.075
                    || (dy / radius - (0.30 - wave_curve)).abs() < 0.065);

            let idx = ((y * size + x) * 4) as usize;
            if is_bar {
                rgba[idx] = 16;
                rgba[idx + 1] = 18;
                rgba[idx + 2] = 20;
                rgba[idx + 3] = alpha;
            } else {
                // Spotify green #1DB954
                rgba[idx] = 29;
                rgba[idx + 1] = 185;
                rgba[idx + 2] = 84;
                rgba[idx + 3] = alpha;
            }
        }
    }

    (rgba, size, size)
}

/// Generates a crisp 32×32 RGBA Spotify-green circle icon for the System Tray.
pub fn build_spotify_green_rgba() -> (Vec<u8>, u32, u32) {
    build_spotify_green_rgba_sized(32)
}
