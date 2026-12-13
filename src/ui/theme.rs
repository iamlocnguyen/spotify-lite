//! Spotify Web (`open.spotify.com`) color palette, typography/glyph helpers, and
//! `iced 0.14` styles tuned for zero-bloat `tiny-skia` CPU rendering (~26–30 MB RAM).

use iced::widget::{Space, button, column, container, scrollable, slider, text_input};
use iced::{Alignment, Background, Border, Color, Element, Font, Gradient, Radians, Theme, gradient};

/// Deep black outer canvas background (`#000000`).
pub const BG: Color = Color::from_rgb8(0x00, 0x00, 0x00);
/// Main panel charcoal surface (`#121212`).
pub const PANEL: Color = Color::from_rgb8(0x12, 0x12, 0x12);
/// Elevated card surface (`#181818`).
pub const CARD: Color = Color::from_rgb8(0x18, 0x18, 0x18);
/// Elevated pill/icon surface (`#1F1F1F`).
pub const ELEVATED: Color = Color::from_rgb8(0x1F, 0x1F, 0x1F);
/// Spotify Web pill search surface (`#242424`).
pub const SEARCH_BG: Color = Color::from_rgb8(0x24, 0x24, 0x24);
/// Interactive hover surface (`#282828`).
pub const HOVER: Color = Color::from_rgb8(0x28, 0x28, 0x28);
/// Active/selected row surface (`#333333`).
pub const ACTIVE: Color = Color::from_rgb8(0x33, 0x33, 0x33);
/// Subtle outline border (`#3E3E3E`).
pub const BORDER_SUBTLE: Color = Color::from_rgb8(0x3E, 0x3E, 0x3E);
/// Signature Spotify green accent (`#1DB954`).
pub const GREEN: Color = Color::from_rgb8(0x1D, 0xB9, 0x54);
/// Brighter hover green (`#1ED760`).
pub const GREEN_HOVER: Color = Color::from_rgb8(0x1E, 0xD7, 0x60);
/// Primary white text (`#FFFFFF`).
pub const TEXT: Color = Color::WHITE;
/// Secondary muted text (`#B3B3B3`).
pub const MUTED: Color = Color::from_rgb8(0xB3, 0xB3, 0xB3);
/// Error accent red.
pub const ERR_RED: Color = Color::from_rgb8(0xEF, 0x44, 0x44);
/// Warning accent amber.
pub const WARN_AMBER: Color = Color::from_rgb8(0xF5, 0x9E, 0x0B);

/// Built-in Windows vector glyph font (`Segoe MDL2 Assets`) for crisp playback & nav icons.
pub const ICONS: Font = Font::with_name("Segoe MDL2 Assets");

/// Rounded panel container style (`radius: 8px`).
pub fn panel_style(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Modal/drawer container style with subtle border highlight (`radius: 10px`).
pub fn modal_panel_style() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(CARD)),
        text_color: Some(TEXT),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

/// Translucent dark scrim backdrop behind modal/overlay panels.
pub fn scrim_style() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba8(0, 0, 0, 0.72))),
        ..Default::default()
    }
}

/// Spotify Web (`accounts.spotify.com`) full-page vertical dark gradient (`#262626` -> `#000000`).
pub fn login_page_gradient() -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let lin = gradient::Linear::new(Radians(std::f32::consts::PI))
            .add_stop(0.0, Color::from_rgb8(0x24, 0x24, 0x24))
            .add_stop(0.45, Color::from_rgb8(0x0D, 0x0D, 0x0D))
            .add_stop(1.0, BG);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(lin))),
            text_color: Some(TEXT),
            ..Default::default()
        }
    }
}

/// Pure-container Spotify Web login card (`#121212`, `radius: 12px`, subtle `#282828` border).
pub fn login_card_style() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(PANEL)),
        text_color: Some(TEXT),
        border: Border {
            color: Color::from_rgb8(0x28, 0x28, 0x28),
            width: 1.0,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}

/// Pure-vector Spotify circular disc emblem with 3 curved-feel dark soundwave bars
/// (zero bitmap/image overhead, razor-sharp under `tiny-skia`).
pub fn spotify_logo<'a, M: 'a>(size: f32) -> Element<'a, M> {
    let radius = size * 0.5;
    let bar_h = (size * 0.085).max(2.0);
    let gap = (size * 0.075).max(1.8);
    let bar_style = move |_: &Theme| container::Style {
        background: Some(Background::Color(PANEL)),
        border: Border {
            radius: (bar_h * 0.5).into(),
            ..Default::default()
        },
        ..Default::default()
    };

    let bars = column![
        container(Space::new())
            .width(size * 0.54)
            .height(bar_h)
            .style(bar_style),
        container(Space::new())
            .width(size * 0.44)
            .height(bar_h)
            .style(bar_style),
        container(Space::new())
            .width(size * 0.34)
            .height(bar_h)
            .style(bar_style),
    ]
    .spacing(gap)
    .align_x(Alignment::Center);

    container(bars)
        .width(size)
        .height(size)
        .center_x(size)
        .center_y(size)
        .style(move |_| container::Style {
            background: Some(Background::Color(GREEN)),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// Spotify Web outlined pill button (`1px solid #727272`, `#FFFFFF` border on hover, `radius: 24px`).
pub fn outlined_pill_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let border_color = match status {
        button::Status::Hovered => TEXT,
        button::Status::Disabled => ACTIVE,
        _ => Color::from_rgb8(0x72, 0x72, 0x72),
    };
    let bg = match status {
        button::Status::Hovered => Color::from_rgb8(0x1C, 0x1C, 0x1C),
        _ => Color::TRANSPARENT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            MUTED
        } else {
            TEXT
        },
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 24.0.into(),
        },
        ..Default::default()
    }
}

/// Full-width Spotify Web green CTA pill (`#1DB954`, `radius: 24px`).
pub fn spotify_cta_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => GREEN_HOVER,
        button::Status::Disabled => HOVER,
        _ => GREEN,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: BG,
        border: Border {
            radius: 24.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Top-to-bottom Spotify Hero gradient fading smoothly into [`PANEL`] (`#121212`).
pub fn hero_gradient(top_color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let lin = gradient::Linear::new(Radians(std::f32::consts::PI))
            .add_stop(0.0, top_color)
            .add_stop(1.0, PANEL);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(lin))),
            text_color: Some(TEXT),
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Square stylized cover-art badge (pure vector/color, zero image decoding overhead).
pub fn cover_badge_style(bg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        text_color: Some(TEXT),
        border: Border {
            radius: 6.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Spotify Web pill Search bar container (`#242424`, radius `22px`, subtle border).
pub fn search_pill_container() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(SEARCH_BG)),
        text_color: Some(TEXT),
        border: Border {
            color: Color::from_rgb8(0x30, 0x30, 0x30),
            width: 1.0,
            radius: 22.0.into(),
        },
        ..Default::default()
    }
}

/// Transparent `text_input` inside the Spotify Web pill search bar.
pub fn pill_search_input(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: MUTED,
        placeholder: MUTED,
        value: TEXT,
        selection: Color::from_rgba8(0x1D, 0xB9, 0x54, 0.40),
    }
}

/// Dark rounded `text_input` for modals and in-list filter boxes.
pub fn dark_text_input(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let border_color = match status {
        text_input::Status::Focused { .. } => TEXT,
        text_input::Status::Hovered => MUTED,
        _ => BORDER_SUBTLE,
    };
    text_input::Style {
        background: Background::Color(SEARCH_BG),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 6.0.into(),
        },
        icon: MUTED,
        placeholder: MUTED,
        value: TEXT,
        selection: Color::from_rgba8(0x1D, 0xB9, 0x54, 0.40),
    }
}

/// Primary Spotify pill button (`#1DB954`, black label).
pub fn green_pill_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => GREEN_HOVER,
        button::Status::Disabled => HOVER,
        _ => GREEN,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: BG,
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Signature Spotify Web white pill button (`#FFFFFF` bg, `#000000` text) for Login / CTA.
pub fn white_pill_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let shade = match status {
        button::Status::Hovered => 0.92,
        button::Status::Disabled => 0.45,
        _ => 1.0,
    };
    button::Style {
        background: Some(Background::Color(Color::from_rgb(shade, shade, shade))),
        text_color: BG,
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Secondary dark pill button (`#242424` / `#282828` hover).
pub fn dark_pill_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => ACTIVE,
        button::Status::Disabled => PANEL,
        _ => HOVER,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            MUTED
        } else {
            TEXT
        },
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Danger pill button for destructive actions like deleting a local playlist.
pub fn danger_pill_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb8(0xDC, 0x26, 0x26),
        _ => Color::from_rgb8(0x7F, 0x1D, 0x1D),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT,
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Spotify Web filter chip (`#FFFFFF` solid when active, `#232323` when inactive).
pub fn chip_btn(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, fg) = if active {
            (TEXT, BG)
        } else if matches!(status, button::Status::Hovered) {
            (ACTIVE, TEXT)
        } else {
            (Color::from_rgb8(0x23, 0x23, 0x23), TEXT)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                radius: 16.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Circular dark icon button used for Back/Forward (`<` `>`), Home circle, and `+`.
pub fn circle_icon_btn(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Disabled => PANEL,
            button::Status::Hovered => HOVER,
            _ if active => ACTIVE,
            _ => ELEVATED,
        };
        let fg = match status {
            button::Status::Disabled => Color::from_rgb8(0x5A, 0x5A, 0x5A),
            _ if active => TEXT,
            button::Status::Hovered => TEXT,
            _ => MUTED,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                radius: 20.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Large circular Spotify green Play All button (`48×48`, radius `24px`).
pub fn large_green_play_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => GREEN_HOVER,
        button::Status::Disabled => HOVER,
        _ => GREEN,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: BG,
        border: Border {
            radius: 24.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Sidebar navigation item button style.
pub fn nav_btn(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            HOVER
        } else if matches!(status, button::Status::Hovered) {
            CARD
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active || matches!(status, button::Status::Hovered) {
                TEXT
            } else {
                MUTED
            },
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Spotify Web shelf card button (`#181818`, `#282828` hover, radius `8px`).
pub fn card_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => HOVER,
        _ => CARD,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Spotify Web Home quick-access horizontal card (`#222222`, `#333333` hover, radius `6px`).
pub fn quick_card_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => ACTIVE,
        _ => Color::from_rgb8(0x22, 0x22, 0x22),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT,
        border: Border {
            radius: 6.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Track table row button style (subtle `#282828` hover, green text when actively playing).
pub fn row_btn(is_playing: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered => HOVER,
            _ if is_playing => CARD,
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if is_playing { GREEN } else { TEXT },
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Spotify Desktop circular white Play/Pause button (`36×36`, radius `18px`).
pub fn circular_play_btn(_theme: &Theme, status: button::Status) -> button::Style {
    let shade = match status {
        button::Status::Hovered => 0.90,
        button::Status::Disabled => 0.45,
        _ => 1.0,
    };
    button::Style {
        background: Some(Background::Color(Color::from_rgb(shade, shade, shade))),
        text_color: BG,
        border: Border {
            radius: 18.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Transparent icon/link button.
pub fn ghost_btn(base_color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: if matches!(status, button::Status::Hovered) {
            TEXT
        } else {
            base_color
        },
        ..Default::default()
    }
}

/// Spotify-style green-filled progress/volume slider (`4px` rail, crisp white knob).
pub fn green_slider(_theme: &Theme, status: slider::Status) -> slider::Style {
    let active_bar = if matches!(status, slider::Status::Hovered | slider::Status::Dragged) {
        GREEN
    } else {
        TEXT
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(active_bar), Background::Color(ACTIVE)),
            width: 4.0,
            border: Border {
                radius: 2.0.into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 5.5 },
            background: Background::Color(TEXT),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// Thin dark Spotify Web scrollbar style (`#5A5A5A` thumb on transparent track).
pub fn dark_scrollable(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let thumb_color = match status {
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        }
        | scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged: true,
            ..
        } => Color::from_rgb8(0x8A, 0x8A, 0x8A),
        scrollable::Status::Hovered { .. } => Color::from_rgb8(0x5E, 0x5E, 0x5E),
        _ => Color::from_rgb8(0x3D, 0x3D, 0x3D),
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(thumb_color),
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(ELEVATED),
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            shadow: Default::default(),
            icon: TEXT,
        },
    }
}
