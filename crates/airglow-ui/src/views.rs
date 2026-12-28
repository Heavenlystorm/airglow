//! Shared UI instrument helpers (pill toggle, segmented rail, hero readouts, dusk masthead),
//! the responsive 4-column Bento Overview Tile Workshop + Theater Rig Mode,
//! Compact Mini-Mode, and Fans view.

use std::borrow::Cow;

use airglow_core::config::{
    OverviewTile, OverviewTileKind, OverviewWorkspace, SAFETY_TEMP, TempUnit, TileStyle,
};
use airglow_core::effects::{BlendMode, EffectId, HARMONIES, LayerKind, SceneParams};
use airglow_core::sensors;
use airglow_core::updates::UpdateStatus;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, renderer};
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, image, row, slider, stack, text,
    text_input,
};
use iced::{Alignment, ContentFit, Element, Event, Length, Padding, Rectangle, Size, Theme, mouse};

use crate::bento_grid::{BentoGrid, BentoSpec, reading_ranks};
use crate::canvas_ambient::{AudioVisualizerCanvas, FireflyParticlesCanvas, UiIcon, icon_canvas};
use crate::canvas_colorwheel::{ColorWheelMessage, color_wheel_view};
use crate::canvas_stage::CaseStageCanvas;
use crate::canvas_widgets::{
    BarMeterCanvas, ChartMotion, EffectThumbCanvas, GaugeFace, MiniFanCurveCanvas,
    PowerGraphCanvas, RadialGaugeCanvas, SparklineCanvas,
};
use crate::motion::{self, MotionLevel};
use crate::theme::{self, DesignTokens};
use crate::views_palette;
use crate::{AddTileTab, AirglowApp, LayerPatch, Message};

pub const CURATED_SWATCHES: [[u8; 3]; 12] = [
    [255, 255, 255],
    [239, 90, 72],
    [255, 122, 26],
    [242, 185, 75],
    [124, 197, 142],
    [0, 224, 200],
    [0, 155, 222],
    [47, 91, 255],
    [138, 61, 255],
    [255, 47, 180],
    [255, 160, 122],
    [186, 224, 255],
];

/// Dot colour for a profile or scene: the profile's own primary colour wherever the effect
/// paints with it (Solid, Breathing, Gradient, Comet, Meteor shower, Temperature, Music
/// pulse); a signature colour for effects that bring their own palette. Prefer
/// `scene_dot_color` when the full parameters are at hand, so colour-list effects show their
/// first colour too.
pub fn preset_dot_color(effect: EffectId, color: [u8; 3]) -> [u8; 3] {
    match effect {
        EffectId::Rainbow | EffectId::Cycle => [255, 70, 160],
        EffectId::Heatmap => [70, 185, 255],
        EffectId::Aurora => [110, 232, 196],
        EffectId::FireflySwarm => [255, 195, 139],
        eff if eff.is_journey() => eff
            .signature_colors()
            .map(|(c1, _)| c1)
            .unwrap_or(color),
        EffectId::Screen => [255, 145, 60],
        EffectId::Spectrum => [0, 224, 160],
        EffectId::Studio => [0, 224, 200],
        EffectId::Off => [70, 74, 80],
        _ => color,
    }
}

/// `preset_dot_color` with the full scene parameters: effects driven by a colour list (Aurora,
/// Firefly swarm, Meteor shower, Gradient) show the first colour of that list.
pub fn scene_dot_color(effect: EffectId, params: &SceneParams) -> [u8; 3] {
    let list = params.colors.len();
    match effect {
        EffectId::Aurora | EffectId::MeteorShower | EffectId::Gradient if list >= 2 => {
            params.colors[0]
        }
        EffectId::FireflySwarm if list >= 3 => params.colors[0],
        _ => preset_dot_color(effect, params.color),
    }
}

// ---------------------------------------------------------------------------
// Motion. Readings, gauges and graphs read through the app's motion clock: numbers count up
// on page entry and glide to each new sample, charts draw in and glide between samples. With
// Motion off every helper returns the settled value, so pages appear instantly and identical
// to their resting state.
// ---------------------------------------------------------------------------

/// Displayed value of a reading the engine tracks (see `Motion::value`).
fn shown(app: &AirglowApp, key: &str, raw: f32) -> f32 {
    app.motion.value(key, raw)
}

fn shown_opt(app: &AirglowApp, key: &str, raw: Option<f32>) -> Option<f32> {
    raw.map(|v| shown(app, key, v))
}

/// Linear 0 → 1 clock of the `i`-th chart reveal (undoes the engine's ease-in-out).
fn reveal_linear(app: &AirglowApp, i: usize) -> f32 {
    let y = app.motion.reveal(i);
    if y >= 1.0 {
        1.0
    } else if y <= 0.0 {
        0.0
    } else if y < 0.5 {
        (y / 4.0).cbrt()
    } else {
        1.0 - (2.0 * (1.0 - y)).cbrt() / 2.0
    }
}

/// Count-up factor for readings the engine does not track (Full motion only, like the
/// engine's own count-ups).
fn count_up(app: &AirglowApp, i: usize) -> f32 {
    if app.motion.level == MotionLevel::Full {
        motion::ease_out(reveal_linear(app, i))
    } else {
        1.0
    }
}

/// Motion for the `i`-th chart on the page: draw-in, glide between samples and a pulsing
/// live dot (the last two only while ambient motion is allowed).
fn chart_motion(app: &AirglowApp, i: usize) -> ChartMotion {
    let m = &app.motion;
    let ambient = m.ambient();
    ChartMotion {
        reveal: m.reveal(i),
        reveal_b: m.reveal(i + 2),
        phase: if ambient { m.sample_phase() } else { 1.0 },
        pulse: ambient.then(|| m.seconds()),
        overshoot: 0.0,
    }
}

/// Entrance overshoot of a gauge, in percent points: while its reading counts up, the arc
/// sweeps a touch past the value and settles back (the difference between an ease-out-back
/// and the plain ease-out of the count-up). Full motion only.
fn gauge_overshoot(app: &AirglowApp, i: usize, target_pct: f32) -> f32 {
    if app.motion.level != MotionLevel::Full {
        return 0.0;
    }
    // A shorter window than the reveal, so the settle lands within about a second.
    let q = (reveal_linear(app, i) * 0.95 / 0.70).min(1.0);
    if q <= 0.0 || q >= 1.0 {
        return 0.0;
    }
    target_pct * 0.55 * 1.25 * q * (1.0 - q).powi(2)
}

/// Rise distance of entering tiles.
fn tile_rise(app: &AirglowApp) -> f32 {
    match app.motion.level {
        MotionLevel::Full => 14.0,
        MotionLevel::Reduced => 6.0,
        MotionLevel::Off => 0.0,
    }
}

pub fn thermal_temp_color(temp_c: Option<f32>, t: DesignTokens, normal: u32) -> u32 {
    match temp_c {
        Some(v) if v >= SAFETY_TEMP => t.p.hot,
        Some(v) if v >= 80.0 => t.p.warm,
        _ => normal,
    }
}

// ---------------------------------------------------------------------------
// Aurora glass helpers. Each one returns the existing theme style outside glass, so every
// other design renders exactly as before.
// ---------------------------------------------------------------------------

/// Number and count-sensitive English noun for UI status labels.
pub(crate) fn quantity(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Geist Medium for tile titles and section headings.
fn ui_medium(t: DesignTokens) -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Medium,
        ..theme::ui_font(t.design)
    }
}

/// Height of the title band on glass tiles; header action buttons fit inside it, so titles
/// share one baseline across the grid whether or not a tile has actions.
const GLASS_TITLE_BAND: f32 = 22.0;

/// Tile title. On glass it steps back (Geist Medium, secondary ink) so the reading leads.
fn tile_title<'a>(
    label: impl iced::widget::text::IntoFragment<'a>,
    legacy_size: f32,
    t: DesignTokens,
) -> Element<'a, Message> {
    if t.glass {
        text(label)
            .size(14)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink))
            .height(Length::Fixed(GLASS_TITLE_BAND))
            .align_y(iced::alignment::Vertical::Center)
            .into()
    } else {
        text(label)
            .size(legacy_size)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink))
            .into()
    }
}

/// Quiet secondary line used on glass where other designs show a badge.
fn glass_meta<'a>(
    label: impl iced::widget::text::IntoFragment<'a>,
    t: DesignTokens,
) -> Element<'a, Message> {
    text(label)
        .size(12)
        .font(theme::ui_font(t.design))
        .color(theme::rgb(t.p.ink_3))
        .into()
}

fn glass_plate(fill: iced::Color, edge: f32, radius: f32) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(iced::Background::Color(fill)),
        border: if edge > 0.0 {
            theme::glass_edge(edge, radius)
        } else {
            iced::Border {
                radius: iced::border::Radius::from(radius),
                ..Default::default()
            }
        },
        ..Default::default()
    }
}

/// Glass plate on Aurora, `fallback` on every other design.
fn glass_or<F>(
    t: DesignTokens,
    glass: iced::widget::container::Style,
    fallback: F,
) -> impl Fn(&iced::Theme) -> iced::widget::container::Style
where
    F: Fn(&iced::Theme) -> iced::widget::container::Style,
{
    move |th| if t.glass { glass } else { fallback(th) }
}

fn glass_quiet_style(t: DesignTokens, active: bool, status: button::Status) -> button::Style {
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let disabled = matches!(status, button::Status::Disabled);
    let bg = if pressed {
        theme::glass_shade(0.20)
    } else if hovered {
        theme::glass_fill(0.10)
    } else if active {
        theme::glass_fill(0.075)
    } else {
        iced::Color::TRANSPARENT
    };
    let edge = if hovered {
        0.14
    } else if active {
        0.10
    } else {
        0.0
    };
    button::Style {
        background: Some(iced::Background::Color(bg)),
        text_color: theme::rgb(if disabled {
            p.ink_3
        } else if hovered || active {
            p.ink
        } else {
            p.ink_2
        }),
        border: if edge > 0.0 {
            theme::glass_edge(edge, 999.0)
        } else {
            iced::Border {
                radius: iced::border::Radius::from(999.0),
                ..Default::default()
            }
        },
        shadow: iced::Shadow::default(),
        snap: true,
    }
}

/// Tile header action: transparent until hovered on glass, the masthead pill elsewhere.
/// Zero heap allocations (ZST closure reading active frame tokens).
fn tile_action_cls(active: bool) -> button::StyleFn<'static, Theme> {
    fn eval(active: bool, th: &Theme, status: button::Status) -> button::Style {
        let t = theme::active_tokens();
        if t.glass {
            glass_quiet_style(t, active, status)
        } else {
            theme::masthead_pill_btn(t, active)(th, status)
        }
    }
    if active {
        Box::new(|th, status| eval(true, th, status))
    } else {
        Box::new(|th, status| eval(false, th, status))
    }
}

/// Catalog "add" action: secondary on glass (many on screen at once), primary elsewhere.
fn catalog_add_btn(_t: DesignTokens) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |th, status| {
        let t = theme::active_tokens();
        if t.glass {
            theme::btn_secondary(t, false)(th, status)
        } else {
            theme::btn_primary(t)(th, status)
        }
    }
}

/// Small text toggle (layer on/off): quiet on glass, ghost pill elsewhere.
fn quiet_toggle_cls(active: bool) -> button::StyleFn<'static, Theme> {
    fn eval(active: bool, th: &Theme, status: button::Status) -> button::Style {
        let t = theme::active_tokens();
        if t.glass {
            let mut s = glass_quiet_style(t, false, status);
            if active && !matches!(status, button::Status::Hovered | button::Status::Pressed) {
                s.text_color = theme::rgb(t.p.ink);
            } else if !active {
                s.text_color = theme::rgb(t.p.ink_3);
            }
            s
        } else {
            theme::btn_ghost(t, active)(th, status)
        }
    }
    if active {
        Box::new(|th, status| eval(true, th, status))
    } else {
        Box::new(|th, status| eval(false, th, status))
    }
}

/// Frosted card button (profile and harmony cards). The selected card takes the one accent.
fn glass_card_cls(active: bool) -> button::StyleFn<'static, Theme> {
    fn eval(active: bool, th: &Theme, status: button::Status) -> button::Style {
        let t = theme::active_tokens();
        if !t.glass {
            return theme::bento_profile_card_btn(t, active)(th, status);
        }
        let p = t.p;
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let radius = 14.0;
        let bg = if pressed {
            theme::glass_shade(0.16)
        } else if active {
            theme::rgba(p.brass, if hovered { 0.20 } else { 0.15 })
        } else if hovered {
            theme::glass_fill(0.10)
        } else {
            theme::glass_fill(0.045)
        };
        let border = if active {
            iced::Border {
                color: theme::rgba(p.brass_hi, 0.72),
                width: 1.5,
                radius: iced::border::Radius::from(radius),
            }
        } else {
            theme::glass_edge(if hovered { 0.18 } else { 0.08 }, radius)
        };
        button::Style {
            background: Some(iced::Background::Color(bg)),
            text_color: theme::rgb(p.ink),
            border,
            shadow: iced::Shadow::default(),
            snap: true,
        }
    }
    if active {
        Box::new(|th, status| eval(true, th, status))
    } else {
        Box::new(|th, status| eval(false, th, status))
    }
}

/// Frosted list row (Studio layers and saved looks). Selection reads as a brighter pane with a
/// soft accent edge instead of a heavy frame.
fn glass_row_frame_cls(selected: bool) -> iced::widget::container::StyleFn<'static, Theme> {
    fn eval(selected: bool, th: &Theme) -> iced::widget::container::Style {
        let t = theme::active_tokens();
        if !t.glass {
            return theme::profile_card_frame(t, selected)(th);
        }
        let p = t.p;
        let radius = 12.0;
        iced::widget::container::Style {
            background: Some(iced::Background::Color(if selected {
                theme::glass_fill(0.10)
            } else {
                theme::glass_fill(0.035)
            })),
            border: if selected {
                iced::Border {
                    color: theme::rgba(p.brass_hi, 0.50),
                    width: 1.0,
                    radius: iced::border::Radius::from(radius),
                }
            } else {
                theme::glass_edge(0.06, radius)
            },
            text_color: Some(theme::rgb(p.ink)),
            ..Default::default()
        }
    }
    if selected {
        Box::new(|th| eval(true, th))
    } else {
        Box::new(|th| eval(false, th))
    }
}

pub(crate) const PILL_TOGGLE_FOCUS_ID_STR: &str = "__airglow_pill_toggle__";

pub(crate) fn pill_toggle_focus_id() -> &'static iced::advanced::widget::Id {
    static ID: std::sync::OnceLock<iced::advanced::widget::Id> = std::sync::OnceLock::new();
    ID.get_or_init(|| iced::advanced::widget::Id::new(PILL_TOGGLE_FOCUS_ID_STR))
}

struct PillToggle {
    t: DesignTokens,
    on: bool,
    on_press: Message,
}

#[derive(Default)]
struct PillToggleState {
    is_pressed: bool,
    is_focused: bool,
    /// `(hovered, pressed, focused)` as last drawn, so a change can request a redraw like iced's button.
    drawn: Option<(bool, bool, bool)>,
}

impl iced::advanced::widget::operation::Focusable for PillToggleState {
    fn is_focused(&self) -> bool {
        self.is_focused
    }

    fn focus(&mut self) {
        self.is_focused = true;
    }

    fn unfocus(&mut self) {
        self.is_focused = false;
    }
}

impl Widget<Message, Theme, iced::Renderer> for PillToggle {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PillToggleState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PillToggleState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(42.0), Length::Fixed(22.0))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fixed(42.0), Length::Fixed(22.0), Size::ZERO))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<PillToggleState>();
        operation.focusable(Some(pill_toggle_focus_id()), layout.bounds(), state);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<PillToggleState>();
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if cursor.is_over(bounds) {
                    state.is_pressed = true;
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.is_pressed => {
                state.is_pressed = false;
                if cursor.is_over(bounds) {
                    shell.publish(self.on_press.clone());
                }
                shell.capture_event();
            }
            Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    state.is_pressed = true;
                    shell.capture_event();
                }
            }
            Event::Touch(iced::touch::Event::FingerLifted { position, .. }) if state.is_pressed => {
                state.is_pressed = false;
                if bounds.contains(*position) {
                    shell.publish(self.on_press.clone());
                }
                shell.capture_event();
            }
            Event::Touch(iced::touch::Event::FingerLost { .. })
            | Event::Window(iced::window::Event::Unfocused) => {
                state.is_pressed = false;
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key:
                    iced::keyboard::Key::Named(
                        iced::keyboard::key::Named::Space | iced::keyboard::key::Named::Enter,
                    ),
                ..
            }) if state.is_focused && !shell.is_event_captured() => {
                shell.publish(self.on_press.clone());
                shell.capture_event();
                shell.request_redraw();
            }
            _ => {}
        }
        // iced redraws reactively: ask for a frame when hover/press/focus changes.
        let current = (cursor.is_over(bounds), state.is_pressed, state.is_focused);
        if let Event::Window(iced::window::Event::RedrawRequested(_)) = event {
            state.drawn = Some(current);
        } else if state.drawn.is_some_and(|drawn| drawn != current) {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<PillToggleState>();
        let hovered = cursor.is_over(bounds);
        let status = if state.is_pressed && hovered {
            button::Status::Pressed
        } else if hovered || state.is_focused {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let track = theme::toggle_track_btn(self.t, self.on)(theme, status);
        if let Some(bg) = track.background {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: track.border,
                    shadow: track.shadow,
                    snap: track.snap,
                },
                bg,
            );
        }
        let knob = theme::toggle_knob_style(self.t, self.on)(theme);
        if let Some(bg) = knob.background {
            let knob_x = if self.on {
                bounds.x + bounds.width - 3.0 - 16.0
            } else {
                bounds.x + 3.0
            };
            let knob_y = bounds.y + (bounds.height - 16.0) * 0.5;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: knob_x,
                        y: knob_y,
                        width: 16.0,
                        height: 16.0,
                    },
                    border: knob.border,
                    shadow: knob.shadow,
                    snap: knob.snap,
                },
                bg,
            );
        }
        if state.is_focused {
            let ring_rad = if self.t.p.square_corners { 0.0 } else { 13.0 };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x - 2.0,
                        y: bounds.y - 2.0,
                        width: bounds.width + 4.0,
                        height: bounds.height + 4.0,
                    },
                    border: iced::Border {
                        color: theme::rgb(self.t.p.brass_hi),
                        width: 1.5,
                        radius: iced::border::Radius::from(ring_rad),
                    },
                    shadow: iced::Shadow::default(),
                    snap: true,
                },
                iced::Background::Color(iced::Color::TRANSPARENT),
            );
        }
    }
}

pub fn pill_toggle<'a>(t: DesignTokens, on: bool, on_press: Message) -> Element<'a, Message> {
    Element::new(PillToggle { t, on, on_press })
}

pub(crate) fn device_confirmation<'a>(
    t: DesignTokens,
    font: iced::Font,
    action: crate::DeviceAction,
    detail: String,
    confirm: &'static str,
) -> Element<'a, Message> {
    column![
        text(detail)
            .size(12.5)
            .font(font)
            .color(theme::rgb(t.p.ink)),
        row![
            button(text(confirm).size(12.0).font(theme::ui_semibold(t.design)))
                .padding([6, 11])
                .style(theme::btn_danger(t))
                .on_press(Message::ConfirmDeviceAction(action)),
            button(text("Cancel").size(12.0).font(font))
                .padding([6, 11])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::ReviewDeviceAction(None)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(8)
    .width(Length::Fill)
    .into()
}

pub fn view_conflict_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    if crate::launch_flags().preview {
        return None;
    }
    let config = &app.snapshot.config;
    let mut visible = app
        .snapshot
        .conflicts
        .iter()
        .filter(|c| !config.is_conflict_warning_hidden(&c.name))
        .peekable();
    visible.peek()?;
    let p = t.p;

    let mut items = column![
        text("Other RGB software is running")
            .size(11)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(p.warm)),
    ]
    .spacing(6);

    for app_c in visible {
        let target = crate::DeviceAction::ForceClose(app_c.name.clone());
        if app.pending_device_action.as_ref() == Some(&target) {
            items = items.push(device_confirmation(
                t,
                font,
                target,
                format!(
                    "Force close {}? Unsaved changes in that app will be lost.",
                    app_c.name
                ),
                "Force close",
            ));
            continue;
        }

        let detail = text(format!(
            "{} may also control {}.",
            app_c.name, app_c.conflicts_with
        ))
        .size(12.5)
        .font(font)
        .color(theme::rgb(p.ink))
        .width(Length::Fill);
        let mut actions = row![].spacing(6).align_y(Alignment::Center);
        if app_c.is_service {
            actions = actions.push(
                text(if cfg!(windows) { "Windows service" } else { "Manage externally" })
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
            );
        } else {
            actions = actions.push(
                button(text("Force close…").size(11.5).font(font))
                    .padding([5, 10])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::ReviewDeviceAction(Some(target))),
            );
        }
        actions = actions.push(
            button(text("Hide warning").size(11.5).font(font))
                .padding([5, 10])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::SetConflictWarningHidden(app_c.name.clone(), true)),
        );
        if app.tab == crate::Tab::Devices || app.window_size.width < 980.0 {
            items = items.push(column![detail, actions].spacing(6));
        } else {
            items = items.push(row![detail, actions].spacing(10).align_y(Alignment::Center));
        }
    }

    Some(
        container(items)
            .padding([10, 14])
            .style(theme::banner_style(t, p.warm))
            .into(),
    )
}

pub fn view_engine_dead_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    if !app.engine_dead {
        return None;
    }
    let p = t.p;
    let detail = app.engine_error.as_deref().unwrap_or(
        "The background hardware engine stopped unexpectedly. Restart Airglow to resume lighting and fan control.",
    );
    Some(
        container(
            row![
                column![
                    text("Hardware engine stopped")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.hot)),
                    text(detail)
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink)),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(
                    text("Quit Airglow")
                        .size(11.5)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([6, 12])
                .style(theme::btn_danger(t))
                .on_press(Message::QuitApp),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::banner_style(t, p.hot))
        .into(),
    )
}

pub fn view_corrupt_config_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    if !app.snapshot.loaded_from_corrupt_config || app.corrupt_config_banner_dismissed {
        return None;
    }
    let p = t.p;
    Some(
        container(
            row![
                column![
                    text("Recovered from unreadable configuration")
                        .size(12)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.warm)),
                    text("Airglow could not parse your previous config.json and started with safe defaults. Your original file was backed up beside config.json as config.json.corrupt-* before any changes are written.")
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink)),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(text("Dismiss").size(11).font(font))
                    .padding([5, 11])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::DismissCorruptConfigBanner),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::banner_style(t, p.warm))
        .into(),
    )
}

pub fn view_safety_override_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    let reason = app.snapshot.safety_override_reason.as_deref()?;
    let p = t.p;
    Some(
        container(
            row![
                status_dot(p.hot, 8.0),
                column![
                    text("Thermal safety override active")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.hot)),
                    text(format!(
                        "{reason} reached its temperature limit. Airglow requests 100% on controlled fans until a fresh reading confirms cooling. Check the sensor connection if readings stop."
                    ))
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink)),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    text("Open Fans")
                        .size(11.5)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([5, 12])
                .style(theme::btn_danger(t))
                .on_press(Message::SelectTab(crate::Tab::Fans)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::banner_style(t, p.hot))
        .into(),
    )
}

pub fn view_update_error_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    let err = app.snapshot.update_last_error.as_deref()?;
    let p = t.p;
    Some(
        container(
            row![
                status_dot(p.warm, 7.5),
                column![
                    text("Update error")
                        .size(12)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.warm)),
                    text(err)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink)),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(text("Updates").size(11).font(theme::ui_semibold(t.design)))
                    .padding([5, 11])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::JumpSettingsSection(
                        crate::SettingsSection::Updates
                    )),
                button(text("Dismiss").size(11).font(font))
                    .padding([5, 11])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::DismissUpdateError),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::banner_style(t, p.warm))
        .into(),
    )
}

pub fn update_banner_key(status: &UpdateStatus) -> Option<String> {
    match status {
        UpdateStatus::Available { latest, .. } => Some(format!("avail:{latest}")),
        UpdateStatus::ReadyToRestart { latest, .. } => Some(format!("ready:{latest}")),
        _ => None,
    }
}

pub fn view_update_available_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    // Avoid duplicating the full interactive card when already viewing Settings → Updates.
    if app.tab == crate::Tab::Settings
        && app.settings_section == crate::SettingsSection::Updates
    {
        return None;
    }
    let key = update_banner_key(&app.snapshot.update_status)?;
    if app.dismissed_update_banner_key.as_deref() == Some(key.as_str()) {
        return None;
    }
    let p = t.p;
    match &app.snapshot.update_status {
        UpdateStatus::ReadyToRestart { latest, .. } => Some(
            container(
                row![
                    status_dot(p.ok, 7.5),
                    column![
                        text(format!("Airglow v{latest} is ready to install"))
                            .size(12.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ok)),
                        text(if app.setup.busy {
                            "You can restart when hardware setup finishes."
                        } else {
                            "Update verified. Restart Airglow when you’re ready."
                        })
                            .size(11.5)
                            .font(font)
                            .color(theme::rgb(p.ink)),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(
                        text("Restart to update")
                            .size(11.5)
                            .font(theme::ui_semibold(t.design)),
                    )
                    .padding([5, 12])
                    .style(theme::btn_primary(t))
                    .on_press_maybe((!app.setup.busy).then_some(Message::ApplyStagedUpdateAndRestart)),
                    button(text("Later").size(11).font(font))
                        .padding([5, 11])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::DismissUpdateBanner),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 14])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.ok))
            .into(),
        ),
        UpdateStatus::Available {
            latest,
            exe_url,
            sha256_url,
            is_prerelease,
            ..
        } => {
            let can_stage = cfg!(windows) && exe_url.is_some() && sha256_url.is_some();
            let title = if *is_prerelease {
                format!("Airglow v{latest} (pre-release) is available")
            } else {
                format!("Airglow v{latest} is available")
            };
            let mut action_row = row![
                status_dot(p.brass_hi, 7.5),
                column![
                    text(title)
                        .size(12.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.brass_hi)),
                    text(if cfg!(target_os = "linux") {
                        "Open Updates to get the full Linux installer."
                    } else {
                        "A newer version is ready with verified SHA-256 download."
                    })
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink)),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if can_stage {
                action_row = action_row.push(
                    button(
                        text("Download & update")
                            .size(11.5)
                            .font(theme::ui_semibold(t.design)),
                    )
                    .padding([5, 12])
                    .style(theme::btn_primary(t))
                    .on_press(Message::DownloadAndStageUpdate),
                );
            }
            action_row = action_row
                .push(
                    button(text("Updates").size(11).font(theme::ui_semibold(t.design)))
                        .padding([5, 11])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::JumpSettingsSection(
                            crate::SettingsSection::Updates
                        )),
                )
                .push(
                    button(text("Later").size(11).font(font))
                        .padding([5, 11])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::DismissUpdateBanner),
                );
            Some(
                container(action_row)
                    .padding([10, 14])
                    .width(Length::Fill)
                    .style(theme::banner_style(t, p.brass))
                    .into(),
            )
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewSetupBannerKind {
    NoRgbNoLhm,
    LhmOnlyNoRgb,
    SampleZonesWithRgbHw,
}

fn preview_setup_banner_kind(
    edit_tiles_mode: bool,
    has_rgb_hw: bool,
    lhm_connected: bool,
    using_sample_zones: bool,
) -> Option<PreviewSetupBannerKind> {
    if edit_tiles_mode || (has_rgb_hw && !using_sample_zones) {
        return None;
    }
    if !has_rgb_hw && !lhm_connected {
        Some(PreviewSetupBannerKind::NoRgbNoLhm)
    } else if !has_rgb_hw && lhm_connected {
        if using_sample_zones {
            Some(PreviewSetupBannerKind::LhmOnlyNoRgb)
        } else {
            None
        }
    } else {
        Some(PreviewSetupBannerKind::SampleZonesWithRgbHw)
    }
}

pub(crate) fn has_rgb_controller(app: &AirglowApp) -> bool {
    let snap = &app.snapshot;
    snap.hid_devices
        .iter()
        .any(|d| d.online && d.rgb_channels > 0)
        || (snap.config.settings.openrgb_enabled
            && snap.openrgb.connected
            && snap.openrgb_meta.iter().any(|d| !d.link.native_owned && d.led_count > 0))
}

// A frame can be enabled even when its controller has disconnected. Only claim
// what the engine knows about the mapping, not per-zone connectivity.
fn zone_summary(count: usize, sample: bool, connected: bool) -> String {
    let noun = if count == 1 { "zone" } else { "zones" };
    match (sample, connected) {
        (true, _) => format!("{count} sample {noun}"),
        (false, true) => format!("{count} {noun} enabled"),
        (false, false) => format!("{count} {noun} · Offline"),
    }
}

fn view_preview_setup_banner<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    if crate::launch_flags().preview {
        return None;
    }
    let s = &app.snapshot.sensors;
    let has_rgb_hw = has_rgb_controller(app);
    let kind = preview_setup_banner_kind(
        app.edit_tiles_mode,
        has_rgb_hw,
        s.has_live_sensors(),
        app.snapshot.using_sample_zones,
    )?;
    let p = t.p;
    let empty = crate::channel_ui::preferred(&app.snapshot.led_setup).filter(|c| c.needs_setup());
    let (headline, detail) = match kind {
        _ if empty.is_some_and(|c| c.adjustable) => (
            "Controller detected · Set up LEDs",
            "Enter the LED count for the parts connected to each lighting output.",
        ),
        _ if empty.is_some() => (
            "Controller detected · OpenRGB needs a channel length",
            "Set the LED count on your OpenRGB server, then rescan here.",
        ),
        PreviewSetupBannerKind::NoRgbNoLhm if s.is_cached_fallback => (
            "Lighting preview · Last sensor readings",
            "LibreHardwareMonitor stopped responding. Airglow is reconnecting.",
        ),
        PreviewSetupBannerKind::NoRgbNoLhm
            if s.online && app.snapshot.config.settings.demo_mode =>
        {
            (
                "Lighting preview · Simulated readings",
                "Temperatures and power are examples. Open the guide to connect your hardware.",
            )
        }
        PreviewSetupBannerKind::NoRgbNoLhm if s.native.is_some() => (
            "Lighting preview · System readings only",
            "Linux reports no hardware sensors. Check Devices for available readings and controllers.",
        ),
        PreviewSetupBannerKind::NoRgbNoLhm => (
            "Lighting preview · System readings only",
            "Airglow checks for lights and sensors automatically. Open the guide to review your connections.",
        ),
        PreviewSetupBannerKind::LhmOnlyNoRgb => (
            "Lighting preview · Sensors connected",
            if cfg!(target_os = "linux") {
                "Connect a supported USB device and select Rescan. Airglow includes the OpenRGB bridge."
            } else {
                "Connect a supported light and select Rescan in Devices. The full installer includes OpenRGB."
            },
        ),
        PreviewSetupBannerKind::SampleZonesWithRgbHw => (
            "Lighting preview · Controller detected",
            "Select Rediscover zones in Devices to replace the sample layout with your hardware.",
        ),
    };
    let info = row![
        status_dot(t.data_primary, 7.5),
        column![
            text(headline)
                .size(12.5)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(p.ink)),
            text(detail)
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_2)),
        ]
        .spacing(2)
        .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);
    let actions = row![
        button(
            text("Devices")
                .size(11.5)
                .font(theme::ui_semibold(t.design))
        )
        .padding([5, 11])
        .class(theme::btn_secondary_cls(false))
        .on_press(Message::SelectTab(crate::Tab::Devices)),
        button(text("Rescan").size(11.5).font(font))
            .padding([5, 11])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::RescanHardware),
        button(
            text(match empty {
                Some(c) if c.adjustable => "Set up LEDs",
                Some(_) => "OpenRGB steps",
                None => "Setup guide",
            })
                .size(11.5)
                .font(theme::ui_semibold(t.design))
        )
        .padding([5, 12])
        .style(theme::btn_primary(t))
        .on_press(if empty.is_some() { Message::ShowChannelSetup } else { Message::OpenSetupGuide(crate::SetupGoal::Lighting) }),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let banner: Element<'a, Message> = if app.window_size.width < 850.0 {
        column![info, actions].spacing(8).into()
    } else {
        row![info, actions]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    };
    Some(
        container(banner)
            .padding([10, 14])
            .width(Length::Fill)
            .style(theme::banner_style(t, t.data_primary))
            .into(),
    )
}

fn sleep_pill_label(remaining_s: Option<u32>) -> String {
    match remaining_s {
        Some(rem) => format!("Sleep {:02}:{:02}", rem / 60, rem % 60),
        None => "Sleep".to_string(),
    }
}

fn view_workspace_bar<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let cfg = &app.snapshot.config;
    let active_id = &cfg.active_workspace_id;

    let mut pills = row![
        text("Workspaces")
            .size(12)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(p.ink_3)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    for ws in &cfg.overview_workspaces {
        let is_active = ws.id == *active_id;
        pills = pills.push(
            button(
                text(truncate_str(&ws.name, 20))
                    .size(12)
                    .font(if is_active {
                        theme::ui_semibold(t.design)
                    } else {
                        font
                    }),
            )
            .padding([5, 12])
            .class(theme::masthead_pill_cls(is_active))
            .on_press(Message::SwitchWorkspace(ws.id.clone())),
        );
    }

    pills = pills.push(
        button(
            text("+ New workspace")
                .size(11.5)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([5, 11])
        .class(theme::masthead_pill_cls(app.workspace_create_open))
        .on_press(Message::ToggleWorkspaceCreate),
    );

    let mut right_tools = row![
        button(text("Rename").size(11.5).font(font))
            .padding([4, 10])
            .class(theme::btn_ghost_cls(app.workspace_rename_open))
            .on_press(Message::ToggleWorkspaceRename),
        button(text("Reset layout").size(11.5).font(font))
            .padding([4, 10])
            .class(theme::btn_ghost_cls(false))
            .on_press(Message::ResetActiveWorkspace),
    ]
    .spacing(5)
    .align_y(Alignment::Center);

    if cfg.overview_workspaces.len() > 1 {
        right_tools = right_tools.push(
            button(text("Delete").size(11.5).font(font))
                .padding([4, 10])
                .style(theme::btn_danger(t))
                .on_press(Message::DeleteWorkspace(active_id.clone())),
        );
    }

    let mut bar_col = column![
        row![pills.wrap(), right_tools]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap(),
    ]
    .spacing(8);

    if app.workspace_create_open {
        let templates = OverviewWorkspace::starter_templates_slice();
        let mut tpl_row = row![
            text("Template:")
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            button(text("Default").size(11.5).font(font))
                .padding([4, 10])
                .class(theme::masthead_pill_cls(app.workspace_template_draft.is_none()
                ))
                .on_press(Message::WorkspaceTemplateSelected(None)),
        ]
        .spacing(5)
        .align_y(Alignment::Center);

        for tpl in templates {
            let selected = app.workspace_template_draft.as_deref() == Some(tpl.id.as_str());
            tpl_row = tpl_row.push(
                button(text(tpl.name.as_str()).size(11.5).font(font))
                    .padding([4, 10])
                    .class(theme::masthead_pill_cls(selected))
                    .on_press(Message::WorkspaceTemplateSelected(Some(tpl.id.clone()))),
            );
        }

        bar_col = bar_col.push(
            row![
                views_palette::watch_text_input(
                    text_input("New workspace name…", &app.workspace_name_draft)
                        .style(theme::text_input_style(t))
                        .on_input(Message::WorkspaceNameDraftChanged)
                        .on_submit(Message::CreateWorkspace)
                        .width(Length::Fixed(190.0)),
                ),
                tpl_row.wrap(),
                button(text("Create").size(11.5).font(theme::ui_semibold(t.design)),)
                    .padding([5, 13])
                    .style(theme::btn_primary(t))
                    .on_press(Message::CreateWorkspace),
                button(text("Cancel").size(11.5).font(font))
                    .padding([5, 10])
                    .class(theme::btn_ghost_cls(false))
                    .on_press(Message::ToggleWorkspaceCreate),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }

    if app.workspace_rename_open {
        bar_col = bar_col.push(
            row![
                text("Rename workspace:")
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                views_palette::watch_text_input(
                    text_input("Workspace name…", &app.workspace_rename_draft)
                        .style(theme::text_input_style(t))
                        .on_input(Message::WorkspaceRenameDraftChanged)
                        .on_submit(Message::ConfirmWorkspaceRename)
                        .width(Length::Fixed(220.0)),
                ),
                button(
                    text("Save")
                        .size(11.5)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([5, 12])
                .style(theme::btn_primary(t))
                .on_press(Message::ConfirmWorkspaceRename),
                button(text("Cancel").size(11.5).font(font))
                    .padding([5, 10])
                    .class(theme::btn_ghost_cls(false))
                    .on_press(Message::ToggleWorkspaceRename),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }

    container(bar_col)
        .padding([9, 14])
        .width(Length::Fill)
        .class(theme::bento_tile_cls(false))
        .into()
}

/// Single clean, borderless floating Overview masthead directly on the deep plum ground.
fn view_overview_masthead<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let narrow = app.window_size.width < 720.0;
    let stacked = narrow || (app.edit_tiles_mode && app.window_size.width < 1050.0);
    let s = &app.snapshot.sensors;
    let ws_name = app.snapshot.config.active_workspace().name.as_str();
    let active_zones = app.snapshot.frames.iter().filter(|f| f.enabled).count();
    let connected = has_rgb_controller(app);
    let sample = app.snapshot.using_sample_zones;
    let zones_label = zone_summary(active_zones, sample, connected);

    let ws_expanded = app.workspaces_bar_open && !app.edit_tiles_mode;
    let manage_lbl = if ws_expanded {
        "Hide workspaces"
    } else {
        "Workspaces"
    };

    let mut subtitle_row = row![
        status_dot(
            if sample {
                t.data_primary
            } else if connected && active_zones > 0 {
                p.ok
            } else {
                p.warm
            },
            if t.glass { 6.0 } else { 7.0 }
        ),
        text(zones_label)
            .size(13)
            .font(font)
            .color(theme::rgb(p.ink_2)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let partial = !app.engine_dead && s.has_live_sensors() && s.thermal_incomplete();
    if s.is_cached_fallback || partial
        || (s.is_simulated() && app.snapshot.config.settings.demo_mode)
    {
        subtitle_row = subtitle_row
            .push(
                text("·")
                    .size(13)
                    .font(font)
                    .color(theme::rgba(p.ink_3, 0.55)),
            )
            .push(
                container(
                    text(if s.is_cached_fallback {
                        "Last readings"
                    } else if partial {
                        "Partial readings"
                    } else {
                        "Demo mode"
                    })
                        .size(11)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.warm)),
                )
                .padding([2, 8])
                .class(theme::chip_cls(Some(p.warm))),
            );
    }
    subtitle_row = subtitle_row
        .push(
            text("·")
                .size(13)
                .font(font)
                .color(theme::rgba(p.ink_3, 0.55)),
        )
        .push(
            button(
                row![
                    text(manage_lbl).size(13).font(if t.glass {
                        ui_medium(t)
                    } else {
                        theme::ui_semibold(t.design)
                    }),
                    icon_canvas(
                        if ws_expanded {
                            UiIcon::ChevronUp
                        } else {
                            UiIcon::ChevronDown
                        },
                        theme::rgb(if t.glass { p.ink_3 } else { p.ink_2 }),
                        12.5,
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([1, 4])
            .style(theme::btn_frameless(t))
            .on_press(Message::ToggleWorkspacesBar),
        );

    if !app.edit_tiles_mode
        && (crate::launch_flags().preview
            || preview_setup_banner_kind(
                false,
                connected,
                s.has_live_sensors(),
                sample,
            )
            .is_none())
    {
        subtitle_row = subtitle_row
            .push(text("·").size(13).font(font).color(theme::rgb(p.ink_3)))
            .push(
                button(
                    text(if crate::launch_flags().preview {
                        "Explore"
                    } else {
                        "Setup guide"
                    })
                    .size(13)
                    .font(ui_medium(t)),
                )
                .padding([1, 4])
                .style(theme::btn_frameless(t))
                .on_press(Message::OpenSetupGuide(crate::SetupGoal::Lighting)),
            );
    }

    let title_stack = column![
        text(truncate_str(
            ws_name,
            if narrow {
                15
            } else if app.window_size.width < 1050.0 {
                18
            } else {
                26
            }
        ))
        .wrapping(iced::widget::text::Wrapping::None)
        .size(if t.glass || t.borderless { 28 } else { 32 })
        .font(if t.borderless {
            theme::ui_semibold(t.design)
        } else {
            theme::ui_bold(t.design)
        })
        .color(theme::rgb(p.ink)),
        subtitle_row.wrap(),
    ]
    .spacing(if t.glass { 4 } else { 2 });

    let left_cluster: Element<'a, Message> = if t.chapters()
        && !app.edit_tiles_mode && crate::launch_flags().preview
        && s.is_simulated() && !app.engine_dead
    {
        let title = text(truncate_str(ws_name, if narrow { 14 } else { 23 }))
            .size(if narrow { 27 } else { 35 })
            .font(theme::display_semibold(t.design)).color(theme::rgb(p.ink));
        let switch = button(row![
            text(manage_lbl).size(12.5).font(ui_medium(t)),
            icon_canvas(if ws_expanded { UiIcon::ChevronUp } else { UiIcon::ChevronDown },
                theme::rgb(p.ink_2), 13.0),
        ].spacing(4).align_y(Alignment::Center))
            .padding([5, 6]).style(theme::btn_frameless(t))
            .on_press(Message::ToggleWorkspacesBar);
        let guide = button(text("Guide").size(12.5).font(ui_medium(t)))
            .padding([5, 6]).style(theme::btn_frameless(t))
            .on_press(Message::OpenSetupGuide(crate::SetupGoal::Lighting));
        row![title, switch, guide].spacing(if narrow { 7 } else { 14 })
            .align_y(Alignment::Center).wrap().into()
    } else if !narrow
        && t.is_firefly()
        && let Some(moth) = &app.moth_art
    {
        row![
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(56.0))
                .height(Length::Fixed(56.0)),
            title_stack,
        ]
        .spacing(14)
        .align_y(Alignment::Center)
        .wrap()
        .into()
    } else {
        title_stack.into()
    };

    let ctl_label = match app.snapshot.sleep_timer_remaining_s {
        Some(rem) => format!("Control center · {:02}:{:02}", rem / 60, rem % 60),
        None => "Control center".to_string(),
    };

    // On glass the icons stay neutral; the live accent belongs to the lighting controls.
    let pill_icon_hi = if t.glass { p.ink_2 } else { p.brass_hi };
    let pill_label_font = if t.glass {
        ui_medium(t)
    } else {
        theme::ui_semibold(t.design)
    };

    let right_pills: Element<'a, Message> = if app.edit_tiles_mode {
        row![
            button(
                row![
                    icon_canvas(UiIcon::Plus, theme::rgb(pill_icon_hi), 13.5),
                    text(if app.add_tile_open {
                        "Add tile ✓"
                    } else {
                        "Add tile"
                    })
                    .size(12.5)
                    .font(pill_label_font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 15])
            .class(theme::masthead_pill_cls(app.add_tile_open))
            .on_press(Message::ToggleAddTileCatalog),
            button(
                row![
                    icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 13.5),
                    text("Reset layout").size(12.5).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 15])
            .class(theme::masthead_pill_cls(false))
            .on_press(Message::ResetActiveWorkspace),
            button(
                row![
                    icon_canvas(UiIcon::Sliders, theme::rgb(p.ink_2), 13.5),
                    text(ctl_label).size(12.5).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 15])
            .class(theme::masthead_pill_cls(app.customize_open))
            .on_press(Message::ToggleCustomizeDrawer),
            button(
                row![
                    icon_canvas(UiIcon::Check, theme::rgb(t.primary_ink), 13.5),
                    text("Done")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 18])
            .style(theme::btn_primary(t))
            .on_press(Message::ToggleEditTilesMode),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .wrap()
        .into()
    } else {
        row![
            button(
                row![
                    icon_canvas(
                        UiIcon::Sliders,
                        theme::rgb(if app.customize_open { p.brass_hi } else { p.ink_2 }),
                        14.0,
                    ),
                    text(ctl_label).size(12.5).font(pill_label_font),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding(if narrow { [7, 9] } else { [8, 16] })
            .class(theme::masthead_pill_cls(app.customize_open))
            .on_press(Message::ToggleCustomizeDrawer),
            button(
                row![
                    icon_canvas(UiIcon::Customize, theme::rgb(pill_icon_hi), 14.0),
                    text("Customize").size(12.5).font(pill_label_font),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding(if narrow { [7, 9] } else { [8, 16] })
            .class(theme::masthead_pill_cls(false))
            .on_press(Message::ToggleEditTilesMode),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .wrap()
        .into()
    };

    let content: Element<'a, Message> = if stacked {
        column![left_cluster, right_pills].spacing(10).into()
    } else {
        let middle: Element<'a, Message> = if t.glass && app.snapshot.effective_scene.on {
            iced::widget::canvas(crate::canvas_widgets::SceneRibbon {
                accent: p.brass,
                ambient: app.snapshot.average_rgb,
            })
            .width(Length::Fill)
            .height(Length::Fixed(57.0))
            .into()
        } else {
            Space::new().width(Length::Fill).into()
        };
        row![left_cluster, middle, right_pills]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    };
    container(content)
    .padding(if t.glass {
        Padding {
            top: 2.0,
            right: 2.0,
            bottom: 4.0,
            left: 4.0,
        }
    } else {
        Padding::from([2, 2])
    })
    .width(Length::Fill)
    .into()
}

/// Controls, built-in instruments and individually pinnable hardware readings.
fn view_add_tile_catalog<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let lhm_count = app.snapshot.sensors.readings.len();
    let sensor_tab = if app.snapshot.sensors.is_cached_fallback {
        format!("Cached readings ({lhm_count})")
    } else if app.snapshot.sensors.native.is_some() {
        format!("Linux readings ({lhm_count})")
    } else {
        format!("Hardware readings ({lhm_count})")
    };

    let tab_rail = container(
        row![
            button(text(format!("Controls ({})", OverviewTileKind::BUILTIN_CONTROLS.len())).size(11.5).font(font))
                .padding([5, 11])
                .style(theme::segmented_item_btn(
                    t,
                    app.add_tile_tab == AddTileTab::Controls
                ))
                .on_press(Message::SetAddTileTab(AddTileTab::Controls)),
            button(text(format!("Sensors ({})", OverviewTileKind::BUILTIN_SENSORS.len())).size(11.5).font(font))
                .padding([5, 11])
                .style(theme::segmented_item_btn(
                    t,
                    app.add_tile_tab == AddTileTab::Sensors
                ))
                .on_press(Message::SetAddTileTab(AddTileTab::Sensors)),
            button(
                text(sensor_tab)
                    .size(11.5)
                    .font(font),
            )
            .padding([5, 11])
            .style(theme::segmented_item_btn(
                t,
                app.add_tile_tab == AddTileTab::LiveLhm
            ))
            .on_press(Message::SetAddTileTab(AddTileTab::LiveLhm)),
        ]
        .spacing(2),
    )
    .padding(2)
    .style(theme::segmented_rail_style(t));

    let header = row![
        column![
            text("Add tile to workspace")
                .size(16)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            text("Pin controls, built-in instruments or individual hardware readings to Overview.")
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(2),
        Space::new().width(Length::Fill),
        tab_rail,
        Space::new().width(8),
        button(
            text("Done")
                .size(11.5)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([5, 13])
        .style(theme::btn_primary(t))
        .on_press(Message::ToggleAddTileCatalog),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let body: Element<'a, Message> = match app.add_tile_tab {
        AddTileTab::Controls => {
            let items = OverviewTileKind::builtin_controls_slice();
            let mut grid = column![].spacing(8);
            for chunk in items.chunks(3) {
                let mut r = row![].spacing(8);
                for kind in chunk {
                    let span_lbl = format!("{}×{}", kind.default_span(), kind.default_rows());
                    r = r.push(
                        container(
                            column![
                                row![
                                    text(kind.label())
                                        .size(13)
                                        .font(theme::ui_semibold(t.design))
                                        .color(theme::rgb(p.ink)),
                                    Space::new().width(Length::Fill),
                                    container(
                                        text(span_lbl)
                                            .size(10)
                                            .font(mono)
                                            .color(theme::rgb(if t.glass {
                                                p.ink_3
                                            } else {
                                                p.brass_hi
                                            })),
                                    )
                                    .padding([2, 6])
                                    .style(glass_or(
                                        t,
                                        glass_plate(theme::glass_fill(0.06), 0.0, 6.0),
                                        theme::chip_style(t, Some(p.brass)),
                                    )),
                                ]
                                .align_y(Alignment::Center),
                                text(kind.description())
                                    .size(11)
                                    .font(font)
                                    .color(theme::rgb(p.ink_3)),
                                row![
                                    Space::new().width(Length::Fill),
                                    button(
                                        text("+ Add tile")
                                            .size(11)
                                            .font(theme::ui_semibold(t.design)),
                                    )
                                    .padding([4, 11])
                                    .style(catalog_add_btn(t))
                                    .on_press(Message::AddOverviewTile(kind.clone())),
                                ],
                            ]
                            .spacing(6),
                        )
                        .padding(11)
                        .width(Length::Fill)
                        .style(theme::card_style(t)),
                    );
                }
                for _ in chunk.len()..3 {
                    r = r.push(Space::new().width(Length::Fill));
                }
                grid = grid.push(r);
            }
            grid.into()
        }
        AddTileTab::Sensors => {
            let items = OverviewTileKind::builtin_sensors_slice();
            let mut grid = column![].spacing(8);
            for chunk in items.chunks(4) {
                let mut r = row![].spacing(8);
                for kind in chunk {
                    let live_preview = sensor_quick_preview(app, kind);
                    r = r.push(
                        container(
                            column![
                                row![
                                    text(kind.label())
                                        .size(12.5)
                                        .font(theme::ui_semibold(t.design))
                                        .color(theme::rgb(p.ink)),
                                    Space::new().width(Length::Fill),
                                    text(live_preview)
                                        .size(11.5)
                                        .font(mono)
                                        .color(theme::rgb(if t.glass {
                                            p.ink_2
                                        } else {
                                            t.data_primary
                                        })),
                                ]
                                .align_y(Alignment::Center),
                                text(kind.description())
                                    .size(10.5)
                                    .font(font)
                                    .color(theme::rgb(p.ink_3)),
                                row![
                                    Space::new().width(Length::Fill),
                                    button(
                                        text("+ Pin")
                                            .size(10.5)
                                            .font(theme::ui_semibold(t.design)),
                                    )
                                    .padding([4, 10])
                                    .class(theme::btn_secondary_cls(false))
                                    .on_press(Message::AddOverviewTile(kind.clone())),
                                ],
                            ]
                            .spacing(5),
                        )
                        .padding(10)
                        .width(Length::Fill)
                        .style(theme::card_style(t)),
                    );
                }
                for _ in chunk.len()..4 {
                    r = r.push(Space::new().width(Length::Fill));
                }
                grid = grid.push(r);
            }
            grid.into()
        }
        AddTileTab::LiveLhm => {
            let q = app.sensor_search_query.trim();
            let page = crate::sensor_browser::Page::new(
                &app.snapshot.sensors.readings,
                q,
                app.sensor_page,
            );
            let shown = &page.rows;
            let total_matches = page.total;

            let search_bar = row![
                views_palette::watch_text_input(
                    text_input(
                        "Search by name, device or unit…",
                        &app.sensor_search_query
                    )
                    .style(theme::text_input_style(t))
                    .on_input(Message::SensorSearchChanged)
                    .width(Length::Fill),
                ),
                container(
                    text(format!("{total_matches} found"))
                        .size(11)
                        .font(mono)
                        .color(theme::rgb(if t.glass { p.ink_3 } else { t.data_primary })),
                )
                .padding([5, 10])
                .style(glass_or(
                    t,
                    glass_plate(iced::Color::TRANSPARENT, 0.0, 8.0),
                    theme::chip_style(t, Some(t.data_primary)),
                )),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let mut list = column![].spacing(6);
            if shown.is_empty() {
                let mut empty = column![
                    text(if lhm_count == 0 {
                        if crate::launch_flags().preview {
                            "Hardware sensors are off in preview. Use the built-in sensor tiles to explore your dashboard."
                        } else if app.snapshot.sensors.native.is_some() {
                            "Linux has no hardware readings to pin. Use the built-in tiles for processor and memory usage."
                        } else {
                            "Check your sensor connection to pin hardware readings."
                        }
                    } else {
                        "No readings match your search."
                    })
                    .size(13)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                ]
                .spacing(10);
                let (label, msg) = if lhm_count == 0 && crate::launch_flags().preview {
                    (
                        "View sample readings",
                        Message::SelectTab(crate::Tab::Devices),
                    )
                } else if lhm_count == 0 {
                    (
                        "Set up sensors",
                        Message::OpenSetupGuide(crate::SetupGoal::Sensors),
                    )
                } else {
                    ("Clear search", Message::SensorSearchChanged(String::new()))
                };
                empty = empty.push(
                    button(text(label).size(12.5).font(theme::ui_semibold(t.design)))
                        .padding([7, 12])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(msg),
                );
                list = list.push(container(empty).padding([16, 12]));
            } else {
                let temp_unit = app.snapshot.config.settings.temp_unit;
                for chunk in shown.chunks(2) {
                    let mut r = row![].spacing(8);
                    for &reading in chunk {
                        let val_str = format_custom_reading(reading.value, &reading.unit, temp_unit);
                        let pinned = crate::sensor_browser::has_sensor(
                            app.snapshot.config.active_workspace(),
                            &reading.id,
                        );
                        r = r.push(
                            container(
                                row![
                                    column![
                                        text(truncate_str(&reading.name, 28))
                                            .size(12)
                                            .font(theme::ui_semibold(t.design))
                                            .color(theme::rgb(p.ink)),
                                        text(
                                            truncate_str(
                                                &format!("{} · {}", reading.hardware, reading.sensor_type),
                                                38
                                            )
                                            .into_owned()
                                        )
                                        .size(10.5)
                                        .font(font)
                                        .color(theme::rgb(p.ink_3)),
                                    ]
                                    .spacing(2)
                                    .width(Length::Fill),
                                    text(val_str)
                                        .size(12)
                                        .font(mono)
                                        .color(theme::rgb(if t.glass {
                                            p.ink_2
                                        } else {
                                            p.brass_hi
                                        })),
                                    button(
                                        text(if pinned { "Pinned" } else { "+ Pin" })
                                            .size(10.5)
                                            .font(theme::ui_semibold(t.design)),
                                    )
                                    .padding([4, 9])
                                    .style(catalog_add_btn(t))
                                    .on_press_maybe(
                                        (!pinned)
                                            .then(|| Message::PinLhmSensor(reading.id.clone()))
                                    ),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            )
                            .padding([7, 10])
                            .width(Length::Fill)
                            .style(theme::card_style(t)),
                        );
                    }
                    if chunk.len() == 1 {
                        r = r.push(Space::new().width(Length::Fill));
                    }
                    list = list.push(r);
                }
            }

            column![search_bar]
                .extend(page.controls(t))
                .push(
                theme::styled_scrollable(
                    container(list)
                        .padding(Padding {
                            top: 0.0,
                            right: 12.0,
                            bottom: 0.0,
                            left: 0.0,
                        })
                        .width(Length::Fill),
                    t,
                )
                .id(iced::widget::Id::new(crate::sensor_browser::LIST_ID))
                .height(Length::Fixed(210.0)),
            )
            .spacing(8)
            .into()
        }
    };

    container(column![header, body].spacing(10))
        .padding(t.pad(14))
        .width(Length::Fill)
        .style(theme::drawer_panel_style(t))
        .into()
}

/// Height of one row in the default four-row dashboard, after reserving the
/// masthead, gutters and outer margin. Shorter windows keep a readable minimum.
pub fn compute_bento_row_height(window_h: f32) -> f32 {
    ((window_h - 158.0) / 4.0).clamp(150.0, 290.0)
}

/// Compact floating top-right pill cluster shown inside each tile during `✦ Customize` mode.
fn tile_customize_overlay<'a>(
    tile: &OverviewTile,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let mono = theme::mono_font();
    let id = tile.id.clone();
    let rows_val = tile.rows.max(1);

    let mut pills = row![
        button(
            text(format!("{}×{}", tile.span, rows_val))
                .size(10)
                .font(mono),
        )
        .padding([2, 7])
        .class(theme::masthead_pill_cls(false))
        .on_press(Message::CycleOverviewTileSpan(id.clone())),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    if tile.kind.is_sensor() {
        pills = pills.push(
            button(text(tile.style.label()).size(10).font(font))
                .padding([2, 7])
                .class(theme::masthead_pill_cls(tile.style != TileStyle::Auto))
                .on_press(Message::CycleOverviewTileStyle(id.clone())),
        );
    }

    pills = pills.push(
        button(icon_canvas(UiIcon::Close, theme::danger_ink(t), 10.5))
            .padding([4, 6])
            .style(theme::btn_danger(t))
            .on_press(Message::RemoveOverviewTile(id)),
    );

    container(row![Space::new().width(Length::Fill), pills])
        .width(Length::Fill)
        .into()
}

fn tile_padding(app: &AirglowApp, t: DesignTokens) -> Padding {
    // Trade padding for plot area on short displays.
    if t.glass && app.window_size.height <= 820.0 {
        Padding::from([t.pad(10), t.pad(14)])
    } else if t.glass && compute_bento_row_height(app.window_size.height) >= 200.0 {
        Padding::from(t.pad(16))
    } else {
        Padding::from([t.pad(14), t.pad(16)])
    }
}

fn wrap_tile<'a>(
    app: &AirglowApp,
    tile: &OverviewTile,
    inner: Element<'a, Message>,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let content: Element<'a, Message> = if app.edit_tiles_mode {
        stack![inner, tile_customize_overlay(tile, t, font)]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        inner
    };

    let card = container(content)
        .padding(tile_padding(app, t))
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true);

    let styled_card: Element<'a, Message> = if app.edit_tiles_mode {
        card.style(theme::editing_tile_style(t)).into()
    } else {
        card.class(theme::rich_instrument_card_cls(None, false))
            .into()
    };

    if t.glass {
        return styled_card;
    }

    theme::shadow_wrap(
        styled_card,
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, app.edit_tiles_mode),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn bento_hero_number<'a>(
    num: impl iced::widget::text::IntoFragment<'a>,
    unit: Cow<'a, str>,
    num_size: f32,
    unit_size: f32,
    num_col: u32,
    unit_col: u32,
    t: DesignTokens,
) -> Element<'a, Message> {
    // Big readings in Geist Light (Consolas on the retro designs); the unit stays Regular.
    let num_font = theme::numeral_light(t.design);
    let unit_font = theme::ui_font(t.design);
    let mut r = row![
        text(num)
            .size(num_size)
            .font(num_font)
            .color(theme::rgb(num_col)),
    ]
    .spacing(if t.glass { 4 } else { 5 })
    .align_y(Alignment::End);

    if !unit.is_empty() {
        let bottom_lift = ((num_size - unit_size) * 0.22).round().max(2.0);
        r = r.push(
            container(
                text(unit)
                    .size(unit_size)
                    .font(unit_font)
                    .color(theme::rgb(unit_col)),
            )
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: bottom_lift,
                left: 0.0,
            }),
        );
    }
    r.into()
}

/// Renders one Overview tile. `rank` is its place in reading order; its entrance, chart
/// draw-in and count-ups follow that order.
fn view_overview_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    tile_h: f32,
    rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    // Slot 0 belongs to the masthead; tiles follow it.
    let i = rank + 1;
    match &tile.kind {
        OverviewTileKind::Lighting => render_lighting_tile(app, tile, span, tile_h, i, t, font),
        OverviewTileKind::Profiles => render_profiles_tile(app, tile, span, tile_h, i, t, font),
        OverviewTileKind::Temperatures | OverviewTileKind::FanCurve => {
            let pad = tile_padding(app, t);
            let width = overview_unit_width(app, t) * f32::from(span)
                + overview_gap(app, t) * f32::from(span - 1)
                - pad.left - pad.right;
            let height = tile_h - pad.top - pad.bottom;
            let inner = if tile.kind == OverviewTileKind::Temperatures {
                crate::chapters::readings(app, t, width, height)
            } else {
                crate::chapters::fan_curve(app, t, width, height)
            };
            wrap_tile(app, tile, inner, t, font)
        }
        OverviewTileKind::Fans => render_fans_tile(app, tile, span, tile_h, i, t, font),
        OverviewTileKind::Hardware => render_hardware_tile(app, tile, span, tile_h, i, t, font),
        OverviewTileKind::DeskDisplay => {
            render_desk_display_tile(app, tile, span, tile_h, i, t, font)
        }
        OverviewTileKind::Lookbook => render_lookbook_tile(app, tile, span, tile_h, i, t, font),
        OverviewTileKind::PowerDraw => {
            render_power_draw_tile(app, tile, span, tile_h, i, t, font)
        }
        _ => render_sensor_tile(app, tile, span, tile_h, i, t, font),
    }
}

pub(crate) fn overview_stage(app: &AirglowApp, t: DesignTokens) -> Element<'_, Message> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let eff = &app.snapshot.effective_scene;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;
    let stage = iced::widget::canvas(
        CaseStageCanvas {
            pc_layout: app.snapshot.config.pc_layout,
            frames: if appr.overview_stage_animated {
                app.stage_frames()
            } else {
                &app.snapshot.frames
            },
            zone_overrides: &eff.zone_overrides,
            palette: p,
            accent_override: t.accent_override,
            rig_style: appr.rig_style,
            airflow_lines: appr.airflow_lines,
            spinning_fans: appr.spinning_fans && app.stage_motion(),
            ambient_bloom: appr.ambient_bloom,
            lights_on: eff.on,
            show_labels: false,
            arrange_mode: false,
            selected_zone: None,
            active_effect: eff.effect,
            temp_unit: unit,
            anim_t: if appr.overview_stage_animated && app.stage_motion() {
                app.anim_t
            } else {
                0.0
            },
            fan_duty: app.snapshot.fan_duty,
            cpu_temp: s.cpu_temp,
            gpu_temp: s.gpu_temp,
            ambient_rgb: app.snapshot.average_rgb,
            eyebrow: None,
            animate_lighting: appr.overview_stage_animated,
        }
        .with_flare(crate::canvas_stage::StageFlare {
            level: if eff.on {
                app.motion.flare_level()
            } else {
                0.0
            },
            color: eff.params.color,
            secondary: eff.params.secondary,
            sweep: app.motion.level == crate::motion::MotionLevel::Full,
        }),
    )
    .width(Length::Fill)
    .height(Length::Fill);
    let stage_el = Element::from(stage).map(Message::Stage);

    container(stage_el)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(theme::bento_stage_well_style(t))
        .into()
}

fn render_lighting_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    _tile_h: f32,
    _rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let eff = &app.snapshot.effective_scene;
    let appr = &app.snapshot.config.appearance;

    let compact = span == 1 || (span == 2 && overview_unit_width(app, t) < 251.0);
    let mut header = row![
        tile_title(
            if compact {
                "Lighting"
            } else {
                "Lighting canvas"
            },
            15.0,
            t
        ),
        Space::new().width(if span == 1 {
            Length::Shrink
        } else {
            Length::Fill
        }),
    ]
    .spacing(if t.glass { 4 } else { 8 })
    .align_y(Alignment::Center);

    // Header actions: quiet text buttons on glass so the stage and the power toggle lead.
    let action_size = if t.glass { 12.0 } else { 11.5 };
    let action_pad = if span == 1 {
        [3, 4]
    } else if t.glass {
        [3, 10]
    } else {
        [4, 10]
    };

    if !app.edit_tiles_mode {
        header = header
            .push(
                button(
                    row![
                        icon_canvas(
                            UiIcon::Sparkle,
                            theme::rgb(if appr.overview_stage_animated {
                                if t.glass {
                                    p.ink
                                } else if p.is_light {
                                    p.brass
                                } else {
                                    p.brass_hi
                                }
                            } else {
                                p.ink_3
                            }),
                            12.0,
                        ),
                        text(if appr.overview_stage_animated {
                            "Animated"
                        } else {
                            "Still"
                        })
                        .size(action_size)
                        .font(if appr.overview_stage_animated && !t.glass {
                            theme::ui_semibold(t.design)
                        } else {
                            font
                        }),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding(action_pad)
                .class(tile_action_cls(appr.overview_stage_animated))
                .on_press(Message::ToggleOverviewStageAnimation),
            )
            .push(
                button(
                    row![
                        icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0),
                        text("Theater").size(action_size).font(font),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding(action_pad)
                .class(tile_action_cls(false))
                .on_press(Message::ToggleTheaterRig),
            )
            .push(
                button(
                    row![
                        icon_canvas(
                            UiIcon::Lighting,
                            theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                            12.0
                        ),
                        text(if compact { "Edit" } else { "Open lighting" })
                            .size(action_size)
                            .font(if t.glass {
                                ui_medium(t)
                            } else {
                                theme::ui_semibold(t.design)
                            }),
                        icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 11.0),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding(action_pad)
                .class(tile_action_cls(false))
                .on_press(Message::SelectTab(crate::Tab::Lighting)),
            );
    }

    let active_effect_title: &str = if eff.effect == EffectId::Studio {
        eff.studio_stack.name.as_str()
    } else {
        eff.effect.label()
    };

    let stage_well = overview_stage(app, t);

    let profile_subtitle: Cow<'_, str> = if let Some(rule_id) = &app.snapshot.automation_status.light_winner {
        Cow::Owned(format!("Automation · {rule_id}"))
    } else if let Some(pid) = &app.snapshot.config.active_preset
        && let Some(pr) = app.snapshot.config.presets.iter().find(|pr| &pr.id == pid)
    {
        Cow::Owned(format!("{} profile", pr.name))
    } else {
        Cow::Borrowed("Custom lighting")
    };

    let slider_w = if span >= 3 {
        190.0
    } else if span >= 2 {
        148.0
    } else {
        102.0
    };
    let brightness = app.snapshot.config.scene.brightness;

    let brightness_stack = column![
        row![
            text("Brightness")
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(font)
                .color(theme::rgb(if t.glass { p.ink_3 } else { p.ink_2 })),
            Space::new().width(Length::Fill),
            text(pct_cow(brightness))
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(if t.glass {
                    theme::mono_font()
                } else {
                    theme::ui_semibold(t.design)
                })
                .color(theme::rgb(if t.glass { p.ink_2 } else { p.ink })),
        ]
        .align_y(Alignment::Center),
        slider(0.0..=100.0, brightness as f32, |v| {
            Message::SetBrightness(v.round() as u8)
        })
        .style(theme::slider_style(t))
        .width(Length::Fixed(slider_w)),
    ]
    .spacing(if t.glass { 6 } else { 3 })
    .width(Length::Fixed(slider_w));

    let bottom_bar = row![
        column![
            text(truncate_str(
                active_effect_title,
                if span == 1 { 10 } else { 24 }
            ))
            .size(if t.glass { 16.0 } else { 14.0 })
            .font(if t.glass {
                ui_medium(t)
            } else {
                theme::ui_semibold(t.design)
            })
            .color(theme::rgb(p.ink)),
            text(match profile_subtitle {
                Cow::Borrowed(s) => truncate_str(s, 30),
                Cow::Owned(s) => Cow::Owned(truncate_owned(s, 30)),
            })
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(if t.glass { 2 } else { 1 })
        .width(Length::Fill),
        brightness_stack,
        pill_toggle(t, eff.on, Message::TogglePower),
    ]
    .spacing(if span == 1 {
        8
    } else if t.glass {
        16
    } else {
        12
    })
    .align_y(Alignment::Center);

    let header: Element<'a, Message> = if span == 1 {
        header.wrap().into()
    } else {
        header.into()
    };
    let inner = column![header, stage_well, bottom_bar]
        .spacing(if span == 1 {
            6
        } else if t.glass {
            12
        } else {
            10
        })
        .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

fn profile_preview_colors(preset: &airglow_core::config::Preset) -> ([u8; 3], [u8; 3]) {
    if preset.effect == EffectId::Studio
        && let Some(stack) = &preset.studio_stack
        && let Some(first) = stack.layers.first()
    {
        let c1 = first.color;
        let c2 = stack
            .layers
            .get(1)
            .map(|l| l.color)
            .unwrap_or(first.secondary);
        return (c1, c2);
    }

    let primary = scene_dot_color(preset.effect, &preset.params);
    let list = &preset.params.colors;
    let secondary = match preset.effect {
        EffectId::Rainbow | EffectId::Cycle => [64, 210, 255],
        EffectId::Temperature => preset.params.hot_color,
        EffectId::Heatmap => [255, 118, 86],
        EffectId::Aurora | EffectId::MeteorShower if list.len() >= 2 => list[1],
        EffectId::FireflySwarm if list.len() >= 3 => list[1],
        EffectId::Aurora => [196, 132, 255],
        EffectId::FireflySwarm => [244, 143, 177],
        eff if eff.is_journey() => eff
            .signature_colors()
            .map(|(_, c2)| c2)
            .unwrap_or(preset.params.secondary),
        EffectId::MeteorShower => preset.params.hot_color,
        EffectId::Spectrum | EffectId::Pulse => [165, 222, 206],
        EffectId::Studio => [244, 143, 177],
        _ => {
            if preset.params.colors.len() >= 2 {
                preset.params.colors[1]
            } else if preset.params.secondary != [0, 0, 0]
                && preset.params.secondary != preset.params.color
            {
                preset.params.secondary
            } else {
                [
                    primary[0].saturating_sub(28),
                    primary[1].saturating_add(32),
                    primary[2].saturating_add(58),
                ]
            }
        }
    };
    (primary, secondary)
}

fn render_profiles_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    _tile_h: f32,
    _rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let max_cards: usize = match span {
        0..=1 => 2,
        2 if t.chapters() && app.window_size.width >= 1320.0 => 6,
        2 => 5,
        _ => 6,
    };
    let presets = &app.snapshot.config.presets;
    let active_id = app.snapshot.config.active_preset.as_deref();
    // If the current profile falls beyond the quick picks, keep it in the last slot.
    let pinned = presets
        .iter()
        .skip(max_cards)
        .find(|p| Some(p.id.as_str()) == active_id);
    let quick_picks = presets
        .iter()
        .take(max_cards - usize::from(pinned.is_some()))
        .chain(pinned);
    let tight = span <= 2 && app.window_size.width < 1380.0;

    let mut header = row![
        tile_title("Profiles", 14.5, t),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);

    if !app.edit_tiles_mode {
        header = header.push(
            button(
                row![
                    icon_canvas(
                        UiIcon::Sliders,
                        theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                        12.0
                    ),
                    text("Edit profiles")
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(if t.glass {
                            ui_medium(t)
                        } else {
                            theme::ui_semibold(t.design)
                        }),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [3, 10] } else { [4, 10] })
            .class(tile_action_cls(false))
            .on_press(Message::SelectTab(crate::Tab::Lighting)),
        );
    }

    let mut card_els: Vec<Element<'a, Message>> =
        Vec::with_capacity(app.snapshot.config.presets.len().min(max_cards));
    for preset in quick_picks {
        let active = app.snapshot.config.active_preset.as_deref() == Some(&preset.id);
        let (c1, c2) = profile_preview_colors(preset);

        let thumb = EffectThumbCanvas {
            effect: preset.effect,
            color: c1,
            secondary: c2,
            palette: p,
            accent_override: t.accent_override,
            anim_t: app.anim_t,
            selected: active,
            animated: false,
        };

        let swatch = iced::widget::canvas(thumb)
            .width(Length::Fill)
            .height(Length::Fill);

        let label = match preset.effect {
            EffectId::Rainbow if tight => "Rainbow",
            EffectId::Temperature if tight => "Thermal",
            _ => preset.effect.label(),
        };
        let effect_sub = truncate_str(label, if tight { 9 } else { 13 });

        let name_col = if t.glass {
            p.ink
        } else if active {
            p.brass_hi
        } else {
            p.ink
        };
        let card_inner = column![
            swatch,
            column![
                text(truncate_str(&preset.name, if tight { 9 } else { 13 }))
                    .wrapping(iced::widget::text::Wrapping::None)
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        ui_medium(t)
                    } else {
                        theme::ui_semibold(t.design)
                    })
                    .color(theme::rgb(name_col)),
                text(effect_sub)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .size(if t.glass { 11.5 } else { 11.0 })
                    .font(font)
                    .color(theme::rgb(if t.glass && active { p.ink_2 } else { p.ink_3 })),
            ]
            .spacing(if t.glass { 2 } else { 1 })
            .padding(if t.glass {
                Padding {
                    top: 0.0,
                    right: 2.0,
                    bottom: 0.0,
                    left: 2.0,
                }
            } else {
                Padding::ZERO
            }),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .width(Length::Fill)
        .height(Length::Fill);

        card_els.push(
            button(card_inner)
                .padding(if tight { [6, 5] } else { [8, 8] })
                .width(Length::Fill)
                .height(Length::Fill)
                .class(glass_card_cls(active))
                .on_press(Message::ApplyPreset(preset.id.clone()))
                .into(),
        );
    }
    let cards_row = Row::with_children(card_els)
        .spacing(if tight {
            6
        } else if t.glass {
            10
        } else {
            8
        })
        .height(Length::Fill);

    let inner = column![header, cards_row]
        .spacing(if t.glass { 12 } else { 10 })
        .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

fn render_power_draw_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    tile_h: f32,
    rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    if tile.style != TileStyle::Auto && tile.style != TileStyle::Graph {
        return render_sensor_tile(app, tile, span, tile_h, rank, t, font);
    }

    let p = t.p;
    let s = &app.snapshot.sensors;
    let source = reading_source(s, &tile.kind);
    let cpu = shown_opt(app, "cpu_power", s.cpu_power_w.filter(|v| v.is_finite()));
    let gpu = shown_opt(app, "gpu_power", s.gpu_power_w.filter(|v| v.is_finite()));
    let title = match (cpu.is_some(), gpu.is_some()) {
        (true, false) => "CPU power",
        (false, true) => "GPU power",
        _ => "CPU + GPU power",
    };
    let mut header = row![tile_title(title, 14.0, t)].align_y(Alignment::Center);
    if span >= 2 && !app.edit_tiles_mode {
        let mut spans = row![].spacing(3);
        for period in crate::PulseSpan::ALL {
            spans = spans.push(
                button(text(period.label()).size(11.5).font(font))
                    .padding([3, 9])
                    .class(theme::segmented_pill_cls(app.pulse_span == period))
                    .on_press(Message::SetPulseSpan(period)),
            );
        }
        header = header.push(Space::new().width(Length::Fill)).push(
            iced::widget::tooltip(
                spans,
                text("History window for all Overview charts")
                    .size(12)
                    .font(font),
                iced::widget::tooltip::Position::Top,
            )
            .style(theme::panel_style(t)),
        );
    }

    // On Linux the CPU and GPU can share a power rail. The graph can present
    // each measured value without fabricating a combined total or energy cost.
    if (source == ReadingSource::Missing && !s.has_native_sensors())
        || (cpu.is_none() && gpu.is_none())
    {
        let (detail, action, msg) = if s.has_live_sensors() || s.native.is_some() {
            (
                "No power sensors reported. Check your available readings.",
                "View sensors",
                Message::SelectTab(crate::Tab::Devices),
            )
        } else {
            (
                "Check your sensor connection to see\npower, temperatures and GPU load.",
                "Set up sensors",
                Message::JumpSettingsSection(crate::SettingsSection::SensorsDevices),
            )
        };
        let note = text(if span == 1 {
            "No power readings"
        } else {
            detail
        })
        .font(font)
        .size(13)
        .line_height(1.4)
        .color(theme::rgb(p.ink_2))
        .width(Length::Fill);
        let setup = button(
            row![
                text(action).size(12).font(theme::ui_semibold(t.design)),
                icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 12.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 11])
        .class(theme::btn_secondary_cls(false))
        .on_press(msg);
        let body: Element<'a, Message> = if app.edit_tiles_mode {
            note.into()
        } else if span == 1 {
            column![note, setup].spacing(8).into()
        } else {
            row![note, setup]
                .spacing(14)
                .align_y(Alignment::Center)
                .into()
        };
        let inner = column![header, container(body).center_y(Length::Fill)];
        return wrap_tile(app, tile, inner.into(), t, font);
    }

    let (cpu_col, gpu_col) = crate::canvas_widgets::power_graph_colors(p, t.accent_override);
    let reading = |key: Element<'a, Message>, label: &'static str, watts: f32| {
        row![
            key,
            text(label).size(12.5).font(font).color(theme::rgb(p.ink_3)),
            bento_hero_number(
                int_cow_f32(watts),
                Cow::Borrowed("W"),
                if tile_h < 155.0 || span == 1 {
                    22.0
                } else {
                    28.0
                },
                13.0,
                p.ink,
                p.ink_3,
                t,
            ),
        ]
        .spacing(if span == 1 { 4 } else { 8 })
        .align_y(Alignment::Center)
    };
    let mut legend = row![]
        .spacing(if span == 1 { 9 } else { 26 })
        .align_y(Alignment::Center);
    if let Some(watts) = cpu {
        legend = legend.push(reading(dash_swatch(cpu_col), "CPU", watts));
    }
    if let Some(watts) = gpu {
        legend = legend.push(reading(dashed_swatch(gpu_col), "GPU", watts));
    }
    if source == ReadingSource::Demo {
        legend = legend.push(glass_meta("Demo", t));
    }
    let chart: Element<'a, Message> = if source == ReadingSource::Cached {
        container(glass_meta("Last readings · Reconnecting…", t))
            .center_y(Length::Fill)
            .into()
    } else {
        // A missing component may still have old samples. Do not mix those
        // with a new reading from the other component.
        iced::widget::canvas(
            PowerGraphCanvas {
                cpu_w: if cpu.is_some() {
                    app.pulse_span.recent(&app.snapshot.cpu_power_history)
                } else {
                    &[]
                },
                gpu_w: if gpu.is_some() {
                    app.pulse_span.recent(&app.snapshot.gpu_power_history)
                } else {
                    &[]
                },
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: false,
            }
            .moving(chart_motion(app, rank)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    let inner = column![
        column![header, legend.wrap()].spacing(if t.glass { 2 } else { 4 }),
        chart,
    ]
    .spacing(6)
    .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CaseFanSummary {
    count: usize,
    rpm: Option<u16>,
}

impl CaseFanSummary {
    pub(super) fn spinning(self) -> bool {
        self.rpm.is_some_and(|rpm| rpm > 0)
    }

    fn label(self) -> Cow<'static, str> {
        match (self.count, self.rpm) {
            (0, _) => Cow::Borrowed("No fans detected"),
            (1, None) => Cow::Borrowed("1 channel"),
            (n, None) => Cow::Owned(format!("{n} channels")),
            (1, Some(rpm)) => Cow::Owned(format!("{rpm} rpm · 1 fan")),
            (n, Some(rpm)) => Cow::Owned(format!("{rpm} rpm · {n} fans")),
        }
    }
}

/// Prefer the engine's display readings (including USB and demo fans). Its LHM
/// fallback also contains pump tachometers, which can skew the case-fan average.
pub(super) fn case_fan_summary(
    displayed: &[(String, u16)],
    channels: &[airglow_core::engine::LhmChannelStatus],
) -> CaseFanSummary {
    let mut total = 0u64;
    let mut count = 0;
    for (name, rpm) in displayed {
        if channels
            .iter()
            .any(|c| c.is_pump && c.rpm == Some(*rpm) && c.name == *name)
        {
            continue;
        }
        total += u64::from(*rpm);
        count += 1;
    }
    if count == 0 {
        // The LHM display list omits stopped fans. Keep a measured zero
        // distinct from a header without a tachometer or a pump-only system.
        let mut headers = 0;
        for channel in channels.iter().filter(|c| !c.is_pump) {
            headers += 1;
            if let Some(rpm) = channel.rpm {
                total += u64::from(rpm);
                count += 1;
            }
        }
        if count == 0 {
            return CaseFanSummary {
                count: headers,
                rpm: None,
            };
        }
    }
    CaseFanSummary {
        count,
        rpm: Some((total / count as u64) as u16),
    }
}

fn render_fans_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    tile_h: f32,
    rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    if app.snapshot.fan_rpm_source == airglow_core::engine::FanRpmSource::Native
        && native_read_only_fans(app)
    {
        let mut lines = column![
            row![
                tile_title("Fan speeds", 14.5, t),
                Space::new().width(Length::Fill),
                glass_meta("Read-only", t),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(7);
        let limit = if tile_h >= 200.0 { 4 } else { 2 };
        for (name, rpm) in app.snapshot.fan_rpms.iter().take(limit) {
            lines = lines.push(
                row![
                    text(truncate_str(name, if span == 1 { 15 } else { 38 }))
                        .size(12)
                        .font(font)
                        .width(Length::Fill)
                        .color(theme::rgb(p.ink_2)),
                    text(format!("{rpm} RPM")).size(12).font(mono).color(theme::rgb(p.ink)),
                ].spacing(6).align_y(Alignment::Center),
            );
        }
        if !app.edit_tiles_mode {
            lines = lines.push(Space::new().height(Length::Fill)).push(
                button(text("View all speeds").size(12).font(font))
                    .padding([5, 9])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::SelectTab(crate::Tab::Fans)),
            );
        }
        return wrap_tile(app, tile, lines.into(), t, font);
    }
    let full_perf_label = span >= 2 || overview_unit_width(app, t) >= 268.0;
    let choices = curve_choices(app);
    let mut curve_btns: Vec<Element<'a, Message>> = Vec::with_capacity(choices.len());
    for &(name, short, full) in choices {
        let active = app.snapshot.effective_curve == name;
        let label = if full_perf_label { full } else { short };
        curve_btns.push(
            button(
                text(label)
                    .size(11)
                    .font(font)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .padding([4, 4])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(active))
            .on_press(Message::SelectFanCurveStatic(name))
            .into(),
        );
    }
    let curve_seg = Row::with_children(curve_btns).spacing(2);

    let fans = case_fan_summary(&app.snapshot.fan_rpms, &app.snapshot.lhm_channels);
    let has_fans = fans.count > 0;
    let sensors = &app.snapshot.sensors;
    let rpm_badge = if has_fans && sensors.is_cached_fallback {
        Cow::Borrowed("Last readings")
    } else if has_fans && app.snapshot.fan_rpm_source == airglow_core::engine::FanRpmSource::Demo {
        Cow::Borrowed("Demo mode")
    } else {
        fans.label()
    };

    let mut head = row![
        tile_title(if has_fans { "Case fans" } else { "Fan curve" }, 14.5, t),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);

    // Glass: the curve already shows in the segmented control, so the header carries the
    // fan speed as a quiet line instead of a second coloured badge.
    let mut rpm_badge_opt = Some(rpm_badge);
    if !app.edit_tiles_mode {
        if t.glass
            || !has_fans
            || sensors.is_cached_fallback
            || app.snapshot.fan_rpm_source == airglow_core::engine::FanRpmSource::Demo
        {
            if let Some(badge) = rpm_badge_opt.take() {
                head = head.push(glass_meta(badge, t));
            }
        } else {
            head = head.push(
                container(
                    text(cap_first(&app.snapshot.effective_curve))
                        .size(10.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ok)),
                )
                .padding([2, 8])
                .class(theme::chip_cls(Some(p.ok))),
            );
        }
    }

    // Keep the mini curve above the 54px it needs for its axis labels.
    let (num_sz, unit_sz) = match (t.glass, tile_h >= 200.0) {
        (true, true) => (40.0, 16.0),
        (true, false) => (32.0, 14.0),
        (false, true) => (38.0, 16.0),
        (false, false) => (32.0, 14.0),
    };

    let duty_shown = shown(app, "fan_duty", app.snapshot.fan_duty as f32);
    let mut stat_row = row![bento_hero_number(
        int_cow_f32(duty_shown),
        Cow::Borrowed("%"),
        num_sz,
        unit_sz,
        p.ink,
        p.ink_3,
        t,
    ),]
    .spacing(6)
    .align_y(Alignment::End);
    if !t.glass
        && let Some(badge) = rpm_badge_opt.take()
    {
        stat_row = stat_row.push(Space::new().width(Length::Fill)).push(
            text(badge)
                .size(11.5)
                .font(mono)
                .color(theme::rgb(p.ink_2)),
        );
    }

    let live_curve_temp = if has_fans && !sensors.is_cached_fallback {
        app.snapshot.fan_temp
    } else {
        None
    };
    let live_curve_spin = !sensors.is_cached_fallback
        && fans.spinning()
        && app.snapshot.config.appearance.spinning_fans
        && app.snapshot.fan_duty > 0;
    let mini_curve: Element<'a, Message> = if let Some(pts) = app
        .snapshot
        .config
        .fan_curves
        .get(&app.snapshot.effective_curve)
        .filter(|points| points.len() >= 2)
    {
        let curve = MiniFanCurveCanvas::from_curve_points(
            pts.as_slice(),
            live_curve_temp,
            duty_shown,
            app.anim_t,
            live_curve_spin,
            p,
            t.accent_override,
            false,
        )
        .with_temp_unit(app.snapshot.config.settings.temp_unit);
        iced::widget::canvas(curve.moving(chart_motion(app, rank)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        container(glass_meta("No curve selected", t))
            .center_y(Length::Fill)
            .into()
    };

    // Beside the duty reading the curve has room for a useful vertical scale
    // even on a short laptop display.
    let readings = if !has_fans {
        column![head, mini_curve]
    } else if t.glass && tile_h < 170.0 {
        column![
            head,
            row![stat_row, mini_curve]
                .spacing(10)
                .height(Length::Fill)
                .align_y(Alignment::Center)
        ]
    } else {
        column![head, stat_row, mini_curve]
    };
    let inner = readings
        .push(
            container(curve_seg)
                .padding(2)
                .width(Length::Fill)
                .style(theme::segmented_track_style(t)),
        )
        .spacing(4)
        .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

fn render_hardware_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    _span: u8,
    _tile_h: f32,
    rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let s = &app.snapshot.sensors;

    let mut head = row![
        tile_title("Hardware & telemetry", 14.0, t),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);

    if !app.edit_tiles_mode {
        let (dot_col, status_txt) = if app.engine_dead {
            (p.hot, "Offline")
        } else if s.is_cached_fallback {
            (p.warm, "Last readings")
        } else if s.has_live_sensors() && s.thermal_incomplete() {
            (p.warm, if s.has_native_sensors() { "Linux partial" } else { "LHM partial" })
        } else if s.lhm_connected {
            (p.ok, "LHM live")
        } else if s.has_native_sensors() {
            (p.ok, "Linux live")
        } else if s.online {
            (p.warm, "Demo mode")
        } else {
            (t.data_primary, "System readings")
        };
        head = head.push(
            row![
                status_dot(dot_col, 6.5),
                text(status_txt)
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font)
                    .color(theme::rgb(if t.glass { p.ink_3 } else { dot_col })),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }

    // The counts tick up with the tile's entrance.
    let k = count_up(app, rank);
    let counted = |n: usize| (n as f32 * k).round() as usize;
    let hid_count = counted(app.snapshot.hid_devices.iter().filter(|d| d.online).count());
    let orgb_count =
        if app.snapshot.openrgb.connected && app.snapshot.config.settings.openrgb_enabled {
            counted(app.snapshot.openrgb.controller_count as usize)
        } else {
            0
        };
    let zone_count = counted(
        app.snapshot
            .config
            .zones
            .iter()
            .filter(|z| z.enabled)
            .count(),
    );

    let stats: Element<'a, Message> = if t.glass {
        // Three light readings over quiet labels: one ink, no competing colours.
        let stat = |n: usize, label: &'static str| {
            column![
                text(int_cow(n as i32))
                    .size(32)
                    .font(theme::numeral_light(t.design))
                    .color(theme::rgb(p.ink)),
                text(label)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(0)
            .width(Length::Fill)
        };
        row![
            stat(hid_count, "USB HID"),
            stat(orgb_count, "OpenRGB"),
            stat(
                zone_count,
                if app.snapshot.using_sample_zones {
                    "Sample zones"
                } else {
                    "Zones"
                }
            ),
        ]
        .spacing(16)
        .align_y(Alignment::End)
        .into()
    } else {
        row![
            text(format!("{hid_count} USB HID"))
                .size(22)
                .font(theme::ui_semibold(t.design)),
            Space::new().width(14),
            text(format!("{orgb_count} OpenRGB"))
                .size(22)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.data_secondary)),
            Space::new().width(14),
            text(format!("{zone_count} zones"))
                .size(22)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(p.brass_hi)),
        ]
        .align_y(Alignment::Center)
        .into()
    };

    let inner = column![
        head,
        Space::new().height(Length::Fill),
        stats,
        Space::new().height(Length::Fill),
        row![
            text(truncate_owned(
                format!(
                    "{} · {} sensors tracked",
                    app.snapshot.openrgb.message,
                    s.readings.len()
                ),
                48,
            ))
            .size(12)
            .font(font)
            .color(theme::rgb(p.ink_3))
            .width(Length::Fill),
            button(
                row![
                    text("Devices")
                        .size(12)
                        .font(theme::ui_semibold(t.design)),
                    icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 11.5),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([2, 4])
            .style(theme::btn_frameless(t))
            .on_press(Message::SelectTab(crate::Tab::Devices)),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(5)
    .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

fn render_desk_display_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    _span: u8,
    _tile_h: f32,
    _rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let fm = app.focus_timer_secs / 60;
    let fs = app.focus_timer_secs % 60;

    let mut head = row![
        tile_title("Desk display", 14.0, t),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);

    if !app.edit_tiles_mode {
        let label = text("Mini mode").size(12).font(if t.glass {
            ui_medium(t)
        } else {
            theme::ui_semibold(t.design)
        });
        let content = row![
            label,
            icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 11.5),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        head = head.push(if t.glass {
            button(content)
                .padding([3, 10])
                .class(tile_action_cls(false))
                .on_press(Message::ToggleCompactMode)
        } else {
            button(content)
                .padding([2, 4])
                .style(theme::btn_frameless(t))
                .on_press(Message::ToggleCompactMode)
        });
    }

    let inner = column![
        head,
        Space::new().height(Length::Fill),
        row![
            column![
                text(&app.clock_hhmm)
                    .size(if t.glass { 44 } else { 38 })
                    .font(theme::numeral_light(t.design))
                    .color(theme::rgb(p.ink)),
                text(&app.clock_date)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(2),
            Space::new().width(Length::Fill),
            container(
                column![
                    row![
                        status_dot(
                            if app.focus_timer_running {
                                p.brass_hi
                            } else {
                                p.ink_3
                            },
                            6.5
                        ),
                        text("Focus")
                            .size(11.5)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                        Space::new().width(6),
                        text(format!("{fm:02}:{fs:02}"))
                            .size(16)
                            .font(mono)
                            .color(theme::rgb(if app.focus_timer_running {
                                p.brass_hi
                            } else {
                                p.ink
                            })),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                    row![
                        button(
                            text(if app.focus_timer_running {
                                "Pause"
                            } else {
                                "Start"
                            })
                            .size(11)
                            .font(theme::ui_semibold(t.design)),
                        )
                        .padding([3, 10])
                        .style(theme::btn_primary(t))
                        .on_press(Message::ToggleFocusTimer),
                        button(text("15m").size(10.5).font(mono))
                            .padding([3, 7])
                            .class(theme::masthead_pill_cls(false))
                            .on_press(Message::SetFocusTimerMins(15)),
                        button(text("25m").size(10.5).font(mono))
                            .padding([3, 7])
                            .class(theme::masthead_pill_cls(false))
                            .on_press(Message::SetFocusTimerMins(25)),
                        button(text("Reset").size(10.5).font(font))
                            .padding([3, 7])
                            .class(theme::btn_ghost_cls(false))
                            .on_press(Message::ResetFocusTimer),
                    ]
                    .spacing(4),
                ]
                .spacing(6),
            )
            .padding([8, 10])
            .style(theme::bento_stage_well_style(t)),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        Space::new().height(Length::Fill),
    ]
    .spacing(5)
    .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

fn render_lookbook_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    _span: u8,
    _tile_h: f32,
    _rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let active_eff = app.snapshot.effective_scene.effect;

    let mut harmony_row = row![].spacing(6);
    for (idx, h) in HARMONIES.iter().take(4).enumerate() {
        harmony_row = harmony_row.push(
            button(
                row![
                    color_dot(h.colors[0], 7.5),
                    color_dot(h.colors[1], 7.5),
                    text(truncate_str(h.name, 11)).size(11.5).font(font),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .width(Length::Fill)
            .class(glass_card_cls(false))
            .on_press(Message::ApplyHarmony(idx)),
        );
    }

    let mut fx_row = row![].spacing(6);
    for eff in [
        EffectId::FireflySwarm,
        EffectId::Aurora,
        EffectId::MeteorShower,
        EffectId::Gradient,
        EffectId::Breathing,
    ] {
        let on = active_eff == eff;
        fx_row = fx_row.push(
            button(
                text(truncate_str(eff.label(), 11))
                    .size(11.5)
                    .font(if on { theme::ui_semibold(t.design) } else { font }),
            )
            .padding([5, 9])
            .width(Length::Fill)
            .class(theme::masthead_pill_cls(on))
            .on_press(Message::SelectEffect(eff)),
        );
    }

    let mut head = row![
        tile_title("Lookbook", 14.0, t),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);

    if !app.edit_tiles_mode {
        head = head.push(if t.glass {
            button(
                row![
                    text("Studio").size(12).font(ui_medium(t)),
                    icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 11.5),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([3, 10])
            .class(tile_action_cls(false))
            .on_press(Message::SelectTab(crate::Tab::Studio))
        } else {
            button(text("Studio ↗").size(12).font(theme::ui_semibold(t.design)))
                .padding([2, 4])
                .style(theme::btn_frameless(t))
                .on_press(Message::SelectTab(crate::Tab::Studio))
        });
    }

    let inner = column![
        head,
        Space::new().height(Length::Fill),
        harmony_row,
        fx_row,
        Space::new().height(Length::Fill),
    ]
    .spacing(if t.glass { 8 } else { 7 })
    .height(Length::Fill);

    wrap_tile(app, tile, inner.into(), t, font)
}

struct SensorTileData<'a> {
    title: Cow<'a, str>,
    lead_sub: Cow<'a, str>,
    trail_sub: Cow<'a, str>,
    right_meta: Option<Cow<'a, str>>,
    num: Cow<'a, str>,
    unit: Cow<'a, str>,
    /// Fill of the gauge or meter for the displayed (counting, gliding) reading.
    fraction: f32,
    /// Fill for the raw reading; the gauge's entrance overshoot is scaled to it.
    target_fraction: f32,
    samples: &'a [f32],
    min_v: f32,
    max_v: f32,
    accent: u32,
    value_col: u32,
    default_auto_style: TileStyle,
}

fn format_custom_reading(val: f32, unit: &str, temp_unit: TempUnit) -> String {
    let display_val = convert_custom_sensor_temp(val, unit, temp_unit);
    let display_unit = display_sensor_unit(unit, temp_unit);
    let abs = display_val.abs();
    let num = if abs >= 100.0 {
        format!("{display_val:.0}")
    } else if abs >= 10.0 {
        format!("{display_val:.1}")
    } else {
        format!("{display_val:.2}")
    };
    if display_unit.is_empty() {
        num
    } else {
        format!("{num} {display_unit}")
    }
}

fn split_temp_with_entry(
    raw_c: Option<f32>,
    unit: TempUnit,
    entry: f32,
) -> (Cow<'static, str>, &'static str) {
    match raw_c {
        Some(c) => (int_cow_f32(unit.convert(c) * entry), unit.suffix()),
        None => (Cow::Borrowed("—"), unit.suffix()),
    }
}

fn format_custom_tile_number(
    raw_val: f32,
    raw_unit: &str,
    temp_unit: TempUnit,
    entry: f32,
) -> Cow<'static, str> {
    let display_val = convert_custom_sensor_temp(raw_val, raw_unit, temp_unit) * entry;
    let abs = display_val.abs();
    if abs >= 100.0 {
        int_cow_f32(display_val)
    } else if abs >= 10.0 {
        Cow::Owned(format!("{display_val:.1}"))
    } else {
        Cow::Owned(format!("{display_val:.2}"))
    }
}

// Do not draw a half-full meter for a value with no defined scale.
fn custom_sensor_fraction(value: f32, unit: &str) -> Option<f32> {
    let fraction = match unit {
        "%" => value / 100.0,
        "°C" => (value - 20.0) / 80.0,
        "RPM" => value / 2500.0,
        "W" => value / 350.0,
        _ => return None,
    };
    Some(fraction.clamp(0.0, 1.0))
}

/// The parser represents missing GPU load as zero. A zero is a reading only
/// when the selected GPU actually supplies a load sensor (or in demo mode).
pub(crate) fn gpu_load_reading(s: &sensors::SensorSnapshot) -> Option<f32> {
    let load = s.gpu_load_reading()?;
    if !s.gpu_load.is_finite() || !(s.online || s.lhm_connected) {
        return None;
    }
    if s.lhm_connected && s.gpu_load == 0.0 {
        let mut integrated = false;
        let mut discrete = false;
        for r in &s.readings {
            match r.hw_kind.as_ref() {
                "gpu" => {
                    if r.sensor_type.contains("load") {
                        return Some(0.0);
                    }
                    discrete = true;
                }
                "igpu" => integrated |= r.sensor_type.contains("load"),
                _ => {}
            }
        }
        return (integrated && !discrete).then_some(0.0);
    }
    Some(load)
}

/// Keep the model number and drop the OS-supplied core count and clock suffix.
fn tile_model(raw: &str) -> &str {
    let name = short_hw_str(raw);
    let model = name.split_once(" @ ").map_or(name, |(model, _)| model);
    if let Some(prefix) = model.strip_suffix("-Core Processor")
        && let Some((model, cores)) = prefix.rsplit_once(' ')
        && cores.parse::<u16>().is_ok()
    {
        return model.trim();
    }
    model.trim_end_matches(" CPU").trim()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReadingSource {
    Current,
    Partial,
    Cached,
    Demo,
    Missing,
}

impl ReadingSource {
    fn label(self) -> Option<&'static str> {
        match self {
            Self::Cached => Some("Last reading"),
            Self::Partial => Some("Partial"),
            Self::Demo => Some("Demo"),
            _ => None,
        }
    }
}

/// Explain a partial live snapshot even when another device still supplies the same metric.
pub(crate) fn missing_temperature_hint(s: &sensors::SensorSnapshot) -> &'static str {
    let m = s.thermal_status();
    match (m.cpu_missing, m.gpu_missing, m.hotspot_missing, m.liquid_missing) {
        (true, false, false, false) => "A CPU temperature is missing. Check the readings in Devices.",
        (false, true, false, false) => "A GPU temperature is missing. Check the readings in Devices.",
        (false, false, true, false) => "A GPU hotspot reading is missing. Check the readings in Devices.",
        (false, false, false, true) => "A coolant temperature is missing. Check the readings in Devices.",
        _ => "Some temperatures are missing. Check the readings in Devices.",
    }
}

/// The OS continues to refresh CPU load, memory and networking while LHM
/// reconnects. Demo mode can substitute download traffic on a quiet adapter.
fn reading_source(s: &sensors::SensorSnapshot, kind: &OverviewTileKind) -> ReadingSource {
    use OverviewTileKind::*;
    use ReadingSource::*;
    let valid = |v: Option<f32>| v.is_some_and(f32::is_finite);
    let available = match kind {
        CpuLoad => s.cpu_load.is_finite(),
        RamUsage => s.ram_load.is_finite(),
        NetDown => valid(s.net_down_bps),
        NetUp => valid(s.net_up_bps),
        _ if !s.lhm_connected && !s.online => false,
        CpuTemp => valid(s.cpu_temp),
        GpuTemp => valid(s.gpu_temp),
        GpuHotspot => valid(s.gpu_hotspot),
        LiquidTemp => valid(s.liquid_temp),
        DriveTemp => valid(s.ssd_temp),
        GpuLoad => gpu_load_reading(s).is_some(),
        PowerDraw | CostEfficiency => valid(s.total_power_w),
        CustomSensor { sensor_id, .. } => s
            .readings
            .iter()
            .any(|r| r.id == *sensor_id && r.value.is_finite()),
        _ => false,
    };
    let status = s.thermal_status();
    let partial = match kind {
        CpuTemp => status.cpu_missing,
        GpuTemp => status.gpu_missing,
        GpuHotspot => status.hotspot_missing,
        LiquidTemp => status.liquid_missing,
        _ => false,
    };
    if !available {
        Missing
    } else if matches!(kind, CpuLoad | RamUsage | NetUp) {
        Current
    } else if s.is_cached_fallback && !matches!(kind, NetDown) {
        Cached
    } else if s.is_simulated() {
        Demo
    } else if partial {
        Partial
    } else {
        Current
    }
}

/// Match the marks at the centre of the live gauges, without a zero-value dial.
struct SensorMark(GaugeFace, u32);

impl iced::widget::canvas::Program<Message> for SensorMark {
    type State = (
        iced::widget::canvas::Cache,
        std::cell::Cell<Option<(GaugeFace, u32)>>,
    );

    fn draw(
        &self,
        (cache, last): &Self::State,
        renderer: &iced::Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let key = Some((self.0, self.1));
        if last.replace(key) != key {
            cache.clear();
        }
        vec![cache.draw(renderer, bounds.size(), |frame| {
            crate::canvas_widgets::draw_gauge_face(
                frame,
                frame.center(),
                bounds.width.min(bounds.height) * 2.8,
                self.0,
                theme::rgb(self.1),
            );
        })]
    }
}

fn missing_sensor_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    use OverviewTileKind::*;
    let s = &app.snapshot.sensors;
    let native = matches!(tile.kind, CpuLoad | RamUsage | NetUp | NetDown);
    let status = if native {
        "Waiting for data"
    } else if s.is_cached_fallback {
        "Reconnecting…"
    } else if s.has_live_sensors() {
        "No reading"
    } else {
        "Sensor offline"
    };
    let (face, color, detail) = match &tile.kind {
        CpuTemp | CpuLoad => (
            GaugeFace::Processor,
            t.data_primary,
            tile_model(&s.cpu_name),
        ),
        GpuTemp => (GaugeFace::Graphics, t.data_secondary, "Graphics core"),
        GpuHotspot => (GaugeFace::Graphics, t.data_secondary, "Hottest GPU sensor"),
        GpuLoad => (GaugeFace::Graphics, t.data_secondary, "Graphics activity"),
        DriveTemp => (GaugeFace::Meter, t.p.ok, "Storage drive"),
        LiquidTemp => (GaugeFace::Meter, t.data_primary, "Coolant sensor"),
        PowerDraw | CostEfficiency => (GaugeFace::Meter, t.p.brass_hi, "Power draw"),
        CustomSensor { .. } => (GaugeFace::Meter, t.p.brass_hi, "Pinned sensor"),
        _ => (GaugeFace::Meter, t.data_primary, "System"),
    };
    let ink = if t.p.is_light { t.p.ink_2 } else { color };
    let mark = iced::widget::canvas(SensorMark(face, ink))
        .width(32)
        .height(32);
    let detail = column![
        text(status)
            .size(15)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink_2)),
        text(truncate_str(detail, if span == 1 { 21 } else { 42 }))
            .size(12.5)
            .font(font)
            .color(theme::rgb(t.p.ink_3)),
    ]
    .spacing(3)
    .width(Length::Fill);
    let content = row![mark, detail].align_y(Alignment::Center).spacing(13);
    let title = match &tile.kind {
        DriveTemp => "Drive temp",
        CpuTemp if span == 1 && overview_unit_width(app, t) < 245.0 => "CPU temp",
        GpuTemp if span == 1 && overview_unit_width(app, t) < 245.0 => "GPU temp",
        kind => kind.label(),
    };
    let inner = column![
        tile_title(
            truncate_str(title, if span == 1 { 24 } else { 36 }),
            14.5,
            t
        ),
        container(content)
            .width(Length::Fill)
            .center_y(Length::Fill),
    ];
    wrap_tile(app, tile, inner.into(), t, font)
}

fn load_detail(
    watts: Option<f32>,
    temp_c: Option<f32>,
    unit: TempUnit,
) -> Option<Cow<'static, str>> {
    match (watts, temp_c) {
        (Some(w), Some(c)) => Some(Cow::Owned(format!(
            "{} W · {}{}",
            int_cow_f32(w),
            int_cow_f32(unit.convert(c)),
            unit.suffix()
        ))),
        (Some(w), None) => Some(Cow::Owned(format!("{} W", int_cow_f32(w)))),
        (None, Some(c)) => Some(Cow::Owned(unit.format_temp(c))),
        (None, None) => None,
    }
}

fn sensor_quick_preview(app: &AirglowApp, kind: &OverviewTileKind) -> String {
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    match kind {
        OverviewTileKind::CpuTemp => sensors::format_temp(s.cpu_temp, unit),
        OverviewTileKind::GpuTemp => sensors::format_temp(s.gpu_temp, unit),
        OverviewTileKind::GpuHotspot => sensors::format_temp(s.gpu_hotspot, unit),
        OverviewTileKind::LiquidTemp => sensors::format_temp(s.liquid_temp, unit),
        OverviewTileKind::CpuLoad => format!("{:.0}%", s.cpu_load),
        OverviewTileKind::GpuLoad => gpu_load_reading(s)
            .map(|load| format!("{load:.0}%"))
            .unwrap_or_else(|| "—".into()),
        OverviewTileKind::RamUsage => format!("{:.0}%", s.ram_load),
        OverviewTileKind::DriveTemp => sensors::format_temp(s.ssd_temp, unit),
        OverviewTileKind::PowerDraw => s
            .total_power_w
            .map(|w| format!("{w:.0} W"))
            .unwrap_or_else(|| "— W".to_string()),
        OverviewTileKind::CostEfficiency => s
            .total_power_w
            .map(|w| {
                format!(
                    "€{:.3}/hr",
                    w * app.snapshot.config.settings.energy_price_eur_kwh / 1000.0
                )
            })
            .unwrap_or_else(|| "—".into()),
        OverviewTileKind::NetDown => sensors::format_throughput(s.net_down_bps),
        OverviewTileKind::NetUp => sensors::format_throughput(s.net_up_bps),
        _ => "—".to_string(),
    }
}

fn temp_range_parts(
    app: &AirglowApp,
    slot_idx: usize,
    samples: &std::sync::Arc<Vec<f32>>,
    unit: TempUnit,
) -> (Cow<'static, str>, Cow<'static, str>) {
    let Some(sum) = app.cached_hist_summary(slot_idx, samples, app.pulse_span.max_samples()) else {
        let label = if app.snapshot.sensors.has_live_sensors() {
            "No reading"
        } else {
            "Sensors offline"
        };
        return (Cow::Borrowed(label), Cow::Borrowed(""));
    };
    let sfx = unit.suffix();
    let min = int_cow_f32(unit.convert(sum.min));
    let max = int_cow_f32(unit.convert(sum.max));
    let range = if min == max {
        format!("{min}{sfx}")
    } else {
        format!("{min}–{max}{sfx}")
    };
    (Cow::Owned(range), Cow::Borrowed(" recent"))
}

fn throughput_range_parts(
    app: &AirglowApp,
    slot_idx: usize,
    samples: &std::sync::Arc<Vec<f32>>,
) -> (Cow<'static, str>, Cow<'static, str>) {
    let Some(sum) = app.cached_hist_summary(slot_idx, samples, app.pulse_span.max_samples()) else {
        return (Cow::Borrowed("Collecting…"), Cow::Borrowed(""));
    };
    let (min_n, min_u) = split_throughput(Some(sum.min));
    let (max_n, max_u) = split_throughput(Some(sum.max.max(0.0)));
    let range = if min_u == max_u && min_n == max_n {
        format!("{min_n} {min_u}")
    } else if min_u == max_u || sum.min == 0.0 {
        format!("{min_n}–{max_n} {max_u}")
    } else {
        format!("{min_n}{min_u}–{max_n}{max_u}")
    };
    (Cow::Owned(range), Cow::Borrowed(" recent"))
}

/// Reading, labels and fill for a sensor tile. Readings the engine tracks show their tweened
/// value (count-up on entry, glide on change); others scale by `entry`, the tile's count-up.
fn extract_sensor_data<'a>(
    app: &'a AirglowApp,
    kind: &'a OverviewTileKind,
    entry: f32,
    t: DesignTokens,
) -> SensorTileData<'a> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let temp_frac = |v: Option<f32>, lo: f32, span: f32| {
        v.map(|v| ((v - lo) / span).clamp(0.0, 1.0)).unwrap_or(0.0)
    };
    match kind {
        OverviewTileKind::CpuTemp => {
            let v = shown_opt(app, "cpu_temp", s.cpu_temp);
            let (num, u) = split_temp(v, unit);
            let (lead, trail) = temp_range_parts(app, 0, &app.snapshot.cpu_temp_history, unit);
            SensorTileData {
                title: Cow::Borrowed("CPU temperature"),
                lead_sub: lead,
                trail_sub: trail,
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: temp_frac(v, 25.0, 70.0),
                target_fraction: temp_frac(s.cpu_temp, 25.0, 70.0),
                samples: &app.snapshot.cpu_temp_history,
                min_v: 25.0,
                max_v: 95.0,
                accent: t.data_primary,
                value_col: thermal_temp_color(s.cpu_temp, t, p.ink),
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::GpuTemp => {
            let v = shown_opt(app, "gpu_temp", s.gpu_temp);
            let (num, u) = split_temp(v, unit);
            let (lead, trail) = temp_range_parts(app, 1, &app.snapshot.gpu_temp_history, unit);
            SensorTileData {
                title: Cow::Borrowed("GPU temperature"),
                lead_sub: lead,
                trail_sub: trail,
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: temp_frac(v, 25.0, 70.0),
                target_fraction: temp_frac(s.gpu_temp, 25.0, 70.0),
                samples: &app.snapshot.gpu_temp_history,
                min_v: 25.0,
                max_v: 95.0,
                accent: if t.glass || t.is_firefly() || t.chapters() {
                    t.data_secondary
                } else {
                    t.data_primary
                },
                value_col: thermal_temp_color(s.gpu_temp, t, p.ink),
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::GpuHotspot => {
            let (num, u) = split_temp_with_entry(s.gpu_hotspot, unit, entry);
            let target_frac = temp_frac(s.gpu_hotspot, 30.0, 75.0);
            SensorTileData {
                title: Cow::Borrowed("Graphics hotspot"),
                lead_sub: Cow::Borrowed(""),
                trail_sub: Cow::Borrowed(short_hw_str(&s.gpu_name)),
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: (target_frac * entry).clamp(0.0, 1.0),
                target_fraction: target_frac,
                samples: &app.snapshot.gpu_hotspot_history,
                min_v: 30.0,
                max_v: 105.0,
                accent: p.warm,
                value_col: thermal_temp_color(s.gpu_hotspot, t, p.ink),
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::LiquidTemp => {
            let (num, u) = split_temp_with_entry(s.liquid_temp, unit, entry);
            let target_frac = temp_frac(s.liquid_temp, 20.0, 40.0);
            SensorTileData {
                title: Cow::Borrowed("Liquid coolant"),
                lead_sub: Cow::Borrowed(""),
                trail_sub: Cow::Owned(format!(
                    "{} to {}",
                    unit.format_temp(20.0),
                    unit.format_temp(60.0)
                )),
                right_meta: Some(Cow::Borrowed("AIO loop")),
                num,
                unit: Cow::Borrowed(u),
                fraction: (target_frac * entry).clamp(0.0, 1.0),
                target_fraction: target_frac,
                samples: &[],
                min_v: 20.0,
                max_v: 60.0,
                accent: t.data_primary,
                value_col: p.ink,
                default_auto_style: TileStyle::Bar,
            }
        }
        OverviewTileKind::CpuLoad => {
            // These auxiliary readings can be stale or simulated even when
            // the load itself is still coming from the operating system.
            let detail = if s.has_live_sensors() {
                load_detail(
                    shown_opt(app, "cpu_power", s.cpu_power_w),
                    shown_opt(app, "cpu_temp", s.cpu_temp),
                    unit,
                )
            } else {
                Some(Cow::Borrowed(if cfg!(target_os = "linux") { "Linux" } else { "Windows" }))
            };
            let load = shown(app, "cpu_load", s.cpu_load);
            SensorTileData {
                title: Cow::Borrowed("CPU load"),
                lead_sub: Cow::Borrowed(""),
                trail_sub: Cow::Borrowed(tile_model(&s.cpu_name)),
                right_meta: detail,
                num: int_cow_f32(load),
                unit: Cow::Borrowed("%"),
                fraction: (load / 100.0).clamp(0.0, 1.0),
                target_fraction: (s.cpu_load / 100.0).clamp(0.0, 1.0),
                samples: &app.snapshot.cpu_load_history,
                min_v: 0.0,
                max_v: 100.0,
                accent: if t.glass || t.is_firefly() || t.chapters() {
                    t.data_primary
                } else {
                    p.brass_hi
                },
                value_col: p.ink,
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::GpuLoad => {
            let watts = shown_opt(app, "gpu_power", s.gpu_power_w);
            let temp = shown_opt(app, "gpu_temp", s.gpu_temp);
            let load = shown_opt(app, "gpu_load", gpu_load_reading(s));
            SensorTileData {
                title: Cow::Borrowed("GPU load"),
                lead_sub: Cow::Borrowed(""),
                trail_sub: Cow::Borrowed(short_hw_str(&s.gpu_name)),
                right_meta: load_detail(watts, temp, unit),
                num: load.map(int_cow_f32).unwrap_or(Cow::Borrowed("—")),
                unit: Cow::Borrowed(if load.is_some() { "%" } else { "" }),
                fraction: (load.unwrap_or_default() / 100.0).clamp(0.0, 1.0),
                target_fraction: (s.gpu_load / 100.0).clamp(0.0, 1.0),
                samples: &app.snapshot.gpu_load_history,
                min_v: 0.0,
                max_v: 100.0,
                accent: if t.glass || t.is_firefly() || t.chapters() {
                    t.data_secondary
                } else {
                    p.brass_hi
                },
                value_col: p.ink,
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::RamUsage => {
            let right_lbl = match (s.ram_used_gb, s.ram_total_gb) {
                (Some(u), Some(tot)) => Some(Cow::Owned(format!("{u:.1} / {tot:.1} GB"))),
                _ => None,
            };
            let (used_lbl, avail_lbl) = match (s.ram_used_gb, s.ram_total_gb) {
                (Some(u), Some(tot)) => (
                    Cow::Owned(format!("Used {u:.1} GB")),
                    Cow::Owned(format!("Available {:.1} GB", (tot - u).max(0.0))),
                ),
                _ => (Cow::Borrowed("Active memory"), Cow::Borrowed("0% to 100%")),
            };
            let load = shown(app, "ram_load", s.ram_load);
            SensorTileData {
                title: Cow::Borrowed("Memory in use"),
                lead_sub: used_lbl,
                trail_sub: avail_lbl,
                right_meta: right_lbl,
                num: int_cow_f32(load),
                unit: Cow::Borrowed("%"),
                fraction: (load / 100.0).clamp(0.0, 1.0),
                target_fraction: (s.ram_load / 100.0).clamp(0.0, 1.0),
                samples: &[],
                min_v: 0.0,
                max_v: 100.0,
                accent: t.pink_rose,
                value_col: p.ink,
                default_auto_style: TileStyle::Bar,
            }
        }
        OverviewTileKind::DriveTemp => {
            let v = shown_opt(app, "ssd_temp", s.ssd_temp);
            let (num, u) = split_temp(v, unit);
            let (lead, trail) = temp_range_parts(app, 2, &app.snapshot.ssd_temp_history, unit);
            SensorTileData {
                title: Cow::Borrowed("Drive temp"),
                lead_sub: lead,
                trail_sub: trail,
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: temp_frac(v, 20.0, 55.0),
                target_fraction: temp_frac(s.ssd_temp, 20.0, 55.0),
                samples: &app.snapshot.ssd_temp_history,
                min_v: 20.0,
                max_v: 75.0,
                accent: t.data_primary,
                value_col: thermal_temp_color(s.ssd_temp, t, p.ink),
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::PowerDraw => {
            let total_raw = s.total_power_w.unwrap_or(0.0);
            let total_shown = shown_opt(app, "total_power", s.total_power_w);
            let total_w = total_shown.unwrap_or(0.0);
            let components = match (s.cpu_power_w, s.gpu_power_w) {
                (Some(c), Some(g)) => format!("CPU {c:.0} W · GPU {g:.0} W"),
                (Some(_), None) => "CPU only".into(),
                (None, Some(_)) => "GPU only".into(),
                _ => String::new(),
            };
            SensorTileData {
                title: Cow::Borrowed("Estimated power"),
                lead_sub: Cow::Owned(components),
                trail_sub: Cow::Borrowed(""),
                right_meta: total_shown.map(|_| {
                    Cow::Owned(format!(
                        "peak {:.0} W",
                        app.snapshot.power_peak_w.max(total_raw)
                    ))
                }),
                num: total_shown.map(int_cow_f32).unwrap_or(Cow::Borrowed("—")),
                unit: Cow::Borrowed(if total_shown.is_some() { "W" } else { "" }),
                fraction: (total_w / 450.0).clamp(0.0, 1.0),
                target_fraction: (total_raw / 450.0).clamp(0.0, 1.0),
                samples: &app.snapshot.total_power_history,
                min_v: 0.0,
                max_v: 350.0,
                accent: p.brass_hi,
                value_col: p.ink,
                default_auto_style: TileStyle::Graph,
            }
        }
        OverviewTileKind::CostEfficiency => {
            let power = shown_opt(app, "total_power", s.total_power_w);
            let total_w = power.unwrap_or(0.0);
            let tariff = app.snapshot.config.settings.energy_price_eur_kwh;
            let cost_hr = (total_w / 1000.0) * tariff;
            let cost_raw = (s.total_power_w.unwrap_or(0.0) / 1000.0) * tariff;
            let cost_mo = cost_hr * 6.0 * 30.0;
            SensorTileData {
                title: Cow::Borrowed("Energy cost"),
                lead_sub: if power.is_some() {
                    Cow::Owned(format!("€{cost_mo:.1}/mo · 6 h/day"))
                } else {
                    Cow::Borrowed("No power data")
                },
                trail_sub: Cow::Owned(format!(" at €{tariff:.2}/kWh")),
                right_meta: power.map(|w| Cow::Owned(format!("{} W", int_cow_f32(w)))),
                num: power.map_or(Cow::Borrowed("—"), |_| {
                    Cow::Owned(format!("€{cost_hr:.3}"))
                }),
                unit: Cow::Borrowed(if power.is_some() { "/hr" } else { "" }),
                fraction: (cost_hr / 0.30).clamp(0.0, 1.0),
                target_fraction: (cost_raw / 0.30).clamp(0.0, 1.0),
                samples: &app.snapshot.cost_history,
                min_v: 0.0,
                max_v: 0.35,
                accent: p.brass,
                value_col: p.ink,
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::NetDown => {
            let v = shown_opt(app, "net_down", s.net_down_bps);
            let (num, u) = split_throughput(v);
            let (lead, trail) = throughput_range_parts(app, 3, &app.snapshot.net_down_history);
            SensorTileData {
                title: Cow::Borrowed("Download"),
                lead_sub: lead,
                trail_sub: trail,
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: (v.unwrap_or(0.0) / (50.0 * 1024.0 * 1024.0)).clamp(0.0, 1.0),
                target_fraction: (s.net_down_bps.unwrap_or(0.0) / (50.0 * 1024.0 * 1024.0))
                    .clamp(0.0, 1.0),
                samples: &app.snapshot.net_down_history,
                min_v: 0.0,
                max_v: 1024.0 * 1024.0,
                accent: p.ok,
                value_col: p.ink,
                default_auto_style: TileStyle::Number,
            }
        }
        OverviewTileKind::NetUp => {
            let v = s.net_up_bps.map(|v| v * entry);
            let (num, u) = split_throughput(v);
            SensorTileData {
                title: Cow::Borrowed("Upload"),
                lead_sub: Cow::Borrowed(""),
                trail_sub: Cow::Borrowed("Network Tx"),
                right_meta: None,
                num,
                unit: Cow::Borrowed(u),
                fraction: (v.unwrap_or(0.0) / (25.0 * 1024.0 * 1024.0)).clamp(0.0, 1.0),
                target_fraction: (s.net_up_bps.unwrap_or(0.0) / (25.0 * 1024.0 * 1024.0))
                    .clamp(0.0, 1.0),
                samples: &[],
                min_v: 0.0,
                max_v: 1024.0 * 1024.0,
                accent: t.data_secondary,
                value_col: p.ink,
                default_auto_style: TileStyle::Bar,
            }
        }
        OverviewTileKind::CustomSensor {
            sensor_id,
            label,
            unit: unit_str,
        } => {
            let reading = s.readings.iter().find(|r| r.id == *sensor_id);
            let target = reading.and_then(|r| custom_sensor_fraction(r.value, &r.unit));
            let (num, sub) = if let Some(r) = reading {
                (
                    format_custom_tile_number(r.value, &r.unit, unit, entry),
                    truncate_str(&r.hardware, 26),
                )
            } else {
                (Cow::Borrowed("—"), Cow::Borrowed("Waiting for sensor…"))
            };
            let display_unit =
                display_sensor_unit(reading.map_or(unit_str.as_str(), |r| r.unit.as_ref()), unit);
            SensorTileData {
                title: Cow::Borrowed(if label.trim().is_empty() {
                    sensor_id.as_str()
                } else {
                    label.as_str()
                }),
                lead_sub: Cow::Borrowed(""),
                trail_sub: sub,
                right_meta: Some(Cow::Borrowed(if s.native.is_some() { "Linux" } else { "LHM" })),
                num,
                unit: Cow::Borrowed(display_unit),
                fraction: (target.unwrap_or_default() * entry).clamp(0.0, 1.0),
                target_fraction: target.unwrap_or_default(),
                samples: &[],
                min_v: 0.0,
                max_v: 100.0,
                accent: p.brass_hi,
                value_col: p.ink,
                default_auto_style: if target.is_some() {
                    TileStyle::Bar
                } else {
                    TileStyle::Number
                },
            }
        }
        _ => SensorTileData {
            title: Cow::Borrowed(kind.label()),
            lead_sub: Cow::Borrowed(""),
            trail_sub: Cow::Borrowed(""),
            right_meta: None,
            num: Cow::Borrowed("—"),
            unit: Cow::Borrowed(""),
            fraction: 0.0,
            target_fraction: 0.0,
            samples: &[],
            min_v: 0.0,
            max_v: 100.0,
            accent: p.brass_hi,
            value_col: p.ink,
            default_auto_style: TileStyle::Number,
        },
    }
}

fn render_sensor_subtitle<'a>(
    lead: Cow<'a, str>,
    trail: Cow<'a, str>,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    if lead.is_empty() {
        text(truncate_cow(trail, 30))
            .size(12.5)
            .font(font)
            .color(theme::rgb(p.ink_3))
            .into()
    } else {
        row![
            text(lead)
                .size(12.5)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(p.ink_2)),
            text(trail)
                .size(12.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(0)
        .align_y(Alignment::Center)
        .into()
    }
}

fn render_sensor_tile<'a>(
    app: &'a AirglowApp,
    tile: &'a OverviewTile,
    span: u8,
    tile_h: f32,
    rank: usize,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let source = reading_source(&app.snapshot.sensors, &tile.kind);
    if source == ReadingSource::Missing {
        return missing_sensor_tile(app, tile, span, t, font);
    }
    let mut d = extract_sensor_data(app, &tile.kind, count_up(app, rank), t);
    d.samples = if source == ReadingSource::Cached {
        &[]
    } else {
        app.pulse_span.recent(d.samples)
    };
    let accent = tile.accent.map(theme::rgb_arr_to_hex).unwrap_or(d.accent);
    let effective_style = match tile.style {
        TileStyle::Auto => d.default_auto_style,
        TileStyle::Graph if d.samples.is_empty() => TileStyle::Number,
        TileStyle::Gauge | TileStyle::Bar
            if matches!(tile.kind, OverviewTileKind::CustomSensor { .. })
                && d.default_auto_style == TileStyle::Number =>
        {
            TileStyle::Number
        }
        other => other,
    };
    if let Some(label) = source.label() {
        match effective_style {
            TileStyle::Graph => {
                d.lead_sub = Cow::Borrowed(label);
                d.trail_sub = Cow::Borrowed("");
            }
            TileStyle::Number if !d.samples.is_empty() => {
                d.lead_sub = Cow::Borrowed(label);
            }
            _ => d.right_meta = Some(Cow::Borrowed(label)),
        }
    }
    let spacious = tile_h >= 200.0;

    let narrow_tile = span == 1 && overview_unit_width(app, t) < 245.0;
    let title = match tile.kind {
        OverviewTileKind::CpuTemp if narrow_tile => Cow::Borrowed("CPU temp"),
        OverviewTileKind::GpuTemp if narrow_tile => Cow::Borrowed("GPU temp"),
        OverviewTileKind::RamUsage if narrow_tile => Cow::Borrowed("Memory"),
        _ => d.title,
    };
    let title_el = tile_title(
        truncate_cow(title, if span >= 2 { 36 } else { 24 }),
        14.5,
        t,
    );

    // Glass: readings get Geist Light at a generous size with a small muted unit; badges
    // become quiet lines so the gauge, bar or sparkline is the card's only accent.
    let (gauge_num, gauge_unit) = match (t.glass, spacious) {
        (true, true) => (42.0, 16.0),
        (true, false) => (38.0, 15.0),
        (false, true) => (54.0, 20.0),
        (false, false) => (44.0, 17.0),
    };

    let body: Element<'a, Message> = match effective_style {
        TileStyle::Gauge => {
            let gauge_sz = (tile_h - 30.0).clamp(100.0, 155.0);
            // Sweeps up with the reading, overshoots a touch and settles; glides after.
            let gauge = iced::widget::canvas(
                RadialGaugeCanvas {
                    face: match tile.kind {
                        OverviewTileKind::CpuTemp | OverviewTileKind::CpuLoad => {
                            GaugeFace::Processor
                        }
                        OverviewTileKind::GpuTemp
                        | OverviewTileKind::GpuLoad
                        | OverviewTileKind::GpuHotspot => GaugeFace::Graphics,
                        _ => GaugeFace::Meter,
                    },
                    percent: d.fraction * 100.0,
                    accent,
                    palette: p,
                    accent_override: t.accent_override,
                    show_halo: false,
                }
                .moving(ChartMotion {
                    overshoot: gauge_overshoot(app, rank, d.target_fraction * 100.0),
                    ..ChartMotion::SETTLED
                }),
            )
            .width(Length::Fixed(gauge_sz))
            .height(Length::Fixed(gauge_sz));

            let (num_sz, unit_sz) = (gauge_num, gauge_unit);

            let mut left_col = column![
                title_el,
                bento_hero_number(d.num, d.unit, num_sz, unit_sz, d.value_col, p.ink_3, t),
            ]
            .spacing(if t.glass { 2 } else { 3 })
            .width(Length::FillPortion(6))
            .height(Length::Fill);

            if matches!(
                tile.kind,
                OverviewTileKind::CpuLoad | OverviewTileKind::GpuLoad
            ) {
                let full = match tile.kind {
                    OverviewTileKind::CpuLoad => &app.snapshot.sensors.cpu_name,
                    _ => &app.snapshot.sensors.gpu_name,
                };
                let max_len = if span == 1 { 16 } else { 32 };
                let name = text(truncate_cow(d.trail_sub, max_len))
                    .size(if t.glass { 11.5 } else { 11.0 })
                    .font(font)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .color(theme::rgb(p.ink_3));
                left_col = left_col.push(
                    iced::widget::tooltip(
                        name,
                        text(full).size(12).font(font),
                        iced::widget::tooltip::Position::Top,
                    )
                    .style(theme::panel_style(t)),
                );
            } else if !d.trail_sub.is_empty() {
                if t.glass {
                    left_col = left_col.push(glass_meta(truncate_cow(d.trail_sub, 22), t));
                } else {
                    left_col = left_col.push(
                        container(
                            text(truncate_cow(d.trail_sub, 20))
                                .size(10.5)
                                .font(font)
                                .color(theme::rgb(p.ink_2)),
                        )
                        .padding([3, 8])
                        .class(theme::chip_cls(None)),
                    );
                }
            }

            left_col = left_col.push(Space::new().height(Length::Fill));

            if let Some(sec) = d.right_meta {
                if t.glass {
                    left_col = left_col.push(
                        text(sec)
                            .size(12)
                            .font(font)
                            .color(theme::rgb(p.ink_2)),
                    );
                } else {
                    left_col = left_col.push(
                        container(
                            text(sec)
                                .size(11)
                                .font(mono)
                                .color(theme::rgb(accent)),
                        )
                        .padding([3, 8])
                        .class(theme::chip_cls(Some(accent))),
                    );
                }
            } else if !d.lead_sub.is_empty() {
                left_col =
                    left_col.push(render_sensor_subtitle(d.lead_sub, Cow::Borrowed(""), t, font));
            }

            let right_col = container(gauge)
                .width(Length::FillPortion(6))
                .height(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Center);

            row![left_col, right_col]
                .spacing(6)
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .into()
        }
        TileStyle::Bar => {
            let (num_sz, unit_sz) = match (t.glass, spacious) {
                (true, true) => (42.0, 16.0),
                (true, false) => (40.0, 15.0),
                (false, true) => (50.0, 19.0),
                (false, false) => (40.0, 16.0),
            };

            let mut top_row = row![
                column![
                    title_el,
                    bento_hero_number(d.num, d.unit, num_sz, unit_sz, d.value_col, p.ink_3, t),
                ]
                .spacing(2),
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Start);

            if !app.edit_tiles_mode
                && let Some(rm) = d.right_meta
            {
                if t.glass {
                    // Sit the meta on the title's baseline band.
                    top_row = top_row.push(
                        text(rm)
                            .size(12)
                            .font(theme::ui_font(t.design))
                            .color(theme::rgb(t.p.ink_3))
                            .height(Length::Fixed(GLASS_TITLE_BAND))
                            .align_y(iced::alignment::Vertical::Center),
                    );
                } else {
                    top_row = top_row.push(
                        container(
                            text(rm)
                                .size(11)
                                .font(mono)
                                .color(theme::rgb(accent)),
                        )
                        .padding([3, 9])
                        .class(theme::chip_cls(Some(accent))),
                    );
                }
            }

            let bar = iced::widget::canvas(BarMeterCanvas {
                fraction: d.fraction,
                accent,
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: false,
            })
            .width(Length::Fill)
            .height(Length::Fill);

            let footer_left = if d.lead_sub.is_empty() {
                Cow::Borrowed("")
            } else {
                truncate_cow(d.lead_sub, 18)
            };
            let footer_right = truncate_cow(d.trail_sub, 20);
            let footer_row = row![
                text(footer_left)
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                Space::new().width(Length::Fill),
                text(footer_right)
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(p.ink_3)),
            ]
            .align_y(Alignment::Center);

            // Short tiles keep the meter above the 18px it needs for its segmented look.
            column![top_row, bar, footer_row]
                .spacing(match (t.glass, spacious) {
                    (true, true) => 8,
                    (true, false) => 5,
                    _ => 6,
                })
                .height(Length::Fill)
                .into()
        }
        TileStyle::Graph => {
            let chart = iced::widget::canvas(
                SparklineCanvas {
                    samples: d.samples,
                    min_val: d.min_v,
                    max_val: d.max_v,
                    color: accent,
                    palette: p,
                    accent_override: t.accent_override,
                    anim_t: app.anim_t,
                    show_halo: false,
                }
                .moving(chart_motion(app, rank)),
            )
            .width(Length::Fill)
            .height(Length::Fill);

            column![
                row![
                    title_el,
                    Space::new().width(Length::Fill),
                    if !app.edit_tiles_mode {
                        Element::from(
                            text(format!("{} {}", d.num, d.unit))
                                .size(15)
                                .font(if t.glass {
                                    ui_medium(t)
                                } else {
                                    theme::ui_semibold(t.design)
                                })
                                .color(theme::rgb(d.value_col)),
                        )
                    } else {
                        Space::new().width(0).into()
                    },
                ]
                .align_y(Alignment::Center),
                chart,
                render_sensor_subtitle(d.lead_sub, d.trail_sub, t, font),
            ]
            .spacing(5)
            .height(Length::Fill)
            .into()
        }
        TileStyle::Number | TileStyle::Auto => {
            let (num_sz, unit_sz) = match (t.glass, spacious) {
                (true, true) => (44.0, 17.0),
                (true, false) => (40.0, 16.0),
                (false, true) => (52.0, 20.0),
                (false, false) => (42.0, 17.0),
            };

            // The subtitle already sits below the value on tiles without a trace.
            let has_trace = !d.samples.is_empty();
            let badge_txt = if has_trace && !d.lead_sub.is_empty() {
                Some(d.lead_sub.clone())
            } else {
                d.right_meta
            };

            let mut head_row = row![title_el, Space::new().width(Length::Fill)]
                .spacing(6)
                .align_y(Alignment::Center);

            if !app.edit_tiles_mode
                && let Some(badge) = badge_txt
            {
                if t.glass {
                    head_row = head_row.push(glass_meta(truncate_cow(badge, 22), t));
                } else {
                    head_row = head_row.push(
                        container(
                            text(truncate_cow(badge, 18))
                                .size(10.5)
                                .font(mono)
                                .color(theme::rgb(accent)),
                        )
                        .padding([2, 8])
                        .class(theme::chip_cls(Some(accent))),
                    );
                }
            }

            let top_stack = column![
                head_row,
                bento_hero_number(d.num, d.unit, num_sz, unit_sz, d.value_col, p.ink_3, t),
            ]
            .spacing(if t.glass { 0 } else { 3 });

            if !d.samples.is_empty() {
                let spark = iced::widget::canvas(
                    SparklineCanvas {
                        samples: d.samples,
                        min_val: d.min_v,
                        max_val: d.max_v,
                        color: accent,
                        palette: p,
                        accent_override: t.accent_override,
                        anim_t: app.anim_t,
                        show_halo: false,
                    }
                    .moving(chart_motion(app, rank)),
                )
                .width(Length::Fill)
                .height(Length::Fill);

                column![top_stack, spark]
                    .spacing(4)
                    .height(Length::Fill)
                    .into()
            } else {
                column![
                    top_stack,
                    render_sensor_subtitle(d.lead_sub, d.trail_sub, t, font),
                    Space::new().height(Length::Fill),
                ]
                .spacing(4)
                .height(Length::Fill)
                .into()
            }
        }
    };

    wrap_tile(app, tile, body, t, font)
}

// Layout uses the logical width, so the 224px sidebar and 64px rail
// get the same minimum usable instrument width at every UI scale.
fn overview_grid_width(width: f32, rail: bool) -> f32 {
    let nav = if rail {
        crate::shell::RAIL_W
    } else {
        crate::shell::SIDEBAR_W
    };
    width - nav - 1.0 - if width < 720.0 { 28.0 } else { 56.0 }
}

fn overview_gap(app: &AirglowApp, t: DesignTokens) -> f32 {
    if !t.glass {
        14.0
    } else if app.window_size.height <= 820.0 {
        10.0
    } else {
        12.0
    }
}

fn overview_unit_width(app: &AirglowApp, t: DesignTokens) -> f32 {
    let width = app.window_size.width;
    let rail = crate::shell::rail_mode(app);
    let cols = overview_columns(width, rail) as f32;
    (overview_grid_width(width, rail) - (cols - 1.0) * overview_gap(app, t)) / cols
}

fn overview_columns(width: f32, rail: bool) -> usize {
    let available = overview_grid_width(width, rail);
    if available >= 880.0 {
        4
    } else if available >= 460.0 {
        2
    } else {
        1
    }
}

pub fn view_overview<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    // Keep the outer sections and the interior tile gutters on the same rhythm.
    let grid_gap = overview_gap(app, t);
    let cols = overview_columns(app.window_size.width, crate::shell::rail_mode(app));
    let preview = view_preview_setup_banner(app, t, font);
    // Four rows share the space left after the masthead, gutters and setup notice.
    let has_notice = preview.is_some() || crate::launch_flags().preview;
    let available_h = app.window_size.height - if has_notice { 56.0 } else { 0.0 };
    let row_h = if t.glass && cols == 4 && available_h < 758.0 {
        // Keep all four rows visible on 720p and 768p screens. Below 132px
        // the controls would crowd the graphs, so let the page scroll.
        ((available_h - 138.0) / 4.0).clamp(132.0, 150.0)
    } else {
        compute_bento_row_height(available_h)
    };

    let mut page = column![].spacing(grid_gap);
    if let Some(conflict_banner) = view_conflict_banner(app, t, font) {
        page = page.push(conflict_banner);
    }
    page = page.push(view_overview_masthead(app, t, font));
    if let Some(setup_banner) = preview {
        page = page.push(setup_banner);
    }

    if app.workspaces_bar_open || app.edit_tiles_mode {
        page = page.push(view_workspace_bar(app, t, font));
    }
    if app.add_tile_open {
        page = page.push(view_add_tile_catalog(app, t, font));
    }
    if app.customize_open {
        page = page.push(views_palette::view_customize_drawer(app, t, font));
    }

    let ws = app.snapshot.config.active_workspace();
    if ws.tiles.is_empty() {
        page = page.push(
            container(
                column![
                    text("This workspace has no tiles yet.")
                        .size(16)
                        .font(theme::ui_semibold(t.design)),
                    text("Click Customize, then Add tile, to pin lighting, profiles or live sensors.")
                        .size(12.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                    button(
                        text("Open tile catalog")
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                    )
                    .padding([7, 16])
                    .style(theme::btn_primary(t))
                    .on_press(Message::ToggleAddTileCatalog),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .padding(36)
            .width(Length::Fill)
            .center_x(Length::Fill)
            .class(theme::bento_tile_cls(false)),
        );
    } else {
        let mut children = Vec::with_capacity(ws.tiles.len());
        let mut specs = Vec::with_capacity(ws.tiles.len());
        for tile in &ws.tiles {
            let eff_span = tile.span.clamp(1, cols as u8);
            let eff_rows = if tile.rows == 0 {
                if tile.tall { 2 } else { 1 }
            } else {
                tile.rows.clamp(1, 3)
            };
            let mut spec = BentoSpec::new(tile.id.as_str(), eff_span, eff_rows);
            spec.compact_height = tile.kind == OverviewTileKind::Temperatures;
            specs.push(spec);
        }

        // Tiles enter, draw their charts and count up in reading order.
        // Skip duplicate 2D packing + sorting once the entrance stagger/reveal has settled.
        let tile_count = ws.tiles.len();
        let entrance_settled = tile_count == 0
            || (app.motion.stagger(tile_count) >= 0.999
                && app.motion.reveal(tile_count) >= 0.999);
        let ranks = (!entrance_settled).then(|| reading_ranks(&specs, cols));
        for (i, (tile, spec)) in ws.tiles.iter().zip(&specs).enumerate() {
            let rank = ranks.as_ref().map_or(i, |order| order[i]);
            let tile_h = spec.height(row_h, grid_gap);
            children.push(view_overview_tile(app, tile, spec.span, tile_h, rank, t, font));
        }
        let entrance = ranks.into_iter().flatten().map(|r| app.motion.stagger(r + 1)).collect();

        // Hover and resize frames trace the tile's own corner: borderless tiles use the panel
        // radius, the editing frame and the other designs keep 16.
        let tile_radius = if p.square_corners {
            0.0
        } else if t.borderless && !app.edit_tiles_mode {
            theme::panel_radius_for(t)
        } else {
            16.0
        };
        let accent_col = theme::rgb(if p.is_light { p.brass } else { p.brass_hi });

        let bento = BentoGrid::new(
            children,
            specs,
            cols,
            row_h,
            grid_gap,
            app.edit_tiles_mode,
            accent_col,
            p.is_light,
            tile_radius,
            Message::ReorderOverviewTile,
            Message::ResizeOverviewTile,
        )
        .glass(t.glass)
        .entrance(
            entrance,
            tile_rise(app),
            theme::rgba(p.ground, if t.glass { 0.62 } else { 0.85 }),
        );
        page = page.push(bento);
    }

    page.into()
}

// Compact and theater mode replace the entire window, including its preview
// banner. Keep the mode visible even when the user turns off simulated data.
fn preview_hud_status(preview: bool, demo: bool) -> Option<&'static str> {
    preview.then_some(if demo { "Sample data" } else { "Output off" })
}

fn hud_fan_duty(app: &AirglowApp) -> String {
    if native_read_only_fans(app) {
        return "—".into();
    }
    if crate::launch_flags().preview
        && app.snapshot.fan_rpm_source == airglow_core::engine::FanRpmSource::None
    {
        return "—".into();
    }
    format!(
        "{:.0}%",
        shown(app, "fan_duty", app.snapshot.fan_duty as f32)
    )
}

pub(super) fn native_read_only_fans(app: &AirglowApp) -> bool {
    app.snapshot.sensors.native.is_some()
        && app.snapshot.fan_rpm_source != airglow_core::engine::FanRpmSource::Usb
        && !app.snapshot.hid_devices.iter().any(|d| d.online && d.fan_ports > 0)
}

/// Cinematic full-viewport Theater Rig Mode (`Shift+F11` or button on Living Rig tile).
pub fn view_theater_rig<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let eff = &app.snapshot.effective_scene;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;
    let mono = theme::mono_font();

    let active_effect_title: &str = if eff.effect == EffectId::Studio {
        eff.studio_stack.name.as_str()
    } else {
        eff.effect.label()
    };

    let hud_pill = |label: &'static str, val: String, col: u32| {
        if t.glass {
            // Glass HUD: muted label over a light reading; colour only when a part runs hot.
            container(
                row![
                    text(label)
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                    text(val)
                        .size(20)
                        .font(theme::numeral_light(t.design))
                        .color(theme::rgb(col)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 16])
            .style(theme::ambient_pill_style(t))
        } else {
            container(
                row![
                    status_dot(col, 7.0),
                    text(label).size(11).font(font).color(theme::rgb(p.ink_3)),
                    text(val)
                        .size(16)
                        .font(mono)
                        .color(theme::rgb(col)),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding([7, 14])
            .style(theme::ambient_pill_style(t))
        }
    };
    let (cpu_hud, gpu_hud, power_hud, fans_hud) = if t.glass {
        (
            thermal_temp_color(s.cpu_temp, t, p.ink),
            thermal_temp_color(s.gpu_temp, t, p.ink),
            p.ink,
            p.ink,
        )
    } else {
        (
            thermal_temp_color(s.cpu_temp, t, t.data_primary),
            thermal_temp_color(s.gpu_temp, t, t.data_secondary),
            p.brass_hi,
            p.ok,
        )
    };

    // HUD readings count up as theater opens and glide with each sample.
    let power_str = shown_opt(app, "total_power", s.total_power_w)
        .map(|w| format!("{w:.0} W"))
        .unwrap_or_else(|| "—".to_string());
    let cpu_str = sensors::format_temp(shown_opt(app, "cpu_temp", s.cpu_temp), unit);
    let gpu_str = sensors::format_temp(shown_opt(app, "gpu_temp", s.gpu_temp), unit);
    let fans_str = hud_fan_duty(app);
    let preview = preview_hud_status(
        crate::launch_flags().preview,
        app.snapshot.config.settings.demo_mode,
    );
    let mode_label = preview.map_or(Cow::Borrowed("Theater"), |detail| {
        Cow::Owned(format!("Preview · {detail}"))
    });
    let mut theater_brand = row![].spacing(10).align_y(Alignment::Center);
    if t.is_firefly()
        && let Some(moth) = &app.moth_art
    {
        theater_brand = theater_brand.push(
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(34.0))
                .height(Length::Fixed(32.0)),
        );
    }
    theater_brand = theater_brand.push(
        column![
            text(mode_label)
                .size(if t.glass || preview.is_some() { 12 } else { 10 })
                .font(if t.glass && preview.is_none() {
                    ui_medium(t)
                } else {
                    theme::ui_semibold(t.design)
                })
                .color(theme::rgb(if preview.is_some() {
                    t.data_primary
                } else if t.glass {
                    p.ink_3
                } else {
                    p.brass_hi
                })),
            text(truncate_str(active_effect_title, 20))
                .size(if t.glass { 22 } else { 18 })
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
        ]
        .spacing(if t.glass { 0 } else { 1 }),
    );

    let (fullscreen_btn, exit_btn) = if t.glass {
        (
            button(
                row![
                    icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0),
                    text(if app.is_fullscreen {
                        "Exit F11"
                    } else {
                        "Fullscreen"
                    })
                    .size(12)
                    .font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .class(theme::btn_secondary_cls(app.is_fullscreen))
            .on_press(Message::ToggleFullscreen),
            button(
                row![
                    icon_canvas(UiIcon::Close, theme::rgb(t.primary_ink), 11.0),
                    text("Exit theater").size(12).font(ui_medium(t)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 16])
            .style(theme::btn_primary(t))
            .on_press(Message::ToggleTheaterRig),
        )
    } else {
        (
            button(
                text(if app.is_fullscreen {
                    "Exit F11"
                } else {
                    "Fullscreen"
                })
                .size(11.5)
                .font(font),
            )
            .padding([6, 12])
            .class(theme::btn_secondary_cls(app.is_fullscreen))
            .on_press(Message::ToggleFullscreen),
            button(
                text("Exit theater")
                    .size(11.5)
                    .font(theme::ui_semibold(t.design)),
            )
            .padding([6, 14])
            .style(theme::btn_primary(t))
            .on_press(Message::ToggleTheaterRig),
        )
    };

    // Keep the preview indicator and exit controls in view on a short laptop.
    let narrow = app.window_size.width < if t.chapters() { 1240.0 } else { 1110.0 };
    let readings = row![
        hud_pill("CPU", cpu_str, cpu_hud),
        hud_pill("GPU", gpu_str, gpu_hud),
        hud_pill("Power", power_str, power_hud),
        hud_pill("Fans", fans_str, fans_hud),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let top_hud: Element<'a, Message> = if narrow {
        column![
            row![
                theater_brand,
                Space::new().width(Length::Fill),
                fullscreen_btn,
                exit_btn
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            container(readings.wrap().vertical_spacing(4)).center_x(Length::Fill),
        ]
        .spacing(6)
        .into()
    } else {
        row![
            theater_brand,
            Space::new().width(Length::Fill),
            readings,
            Space::new().width(Length::Fill),
            fullscreen_btn,
            exit_btn,
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    };

    let stage = iced::widget::canvas(CaseStageCanvas {
        pc_layout: app.snapshot.config.pc_layout,
        frames: app.stage_frames(),
        zone_overrides: &eff.zone_overrides,
        palette: p,
        accent_override: t.accent_override,
        rig_style: appr.rig_style,
        airflow_lines: appr.airflow_lines,
        spinning_fans: appr.spinning_fans && app.stage_motion(),
        ambient_bloom: appr.ambient_bloom,
        lights_on: eff.on,
        show_labels: false,
        arrange_mode: false,
        selected_zone: None,
        active_effect: eff.effect,
        temp_unit: unit,
        anim_t: if app.stage_motion() { app.anim_t } else { 0.0 },
        fan_duty: app.snapshot.fan_duty,
        cpu_temp: s.cpu_temp,
        gpu_temp: s.gpu_temp,
        ambient_rgb: app.snapshot.average_rgb,
        eyebrow: Some("Theater"),
        animate_lighting: true,
    })
    .width(Length::Fill)
    .height(Length::Fill);
    let stage_el = Element::from(stage).map(Message::Stage);

    let stage_frame = container(stage_el)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(theme::hero_panel_style(t));

    // Bottom floating dock: Brightness + Power + Profiles + Fan curves
    let mut profile_row = row![].spacing(6).align_y(Alignment::Center);
    for preset in app.snapshot.config.presets.iter().take(if t.chapters() { 6 } else { 5 }) {
        let active = app.snapshot.config.active_preset.as_deref() == Some(&preset.id);
        let dot_col = scene_dot_color(preset.effect, &preset.params);
        profile_row = profile_row.push(
            button(
                row![
                    color_dot(dot_col, 8.0),
                    text(truncate_str(&preset.name, 14))
                        .size(11.5)
                        .font(if active {
                            theme::ui_semibold(t.design)
                        } else {
                            font
                        }),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 11])
            .class(theme::card_button_cls(active))
            .on_press(Message::ApplyPreset(preset.id.clone())),
        );
    }

    let mut curve_seg = row![].spacing(2);
    for &(id, lbl, _) in curve_choices(app) {
        let active = app.snapshot.effective_curve == id;
        curve_seg = curve_seg.push(
            button(text(lbl).size(11).font(font))
                .padding([5, 10])
                .style(theme::segmented_item_btn(t, active))
                .on_press(Message::SelectFanCurve(id.to_string())),
        );
    }

    let brightness = row![
        pill_toggle(t, eff.on, Message::TogglePower),
        text("Brightness")
            .size(11.5)
            .font(font)
            .color(theme::rgb(p.ink_3)),
        slider(
            0.0..=100.0,
            app.snapshot.config.scene.brightness as f32,
            |v| Message::SetBrightness(v.round() as u8),
        )
        .style(theme::slider_style(t))
        .width(if narrow {
            Length::Fill
        } else {
            Length::Fixed(160.0)
        }),
        text(format!("{}%", app.snapshot.config.scene.brightness))
            .size(12)
            .font(mono)
            .color(theme::rgb(p.ink_2))
            .width(Length::Fixed(36.0)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let curves = container(curve_seg)
        .padding(2)
        .style(theme::segmented_rail_style(t));
    let controls: Element<'a, Message> = if t.chapters() && app.window_size.width < 525.0 {
        column![brightness.width(Length::Fill),
            container(curves).center_x(Length::Fill),
            container(profile_row.wrap().vertical_spacing(4)).center_x(Length::Fill),
        ].spacing(5).into()
    } else if narrow {
        column![
            row![brightness.width(Length::Fill), curves]
                .spacing(12)
                .align_y(Alignment::Center),
            container(profile_row.wrap().vertical_spacing(6)).center_x(Length::Fill),
        ]
        .spacing(8)
        .into()
    } else {
        row![
            brightness,
            Space::new().width(Length::Fill),
            profile_row,
            Space::new().width(Length::Fill),
            curves,
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    };
    let bottom_dock = container(controls)
        .padding([10, 16])
        .width(Length::Fill)
        .style(theme::panel_style(t));

    if t.chapters() && app.window_size.height < 550.0 {
        let theater = column![top_hud,stage_frame.height(230.0),bottom_dock]
            .spacing(10).width(Length::Fill);
        return theme::styled_scrollable(container(theater).padding([10,14])
            .width(Length::Fill),t).height(Length::Fill).into();
    }
    container(
        column![top_hud, stage_frame, bottom_dock]
            .spacing(14)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .padding([16, 22])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::window_ground_style(t))
    .into()
}

/// Compact 430×410 Desktop Companion Mini-Mode widget (ideal for a second monitor while gaming).
pub fn view_compact_companion<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let eff = &app.snapshot.effective_scene;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;
    let mono = theme::mono_font();
    let power_on = eff.on;

    // Readings count up as the mini window opens and glide with each sample.
    let cpu_str = sensors::format_temp(shown_opt(app, "cpu_temp", s.cpu_temp), unit);
    let gpu_str = sensors::format_temp(shown_opt(app, "gpu_temp", s.gpu_temp), unit);
    // Glass keeps the readings in ink and only colours a part that runs hot.
    let cpu_col = thermal_temp_color(
        s.cpu_temp,
        t,
        if t.glass { p.ink } else { t.data_primary },
    );
    let gpu_col = thermal_temp_color(
        s.gpu_temp,
        t,
        if t.glass { p.ink } else { t.data_secondary },
    );
    let (lbl_sz, val_sz) = if t.glass { (10.5, 11.5) } else { (9.5, 11.0) };

    let temp_pill = container(
        row![
            text("CPU").size(lbl_sz).font(font).color(theme::rgb(p.ink_3)),
            text(cpu_str).size(val_sz).font(mono).color(theme::rgb(cpu_col)),
            Space::new().width(5),
            text("GPU").size(lbl_sz).font(font).color(theme::rgb(p.ink_3)),
            text(gpu_str).size(val_sz).font(mono).color(theme::rgb(gpu_col)),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding(if t.glass { [5, 10] } else { [4, 8] })
    .style(theme::ambient_pill_style(t));

    let expand_glyph: Element<'a, Message> = if t.glass {
        icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0)
    } else {
        text("⤢").size(13).font(font).into()
    };
    let expand_btn = button(
        container(expand_glyph)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .class(theme::pill_action_cls(false))
    .on_press(Message::ToggleCompactMode);

    let power_glyph: Element<'a, Message> = if t.glass {
        icon_canvas(
            UiIcon::Power,
            theme::rgb(if power_on { t.primary_ink } else { p.ink_2 }),
            13.0,
        )
    } else {
        text(if power_on { "⏻" } else { "○" }).size(13).font(font).into()
    };
    let power_btn = button(
        container(power_glyph)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .padding(0)
    .class(theme::power_circle_cls(power_on))
    .on_press(Message::TogglePower);

    let mut compact_hdr_row = row![].spacing(7).align_y(Alignment::Center);
    if t.chapters() {
        compact_hdr_row = compact_hdr_row.push(
            image(crate::chapters::wordmark()).width(72.0).height(28.0)
                .content_fit(ContentFit::Contain),
        );
    } else if t.is_firefly()
        && let Some(moth) = &app.moth_art
    {
        compact_hdr_row = compact_hdr_row.push(
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(30.0))
                .height(Length::Fixed(28.0)),
        );
    } else {
        compact_hdr_row = compact_hdr_row.push(
            container(
                iced::widget::canvas(crate::canvas_widgets::BrandMarkCanvas {
                    palette: p,
                    accent_override: t.accent_override,
                })
                .width(Length::Fixed(18.0))
                .height(Length::Fixed(18.0)),
            )
            .padding(4)
            .style(theme::brand_badge_style(t)),
        );
    }
    let compact_brand: Element<'a, Message> = match preview_hud_status(
        crate::launch_flags().preview,
        app.snapshot.config.settings.demo_mode,
    ) {
        Some(detail) => column![
            text("Preview")
                .size(14)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.data_primary)),
            text(detail).size(11).font(font).color(theme::rgb(p.ink_2)),
        ]
        .into(),
        None if t.chapters() => Space::new().into(),
        None => text("Airglow")
            .size(16)
            .font(theme::display_semibold(t.design))
            .color(theme::rgb(p.ink))
            .into(),
    };
    let header_fg = container(
        compact_hdr_row
            .push(compact_brand)
            .push(Space::new().width(Length::Fill))
            .push(temp_pill)
            .push(expand_btn)
            .push(power_btn),
    )
    .padding([6, 12])
    .width(Length::Fill)
    .height(Length::Fill);

    let top_header: Element<'a, Message> = if t.chapters() {
        container(header_fg).width(Length::Fill).height(50.0).into()
    } else if t.is_firefly() {
        let mut header_layers: Vec<Element<'a, Message>> = Vec::with_capacity(4);
        if let Some(dusk) = &app.dusk_art {
            header_layers.push(
                image(dusk)
                    .content_fit(ContentFit::Cover)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into(),
            );
        }
        header_layers.push(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::hero_scrim_style(t))
                .into(),
        );
        header_layers.push(
            iced::widget::canvas(FireflyParticlesCanvas {
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                enabled: appr.firefly_particles,
                show_lantern_aura: false,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        );
        header_layers.push(header_fg.into());
        container(
            stack(header_layers)
                .width(Length::Fill)
                .height(Length::Fixed(50.0)),
        )
        .width(Length::Fill)
        .clip(true)
        .into()
    } else {
        container(header_fg)
            .width(Length::Fill)
            .height(Length::Fixed(50.0))
            .style(glass_or(
                t,
                glass_plate(theme::glass_shade(0.30), 0.0, 0.0),
                theme::appbar_style(t),
            ))
            .into()
    };

    let glow_line = iced::widget::canvas(crate::canvas_widgets::HeaderGlowCanvas {
        palette: p,
        accent_override: t.accent_override,
        ambient_rgb: app.snapshot.average_rgb,
        lights_on: power_on,
        anim_t: app.anim_t,
        animated: true,
    })
    .width(Length::Fill)
    .height(Length::Fixed(2.0));

    // Compact Live Living Rig preview + Brightness slider
    let stage = iced::widget::canvas(CaseStageCanvas {
        pc_layout: app.snapshot.config.pc_layout,
        frames: app.stage_frames(),
        zone_overrides: &eff.zone_overrides,
        palette: p,
        accent_override: t.accent_override,
        rig_style: appr.rig_style,
        airflow_lines: appr.airflow_lines,
        spinning_fans: appr.spinning_fans && app.stage_motion(),
        ambient_bloom: appr.ambient_bloom,
        lights_on: eff.on,
        show_labels: false,
        arrange_mode: false,
        selected_zone: None,
        active_effect: eff.effect,
        temp_unit: unit,
        anim_t: if app.stage_motion() { app.anim_t } else { 0.0 },
        fan_duty: app.snapshot.fan_duty,
        cpu_temp: s.cpu_temp,
        gpu_temp: s.gpu_temp,
        ambient_rgb: app.snapshot.average_rgb,
        eyebrow: Some("Living rig"),
        animate_lighting: true,
    })
    .width(Length::Fill)
    .height(Length::Fixed(if t.chapters() { (app.window_size.height-250.0).clamp(110.0,590.0) } else {148.0}));
    let stage_el = Element::from(stage).map(Message::Stage);

    let active_effect_title: &str = if eff.effect == EffectId::Studio {
        eff.studio_stack.name.as_str()
    } else {
        eff.effect.label()
    };

    let rig_card = container(
        column![
            container(stage_el)
                .clip(true)
                .style(move |_| iced::widget::container::Style {
                    border: iced::Border {
                        radius: iced::border::Radius::from(if p.square_corners { 0.0 } else { 10.0 }),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            row![
                text(truncate_str(active_effect_title, 16))
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        ui_medium(t)
                    } else {
                        theme::display_semibold(t.design)
                    })
                    .color(theme::rgb(p.ink)),
                Space::new().width(8),
                slider(
                    0.0..=100.0,
                    app.snapshot.config.scene.brightness as f32,
                    |v| Message::SetBrightness(v.round() as u8)
                )
                .style(theme::slider_style(t))
                .width(Length::Fill),
                text(format!("{}%", app.snapshot.config.scene.brightness))
                    .size(11)
                    .font(mono)
                    .color(theme::rgb(p.ink_2))
                    .width(Length::Fixed(32.0)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(7),
    )
    .padding(9)
    .width(Length::Fill)
    .style(theme::panel_style(t));

    // 5 one-click Profile chips (tight horizontal padding so "Meteor watch" fits cleanly)
    let mut profile_chips = row![].spacing(5);
    for preset in app.snapshot.config.presets.iter().take(if t.chapters() { 6 } else { 5 }) {
        let active = app.snapshot.config.active_preset.as_deref() == Some(&preset.id);
        let dot_col = scene_dot_color(preset.effect, &preset.params);
        let short_name = truncate_str(&preset.name, if t.chapters() { 11 } else { 13 });
        profile_chips = profile_chips.push(
            button(
                column![
                    color_dot(dot_col, 7.5),
                    text(short_name)
                        .size(if t.glass { 10.5 } else { 10.0 })
                        .font(if active {
                            if t.glass {
                                ui_medium(t)
                            } else {
                                theme::ui_semibold(t.design)
                            }
                        } else {
                            font
                        })
                        .color(theme::rgb(if t.glass {
                            if active { p.ink } else { p.ink_2 }
                        } else if active {
                            p.brass_hi
                        } else {
                            p.ink_2
                        })),
                ]
                .spacing(4)
                .align_x(Alignment::Center)
                .width(Length::Fill),
            )
            .padding([6, 2])
            .width(Length::Fill)
            .class(theme::card_button_cls(active))
            .on_press(Message::ApplyPreset(preset.id.clone())),
        );
    }

    // Quick Fan Curve rail + Sleep timer pill
    let mut curve_seg = row![].spacing(2);
    for &(id, label, _) in curve_choices(app) {
        let active = app.snapshot.effective_curve == id;
        curve_seg = curve_seg.push(
            button(container(text(label).size(10.5).font(font)).center_x(Length::Fill))
                .padding([4, 6])
                .width(Length::Fill)
                .style(theme::segmented_item_btn(t, active))
                .on_press(Message::SelectFanCurve(id.to_string())),
        );
    }

    let sleep_active = app.snapshot.sleep_timer_remaining_s.is_some();
    let bottom_bar = container(
        row![
            text(hud_fan_duty(app))
            .size(11.5)
            .font(mono)
            .color(theme::rgb(if t.glass { p.ink_2 } else { t.data_primary }))
            .width(Length::Fixed(32.0)),
            container(curve_seg)
                .padding(2)
                .width(Length::Fill)
                .style(theme::segmented_rail_style(t)),
            button(
                text(sleep_pill_label(app.snapshot.sleep_timer_remaining_s))
                    .size(10.5)
                    .font(if sleep_active { mono } else { font }),
            )
            .padding([5, 9])
            .class(theme::pill_action_cls(sleep_active))
            .on_press(Message::CycleSleepTimer),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 9])
    .width(Length::Fill)
    .style(theme::panel_style(t));

    // Sleek 1-line compact telemetry & quick-command footer
    let active_zones = app.snapshot.frames.iter().filter(|f| f.enabled).count();
    let total_leds: usize = app
        .snapshot
        .frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();
    let power_str = shown_opt(app, "total_power", s.total_power_w)
        .map(|w| format!("{w:.0} W"))
        .unwrap_or_else(|| "—".to_string());

    let compact_footer = container(
        row![
            status_dot(if !app.engine_dead && s.has_live_sensors() && !s.thermal_incomplete() { p.ok } else { p.warm }, 6.5),
            text(format!("Power {power_str}"))
                .size(10.5)
                .font(mono)
                .color(theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi })),
            text("·").size(10.5).font(font).color(theme::rgb(p.ink_3)),
            text(format!("{active_zones} zones · {total_leds} LEDs"))
                .size(10.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            button(text("Ctrl+K").size(10).font(mono))
            .padding([3, 8])
            .class(theme::shortcut_badge_cls(app.palette_open))
            .on_press(Message::ToggleCommandPalette),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(if t.glass { [6, 12] } else { [5, 10] })
    .width(Length::Fill)
    .style(glass_or(
        t,
        glass_plate(theme::glass_fill(0.045), 0.08, 12.0),
        theme::activity_strip_style(t),
    ));

    let mut body_col = column![]
        .spacing(if t.glass { 8 } else { 7 })
        .width(Length::Fill);
    if let Some(dead) = view_engine_dead_banner(app, t, font) {
        body_col = body_col.push(dead);
    }
    let body = container(
        body_col
            .push(rig_card)
            .push(profile_chips)
            .push(bottom_bar)
            .push(compact_footer),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .height(Length::Fill);

    container(column![top_header, glow_line, body].spacing(0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::window_ground_style(t))
        .into()
}

/// Crisp 1px opaque surface hairline divider for Studio sections.
fn studio_hairline<'a>(t: DesignTokens) -> Element<'a, Message> {
    let color = if t.glass {
        // A light seam in the glass instead of an opaque grey rule.
        theme::glass_fill(0.08)
    } else if t.design == airglow_core::config::DesignId::Contrast {
        theme::rgb(t.p.line)
    } else {
        theme::surface_hairline(
            theme::card_surface_mid(t),
            t.p.is_light,
            if t.p.is_light { 0.14 } else { 0.10 },
        )
    };
    rule_line(color, true)
}

/// Tactile pill-badged slider with semantic mono readout chip for Studio controls.
#[allow(clippy::too_many_arguments)]
fn studio_pill_slider<'a>(
    t: DesignTokens,
    label: &'a str,
    value_label: String,
    min: u16,
    max: u16,
    value: u16,
    accent: Option<u32>,
    on_change: impl Fn(u16) -> Message + 'a,
) -> Element<'a, Message> {
    let p = t.p;
    // Glass: plain label and an aligned figure; the slider fill is the only accent.
    let value_el: Element<'a, Message> = if t.glass {
        text(value_label)
            .size(12)
            .font(theme::mono_font())
            .color(theme::rgb(p.ink_2))
            .into()
    } else {
        container(text(value_label).size(11).font(theme::mono_font()))
            .padding([2, 9])
            .class(theme::chip_cls(Some(accent.unwrap_or(p.brass))))
            .into()
    };
    column![
        row![
            text(label)
                .size(if t.glass { 12.5 } else { 12.0 })
                .font(if t.glass {
                    theme::ui_font(t.design)
                } else {
                    theme::ui_semibold(t.design)
                })
                .color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
            value_el,
        ]
        .align_y(Alignment::Center),
        slider(min as f32..=max as f32, value as f32, move |v| {
            on_change(v.round() as u16)
        })
        .style(theme::slider_style(t)),
    ]
    .spacing(if t.glass { 8 } else { 5 })
    .width(Length::Fill)
    .into()
}

/// Studio section heading: Geist Medium, sentence case. Glass reads one size up so the
/// inspector has a clear rhythm; other designs keep their small caption labels.
fn studio_caption<'a>(label: &'a str, t: DesignTokens) -> iced::widget::Text<'a> {
    if t.glass {
        text(label)
            .size(12.5)
            .font(ui_medium(t))
            .color(theme::rgb(t.p.ink_2))
    } else {
        text(label)
            .size(10)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink_3))
    }
}

/// Full-height widescreen Studio Layer Mode workbench (`Length::Fill` width & height,
/// 3 fluid columns: Unified Layers/Library Rail | Hero Live Rig + EQ + Palette Strip | Layer Inspector).
pub fn view_studio<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;
    let stack_cfg = &app.snapshot.config.scene.studio_stack;
    let connected = !crate::launch_flags().preview
        && !app.snapshot.using_sample_zones
        && has_rgb_controller(app);
    let selected = app.snapshot.config.scene.effect == EffectId::Studio
        && app.snapshot.effective_scene.effect == EffectId::Studio;
    let powered = app.snapshot.effective_scene.on;
    let accent_ink = if p.is_light { p.brass } else { p.brass_hi };
    // Glass: chrome icons stay neutral; the accent is kept for the live action and sliders.
    let chrome_icon = if t.glass { p.ink_2 } else { accent_ink };
    // Glass panels share one neutral frost instead of three different tints.
    let panel_tint = |legacy: u32| if t.glass { None } else { Some(legacy) };
    let medium_or_semibold = if t.glass {
        ui_medium(t)
    } else {
        theme::ui_semibold(t.design)
    };

    // Width breakpoints for the three columns (the side rails are 4/14 of the content each).
    let win_w = app.window_size.width;
    // The roomier glass header only where the bar has the width for it.
    let roomy_bar = t.glass && win_w >= 1300.0;
    // Below this content width the header bar cannot fit every label on one line: "Surprise
    // me" collapses to its icon so the primary action keeps its single line.
    let content_w = win_w
        - if crate::shell::rail_mode(app) {
            crate::shell::RAIL_W
        } else {
            crate::shell::SIDEBAR_W
        };
    let compact_bar = content_w < 980.0;
    let stacked_studio = t.chapters() && content_w < 960.0;
    // Add-layer chips per row, so "+ Breathing" never breaks across two lines.
    let chip_cols: usize = if win_w >= 1580.0 {
        4
    } else if win_w >= 1280.0 {
        3
    } else {
        2
    };
    // Below this the inspector is too narrow for the wheel and swatches side by side.
    let stack_colour_picker = win_w < 1560.0;

    let can_undo = !app.studio_undo.is_empty();
    let can_redo = !app.studio_redo.is_empty();

    let scene_title = if stack_cfg.name.trim().is_empty() {
        "Studio"
    } else {
        stack_cfg.name.as_str()
    };

    let mut speed_mult_row = row![].spacing(2);
    for (mult, label) in [(0.5_f32, "0.5×"), (1.0_f32, "1×"), (2.0_f32, "2×")] {
        let active = (app.snapshot.studio_speed_mult - mult).abs() < 0.05;
        speed_mult_row = speed_mult_row.push(
            button(text(label).size(11).font(font))
                .padding([5, 10])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SetStudioSpeedMult(mult)),
        );
    }

    let undo_btn = if can_undo {
        button(
            row![
                icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 12.0),
                text("Undo").size(12).font(font),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(theme::btn_ghost_cls(false))
        .on_press(Message::StudioUndo)
    } else {
        button(
            row![
                icon_canvas(UiIcon::Reset, theme::rgb(p.ink_3), 12.0),
                text("Undo").size(12).font(font).color(theme::rgb(p.ink_3)),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(theme::btn_ghost_cls(false))
    };

    let redo_btn = if can_redo {
        button(text("Redo").size(12).font(font))
            .padding([5, 11])
            .class(theme::btn_ghost_cls(false))
            .on_press(Message::StudioRedo)
    } else {
        button(text("Redo").size(12).font(font).color(theme::rgb(p.ink_3)))
            .padding([5, 11])
            .class(theme::btn_ghost_cls(false))
    };

    let bar_items = row![
        row![
            icon_canvas(UiIcon::Studio, theme::rgb(chrome_icon), 17.5),
            text(truncate_str(scene_title, if compact_bar { 18 } else { 28 }))
                .size(if roomy_bar { 20 } else { 18 })
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
        ]
        .spacing(if roomy_bar { 10 } else { 9 })
        .align_y(Alignment::Center),
        Space::new().width(if roomy_bar { 8 } else { 6 }),
        undo_btn,
        redo_btn,
        if compact_bar {
            button(
                container(icon_canvas(UiIcon::Sparkle, theme::rgb(chrome_icon), 13.0))
                    .center_x(Length::Fixed(16.0))
                    .center_y(Length::Fixed(16.0)),
            )
            .padding([6, 9])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::StudioSurpriseMe)
        } else {
            button(
                row![
                    icon_canvas(UiIcon::Sparkle, theme::rgb(chrome_icon), 13.0),
                    text("Surprise me").size(12).font(medium_or_semibold),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::StudioSurpriseMe)
        },
        Space::new().width(Length::Fill),
        row![
            pill_toggle(
                t,
                app.snapshot.studio_test_beat,
                Message::ToggleStudioTestBeat(!app.snapshot.studio_test_beat),
            ),
            text("Test beat")
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_2)),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
        button(
            text(if app.snapshot.studio_paused {
                "Play"
            } else {
                "Pause"
            })
            .size(12)
            .font(medium_or_semibold),
        )
        .padding([6, 13])
        .class(theme::btn_ghost_cls(app.snapshot.studio_paused))
        .on_press(Message::ToggleStudioPaused),
        container(speed_mult_row)
            .padding(2)
            .style(theme::segmented_track_style(t)),
        button(
            row![
                icon_canvas(
                    if selected {
                        UiIcon::Check
                    } else {
                        UiIcon::Lighting
                    },
                    theme::rgb(t.primary_ink),
                    13.5,
                ),
                text(if selected {
                    "Studio selected"
                } else if connected && powered {
                    "Apply Studio"
                } else {
                    "Select Studio"
                })
                .size(12)
                .font(medium_or_semibold)
                .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 15])
        .style(theme::btn_primary(t))
        .on_press_maybe((!selected).then_some(Message::SelectEffect(EffectId::Studio))),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let bar_items: Element<'a, Message> = if stacked_studio {
        bar_items.wrap().vertical_spacing(8).into()
    } else {
        bar_items.into()
    };
    let top_bar = theme::shadow_wrap(
        container(bar_items)
        .padding(if t.glass { [12, 16] } else { [10, 16] })
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(panel_tint(p.brass), false)),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill);

    // -----------------------------------------------------------------------
    // 1. UNIFIED CALM LEFT RAIL (`FillPortion(4)`)
    // -----------------------------------------------------------------------
    let left_tab = app.studio_left_tab.min(1);
    let switcher = container(
        row![
            button(
                text(format!("Layers ({})", stack_cfg.layers.len()))
                    .size(12)
                    .font(theme::ui_semibold(t.design))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(left_tab == 0))
            .on_press(Message::SetStudioLeftTab(0)),
            button(
                text(format!("Library ({})", app.snapshot.config.studio_effects.len()))
                    .size(12)
                    .font(theme::ui_semibold(t.design))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(left_tab == 1))
            .on_press(Message::SetStudioLeftTab(1)),
        ]
        .spacing(3),
    )
    .padding(3)
    .width(Length::Fill)
    .style(theme::segmented_track_style(t));

    let effective_selected_id = app
        .selected_layer
        .and_then(|id| {
            stack_cfg
                .layers
                .iter()
                .find(|l| l.id == id)
                .map(|l| l.id)
        })
        .or_else(|| stack_cfg.layers.first().map(|l| l.id));

    let left_body: Element<'_, Message> = if left_tab == 0 {
        let layer_count = stack_cfg.layers.len();
        let mut layer_cards_vec: Vec<Element<'_, Message>> = Vec::with_capacity(layer_count);

        for (idx, layer) in stack_cfg.layers.iter().enumerate() {
            let selected = effective_selected_id == Some(layer.id);

            let meta = if layer.react > 0 {
                format!(
                    "{}% · {} · ♪{}%",
                    layer.opacity,
                    layer.blend.label(),
                    layer.react
                )
            } else {
                format!("{}% · {}", layer.opacity, layer.blend.label())
            };

            let main_row = row![
                button(
                    row![
                        color_dot(layer.color, 10.5),
                        column![
                            text(layer.kind.label())
                                .size(if t.glass { 13.0 } else { 12.5 })
                                .font(medium_or_semibold)
                                .color(theme::rgb(if layer.enabled { p.ink } else { p.ink_3 })),
                            text(meta)
                                .size(if t.glass { 11.5 } else { 10.5 })
                                .font(if t.glass { font } else { theme::mono_font() })
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(2),
                        Space::new().width(Length::Fill),
                    ]
                    .spacing(if t.glass { 10 } else { 9 })
                    .align_y(Alignment::Center),
                )
                .padding(0)
                .width(Length::Fill)
                .style(theme::btn_frameless(t))
                .on_press(Message::SelectLayer(layer.id)),
                button(
                    text(if layer.enabled { "On" } else { "Off" })
                        .size(if t.glass { 11.5 } else { 10.5 })
                        .font(medium_or_semibold),
                )
                .padding([4, 10])
                .class(quiet_toggle_cls(layer.enabled))
                .on_press(Message::ToggleLayerEnabled(layer.id)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let card_inner: Element<'_, Message> = if selected {
                let can_up = idx > 0;
                let can_down = idx + 1 < layer_count;
                let up_btn = if can_up {
                    button(icon_canvas(UiIcon::ArrowUp, theme::rgb(p.ink_2), 11.0))
                        .padding([4, 9])
                        .class(theme::btn_ghost_cls(false))
                        .on_press(Message::MoveLayer(layer.id, true))
                } else {
                    button(icon_canvas(UiIcon::ArrowUp, theme::rgb(p.ink_3), 11.0))
                        .padding([4, 9])
                        .class(theme::btn_ghost_cls(false))
                };
                let down_btn = if can_down {
                    button(icon_canvas(UiIcon::ArrowDown, theme::rgb(p.ink_2), 11.0))
                        .padding([4, 9])
                        .class(theme::btn_ghost_cls(false))
                        .on_press(Message::MoveLayer(layer.id, false))
                } else {
                    button(icon_canvas(UiIcon::ArrowDown, theme::rgb(p.ink_3), 11.0))
                        .padding([4, 9])
                        .class(theme::btn_ghost_cls(false))
                };
                let del_btn = button(icon_canvas(UiIcon::Close, theme::rgb(p.hot), 11.0))
                    .padding([4, 9])
                    .class(theme::btn_ghost_cls(false))
                    .on_press(Message::RemoveLayer(layer.id));

                // The hint takes the leftover width (and wraps when narrow) so the move and
                // delete buttons always stay visible.
                let action_strip = row![
                    text("Lower layers draw last")
                        .size(if t.glass { 11.5 } else { 10.0 })
                        .font(font)
                        .color(theme::rgb(p.ink_3))
                        .width(Length::Fill),
                    up_btn,
                    down_btn,
                    del_btn,
                ]
                .spacing(5)
                .align_y(Alignment::Center);

                column![main_row, studio_hairline(t), action_strip]
                    .spacing(if t.glass { 8 } else { 7 })
                    .into()
            } else {
                main_row.into()
            };

            layer_cards_vec.push(
                container(card_inner)
                    .padding(if t.glass { [10, 12] } else { [8, 11] })
                    .width(Length::Fill)
                    .class(glass_row_frame_cls(selected))
                    .into(),
            );
        }
        let mut layer_cards =
            Column::with_children(layer_cards_vec).spacing(if t.glass { 8 } else { 7 });

        if stack_cfg.layers.is_empty() {
            layer_cards = layer_cards.push(
                container(
                    text("No layers yet. Pick a visual or music layer below.")
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                )
                .padding([18, 8])
                .center_x(Length::Fill),
            );
        }

        const fn studio_add_layer_label(kind: LayerKind) -> &'static str {
            match kind {
                LayerKind::Gradient => "+ Gradient",
                LayerKind::Plasma => "+ Plasma",
                LayerKind::Sparkles => "+ Sparkles",
                LayerKind::Comet => "+ Comet",
                LayerKind::Chase => "+ Chase",
                LayerKind::Scanner => "+ Scanner",
                LayerKind::Wave => "+ Wave",
                LayerKind::Rainbow => "+ Rainbow",
                LayerKind::Solid => "+ Solid",
                LayerKind::Breathing => "+ Breathing",
                LayerKind::Beat => "+ Beat",
                LayerKind::Spectrum => "+ Spectrum",
                LayerKind::Bass => "+ Bass",
            }
        }
        let layers_full = layer_count >= airglow_core::config::MAX_PRESET_STUDIO_LAYERS;
        let add_chip_row = |kinds: &[LayerKind], pad_cols: usize| {
            let mut r = row![].spacing(5);
            for &kind in kinds {
                r = r.push(
                    button(
                        container(
                            text(studio_add_layer_label(kind))
                                .size(if t.glass { 11.5 } else { 10.5 })
                                .font(font),
                        )
                        .center_x(Length::Fill),
                    )
                    .padding([5, 6])
                    .width(Length::Fill)
                    .class(theme::btn_ghost_cls(false))
                    .on_press_maybe((!layers_full).then_some(Message::AddLayer(kind))),
                );
            }
            for _ in 0..pad_cols {
                r = r.push(Space::new().width(Length::Fill));
            }
            r
        };

        let chip_row_gap = if t.glass { 4 } else { 5 };
        let add_chip_grid = |kinds: &[LayerKind], cols: usize| {
            let mut grid = column![].spacing(chip_row_gap);
            for chunk in kinds.chunks(cols) {
                grid = grid.push(add_chip_row(chunk, cols - chunk.len()));
            }
            grid
        };

        let add_visual = add_chip_grid(
            &[
                LayerKind::Gradient,
                LayerKind::Plasma,
                LayerKind::Sparkles,
                LayerKind::Comet,
                LayerKind::Chase,
                LayerKind::Scanner,
                LayerKind::Wave,
                LayerKind::Rainbow,
                LayerKind::Solid,
                LayerKind::Breathing,
            ],
            chip_cols,
        );
        let add_music = add_chip_grid(
            &[LayerKind::Beat, LayerKind::Spectrum, LayerKind::Bass],
            chip_cols.min(3),
        );

        column![
            theme::styled_scrollable(
                container(layer_cards)
                    .padding(Padding {
                        top: 0.0,
                        right: 10.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
            studio_hairline(t),
            column![
                studio_caption(
                    if layers_full {
                        "Layer limit reached"
                    } else {
                        "Visual"
                    },
                    t
                ),
                add_visual,
                Space::new().height(if t.glass { 6 } else { 2 }),
                if t.glass {
                    studio_caption("Music", t)
                } else {
                    text("Music")
                        .size(10)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(if p.is_light { p.brass } else { t.pink_rose }))
                },
                add_music,
            ]
            .spacing(chip_row_gap),
        ]
        .spacing(10)
        .height(Length::Fill)
        .into()
    } else {
        let full = app.snapshot.config.studio_library_full();
        let target = app
            .snapshot
            .config
            .studio_save_target(&app.studio_save_name);
        let updating = matches!(target, Ok(Some(_)));
        let mut saved_list = column![].spacing(7);
        for saved in &app.snapshot.config.studio_effects {
            let active = app.snapshot.config.scene.active_studio_effect.as_deref()
                == Some(saved.id.as_str());
            let dot_a = saved
                .stack
                .layers
                .first()
                .map(|l| l.color)
                .unwrap_or([165, 222, 206]);
            let dot_b = saved
                .stack
                .layers
                .get(1)
                .map(|l| l.color)
                .or_else(|| saved.stack.layers.first().map(|l| l.secondary))
                .unwrap_or([244, 143, 177]);

            saved_list = saved_list.push(
                container(
                    row![
                        button(
                            row![
                                row![color_dot(dot_a, 8.5), color_dot(dot_b, 8.5)]
                                    .spacing(3)
                                    .align_y(Alignment::Center),
                                text(&saved.name)
                                    .size(if t.glass { 13.0 } else { 12.5 })
                                    .font(if active {
                                        medium_or_semibold
                                    } else {
                                        font
                                    })
                                    .color(theme::rgb(p.ink)),
                                Space::new().width(Length::Fill),
                                container(
                                    text(format!("{}L", saved.stack.layers.len()))
                                        .size(if t.glass { 11.0 } else { 10.0 })
                                        .font(theme::mono_font())
                                        .color(theme::rgb(if t.glass { p.ink_3 } else { p.ink_2 })),
                                )
                                .padding([2, 7])
                                .style(glass_or(
                                    t,
                                    glass_plate(iced::Color::TRANSPARENT, 0.0, 6.0),
                                    theme::chip_style(t, None),
                                )),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                        .padding(0)
                        .width(Length::Fill)
                        .style(theme::btn_frameless(t))
                        .on_press(Message::LoadStudioEffect(saved.id.clone())),
                        button(text("Dup").size(if t.glass { 11.5 } else { 10.5 }).font(font))
                            .padding([4, 9])
                            .class(theme::btn_ghost_cls(false))
                            .on_press_maybe((!full).then(|| Message::DuplicateStudioEffect(saved.id.clone()))),
                        button(icon_canvas(UiIcon::Close, theme::rgb(p.hot), 11.0))
                            .padding([4, 8])
                            .class(theme::btn_ghost_cls(false))
                            .on_press(Message::DeleteStudioEffect(saved.id.clone())),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding(if t.glass { [10, 12] } else { [8, 11] })
                .width(Length::Fill)
                .class(glass_row_frame_cls(active)),
            );
        }

        let save = button(
            text(if updating { "Update" } else { "Save" })
                .size(12)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([7, 11])
        .style(move |th, st| {
            if target.is_ok() {
                theme::btn_primary(t)(th, st)
            } else {
                theme::btn_secondary(t, false)(th, st)
            }
        })
        .on_press_maybe(
            target
                .ok()
                .map(|replace| Message::SaveStudioEffect(replace.map(str::to_owned))),
        );
        let input = views_palette::watch_text_input(
            text_input("Effect name", &app.studio_save_name)
                .size(12.5)
                .padding(7)
                .style(theme::text_input_style(t))
                .on_input(Message::StudioSaveNameChanged)
                // Enter can create a new entry. Updating an existing effect
                // requires the explicit Update button for that loaded ID.
                .on_submit_maybe(
                    matches!(target, Ok(None)).then_some(Message::SaveStudioEffect(None)),
                )
                .width(Length::Fill),
        );
        let mut form = column![
            text(if full {
                "Library full"
            } else {
                "Save this look"
            })
            .size(13.5)
            .font(medium_or_semibold)
            .color(theme::rgb(t.p.ink)),
            row![input, save].spacing(6).align_y(Alignment::Center),
        ]
        .spacing(6);
        let hint = match target {
            Err(_) if full && app.studio_save_name.trim().is_empty() => Some((
                "Load an effect to update it or remove one to make space.",
                p.warm,
            )),
            Err(reason) if !app.studio_save_name.trim().is_empty() => Some((reason, p.warm)),
            Ok(Some(_)) if full => Some(("Update replaces the loaded effect.", p.ink_2)),
            Ok(Some(_)) => Some(("Enter a new name to save a copy.", p.ink_2)),
            _ => None,
        };
        if let Some((note, tint)) = hint {
            form = form.push(text(note).size(12).font(font).color(theme::rgb(tint)));
        }
        column![
            form,
            studio_hairline(t),
            theme::styled_scrollable(
                container(saved_list)
                    .padding(Padding {
                        top: 0.0,
                        right: 10.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
        ]
        .spacing(10)
        .height(Length::Fill)
        .into()
    };

    let left_panel = theme::shadow_wrap(
        container(
            column![switcher, left_body]
                .spacing(12)
                .height(Length::Fill),
        )
        .padding(t.pad(if t.glass { 16 } else { 14 }))
        .width(Length::Fill)
        .height(Length::Fill)
        .class(theme::rich_instrument_card_cls(panel_tint(t.data_secondary),
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::FillPortion(4))
    .height(Length::Fill);

    // -----------------------------------------------------------------------
    // 2. HERO CENTER STAGE (`FillPortion(6)`)
    // -----------------------------------------------------------------------
    let preview_frames = if !app.snapshot.studio_preview_frames.is_empty()
        && app.snapshot.effective_scene.effect != EffectId::Studio
    {
        app.snapshot.studio_preview_frames.as_slice()
    } else {
        app.snapshot.frames.as_slice()
    };
    let active_zones = preview_frames.iter().filter(|f| f.enabled).count();
    let total_leds: usize = preview_frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();
    let stage = iced::widget::canvas(CaseStageCanvas {
        pc_layout: app.snapshot.config.pc_layout,
        frames: preview_frames,
        zone_overrides: &app.snapshot.config.scene.zone_overrides,
        palette: p,
        accent_override: t.accent_override,
        rig_style: appr.rig_style,
        airflow_lines: appr.airflow_lines,
        spinning_fans: appr.spinning_fans && app.stage_motion(),
        ambient_bloom: appr.ambient_bloom,
        lights_on: true,
        show_labels: false,
        arrange_mode: false,
        selected_zone: None,
        active_effect: EffectId::Studio,
        temp_unit: unit,
        anim_t: if app.stage_motion() { app.anim_t } else { 0.0 },
        fan_duty: app.snapshot.fan_duty,
        cpu_temp: app.snapshot.sensors.cpu_temp,
        gpu_temp: app.snapshot.sensors.gpu_temp,
        ambient_rgb: app.snapshot.average_rgb,
        eyebrow: Some(if app.snapshot.studio_paused {
            "Paused preview"
        } else {
            "Studio preview"
        }),
        animate_lighting: true,
    })
    .width(Length::Fill)
    .height(Length::Fill);
    let stage_el = Element::from(stage).map(Message::Stage);

    let audio_active = app.snapshot.studio_test_beat
        || app.snapshot.audio_bass > 0.03
        || stack_cfg.layers.iter().any(|l| {
            l.enabled
                && (l.react > 0
                    || matches!(l.kind, LayerKind::Beat | LayerKind::Spectrum | LayerKind::Bass))
        });

    let audio_eq = iced::widget::canvas(AudioVisualizerCanvas {
        bands: app.snapshot.audio_bands,
        bass: app.snapshot.audio_bass,
        beat: app.snapshot.audio_frame.beat,
        palette: p,
        accent_override: t.accent_override,
        active: audio_active,
    })
    .width(Length::Fill)
    .height(Length::Fixed(44.0));

    let mut palette_strip = column![].spacing(if t.glass { 6 } else { 5 });
    for (row_idx, chunk) in HARMONIES.chunks(5).enumerate() {
        let mut r = row![].spacing(if t.glass { 6 } else { 5 });
        for (col_idx, h) in chunk.iter().enumerate() {
            let idx = row_idx * 5 + col_idx;
            r = r.push(
                button(
                    column![
                        row![
                            color_dot(h.colors[0], 6.5),
                            color_dot(h.colors[1], 6.5),
                            color_dot(h.colors[2], 6.5),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                        text(h.name)
                            .size(10.5)
                            .font(medium_or_semibold)
                            .color(theme::rgb(if t.glass { p.ink_2 } else { p.ink })),
                    ]
                    .spacing(if t.glass { 5 } else { 4 })
                    .align_x(Alignment::Center)
                    .width(Length::Fill),
                )
                .padding(if t.glass { [7, 4] } else { [5, 6] })
                .width(Length::Fill)
                .class(theme::card_button_cls(false))
                .on_press_maybe(
                    (!stack_cfg.layers.is_empty()).then_some(Message::ApplyHarmony(idx)),
                ),
            );
        }
        palette_strip = palette_strip.push(r);
    }

    let status_accent = if (connected && powered && selected) || app.snapshot.studio_test_beat {
        if p.is_light { p.brass } else { t.pink_rose }
    } else {
        t.data_primary
    };

    let status_label = if app.snapshot.studio_test_beat {
        "Test beat active"
    } else if app.snapshot.using_sample_zones {
        "Sample layout"
    } else if !connected {
        "Preview only"
    } else if !powered {
        "Lights off"
    } else if selected {
        "Studio active"
    } else {
        "Preview only"
    };
    // Glass: a status light and a quiet label instead of a tinted badge.
    let status_el: Element<'_, Message> = if t.glass {
        row![
            status_dot(status_accent, 6.0),
            text(status_label)
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_2)),
        ]
        .spacing(7)
        .align_y(Alignment::Center)
        .into()
    } else {
        container(
            text(status_label)
                .size(11)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([3, 10])
        .class(theme::chip_cls(Some(status_accent)))
        .into()
    };

    let mut center_col = column![
        row![
            text(format!(
                "{:.0} fps · {active_zones} zones · {total_leds} LEDs",
                app.snapshot.fps
            ))
            .size(11.5)
            .font(theme::mono_font())
            .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            status_el,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        container(stage_el)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(theme::bento_stage_well_style(t)),
        container(audio_eq)
            .padding([5, 8])
            .style(theme::well_style(t)),
    ]
    .spacing(if t.glass { 12 } else { 9 })
    .height(Length::Fill);

    if audio_active
        && let Some(err) = app.snapshot.audio_last_error.as_deref()
    {
        center_col = center_col.push(
            row![
                status_dot(p.warm, 6.5),
                text(format!("Audio capture: {err}"))
                    .size(11)
                    .font(font)
                    .color(theme::rgb(p.warm)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }

    center_col = center_col
        .push(studio_pill_slider(
            t,
            "Master speed (all layers)",
            format!("{}%", stack_cfg.master_speed),
            10,
            200,
            stack_cfg.master_speed as u16,
            Some(accent_ink),
            Message::SetStudioMasterSpeed,
        ))
        .push(
            column![
                text(if stack_cfg.layers.is_empty() { "Add a layer to use palettes" } else { "Colour palettes" })
                    .size(13.5)
                    .font(medium_or_semibold)
                    .color(theme::rgb(t.p.ink)),
                palette_strip,
            ]
            .spacing(if t.glass { 8 } else { 5 }),
        );

    let center_panel = theme::shadow_wrap(
        container(center_col)
            .padding(t.pad(if t.glass { 16 } else { 15 }))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::hero_panel_style(t)),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, true),
    )
    .width(Length::FillPortion(6))
    .height(Length::Fill);

    // -----------------------------------------------------------------------
    // 3. REFINED RIGHT LAYER INSPECTOR (`FillPortion(4)`)
    // -----------------------------------------------------------------------
    let inspector_body: Element<'_, Message> = if let Some(layer) = effective_selected_id
        .and_then(|id| stack_cfg.layers.iter().find(|l| l.id == id))
    {
        let mut blend_row = row![].spacing(2);
        for b in BlendMode::ALL {
            blend_row = blend_row.push(
                button(container(text(b.label()).size(11).font(font)).center_x(Length::Fill))
                    .padding(if stack_colour_picker { [5, 2] } else { [5, 6] })
                    .width(Length::Fill)
                    .class(theme::segmented_pill_cls(layer.blend == b))
                    .on_press(Message::PatchStudioLayer(LayerPatch::Blend(b))),
            );
        }

        let studio_wheel = color_wheel_view(layer.color, p, t.accent_override, 140.0)
            .map(|msg| match msg {
            ColorWheelMessage::PickRgb(rgb) => Message::StudioColorPicked(rgb),
        });

        let mut swatches_primary_a = row![].spacing(6);
        for &col in CURATED_SWATCHES.iter().take(6) {
            swatches_primary_a = swatches_primary_a.push(
                button(Space::new().width(18).height(18))
                    .padding(0)
                    .width(Length::Fixed(22.0))
                    .height(Length::Fixed(22.0))
                    .style(theme::swatch_btn(col, layer.color == col, t))
                    .on_press(Message::PatchStudioLayer(LayerPatch::Color(col))),
            );
        }
        let mut swatches_primary_b = row![].spacing(6);
        for &col in CURATED_SWATCHES.iter().skip(6).take(6) {
            swatches_primary_b = swatches_primary_b.push(
                button(Space::new().width(18).height(18))
                    .padding(0)
                    .width(Length::Fixed(22.0))
                    .height(Length::Fixed(22.0))
                    .style(theme::swatch_btn(col, layer.color == col, t))
                    .on_press(Message::PatchStudioLayer(LayerPatch::Color(col))),
            );
        }

        // Nine secondary swatches in one row, or five and four when the inspector is narrow.
        let secondary_per_row = if stack_colour_picker { 5 } else { 9 };
        let mut swatches_secondary = column![].spacing(6);
        for chunk in CURATED_SWATCHES[..9].chunks(secondary_per_row) {
            let mut r = row![].spacing(6);
            for &col in chunk {
                r = r.push(
                    button(Space::new().width(17).height(17))
                        .padding(0)
                        .width(Length::Fixed(21.0))
                        .height(Length::Fixed(21.0))
                        .style(theme::swatch_btn(col, layer.secondary == col, t))
                        .on_press(Message::PatchStudioLayer(LayerPatch::Secondary(col))),
                );
            }
            swatches_secondary = swatches_secondary.push(r);
        }

        let section_header_blend = column![
            row![
                color_dot(layer.color, 11.5),
                text(layer.kind.label())
                    .size(if t.glass { 20 } else { 17 })
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                pill_toggle(
                    t,
                    layer.enabled,
                    Message::PatchStudioLayer(LayerPatch::Enabled(!layer.enabled)),
                ),
            ]
            .spacing(if t.glass { 10 } else { 9 })
            .align_y(Alignment::Center),
            column![
                studio_caption("Blend mode", t),
                container(blend_row)
                    .padding(3)
                    .width(Length::Fill)
                    .style(theme::segmented_track_style(t)),
            ]
            .spacing(if t.glass { 8 } else { 6 }),
        ]
        .spacing(if t.glass { 16 } else { 10 });

        let hex_row = row![
            color_dot(layer.color, 13.0),
            views_palette::watch_text_input(
                text_input("#F48FB1", &app.studio_hex_draft)
                    .size(12)
                    .font(theme::mono_font())
                    .style(theme::text_input_style(t))
                    .on_input(Message::StudioHexDraftChanged)
                    .width(Length::Fill),
            ),
        ]
        .spacing(7)
        .align_y(Alignment::Center);
        // Side by side when the inspector is wide enough; otherwise the wheel sits above the
        // hex field and swatches so nothing gets squeezed.
        let colour_picker: Element<'_, Message> = if stack_colour_picker {
            column![
                container(studio_wheel).center_x(Length::Fill),
                hex_row,
                swatches_primary_a,
                swatches_primary_b,
            ]
            .spacing(10)
            .width(Length::Fill)
            .into()
        } else {
            row![
                studio_wheel,
                column![hex_row, swatches_primary_a, swatches_primary_b]
                    .spacing(8)
                    .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        };

        let section_colour = column![
            studio_caption("Primary colour", t),
            colour_picker,
            container(
                column![
                    row![
                        color_dot(layer.secondary, 9.5),
                        text("Secondary colour")
                            .size(if t.glass { 12.0 } else { 11.5 })
                            .font(medium_or_semibold)
                            .color(theme::rgb(p.ink_2)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                    swatches_secondary,
                ]
                .spacing(if t.glass { 10 } else { 7 }),
            )
            .padding(if t.glass { [12, 12] } else { [9, 11] })
            .width(Length::Fill)
            .style(glass_or(
                t,
                glass_plate(theme::glass_fill(0.04), 0.07, 12.0),
                theme::well_style(t),
            )),
        ]
        .spacing(if t.glass { 12 } else { 9 });

        let section_motion_audio = column![
            text("Motion and audio")
                .size(13.5)
                .font(medium_or_semibold)
                .color(theme::rgb(t.p.ink)),
            studio_pill_slider(
                t,
                "Opacity",
                format!("{}%", layer.opacity),
                0,
                100,
                layer.opacity as u16,
                Some(accent_ink),
                |v| Message::PatchStudioLayer(LayerPatch::Opacity(v as u8)),
            ),
            studio_pill_slider(
                t,
                "Speed",
                format!("{}%", layer.speed),
                0,
                100,
                layer.speed as u16,
                Some(t.data_primary),
                |v| Message::PatchStudioLayer(LayerPatch::Speed(v as u8)),
            ),
            studio_pill_slider(
                t,
                "Scale / Tail",
                format!("{}%", layer.scale),
                5,
                100,
                layer.scale as u16,
                Some(p.brass),
                |v| Message::PatchStudioLayer(LayerPatch::Scale(v as u8)),
            ),
            studio_pill_slider(
                t,
                "Direction",
                format!("{}°", layer.angle),
                0,
                359,
                layer.angle,
                Some(t.data_secondary),
                |v| Message::PatchStudioLayer(LayerPatch::Angle(v)),
            ),
            studio_pill_slider(
                t,
                "Music reactivity",
                format!("{}%", layer.react),
                0,
                100,
                layer.react as u16,
                Some(if p.is_light { p.brass } else { t.pink_rose }),
                |v| Message::PatchStudioLayer(LayerPatch::React(v as u8)),
            ),
            checkbox(layer.reverse)
                .label("Reverse direction")
                .text_size(12.5)
                .font(font)
                .style(theme::checkbox_style(t))
                .on_toggle(|v| Message::PatchStudioLayer(LayerPatch::Reverse(v))),
        ]
        .spacing(if t.glass { 14 } else { 9 });

        theme::styled_scrollable(
            container(
                column![
                    section_header_blend,
                    studio_hairline(t),
                    section_colour,
                    studio_hairline(t),
                    section_motion_audio,
                ]
                .spacing(if t.glass { 16 } else { 12 }),
            )
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            })
            .width(Length::Fill),
            t,
        )
        .height(Length::Fill)
        .into()
    } else {
        container(
            text("Add a layer on the left or press Surprise me to start composing.")
                .size(13)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    };

    let right_panel = theme::shadow_wrap(
        container(inspector_body)
            .padding(t.pad(if t.glass { 16 } else { 15 }))
            .width(Length::Fill)
            .height(Length::Fill)
            .class(theme::rich_instrument_card_cls(panel_tint(p.brass), false)),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::FillPortion(4))
    .height(Length::Fill);

    if stacked_studio {
        let left = left_panel.width(Length::Fill).height(575.0);
        let right = right_panel.width(Length::Fill).height(675.0);
        let edit: Element<'a, Message> = if content_w >= 640.0 {
            row![left.height(670.0),right.height(670.0)].spacing(12).into()
        } else {
            column![left,right].spacing(12).into()
        };
        let studio = column![
            top_bar,
            center_panel.width(Length::Fill).height(if content_w < 540.0 { 534.0 } else { 620.0 }),
            edit
        ].spacing(12).width(Length::Fill);
        return theme::styled_scrollable(container(studio).padding([10,14])
            .width(Length::Fill),t).height(Length::Fill).into();
    }

    container(
        column![
            top_bar,
            row![left_panel, center_panel, right_panel]
                .spacing(t.sp(if t.glass { 16 } else { 14 }))
                .height(Length::Fill),
        ]
        .spacing(t.sp(if t.glass { 16 } else { 12 }))
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .padding([16, 26])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[allow(dead_code)]
fn hero_value_row<'a>(
    num: &str,
    unit: &str,
    num_size: u32,
    unit_size: u32,
    num_col: u32,
    unit_col: u32,
    t: DesignTokens,
) -> Element<'a, Message> {
    let val_font = if t.is_firefly() {
        theme::ui_font(t.design)
    } else {
        theme::display_font(t.design)
    };
    let mut r = row![
        text(num.to_string())
            .size(num_size)
            .font(val_font)
            .color(theme::rgb(num_col)),
    ]
    .spacing(4)
    .align_y(Alignment::End);
    if !unit.is_empty() {
        r = r.push(
            container(
                text(unit.to_string())
                    .size(unit_size)
                    .font(theme::ui_font(t.design))
                    .color(theme::rgb(unit_col)),
            )
            .padding([0, 0]),
        );
    }
    r.into()
}

#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub fn spark_metric_tile<'a>(
    t: DesignTokens,
    font: iced::Font,
    title: &'a str,
    big_num: &str,
    unit_lbl: &str,
    sub: &str,
    samples: &'a [f32],
    min_v: f32,
    max_v: f32,
    accent: u32,
    value_col: u32,
    anim_t: f32,
    num_size: u32,
    peak_badge: Option<String>,
) -> Element<'a, Message> {
    let p = t.p;
    let spark = iced::widget::canvas(SparklineCanvas {
        samples,
        min_val: min_v,
        max_val: max_v,
        color: accent,
        palette: p,
        accent_override: t.accent_override,
        anim_t,
        show_halo: true,
    })
    .width(Length::Fixed(90.0))
    .height(Length::Fixed(38.0));

    let mut head = row![
        text(truncate_str(title, 24))
            .size(12)
            .font(font)
            .color(theme::rgb(p.ink_2)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if let Some(badge) = peak_badge {
        head = head.push(Space::new().width(Length::Fill)).push(
            container(
                text(badge)
                    .size(10)
                    .font(theme::mono_font())
                    .color(theme::rgb(accent)),
            )
            .padding([2, 7])
            .class(theme::chip_cls(Some(accent))),
        );
    }

    container(
        column![
            head,
            row![
                column![
                    hero_value_row(big_num, unit_lbl, num_size, 13, value_col, p.ink_3, t),
                    text(sub.to_string())
                        .size(10.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(3)
                .width(Length::Fill),
                spark,
            ]
            .spacing(8)
            .align_y(Alignment::End),
        ]
        .spacing(6),
    )
    .padding(t.pad(13))
    .width(Length::Fill)
    .style(theme::panel_style(t))
    .into()
}

#[allow(clippy::too_many_arguments)]
pub fn labeled_slider<'a>(
    t: DesignTokens,
    font: iced::Font,
    label: &'a str,
    value_label: String,
    min: u16,
    max: u16,
    value: u16,
    on_change: impl Fn(u16) -> Message + 'a,
) -> Element<'a, Message> {
    let p = t.p;
    column![
        row![
            text(label).size(12).font(font).color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
            text(value_label)
                .size(11.5)
                .font(theme::mono_font())
                .color(theme::rgb(p.ink_3)),
        ],
        slider(min as f32..=max as f32, value as f32, move |v| {
            on_change(v.round() as u16)
        })
        .style(theme::slider_style(t)),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

struct ColorDot {
    color: iced::Color,
    width: f32,
    height: f32,
    radius: f32,
    shadow_alpha: f32,
    shadow_blur: f32,
}

impl Widget<Message, Theme, iced::Renderer> for ColorDot {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(
            Length::Fixed(self.width),
            Length::Fixed(self.height),
            Size::ZERO,
        ))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let shadow = if self.shadow_alpha > 0.0 {
            iced::Shadow {
                color: iced::Color {
                    a: self.shadow_alpha,
                    ..self.color
                },
                offset: iced::Vector::new(0.0, 0.0),
                blur_radius: self.shadow_blur,
            }
        } else {
            iced::Shadow::default()
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds: layout.bounds(),
                border: iced::Border {
                    radius: iced::border::Radius::from(self.radius),
                    ..Default::default()
                },
                shadow,
                snap: true,
            },
            self.color,
        );
    }
}

struct DashedSwatch {
    color: iced::Color,
}

impl Widget<Message, Theme, iced::Renderer> for DashedSwatch {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(13.0), Length::Fixed(2.5))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fixed(13.0), Length::Fixed(2.5), Size::ZERO))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let border = iced::Border {
            radius: iced::border::Radius::from(999.0),
            ..Default::default()
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.x,
                    y: b.y,
                    width: 5.0,
                    height: b.height,
                },
                border,
                shadow: iced::Shadow::default(),
                snap: true,
            },
            self.color,
        );
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.x + 8.0,
                    y: b.y,
                    width: 5.0,
                    height: b.height,
                },
                border,
                shadow: iced::Shadow::default(),
                snap: true,
            },
            self.color,
        );
    }
}

struct RuleLine {
    color: iced::Color,
    horizontal: bool,
}

impl Widget<Message, Theme, iced::Renderer> for RuleLine {
    fn size(&self) -> Size<Length> {
        if self.horizontal {
            Size::new(Length::Fill, Length::Fixed(1.0))
        } else {
            Size::new(Length::Fixed(1.0), Length::Fill)
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let s = self.size();
        layout::Node::new(limits.resolve(s.width, s.height, Size::ZERO))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        renderer.fill_quad(
            renderer::Quad {
                bounds: layout.bounds(),
                border: iced::Border::default(),
                shadow: iced::Shadow::default(),
                snap: true,
            },
            self.color,
        );
    }
}

pub(crate) fn rule_line<'a>(color: iced::Color, horizontal: bool) -> Element<'a, Message> {
    Element::new(RuleLine { color, horizontal })
}

pub(crate) fn solid_bar<'a>(
    color: iced::Color,
    width: f32,
    height: f32,
    radius: f32,
) -> Element<'a, Message> {
    Element::new(ColorDot {
        color,
        width,
        height,
        radius,
        shadow_alpha: 0.0,
        shadow_blur: 0.0,
    })
}

fn dashed_swatch<'a>(hex: u32) -> Element<'a, Message> {
    Element::new(DashedSwatch {
        color: theme::rgb(hex),
    })
}

pub fn color_dot<'a>(rgb_arr: [u8; 3], size: f32) -> Element<'a, Message> {
    Element::new(ColorDot {
        color: iced::Color::from_rgb8(rgb_arr[0], rgb_arr[1], rgb_arr[2]),
        width: size,
        height: size,
        radius: 999.0,
        shadow_alpha: 0.45,
        shadow_blur: 7.0,
    })
}

pub fn status_dot<'a>(hex: u32, size: f32) -> Element<'a, Message> {
    Element::new(ColorDot {
        color: theme::rgb(hex),
        width: size,
        height: size,
        radius: 999.0,
        shadow_alpha: 0.55,
        shadow_blur: 6.0,
    })
}

pub fn dash_swatch<'a>(hex: u32) -> Element<'a, Message> {
    Element::new(ColorDot {
        color: theme::rgb(hex),
        width: 10.0,
        height: 3.0,
        radius: 999.0,
        shadow_alpha: 0.0,
        shadow_blur: 0.0,
    })
}

pub(crate) fn int_cow(n: i32) -> Cow<'static, str> {
    static TABLE: std::sync::OnceLock<Box<[Box<str>]>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..=512)
            .map(|i| i.to_string().into_boxed_str())
            .collect::<Vec<_>>()
            .into_boxed_slice()
    });
    if (0..=512).contains(&n) {
        Cow::Borrowed(table[n as usize].as_ref())
    } else {
        Cow::Owned(n.to_string())
    }
}

#[inline]
pub(crate) fn int_cow_f32(v: f32) -> Cow<'static, str> {
    if v.is_finite() {
        let r = v.round();
        if (0.0..=512.0).contains(&r) {
            return int_cow(r as i32);
        }
    }
    Cow::Owned(format!("{v:.0}"))
}

pub(crate) fn pct_cow(v: u8) -> Cow<'static, str> {
    static TABLE: std::sync::OnceLock<Box<[Box<str>]>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..=100)
            .map(|i| format!("{i}%").into_boxed_str())
            .collect::<Vec<_>>()
            .into_boxed_slice()
    });
    if v <= 100 {
        Cow::Borrowed(table[v as usize].as_ref())
    } else {
        Cow::Owned(format!("{v}%"))
    }
}

pub(crate) fn truncate_cow<'a>(s: Cow<'a, str>, max_chars: usize) -> Cow<'a, str> {
    match s {
        Cow::Borrowed(b) => truncate_str(b, max_chars),
        Cow::Owned(o) => Cow::Owned(truncate_owned(o, max_chars)),
    }
}

fn split_temp(temp_c: Option<f32>, unit: TempUnit) -> (Cow<'static, str>, &'static str) {
    match temp_c {
        Some(v) => (int_cow_f32(unit.convert(v)), unit.suffix()),
        None => (Cow::Borrowed("—"), ""),
    }
}

fn split_throughput(bps: Option<f32>) -> (Cow<'static, str>, &'static str) {
    let Some(v) = bps else {
        return (Cow::Borrowed("—"), "");
    };
    if v >= 1024.0 * 1024.0 {
        (Cow::Owned(format!("{:.1}", v / (1024.0 * 1024.0))), "MiB/s")
    } else if v >= 1024.0 {
        let kib = v / 1024.0;
        if kib >= 100.0 {
            (int_cow_f32(kib), "KiB/s")
        } else {
            (Cow::Owned(format!("{kib:.1}")), "KiB/s")
        }
    } else {
        (int_cow_f32(v), "B/s")
    }
}

#[allow(dead_code)]
pub fn temp_range_label(samples: &[f32], unit: TempUnit) -> String {
    if samples.is_empty() {
        return "Collecting…".to_string();
    }
    let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    format!(
        "{:.0}–{:.0}{} recent",
        unit.convert(min),
        unit.convert(max),
        unit.suffix()
    )
}

/// Fan curves for quick pickers as `(id, short label, full label)`: the three built-ins, plus
/// "Tuned" once the fan auto-tune has saved one.
pub fn curve_choices(app: &AirglowApp) -> &'static [(&'static str, &'static str, &'static str)] {
    const CURVES: [(&str, &str, &str); 4] = [
        ("silent", "Silent", "Silent"),
        ("balanced", "Balanced", "Balanced"),
        ("performance", "Perf", "Performance"),
        ("tuned", "Tuned", "Tuned"),
    ];
    if app
        .snapshot
        .config
        .fan_curves
        .contains_key(airglow_core::engine::TUNED_CURVE)
    {
        &CURVES[..4]
    } else {
        &CURVES[..3]
    }
}

pub fn cap_first(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), ch.as_str()),
        None => String::new(),
    }
}

pub fn short_hw_str(raw: &str) -> &str {
    let s = raw.trim();
    for prefix in [
        "NVIDIA GeForce ",
        "AMD Radeon ",
        "Intel(R) Core(TM) ",
        "Intel Core ",
        "AMD ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    s
}

pub fn short_hw_name(raw: &str) -> String {
    short_hw_str(raw).to_string()
}

pub fn truncate_str(s: &str, max_chars: usize) -> Cow<'_, str> {
    if s.len() <= max_chars || s.chars().count() <= max_chars {
        Cow::Borrowed(s)
    } else {
        let mut out = String::with_capacity(max_chars.saturating_mul(2) + 3);
        out.extend(s.chars().take(max_chars.saturating_sub(1)));
        out.push('…');
        Cow::Owned(out)
    }
}

pub fn truncate_owned(s: String, max_chars: usize) -> String {
    if s.len() <= max_chars || s.chars().count() <= max_chars {
        s
    } else {
        let mut out = String::with_capacity(max_chars.saturating_mul(2) + 3);
        out.extend(s.chars().take(max_chars.saturating_sub(1)));
        out.push('…');
        out
    }
}

fn convert_custom_sensor_temp(value: f32, raw_unit: &str, temp_unit: TempUnit) -> f32 {
    if raw_unit == "°C" {
        temp_unit.convert(value)
    } else {
        value
    }
}

fn display_sensor_unit(raw_unit: &str, temp_unit: TempUnit) -> &str {
    if raw_unit == "°C" {
        temp_unit.suffix()
    } else {
        raw_unit
    }
}

#[cfg(test)]
mod tests {
    use super::compute_bento_row_height;
    use crate::bento_grid::{BentoSpec, pack_bento_2d};
    use airglow_core::config::OverviewWorkspace;

    #[test]
    fn default_workspace_packs_into_exact_4x4_bento() {
        let ws = OverviewWorkspace::default_workspace();
        let specs: Vec<BentoSpec> = ws
            .tiles
            .iter()
            .map(|t| BentoSpec::new(t.id.clone(), t.span, t.rows.max(1)))
            .collect();
        let packed = pack_bento_2d(&specs, 4, 1384.0, 178.0, 14.0);
        assert_eq!(packed.total_rows, 4);

        let packed_2col = pack_bento_2d(&specs, 2, 720.0, 168.0, 14.0);
        assert_eq!(packed_2col.total_rows, 8);
    }

    #[test]
    fn profile_dots_follow_the_profiles_own_colour() {
        use super::{preset_dot_color, scene_dot_color};
        use airglow_core::effects::{EffectId, SceneParams};

        let orange = [255, 122, 26];
        // Meteor shower, Pulse and Temperature paint with the primary colour.
        for effect in [EffectId::MeteorShower, EffectId::Pulse, EffectId::Temperature] {
            assert_eq!(preset_dot_color(effect, orange), orange);
        }
        // Palette-driven effects keep a signature colour without a colour list...
        assert_ne!(preset_dot_color(EffectId::Rainbow, orange), orange);

        // ...and show the first colour of their list when they have one.
        let mut params = SceneParams {
            colors: vec![orange, [0, 155, 222]],
            ..SceneParams::default()
        };
        assert_eq!(scene_dot_color(EffectId::MeteorShower, &params), orange);
        assert_eq!(scene_dot_color(EffectId::Aurora, &params), orange);
        params.colors.clear();
        params.color = orange;
        assert_eq!(scene_dot_color(EffectId::MeteorShower, &params), orange);
    }

    #[test]
    fn case_fan_summary_excludes_pumps_and_keeps_stopped_fans() {
        use super::case_fan_summary;
        use airglow_core::{config::FanChannelMode, engine::LhmChannelStatus};

        let mut channels = vec![LhmChannelStatus {
            id: "pump".into(),
            name: "Cooling loop".into(),
            hardware: "Board".into(),
            rpm: Some(3200),
            duty: Some(85.0),
            is_pump: true,
            mode: FanChannelMode::Auto,
            target_duty: None,
            error: None,
        }];
        let pump = ("Cooling loop".to_string(), 3200);
        let only_pump = std::slice::from_ref(&pump);
        assert_eq!(
            case_fan_summary(only_pump, &channels).label(),
            "No fans detected"
        );
        assert_eq!(case_fan_summary(&[], &channels).label(), "No fans detected");

        channels.push(LhmChannelStatus {
            id: "case".into(),
            name: "Rear".into(),
            rpm: None,
            is_pump: false,
            ..channels[0].clone()
        });
        let unknown = case_fan_summary(only_pump, &channels);
        assert_eq!(unknown.label(), "1 channel");
        assert!(!unknown.spinning());
        channels[1].rpm = Some(0);
        let stopped = case_fan_summary(only_pump, &channels);
        assert_eq!(stopped.label(), "0 rpm · 1 fan");
        assert!(!stopped.spinning());
        channels[1].rpm = Some(720);
        let mixed = case_fan_summary(&[pump, ("Rear".into(), 720)], &channels);
        assert_eq!(mixed.label(), "720 rpm · 1 fan");
        assert!(mixed.spinning());

        let usb = [("Fan 1".into(), 840), ("Fan 2".into(), 1000)];
        assert_eq!(
            case_fan_summary(&usb, &channels).label(),
            "920 rpm · 2 fans"
        );
        assert_eq!(case_fan_summary(&[], &channels).label(), "720 rpm · 1 fan");
    }

    #[test]
    fn unavailable_sensor_values_are_distinct_from_zero() {
        use super::{gpu_load_reading, load_detail};
        use airglow_core::{config::TempUnit, sensors::SensorSnapshot};

        let mut sensors = SensorSnapshot::default();
        assert_eq!(gpu_load_reading(&sensors), None);
        sensors.online = true;
        assert_eq!(gpu_load_reading(&sensors), Some(0.0));
        assert_eq!(load_detail(None, None, TempUnit::C), None);
        assert_eq!(
            load_detail(Some(0.0), None, TempUnit::C).as_deref(),
            Some("0 W")
        );
        assert_eq!(
            load_detail(None, Some(50.0), TempUnit::F).as_deref(),
            Some("122°F")
        );
        assert_eq!(
            load_detail(Some(85.1), Some(62.1), TempUnit::C).as_deref(),
            Some("85 W · 62°C")
        );
    }

    #[test]
    fn partial_telemetry_tiles_flag_only_affected_lhm_temperatures() {
        use super::{ReadingSource::*, reading_source};
        use airglow_core::{config::OverviewTileKind::*, sensors::SensorSnapshot};
        let mut s = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(53.0),
            gpu_temp: Some(47.0),
            gpu_hotspot: Some(68.0),
            liquid_temp: Some(37.0),
            ..Default::default()
        };
        s.lhm_thermal.gpu_missing = true;
        assert_eq!(reading_source(&s, &GpuTemp), Partial);
        assert_eq!(reading_source(&s, &CpuTemp), Current);
        assert_eq!(reading_source(&s, &GpuHotspot), Current);
        s.lhm_thermal.cpu_missing = true;
        s.lhm_thermal.hotspot_missing = true;
        s.lhm_thermal.liquid_missing = true;
        for kind in [CpuTemp, GpuTemp, GpuHotspot, LiquidTemp] {
            assert_eq!(reading_source(&s, &kind), Partial);
        }
        s.gpu_temp = None;
        assert_eq!(reading_source(&s, &GpuTemp), Missing);
        s.is_cached_fallback = true;
        assert_eq!(reading_source(&s, &CpuTemp), Cached);
        s.is_cached_fallback = false;
        s.lhm_connected = false;
        s.online = false;
        assert_eq!(reading_source(&s, &CpuTemp), Missing);
    }

    #[test]
    fn linux_hwmon_tiles_distinguish_partial_data_and_zero_load_from_demo() {
        use super::{ReadingSource::*, gpu_load_reading, reading_source};
        use airglow_core::{
            config::OverviewTileKind::*,
            sensors::{NativeSensorStatus, SensorSnapshot},
        };
        let mut s = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            cpu_temp: Some(50.0),
            gpu_temp: Some(42.0),
            gpu_hotspot: Some(67.0),
            liquid_temp: Some(37.0),
            ssd_temp: Some(52.0),
            net_down_bps: Some(0.0),
            ..Default::default()
        };
        for kind in [CpuTemp, GpuTemp, GpuHotspot, LiquidTemp, DriveTemp, NetDown] {
            assert_eq!(reading_source(&s, &kind), Current);
        }
        assert_eq!(gpu_load_reading(&s), None);
        assert_eq!(reading_source(&s, &GpuLoad), Missing);
        s.native.as_mut().unwrap().gpu_load_available = true;
        assert_eq!(gpu_load_reading(&s), Some(0.0));
        assert_eq!(reading_source(&s, &GpuLoad), Current);
        s.native.as_mut().unwrap().gpu_missing = true;
        assert_eq!(reading_source(&s, &GpuTemp), Partial);
        assert_eq!(reading_source(&s, &CpuTemp), Current);
        s.gpu_temp = None;
        assert_eq!(reading_source(&s, &GpuTemp), Missing);
        s.online = false;
        assert_eq!(gpu_load_reading(&s), None);
        assert_eq!(reading_source(&s, &CpuTemp), Missing);
    }

    #[test]
    fn sensor_tiles_distinguish_mixed_windows_demo_and_cached_readings() {
        use super::{ReadingSource::*, reading_source};
        use airglow_core::{config::OverviewTileKind::*, sensors::SensorSnapshot};

        let mut s = SensorSnapshot {
            cpu_temp: Some(65.0),
            gpu_power_w: Some(0.0),
            total_power_w: Some(0.0),
            net_down_bps: Some(0.0),
            net_up_bps: Some(0.0),
            ..Default::default()
        };
        // A stopped polling thread can leave old values in a disconnected snapshot.
        assert_eq!(reading_source(&s, &CpuTemp), Missing);
        assert_eq!(reading_source(&s, &PowerDraw), Missing);
        assert_eq!(reading_source(&s, &NetDown), Current);
        s.online = true;
        assert_eq!(reading_source(&s, &CpuTemp), Demo);
        assert_eq!(reading_source(&s, &PowerDraw), Demo);
        assert_eq!(reading_source(&s, &NetDown), Demo);
        assert_eq!(reading_source(&s, &CpuLoad), Current);
        assert_eq!(reading_source(&s, &RamUsage), Current);
        assert_eq!(reading_source(&s, &NetUp), Current);
        s.lhm_connected = true;
        assert_eq!(reading_source(&s, &PowerDraw), Current);
        assert_eq!(reading_source(&s, &GpuTemp), Missing);
        assert_eq!(reading_source(&s, &DriveTemp), Missing);
        s.is_cached_fallback = true;
        assert_eq!(reading_source(&s, &CpuTemp), Cached);
        assert_eq!(reading_source(&s, &PowerDraw), Cached);
        assert_eq!(reading_source(&s, &CostEfficiency), Cached);
        assert_eq!(reading_source(&s, &NetDown), Current);
        assert_eq!(reading_source(&s, &RamUsage), Current);
        assert_eq!(reading_source(&s, &CpuLoad), Current);
        s.cpu_temp = Some(f32::NAN);
        assert_eq!(reading_source(&s, &CpuTemp), Missing);
    }

    #[test]
    fn a_missing_gpu_sensor_is_not_zero_percent_load() {
        use super::{ReadingSource::*, gpu_load_reading, reading_source};
        use airglow_core::{
            config::OverviewTileKind::*,
            sensors::{SensorReading, SensorSnapshot},
        };

        let mut s = SensorSnapshot {
            online: true,
            lhm_connected: true,
            ..Default::default()
        };
        let sensor = |id: &str, hw: &'static str, ty: &'static str| SensorReading {
            id: id.into(),
            hardware: "Graphics".into(),
            hw_kind: hw.into(),
            name: "GPU core".into(),
            sensor_type: ty.into(),
            value: 0.0,
            unit: "%".into(),
        };
        let tile = CustomSensor {
            sensor_id: "discrete".into(),
            label: "GPU".into(),
            unit: "%".into(),
        };
        assert_eq!(gpu_load_reading(&s), None);
        s.readings.push(sensor("integrated", "igpu", "load"));
        assert_eq!(gpu_load_reading(&s), Some(0.0));
        s.readings.push(sensor("power", "gpu", "power"));
        assert_eq!(gpu_load_reading(&s), None);
        assert_eq!(reading_source(&s, &tile), Missing);
        s.readings.push(sensor("discrete", "gpu", "load"));
        assert_eq!(gpu_load_reading(&s), Some(0.0));
        assert_eq!(reading_source(&s, &tile), Current);
        s.is_cached_fallback = true;
        assert_eq!(reading_source(&s, &tile), Cached);
        s.readings.clear();
        assert_eq!(reading_source(&s, &tile), Missing);
    }

    #[test]
    fn custom_meters_need_a_known_scale() {
        use super::custom_sensor_fraction;
        assert_eq!(custom_sensor_fraction(0.0, "%"), Some(0.0));
        assert_eq!(custom_sensor_fraction(60.0, "°C"), Some(0.5));
        assert_eq!(custom_sensor_fraction(3000.0, "RPM"), Some(1.0));
        assert_eq!(custom_sensor_fraction(1.2, "V"), None);
        assert_eq!(custom_sensor_fraction(800.0, "MHz"), None);
    }

    #[test]
    fn gauge_model_keeps_the_chip_name_and_drops_windows_suffixes() {
        use super::tile_model;
        assert_eq!(
            tile_model("AMD Ryzen 7 9800X3D 8-Core Processor"),
            "Ryzen 7 9800X3D"
        );
        assert_eq!(
            tile_model("Intel(R) Core(TM) i7-10700 CPU @ 2.90GHz"),
            "i7-10700"
        );
        assert_eq!(tile_model("NVIDIA GeForce RTX 5080"), "RTX 5080");
        assert_eq!(
            tile_model("Unusual-Core Processor"),
            "Unusual-Core Processor"
        );
    }

    #[test]
    fn columns_leave_room_for_the_smallest_instrument() {
        use super::overview_columns;
        assert_eq!(overview_columns(390.0, true), 1);
        assert_eq!(overview_columns(540.0, true), 1);
        assert_eq!(overview_columns(768.0, true), 2);
        assert_eq!(overview_columns(1024.0, true), 4);
        assert_eq!(overview_columns(1180.0, false), 4);
        assert_eq!(overview_columns(1440.0, false), 4);
    }

    #[test]
    fn bento_row_heights_scale_smoothly_across_resolutions() {
        let h_900 = compute_bento_row_height(900.0);
        let h_1080 = compute_bento_row_height(1040.0);
        let h_1152 = compute_bento_row_height(1152.0);
        let h_1440 = compute_bento_row_height(1370.0);
        assert!((150.0..=290.0).contains(&h_900));
        assert!(h_1080 > h_900);
        assert!(h_1152 > h_1080);
        assert!(h_1440 > h_1152 && h_1440 <= 290.0);
    }

    #[test]
    fn overview_distinguishes_sample_enabled_and_disconnected_zones() {
        use super::zone_summary;
        assert_eq!(zone_summary(4, true, false), "4 sample zones");
        assert_eq!(zone_summary(1, true, true), "1 sample zone");
        assert_eq!(zone_summary(0, false, true), "0 zones enabled");
        assert_eq!(zone_summary(1, false, true), "1 zone enabled");
        assert_eq!(zone_summary(2, false, false), "2 zones · Offline");
    }

    #[test]
    fn preview_hud_persists_without_simulated_data_and_is_absent_in_normal_mode() {
        use super::preview_hud_status;
        assert_eq!(preview_hud_status(true, true), Some("Sample data"));
        assert_eq!(preview_hud_status(true, false), Some("Output off"));
        assert_eq!(preview_hud_status(false, true), None);
        assert_eq!(preview_hud_status(false, false), None);
    }

    #[test]
    fn preview_setup_banner_distinguishes_lhm_only_from_rgb_hardware() {
        use super::{PreviewSetupBannerKind, preview_setup_banner_kind};

        // Hidden during tile editing or when real RGB hardware is mapped
        assert_eq!(preview_setup_banner_kind(true, false, false, true), None);
        assert_eq!(preview_setup_banner_kind(false, true, true, false), None);
        assert_eq!(preview_setup_banner_kind(false, true, false, false), None);

        // Clean machine (no RGB, no LHM)
        assert_eq!(
            preview_setup_banner_kind(false, false, false, true),
            Some(PreviewSetupBannerKind::NoRgbNoLhm)
        );
        // LHM-only user with sample zones gets LhmOnlyNoRgb (NOT the useless "Rediscover zones" prompt!)
        assert_eq!(
            preview_setup_banner_kind(false, false, true, true),
            Some(PreviewSetupBannerKind::LhmOnlyNoRgb)
        );
        // LHM-only user with custom non-sample zones is not nagged
        assert_eq!(preview_setup_banner_kind(false, false, true, false), None);
        // Real RGB hardware connected while still on sample zones -> SampleZonesWithRgbHw
        assert_eq!(
            preview_setup_banner_kind(false, true, true, true),
            Some(PreviewSetupBannerKind::SampleZonesWithRgbHw)
        );
        assert_eq!(
            preview_setup_banner_kind(false, true, false, true),
            Some(PreviewSetupBannerKind::SampleZonesWithRgbHw)
        );
    }

    #[test]
    fn update_banner_key_tracks_available_and_ready_states_distinctly() {
        use super::update_banner_key;
        use airglow_core::updates::UpdateStatus;

        assert_eq!(update_banner_key(&UpdateStatus::Idle), None);
        assert_eq!(update_banner_key(&UpdateStatus::Checking), None);
        assert_eq!(
            update_banner_key(&UpdateStatus::Error("fail".to_string())),
            None
        );

        let avail = UpdateStatus::Available {
            current: "2.10.0".to_string(),
            latest: "3.0.0".to_string(),
            notes: String::new(),
            html_url: String::new(),
            exe_url: Some("https://example.invalid/Airglow.exe".to_string()),
            sha256_url: Some("https://example.invalid/SHA256SUMS.txt".to_string()),
            is_prerelease: false,
        };
        let ready = UpdateStatus::ReadyToRestart {
            latest: "3.0.0".to_string(),
            staged_exe: "C:\\staged\\Airglow.exe".to_string(),
        };
        assert_eq!(update_banner_key(&avail).as_deref(), Some("avail:3.0.0"));
        assert_eq!(update_banner_key(&ready).as_deref(), Some("ready:3.0.0"));
        assert_ne!(update_banner_key(&avail), update_banner_key(&ready));
    }

    #[test]
    fn custom_sensor_temp_and_unit_follow_temp_unit() {
        use super::{convert_custom_sensor_temp, display_sensor_unit};
        use airglow_core::config::TempUnit;

        assert!((convert_custom_sensor_temp(50.0, "°C", TempUnit::C) - 50.0).abs() < 0.01);
        assert!((convert_custom_sensor_temp(50.0, "°C", TempUnit::F) - 122.0).abs() < 0.01);
        assert!((convert_custom_sensor_temp(50.0, "W", TempUnit::F) - 50.0).abs() < 0.01);
        assert_eq!(display_sensor_unit("°C", TempUnit::C), "°C");
        assert_eq!(display_sensor_unit("°C", TempUnit::F), "°F");
        assert_eq!(display_sensor_unit("RPM", TempUnit::F), "RPM");
    }

    #[test]
    fn custom_reading_and_fahrenheit_entrance_count_up_start_from_zero_not_32f() {
        use super::{format_custom_reading, format_custom_tile_number, split_temp_with_entry};
        use airglow_core::config::TempUnit;

        // Add-tile catalog formats °C LHM sensors into °F when Fahrenheit is selected.
        assert_eq!(format_custom_reading(50.0, "°C", TempUnit::C), "50.0 °C");
        assert_eq!(format_custom_reading(50.0, "°C", TempUnit::F), "122 °F");
        assert_eq!(format_custom_reading(1200.0, "RPM", TempUnit::F), "1200 RPM");

        // Entrance animation at entry=0.0 in °F starts at 0°F rather than 32°F (0°C).
        let (h0, hu0) = split_temp_with_entry(Some(50.0), TempUnit::F, 0.0);
        assert_eq!((h0.as_ref(), hu0), ("0", "°F"));
        let (h1, hu1) = split_temp_with_entry(Some(50.0), TempUnit::F, 1.0);
        assert_eq!((h1.as_ref(), hu1), ("122", "°F"));

        assert_eq!(
            format_custom_tile_number(50.0, "°C", TempUnit::F, 0.0).as_ref(),
            "0.00"
        );
        assert_eq!(
            format_custom_tile_number(50.0, "°C", TempUnit::F, 1.0).as_ref(),
            "122"
        );
    }
}
