//! Maps the Airglow interface designs
//! into Iced themes, typography helpers, and tactile milled-hardware surface & control styles.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::f32::consts::{FRAC_PI_2, PI};

use airglow_core::config::{DesignId, DesignPalette};
use iced::border::Radius;
use iced::gradient::Linear;
use iced::theme::Palette;
use iced::widget::{button, checkbox, container, scrollable, slider, text_input};
use iced::{Background, Border, Color, Element, Font, Gradient, Radians, Shadow, Theme, Vector, font};

/// 150-degree diagonal gradient angle (top-left -> bottom-right) for dimensional card surfaces.
const DIAG_150_RAD: f32 = 5.0 * PI / 6.0;

// Stable telemetry colours keep CPU and GPU distinguishable as the scene changes.
pub(crate) const AURORA_MINT: u32 = 0x8be8d0;
pub(crate) const AURORA_LILAC: u32 = 0xc9b8ff;

/// Extended design tokens beyond `DesignPalette` for Firefly & per-design craft.
#[derive(Debug, Clone, Copy)]
pub struct DesignTokens {
    pub design: DesignId,
    pub p: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub compact_density: bool,
    pub line_soft: u32,
    pub data_primary: u32,
    pub data_secondary: u32,
    pub pink_rose: u32,
    pub appbar_left: u32,
    pub appbar_mid: u32,
    pub appbar_right: u32,
    pub appbar_border: u32,
    pub primary_ink: u32,
    pub flat_surface: bool,
    pub pill_tabs: bool,
    pub pill_controls: bool,
    /// Tone-stepped, border-free surfaces (Nightlight): cards separate by luminance, not lines.
    pub borderless: bool,
    /// Frosted glass (Aurora): translucent panels over a glowing backdrop, hairline light edges.
    /// Always paired with `borderless` so every Nightlight hook also covers glass.
    pub glass: bool,
}

impl DesignTokens {
    pub fn for_appearance(
        design: DesignId,
        accent_override: Option<[u8; 3]>,
        compact_density: bool,
    ) -> Self {
        let p = design.palette();
        let mut tokens = match design {
            DesignId::Chapters => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0xc3d6e5,
                data_primary: 0x164bb3,
                data_secondary: 0xb4361b,
                pink_rose: 0x9a2857,
                appbar_left: p.ground,
                appbar_mid: p.ground,
                appbar_right: p.ground,
                appbar_border: 0xd3e0ee,
                primary_ink: 0xffffff,
                flat_surface: true,
                pill_tabs: false,
                pill_controls: false,
                borderless: true,
                glass: false,
            },
            DesignId::Aurora => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x2a2738,
                data_primary: AURORA_MINT,
                data_secondary: AURORA_LILAC,
                pink_rose: 0xff9cc8, // aurora rose
                appbar_left: 0x0b0a12,
                appbar_mid: 0x101116,
                appbar_right: 0x0b0a12,
                appbar_border: 0x1f1c2b,
                primary_ink: 0x160f2e,
                flat_surface: false,
                pill_tabs: false,
                pill_controls: false,
                borderless: true,
                glass: true,
            },
            DesignId::Nightlight => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x231f2d,
                data_primary: 0x8fe3c8,   // cool mint
                data_secondary: 0xc4b3f4, // lilac
                pink_rose: 0xf59bc1,      // rose
                appbar_left: 0x110f18,
                appbar_mid: 0x110f18,
                appbar_right: 0x110f18,
                appbar_border: 0x1d1a26,
                primary_ink: 0x26140a,
                flat_surface: false,
                pill_tabs: false,
                pill_controls: false,
                borderless: true,
                glass: false,
            },
            DesignId::Firefly => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x524260,
                data_primary: 0xa5dece,   // luminous mint
                data_secondary: 0xd1b9f0, // soft lilac
                pink_rose: 0xf49ec0,      // dusk rose-pink
                appbar_left: 0x221b2f,
                appbar_mid: 0x1f192c,
                appbar_right: 0x1c1728,
                appbar_border: 0x352b4a,
                primary_ink: 0x311e1b,
                flat_surface: false,
                pill_tabs: true,
                pill_controls: false,
                borderless: false,
                glass: false,
            },
            DesignId::Graphite => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x2f3137,
                data_primary: p.ink_2,
                data_secondary: p.ink_3,
                pink_rose: p.brass_hi,
                appbar_left: p.panel,
                appbar_mid: p.panel,
                appbar_right: p.panel,
                appbar_border: 0x2f3137,
                primary_ink: 0x1c1508,
                flat_surface: false,
                pill_tabs: false,
                pill_controls: false,
                borderless: false,
                glass: false,
            },
            DesignId::Paper => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0xd8d1c4,
                data_primary: p.ink_2,
                data_secondary: p.ink_3,
                pink_rose: p.brass,
                appbar_left: 0xf7f4ed,
                appbar_mid: 0xf5f2eb,
                appbar_right: 0xf2eee5,
                appbar_border: 0xc9c2b4,
                primary_ink: 0xfffaf0,
                flat_surface: false,
                pill_tabs: false,
                pill_controls: false,
                borderless: false,
                glass: false,
            },
            DesignId::Spore => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x2f251e,
                data_primary: p.brass,
                data_secondary: p.ink_2,
                pink_rose: 0xf6c3ba,
                appbar_left: 0x19120e,
                appbar_mid: 0x17100c,
                appbar_right: 0x140d09,
                appbar_border: 0x372f28,
                primary_ink: 0x0f0a06,
                flat_surface: false,
                pill_tabs: true,
                pill_controls: true,
                borderless: false,
                glass: false,
            },
            DesignId::Neon => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x241a3f,
                data_primary: 0x2fe6ff,
                data_secondary: 0xa78bfa,
                pink_rose: 0xff74c5,
                appbar_left: 0x100e1e,
                appbar_mid: 0x0d0d17,
                appbar_right: 0x0a0a14,
                appbar_border: 0x2e2147,
                primary_ink: 0x12000a,
                flat_surface: false,
                pill_tabs: false,
                pill_controls: false,
                borderless: false,
                glass: false,
            },
            DesignId::Kiln => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x2a201c,
                data_primary: 0xff8a00,
                data_secondary: p.ink_2,
                pink_rose: 0xffcf66,
                appbar_left: 0x170e0b,
                appbar_mid: 0x140c09,
                appbar_right: 0x120a08,
                appbar_border: 0x2d2421,
                primary_ink: 0x100704,
                flat_surface: false,
                pill_tabs: true,
                pill_controls: true,
                borderless: false,
                glass: false,
            },
            DesignId::Lumen => Self {
                design,
                p,
                accent_override: None,
                compact_density,
                line_soft: 0x232036,
                data_primary: p.ink_2,
                data_secondary: p.brass,
                pink_rose: 0xf3798b,
                appbar_left: 0x0f0c1d,
                appbar_mid: 0x0b0916,
                appbar_right: 0x090714,
                appbar_border: 0x262436,
                primary_ink: 0x090714,
                flat_surface: false,
                pill_tabs: true,
                pill_controls: true,
                borderless: false,
                glass: false,
            },
            DesignId::Ascii
            | DesignId::Amber
            | DesignId::Contrast
            | DesignId::Midnight
            | DesignId::Rim
            | DesignId::Darkroom => {
                let data_primary = match design {
                    DesignId::Rim => 0x6db0f4,
                    DesignId::Ascii | DesignId::Amber | DesignId::Midnight => p.brass,
                    _ => p.ink,
                };
                Self {
                    design,
                    p,
                    accent_override: None,
                    compact_density,
                    line_soft: p.line,
                    data_primary,
                    data_secondary: p.ink_3,
                    pink_rose: p.brass_hi,
                    appbar_left: p.panel,
                    appbar_mid: p.panel,
                    appbar_right: p.panel,
                    appbar_border: p.line,
                    primary_ink: if p.is_light { 0xffffff } else { 0x040604 },
                    flat_surface: design == DesignId::Contrast,
                    pill_tabs: false,
                    pill_controls: false,
                    borderless: false,
                    glass: false,
                }
            }
        };

        if let Some(ov) = accent_override {
            let hex = rgb_arr_to_hex(ov);
            let hi = if tokens.p.is_light {
                mix_hex(hex, 0x1d1614, 0.16)
            } else {
                mix_hex(hex, 0xfff6fa, 0.34)
            };
            tokens.accent_override = Some(ov);
            tokens.p.brass = hex;
            tokens.p.brass_hi = hi;
            tokens.pink_rose = if tokens.is_firefly() {
                mix_hex(hex, 0xf49ec0, 0.30)
            } else {
                hi
            };
            tokens.primary_ink = readable_ink_for_rgb(ov, tokens.is_firefly());
            if tokens.is_firefly() {
                tokens.appbar_border = mix_hex(tokens.appbar_border, hex, 0.30);
                tokens.line_soft = mix_hex(tokens.line_soft, hex, 0.16);
            }
        }

        tokens
    }

    pub fn is_firefly(self) -> bool {
        self.design == DesignId::Firefly
    }

    pub fn chapters(self) -> bool {
        self.design == DesignId::Chapters
    }

    pub fn ctl_radius(self) -> f32 {
        if self.p.square_corners {
            0.0
        } else if self.pill_controls {
            999.0
        } else {
            self.p.radius_ctl.max(8.0)
        }
    }

    /// Density-aware layout spacing helper (`compact_density` scales smoothly by ~75%).
    pub fn sp(self, base: u32) -> u32 {
        if self.compact_density {
            ((base as f32) * 0.72).round().max(2.0) as u32
        } else {
            base
        }
    }

    /// Density-aware container padding helper.
    pub fn pad(self, base: u16) -> u16 {
        if self.compact_density {
            ((base as f32) * 0.75).round().max(6.0) as u16
        } else {
            base
        }
    }
}

pub fn rgb_arr_to_hex(c: [u8; 3]) -> u32 {
    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32)
}

pub fn hex_to_rgb_arr(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

pub fn mix_hex(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ca = hex_to_rgb_arr(a);
    let cb = hex_to_rgb_arr(b);
    let r = (ca[0] as f32 + (cb[0] as f32 - ca[0] as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (ca[1] as f32 + (cb[1] as f32 - ca[1] as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let bl = (ca[2] as f32 + (cb[2] as f32 - ca[2] as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    rgb_arr_to_hex([r, g, bl])
}

/// Picks crisp high-contrast ink over any custom accent color.
pub fn readable_ink_for_rgb(c: [u8; 3], is_firefly: bool) -> u32 {
    let luma = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0;
    if luma > 0.48 {
        if is_firefly { 0x261722 } else { 0x101116 }
    } else {
        0xfff8fa
    }
}

pub fn rgb(hex: u32) -> Color {
    Color::from_rgb8(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

pub fn rgba(hex: u32, a: f32) -> Color {
    let c = rgb(hex);
    Color { a, ..c }
}

pub fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

pub fn lighten(hex: u32, amt: f32) -> Color {
    mix_color(rgb(hex), Color::WHITE, amt)
}

pub fn darken(hex: u32, amt: f32) -> Color {
    mix_color(rgb(hex), Color::BLACK, amt)
}

/// Composites a foreground tint at `alpha` over an opaque `surface` color, returning an
/// **opaque** (`a = 1.0`) color. Required in `iced_wgpu` 0.14 because both `solid.wgsl` and
/// `gradient.wgsl` `mix()` the quad fill with premultiplied `border_color`, so any translucent
/// border punches a dark hollow cutout seam around cards, pills, and buttons.
pub fn opaque_over(surface: Color, fg: Color, alpha: f32) -> Color {
    let c = mix_color(surface, fg, alpha.clamp(0.0, 1.0));
    Color { a: 1.0, ..c }
}

/// Crisp pre-composited opaque hairline border color over `surface` (subtle white rim on dark
/// designs, subtle warm ink rim on light designs).
pub fn surface_hairline(surface: Color, is_light: bool, alpha: f32) -> Color {
    let tint = if is_light {
        Color::from_rgb(0.11, 0.11, 0.09)
    } else {
        Color::WHITE
    };
    opaque_over(surface, tint, alpha)
}

/// Representative opaque mid-tone surface color for cards in design `t`.
pub fn card_surface_mid(t: DesignTokens) -> Color {
    if t.p.is_light {
        rgb(t.p.panel)
    } else if t.is_firefly() {
        rgb(0x2a233a)
    } else {
        rgb(t.p.panel)
    }
}

pub fn panel_radius_for(t: DesignTokens) -> f32 {
    panel_radius(t)
}

/// Standard grounded SDF shadow for elevated cards and Bento tiles.
pub fn card_shadow(t: DesignTokens, hero: bool) -> Shadow {
    if t.design == DesignId::Contrast || t.chapters() {
        return Shadow::default();
    }
    if t.p.is_light {
        Shadow {
            color: Color::from_rgba(0.18, 0.14, 0.09, if hero { 0.15 } else { 0.11 }),
            offset: Vector::new(0.0, if hero { 5.0 } else { 3.0 }),
            blur_radius: if hero { 16.0 } else { 12.0 },
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.02, 0.01, 0.05, if hero { 0.46 } else { 0.36 }),
            offset: Vector::new(0.0, if hero { 6.0 } else { 4.0 }),
            blur_radius: if hero { 18.0 } else { 13.0 },
        }
    }
}

/// Deep elevation SDF shadow for floating modals (Command Palette, Keyboard Shortcuts).
pub fn modal_shadow(t: DesignTokens) -> Shadow {
    if t.design == DesignId::Contrast {
        return Shadow::default();
    }
    Shadow {
        color: Color::from_rgba(0.02, 0.01, 0.06, if t.p.is_light { 0.24 } else { 0.68 }),
        offset: Vector::new(0.0, 14.0),
        blur_radius: 36.0,
    }
}

/// Wraps a gradient card, modal, or toast in a zero-padding solid-backed shadow shell so
/// `iced_wgpu`'s `solid.wgsl` renders genuine GPU SDF drop shadows behind gradient surfaces
/// (`gradient.wgsl` does not render shadows).
pub fn shadow_wrap<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    t: DesignTokens,
    radius: f32,
    shadow: Shadow,
) -> container::Container<'a, Message> {
    if t.glass || t.chapters() {
        // An opaque shadow shell would kill the translucency; glass floats without it.
        return container(content);
    }
    let base = card_surface_mid(t);
    let r = if t.p.square_corners { 0.0 } else { radius };
    let eff_shadow = if t.design == DesignId::Contrast {
        Shadow::default()
    } else {
        shadow
    };
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(base)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(r),
        },
        shadow: eff_shadow,
        snap: true,
        ..Default::default()
    })
}

/// Slim, unobtrusive 6px vertical scrollbar geometry so scrollers never crowd content.
pub fn slim_scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(6)
        .scroller_width(6)
        .margin(2)
}

// Set once per frame from the root view (and on style helper calls) so zero-capture ZST style
// functions read the active appearance tokens without heap-allocating a 144-byte closure per widget.
thread_local! {
    static ACTIVE_TOKENS: Cell<DesignTokens> = Cell::new(DesignTokens::for_appearance(
        DesignId::Aurora,
        None,
        false,
    ));
}

#[inline(always)]
pub fn set_active_tokens(t: DesignTokens) {
    ACTIVE_TOKENS.with(|cell| cell.set(t));
}

#[inline(always)]
pub fn active_tokens() -> DesignTokens {
    ACTIVE_TOKENS.with(Cell::get)
}

/// Helper macro defining a zero-allocation `*_cls(flag: bool)` function that returns a boxed
/// zero-sized `fn` item (`Box::new(on_fn)` / `Box::new(off_fn)` -> 0 heap allocations in Rust!).
macro_rules! bool_button_cls {
    ($cls_name:ident, $eval_fn:ident) => {
        #[inline]
        pub fn $cls_name(active: bool) -> button::StyleFn<'static, Theme> {
            fn on_style(theme: &Theme, status: button::Status) -> button::Style {
                $eval_fn(active_tokens(), true, theme, status)
            }
            fn off_style(theme: &Theme, status: button::Status) -> button::Style {
                $eval_fn(active_tokens(), false, theme, status)
            }
            if active {
                Box::new(on_style)
            } else {
                Box::new(off_style)
            }
        }
    };
}

macro_rules! bool_container_cls {
    ($cls_name:ident, $eval_fn:ident) => {
        #[inline]
        pub fn $cls_name(active: bool) -> container::StyleFn<'static, Theme> {
            fn on_style(theme: &Theme) -> container::Style {
                $eval_fn(active_tokens(), true, theme)
            }
            fn off_style(theme: &Theme) -> container::Style {
                $eval_fn(active_tokens(), false, theme)
            }
            if active {
                Box::new(on_style)
            } else {
                Box::new(off_style)
            }
        }
    };
}

/// Custom translucent-track, pill-thumb scrollbar style covering all 13 designs.
pub fn scrollable_style(
    t: DesignTokens,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 999.0 };
        let (v_hovered, v_dragged, h_hovered, h_dragged) = match status {
            scrollable::Status::Active { .. } => (false, false, false, false),
            scrollable::Status::Hovered {
                is_vertical_scrollbar_hovered,
                is_horizontal_scrollbar_hovered,
                ..
            } => (
                is_vertical_scrollbar_hovered,
                false,
                is_horizontal_scrollbar_hovered,
                false,
            ),
            scrollable::Status::Dragged {
                is_vertical_scrollbar_dragged,
                is_horizontal_scrollbar_dragged,
                ..
            } => (
                false,
                is_vertical_scrollbar_dragged,
                false,
                is_horizontal_scrollbar_dragged,
            ),
        };

        let make_rail = |hovered: bool, dragged: bool| {
            let thumb_col = if t.design == DesignId::Contrast {
                if dragged || hovered {
                    rgb(p.brass)
                } else {
                    rgb(p.line)
                }
            } else if dragged {
                rgba(if p.is_light { p.brass } else { p.brass_hi }, 0.86)
            } else if hovered {
                rgba(if p.is_light { p.brass } else { p.brass_hi }, 0.62)
            } else if p.is_light {
                rgba(p.ink_2, 0.24)
            } else {
                rgba(p.ink_3, 0.30)
            };
            scrollable::Rail {
                background: None,
                border: Border::default(),
                scroller: scrollable::Scroller {
                    background: Background::Color(thumb_col),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(radius),
                    },
                },
            }
        };

        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: make_rail(v_hovered, v_dragged),
            horizontal_rail: make_rail(h_hovered, h_dragged),
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(card_surface_mid(t)),
                border: Border {
                    color: surface_hairline(card_surface_mid(t), p.is_light, 0.22),
                    width: 1.0,
                    radius: Radius::from(999.0),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                    offset: Vector::ZERO,
                    blur_radius: 4.0,
                },
                icon: rgb(p.ink_2),
            },
        }
    }
}

/// Drop-in replacement for bare `scrollable(content)` with slim pill thumb & theme-matched styling.
pub fn styled_scrollable<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    t: DesignTokens,
) -> scrollable::Scrollable<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(slim_scrollbar()))
        .style(scrollable_style(t))
}

/// Retro designs keep their period type (console mono); everything else uses Geist.
pub fn is_retro(design: DesignId) -> bool {
    matches!(design, DesignId::Ascii | DesignId::Amber | DesignId::Rim)
}

pub const GEIST: &str = "Geist";
pub const GEIST_MONO: &str = "Geist Mono";

pub fn ui_font(design: DesignId) -> Font {
    if is_retro(design) {
        Font::with_name("Consolas")
    } else {
        Font::with_name(GEIST)
    }
}

/// Face for hero numerals and display titles.
pub fn display_font(design: DesignId) -> Font {
    ui_font(design)
}

/// Light-weight display face for big readings (Geist Light reads crisp and expensive).
pub fn numeral_light(design: DesignId) -> Font {
    if is_retro(design) {
        Font::with_name("Consolas")
    } else {
        Font {
            weight: font::Weight::Light,
            ..Font::with_name(GEIST)
        }
    }
}

/// Regular-weight face for small figures (sidebar readouts), where Light reads too thin.
pub fn numeral_regular(design: DesignId) -> Font {
    ui_font(design)
}

pub fn ui_semibold(design: DesignId) -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..ui_font(design)
    }
}

pub fn ui_bold(design: DesignId) -> Font {
    Font {
        weight: font::Weight::Bold,
        ..ui_font(design)
    }
}

pub fn display_semibold(design: DesignId) -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..display_font(design)
    }
}

/// Set once per frame from the root view so data labels pick the design's face.
static RETRO_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_active_design(design: DesignId) {
    RETRO_ACTIVE.store(is_retro(design), std::sync::atomic::Ordering::Relaxed);
}

/// Face for figures, hex values and data labels: Geist Mono, or Consolas on retro designs.
pub fn mono_font() -> Font {
    if RETRO_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        Font::with_name("Consolas")
    } else {
        Font::with_name(GEIST_MONO)
    }
}

pub fn iced_theme_with_accent(design: DesignId, accent_override: Option<[u8; 3]>) -> Theme {
    iced_theme_for(DesignTokens::for_appearance(design, accent_override, false))
}

pub fn iced_theme_for(t: DesignTokens) -> Theme {
    let design = t.design;
    type ThemeCacheKey = (DesignId, Option<[u8; 3]>, u32);
    type ThemeCacheEntry = (ThemeCacheKey, Theme);
    struct ThemeCache {
        slots: [Option<ThemeCacheEntry>; 4],
        next: usize,
    }
    thread_local! {
        static CACHE: RefCell<ThemeCache> = const {
            RefCell::new(ThemeCache {
                slots: [None, None, None, None],
                next: 0,
            })
        };
    }
    let key = (design, t.accent_override, t.p.ground);
    CACHE.with(|cell| {
        {
            let cache = cell.borrow();
            for entry in cache.slots.iter().flatten() {
                if entry.0 == key {
                    return entry.1.clone();
                }
            }
        }
        let p = t.p;
        let ground_hex = if design == DesignId::Firefly {
            0x161222
        } else {
            p.ground
        };
        let built = Theme::custom(
            design.label().to_string(),
            Palette {
                background: rgb(ground_hex),
                text: rgb(p.ink),
                primary: rgb(p.brass),
                success: rgb(p.ok),
                warning: rgb(p.warm),
                danger: rgb(p.hot),
            },
        );
        let mut cache = cell.borrow_mut();
        let idx = cache.next;
        cache.slots[idx] = Some((key, built.clone()));
        cache.next = (idx + 1) & 3;
        built
    })
}

// ---------------------------------------------------------------------------
// Internal physical material builders (150deg diagonal plates & milled buttons)
// ---------------------------------------------------------------------------

fn panel_radius(t: DesignTokens) -> f32 {
    if t.p.square_corners {
        0.0
    } else if t.is_firefly() {
        16.0
    } else {
        t.p.radius_panel.max(12.0)
    }
}

// ---------------------------------------------------------------------------
// Nightlight surface language (`DesignTokens::borderless`)
//
// Cards separate from the ground by luminance alone: no hairlines, no gradients, no drop
// shadows. Borders appear only when they carry meaning (selection, focus, editing). Every
// interactive surface has three clearly different states: hover lifts one tone, press sinks
// into the well, and selection takes a wash of the live accent.
// ---------------------------------------------------------------------------

/// White haze at `alpha` for frosted glass fills.
pub fn glass_fill(alpha: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, alpha)
}

/// Light catching the glass edge.
pub fn glass_edge(alpha: f32, radius: f32) -> Border {
    Border {
        color: Color::from_rgba(1.0, 1.0, 1.0, alpha),
        width: 1.0,
        radius: Radius::from(radius),
    }
}

/// Smoky recess (wells, tracks, inputs) on glass.
pub fn glass_shade(alpha: f32) -> Color {
    Color::from_rgba(0.0, 0.0, 0.02, alpha)
}

/// Accent colour at `alpha` (selection washes on glass).
fn accent_wash(hex: u32, alpha: f32) -> Color {
    rgba(hex, alpha)
}

fn nl_border(radius: f32) -> Border {
    Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: Radius::from(radius),
    }
}

/// Flat Nightlight card plate.
fn nl_surface(
    t: DesignTokens,
    tint_hex: Option<u32>,
    hovered: bool,
    radius: f32,
    hero: bool,
) -> container::Style {
    let p = t.p;
    if t.glass {
        // Smoked glass over the live sky. A dark base keeps the text contrast
        // stable even when the user sets a white or yellow lighting accent.
        let mut plate = rgb(if hovered { p.raised } else { p.panel });
        if let Some(tint) = tint_hex {
            plate = mix_color(plate, rgb(tint), if hero { 0.08 } else { 0.04 });
        }
        return container::Style {
            background: Some(Background::Color(Color { a: 0.84, ..plate })),
            border: glass_edge(if hovered { 0.16 } else { 0.065 }, radius),
            text_color: Some(rgb(p.ink)),
            ..Default::default()
        };
    }
    let mut bg = rgb(p.panel);
    if hero {
        bg = mix_color(bg, rgb(p.raised), 0.30);
    }
    if hovered {
        bg = mix_color(bg, rgb(p.raised), 0.55);
    }
    if let Some(hex) = tint_hex {
        bg = opaque_over(bg, rgb(hex), if hovered { 0.08 } else { 0.05 });
    }
    container::Style {
        background: Some(Background::Color(bg)),
        border: nl_border(radius),
        text_color: Some(rgb(p.ink)),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Flat Nightlight button: raised plate (or transparent ghost) at rest, one tone lighter on
/// hover, sunk into the well on press, accent wash when active.
fn nl_button(
    t: DesignTokens,
    active: bool,
    status: button::Status,
    radius: f32,
    ghost: bool,
) -> button::Style {
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let disabled = matches!(status, button::Status::Disabled);
    if t.glass {
        let (bg, txt, edge) = if disabled {
            (glass_fill(0.04), rgba(p.ink_3, 0.55), if ghost { 0.0 } else { 0.06 })
        } else if active {
            let a = if pressed {
                0.36
            } else if hovered {
                0.30
            } else {
                0.24
            };
            (accent_wash(p.brass, a), rgb(p.brass_hi), 0.0)
        } else if pressed {
            (glass_shade(0.22), rgb(p.ink), 0.08)
        } else if hovered {
            (glass_fill(0.14), rgb(p.ink), 0.18)
        } else if ghost {
            (Color::TRANSPARENT, rgb(p.ink_2), 0.0)
        } else {
            (glass_fill(0.08), rgb(p.ink), 0.11)
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: txt,
            border: if edge > 0.0 { glass_edge(edge, radius) } else { nl_border(radius) },
            shadow: Shadow::default(),
            snap: true,
        };
    }
    let (bg, txt) = if disabled {
        (
            if ghost { Color::TRANSPARENT } else { mix_color(rgb(p.panel), rgb(p.raised), 0.5) },
            rgba(p.ink_3, 0.55),
        )
    } else if active {
        let amt = if pressed {
            0.30
        } else if hovered {
            0.25
        } else {
            0.19
        };
        (opaque_over(rgb(p.raised), rgb(p.brass), amt), rgb(p.brass_hi))
    } else if pressed {
        (rgb(p.well), rgb(p.ink))
    } else if hovered {
        (lighten(p.raised, 0.07), rgb(p.ink))
    } else if ghost {
        (Color::TRANSPARENT, rgb(p.ink_2))
    } else {
        (rgb(p.raised), rgb(p.ink))
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: txt,
        border: nl_border(radius),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Nightlight navigation row (sidebar, settings sections, palette rows).
fn nl_nav_item(t: DesignTokens, active: bool, status: button::Status, radius: f32) -> button::Style {
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    if t.glass {
        let (bg, txt) = if active {
            (glass_fill(if hovered { 0.15 } else { 0.115 }), rgb(p.ink))
        } else if pressed {
            (glass_shade(0.2), rgb(p.ink))
        } else if hovered {
            (glass_fill(0.065), rgb(p.ink))
        } else {
            (Color::TRANSPARENT, rgb(p.ink_2))
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: txt,
            border: nl_border(radius),
            shadow: Shadow::default(),
            snap: true,
        };
    }
    let (bg, txt) = if active {
        (
            opaque_over(rgb(p.raised), rgb(p.brass), if hovered { 0.13 } else { 0.09 }),
            rgb(p.ink),
        )
    } else if pressed {
        (rgb(p.well), rgb(p.ink))
    } else if hovered {
        (mix_color(rgb(p.panel), rgb(p.raised), 0.70), rgb(p.ink))
    } else {
        // Resting labels sit a step brighter than ink_2 so small text holds up on the dark plate.
        (Color::TRANSPARENT, mix_color(rgb(p.ink_2), rgb(p.ink), 0.3))
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: txt,
        border: nl_border(radius),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Navigation sidebar plate (all designs). Nightlight uses a flat ink plate one step above
/// the ground; other designs reuse their app-bar material.
pub fn sidebar_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |theme| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(rgba(t.appbar_mid, 0.91))),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(t.appbar_mid))),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let mut style = eval_appbar_style(t, theme);
        if let Some(Background::Gradient(_)) = style.background {
            style.background = Some(Background::Color(Color {
                a: if p.is_light { 0.95 } else { 0.92 },
                ..rgb(t.appbar_mid)
            }));
        }
        style
    }
}

/// One-pixel divider rule (sidebar edge, section breaks).
pub fn rule_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        let c = if t.glass {
            glass_fill(0.07)
        } else if t.borderless {
            rgb(t.appbar_border)
        } else if t.design == DesignId::Contrast {
            rgb(p.line)
        } else {
            rgb(t.appbar_border)
        };
        container::Style {
            background: Some(Background::Color(c)),
            ..Default::default()
        }
    }
}

fn eval_nav_indicator(t: DesignTokens, on: bool, _theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(if on {
            rgb(if t.p.is_light { t.p.brass } else { t.p.brass_hi })
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            radius: Radius::from(if t.p.square_corners { 0.0 } else { 2.0 }),
            ..Default::default()
        },
        ..Default::default()
    }
}

bool_container_cls!(nav_indicator_cls, eval_nav_indicator);

/// Small accent bar marking the active sidebar destination.
pub fn nav_indicator_style(t: DesignTokens, on: bool) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |theme| eval_nav_indicator(active_tokens(), on, theme)
}

fn eval_sidebar_item(
    t: DesignTokens,
    active: bool,
    theme: &Theme,
    status: button::Status,
) -> button::Style {
    if t.borderless {
        return nl_nav_item(t, active, status, 8.0);
    }
    eval_settings_nav_item(t, active, theme, status)
}

bool_button_cls!(sidebar_item_cls, eval_sidebar_item);

/// Sidebar navigation row style for every design.
pub fn sidebar_item_style(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_sidebar_item(active_tokens(), active, theme, status)
}

fn eval_sidebar_sub_item(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let bg = if t.glass {
        if pressed {
            glass_shade(0.2)
        } else if hovered {
            glass_fill(0.06)
        } else {
            Color::TRANSPARENT
        }
    } else if pressed {
        if p.is_light { darken(p.well, 0.03) } else { rgb(p.well) }
    } else if hovered {
        if p.is_light {
            opaque_over(rgb(p.panel), rgb(p.raised), 0.6)
        } else {
            mix_color(rgb(t.appbar_mid), rgb(p.raised), 0.6)
        }
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if active {
            rgb(if p.is_light { p.brass } else { p.brass_hi })
        } else if hovered {
            rgb(p.ink)
        } else {
            rgb(p.ink_2)
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(if p.square_corners { 0.0 } else { 7.0 }),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

bool_button_cls!(sidebar_sub_item_cls, eval_sidebar_sub_item);

/// Nested sidebar row (Settings sections): text-only, quieter than a destination.
pub fn sidebar_sub_item_style(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_sidebar_sub_item(active_tokens(), active, theme, status)
}

/// Search affordance in the sidebar: reads as a field, behaves as a button.
pub fn search_field_btn(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    |theme, status| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            let hovered = matches!(status, button::Status::Hovered);
            let pressed = matches!(status, button::Status::Pressed);
            return button::Style {
                background: Some(Background::Color(if pressed {
                    glass_shade(0.3)
                } else if hovered {
                    glass_fill(0.09)
                } else {
                    glass_shade(0.18)
                })),
                text_color: rgb(p.ink_2),
                border: glass_edge(if hovered { 0.14 } else { 0.08 }, 9.0),
                shadow: Shadow::default(),
                snap: true,
            };
        }
        if t.borderless {
            let hovered = matches!(status, button::Status::Hovered);
            let pressed = matches!(status, button::Status::Pressed);
            return button::Style {
                background: Some(Background::Color(if pressed {
                    rgb(p.well)
                } else if hovered {
                    rgb(p.raised)
                } else {
                    mix_color(rgb(p.well), rgb(p.raised), 0.35)
                })),
                text_color: rgb(p.ink_2),
                border: nl_border(8.0),
                shadow: Shadow::default(),
                snap: true,
            };
        }
        eval_btn_ghost(t, false, theme, status)
    }
}

/// Tooltip bubble (rail labels, icon buttons).
pub fn tooltip_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(Color::from_rgba(0.12, 0.11, 0.17, 0.96))),
                border: glass_edge(0.12, 8.0),
                text_color: Some(rgb(p.ink)),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.02, 0.5),
                    offset: Vector::new(0.0, 6.0),
                    blur_radius: 16.0,
                },
                snap: true,
            };
        }
        let bg = if p.is_light {
            rgb(0xffffff)
        } else {
            lighten(p.raised, 0.05)
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: if t.design == DesignId::Contrast {
                    rgb(p.line)
                } else if p.is_light {
                    surface_hairline(bg, true, 0.16)
                } else {
                    Color::TRANSPARENT
                },
                width: if p.is_light || t.design == DesignId::Contrast { 1.0 } else { 0.0 },
                radius: Radius::from(if p.square_corners { 0.0 } else { 7.0 }),
            },
            text_color: Some(rgb(p.ink)),
            shadow: if t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.02, if p.is_light { 0.16 } else { 0.5 }),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 12.0,
                }
            },
            snap: true,
        }
    }
}

/// Core 150deg diagonal hardware surface (`panel_hi` top-left -> `panel` mid -> `mix(panel, ground, 0.42)`
/// bottom-right, optionally kissed with `7%` of `tint_hex`), crisp top-lit hairline, and grounded elevation.
fn build_diagonal_card_style(
    t: DesignTokens,
    tint_hex: Option<u32>,
    hovered: bool,
    radius: f32,
    hero_boost: bool,
) -> container::Style {
    let p = t.p;

    if t.borderless {
        return nl_surface(t, tint_hex, hovered, radius, hero_boost);
    }

    if t.design == DesignId::Contrast {
        let edge = match tint_hex {
            Some(c) if hovered => rgb(c),
            _ if hero_boost => rgb(p.brass),
            _ => rgb(p.line),
        };
        return container::Style {
            background: Some(Background::Color(rgb(p.panel))),
            border: Border {
                color: edge,
                width: 2.0,
                radius: Radius::from(radius),
            },
            text_color: Some(rgb(p.ink)),
            shadow: Shadow::default(),
            snap: true,
        };
    }

    let tint_amt_br = if hovered { 0.11 } else { 0.075 };
    let tint_amt_tl = if hero_boost {
        0.065
    } else if hovered {
        0.035
    } else {
        0.018
    };

    let (background, surface_mid) = if p.is_light {
        let mut tl = mix_color(rgb(p.raised), Color::WHITE, if hovered { 0.78 } else { 0.58 });
        let mut mid = if hovered {
            lighten(p.panel, 0.24)
        } else {
            rgb(p.panel)
        };
        let mut br = mix_color(rgb(p.panel), rgb(p.well), 0.38);
        if let Some(hex) = tint_hex {
            let tc = rgb(hex);
            tl = mix_color(tl, tc, tint_amt_tl * 0.65);
            mid = mix_color(mid, tc, 0.02);
            br = mix_color(br, tc, tint_amt_br * 0.80);
        }
        (
            Background::Gradient(Gradient::Linear(
                Linear::new(Radians(DIAG_150_RAD))
                    .add_stop(0.0, tl)
                    .add_stop(0.46, mid)
                    .add_stop(1.0, br),
            )),
            mid,
        )
    } else {
        let (base_hi, base_mid, base_ground) = if t.is_firefly() {
            (
                rgb(if hero_boost { 0x413657 } else { 0x382f4c }),
                rgb(if hero_boost { 0x302742 } else { 0x2a233a }),
                rgb(0x161122),
            )
        } else {
            (
                mix_color(rgb(p.raised), Color::WHITE, if hero_boost { 0.06 } else { 0.025 }),
                rgb(p.panel),
                rgb(p.ground),
            )
        };

        let mut tl = if hovered {
            mix_color(base_hi, Color::WHITE, 0.055)
        } else {
            base_hi
        };
        let mut mid = if hovered {
            mix_color(base_mid, Color::WHITE, 0.028)
        } else {
            base_mid
        };
        let mut br = mix_color(base_mid, base_ground, 0.42);

        if let Some(ov) = t.accent_override
            && tint_hex.is_none()
        {
            let ov_col = Color::from_rgb8(ov[0], ov[1], ov[2]);
            tl = mix_color(tl, ov_col, 0.03);
            br = mix_color(br, ov_col, 0.035);
        }

        if let Some(hex) = tint_hex {
            let tc = rgb(hex);
            tl = mix_color(tl, tc, tint_amt_tl);
            mid = mix_color(mid, tc, if hovered { 0.032 } else { 0.018 });
            br = mix_color(br, tc, tint_amt_br);
        } else if hero_boost {
            let ac = rgb(p.brass);
            tl = mix_color(tl, ac, 0.06);
            br = mix_color(br, rgb(t.pink_rose), 0.05);
        }

        (
            Background::Gradient(Gradient::Linear(
                Linear::new(Radians(DIAG_150_RAD))
                    .add_stop(0.0, tl)
                    .add_stop(0.48, mid)
                    .add_stop(1.0, br),
            )),
            mid,
        )
    };

    let border_col = if p.is_light {
        let base = surface_hairline(surface_mid, true, if hovered { 0.22 } else { 0.13 });
        if let Some(hex) = tint_hex {
            opaque_over(base, rgb(hex), if hovered { 0.34 } else { 0.18 })
        } else if hero_boost {
            opaque_over(base, rgb(p.brass), 0.28)
        } else {
            base
        }
    } else {
        let base_alpha = if hovered {
            0.19
        } else if hero_boost {
            0.15
        } else {
            0.105
        };
        let base = surface_hairline(surface_mid, false, base_alpha);
        if let Some(hex) = tint_hex {
            opaque_over(base, rgb(hex), if hovered { 0.34 } else { 0.16 })
        } else if hero_boost {
            opaque_over(base, rgb(p.brass_hi), 0.26)
        } else {
            base
        }
    };

    let shadow = if p.is_light {
        Shadow {
            color: Color::from_rgba(0.20, 0.16, 0.10, if hovered { 0.16 } else { 0.115 }),
            offset: Vector::new(0.0, if hovered { 6.0 } else { 4.0 }),
            blur_radius: if hero_boost {
                16.0
            } else if hovered {
                15.0
            } else {
                12.0
            },
        }
    } else {
        Shadow {
            color: Color::from_rgba(
                0.02,
                0.01,
                0.05,
                if hero_boost {
                    0.48
                } else if hovered {
                    0.44
                } else {
                    0.38
                },
            ),
            offset: Vector::new(
                0.0,
                if hero_boost {
                    6.0
                } else if hovered {
                    5.0
                } else {
                    4.0
                },
            ),
            blur_radius: if hero_boost {
                16.0
            } else if hovered {
                14.0
            } else {
                12.0
            },
        }
    };

    container::Style {
        background: Some(background),
        border: Border {
            color: border_col,
            width: 1.0,
            radius: Radius::from(radius),
        },
        text_color: Some(rgb(p.ink)),
        shadow,
        snap: true,
    }
}

/// Shared tactile vertical glass-metal secondary / pill / ghost button builder with physical press.
fn build_tactile_secondary_btn(
    t: DesignTokens,
    active: bool,
    status: button::Status,
    radius: f32,
    subtle_ghost_rest: bool,
) -> button::Style {
    let p = t.p;
    let is_hovered = matches!(status, button::Status::Hovered);
    let is_pressed = matches!(status, button::Status::Pressed);
    let is_disabled = matches!(status, button::Status::Disabled);

    if t.borderless {
        return nl_button(t, active, status, radius.min(10.0), subtle_ghost_rest);
    }

    if t.design == DesignId::Contrast {
        return button::Style {
            background: Some(Background::Color(if active {
                rgb(p.raised)
            } else if is_hovered || is_pressed {
                rgb(0x222222)
            } else {
                rgb(p.panel)
            })),
            text_color: rgb(if active { p.brass_hi } else { p.ink }),
            border: Border {
                color: rgb(if active { p.brass } else { p.line }),
                width: 2.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    if active {
        let (top, bot, border_c, shadow, txt) = if p.is_light {
            let top = if is_pressed {
                mix_color(rgb(p.well), rgb(p.brass), 0.16)
            } else if is_hovered {
                mix_color(Color::WHITE, rgb(p.brass), 0.12)
            } else {
                mix_color(rgb(p.raised), rgb(p.brass), 0.10)
            };
            let bot = mix_color(rgb(p.panel), rgb(p.brass), if is_pressed { 0.22 } else { 0.18 });
            let sh = if is_pressed {
                Shadow::default()
            } else {
                Shadow {
                    color: rgba(p.brass, if is_hovered { 0.22 } else { 0.16 }),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                }
            };
            (top, bot, opaque_over(top, rgb(p.brass), 0.65), sh, rgb(p.brass))
        } else {
            let hi_base = if t.is_firefly() {
                rgb(0x4b3b5d)
            } else {
                rgb(p.raised)
            };
            let lo_base = if t.is_firefly() {
                rgb(0x322742)
            } else {
                mix_color(rgb(p.panel), rgb(p.ground), 0.25)
            };
            if is_pressed {
                let top = mix_color(lo_base, rgb(p.brass), 0.16);
                let bot = mix_color(hi_base, rgb(p.brass_hi), 0.20);
                (
                    top,
                    bot,
                    opaque_over(bot, rgb(p.brass_hi), 0.56),
                    Shadow {
                        color: rgba(p.brass, 0.14),
                        offset: Vector::new(0.0, 1.0),
                        blur_radius: 4.0,
                    },
                    rgb(p.brass_hi),
                )
            } else {
                let top = mix_color(
                    mix_color(hi_base, rgb(p.brass_hi), if is_hovered { 0.30 } else { 0.22 }),
                    Color::WHITE,
                    if is_hovered { 0.14 } else { 0.09 },
                );
                let bot = mix_color(lo_base, rgb(p.brass), if is_hovered { 0.20 } else { 0.14 });
                let edge = mix_color(rgb(p.brass_hi), Color::WHITE, 0.22);
                (
                    top,
                    bot,
                    opaque_over(mix_color(top, bot, 0.5), edge, if is_hovered { 0.78 } else { 0.62 }),
                    Shadow {
                        color: rgba(p.brass, if is_hovered { 0.30 } else { 0.22 }),
                        offset: Vector::new(0.0, if is_hovered { 3.0 } else { 2.0 }),
                        blur_radius: if is_hovered { 12.0 } else { 9.0 },
                    },
                    rgb(p.brass_hi),
                )
            }
        };

        return button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bot),
            ))),
            text_color: txt,
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow,
            snap: true,
        };
    }

    // Inactive states: Pressed -> Hovered -> Resting (glass-metal bevel or subtle ghost pill)
    if is_pressed {
        let (top, bot, border_c) = if p.is_light {
            let t_c = darken(p.well, 0.06);
            let b_c = rgb(p.panel);
            (t_c, b_c, surface_hairline(b_c, true, 0.20))
        } else {
            let well_c = if t.is_firefly() { 0x1a1526 } else { p.well };
            let t_c = darken(well_c, 0.18);
            let b_c = mix_color(rgb(p.panel), rgb(p.ground), 0.22);
            (t_c, b_c, surface_hairline(b_c, false, 0.11))
        };
        return button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bot),
            ))),
            text_color: rgb(p.ink),
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    if is_hovered {
        let (top, bot, border_c, shadow) = if p.is_light {
            let t_c = Color::WHITE;
            let b_c = lighten(p.panel, 0.18);
            let base = surface_hairline(b_c, true, 0.22);
            (
                t_c,
                b_c,
                opaque_over(base, rgb(p.brass), 0.26),
                Shadow {
                    color: Color::from_rgba(0.20, 0.16, 0.10, 0.13),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 8.0,
                },
            )
        } else {
            let panel_hi = if t.is_firefly() {
                rgb(0x463a59)
            } else {
                rgb(p.raised)
            };
            let top = mix_color(panel_hi, Color::WHITE, 0.14);
            let bot = mix_color(rgb(p.panel), rgb(p.ground), 0.20);
            let mid = mix_color(top, bot, 0.5);
            let base = surface_hairline(mid, false, 0.24);
            let border_c = opaque_over(base, rgb(p.brass_hi), 0.26);
            (
                top,
                bot,
                border_c,
                Shadow {
                    color: Color::from_rgba(0.02, 0.01, 0.05, 0.42),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 9.0,
                },
            )
        };
        return button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bot),
            ))),
            text_color: rgb(p.ink),
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow,
            snap: true,
        };
    }

    if subtle_ghost_rest {
        let card_mid = card_surface_mid(t);
        let (top, bot, border_c) = if p.is_light {
            let t_c = opaque_over(card_mid, rgb(p.raised), 0.65);
            let b_c = opaque_over(card_mid, rgb(p.well), 0.42);
            (t_c, b_c, surface_hairline(mix_color(t_c, b_c, 0.5), true, 0.11))
        } else {
            let hi = if t.is_firefly() { 0x3c324e } else { p.raised };
            let t_c = opaque_over(card_mid, rgb(hi), 0.45);
            let b_c = opaque_over(card_mid, rgb(p.well), 0.34);
            (t_c, b_c, surface_hairline(mix_color(t_c, b_c, 0.5), false, 0.10))
        };
        return button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bot),
            ))),
            text_color: if is_disabled {
                rgba(p.ink_3, 0.48)
            } else {
                rgb(p.ink_2)
            },
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    // Standard tactile secondary / pill resting bevel
    let (top, bot, border_c, shadow) = if p.is_light {
        let t_c = mix_color(rgb(p.raised), Color::WHITE, 0.65);
        let b_c = mix_color(rgb(p.panel), rgb(p.well), 0.32);
        (
            t_c,
            b_c,
            surface_hairline(mix_color(t_c, b_c, 0.5), true, 0.16),
            Shadow {
                color: Color::from_rgba(0.20, 0.16, 0.10, 0.10),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
        )
    } else {
        let panel_hi = if t.is_firefly() {
            rgb(0x3e3350)
        } else {
            rgb(p.raised)
        };
        let top = mix_color(panel_hi, Color::WHITE, 0.08);
        let bot = mix_color(rgb(p.panel), rgb(p.ground), 0.35);
        (
            top,
            bot,
            surface_hairline(mix_color(top, bot, 0.5), false, 0.14),
            Shadow {
                color: Color::from_rgba(0.02, 0.01, 0.05, 0.36),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
        )
    };

    button::Style {
        background: Some(Background::Gradient(Gradient::Linear(
            Linear::new(Radians(PI))
                .add_stop(0.0, top)
                .add_stop(1.0, bot),
        ))),
        text_color: if is_disabled {
            rgba(p.ink_3, 0.45)
        } else {
            rgb(if t.is_firefly() { 0xf0e5ee } else { p.ink_2 })
        },
        border: Border {
            color: border_c,
            width: 1.0,
            radius: Radius::from(radius),
        },
        shadow: if is_disabled { Shadow::default() } else { shadow },
        snap: true,
    }
}

// ---------------------------------------------------------------------------
// Window, Appbar & Navigation Dock Chrome
// ---------------------------------------------------------------------------

/// Top-level window container style. Uses `background: None` so `WindowBackdropCanvas`
/// underneath shines through unobstructed while `Theme::palette().background` provides
/// the deep window clear color when no backdrop canvas is stacked behind.
pub fn window_ground_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        container::Style {
            background: None,
            text_color: Some(rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

fn eval_appbar_style(t: DesignTokens, _theme: &Theme) -> container::Style {
    let p = t.p;
    let bg = if t.is_firefly() {
        Background::Gradient(Gradient::Linear(
            Linear::new(Radians(FRAC_PI_2))
                .add_stop(0.0, rgba(0x231b31, 0.92))
                .add_stop(0.5, rgba(0x1e172b, 0.89))
                .add_stop(1.0, rgba(0x1b1427, 0.92)),
        ))
    } else if t.design == DesignId::Contrast {
        Background::Color(rgb(p.panel))
    } else if p.is_light {
        Background::Gradient(Gradient::Linear(
            Linear::new(Radians(PI))
                .add_stop(0.0, rgba(0xf9f7f2, 0.95))
                .add_stop(1.0, rgba(0xf1ede3, 0.92)),
        ))
    } else {
        Background::Gradient(Gradient::Linear(
            Linear::new(Radians(PI))
                .add_stop(0.0, Color { a: 0.92, ..lighten(p.panel, 0.045) })
                .add_stop(1.0, rgba(p.panel, 0.89)),
        ))
    };
    container::Style {
        background: Some(bg),
        text_color: Some(rgb(p.ink)),
        border: Border {
            color: if t.design == DesignId::Contrast {
                rgb(p.line)
            } else {
                Color::TRANSPARENT
            },
            width: if t.design == DesignId::Contrast { 1.0 } else { 0.0 },
            radius: Radius::from(0.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Full-bleed frosted glass-plum top appbar with subtle sheen (paired directly with `HeaderGlowCanvas`).
pub fn appbar_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |theme| eval_appbar_style(active_tokens(), theme)
}

/// Recessed frosted capsule dock in the center of the top appbar (`Overview..Settings`).
pub fn nav_dock_style(tokens: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(tokens);
    |_| {
        let tokens = active_tokens();
        let p = tokens.p;
        let radius = if p.square_corners { 0.0 } else { 999.0 };

        let (bg, dock_mid) = if tokens.design == DesignId::Contrast {
            (Background::Color(rgb(p.well)), rgb(p.well))
        } else if p.is_light {
            let t_c = rgb(0xdad4c8);
            let b_c = rgb(0xe7e2d7);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        } else {
            let top_hex = if tokens.is_firefly() { 0x151120 } else { p.well };
            let bot_hex = if tokens.is_firefly() { 0x1d172c } else { p.well };
            let t_c = darken(top_hex, 0.14);
            let b_c = rgb(bot_hex);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        };

        let border_col = if tokens.design == DesignId::Contrast {
            rgb(p.line)
        } else if p.is_light {
            surface_hairline(dock_mid, true, 0.16)
        } else {
            surface_hairline(dock_mid, false, 0.115)
        };

        container::Style {
            background: Some(bg),
            text_color: Some(rgb(p.ink)),
            border: Border {
                color: border_col,
                width: if tokens.design == DesignId::Contrast { 2.0 } else { 1.0 },
                radius: Radius::from(radius),
            },
            shadow: if tokens.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: Color::from_rgba(
                        0.01,
                        0.0,
                        0.04,
                        if p.is_light { 0.08 } else { 0.34 },
                    ),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 10.0,
                }
            },
            snap: true,
        }
    }
}

fn eval_nav_tab(
    tokens: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = tokens.p;
    let is_hovered = matches!(status, button::Status::Hovered);
    let is_pressed = matches!(status, button::Status::Pressed);
    let radius = if p.square_corners { 0.0 } else { 999.0 };
    if tokens.borderless {
        return nl_nav_item(tokens, active, status, 8.0);
    }

    if tokens.design == DesignId::Contrast {
        return button::Style {
            background: Some(Background::Color(if active {
                rgb(p.raised)
            } else if is_hovered || is_pressed {
                rgb(0x1f1f1f)
            } else {
                Color::TRANSPARENT
            })),
            text_color: rgb(if active { p.brass_hi } else { p.ink }),
            border: Border {
                color: if active { rgb(p.brass) } else { Color::TRANSPARENT },
                width: if active { 2.0 } else { 0.0 },
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    if active {
        let (bg, border_c, shadow, txt) = if p.is_light {
            let top = Color::WHITE;
            let bot = mix_color(rgb(p.raised), rgb(p.brass), 0.07);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                opaque_over(mix_color(top, bot, 0.5), rgb(p.brass), 0.54),
                Shadow {
                    color: Color::from_rgba(0.20, 0.15, 0.08, 0.14),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                },
                rgb(p.ink),
            )
        } else {
            let hi_base = if tokens.is_firefly() {
                rgb(0x4d3c60)
            } else {
                rgb(p.raised)
            };
            let lo_base = if tokens.is_firefly() {
                rgb(0x322743)
            } else {
                rgb(p.panel)
            };
            let top = if is_pressed {
                mix_color(lo_base, rgb(p.brass), 0.16)
            } else {
                mix_color(
                    mix_color(hi_base, rgb(p.brass_hi), if is_hovered { 0.28 } else { 0.22 }),
                    Color::WHITE,
                    0.12,
                )
            };
            let bot = if is_pressed {
                mix_color(hi_base, rgb(p.brass), 0.18)
            } else {
                mix_color(lo_base, rgb(p.brass), 0.11)
            };
            let edge = mix_color(rgb(p.brass_hi), Color::WHITE, 0.24);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                opaque_over(mix_color(top, bot, 0.5), edge, 0.62),
                Shadow {
                    color: rgba(p.brass, if is_pressed { 0.14 } else if is_hovered { 0.30 } else { 0.23 }),
                    offset: Vector::new(0.0, if is_pressed { 1.0 } else { 2.0 }),
                    blur_radius: if is_pressed { 4.0 } else { 10.0 },
                },
                rgb(p.ink),
            )
        };

        return button::Style {
            background: Some(bg),
            text_color: txt,
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow,
            snap: true,
        };
    }

    if is_pressed {
        let fill = if p.is_light {
            rgb(p.well)
        } else if tokens.is_firefly() {
            rgb(0x221b31)
        } else {
            rgb(p.well)
        };
        return button::Style {
            background: Some(Background::Color(fill)),
            text_color: rgb(p.ink),
            border: Border {
                color: surface_hairline(fill, p.is_light, 0.12),
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    if is_hovered {
        let (bg, mid) = if p.is_light {
            let c = opaque_over(rgb(p.well), Color::WHITE, 0.72);
            (Background::Color(c), c)
        } else {
            let dock = if tokens.is_firefly() { rgb(0x1a1427) } else { rgb(p.well) };
            let hi = if tokens.is_firefly() { 0x3f3353 } else { p.raised };
            let t_c = opaque_over(dock, rgb(hi), 0.78);
            let b_c = opaque_over(dock, rgb(p.panel), 0.55);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        };
        return button::Style {
            background: Some(bg),
            text_color: rgb(p.ink),
            border: Border {
                color: surface_hairline(mid, p.is_light, 0.14),
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: rgb(p.ink_2),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(radius),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

bool_button_cls!(nav_tab_cls, eval_nav_tab);

/// Tactile navigation tab button inside `nav_dock_style`: elevated gradient capsule + subtle
/// accent glow when active; soft frosted glass highlight when hovered.
pub fn nav_tab_style(
    tokens: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(tokens);
    move |theme, status| eval_nav_tab(active_tokens(), active, theme, status)
}

/// Glowing brand badge wrapping `BrandMarkCanvas` in the header.
pub fn brand_badge_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(glass_fill(0.10))),
                border: glass_edge(0.14, 9.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(p.raised))),
                border: nl_border(9.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let (bg, mid) = if t.is_firefly() {
            let t_c = mix_color(rgb(0x473756), rgb(p.brass_hi), 0.16);
            let b_c = rgb(0x2c2238);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        } else if p.is_light {
            let t_c = Color::WHITE;
            let b_c = rgb(p.panel);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        } else {
            let t_c = mix_color(rgb(p.raised), rgb(p.brass_hi), 0.14);
            let b_c = mix_color(rgb(p.panel), rgb(p.ground), 0.30);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, t_c)
                        .add_stop(1.0, b_c),
                )),
                mix_color(t_c, b_c, 0.5),
            )
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: opaque_over(mid, rgb(if p.is_light { p.brass } else { p.brass_hi }), 0.48),
                width: 1.0,
                radius: Radius::from(if p.square_corners { 0.0 } else { 11.0 }),
            },
            shadow: if t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: rgba(p.brass, if p.is_light { 0.16 } else { 0.28 }),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 12.0,
                }
            },
            text_color: Some(rgb(p.ink)),
            snap: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Dimensional Diagonal Cards, Hero Plates & Recessed Wells
// ---------------------------------------------------------------------------

/// Diagonal 150deg gradient instrument card subtly kissed at the bottom-right stop with `7%`
/// of `tint_hex`, crisp top-lit hairline (`0.085` -> `0.18` on hover), and grounded elevation.
pub fn rich_instrument_card_style(
    tokens: DesignTokens,
    tint_hex: Option<u32>,
    hovered: bool,
) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(tokens);
    move |_| {
        let tokens = active_tokens();
        build_diagonal_card_style(tokens, tint_hex, hovered, panel_radius(tokens), false)
    }
}

#[inline]
pub fn rich_instrument_card_cls(
    tint_hex: Option<u32>,
    hovered: bool,
) -> container::StyleFn<'static, Theme> {
    fn plain(_: &Theme) -> container::Style {
        let t = active_tokens();
        build_diagonal_card_style(t, None, false, panel_radius(t), false)
    }
    fn plain_hov(_: &Theme) -> container::Style {
        let t = active_tokens();
        build_diagonal_card_style(t, None, true, panel_radius(t), false)
    }
    match tint_hex {
        None if !hovered => Box::new(plain),
        None => Box::new(plain_hov),
        Some(hex) => Box::new(move |_| {
            let t = active_tokens();
            build_diagonal_card_style(t, Some(hex), hovered, panel_radius(t), false)
        }),
    }
}

/// Elevated panel / instrument card using the 150deg diagonal hardware plate material.
pub fn panel_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        build_diagonal_card_style(t, None, false, panel_radius(t), false)
    }
}

/// Featured cinematic hero panel (Living Rig showcase, Overview masthead, Theater stage,
/// Updates hero card) with luminous specular accent rim and deep layered elevation.
pub fn hero_panel_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        build_diagonal_card_style(t, Some(t.p.brass), false, panel_radius(t), true)
    }
}

/// Crisp layered bento/telemetry card style with 150deg diagonal sheen and specular rim.
pub fn card_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let r = if t.p.square_corners {
            0.0
        } else if t.is_firefly() {
            14.0
        } else {
            t.p.radius_panel.max(12.0)
        };
        build_diagonal_card_style(t, None, false, r, false)
    }
}

fn eval_bento_tile(t: DesignTokens, editing: bool, _theme: &Theme) -> container::Style {
    if editing {
        return eval_editing_tile(t);
    }
    let radius = if t.p.square_corners { 0.0 } else { 16.0 };
    build_diagonal_card_style(t, None, false, radius, false)
}

bool_container_cls!(bento_tile_cls, eval_bento_tile);

/// Overview Bento card surface (`16px` radius, rich 150deg diagonal surface, crisp hairline,
/// grounded `(0, 4, blur 12)` shadow; glowing accent frame when `editing`).
pub fn bento_tile_style(
    t: DesignTokens,
    editing: bool,
) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |theme| eval_bento_tile(active_tokens(), editing, theme)
}

fn eval_editing_tile(t: DesignTokens) -> container::Style {
    let p = t.p;
    let radius = if p.square_corners { 0.0 } else { 16.0 };
    let mut style = build_diagonal_card_style(t, Some(p.brass), true, radius, false);
    style.border = Border {
        color: opaque_over(
            card_surface_mid(t),
            rgb(if p.is_light { p.brass } else { p.brass_hi }),
            0.84,
        ),
        width: if t.design == DesignId::Contrast { 2.0 } else { 1.5 },
        radius: Radius::from(radius),
    };
    if t.design != DesignId::Contrast && !t.borderless {
        style.shadow = Shadow {
            color: rgba(p.brass, if p.is_light { 0.22 } else { 0.30 }),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 15.0,
        };
    }
    style
}

/// Glowing accent-framed tile surface shown while Overview Dashboard Edit Mode (`✦ Customize`) is active.
pub fn editing_tile_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| eval_editing_tile(active_tokens())
}

fn eval_settings_nav_item(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
    let is_hovered = matches!(status, button::Status::Hovered);
    let is_pressed = matches!(status, button::Status::Pressed);
    if t.borderless {
        return nl_nav_item(t, active, status, 8.0);
    }
    let radius = if p.square_corners {
        0.0
    } else if t.is_firefly() || t.pill_controls {
        11.0
    } else {
        p.radius_ctl.max(9.0)
    };

    let (bg, txt, border_col, border_w, shadow) = if active {
        if t.design == DesignId::Contrast {
            (
                Background::Color(mix_color(rgb(p.raised), rgb(p.brass), 0.16)),
                rgb(p.brass_hi),
                rgb(p.brass),
                2.0,
                Shadow::default(),
            )
        } else if p.is_light {
            let top = mix_color(Color::WHITE, rgb(p.brass), 0.10);
            let bot = opaque_over(rgb(p.panel), rgb(p.brass), 0.14);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                rgb(p.brass),
                opaque_over(mix_color(top, bot, 0.5), rgb(p.brass), 0.58),
                1.0,
                Shadow {
                    color: rgba(p.brass, 0.14),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                },
            )
        } else {
            let hi = if t.is_firefly() { 0x4c3a5c } else { p.raised };
            let lo = if t.is_firefly() { 0x352845 } else { p.panel };
            let top = mix_color(rgb(hi), rgb(p.brass_hi), 0.22);
            let bot = mix_color(rgb(lo), rgb(t.pink_rose), 0.12);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                rgb(p.brass_hi),
                opaque_over(mix_color(top, bot, 0.5), rgb(p.brass_hi), 0.62),
                1.0,
                Shadow {
                    color: rgba(p.brass, 0.22),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 12.0,
                },
            )
        }
    } else if is_hovered || is_pressed {
        let base_surface = card_surface_mid(t);
        let (bg, mid) = if p.is_light {
            let top = Color::WHITE;
            let bot = rgb(p.panel);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let hi = if t.is_firefly() { 0x3e3250 } else { p.raised };
            let top = opaque_over(base_surface, rgb(hi), if is_pressed { 0.55 } else { 0.80 });
            let bot = opaque_over(base_surface, rgb(p.panel), 0.56);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        (
            bg,
            rgb(p.ink),
            surface_hairline(mid, p.is_light, 0.16),
            1.0,
            Shadow::default(),
        )
    } else {
        (
            Background::Color(Color::TRANSPARENT),
            rgb(p.ink_2),
            Color::TRANSPARENT,
            0.0,
            Shadow::default(),
        )
    };

    button::Style {
        background: Some(bg),
        text_color: txt,
        border: Border {
            color: border_col,
            width: border_w,
            radius: Radius::from(radius),
        },
        shadow,
        snap: true,
    }
}

bool_button_cls!(settings_nav_item_cls, eval_settings_nav_item);

/// Modern left-sidebar navigation pill for the redesigned 2-pane categorized Settings view.
pub fn settings_nav_item_style(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_settings_nav_item(active_tokens(), active, theme, status)
}

/// Recessed instrument well (dark machined glass / inset tray).
pub fn well_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(glass_shade(0.30))),
                border: glass_edge(0.05, 14.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(p.well))),
                border: nl_border(12.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let (bg, mid) = if t.design == DesignId::Contrast {
            (Background::Color(rgb(p.well)), rgb(p.well))
        } else if p.is_light {
            let top = darken(p.well, 0.05);
            let bot = lighten(p.well, 0.12);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let base = if t.is_firefly() { 0x1b1627 } else { p.well };
            let top = darken(base, 0.20);
            let bot = rgb(base);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        let r = if p.square_corners {
            0.0
        } else if t.is_firefly() {
            12.0
        } else {
            p.radius_panel.max(10.0)
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: if t.design == DesignId::Contrast {
                    rgb(p.line)
                } else {
                    surface_hairline(mid, p.is_light, if p.is_light { 0.14 } else { 0.095 })
                },
                width: if t.design == DesignId::Contrast { 2.0 } else { 1.0 },
                radius: Radius::from(r),
            },
            text_color: Some(rgb(p.ink)),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Recessed dark stage well inside the `Lighting canvas` (`2×2`) hero tile (`12px` radius).
pub fn bento_stage_well_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(glass_shade(0.30))),
                border: glass_edge(0.05, 14.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(p.well))),
                border: nl_border(12.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let radius = if p.square_corners { 0.0 } else { 12.0 };
        let (bg, mid) = if t.is_firefly() {
            let top = rgb(0x161221);
            let bot = rgb(0x100d19);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(DIAG_150_RAD))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else if p.is_light {
            let c = darken(p.well, 0.04);
            (Background::Color(c), c)
        } else {
            let top = darken(p.well, 0.18);
            let bot = darken(p.well, 0.34);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(DIAG_150_RAD))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        let border_col = if t.design == DesignId::Contrast {
            rgb(p.line)
        } else {
            surface_hairline(mid, p.is_light, if p.is_light { 0.13 } else { 0.095 })
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: border_col,
                width: if t.design == DesignId::Contrast { 1.5 } else { 1.0 },
                radius: Radius::from(radius),
            },
            text_color: Some(rgb(p.ink)),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Ambient telemetry capsule for top-bar CPU/GPU readout.
pub fn ambient_pill_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(glass_fill(0.08))),
                border: glass_edge(0.10, 9.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(p.raised))),
                border: nl_border(8.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let radius = if p.square_corners { 0.0 } else { 999.0 };
        let (bg, mid) = if t.design == DesignId::Contrast {
            (Background::Color(rgb(p.well)), rgb(p.well))
        } else if p.is_light {
            let top = Color::WHITE;
            let bot = rgb(p.well);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let top = if t.is_firefly() { rgb(0x2a223b) } else { rgb(p.raised) };
            let bot = if t.is_firefly() { rgb(0x1b1628) } else { rgb(p.well) };
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        let border_col = if t.design == DesignId::Contrast {
            rgb(p.line)
        } else {
            surface_hairline(mid, p.is_light, if p.is_light { 0.16 } else { 0.13 })
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: border_col,
                width: if t.design == DesignId::Contrast { 2.0 } else { 1.0 },
                radius: Radius::from(radius),
            },
            text_color: Some(rgb(p.ink)),
            shadow: if t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: Color::from_rgba(
                        0.02,
                        0.01,
                        0.05,
                        if p.is_light { 0.08 } else { 0.30 },
                    ),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 6.0,
                }
            },
            snap: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Segmented Controls (`segmented_track_style` + `segmented_pill_style` + aliases)
// ---------------------------------------------------------------------------

/// Recessed well capsule for segmented controls (`Silent | Balanced | Performance`, `Curve | Steady | Auto`, `UI Scale`).
pub fn segmented_track_style(tokens: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(tokens);
    |_| {
        let tokens = active_tokens();
        let p = tokens.p;
        if tokens.glass {
            return container::Style {
                background: Some(Background::Color(glass_shade(0.26))),
                border: glass_edge(0.06, 11.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if tokens.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(p.well))),
                border: nl_border(10.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let radius = if p.square_corners { 0.0 } else { 999.0 };
        let (bg, mid) = if tokens.design == DesignId::Contrast {
            (Background::Color(rgb(p.well)), rgb(p.well))
        } else if p.is_light {
            let top = darken(p.well, 0.06);
            let bot = rgb(p.well);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let base = if tokens.is_firefly() { 0x191426 } else { p.well };
            let top = darken(base, 0.18);
            let bot = lighten(base, 0.02);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        let border_col = if tokens.design == DesignId::Contrast {
            rgb(p.line)
        } else {
            surface_hairline(mid, p.is_light, if p.is_light { 0.15 } else { 0.11 })
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: border_col,
                width: if tokens.design == DesignId::Contrast { 2.0 } else { 1.0 },
                radius: Radius::from(radius),
            },
            text_color: Some(rgb(p.ink)),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

fn eval_segmented_pill(
    tokens: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = tokens.p;
    let is_hovered = matches!(status, button::Status::Hovered);
    let is_pressed = matches!(status, button::Status::Pressed);
    if tokens.chapters() {
        let (bg, fg) = if active {
            (rgb(if is_pressed { p.ink } else { p.brass_hi }), rgb(if p.is_light { 0xfffdf7 } else { 0x100f16 }))
        } else if is_hovered || is_pressed {
            (rgb(mix_hex(p.raised, p.ink, 0.10)), rgb(p.ink))
        } else {
            (Color::TRANSPARENT, rgb(p.ink_2))
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: nl_border(5.0),
            shadow: Shadow::default(),
            snap: true,
        };
    }
    if tokens.glass {
        let (bg, txt) = if active {
            (glass_fill(if is_hovered { 0.19 } else { 0.15 }), rgb(p.ink))
        } else if is_pressed {
            (glass_shade(0.2), rgb(p.ink))
        } else if is_hovered {
            (glass_fill(0.07), rgb(p.ink))
        } else {
            (Color::TRANSPARENT, rgb(p.ink_2))
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: txt,
            border: if active { glass_edge(0.14, 8.0) } else { nl_border(8.0) },
            shadow: Shadow::default(),
            snap: true,
        };
    }
    if tokens.borderless {
        let (bg, txt) = if active {
            (
                opaque_over(rgb(p.raised), rgb(p.brass), if is_hovered { 0.22 } else { 0.17 }),
                rgb(p.brass_hi),
            )
        } else if is_pressed {
            (rgb(p.panel), rgb(p.ink))
        } else if is_hovered {
            (mix_color(rgb(p.well), rgb(p.raised), 0.75), rgb(p.ink))
        } else {
            (Color::TRANSPARENT, rgb(p.ink_2))
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: txt,
            border: nl_border(8.0),
            shadow: Shadow::default(),
            snap: true,
        };
    }
    let radius = if p.square_corners { 0.0 } else { 999.0 };

    if tokens.design == DesignId::Contrast {
        return button::Style {
            background: Some(Background::Color(if active {
                rgb(p.raised)
            } else if is_hovered || is_pressed {
                rgb(0x202020)
            } else {
                Color::TRANSPARENT
            })),
            text_color: rgb(if active { p.brass_hi } else { p.ink_2 }),
            border: Border {
                color: if active { rgb(p.brass) } else { Color::TRANSPARENT },
                width: if active { 1.5 } else { 0.0 },
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    if active {
        let (bg, border_c, shadow, txt) = if p.is_light {
            let top = Color::WHITE;
            let bot = mix_color(rgb(p.raised), rgb(p.brass), 0.06);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                opaque_over(mix_color(top, bot, 0.5), rgb(p.brass), 0.56),
                Shadow {
                    color: Color::from_rgba(0.18, 0.14, 0.08, 0.15),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 7.0,
                },
                rgb(p.brass),
            )
        } else {
            let hi = if tokens.is_firefly() {
                rgb(0x4d3c5e)
            } else {
                rgb(p.raised)
            };
            let lo = if tokens.is_firefly() {
                rgb(0x342845)
            } else {
                rgb(p.panel)
            };
            let top = if is_pressed {
                mix_color(lo, rgb(p.brass), 0.15)
            } else {
                mix_color(
                    mix_color(hi, rgb(p.brass_hi), if is_hovered { 0.28 } else { 0.20 }),
                    Color::WHITE,
                    0.12,
                )
            };
            let bot = mix_color(lo, rgb(p.brass), if is_pressed { 0.20 } else { 0.12 });
            let edge = mix_color(rgb(p.brass_hi), Color::WHITE, 0.24);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                opaque_over(mix_color(top, bot, 0.5), edge, 0.62),
                Shadow {
                    color: rgba(p.brass, if is_pressed { 0.12 } else { 0.24 }),
                    offset: Vector::new(0.0, if is_pressed { 1.0 } else { 2.0 }),
                    blur_radius: if is_pressed { 4.0 } else { 8.0 },
                },
                rgb(p.brass_hi),
            )
        };

        return button::Style {
            background: Some(bg),
            text_color: txt,
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow,
            snap: true,
        };
    }

    if is_hovered || is_pressed {
        let track_mid = if p.is_light {
            rgb(p.well)
        } else if tokens.is_firefly() {
            rgb(0x181325)
        } else {
            rgb(p.well)
        };
        let fill = if p.is_light {
            opaque_over(track_mid, Color::WHITE, if is_pressed { 0.45 } else { 0.72 })
        } else {
            let hi = if tokens.is_firefly() { 0x3b304e } else { p.raised };
            opaque_over(track_mid, rgb(hi), if is_pressed { 0.48 } else { 0.68 })
        };
        return button::Style {
            background: Some(Background::Color(fill)),
            text_color: rgb(p.ink),
            border: Border {
                color: surface_hairline(fill, p.is_light, 0.12),
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: Shadow::default(),
            snap: true,
        };
    }

    button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: rgb(p.ink_2),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(radius),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

bool_button_cls!(segmented_pill_cls, eval_segmented_pill);

/// Tactile raised segment button inside `segmented_track_style`.
pub fn segmented_pill_style(
    tokens: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(tokens);
    move |theme, status| eval_segmented_pill(active_tokens(), active, theme, status)
}

/// Legacy alias for `segmented_track_style`.
pub fn segmented_rail_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    segmented_track_style(t)
}

/// Legacy alias for `segmented_pill_style`.
pub fn segmented_item_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    segmented_pill_style(t, active)
}

pub fn banner_style(t: DesignTokens, accent: u32) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(accent_wash(accent, 0.16))),
                border: glass_edge(0.10, 14.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(opaque_over(rgb(p.panel), rgb(accent), 0.13))),
                border: nl_border(12.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let base = card_surface_mid(t);
        let left = opaque_over(base, rgb(accent), if p.is_light { 0.18 } else { 0.22 });
        let right = opaque_over(base, rgb(accent), if p.is_light { 0.08 } else { 0.10 });
        let bg = Background::Gradient(Gradient::Linear(
            Linear::new(Radians(FRAC_PI_2))
                .add_stop(0.0, left)
                .add_stop(1.0, right),
        ));
        container::Style {
            background: Some(bg),
            border: Border {
                color: opaque_over(left, rgb(accent), 0.62),
                width: 1.0,
                radius: Radius::from(if p.square_corners { 0.0 } else { 12.0 }),
            },
            text_color: Some(rgb(p.ink)),
            shadow: if t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: rgba(accent, 0.14),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 12.0,
                }
            },
            snap: true,
        }
    }
}

fn eval_active_card_box(t: DesignTokens, active: bool, _theme: &Theme) -> container::Style {
    if !active {
        return build_diagonal_card_style(t, None, false, panel_radius(t), false);
    }
    let p = t.p;
    if t.glass {
        return container::Style {
            background: Some(Background::Color(accent_wash(p.brass, 0.12))),
            border: Border {
                color: rgba(p.brass_hi, 0.85),
                width: 1.5,
                radius: Radius::from(panel_radius(t)),
            },
            text_color: Some(rgb(p.ink)),
            ..Default::default()
        };
    }
    let mut style = build_diagonal_card_style(t, Some(p.brass), true, panel_radius(t), false);
    style.border = Border {
        color: opaque_over(
            card_surface_mid(t),
            rgb(if p.is_light { p.brass } else { p.brass_hi }),
            0.76,
        ),
        width: 1.5,
        radius: Radius::from(panel_radius(t)),
    };
    if t.design != DesignId::Contrast && !t.borderless {
        style.shadow = Shadow {
            color: rgba(if t.is_firefly() { t.pink_rose } else { p.brass }, 0.22),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        };
    }
    style
}

bool_container_cls!(active_card_box_cls, eval_active_card_box);

pub fn active_card_box(t: DesignTokens, active: bool) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |theme| eval_active_card_box(active_tokens(), active, theme)
}

/// Soft dusk scrim overlay for the Firefly hero banner (`#221d30` left -> transparent right).
pub fn hero_scrim_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let left_hex = 0x221d30;
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(FRAC_PI_2))
                    .add_stop(0.0, rgba(left_hex, 0.96))
                    .add_stop(0.46, rgba(left_hex, 0.72))
                    .add_stop(0.76, rgba(left_hex, 0.14))
                    .add_stop(1.0, rgba(left_hex, 0.0)),
            ))),
            border: Border {
                radius: Radius::from(panel_radius(t)),
                ..Default::default()
            },
            text_color: Some(rgb(0xfff4e4)),
            ..Default::default()
        }
    }
}

fn eval_chip_style(t: DesignTokens, accent: Option<u32>) -> container::Style {
    let p = t.p;
    if t.glass {
        let (bg, txt) = match accent {
            Some(c) => (accent_wash(c, 0.17), rgb(mix_hex(c, 0xffffff, 0.35))),
            None => (glass_fill(0.08), rgb(p.ink_2)),
        };
        return container::Style {
            background: Some(Background::Color(bg)),
            border: nl_border(7.0),
            text_color: Some(txt),
            ..Default::default()
        };
    }
    if t.borderless {
        let (bg, txt) = match accent {
            Some(c) => (
                opaque_over(rgb(p.panel), rgb(c), 0.15),
                rgb(mix_hex(c, 0xffffff, 0.30)),
            ),
            None => (rgb(p.raised), rgb(p.ink_2)),
        };
        return container::Style {
            background: Some(Background::Color(bg)),
            border: nl_border(6.0),
            text_color: Some(txt),
            ..Default::default()
        };
    }
    let radius = if p.square_corners { 0.0 } else { 999.0 };
    let base = card_surface_mid(t);
    let (bg, border_c, txt_c) = match accent {
        Some(c) => {
            let top = opaque_over(base, rgb(c), if p.is_light { 0.16 } else { 0.22 });
            let bot = opaque_over(base, rgb(c), if p.is_light { 0.09 } else { 0.13 });
            let mid = mix_color(top, bot, 0.5);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                opaque_over(mid, rgb(c), if p.is_light { 0.48 } else { 0.52 }),
                rgb(if p.is_light {
                    mix_hex(c, 0x1a1612, 0.28)
                } else {
                    mix_hex(c, 0xffffff, 0.22)
                }),
            )
        }
        None => {
            let top = if p.is_light {
                Color::WHITE
            } else if t.is_firefly() {
                rgb(0x322944)
            } else {
                lighten(p.well, 0.08)
            };
            let bot = if p.is_light {
                rgb(p.well)
            } else if t.is_firefly() {
                rgb(0x231c31)
            } else {
                rgb(p.well)
            };
            let mid = mix_color(top, bot, 0.5);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                surface_hairline(mid, p.is_light, if p.is_light { 0.16 } else { 0.14 }),
                rgb(p.ink_2),
            )
        }
    };
    container::Style {
        background: Some(bg),
        border: Border {
            color: border_c,
            width: 1.0,
            radius: Radius::from(radius),
        },
        text_color: Some(txt_c),
        shadow: Shadow::default(),
        snap: true,
    }
}

#[inline]
pub fn chip_cls(accent: Option<u32>) -> container::StyleFn<'static, Theme> {
    fn plain(_: &Theme) -> container::Style {
        eval_chip_style(active_tokens(), None)
    }
    match accent {
        None => Box::new(plain),
        Some(c) => Box::new(move |_| eval_chip_style(active_tokens(), Some(c))),
    }
}

/// Tactile badge pill (used for "IN USE", "Whole rig", automation sentence tokens, index chips).
pub fn chip_style(t: DesignTokens, accent: Option<u32>) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |_| eval_chip_style(active_tokens(), accent)
}

// ---------------------------------------------------------------------------
// Tactile Milled-Hardware Buttons
// ---------------------------------------------------------------------------

/// Flagship primary action button: vertical anodized gradient (`mix(accent_hi, WHITE, 0.16)` -> `accent`),
/// crisp top-lit border (`mix(accent_hi, WHITE, 0.38)`), warm grounded shadow, hover lift, and physical press.
pub fn btn_primary(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    |_, status| eval_btn_primary(active_tokens(), status)
}

fn eval_btn_primary(t: DesignTokens, status: button::Status) -> button::Style {
    let p = t.p;
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_pressed = matches!(status, button::Status::Pressed);
        let is_disabled = matches!(status, button::Status::Disabled);
        let radius = t.ctl_radius();

        if t.borderless {
            let accent = rgb(p.brass);
            let bg = if is_disabled {
                opaque_over(rgb(p.panel), accent, 0.38)
            } else if is_pressed {
                mix_color(accent, Color::BLACK, 0.14)
            } else if is_hovered {
                mix_color(accent, Color::WHITE, 0.14)
            } else {
                accent
            };
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color {
                    a: if is_disabled { 0.6 } else { 1.0 },
                    ..rgb(t.primary_ink)
                },
                border: nl_border(radius),
                shadow: Shadow::default(),
                snap: true,
            };
        }

        if t.design == DesignId::Contrast {
            return button::Style {
                background: Some(Background::Color(rgb(if is_hovered {
                    p.brass_hi
                } else {
                    p.brass
                }))),
                text_color: rgb(t.primary_ink),
                border: Border {
                    color: rgb(p.ink),
                    width: 2.0,
                    radius: Radius::from(radius),
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let accent = rgb(p.brass);
        let accent_hi = rgb(p.brass_hi);

        let (top, mid, bot, border_col, shadow) = if is_pressed {
            (
                mix_color(accent, Color::BLACK, 0.18),
                mix_color(accent, Color::BLACK, 0.06),
                mix_color(accent_hi, accent, 0.55),
                mix_color(accent_hi, Color::WHITE, 0.18),
                Shadow {
                    color: rgba(p.brass, 0.18),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 4.0,
                },
            )
        } else if is_hovered {
            (
                mix_color(accent_hi, Color::WHITE, 0.28),
                mix_color(accent_hi, Color::WHITE, 0.08),
                mix_color(accent, accent_hi, 0.32),
                mix_color(accent_hi, Color::WHITE, 0.52),
                Shadow {
                    color: rgba(p.brass, if p.is_light { 0.32 } else { 0.42 }),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 16.0,
                },
            )
        } else {
            (
                mix_color(accent_hi, Color::WHITE, 0.16),
                mix_color(accent_hi, accent, 0.38),
                accent,
                mix_color(accent_hi, Color::WHITE, 0.38),
                Shadow {
                    color: rgba(p.brass, if p.is_light { 0.24 } else { 0.30 }),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 12.0,
                },
            )
        };

        let base_mid = card_surface_mid(t);
        let eff_top = if is_disabled { opaque_over(base_mid, top, 0.48) } else { top };
        let eff_mid = if is_disabled { opaque_over(base_mid, mid, 0.48) } else { mid };
        let eff_bot = if is_disabled { opaque_over(base_mid, bot, 0.48) } else { bot };
        let eff_border = if is_disabled {
            opaque_over(base_mid, border_col, 0.48)
        } else {
            border_col
        };

        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, eff_top)
                    .add_stop(0.48, eff_mid)
                    .add_stop(1.0, eff_bot),
            ))),
            text_color: Color {
                a: if is_disabled { 0.55 } else { 1.0 },
                ..rgb(t.primary_ink)
            },
            border: Border {
                color: eff_border,
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: if is_disabled { Shadow::default() } else { shadow },
        snap: true,
    }
}

/// Alias for `btn_primary` matching Linear/Raycast theme conventions.
pub fn primary_button_style(tokens: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    btn_primary(tokens)
}

fn eval_btn_secondary(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    build_tactile_secondary_btn(t, active, status, t.ctl_radius(), false)
}

bool_button_cls!(btn_secondary_cls, eval_btn_secondary);

/// Tactile secondary button with vertical glass-metal bevel, top-lit hairline, grounded shadow, and physical press.
pub fn btn_secondary(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_btn_secondary(active_tokens(), active, theme, status)
}

/// Alias for `btn_secondary`.
pub fn secondary_button_style(
    tokens: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    btn_secondary(tokens, active)
}

/// Text and drawn icons share an ink that stays legible on the deepest
/// pressed tint. Other designs keep the original hot color for icons.
pub(crate) fn danger_ink(t: DesignTokens) -> Color {
    if t.chapters() {
        rgb(if t.p.is_light { 0x641405 } else { 0xfff3e1 })
    } else {
        rgb(t.p.hot)
    }
}

/// Tactile ruby-anodized destructive action button.
pub fn btn_danger(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let p = t.p;
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_pressed = matches!(status, button::Status::Pressed);
        let hot = rgb(p.hot);
        let base = card_surface_mid(t);
        if t.glass {
            let a = if is_pressed {
                0.34
            } else if is_hovered {
                0.27
            } else {
                0.18
            };
            return button::Style {
                background: Some(Background::Color(rgba(p.hot, a))),
                text_color: mix_color(hot, Color::WHITE, 0.30),
                border: glass_edge(0.08, t.ctl_radius()),
                shadow: Shadow::default(),
                snap: true,
            };
        }
        if t.borderless {
            let amt = if is_pressed {
                0.34
            } else if is_hovered {
                0.27
            } else {
                0.17
            };
            return button::Style {
                background: Some(Background::Color(opaque_over(rgb(p.raised), hot, amt))),
                text_color: if t.chapters() {
                    danger_ink(t)
                } else {
                    mix_color(hot, Color::WHITE, 0.25)
                },
                border: nl_border(t.ctl_radius()),
                shadow: Shadow::default(),
                snap: true,
            };
        }
        let (top, bot) = if is_pressed {
            (
                opaque_over(base, hot, 0.22),
                opaque_over(base, hot, 0.34),
            )
        } else if is_hovered {
            (
                opaque_over(base, mix_color(hot, Color::WHITE, 0.14), 0.38),
                opaque_over(base, hot, 0.24),
            )
        } else {
            (
                opaque_over(base, mix_color(hot, Color::WHITE, 0.08), 0.26),
                opaque_over(base, hot, 0.15),
            )
        };
        let mid = mix_color(top, bot, 0.5);
        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(1.0, bot),
            ))),
            text_color: if is_hovered {
                mix_color(hot, Color::WHITE, if p.is_light { 0.0 } else { 0.22 })
            } else {
                hot
            },
            border: Border {
                color: opaque_over(mid, hot, if is_hovered { 0.85 } else { 0.58 }),
                width: 1.0,
                radius: Radius::from(t.ctl_radius()),
            },
            shadow: if is_pressed || t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: rgba(p.hot, if is_hovered { 0.24 } else { 0.14 }),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                }
            },
            snap: true,
        }
    }
}

fn eval_btn_ghost(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let radius = if t.p.square_corners { 0.0 } else { 999.0 };
    build_tactile_secondary_btn(t, active, status, radius, true)
}

bool_button_cls!(btn_ghost_cls, eval_btn_ghost);

/// Low-profile tactile micro-capsule button (soft smoked glass at rest, full glass-metal bevel on hover/press).
pub fn btn_ghost(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_btn_ghost(active_tokens(), active, theme, status)
}

fn eval_card_button(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_pressed = matches!(status, button::Status::Pressed);
        let radius = if p.square_corners {
            0.0
        } else if t.is_firefly() {
            13.0
        } else {
            p.radius_panel.max(11.0)
        };

        if t.glass {
            let bg = if is_pressed {
                glass_shade(0.18)
            } else if active {
                accent_wash(p.brass, if is_hovered { 0.20 } else { 0.15 })
            } else if is_hovered {
                glass_fill(0.11)
            } else {
                glass_fill(0.06)
            };
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: rgb(p.ink),
                border: if active {
                    Border {
                        color: rgb(p.brass_hi),
                        width: 1.5,
                        radius: Radius::from(radius.min(14.0)),
                    }
                } else {
                    glass_edge(if is_hovered { 0.18 } else { 0.10 }, radius.min(14.0))
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }
        if t.borderless {
            let mut bg = rgb(p.panel);
            if is_pressed {
                bg = rgb(p.well);
            } else if is_hovered {
                bg = mix_color(bg, rgb(p.raised), 0.65);
            }
            if active {
                bg = opaque_over(bg, rgb(p.brass), 0.10);
            }
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: rgb(p.ink),
                border: Border {
                    color: if active { rgb(p.brass_hi) } else { Color::TRANSPARENT },
                    width: if active { 1.5 } else { 0.0 },
                    radius: Radius::from(radius.min(12.0)),
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let card = build_diagonal_card_style(
            t,
            if active { Some(p.brass) } else { None },
            is_hovered || active,
            radius,
            active,
        );
        let mid = card_surface_mid(t);

        let border_col = if t.design == DesignId::Contrast {
            if active { rgb(p.brass) } else { rgb(p.line) }
        } else if active {
            opaque_over(mid, rgb(if p.is_light { p.brass } else { p.brass_hi }), 0.86)
        } else if is_hovered {
            let base = surface_hairline(mid, p.is_light, 0.24);
            opaque_over(base, rgb(if p.is_light { p.brass } else { t.pink_rose }), 0.30)
        } else {
            card.border.color
        };

        let shadow = if is_pressed || t.design == DesignId::Contrast {
            Shadow::default()
        } else if active {
            Shadow {
                color: rgba(p.brass, if p.is_light { 0.20 } else { 0.28 }),
                offset: Vector::new(0.0, if is_hovered { 4.0 } else { 3.0 }),
                blur_radius: if is_hovered { 16.0 } else { 12.0 },
            }
        } else {
            Shadow {
                color: Color::from_rgba(
                    0.02,
                    0.01,
                    0.05,
                    if p.is_light { 0.09 } else { 0.34 },
                ),
                offset: Vector::new(0.0, if is_hovered { 4.0 } else { 2.5 }),
                blur_radius: if is_hovered { 12.0 } else { 8.0 },
            }
        };

        button::Style {
            background: card.background,
            text_color: rgb(p.ink),
            border: Border {
                color: border_col,
                width: if t.design == DesignId::Contrast {
                    2.0
                } else if active {
                    1.5
                } else {
                    1.0
                },
                radius: Radius::from(radius),
            },
        shadow,
        snap: true,
    }
}

bool_button_cls!(card_button_cls, eval_card_button);

/// Interactive card button (Profiles, Effect cards, Starter ideas, Settings Design cards).
pub fn card_button(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_card_button(active_tokens(), active, theme, status)
}

/// Legacy top navigation tab button delegating to `nav_tab_style`.
pub fn nav_tab_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    nav_tab_style(t, active)
}

fn eval_power_circle(
    t: DesignTokens,
    on: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
    let radius = if p.square_corners { 0.0 } else { 999.0 };
    if on {
        let mut s = eval_btn_primary(t, status);
        s.border.radius = Radius::from(radius);
        if !matches!(status, button::Status::Pressed)
            && t.design != DesignId::Contrast
            && !t.borderless
        {
            let hovered = matches!(status, button::Status::Hovered);
            s.shadow = Shadow {
                color: rgba(p.brass, if hovered { 0.52 } else { 0.36 }),
                offset: Vector::new(0.0, 2.0),
                blur_radius: if hovered { 15.0 } else { 12.0 },
            };
        }
        s
    } else {
        build_tactile_secondary_btn(t, false, status, radius, false)
    }
}

bool_button_cls!(power_circle_cls, eval_power_circle);

/// Circular Power orb button (`36x36` luminous anodized apricot-gold when ON, milled dark glass when OFF).
pub fn power_circle_btn(
    t: DesignTokens,
    on: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_power_circle(active_tokens(), on, theme, status)
}

// ---------------------------------------------------------------------------
// Illuminated Sliders, Checkboxes, Pill Toggles & Recessed Inputs
// ---------------------------------------------------------------------------

fn eval_toggle_track(
    t: DesignTokens,
    on: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_pressed = matches!(status, button::Status::Pressed);
        let radius = if p.square_corners { 0.0 } else { 999.0 };
        if t.borderless {
            let bg = if on {
                if is_hovered {
                    mix_color(rgb(p.brass), Color::WHITE, 0.12)
                } else {
                    rgb(p.brass)
                }
            } else if t.glass {
                glass_fill(if is_hovered || is_pressed { 0.22 } else { 0.15 })
            } else if is_hovered || is_pressed {
                lighten(p.raised, 0.10)
            } else {
                lighten(p.raised, 0.04)
            };
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::TRANSPARENT,
                border: nl_border(radius),
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let base = card_surface_mid(t);
        let (bg, mid) = if on {
            let left = if t.is_firefly() {
                mix_color(rgb(t.pink_rose), rgb(p.brass), 0.35)
            } else {
                rgb(p.brass)
            };
            let right = if is_hovered {
                mix_color(rgb(p.brass_hi), Color::WHITE, 0.20)
            } else {
                rgb(p.brass_hi)
            };
            let l_op = opaque_over(base, left, if p.is_light { 0.88 } else { 0.78 });
            let r_op = opaque_over(base, right, if p.is_light { 0.94 } else { 0.90 });
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(FRAC_PI_2))
                        .add_stop(0.0, l_op)
                        .add_stop(1.0, r_op),
                )),
                mix_color(l_op, r_op, 0.5),
            )
        } else if p.is_light {
            let top = darken(p.well, 0.08);
            let bot = rgb(if is_hovered { p.raised } else { p.well });
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let w_hex = if t.is_firefly() { 0x1b1528 } else { p.well };
            let top = darken(w_hex, 0.22);
            let bot = if is_hovered { lighten(w_hex, 0.08) } else { rgb(w_hex) };
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };

        button::Style {
            background: Some(bg),
            text_color: Color::TRANSPARENT,
            border: Border {
                color: if on {
                    mix_color(rgb(p.brass_hi), Color::WHITE, 0.26)
                } else {
                    surface_hairline(mid, p.is_light, if is_hovered { 0.24 } else { 0.16 })
                },
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: if on && !is_pressed && t.design != DesignId::Contrast {
                Shadow {
                    color: rgba(p.brass, if is_hovered { 0.38 } else { 0.28 }),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 10.0,
                }
            } else {
                Shadow::default()
            },
            snap: true,
        }
    }

bool_button_cls!(toggle_track_cls, eval_toggle_track);

/// Custom tactile Pill Toggle Switch (`42x22`) track button style.
pub fn toggle_track_btn(
    t: DesignTokens,
    on: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_toggle_track(active_tokens(), on, theme, status)
}

fn eval_toggle_knob(t: DesignTokens, on: bool, _theme: &Theme) -> container::Style {
    let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 999.0 };
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(rgb(if !on {
                    p.ink_3
                } else if t.chapters() {
                    t.primary_ink
                } else {
                    0xfffaf6
                }))),
                border: nl_border(radius),
                shadow: Shadow::default(),
                snap: true,
                ..Default::default()
            };
        }
        let (bg, knob_mid) = if on {
            let top = Color::WHITE;
            let bot = mix_color(rgb(p.brass_hi), Color::WHITE, 0.62);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let top = lighten(p.ink_2, 0.22);
            let bot = rgb(p.ink_3);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: if on {
                    mix_color(rgb(p.brass_hi), Color::WHITE, 0.45)
                } else {
                    opaque_over(knob_mid, rgb(p.ground), 0.38)
                },
                width: 1.0,
                radius: Radius::from(radius),
            },
            shadow: if t.design == DesignId::Contrast {
                Shadow::default()
            } else {
                Shadow {
                    color: if on {
                        rgba(p.brass, 0.48)
                    } else {
                        Color::from_rgba(0.0, 0.0, 0.0, 0.35)
                    },
                    offset: Vector::new(0.0, 1.5),
                    blur_radius: 5.0,
                }
            },
        snap: true,
        ..Default::default()
    }
}

bool_container_cls!(toggle_knob_cls, eval_toggle_knob);

/// Elevated `16px` pearl thumb inside `pill_toggle`.
pub fn toggle_knob_style(t: DesignTokens, on: bool) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |theme| eval_toggle_knob(active_tokens(), on, theme)
}

/// Tactile jewel-lit circular color swatch button.
pub fn swatch_btn(
    col: [u8; 3],
    selected: bool,
    t: DesignTokens,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |_, status| {
        let t = active_tokens();
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let c = Color::from_rgb8(col[0], col[1], col[2]);
        let top = mix_color(c, Color::WHITE, if hovered { 0.26 } else { 0.16 });
        let bot = mix_color(c, Color::BLACK, if pressed { 0.18 } else { 0.08 });
        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, top)
                    .add_stop(0.55, c)
                    .add_stop(1.0, bot),
            ))),
            text_color: Color::TRANSPARENT,
            border: Border {
                color: if selected {
                    Color::WHITE
                } else if hovered {
                    mix_color(c, Color::WHITE, 0.55)
                } else {
                    surface_hairline(c, t.p.is_light, 0.24)
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: Radius::from(if t.p.square_corners { 0.0 } else { 999.0 }),
            },
            shadow: if selected || hovered {
                Shadow {
                    color: Color {
                        a: if selected { 0.52 } else { 0.32 },
                        ..c
                    },
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: if selected { 10.0 } else { 7.0 },
                }
            } else {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.26),
                    offset: Vector::new(0.0, 1.5),
                    blur_radius: 4.0,
                }
            },
            snap: true,
        }
    }
}

/// Lush illuminated hardware slider (`5.5px` active rail + elevated `16px` pearl-bevel thumb).
pub fn slider_style(t: DesignTokens) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let p = t.p;
        let active = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
        if t.borderless {
            return slider::Style {
                rail: slider::Rail {
                    backgrounds: (
                        Background::Color(rgb(p.brass)),
                        Background::Color(if t.glass {
                            glass_fill(0.16)
                        } else {
                            lighten(p.raised, 0.05)
                        }),
                    ),
                    width: 4.0,
                    border: nl_border(999.0),
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle {
                        radius: if active { 8.0 } else { 7.0 },
                    },
                    background: Background::Color(rgb(0xfffaf6)),
                    border_width: if active { 3.0 } else if t.chapters() { 1.8 } else { 0.0 },
                    border_color: rgb(if t.chapters() { p.brass_hi } else { p.brass }),
                },
            };
        }

        let active_rail = if t.is_firefly() {
            Background::Gradient(Gradient::Linear(
                Linear::new(Radians(FRAC_PI_2))
                    .add_stop(0.0, rgb(t.pink_rose))
                    .add_stop(0.55, rgb(p.brass))
                    .add_stop(1.0, mix_color(rgb(p.brass_hi), Color::WHITE, 0.20)),
            ))
        } else if t.design == DesignId::Contrast {
            Background::Color(rgb(p.brass))
        } else {
            Background::Gradient(Gradient::Linear(
                Linear::new(Radians(FRAC_PI_2))
                    .add_stop(0.0, mix_color(rgb(p.brass), Color::BLACK, 0.08))
                    .add_stop(1.0, mix_color(rgb(p.brass_hi), Color::WHITE, 0.16)),
            ))
        };

        let (inactive_rail, well_mid) = if p.is_light {
            let top = darken(p.well, 0.08);
            let bot = rgb(p.well);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let well_hex = if t.is_firefly() { 0x191426 } else { p.well };
            let top = darken(well_hex, 0.24);
            let bot = lighten(well_hex, 0.03);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };

        let thumb_bg = if t.design == DesignId::Contrast {
            Background::Color(rgb(if active { p.brass_hi } else { p.ink }))
        } else {
            Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, Color::WHITE)
                    .add_stop(
                        0.55,
                        mix_color(rgb(p.brass_hi), Color::WHITE, if active { 0.68 } else { 0.52 }),
                    )
                    .add_stop(
                        1.0,
                        mix_color(rgb(p.brass_hi), Color::WHITE, if active { 0.36 } else { 0.18 }),
                    ),
            ))
        };

        slider::Style {
            rail: slider::Rail {
                backgrounds: (active_rail, inactive_rail),
                width: 5.5,
                border: Border {
                    color: if t.design == DesignId::Contrast {
                        rgb(p.line)
                    } else {
                        surface_hairline(well_mid, p.is_light, if p.is_light { 0.16 } else { 0.12 })
                    },
                    width: 1.0,
                    radius: Radius::from(if p.square_corners { 0.0 } else { 999.0 }),
                },
            },
            handle: slider::Handle {
                shape: if p.square_corners {
                    slider::HandleShape::Rectangle {
                        width: 12,
                        border_radius: Radius::from(0.0),
                    }
                } else {
                    slider::HandleShape::Circle {
                        radius: if active { 8.5 } else { 8.0 },
                    }
                },
                background: thumb_bg,
                border_width: if active { 2.0 } else { 1.5 },
                border_color: if p.is_light {
                    rgb(p.brass)
                } else {
                    mix_color(rgb(p.brass), Color::WHITE, if active { 0.42 } else { 0.18 })
                },
            },
        }
    }
}

/// Recessed precision hardware text input well with crisp focus glow border.
pub fn text_input_style(t: DesignTokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let p = t.p;
        let focused = matches!(status, text_input::Status::Focused { .. });
        let hovered = matches!(status, text_input::Status::Hovered);
        if t.glass {
            return text_input::Style {
                background: Background::Color(glass_shade(if focused { 0.36 } else { 0.28 })),
                border: Border {
                    color: if focused {
                        rgb(p.brass_hi)
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, if hovered { 0.18 } else { 0.10 })
                    },
                    width: if focused { 1.5 } else { 1.0 },
                    radius: Radius::from(9.0),
                },
                icon: rgb(p.ink_3),
                placeholder: rgb(p.ink_3),
                value: rgb(p.ink),
                selection: rgba(p.brass, 0.36),
            };
        }
        if t.borderless {
            return text_input::Style {
                background: Background::Color(rgb(p.well)),
                border: Border {
                    color: if focused {
                        rgb(p.brass_hi)
                    } else if hovered {
                        lighten(p.line, 0.10)
                    } else {
                        rgb(p.line)
                    },
                    width: if focused { 1.5 } else { 1.0 },
                    radius: Radius::from(8.0),
                },
                icon: rgb(p.ink_3),
                placeholder: rgb(p.ink_3),
                value: rgb(p.ink),
                selection: rgba(p.brass, 0.34),
            };
        }

        let (bg, mid) = if t.design == DesignId::Contrast {
            (Background::Color(rgb(p.well)), rgb(p.well))
        } else if p.is_light {
            let top = if focused { Color::WHITE } else { darken(p.well, 0.03) };
            let bot = if focused { Color::WHITE } else { lighten(p.panel, 0.30) };
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let well_hex = if t.is_firefly() { 0x1a1527 } else { p.well };
            let top = darken(well_hex, if focused { 0.10 } else { 0.20 });
            let bot = if focused { lighten(well_hex, 0.05) } else { rgb(well_hex) };
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };

        let border_col = if focused {
            rgb(if p.is_light { p.brass } else { p.brass_hi })
        } else if t.design == DesignId::Contrast {
            rgb(p.line)
        } else if hovered {
            surface_hairline(mid, p.is_light, 0.26)
        } else {
            surface_hairline(mid, p.is_light, if p.is_light { 0.16 } else { 0.13 })
        };

        text_input::Style {
            background: bg,
            border: Border {
                color: border_col,
                width: if focused { 1.5 } else { 1.0 },
                radius: Radius::from(if p.square_corners {
                    0.0
                } else {
                    t.ctl_radius().min(10.0)
                }),
            },
            icon: rgb(p.ink_3),
            placeholder: rgba(p.ink_3, 0.80),
            value: rgb(p.ink),
            selection: rgba(p.brass, 0.32),
        }
    }
}

/// Tactile beveled checkbox with crisp top-lit border.
pub fn checkbox_style(t: DesignTokens) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let p = t.p;
        let (is_checked, hovered) = match status {
            checkbox::Status::Active { is_checked } => (is_checked, false),
            checkbox::Status::Hovered { is_checked } => (is_checked, true),
            checkbox::Status::Disabled { is_checked } => (is_checked, false),
        };
        if t.glass {
            return checkbox::Style {
                background: Background::Color(if is_checked {
                    rgb(p.brass)
                } else if hovered {
                    glass_fill(0.12)
                } else {
                    glass_shade(0.25)
                }),
                icon_color: rgb(t.primary_ink),
                border: Border {
                    color: if is_checked {
                        rgb(p.brass)
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.22)
                    },
                    width: 1.0,
                    radius: Radius::from(5.0),
                },
                text_color: Some(rgb(p.ink)),
            };
        }
        if t.borderless {
            return checkbox::Style {
                background: Background::Color(if is_checked {
                    rgb(p.brass)
                } else if hovered {
                    rgb(p.raised)
                } else {
                    rgb(p.well)
                }),
                icon_color: rgb(t.primary_ink),
                border: Border {
                    color: if is_checked { rgb(p.brass) } else { rgb(p.line) },
                    width: 1.0,
                    radius: Radius::from(5.0),
                },
                text_color: Some(rgb(p.ink)),
            };
        }

        let (bg, mid) = if is_checked {
            let top = mix_color(rgb(p.brass_hi), Color::WHITE, if hovered { 0.26 } else { 0.16 });
            let bot = rgb(p.brass);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else if p.is_light {
            let top = if hovered { Color::WHITE } else { darken(p.well, 0.04) };
            let bot = rgb(if hovered { p.raised } else { p.well });
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let base = if t.is_firefly() { 0x1d172b } else { p.well };
            let top = if hovered { lighten(p.raised, 0.06) } else { darken(base, 0.16) };
            let bot = rgb(if hovered { p.panel } else { base });
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };

        checkbox::Style {
            background: bg,
            icon_color: rgb(t.primary_ink),
            border: Border {
                color: if is_checked {
                    mix_color(rgb(p.brass_hi), Color::WHITE, 0.35)
                } else if hovered {
                    opaque_over(mid, rgb(if p.is_light { p.brass } else { p.brass_hi }), 0.72)
                } else {
                    surface_hairline(mid, p.is_light, if p.is_light { 0.22 } else { 0.19 })
                },
                width: 1.0,
                radius: Radius::from(if p.square_corners { 0.0 } else { 5.0 }),
            },
            text_color: Some(rgb(p.ink)),
        }
    }
}

// ---------------------------------------------------------------------------
// Overlays, Command Palette, Masthead Pills & Bento Sub-Cards
// ---------------------------------------------------------------------------

/// Dimmed translucent dusk backdrop behind modal overlays (Command Palette & Shortcuts).
pub fn modal_backdrop_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let base = if t.p.is_light { 0x1a1712 } else { 0x0b0813 };
        container::Style {
            background: Some(Background::Color(rgba(base, 0.74))),
            ..Default::default()
        }
    }
}

/// Centered frosted glass modal frame for the Command Palette (`Ctrl+K`).
pub fn palette_modal_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(Color::from_rgba(0.085, 0.078, 0.125, 0.985))),
                border: glass_edge(0.13, 16.0),
                text_color: Some(rgb(p.ink)),
                shadow: modal_shadow(t),
                snap: true,
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(mix_color(rgb(p.panel), rgb(p.raised), 0.55))),
                border: Border {
                    color: rgb(p.line),
                    width: 1.0,
                    radius: Radius::from(14.0),
                },
                text_color: Some(rgb(p.ink)),
                shadow: modal_shadow(t),
                snap: true,
            };
        }
        let radius = if p.square_corners { 0.0 } else { 18.0 };
        let mut style = build_diagonal_card_style(t, Some(p.brass), false, radius, true);
        let mid = card_surface_mid(t);
        style.border = Border {
            color: if t.design == DesignId::Contrast {
                rgb(p.brass)
            } else if t.is_firefly() {
                opaque_over(mid, rgb(t.pink_rose), 0.52)
            } else {
                opaque_over(mid, rgb(p.brass_hi), 0.54)
            },
            width: if t.design == DesignId::Contrast { 2.0 } else { 1.0 },
            radius: Radius::from(radius),
        };
        style.shadow = modal_shadow(t);
        style
    }
}

fn eval_palette_row(
    t: DesignTokens,
    selected: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
        if t.borderless {
            return nl_nav_item(t, selected, status, 8.0);
        }
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let radius = if p.square_corners { 0.0 } else { 10.0 };
        let base = card_surface_mid(t);
        let (bg, border_c, txt) = if selected {
            let left = opaque_over(base, rgb(p.brass), 0.24);
            let right = opaque_over(
                base,
                rgb(if t.is_firefly() { t.pink_rose } else { p.brass_hi }),
                0.14,
            );
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(FRAC_PI_2))
                        .add_stop(0.0, left)
                        .add_stop(1.0, right),
                )),
                opaque_over(mix_color(left, right, 0.5), rgb(p.brass_hi), 0.62),
                rgb(p.ink),
            )
        } else if hovered {
            let top = opaque_over(base, rgb(p.raised), 0.78);
            let bot = opaque_over(base, rgb(p.panel), 0.56);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                surface_hairline(mix_color(top, bot, 0.5), p.is_light, 0.15),
                rgb(p.ink),
            )
        } else {
            (
                Background::Color(Color::TRANSPARENT),
                Color::TRANSPARENT,
                rgb(p.ink_2),
            )
        };
        button::Style {
            background: Some(bg),
            text_color: txt,
            border: Border {
                color: border_c,
                width: if selected || hovered { 1.0 } else { 0.0 },
                radius: Radius::from(radius),
            },
        shadow: Shadow::default(),
        snap: true,
    }
}

bool_button_cls!(palette_row_cls, eval_palette_row);

/// Interactive Command Palette list item row.
pub fn palette_row_btn(
    t: DesignTokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_palette_row(active_tokens(), selected, theme, status)
}

fn eval_pill_secondary(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let radius = if t.p.square_corners { 0.0 } else { 999.0 };
    build_tactile_secondary_btn(t, active, status, radius, false)
}

bool_button_cls!(shortcut_badge_cls, eval_pill_secondary);
bool_button_cls!(pill_action_cls, eval_pill_secondary);
bool_button_cls!(in_card_try_pill_cls, eval_pill_secondary);
bool_button_cls!(masthead_pill_cls, eval_pill_secondary);

/// Sleek tactile keycap / icon capsule button in the top appbar (`⌘K`, `UI Scale`, `Fullscreen`, `Mini`).
pub fn shortcut_badge_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_pill_secondary(active_tokens(), active, theme, status)
}

/// Frosted tactile action pill (`Customize`, `Sleep`, `Theater`).
pub fn pill_action_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_pill_secondary(active_tokens(), active, theme, status)
}

/// Elevated translucent Customize drawer panel on Overview.
pub fn drawer_panel_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(Color::from_rgba(0.085, 0.078, 0.125, 0.985))),
                border: glass_edge(0.13, 16.0),
                text_color: Some(rgb(p.ink)),
                shadow: modal_shadow(t),
                snap: true,
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(mix_color(rgb(p.panel), rgb(p.raised), 0.55))),
                border: Border {
                    color: rgb(p.line),
                    width: 1.0,
                    radius: Radius::from(14.0),
                },
                text_color: Some(rgb(p.ink)),
                shadow: modal_shadow(t),
                snap: true,
            };
        }
        let radius = panel_radius(t);
        let mut style = build_diagonal_card_style(t, Some(p.brass), false, radius, true);
        let mid = card_surface_mid(t);
        style.border.color = if t.design == DesignId::Contrast {
            rgb(p.brass)
        } else if t.is_firefly() {
            opaque_over(mid, rgb(t.pink_rose), 0.48)
        } else {
            opaque_over(mid, rgb(p.brass), 0.50)
        };
        style
    }
}

/// Floating bottom-right Toast notification pill.
pub fn toast_pill_style(t: DesignTokens, accent: u32) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(Color::from_rgba(0.11, 0.10, 0.16, 0.985))),
                border: glass_edge(0.14, 14.0),
                text_color: Some(rgb(p.ink)),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.02, 0.55),
                    offset: Vector::new(0.0, 10.0),
                    blur_radius: 28.0,
                },
                snap: true,
            };
        }
        if t.borderless {
            return container::Style {
                background: Some(Background::Color(lighten(p.raised, 0.04))),
                border: nl_border(12.0),
                text_color: Some(rgb(p.ink)),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.02, 0.55),
                    offset: Vector::new(0.0, 8.0),
                    blur_radius: 24.0,
                },
                snap: true,
            };
        }
        let (bg, mid) = if p.is_light {
            let top = Color::WHITE;
            let bot = rgb(p.panel);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        } else {
            let hi = if t.is_firefly() { 0x3f3050 } else { p.raised };
            let lo = if t.is_firefly() { 0x281f36 } else { p.panel };
            let top = mix_color(rgb(hi), rgb(accent), 0.12);
            let bot = rgb(lo);
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: opaque_over(mid, rgb(accent), 0.78),
                width: 1.0,
                radius: Radius::from(if p.square_corners { 0.0 } else { 999.0 }),
            },
            text_color: Some(rgb(p.ink)),
            shadow: Shadow {
                color: Color::from_rgba(0.03, 0.01, 0.07, 0.54),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 16.0,
            },
            snap: true,
        }
    }
}

/// Subtle frameless click target used inside composite cards.
pub fn btn_frameless(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    |_, status| {
        let t = active_tokens();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: rgb(if hovered { t.p.brass_hi } else { t.p.ink }),
            border: Border::default(),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

fn eval_profile_card_frame(t: DesignTokens, active: bool, _theme: &Theme) -> container::Style {
    let p = t.p;
    let radius = if p.square_corners {
        0.0
    } else if t.is_firefly() {
        13.0
    } else {
        p.radius_panel.max(11.0)
    };
    if t.glass {
        return container::Style {
            background: Some(Background::Color(if active {
                accent_wash(p.brass, 0.14)
            } else {
                glass_fill(0.06)
            })),
            border: if active {
                Border {
                    color: rgb(p.brass_hi),
                    width: 1.5,
                    radius: Radius::from(radius.min(14.0)),
                }
            } else {
                glass_edge(0.10, radius.min(14.0))
            },
            text_color: Some(rgb(p.ink)),
            ..Default::default()
        };
    }
    let mut style = build_diagonal_card_style(
        t,
        if active { Some(p.brass) } else { None },
        active,
        radius,
        active,
    );
    if active {
        style.border = Border {
            color: opaque_over(
                card_surface_mid(t),
                rgb(if p.is_light { p.brass } else { p.brass_hi }),
                0.85,
            ),
            width: if t.design == DesignId::Contrast { 2.0 } else { 1.5 },
            radius: Radius::from(radius),
        };
    }
    style
}

bool_container_cls!(profile_card_frame_cls, eval_profile_card_frame);

/// Interactive Profile card container housing both the Apply click area and the in-card `Try` pill.
pub fn profile_card_frame(t: DesignTokens, active: bool) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    move |theme| eval_profile_card_frame(active_tokens(), active, theme)
}

/// Tactile in-card pill button (used for `Try` badges inside Profile cards).
pub fn in_card_try_pill(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_pill_secondary(active_tokens(), active, theme, status)
}

/// Tactile capsule pill button for the floating Overview masthead (`Control center`, `✦ Customize`, `Workspaces`).
pub fn masthead_pill_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_pill_secondary(active_tokens(), active, theme, status)
}

fn eval_bento_profile_card(
    t: DesignTokens,
    active: bool,
    _theme: &Theme,
    status: button::Status,
) -> button::Style {
    let p = t.p;
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_pressed = matches!(status, button::Status::Pressed);
        let radius = if p.square_corners { 0.0 } else { 12.0 };

        if t.glass {
            let bg = if is_pressed {
                glass_shade(0.18)
            } else if active {
                accent_wash(p.brass, if is_hovered { 0.20 } else { 0.15 })
            } else if is_hovered {
                glass_fill(0.11)
            } else {
                glass_fill(0.06)
            };
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: rgb(p.ink),
                border: if active {
                    Border {
                        color: rgb(p.brass_hi),
                        width: 1.5,
                        radius: Radius::from(radius),
                    }
                } else {
                    glass_edge(if is_hovered { 0.18 } else { 0.10 }, radius)
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let card = build_diagonal_card_style(
            t,
            if active { Some(p.brass) } else { None },
            is_hovered || active,
            radius,
            active,
        );
        let mid = card_surface_mid(t);

        let border_col = if t.design == DesignId::Contrast {
            if active { rgb(p.brass) } else { rgb(p.line) }
        } else if active {
            opaque_over(mid, rgb(if p.is_light { p.brass } else { p.brass_hi }), 0.86)
        } else if is_hovered {
            surface_hairline(mid, p.is_light, 0.24)
        } else {
            surface_hairline(mid, p.is_light, if p.is_light { 0.13 } else { 0.11 })
        };

        button::Style {
            background: card.background,
            text_color: rgb(p.ink),
            border: Border {
                color: border_col,
                width: if t.design == DesignId::Contrast {
                    2.0
                } else if active {
                    1.5
                } else {
                    1.0
                },
                radius: Radius::from(radius),
            },
            shadow: if is_pressed || t.design == DesignId::Contrast {
                Shadow::default()
            } else if active {
                Shadow {
                    color: rgba(p.brass, 0.26),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 12.0,
                }
            } else {
                Shadow {
                    color: Color::from_rgba(
                        0.02,
                        0.01,
                        0.05,
                        if p.is_light { 0.08 } else { 0.32 },
                    ),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 7.0,
                }
            },
        snap: true,
    }
}

bool_button_cls!(bento_profile_card_cls, eval_bento_profile_card);

/// Tactile preset card button inside the `2×1` `Profiles` Bento tile & Lookbook swatches.
pub fn bento_profile_card_btn(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    set_active_tokens(t);
    move |theme, status| eval_bento_profile_card(active_tokens(), active, theme, status)
}

/// Subtle recessed glass strip for the live Activity Feed at the bottom of Overview.
pub fn activity_strip_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    set_active_tokens(t);
    |_| {
        let t = active_tokens();
        let p = t.p;
        if t.glass {
            return container::Style {
                background: Some(Background::Color(glass_shade(0.22))),
                border: glass_edge(0.06, 12.0),
                text_color: Some(rgb(p.ink)),
                ..Default::default()
            };
        }
        let (bg, mid) = if p.is_light {
            let c = rgb(p.well);
            (Background::Color(c), c)
        } else {
            let top = if t.is_firefly() { rgb(0x261f36) } else { rgb(p.panel) };
            let bot = if t.is_firefly() { rgb(0x1d172b) } else { rgb(p.well) };
            (
                Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(PI))
                        .add_stop(0.0, top)
                        .add_stop(1.0, bot),
                )),
                mix_color(top, bot, 0.5),
            )
        };
        container::Style {
            background: Some(bg),
            border: Border {
                color: surface_hairline(mid, p.is_light, if p.is_light { 0.14 } else { 0.10 }),
                width: 1.0,
                radius: Radius::from(if p.square_corners { 0.0 } else { 12.0 }),
            },
            text_color: Some(rgb(p.ink_2)),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_override_updates_tokens_and_readable_ink() {
        let rose = [244, 143, 177];
        let t = DesignTokens::for_appearance(DesignId::Firefly, Some(rose), false);
        assert_eq!(t.p.brass, 0xf48fb1);
        assert_eq!(t.accent_override, Some(rose));
        assert_eq!(t.primary_ink, 0x261722);

        let dark = [35, 50, 140];
        let td = DesignTokens::for_appearance(DesignId::Graphite, Some(dark), false);
        assert_eq!(td.primary_ink, 0xfff8fa);
    }

    #[test]
    fn compact_density_scales_spacing_and_padding() {
        let normal = DesignTokens::for_appearance(DesignId::Firefly, None, false);
        let compact = DesignTokens::for_appearance(DesignId::Firefly, None, true);
        assert!(compact.sp(12) < normal.sp(12));
        assert!(compact.pad(16) < normal.pad(16));
        assert!(compact.sp(2) >= 2);
        assert!(compact.pad(6) >= 6);
    }

    #[test]
    fn tactile_surfaces_docks_buttons_and_sliders_cover_all_designs() {
        let rose = [244, 143, 177];
        for design in DesignId::ALL {
            for ov in [None, Some(rose)] {
                let t = DesignTokens::for_appearance(design, ov, false);
                let theme = iced_theme_with_accent(design, ov);
                let p = panel_style(t)(&theme);
                let h = hero_panel_style(t)(&theme);
                let c = card_style(t)(&theme);
                let e = editing_tile_style(t)(&theme);
                let b = bento_tile_style(t, false)(&theme);
                let be = bento_tile_style(t, true)(&theme);
                let sw = bento_stage_well_style(t)(&theme);
                let rc = rich_instrument_card_style(t, Some(0xa5dece), false)(&theme);
                let rc_h = rich_instrument_card_style(t, Some(0xa5dece), true)(&theme);
                let dock = nav_dock_style(t)(&theme);
                let seg_tr = segmented_track_style(t)(&theme);

                assert!(p.background.is_some());
                assert!(h.background.is_some());
                assert!(c.background.is_some());
                assert!(e.background.is_some());
                assert!(b.background.is_some());
                assert!(be.background.is_some());
                assert!(sw.background.is_some());
                assert!(rc.background.is_some());
                assert!(rc_h.background.is_some());
                assert!(dock.background.is_some());
                assert!(seg_tr.background.is_some());
                assert!(e.border.width >= 1.5);

                if design != DesignId::Contrast && !t.borderless {
                    for card_shadow_blur in [
                        p.shadow.blur_radius,
                        h.shadow.blur_radius,
                        c.shadow.blur_radius,
                        b.shadow.blur_radius,
                        rc.shadow.blur_radius,
                        rc_h.shadow.blur_radius,
                    ] {
                        assert!(
                            (12.0..=16.0).contains(&card_shadow_blur),
                            "unexpected card blur_radius {card_shadow_blur} for {design:?}"
                        );
                    }
                } else {
                    assert_eq!(p.shadow.blur_radius, 0.0);
                    assert_eq!(h.shadow.blur_radius, 0.0);
                }

                // Primary & secondary button physical press states
                let pri_rest = btn_primary(t)(&theme, button::Status::Active);
                let pri_hover = btn_primary(t)(&theme, button::Status::Hovered);
                let pri_press = btn_primary(t)(&theme, button::Status::Pressed);
                assert!(pri_rest.background.is_some());
                assert!(pri_hover.shadow.blur_radius >= pri_rest.shadow.blur_radius);
                assert!(pri_press.shadow.blur_radius <= pri_rest.shadow.blur_radius);

                let sec_rest = btn_secondary(t, false)(&theme, button::Status::Active);
                let sec_press = btn_secondary(t, false)(&theme, button::Status::Pressed);
                assert!(sec_rest.background.is_some());
                assert_eq!(sec_press.shadow.blur_radius, 0.0);

                // Dock tabs & segmented pills
                let tab_on = nav_tab_style(t, true)(&theme, button::Status::Active);
                let tab_off = nav_tab_style(t, false)(&theme, button::Status::Active);
                let seg_on = segmented_pill_style(t, true)(&theme, button::Status::Active);
                let seg_off = segmented_pill_style(t, false)(&theme, button::Status::Active);
                let nav_active = settings_nav_item_style(t, true)(&theme, button::Status::Active);
                let nav_idle = settings_nav_item_style(t, false)(&theme, button::Status::Active);
                let nav_hover = settings_nav_item_style(t, false)(&theme, button::Status::Hovered);
                let sl = slider_style(t)(&theme, slider::Status::Active);
                if t.borderless {
                    // Flat surfaces: states differ by fill, not by outlines, and any outline
                    // that does appear (selection, focus) is opaque. Glass designs instead use
                    // deliberate translucent hairline edges over translucent fills.
                    assert_ne!(tab_on.background, tab_off.background);
                    assert_ne!(seg_on.background, seg_off.background);
                    assert_ne!(nav_active.background, nav_idle.background);
                    assert_ne!(nav_hover.background, nav_idle.background);
                    assert_ne!(sec_rest.background, sec_press.background);
                    assert_ne!(pri_rest.background, pri_press.background);
                    for b in [p.border, h.border, c.border, dock.border, seg_tr.border] {
                        assert!(b.width == 0.0 || t.glass || (b.color.a - 1.0).abs() < 1e-4);
                    }
                    assert!((sl.rail.width - 4.0).abs() < 0.01);
                } else {
                    assert!(tab_on.border.width >= 1.0);
                    assert_eq!(tab_off.border.width, 0.0);
                    assert!(seg_on.border.width >= 1.0);
                    assert_eq!(seg_off.border.width, 0.0);

                    // Settings nav items
                    assert!(nav_active.border.width >= 1.0);
                    assert_eq!(nav_idle.border.width, 0.0);
                    assert!(nav_hover.border.width >= 1.0);

                    // Slider dimensions
                    assert!((sl.rail.width - 5.5).abs() < 0.01);

                    // Opaque borders prevent iced_wgpu premultiplied cutout seams
                    for border_alpha in [
                        p.border.color.a,
                        h.border.color.a,
                        c.border.color.a,
                        b.border.color.a,
                        dock.border.color.a,
                        seg_tr.border.color.a,
                        pri_rest.border.color.a,
                        sec_rest.border.color.a,
                    ] {
                        assert!(
                            (border_alpha - 1.0).abs() < 1e-4,
                            "expected opaque border for {design:?}, got alpha {border_alpha}"
                        );
                    }
                }

                // Custom scrollable style covers active, hovered, and dragged states cleanly
                let sc_act = scrollable_style(t)(
                    &theme,
                    scrollable::Status::Active {
                        is_horizontal_scrollbar_disabled: true,
                        is_vertical_scrollbar_disabled: false,
                    },
                );
                let sc_hov = scrollable_style(t)(
                    &theme,
                    scrollable::Status::Hovered {
                        is_horizontal_scrollbar_hovered: false,
                        is_vertical_scrollbar_hovered: true,
                        is_horizontal_scrollbar_disabled: true,
                        is_vertical_scrollbar_disabled: false,
                    },
                );
                assert!(sc_act.vertical_rail.background.is_none());
                assert!(sc_hov.vertical_rail.background.is_none());
            }
        }
    }

    #[test]
    fn iced_theme_cache_reuses_same_key_and_updates_on_change() {
        let a1 = iced_theme_with_accent(DesignId::Aurora, Some([100, 150, 200]));
        let a2 = iced_theme_with_accent(DesignId::Aurora, Some([100, 150, 200]));
        assert_eq!(a1.palette(), a2.palette());

        let b = iced_theme_with_accent(DesignId::Aurora, Some([240, 80, 90]));
        assert_ne!(a1.palette().primary, b.palette().primary);

        let c = iced_theme_with_accent(DesignId::Paper, None);
        assert_ne!(b.palette().background, c.palette().background);
    }
}
