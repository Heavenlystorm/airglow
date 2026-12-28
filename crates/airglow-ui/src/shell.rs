//! App shell for every design: a grouped navigation sidebar (Light / Air / Rig) with the
//! profile switcher, search, live readouts and the lights switch. It folds to an icon rail in
//! narrow windows (or when the user pins it), and the rail can "peek" the full sidebar as an
//! overlay without reflowing the page.
//!
//! Aurora (glass) draws a few treatments of its own here: the active destination is a lit
//! frosted pill with a glowing accent bar, Settings sections hang off a fine guide line, and the
//! footer gathers the readouts (Geist Light numerals) and the lights switch into one frosted
//! module. Every other design keeps the theme's shared row, button and well styles.
//!
//! Motion (every design, following the Motion setting): on navigation the active plate and
//! its accent bar travel from the previous destination to the new one (rail and nested
//! Settings sections too) while the two rows cross-fade their ink; the profile avatar blooms
//! when the lighting changes; readouts glide between samples. Settled, everything renders
//! exactly as the static styles.

use std::f32::consts::PI;

use airglow_core::sensors;
use iced::border::Radius;
use iced::font::Weight;
use iced::gradient::Linear;
use iced::widget::{
    Column, Space, button, column, container, mouse_area, row, stack, text, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector,
};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::canvas_widgets::BrandMarkCanvas;
use crate::motion::MotionLevel;
use crate::theme::{self, DesignTokens};
use crate::views;
use crate::views_palette::{
    self, FlarePulse, button_face, cascade, flare_pulse, keycap, mix, shift, underlay,
};
use crate::{AirglowApp, Message, SettingsSection, Tab};

/// Full sidebar width (logical px).
pub const SIDEBAR_W: f32 = 224.0;
/// Icon rail width (logical px).
pub const RAIL_W: f32 = 64.0;
/// Below this logical window width the sidebar folds to the rail automatically.
pub const AUTO_RAIL_BELOW: f32 = 1180.0;

/// Corner radius of sidebar rows on glass.
const ROW_R: f32 = 9.0;
/// The caller anchors the profile menu just under the switcher; this opens a small gap.
const MENU_NUDGE: f32 = 4.0;

/// Destination row in the full sidebar: 8 px above and below a 13.5 px label (line height
/// 1.3). Rows and group labels are fixed to their natural heights so a travelling indicator
/// lands exactly on its row.
const NAV_ROW_H: f32 = 16.0 + 13.5 * 1.3;
const NAV_GAP: f32 = 2.0;
/// Rail destination button and the gap between rail items.
const RAIL_BTN_W: f32 = 40.0;
const RAIL_BTN_H: f32 = 38.0;
const RAIL_GAP: f32 = 4.0;
/// Settings section row on glass and the lit stretch of guide beside the active one.
const SEC_ROW_H: f32 = 28.0;
const SEC_GUIDE_ON_H: f32 = 18.0;

/// Group label above a sidebar group: top padding, a 6 px foot and an 11 px label.
fn group_label_h(group: usize) -> f32 {
    (if group == 0 { 14.0 } else { 18.0 }) + 6.0 + 11.0 * 1.3
}

/// Hairline between rail groups (glass pads it 4 px above and below).
fn rail_rule_h(glass: bool) -> f32 {
    if glass { 9.0 } else { 1.0 }
}

/// Top of `tab`'s row inside the full sidebar's navigation column.
fn sidebar_row_top(tab: Tab) -> f32 {
    let mut y = 0.0;
    for (gi, (_, tabs)) in GROUPS.iter().enumerate() {
        y += group_label_h(gi) + NAV_GAP;
        for &t in tabs.iter() {
            if t == tab {
                return y;
            }
            y += NAV_ROW_H + NAV_GAP;
        }
    }
    y
}

/// Top of `tab`'s button inside the rail's navigation column.
fn rail_row_top(tab: Tab, glass: bool) -> f32 {
    let mut y = 0.0;
    for (gi, (_, tabs)) in GROUPS.iter().enumerate() {
        if gi > 0 {
            y += rail_rule_h(glass) + RAIL_GAP;
        }
        for &t in tabs.iter() {
            if t == tab {
                return y;
            }
            y += RAIL_BTN_H + RAIL_GAP;
        }
    }
    y
}

/// An indicator travelling between two navigation slots, read off the motion engine.
#[derive(Debug, Clone, Copy)]
struct Travel<T> {
    from: T,
    to: T,
    /// Eased position from 0 (at `from`) to 1 (at `to`); overshoots a touch on Full.
    at: f32,
    /// Eased progress without overshoot, for envelopes.
    p: f32,
}

impl<T: PartialEq + Copy> Travel<T> {
    /// How lit `slot` is: the destination brightens as the indicator arrives, the source dims.
    fn lit(&self, slot: T) -> f32 {
        let a = self.at.clamp(0.0, 1.0);
        if slot == self.to {
            a
        } else if slot == self.from {
            1.0 - a
        } else {
            0.0
        }
    }

    /// The moving indicator stretches a little mid-flight, more for longer trips.
    fn stretch(&self, distance: f32) -> f32 {
        let p = self.p.clamp(0.0, 1.0);
        (distance.abs() * 0.12).min(10.0) * 4.0 * p * (1.0 - p)
    }

    /// Position between two slot offsets. The engine's landing overshoot scales with the trip,
    /// so it is eased into at most a few pixels: long trips settle with the same small bounce
    /// as short ones.
    fn between(&self, from: f32, to: f32) -> f32 {
        const MAX_OVERSHOOT: f32 = 4.0;
        let d = to - from;
        if self.at <= 1.0 || d == 0.0 {
            return from + d * self.at;
        }
        let over = (self.at - 1.0) * d.abs();
        to + d.signum() * MAX_OVERSHOOT * (over / MAX_OVERSHOOT).tanh()
    }
}

/// The tab indicator's trip after the latest navigation, while it is under way.
fn tab_travel(app: &AirglowApp) -> Option<Travel<Tab>> {
    let m = &app.motion;
    if m.level == MotionLevel::Off {
        return None;
    }
    let p = m.page();
    if p >= 1.0 {
        return None;
    }
    // Settings sections use slots from 100 up, so they never index the tab list.
    let from = *Tab::ALL.get(m.nav_from as usize)?;
    let to = *Tab::ALL.get(m.nav_to as usize)?;
    if from == to || to != app.tab {
        return None;
    }
    Some(Travel {
        from,
        to,
        at: m.nav_glide(),
        p,
    })
}

/// The Settings section indicator's trip after the latest navigation, while under way.
fn section_travel(app: &AirglowApp) -> Option<Travel<SettingsSection>> {
    let m = &app.motion;
    if m.level == MotionLevel::Off || app.tab != Tab::Settings {
        return None;
    }
    let p = m.page();
    if p >= 1.0 {
        return None;
    }
    let section = |slot: u16| {
        slot.checked_sub(100)
            .and_then(|i| SettingsSection::ALL.get(i as usize).copied())
    };
    let from = section(m.nav_from)?;
    let to = section(m.nav_to)?;
    if from == to || to != app.settings_section {
        return None;
    }
    Some(Travel {
        from,
        to,
        at: m.nav_glide(),
        p,
    })
}

/// Sidebar readings glide between samples. The engine replays a count-up from zero on every
/// page entrance (its last stagger slot lands just after that count-up); the sidebar stays
/// put across pages, so it shows the raw reading until the count-up has run.
fn glided(app: &AirglowApp, key: &str, raw: f32) -> f32 {
    if app.motion.stagger(12) < 1.0 {
        raw
    } else {
        app.motion.value(key, raw)
    }
}

/// Navigation groups, in sidebar order.
pub const GROUPS: [(&str, &[Tab]); 3] = [
    ("Light", &[Tab::Overview, Tab::Lighting, Tab::Studio]),
    ("Air", &[Tab::Fans, Tab::Automations]),
    ("Rig", &[Tab::Devices, Tab::Settings]),
];

pub fn tab_icon(tab: Tab) -> UiIcon {
    match tab {
        Tab::Overview => UiIcon::Overview,
        Tab::Lighting => UiIcon::Lighting,
        Tab::Studio => UiIcon::Studio,
        Tab::Fans => UiIcon::Fans,
        Tab::Automations => UiIcon::Automations,
        Tab::Devices => UiIcon::Devices,
        Tab::Settings => UiIcon::Settings,
    }
}

/// True when the window is too narrow for the full sidebar.
pub fn is_narrow(app: &AirglowApp) -> bool {
    app.window_size.width < AUTO_RAIL_BELOW
}

/// True when the inline sidebar renders as the icon rail.
pub fn rail_mode(app: &AirglowApp) -> bool {
    is_narrow(app) || app.snapshot.config.appearance.sidebar_collapsed
}

/// Keep every settings section reachable above the sidebar footer on a short window.
pub(crate) fn settings_strip(app: &AirglowApp) -> bool {
    rail_mode(app) || app.window_size.height < 870.0
}

fn update_available(app: &AirglowApp) -> bool {
    matches!(
        app.snapshot.update_status,
        airglow_core::updates::UpdateStatus::Available { .. }
            | airglow_core::updates::UpdateStatus::ReadyToRestart { .. }
    )
}

/// Accent ink that reads on the design's ground.
fn accent_ink(t: DesignTokens) -> u32 {
    if t.p.is_light {
        t.p.brass
    } else {
        t.p.brass_hi
    }
}

/// Geist Medium (period face on retro designs).
fn medium(t: DesignTokens) -> Font {
    Font {
        weight: Weight::Medium,
        ..theme::ui_font(t.design)
    }
}

fn font_regular(t: DesignTokens) -> Font {
    theme::ui_font(t.design)
}

/// Splits a formatted reading into its figure and unit ("49°C" -> "49", "°C"; "136 W" -> "136",
/// "W"). Readings without a leading figure ("—") come back whole.
#[allow(dead_code)]
fn split_unit(value: &str) -> (&str, &str) {
    let cut = value
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '−'))
        .map(|(i, _)| i)
        .unwrap_or(value.len());
    if cut == 0 {
        return (value, "");
    }
    (&value[..cut], value[cut..].trim_start())
}

fn flat(radius: f32) -> Border {
    Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: Radius::from(radius),
    }
}

fn brand_mark<'a>(t: DesignTokens, size: f32) -> Element<'a, Message> {
    container(
        iced::widget::canvas(BrandMarkCanvas {
            palette: t.p,
            accent_override: t.accent_override,
        })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size)),
    )
    .padding(4)
    .style(theme::brand_badge_style(t))
    .into()
}

fn active_profile(app: &AirglowApp) -> (&str, &str, [u8; 3]) {
    let cfg = &app.snapshot.config;
    let scene = &app.snapshot.effective_scene;
    match cfg
        .active_preset
        .as_deref()
        .and_then(|pid| cfg.presets.iter().find(|pr| pr.id == pid))
    {
        Some(pr) => (
            pr.name.as_str(),
            pr.effect.label(),
            views::scene_dot_color(pr.effect, &pr.params),
        ),
        None => (
            scene.effect.label(),
            "Custom lighting",
            views::scene_dot_color(scene.effect, &scene.params),
        ),
    }
}

fn hint<'a>(
    content: impl Into<Element<'a, Message>>,
    label: &'a str,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(label).size(12).font(font).color(theme::rgb(t.p.ink)))
            .padding([5, 9])
            .style(theme::tooltip_style(t)),
        tooltip::Position::Right,
    )
    .gap(10)
    .into()
}

// ---------------------------------------------------------------------------
// Glass styles (Aurora). Each falls back to the shared theme style elsewhere.
// ---------------------------------------------------------------------------

fn nav_row_eval(active: bool, th: &Theme, status: button::Status) -> button::Style {
    let t = theme::active_tokens();
    if t.chapters() {
        let p = t.p;
        let (bg, fg) = if active {
            (theme::rgb(p.ink), theme::rgb(p.panel))
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            (theme::rgb(p.raised), theme::rgb(p.ink))
        } else {
            (Color::TRANSPARENT, theme::rgb(p.ink_2))
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: flat(5.0),
            ..Default::default()
        };
    }
    if !t.glass {
        return theme::sidebar_item_style(t, active)(th, status);
    }
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let (bg, edge, ink) = if active {
        let a = if pressed {
            0.09
        } else if hovered {
            0.15
        } else {
            0.12
        };
        (
            theme::glass_fill(a),
            Some(if hovered { 0.12 } else { 0.035 }),
            p.ink,
        )
    } else if pressed {
        (theme::glass_shade(0.20), None, p.ink)
    } else if hovered {
        (theme::glass_fill(0.06), None, p.ink)
    } else {
        (Color::TRANSPARENT, None, p.ink_2)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: theme::rgb(ink),
        border: match edge {
            Some(a) => theme::glass_edge(a, ROW_R),
            None => flat(ROW_R),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Zero-alloc button class for sidebar/rail destination rows.
fn nav_row_cls(active: bool) -> button::StyleFn<'static, Theme> {
    if active {
        Box::new(|th, status| nav_row_eval(true, th, status))
    } else {
        Box::new(|th, status| nav_row_eval(false, th, status))
    }
}

/// Accent bar on the active destination.
fn nav_bar_cls(on: bool) -> container::StyleFn<'static, Theme> {
    fn eval(on: bool, th: &Theme) -> container::Style {
        let t = theme::active_tokens();
        if !t.glass {
            return theme::nav_indicator_style(t, on)(th);
        }
        if !on {
            return container::Style::default();
        }
        container::Style {
            background: Some(Background::Color(theme::rgb(t.p.ink))),
            border: flat(2.0),
            ..Default::default()
        }
    }
    if on {
        Box::new(|th| eval(true, th))
    } else {
        Box::new(|th| eval(false, th))
    }
}

/// Destination row while its plate may be travelling: `plate` draws the row's own active
/// plate; `lit` blends the ink between rest (0) and active (1). Settled frames return a
/// zero-allocation ZST style closure.
fn nav_row_cls_lit(plate: bool, lit: f32) -> button::StyleFn<'static, Theme> {
    if lit <= 0.001 && !plate {
        return nav_row_cls(false);
    }
    if lit >= 0.999 && plate {
        return nav_row_cls(true);
    }
    Box::new(move |th, status| {
        let on = nav_row_eval(true, th, status);
        let off = nav_row_eval(false, th, status);
        let mut style = if plate { on } else { off };
        style.text_color = mix(off.text_color, on.text_color, lit);
        style
    })
}

/// The active plate on its own, for the layer that carries it between rows.
fn nav_plate_style(_t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |th| button_face(nav_row_eval(true, th, button::Status::Active))
}

/// Settings section row with its ink blended between rest (0) and active (1).
fn sub_item_cls_lit(lit: f32) -> button::StyleFn<'static, Theme> {
    if lit <= 0.001 {
        return theme::sidebar_sub_item_cls(false);
    }
    if lit >= 0.999 {
        return theme::sidebar_sub_item_cls(true);
    }
    Box::new(move |th, status| {
        let t = theme::active_tokens();
        let on = theme::sidebar_sub_item_style(t, true)(th, status);
        let mut style = theme::sidebar_sub_item_style(t, false)(th, status);
        style.text_color = mix(style.text_color, on.text_color, lit);
        style
    })
}

/// The active plate and accent bar in flight between two full-sidebar rows, drawn under the
/// rows (empty when nothing travels).
fn sidebar_indicator<'a>(t: DesignTokens, travel: Option<Travel<Tab>>) -> Element<'a, Message> {
    let Some(tr) = travel else {
        return Space::new().into();
    };
    let (y0, y1) = (sidebar_row_top(tr.from), sidebar_row_top(tr.to));
    let s = tr.stretch(y1 - y0);
    let bar = container(Space::new())
        .width(Length::Fixed(3.0))
        .height(Length::Fixed(if t.glass { 14.0 } else { 16.0 } + s * 0.8))
        .class(nav_bar_cls(true));
    let plate = container(row![bar])
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 4.0,
        })
        .width(Length::Fill)
        .center_y(Length::Fixed(NAV_ROW_H + s))
        .style(nav_plate_style(t));
    column![
        Space::new().height(Length::Fixed((tr.between(y0, y1) - s / 2.0).max(0.0))),
        plate,
    ]
    .width(Length::Fill)
    .into()
}

/// The active plate in flight between two rail buttons (empty when nothing travels).
fn rail_indicator<'a>(
    t: DesignTokens,
    travel: Option<Travel<Tab>>,
) -> Element<'a, Message> {
    let Some(tr) = travel else {
        return Space::new().into();
    };
    let (y0, y1) = (rail_row_top(tr.from, t.glass), rail_row_top(tr.to, t.glass));
    let s = tr.stretch(y1 - y0);
    column![
        Space::new().height(Length::Fixed((tr.between(y0, y1) - s / 2.0).max(0.0))),
        container(Space::new())
            .width(Length::Fixed(RAIL_BTN_W))
            .height(Length::Fixed(RAIL_BTN_H + s))
            .style(nav_plate_style(t)),
    ]
    .width(Length::Fill)
    .align_x(Alignment::Center)
    .into()
}

/// The lit stretch of guide in flight between two Settings sections (glass; empty when
/// nothing travels). Drawn over the dim guide line.
fn section_indicator<'a>(
    _t: DesignTokens,
    travel: Option<Travel<SettingsSection>>,
) -> Element<'a, Message> {
    let Some(tr) = travel else {
        return Space::new().into();
    };
    let top = |sec: SettingsSection| {
        SettingsSection::ALL
            .iter()
            .position(|x| *x == sec)
            .unwrap_or(0) as f32
            * SEC_ROW_H
    };
    let (y0, y1) = (top(tr.from), top(tr.to));
    let s = tr.stretch(y1 - y0);
    let y = tr.between(y0, y1) + (SEC_ROW_H - SEC_GUIDE_ON_H) / 2.0 - s / 2.0;
    column![
        Space::new().height(Length::Fixed(y.max(0.0))),
        row![
            // The lit guide sits on the icon's centre line (x = 26), 2 px wide.
            Space::new().width(Length::Fixed(25.0)),
            container(Space::new())
                .width(Length::Fixed(2.0))
                .height(Length::Fixed(SEC_GUIDE_ON_H + s))
                .class(guide_cls(true)),
        ],
    ]
    .into()
}

/// Guide line that Settings sections hang from (glass only).
fn guide_cls(on: bool) -> container::StyleFn<'static, Theme> {
    fn eval(on: bool) -> container::Style {
        let t = theme::active_tokens();
        let c = if on {
            theme::rgb(t.p.brass_hi)
        } else {
            theme::glass_fill(0.10)
        };
        container::Style {
            background: Some(Background::Color(c)),
            border: flat(1.0),
            shadow: if on {
                Shadow {
                    color: Color { a: 0.6, ..c },
                    offset: Vector::ZERO,
                    blur_radius: 6.0,
                }
            } else {
                Shadow::default()
            },
            ..Default::default()
        }
    }
    if on {
        Box::new(|_| eval(true))
    } else {
        Box::new(|_| eval(false))
    }
}

/// Profile switcher plate. Glass: a frosted card that brightens while the menu is open.
fn switcher_cls(open: bool) -> button::StyleFn<'static, Theme> {
    fn eval(open: bool, th: &Theme, status: button::Status) -> button::Style {
        let t = theme::active_tokens();
        if !t.glass {
            return theme::btn_secondary(t, open)(th, status);
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (fill, edge) = if pressed {
            (0.05, 0.10)
        } else if open {
            (0.12, 0.22)
        } else if hovered {
            (0.10, 0.19)
        } else {
            (0.07, 0.13)
        };
        button::Style {
            background: Some(Background::Color(theme::glass_fill(fill))),
            text_color: theme::rgb(t.p.ink),
            border: theme::glass_edge(edge, 12.0),
            shadow: Shadow::default(),
            snap: true,
        }
    }
    if open {
        Box::new(|th, status| eval(true, th, status))
    } else {
        Box::new(|th, status| eval(false, th, status))
    }
}

/// Frosted footer module holding the readouts and the lights switch (glass only).
fn status_card_style(_t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let t = theme::active_tokens();
        container::Style {
            background: Some(Background::Color(theme::rgb(t.p.panel))),
            border: theme::glass_edge(0.065, 14.0),
            text_color: Some(theme::rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

/// Hairline inside the footer module.
fn card_rule<'a>(t: DesignTokens) -> Element<'a, Message> {
    let c = if t.glass {
        theme::glass_fill(0.07)
    } else if t.design == airglow_core::config::DesignId::Contrast {
        theme::rgb(t.p.line)
    } else {
        theme::rgb(t.appbar_border)
    };
    views::rule_line(c, true)
}

/// Solid backing behind the peeking sidebar so the page never shows through the glass. It
/// carries the drop shadow; `peek_glow_style` paints the backdrop's glow over it.
fn peek_backing_style(_t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let t = theme::active_tokens();
        container::Style {
            background: Some(Background::Color(theme::rgb(t.p.ground))),
            text_color: Some(theme::rgb(t.p.ink)),
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.02, 0.6),
                offset: Vector::new(10.0, 0.0),
                blur_radius: 40.0,
            },
            ..Default::default()
        }
    }
}

/// The live accent glowing down through the peeking sidebar, echoing the aurora backdrop the
/// inline sidebar sits on.
fn peek_glow_style(_t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let t = theme::active_tokens();
        let accent = theme::rgb(t.p.brass);
        let cool = theme::rgb(t.data_secondary);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(5.0 * PI / 6.0))
                    .add_stop(0.0, Color { a: 0.30, ..accent })
                    .add_stop(0.55, Color { a: 0.12, ..accent })
                    .add_stop(1.0, Color { a: 0.08, ..cool }),
            ))),
            ..Default::default()
        }
    }
}

/// Profile avatar: a small tile washed in the profile's colour with a glowing core. When the
/// lighting changes it blooms: the core pops and the tile flushes and glows in the new colour,
/// then settles (`FlarePulse::default()` is the resting avatar).
fn profile_avatar<'a>(
    t: DesignTokens,
    c: [u8; 3],
    size: f32,
    pulse: FlarePulse,
) -> Element<'a, Message> {
    let col = Color::from_rgb8(c[0], c[1], c[2]);
    let radius = if t.p.square_corners {
        0.0
    } else {
        (size * 0.32).round()
    };
    let glow = pulse.glow;
    let (top, bot) = if t.p.is_light {
        (0.22 + 0.20 * glow, 0.10 + 0.12 * glow)
    } else {
        (0.30 + 0.24 * glow, 0.10 + 0.14 * glow)
    };
    let glass = t.glass;
    let core = views::color_dot(c, (size * 0.32).round());
    let core = if pulse.pop > 0.0 {
        shift(core, Vector::ZERO, 1.0 + 0.5 * pulse.pop)
    } else {
        core
    };
    container(core)
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .style(move |_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(5.0 * PI / 6.0))
                    .add_stop(0.0, Color { a: top, ..col })
                    .add_stop(1.0, Color { a: bot, ..col }),
            ))),
            border: if glass {
                Border {
                    color: Color {
                        a: 0.34 + 0.40 * glow,
                        ..theme::mix_color(col, Color::WHITE, 0.35)
                    },
                    width: 1.0,
                    radius: Radius::from(radius),
                }
            } else if glow > 0.0 {
                Border {
                    color: Color { a: 0.55 * glow, ..col },
                    width: 1.0,
                    radius: Radius::from(radius),
                }
            } else {
                flat(radius)
            },
            shadow: if glow > 0.0 {
                Shadow {
                    color: Color {
                        a: 0.65 * glow,
                        ..col
                    },
                    offset: Vector::ZERO,
                    blur_radius: 4.0 + 14.0 * glow,
                }
            } else {
                Shadow::default()
            },
            ..Default::default()
        })
        .into()
}

struct Readout {
    label: &'static str,
    figure: std::borrow::Cow<'static, str>,
    unit: &'static str,
    color: u32,
}

fn readout_text(
    figure: std::borrow::Cow<'static, str>,
    unit: &str,
) -> std::borrow::Cow<'static, str> {
    match unit {
        "" => figure,
        "W" | "RPM" => format!("{figure} {unit}").into(),
        _ => format!("{figure}{unit}").into(),
    }
}

struct ReadoutList {
    items: [Option<Readout>; 5],
    len: usize,
}

impl ReadoutList {
    fn new() -> Self {
        Self {
            items: [None, None, None, None, None],
            len: 0,
        }
    }

    fn push(&mut self, item: Readout) {
        if self.len < self.items.len() {
            self.items[self.len] = Some(item);
            self.len += 1;
        }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn into_iter(self) -> impl Iterator<Item = Readout> {
        self.items.into_iter().take(self.len).flatten()
    }
}

fn readouts(app: &AirglowApp, t: DesignTokens) -> ReadoutList {
    const DEFAULT_PINS: [&str; 2] = ["cpu_temp", "gpu_temp"];
    let p = t.p;
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let temp_unit_str = unit.suffix();
    let cfg_pins = &app.snapshot.config.appearance.header_pins;
    let mut out = ReadoutList::new();
    let mut push_pin = |pin: &str| match pin {
        "cpu_temp" => {
            let v = s.cpu_temp.map(|x| glided(app, "cpu_temp", x));
            let (figure, u) = match v {
                Some(c) => (views::int_cow_f32(unit.convert(c)), temp_unit_str),
                None => (std::borrow::Cow::Borrowed("—"), ""),
            };
            out.push(Readout {
                label: "CPU",
                figure,
                unit: u,
                color: views::thermal_temp_color(v, t, p.ink),
            });
        }
        "gpu_temp" => {
            let v = s.gpu_temp.map(|x| glided(app, "gpu_temp", x));
            let (figure, u) = match v {
                Some(c) => (views::int_cow_f32(unit.convert(c)), temp_unit_str),
                None => (std::borrow::Cow::Borrowed("—"), ""),
            };
            out.push(Readout {
                label: "GPU",
                figure,
                unit: u,
                color: views::thermal_temp_color(v, t, p.ink),
            });
        }
        "total_power" => {
            let (figure, u) = match s.total_power_w {
                Some(v) => (views::int_cow_f32(glided(app, "total_power", v)), "W"),
                None => (std::borrow::Cow::Borrowed("—"), ""),
            };
            out.push(Readout {
                label: "Power",
                figure,
                unit: u,
                color: p.ink,
            });
        }
        "fan_duty" if views::native_read_only_fans(app) => out.push(Readout {
            label: "Fans",
            figure: std::borrow::Cow::Borrowed("—"),
            unit: "",
            color: p.ink_3,
        }),
        "fan_duty" => out.push(Readout {
            label: "Fans",
            figure: views::int_cow_f32(glided(app, "fan_duty", app.snapshot.fan_duty as f32)),
            unit: "%",
            color: p.ink,
        }),
        "ram_load" => out.push(Readout {
            label: "Memory",
            figure: views::int_cow_f32(glided(app, "ram_load", s.ram_load)),
            unit: "%",
            color: p.ink,
        }),
        _ => {}
    };
    if cfg_pins.is_empty() {
        for pin in DEFAULT_PINS {
            push_pin(pin);
        }
    } else {
        for pin in cfg_pins {
            push_pin(pin.as_str());
        }
    }
    out
}

/// Lights switch row: power glyph, state label and the pill toggle.
fn lights_switch<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    padding: Padding,
) -> Element<'a, Message> {
    let p = t.p;
    let on = app.snapshot.effective_scene.on;
    let label_font = if t.glass {
        medium(t)
    } else {
        theme::ui_semibold(t.design)
    };
    button(
        row![
            icon_canvas(
                UiIcon::Power,
                theme::rgb(if on { accent_ink(t) } else { p.ink_3 }),
                15.0,
            ),
            text(if on { "Lights on" } else { "Lights off" })
                .size(13)
                .font(label_font)
                .color(theme::rgb(if on { p.ink } else { p.ink_2 })),
            Space::new().width(Length::Fill),
            views::pill_toggle(t, on, Message::TogglePower),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding(padding)
    .width(Length::Fill)
    .class(theme::btn_ghost_cls(false))
    .on_press(Message::TogglePower)
    .into()
}

/// Window tools: mini window, full screen and the interface size cycle.
fn window_tools<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let scale_pct = (app.effective_scale_factor() * 100.0).round() as u16;
    let tool_ink = if t.glass { p.ink_3 } else { p.ink_2 };
    row![
        hint(
            button(icon_canvas(UiIcon::Minimize, theme::rgb(tool_ink), 14.0))
                .padding(7)
                .class(theme::btn_ghost_cls(false))
                .on_press(Message::ToggleCompactMode),
            "Mini window (Ctrl+M)",
            t,
            font,
        ),
        hint(
            button(icon_canvas(
                UiIcon::Expand,
                theme::rgb(if app.is_fullscreen {
                    p.brass_hi
                } else {
                    tool_ink
                }),
                14.0,
            ))
            .padding(7)
            .class(theme::btn_ghost_cls(app.is_fullscreen))
            .on_press(Message::ToggleFullscreen),
            "Full screen (F11)",
            t,
            font,
        ),
        Space::new().width(Length::Fill),
        hint(
            button(
                text(
                    match (app.snapshot.config.appearance.ui_scale_pct == 0, scale_pct) {
                        (true, 100) => std::borrow::Cow::Borrowed("Auto scale 100%"),
                        (true, 115) => std::borrow::Cow::Borrowed("Auto scale 115%"),
                        (true, 125) => std::borrow::Cow::Borrowed("Auto scale 125%"),
                        (true, 140) => std::borrow::Cow::Borrowed("Auto scale 140%"),
                        (true, 150) => std::borrow::Cow::Borrowed("Auto scale 150%"),
                        (false, 85) => std::borrow::Cow::Borrowed("Scale 85%"),
                        (false, 100) => std::borrow::Cow::Borrowed("Scale 100%"),
                        (false, 115) => std::borrow::Cow::Borrowed("Scale 115%"),
                        (false, 125) => std::borrow::Cow::Borrowed("Scale 125%"),
                        (false, 140) => std::borrow::Cow::Borrowed("Scale 140%"),
                        (false, 150) => std::borrow::Cow::Borrowed("Scale 150%"),
                        (true, p) => std::borrow::Cow::Owned(format!("Auto scale {p}%")),
                        (false, p) => std::borrow::Cow::Owned(format!("Scale {p}%")),
                    }
                )
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            )
            .padding([6, 8])
            .class(theme::btn_ghost_cls(false))
            .on_press(Message::CycleUiScale),
            "Interface size (Ctrl + / Ctrl -)",
            t,
            font,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}

/// Glass footer: readouts in Geist Light over the lights switch, in one frosted module.
fn glass_status_module<'a>(app: &'a AirglowApp, t: DesignTokens) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let numeral = theme::numeral_regular(t.design);
    let rs_vec = readouts(app, t);
    let has_readouts = !rs_vec.is_empty();
    let mut rs = rs_vec.into_iter();
    let mut grid = column![].spacing(10);
    while let Some(first) = rs.next() {
        let second = rs.next();
        let is_single = second.is_none();
        let mut r = row![].spacing(10);
        for rd in std::iter::once(first).chain(second) {
            // Big light figure with a small quiet unit, like the readings on the page cards.
            let mut value = row![
                text(rd.figure)
                    .size(22)
                    .font(numeral)
                    .color(theme::rgb(rd.color)),
            ]
            .spacing(2)
            .align_y(Alignment::End);
            if !rd.unit.is_empty() {
                value = value.push(
                    container(
                        text(rd.unit)
                            .size(12)
                            .font(font_regular(t))
                            .color(theme::rgb(p.ink_3)),
                    )
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 4.0,
                        left: 0.0,
                    }),
                );
            }
            r = r.push(
                column![
                    text(rd.label).size(11).font(med).color(theme::rgb(p.ink_3)),
                    value,
                ]
                .spacing(0)
                .width(Length::Fill),
            );
        }
        if is_single {
            r = r.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(r);
    }

    let mut col = column![].width(Length::Fill);
    if has_readouts {
        col = col
            .push(container(grid).padding(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 10.0,
                left: 14.0,
            }))
            .push(card_rule(t));
    }
    col = col.push(container(lights_switch(app, t, Padding::from([7, 10]))).padding(4));

    container(col)
        .width(Length::Fill)
        .style(status_card_style(t))
        .into()
}

/// Full sidebar (also used as the narrow-window peek overlay).
pub fn view_sidebar<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let design = t.design;
    let glass = t.glass;
    let semibold = theme::ui_semibold(design);
    let med = medium(t);

    // Brand row + fold button
    let fold_btn = button(icon_canvas(UiIcon::PanelLeft, theme::rgb(p.ink_3), 15.0))
        .padding(6)
        .class(theme::btn_ghost_cls(false))
        .on_press(Message::ToggleSidebar);
    let brand = row![
        brand_mark(t, if glass { 25.0 } else { 20.0 }),
        text("Airglow")
            .size(if glass { 18 } else { 15 })
            .font(semibold)
            .color(theme::rgb(p.ink)),
        Space::new().width(Length::Fill),
        hint(fold_btn, "Fold sidebar (Ctrl+B)", t, font),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    // Profile switcher
    let (prof_name, prof_sub, prof_dot) = active_profile(app);
    let profile_btn = button(
        row![
            profile_avatar(t, prof_dot, 30.0, flare_pulse(app)),
            column![
                text(views::truncate_str(prof_name, 18))
                    .size(13)
                    .font(semibold)
                    .color(theme::rgb(p.ink)),
                text(views::truncate_str(prof_sub, 22))
                    .size(12)
                    .font(med)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(0)
            .width(Length::Fill),
            icon_canvas(
                if app.profile_menu_open {
                    UiIcon::ChevronUp
                } else {
                    UiIcon::ChevronDown
                },
                theme::rgb(p.ink_3),
                12.0,
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 8.0,
        right: 12.0,
        bottom: 8.0,
        left: 8.0,
    })
    .width(Length::Fill)
    .class(switcher_cls(app.profile_menu_open))
    .on_press(Message::ToggleProfileMenu);

    let search_btn = button(
        row![
            icon_canvas(UiIcon::Search, theme::rgb(p.ink_3), 14.0),
            text("Search")
                .size(13)
                .font(med)
                .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            keycap(t, "Ctrl K"),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 6.0,
        right: 6.0,
        bottom: 6.0,
        left: 10.0,
    })
    .width(Length::Fill)
    .style(theme::search_field_btn(t))
    .on_press(Message::ToggleCommandPalette);

    // Navigation groups. Group labels sit on the icon column, quiet and small.
    let mut nav_items: Vec<Element<'a, Message>> = Vec::with_capacity(12);
    let upd = update_available(app);
    // After a tab change the plate and its bar travel on a layer under the rows; meanwhile
    // the rows hold back their own plate and cross-fade their ink.
    let travel = if t.chapters() { None } else { tab_travel(app) };
    for (gi, (group, tabs)) in GROUPS.iter().enumerate() {
        nav_items.push(
            container(text(*group).size(11.5).font(semibold).color(theme::rgb(p.ink_3)))
                .padding(Padding {
                    top: if gi == 0 { 14.0 } else { 18.0 },
                    right: 10.0,
                    bottom: 6.0,
                    left: 16.0,
                })
                .height(Length::Fixed(group_label_h(gi)))
                .into(),
        );
        for &tab in tabs.iter() {
            let active = app.tab == tab;
            let plate = active && travel.is_none();
            let lit = travel.map_or(if active { 1.0 } else { 0.0 }, |tr| tr.lit(tab));
            let icon_col = mix(
                theme::rgb(p.ink_3),
                theme::rgb(if t.chapters() { p.panel } else if glass { p.ink } else { accent_ink(t) }),
                lit,
            );
            // Geist Regular at 13-14 px renders thin on Windows (no hinting in the text
            // stack), so destinations rest in Medium and step up to Semibold when active.
            let label_font = if theme::is_retro(design) {
                if active { semibold } else { font }
            } else if active {
                semibold
            } else {
                med
            };
            let bar_h = if glass { 14.0 } else { 16.0 };
            let nav_bar: Element<'a, Message> = if plate && !t.chapters() {
                container(Space::new())
                    .width(Length::Fixed(3.0))
                    .height(Length::Fixed(bar_h))
                    .class(nav_bar_cls(true))
                    .into()
            } else {
                Space::new().width(3.0).height(bar_h).into()
            };
            let mut item = row![
                nav_bar,
                icon_canvas(tab_icon(tab), icon_col, 16.0),
                text(tab.label()).size(14).font(label_font),
                Space::new().width(Length::Fill),
            ]
            .spacing(9)
            .align_y(Alignment::Center);
            if tab == Tab::Settings && upd {
                item = item.push(views::status_dot(p.brass_hi, 6.0));
            }
            nav_items.push(
                button(item)
                    .padding(Padding {
                        top: 8.0,
                        right: 10.0,
                        bottom: 8.0,
                        left: 4.0,
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(NAV_ROW_H))
                    .class(nav_row_cls_lit(plate, lit))
                    .on_press(Message::SelectTab(tab))
                    .into(),
            );

            // Settings sections nest under Settings while it is open.
            if tab == Tab::Settings && active && !settings_strip(app) {
                nav_items.push(settings_sections(app, t, font, upd));
            }
        }
    }
    let nav = Column::with_children(nav_items).spacing(NAV_GAP);

    // Footer: live readouts + lights switch + window tools
    let footer: Element<'a, Message> = if glass {
        column![glass_status_module(app, t), window_tools(app, t, font)]
            .spacing(6)
            .into()
    } else {
        let numeral = theme::numeral_regular(design);
        let mut readout_col = column![].spacing(5);
        for r in readouts(app, t).into_iter() {
            let val_text = readout_text(r.figure, r.unit);
            readout_col = readout_col.push(
                row![
                    text(r.label).size(12).font(med).color(theme::rgb(p.ink_3)),
                    Space::new().width(Length::Fill),
                    text(val_text)
                        .size(15)
                        .font(numeral)
                        .color(theme::rgb(r.color)),
                ]
                .align_y(Alignment::Center),
            );
        }
        column![
            container(readout_col).padding([0, 12]),
            lights_switch(app, t, Padding::from([7, 10])),
            window_tools(app, t, font),
        ]
        .spacing(8)
        .into()
    };

    let header: Element<'a, Message> = if t.chapters() {
        let fold = button(icon_canvas(UiIcon::PanelLeft, theme::rgb(0xfff3df), 17.0))
            .padding(8)
            .style(|_, status| button::Style {
                background: matches!(status, button::Status::Pressed | button::Status::Hovered)
                    .then(|| Background::Color(theme::rgba(0x491511, 0.3))),
                border: flat(5.0),
                ..Default::default()
            }).on_press(Message::ToggleSidebar);
        container(row![
            iced::widget::image(crate::chapters::wordmark())
                .width(139.0).height(48.0).content_fit(iced::ContentFit::Contain),
            Space::new().width(Length::Fill),
            hint(fold, "Fold sidebar (Ctrl+B)", t, font),
        ].align_y(Alignment::Center))
            .padding([0, 10]).center_y(56.0).width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(theme::rgb(0xe83e25))),
                ..Default::default()
            }).into()
    } else {
        container(brand).padding(Padding {
            top: 14.0,
            right: 4.0,
            bottom: 14.0,
            left: 8.0,
        }).into()
    };
    let art_space = app.window_size.height - if app.tab == Tab::Settings && !settings_strip(app) {
        905.0
    } else { 696.0 };
    let figure = (t.chapters() && art_space >= 84.0)
        .then(|| crate::chapters::figure(app.tab, art_space.min(165.0)));
    let body = column![
        profile_btn,
        Space::new().height(8),
        search_btn,
        theme::styled_scrollable(underlay(nav, sidebar_indicator(t, travel)), t)
            .height(Length::Fill),
        figure,
        Space::new().height(if glass { 10 } else { 0 }),
        footer,
    ]
    .spacing(0)
    .height(Length::Fill);

    let body = container(body)
        .padding(Padding {
            top: if t.chapters() { 8.0 } else { 0.0 },
            right: 10.0,
            bottom: if glass { 10.0 } else { 12.0 },
            left: 10.0,
        }).height(Length::Fill);
    let header: Element<'a, Message> = if t.chapters() {
        header
    } else {
        container(header).padding([0, 10]).into()
    };
    container(column![header, body].height(Length::Fill))
        .width(Length::Fixed(SIDEBAR_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Settings sections under the open Settings destination. Glass hangs them off a guide line
/// on the icon column; other designs keep the indented text rows.
fn settings_sections<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    _font: Font,
    upd: bool,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    // After a section change the lit stretch of guide travels down (or up) the line while
    // the two labels cross-fade; other designs cross-fade the labels alone.
    let travel = section_travel(app);
    let mut rows: Vec<Element<'a, Message>> = Vec::with_capacity(SettingsSection::ALL.len());
    for sec in SettingsSection::ALL {
        let sec_active = app.settings_section == sec;
        let lit = travel.map_or(if sec_active { 1.0 } else { 0.0 }, |tr| tr.lit(sec));
        if t.glass {
            let lit_guide = sec_active && travel.is_none();
            let mut label = text(sec.short_label())
                .size(13)
                .font(if sec_active {
                    theme::ui_semibold(t.design)
                } else {
                    med
                });
            if lit > 0.0 {
                label = label.color(mix(theme::rgb(p.ink_2), theme::rgb(p.ink), lit));
            }
            let btn_body: Element<'a, Message> = if sec == SettingsSection::Updates && upd {
                row![
                    label,
                    Space::new().width(Length::Fill),
                    views::status_dot(p.brass_hi, 6.0),
                ]
                .height(Length::Fixed(SEC_ROW_H))
                .align_y(Alignment::Center)
                .into()
            } else {
                label
                    .height(Length::Fixed(SEC_ROW_H))
                    .align_y(iced::alignment::Vertical::Center)
                    .into()
            };
            // The guide sits on the icon's centre line (x = 26); labels line up with the
            // destination labels above (x = 41).
            let guide_w = if lit_guide { 2.0 } else { 1.0 };
            let guide_el: Element<'a, Message> = if lit_guide {
                container(Space::new())
                    .width(Length::Fixed(guide_w))
                    .height(Length::Fixed(SEC_GUIDE_ON_H))
                    .class(guide_cls(true))
                    .into()
            } else {
                views::solid_bar(theme::glass_fill(0.10), 1.0, SEC_ROW_H, 1.0)
            };
            rows.push(
                row![
                    Space::new().width(Length::Fixed(26.0 - guide_w / 2.0)),
                    guide_el,
                    Space::new().width(Length::Fixed(5.0 - guide_w / 2.0)),
                    button(btn_body)
                        .padding(Padding {
                            top: 0.0,
                            right: 10.0,
                            bottom: 0.0,
                            left: 10.0,
                        })
                        .width(Length::Fill)
                        .class(theme::sidebar_sub_item_cls(sec_active))
                        .on_press(Message::SelectSettingsSection(sec)),
                ]
                .align_y(Alignment::Center)
                .into(),
            );
        } else {
            let mut sec_row = row![
                text(sec.short_label()).size(13).font(if sec_active {
                    theme::ui_semibold(t.design)
                } else {
                    med
                }),
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Center);
            if sec == SettingsSection::Updates && upd {
                sec_row = sec_row.push(views::status_dot(p.brass_hi, 6.0));
            }
            rows.push(
                button(sec_row)
                    .padding(Padding {
                        top: 5.0,
                        right: 10.0,
                        bottom: 5.0,
                        left: 41.0,
                    })
                    .width(Length::Fill)
                    .class(sub_item_cls_lit(lit))
                    .on_press(Message::SelectSettingsSection(sec))
                    .into(),
            );
        }
    }
    let col = Column::with_children(rows).spacing(0);
    if t.glass {
        container(stack![col].push(section_indicator(t, travel)))
            .padding(Padding {
                top: 2.0,
                right: 0.0,
                bottom: 4.0,
                left: 0.0,
            })
            .into()
    } else {
        col.spacing(2).into()
    }
}

/// Icon-only rail for narrow windows.
pub fn view_rail<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let glass = t.glass;
    let upd = update_available(app);

    let expand_label = if is_narrow(app) {
        "Show sidebar (Ctrl+B)"
    } else {
        "Unfold sidebar (Ctrl+B)"
    };
    let cap: Element<'_, Message> = if t.chapters() {
        iced::widget::image(crate::chapters::mark()).width(30).height(30).into()
    } else {
        brand_mark(t, 20.0)
    };
    let mark = hint(
        button(cap)
            .padding(0)
            .style(theme::btn_frameless(t))
            .on_press(Message::ToggleSidebar),
        expand_label,
        t,
        font,
    );

    let (_, _, prof_dot) = active_profile(app);
    let profile = hint(
        button(
            container(profile_avatar(t, prof_dot, 26.0, flare_pulse(app)))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(38.0))
        .padding(0)
        .class(switcher_cls(app.profile_menu_open))
        .on_press(Message::ToggleProfileMenu),
        "Switch profile",
        t,
        font,
    );

    let search = hint(
        button(
            container(icon_canvas(UiIcon::Search, theme::rgb(p.ink_2), 15.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .class(theme::btn_ghost_cls(false))
        .on_press(Message::ToggleCommandPalette),
        "Search (Ctrl+K)",
        t,
        font,
    );

    let mut nav = column![]
        .spacing(RAIL_GAP)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    // Same travelling plate as the full sidebar, on a layer under the buttons.
    let travel = if t.chapters() { None } else { tab_travel(app) };
    for (gi, (_, tabs)) in GROUPS.iter().enumerate() {
        if gi > 0 {
            nav = nav.push(
                container(
                    container(Space::new())
                        .width(Length::Fixed(20.0))
                        .height(Length::Fixed(1.0))
                        .style(theme::rule_style(t)),
                )
                .padding([if glass { 4 } else { 0 }, 0]),
            );
        }
        for &tab in tabs.iter() {
            let active = app.tab == tab;
            let plate = active && travel.is_none();
            let lit = travel.map_or(if active { 1.0 } else { 0.0 }, |tr| tr.lit(tab));
            let icon_col = mix(
                theme::rgb(if glass { p.ink_3 } else { p.ink_2 }),
                theme::rgb(if t.chapters() { p.panel } else { accent_ink(t) }),
                lit,
            );
            let mut glyph: Element<'a, Message> =
                container(icon_canvas(tab_icon(tab), icon_col, 17.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into();
            if tab == Tab::Settings && upd {
                glyph = stack![
                    glyph,
                    container(views::status_dot(p.brass_hi, 6.0))
                        .align_right(Length::Fill)
                        .padding([5, 6]),
                ]
                .into();
            }
            nav = nav.push(hint(
                button(glyph)
                    .width(Length::Fixed(RAIL_BTN_W))
                    .height(Length::Fixed(RAIL_BTN_H))
                    .padding(0)
                    .class(nav_row_cls_lit(plate, lit))
                    .on_press(Message::SelectTab(tab)),
                tab.label(),
                t,
                font,
            ));
        }
    }

    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let cpu_temp = s.cpu_temp.map(|v| glided(app, "cpu_temp", v));
    let cpu = text(sensors::format_temp(cpu_temp, unit))
        .size(if glass { 14.0 } else { 12.5 })
        .font(theme::numeral_regular(t.design))
        .color(theme::rgb(views::thermal_temp_color(
            cpu_temp,
            t,
            if glass { p.ink } else { p.ink_2 },
        )));

    let on = app.snapshot.effective_scene.on;
    let power = hint(
        button(
            container(icon_canvas(
                UiIcon::Power,
                theme::rgb(if on { t.primary_ink } else { p.ink_2 }),
                15.0,
            ))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .class(theme::power_circle_cls(on))
        .on_press(Message::TogglePower),
        if on {
            "Turn lights off"
        } else {
            "Turn lights on"
        },
        t,
        font,
    );

    let body = column![
        Space::new().height(14),
        mark,
        Space::new().height(14),
        profile,
        Space::new().height(6),
        search,
        Space::new().height(10),
        theme::styled_scrollable(underlay(nav, rail_indicator(t, travel)), t)
            .height(Length::Fill),
        Space::new().height(6),
        cpu,
        Space::new().height(10),
        power,
    ]
    .spacing(0)
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .height(Length::Fill);

    container(body)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 14.0,
            left: 0.0,
        })
        .width(Length::Fixed(RAIL_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Floating profile list opened from the sidebar switcher.
pub fn view_profile_menu<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    left: f32,
    top: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let semibold = theme::ui_semibold(t.design);
    let med = medium(t);
    let cfg = &app.snapshot.config;

    let mut list = column![].spacing(2);
    let count = cfg.presets.len();
    for (i, pr) in cfg.presets.iter().enumerate() {
        let active = cfg.active_preset.as_deref() == Some(pr.id.as_str());
        let mut r = row![
            profile_avatar(
                t,
                views::scene_dot_color(pr.effect, &pr.params),
                26.0,
                FlarePulse::default(),
            ),
            column![
                text(views::truncate_str(&pr.name, 24))
                    .size(13)
                    .font(if active { med } else { font }),
                text(pr.effect.label())
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(0)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if active {
            r = r.push(icon_canvas(UiIcon::Check, theme::rgb(accent_ink(t)), 13.0));
        }
        // Rows follow one another down out of the switcher as the menu opens.
        list = list.push(shift(
            button(r)
                .padding(Padding {
                    top: 6.0,
                    right: 10.0,
                    bottom: 6.0,
                    left: 6.0,
                })
                .width(Length::Fill)
                .class(nav_row_cls(active))
                .on_press(Message::ApplyPreset(pr.id.clone())),
            Vector::new(0.0, -cascade(app, i, count, 6.0)),
            1.0,
        ));
    }

    let manage = button(
        row![
            icon_canvas(UiIcon::Sliders, theme::rgb(p.ink_3), 13.0),
            text("Manage profiles").size(12.5).font(font),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .class(theme::btn_ghost_cls(false))
    .on_press(Message::SelectTab(Tab::Lighting));

    let header = row![
        text("Profiles")
            .size(12)
            .font(if t.glass { med } else { semibold })
            .color(theme::rgb(p.ink_3)),
        Space::new().width(Length::Fill),
        text(cfg.presets.len().to_string())
            .size(11)
            .font(theme::mono_font())
            .color(theme::rgb(p.ink_3)),
    ]
    .align_y(Alignment::Center);

    let max_menu_w = (app.window_size.width - left - 12.0).clamp(160.0, 264.0);
    let max_menu_h = (app.window_size.height - (top + MENU_NUDGE) - 12.0).clamp(80.0, 520.0);
    let face = container(
        column![
            container(header).padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 2.0,
                left: 10.0,
            }),
            theme::styled_scrollable(list, t).height(Length::Shrink),
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(theme::rule_style(t)),
            manage,
        ]
        .spacing(6),
    )
    .padding(6)
    .width(Length::Fixed(max_menu_w))
    .max_height(max_menu_h)
    .style(views_palette::sheet_style(t, 14.0));
    // Glass floats on a near-opaque base so the sidebar never reads through the menu.
    let card = if t.glass {
        container(face).style(views_palette::sheet_base_style(t, 14.0))
    } else {
        face
    };

    let positioned = container(mouse_area(card).on_press(Message::Noop))
        .padding(Padding {
            top: top + MENU_NUDGE,
            right: 0.0,
            bottom: 0.0,
            left,
        })
        .width(Length::Fill)
        .height(Length::Fill);

    mouse_area(positioned)
        .on_press(Message::CloseProfileMenu)
        .into()
}

/// Narrow-window peek: the full sidebar floats over the page with a scrim.
pub fn view_peek<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let scrim = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::ToggleSidebar);
    let panel: Element<'a, Message> = if t.glass {
        row![
            container(
                container(view_sidebar(app, t, font))
                    .height(Length::Fill)
                    .style(peek_glow_style(t)),
            )
            .height(Length::Fill)
            .style(peek_backing_style(t)),
            container(Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fill)
                .style(theme::rule_style(t)),
        ]
        .height(Length::Fill)
        .into()
    } else {
        theme::shadow_wrap(view_sidebar(app, t, font), t, 0.0, theme::modal_shadow(t)).into()
    };
    row![panel, scrim]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::split_unit;

    #[test]
    fn linux_hwmon_sidebar_keeps_the_figure_and_unit_on_one_line() {
        use super::readout_text;
        assert_eq!(readout_text("53".into(), "°C"), "53°C");
        assert_eq!(readout_text("122".into(), "°F"), "122°F");
        assert_eq!(readout_text("0".into(), "%"), "0%");
        assert_eq!(readout_text("80".into(), "W"), "80 W");
        assert_eq!(readout_text("—".into(), ""), "—");
    }

    #[test]
    fn readings_split_into_figure_and_unit() {
        assert_eq!(split_unit("49°C"), ("49", "°C"));
        assert_eq!(split_unit("136 W"), ("136", "W"));
        assert_eq!(split_unit("45%"), ("45", "%"));
        assert_eq!(split_unit("—"), ("—", ""));
        assert_eq!(split_unit("72"), ("72", ""));
    }
}
