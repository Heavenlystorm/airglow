//! Full-viewport System Atelier Views:
//! - `Fans` (Cooling Cockpit: hero interactive FanCurveCanvas, segmented presets, Thermal Recorder,
//!   tactile Fan Channel cards with `Curve | Steady | Auto`, and Acoustic Hysteresis & Safety Floor)
//! - `Automations` (Smart Rules Studio: 4 tinted visual Smart Recipe cards + Active Rules | Rule Composer split)
//! - `Devices` (Hardware Topology & Sensor Deck: 4 36px telemetry cards + Connected Controllers | Searchable Live Sensor Explorer)
//! - `Settings` (Full-Width Balanced 2-Pane Atelier: 230px `UiIcon` sidebar + 1480px 2-column Bento settings cards + `UI Scale` selector)

use std::borrow::Cow;

use airglow_core::automations::ALL_DAYS_MASK;
use airglow_core::config::{
    ACCENT_SWATCHES, ColorOrder, CurvePoint, DesignId, FanChannelMode, MIN_FAN_DUTY,
    OverviewTileKind, RigStyle, SAFETY_TEMP, TempSource, TempUnit, UI_SCALE_PRESETS, UpdateChannel,
    ZoneConfig,
};
use airglow_core::engine::{FanRpmSource, TUNED_CURVE};
use airglow_core::fans::{SAFETY_HOTSPOT_TEMP_C, SAFETY_LIQUID_TEMP_C};
use airglow_core::geometry::ZoneLayout;
use airglow_core::lhm_control::can_auto_enroll;
use airglow_core::sensors;
use airglow_core::updates::{UpdateStatus, current_version, platform_release_page};
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, image, row, slider, stack, text,
    text_input,
};
use iced::{Alignment, Background, ContentFit, Element, Length, Theme};

use crate::canvas_ambient::{FireflyParticlesCanvas, UiIcon, icon_canvas};
use crate::canvas_curves::{CurveMessage, FanCurveCanvas};
use crate::canvas_widgets::{
    BarMeterCanvas, DesignPreviewCanvas, SegmentedBarCanvas, SparklineCanvas,
};
use crate::sensor_browser::PinTarget;
use crate::theme::{self, DesignTokens};
use crate::views::{
    cap_first, color_dot, int_cow, labeled_slider, pct_cow, pill_toggle, quantity, short_hw_name,
    missing_temperature_hint, short_hw_str, status_dot, thermal_temp_color, truncate_str,
    view_conflict_banner,
};
use crate::views_palette::{ascii_contains_ignore_case, watch_text_input};
use crate::setup_ui::{
    Endpoint, SetupConnections, SetupOpenRgb, SetupRow, SetupTone, checked_openrgb_connection,
    custom_endpoint_note, fans_setup_label, helper_row, is_default_lhm_url, is_default_openrgb_endpoint,
    local_openrgb_service, openrgb_connection, openrgb_row, primary_label, sensor_address_notice,
    sensor_connection, sensors_row, tasks_row,
};
use crate::{
    AirglowApp, AutoActionDraft, AutoTriggerDraft, Message, PulseSpan, SettingsSection, StarterIdea,
};

// ===========================================================================
// AURORA GLASS HELPERS
//
// Every helper keeps the existing look on the other designs; only `t.glass` (Aurora) changes.
// On glass, cards stay neutral so the backdrop carries the colour, lists are open rows split by
// hairlines instead of stacked wells, and small status chips become quiet text.
// ===========================================================================

/// Card tint: neutral frosted glass on Aurora, the design's own tint elsewhere.
fn card_tint(t: DesignTokens, hex: u32) -> Option<u32> {
    if t.glass { None } else { Some(hex) }
}

/// Card header icon colour: soft ink on glass, the design's accent elsewhere.
fn head_icon(t: DesignTokens, hex: u32) -> u32 {
    if t.glass { t.p.ink_2 } else { hex }
}

/// Padding on the 8/12/16/20 rhythm for glass; the original value elsewhere.
fn gpad(t: DesignTokens, base: u16, glass: u16) -> u16 {
    t.pad(if t.glass { glass } else { base })
}

/// Row names: Geist Medium on glass (titles keep SemiBold), SemiBold elsewhere.
fn row_name_font(t: DesignTokens) -> iced::Font {
    if t.glass {
        iced::Font {
            weight: iced::font::Weight::Medium,
            ..theme::ui_font(t.design)
        }
    } else {
        theme::ui_semibold(t.design)
    }
}

/// Card title size: a touch larger on glass so titles lead the card.
fn title_px(t: DesignTokens) -> f32 {
    if t.glass { 14.5 } else { 13.5 }
}

/// Text input size: Geist at body size on glass, the iced default elsewhere.
fn input_px(t: DesignTokens) -> f32 {
    if t.glass { 13.0 } else { 16.0 }
}

/// Spacing between list rows: hairlines do the separating on glass.
fn list_gap(t: DesignTokens, base: u32) -> u32 {
    if t.glass { 0 } else { base }
}

/// Open list row on glass, the recessed well elsewhere.
/// Zero-capture ZST closure reading active frame tokens.
fn list_row_style(_t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |th| {
        let t = theme::active_tokens();
        if t.glass {
            container::Style {
                text_color: Some(theme::rgb(t.p.ink)),
                ..Default::default()
            }
        } else {
            theme::well_style(t)(th)
        }
    }
}

/// Soft accent wash behind a highlighted glass row (the rule that is in control).
fn glass_wash_style(hex: u32, alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(theme::rgba(hex, alpha))),
        border: iced::Border {
            radius: 12.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Quiet buttons for repeated row actions: ghost on glass, the usual secondary elsewhere.
/// Zero-alloc button class reading active frame tokens.
fn quiet_btn_cls(active: bool) -> button::StyleFn<'static, Theme> {
    fn eval(active: bool, th: &Theme, st: button::Status) -> button::Style {
        let t = theme::active_tokens();
        if t.glass {
            theme::btn_ghost(t, active)(th, st)
        } else {
            theme::btn_secondary(t, active)(th, st)
        }
    }
    if active {
        Box::new(|th, st| eval(true, th, st))
    } else {
        Box::new(|th, st| eval(false, th, st))
    }
}

/// Zero-sized 1px glass hairline widget (0 heap allocations per divider!).
struct GlassHairline;

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer> for GlassHairline {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Length::Fill, Length::Fixed(1.0))
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::Node::new(limits.resolve(
            Length::Fill,
            Length::Fixed(1.0),
            iced::Size::ZERO,
        ))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::mouse::Cursor,
        _viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        renderer.fill_quad(
            iced::advanced::renderer::Quad {
                bounds: layout.bounds(),
                border: iced::Border::default(),
                shadow: iced::Shadow::default(),
                snap: true,
            },
            Background::Color(theme::glass_fill(0.075)),
        );
    }
}

/// Compact custom rounded progress bar for glass lists (1 tiny alloc vs ~10 nested containers/rows/closures).
struct GlassBar {
    frac: f32,
    hex: u32,
    width: Length,
}

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer> for GlassBar {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(self.width, Length::Fixed(4.0))
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::Node::new(limits.resolve(
            self.width,
            Length::Fixed(4.0),
            iced::Size::ZERO,
        ))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::mouse::Cursor,
        _viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        let pill_border = iced::Border {
            radius: 999.0.into(),
            ..Default::default()
        };
        renderer.fill_quad(
            iced::advanced::renderer::Quad {
                bounds,
                border: pill_border,
                shadow: iced::Shadow::default(),
                snap: true,
            },
            Background::Color(theme::glass_fill(0.09)),
        );
        let fill_w = (bounds.width * self.frac).max(bounds.width * 0.001).min(bounds.width);
        let fill_bounds = iced::Rectangle {
            width: fill_w,
            ..bounds
        };
        let grad = Background::Gradient(iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, theme::rgba(self.hex, 0.45))
                .add_stop(1.0, theme::rgb(self.hex)),
        ));
        renderer.fill_quad(
            iced::advanced::renderer::Quad {
                bounds: fill_bounds,
                border: pill_border,
                shadow: iced::Shadow::default(),
                snap: true,
            },
            grad,
        );
    }
}

/// Hairline between rows in a glass list.
fn hairline<'a>() -> Element<'a, Message> {
    Element::new(GlassHairline)
}

/// Pushes a list row, with a hairline above it on glass (except for the first row).
fn list_push<'a>(
    t: DesignTokens,
    col: Column<'a, Message>,
    idx: usize,
    item: impl Into<Element<'a, Message>>,
) -> Column<'a, Message> {
    let col = if t.glass && idx > 0 {
        col.push(hairline())
    } else {
        col
    };
    col.push(item)
}

/// Slim rounded progress bar for glass lists (in place of the LED segment meter).
fn glass_bar<'a>(frac: f32, hex: u32, width: Length) -> Element<'a, Message> {
    Element::new(GlassBar {
        frac: frac.clamp(0.0, 1.0),
        hex,
        width,
    })
}

/// A small status label: quiet text on glass, the design's chip elsewhere.
fn tag<'a>(
    t: DesignTokens,
    label: impl Into<String>,
    size: f32,
    font: iced::Font,
    color: u32,
    pad: [u16; 2],
    accent: Option<u32>,
) -> Element<'a, Message> {
    let label: String = label.into();
    if t.glass {
        text(label)
            .size(12)
            .font(theme::ui_font(t.design))
            .color(theme::rgb(t.p.ink_3))
            .into()
    } else {
        container(text(label).size(size).font(font).color(theme::rgb(color)))
            .padding(pad)
            .class(theme::chip_cls(accent))
            .into()
    }
}

/// Icon in a tinted chip elsewhere; a bare icon on glass.
fn icon_badge<'a>(
    t: DesignTokens,
    icon: UiIcon,
    hex: u32,
    size: f32,
    pad: u16,
) -> Element<'a, Message> {
    if t.glass {
        icon_canvas(icon, theme::rgb(hex), size + 1.0)
    } else {
        container(icon_canvas(icon, theme::rgb(hex), size))
            .padding(pad)
            .class(theme::chip_cls(Some(hex)))
            .into()
    }
}

/// A settings row with a switch. Glass reads like a modern settings list (label left, switch
/// right, hairlines between rows); other designs keep the switch-first well.
fn switch_row<'a>(
    t: DesignTokens,
    font: iced::Font,
    on: bool,
    msg: Message,
    title: impl Into<String>,
    desc: impl Into<String>,
) -> Element<'a, Message> {
    let p = t.p;
    let copy = column![
        text(title.into())
            .size(if t.glass { 13.0 } else { 12.5 })
            .font(if t.glass {
                theme::ui_font(t.design)
            } else {
                theme::ui_semibold(t.design)
            })
            .color(theme::rgb(p.ink)),
        text(desc.into())
            .size(if t.glass { 11.5 } else { 11.0 })
            .font(font)
            .color(theme::rgb(p.ink_3)),
    ]
    .spacing(if t.glass { 2 } else { 1 })
    .width(Length::Fill);
    if t.glass {
        container(
            row![copy, pill_toggle(t, on, msg)]
                .spacing(16)
                .align_y(Alignment::Center),
        )
        .padding([12, 2])
        .width(Length::Fill)
        .style(list_row_style(t))
        .into()
    } else {
        container(
            row![pill_toggle(t, on, msg), copy]
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding([9, 11])
        .width(Length::Fill)
        .style(theme::well_style(t))
        .into()
    }
}

/// Settings page heading: title plus a one-line description, aligned like the Appearance banner.
fn settings_heading<'a>(t: DesignTokens, title: &'a str, desc: &'a str) -> Element<'a, Message> {
    container(
        column![
            text(title)
                .size(if t.glass { 26 } else { 24 })
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
            text(desc)
                .size(if t.glass { 13.0 } else { 12.5 })
                .font(theme::ui_font(t.design))
                .color(theme::rgb(if t.glass { t.p.ink_3 } else { t.p.ink_2 })),
        ]
        .spacing(4),
    )
    .padding([2, 4])
    .width(Length::Fill)
    .into()
}

/// A labelled settings row with a control on the right (glass settings list).
fn setting_line<'a>(
    t: DesignTokens,
    font: iced::Font,
    title: impl Into<String>,
    hint: Option<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut copy = column![
        text(title.into())
            .size(13)
            .font(font)
            .color(theme::rgb(t.p.ink)),
    ]
    .spacing(2)
    .width(Length::Fill);
    if let Some(h) = hint {
        copy = copy.push(text(h).size(11.5).font(font).color(theme::rgb(t.p.ink_3)));
    }
    container(
        row![copy, control.into()]
            .spacing(16)
            .align_y(Alignment::Center),
    )
    .padding([12, 2])
    .width(Length::Fill)
    .style(list_row_style(t))
    .into()
}

/// Card header: icon and title.
fn card_header<'a>(t: DesignTokens, icon: UiIcon, hex: u32, title: &'a str) -> iced::widget::Row<'a, Message> {
    row![
        icon_canvas(icon, theme::rgb(head_icon(t, hex)), 15.0),
        text(title)
            .size(title_px(t))
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
    ]
    .spacing(if t.glass { 8 } else { 7 })
    .align_y(Alignment::Center)
}

// ===========================================================================
// 1. FANS — FULL-VIEWPORT COOLING COCKPIT
// ===========================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FanSource {
    Live,
    Native,
    Partial,
    Cached,
    Demo,
    Disabled,
    Connecting,
    Offline,
}

impl FanSource {
    fn is_live(self) -> bool {
        matches!(self, Self::Live | Self::Native | Self::Partial)
    }
}

fn fan_source(
    s: &sensors::SensorSnapshot,
    settings: &airglow_core::config::AppSettings,
    fan_temp: Option<f32>,
    failed: bool,
) -> FanSource {
    if s.is_cached_fallback {
        FanSource::Cached
    } else if s.has_live_sensors() {
        // The engine also withholds the fan temperature if the worker has
        // stalled or the PC is waiting for its first post-resume sample.
        if fan_temp.is_none() && airglow_core::fans::source_temp(s, settings.temp_source).is_some()
        {
            FanSource::Cached
        } else if s.thermal_incomplete() {
            FanSource::Partial
        } else if s.has_native_sensors() {
            FanSource::Native
        } else {
            FanSource::Live
        }
    } else if s.native.is_some() {
        FanSource::Offline
    } else if settings.demo_mode && s.online {
        FanSource::Demo
    } else if settings.lhm_url.trim().is_empty() {
        FanSource::Disabled
    } else if failed || s.net_down_bps.is_some() {
        FanSource::Offline
    } else {
        FanSource::Connecting
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TuneReadiness {
    Ready,
    NoSpeedFeedback,
    NeedSensors,
    NeedTemperature,
    ChooseCurve,
    NeedFan,
    NeedHubRpm,
}

fn bulk_fan_counts(headers: &[airglow_core::engine::LhmChannelStatus]) -> (usize, usize) {
    let eligible = headers.iter().filter(|ch| can_auto_enroll(&ch.name, ch.is_pump)).count();
    // Auto also releases a header the user previously configured by hand.
    let controlled = headers
        .iter()
        .filter(|ch| !ch.is_pump && ch.mode != FanChannelMode::Auto)
        .count();
    (eligible, controlled)
}

fn tune_readiness(
    source: FanSource,
    fan_temp: Option<f32>,
    headers: &[airglow_core::engine::LhmChannelStatus],
    has_hub: bool,
    usb_rpms: &[(String, u16)],
) -> TuneReadiness {
    if source != FanSource::Live {
        return TuneReadiness::NeedSensors;
    }
    if fan_temp.is_none() {
        return TuneReadiness::NeedTemperature;
    }
    let spinning_hub = usb_rpms.iter().any(|(_, rpm)| *rpm > 0);
    let mut tested = usize::from(spinning_hub);
    let mut untested = 0;
    for ch in headers
        .iter()
        .filter(|ch| ch.mode == FanChannelMode::Curve && can_auto_enroll(&ch.name, ch.is_pump))
    {
        if ch.rpm.is_some_and(|rpm| rpm > 0) {
            tested += 1;
        } else {
            untested += 1;
        }
    }
    // A Curve header without a tachometer still qualifies for the thermal test.
    if airglow_core::autotune::can_start(fan_temp, tested, untested).is_ok() {
        if untested > 0 {
            TuneReadiness::NoSpeedFeedback
        } else {
            TuneReadiness::Ready
        }
    } else if headers.iter().any(|ch| can_auto_enroll(&ch.name, ch.is_pump)) {
        TuneReadiness::ChooseCurve
    } else if has_hub {
        TuneReadiness::NeedHubRpm
    } else {
        TuneReadiness::NeedFan
    }
}

fn fan_channel_summary(headers: usize, usb: usize, cached: bool) -> String {
    let board = match (headers, cached) {
        (0, _) => return format!("{usb} USB {}", if usb == 1 { "fan" } else { "fans" }),
        (_, true) => "Last readings".to_owned(),
        (1, false) => "1 header".to_owned(),
        (_, false) => format!("{headers} headers"),
    };
    if usb == 0 {
        board
    } else {
        format!("{board} · {usb} USB")
    }
}

fn fan_curve_reading(
    source: FanSource,
    fan_temp: Option<f32>,
    drives_curve: bool,
    duty: u8,
    unit: TempUnit,
) -> String {
    match (source, fan_temp, drives_curve) {
        (_, Some(temp), true) if source.is_live() => {
            format!("{} → {duty}% target", unit.format_temp(temp))
        }
        (_, Some(temp), false) if source.is_live() => format!("{} · Preview", unit.format_temp(temp)),
        (FanSource::Partial, None, _) => "Partial readings".into(),
        (_, None, _) if source.is_live() => "No source reading".into(),
        (FanSource::Cached, _, _) => "Waiting for readings".into(),
        (FanSource::Demo, _, _) => "Demo preview".into(),
        _ if drives_curve => "No live temperature".into(),
        _ => "Curve preview".into(),
    }
}

/// The overview and full editor deliberately use the same event path, curve
/// limits, proposed calibration overlay and drag behavior.
pub(crate) fn curve_editor(
    app: &AirglowApp,
    t: DesignTokens,
    show_marker: bool,
) -> Element<'_, Message> {
    let s = &app.snapshot;
    let settings = &s.config.settings;
    let points = s.config.fan_curves.get(&s.effective_curve)
        .map(Vec::as_slice).unwrap_or_default();
    let curve_canvas = iced::widget::canvas(FanCurveCanvas {
        points,
        current_temp: s.fan_temp.filter(|v| show_marker && v.is_finite()),
        current_duty: s.fan_duty,
        min_fan_duty: settings.fan_min_duty.min(MIN_FAN_DUTY),
        temp_unit: settings.temp_unit,
        palette: t.p,
        accent_override: t.accent_override,
        hysteresis_c: settings.fan_hysteresis_c,
        anim_t: if t.chapters() && !app.motion.ambient() { 0.0 } else { app.anim_t },
        ghost_points: s.fan_tune.result.as_ref()
            .filter(|r| r.curve.as_slice() != points)
            .map(|r| r.curve.as_slice()),
    }).width(Length::Fill).height(Length::Fill);
    Element::from(curve_canvas).map(|m| match m {
        CurveMessage::PointsChanged(pts) => Message::CurveEdited(pts),
    })
}

pub(crate) struct CurveStatus<'a> {
    source: FanSource,
    fan_temp: Option<f32>,
    usb_rpms: &'a [(String, u16)],
    has_hub: bool,
    drives_curve: bool,
    sample: bool,
    suspended: bool,
}

impl CurveStatus<'_> {
    pub(crate) fn marker(&self) -> Option<f32> {
        self.fan_temp.filter(|_| {
            !self.suspended && (self.sample || (self.source.is_live() && self.drives_curve))
        })
    }
}

pub(crate) fn curve_status(app: &AirglowApp) -> CurveStatus<'_> {
    let s = &app.snapshot.sensors;
    let settings = &app.snapshot.config.settings;
    let fan_temp = app.snapshot.fan_temp.filter(|value| value.is_finite());
    let source = if app.engine_dead {
        FanSource::Offline
    } else {
        fan_source(s, settings, fan_temp, app.snapshot.lhm_last_error.is_some())
    };
    let usb_rpms = match app.snapshot.fan_rpm_source {
        FanRpmSource::Usb => app.snapshot.fan_rpms.as_slice(),
        _ => &[],
    };
    let has_hub = !usb_rpms.is_empty()
        || app
            .snapshot
            .hid_devices
            .iter()
            .any(|d| d.online && d.fan_ports > 0);
    let drives_curve = has_hub
        || app
            .snapshot
            .lhm_channels
            .iter()
            .any(|ch| ch.mode == FanChannelMode::Curve);
    let sample = app.tokens().chapters() && crate::launch_flags().preview
        && app.snapshot.fan_rpm_source == FanRpmSource::Demo
        && source == FanSource::Demo && fan_temp.is_some();
    let suspended = app.snapshot.fan_tune.stage.is_running()
        || app.snapshot.safety_override_reason.is_some();
    CurveStatus { source, fan_temp, usb_rpms, has_hub, drives_curve, sample, suspended }
}

pub fn view_fans<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let settings = &app.snapshot.config.settings;
    let unit = settings.temp_unit;
    let status = curve_status(app);
    let show_marker = status.marker().is_some();
    let CurveStatus { source, fan_temp, usb_rpms, has_hub, drives_curve, sample, .. } = status;
    let tune_status = tune_readiness(
        source,
        fan_temp,
        &app.snapshot.lhm_channels,
        has_hub,
        usb_rpms,
    );
    let is_demo_fans = app.snapshot.fan_rpm_source == FanRpmSource::Demo;
    let tuning = app.snapshot.fan_tune.stage.is_running();
    let mono = theme::mono_font();
    let hyst = app.snapshot.config.settings.fan_hysteresis_c;
    let min_fan_duty = app.snapshot.config.settings.fan_min_duty.min(MIN_FAN_DUTY);

    let active_name = &app.snapshot.effective_curve;
    let selected_default_curve = &app.snapshot.config.active_curve;
    let fan_override_active = !app.snapshot.config.automations_paused
        && (app.snapshot.automation_status.fan_winner.is_some()
            || active_name != selected_default_curve);
    // Segmented Curve Preset Bar (`Silent | Balanced | Performance`)
    let narrow_fans = t.chapters() && app.window_size.width < 670.0;
    let short_fan_labels = narrow_fans || t.chapters() && (960.0..1260.0).contains(&app.window_size.width);
    let mut curve_tabs = row![].spacing(3);
    let curve_list = crate::views::curve_choices(app);
    let curve_count = curve_list.len();
    for &(id, short, label) in curve_list {
        let active = active_name == id;
        curve_tabs = curve_tabs.push(
            button(
                text(if short_fan_labels { short } else { label }).size(12.5).font(if active {
                    theme::ui_semibold(t.design)
                } else {
                    font
                }),
            )
            .padding([6, if short_fan_labels { 7 } else { 15 }])
            .class(theme::segmented_pill_cls(active))
            .on_press(Message::SelectFanCurveStatic(id)),
        );
    }

    let mapped_canvas = curve_editor(app, t, show_marker);

    // Temp Source segmented pills
    let mut src_pills = row![].spacing(3);
    for src in TempSource::ALL {
        let active = app.snapshot.config.settings.temp_source == src;
        // Glass uses the short names Settings and the rule composer already use.
        let short = match (src, t.glass || t.chapters()) {
            (TempSource::Max, false) => "Hotter (CPU/GPU)",
            (TempSource::Cpu, false) => "CPU Package",
            (TempSource::Gpu, false) => "GPU Core",
            (TempSource::Max, true) => "CPU/GPU max",
            (TempSource::Cpu, true) => "CPU",
            (TempSource::Gpu, true) => "GPU",
            (TempSource::Liquid, _) => "Coolant",
        };
        src_pills = src_pills.push(
            button(
                text(short).size(11.5).font(if active {
                    theme::ui_semibold(t.design)
                } else {
                    font
                }),
            )
            .padding([5, 11])
            .class(theme::segmented_pill_cls(active))
            .on_press(Message::SelectTempSource(src)),
        );
    }

    let reading = if tuning {
        "Auto-tune in progress".to_owned()
    } else if app.snapshot.safety_override_reason.is_some() {
        "Safety override".to_owned()
    } else if let Some(val) = fan_temp.filter(|_| sample) {
        let mode = if app.cooling.testing() { "Test" } else { "Sample" };
        format!("{mode} {} → {}%", unit.format_temp(val), app.snapshot.fan_duty)
    } else {
        fan_curve_reading(source, fan_temp, drives_curve, app.snapshot.fan_duty, unit)
    };
    let following = match tune_status {
        _ if sample => "Drag a point to change speed. Double-click to add one. Right-click to remove it.",
        _ if source == FanSource::Partial => missing_temperature_hint(s),
        _ if source == FanSource::Native && fan_temp.is_none() => "Choose a source with a temperature reading below.",
        TuneReadiness::NeedTemperature => "Choose a sensor with a live temperature below.",
        _ => "Drag a point to adjust speed. Double-click to add one or right-click to remove it.",
    };

    // Four presets (with Tuned) no longer fit beside the title in a narrow window: they move
    // to their own line under the hint there instead of running off the card.
    let tabs_inline = !narrow_fans && (curve_count <= 3 || app.window_size.width >= 1280.0);
    let tabs_el = container(curve_tabs)
        .padding(3)
        .style(theme::segmented_track_style(t));
    let (inline_tabs, below_tabs) = if tabs_inline {
        (Some(tabs_el), None)
    } else {
        (None, Some(tabs_el))
    };
    let indent = |left: f32| iced::Padding {
        left,
        ..Default::default()
    };

    let hero_head: Element<'a, Message> = if narrow_fans {
        column![
            row![text("Fans").font(theme::ui_semibold(t.design)).size(20),
                text(reading).size(12.5).color(theme::rgb(p.ink_2))].spacing(8)
                .align_y(Alignment::Center).wrap(),
            text(following).size(12).color(theme::rgb(p.ink_2)),
            below_tabs,
        ].spacing(6).into()
    } else if t.glass {
        // Title, live reading and presets share one line; the hint gets the full width below
        // so it stays at one or two lines even in a narrow window.
        column![
            row![
                icon_canvas(UiIcon::Fans, theme::rgb(p.ink_2), 20.0),
                text("Fans")
                    .size(22)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
            ]
            .push(inline_tabs)
            .spacing(12)
            .align_y(Alignment::Center),
            container(
                row![
                    text(reading)
                        .size(12.5)
                        .font(row_name_font(t))
                        .color(theme::rgb(p.ink))
                        .wrapping(iced::widget::text::Wrapping::None),
                    text(following)
                        .size(12.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3))
                        .width(Length::Fill),
                ]
                .spacing(12),
            )
            .padding(indent(32.0)),
        ]
        .push(below_tabs.map(|tabs| container(tabs).padding(iced::Padding {
            top: 6.0,
            ..indent(32.0)
        })))
        .spacing(2)
        .into()
    } else {
        // Title, live reading and presets on one line; the hint spans the full width below.
        column![
            row![
                icon_canvas(UiIcon::Fans, theme::rgb(t.data_primary), 20.0),
                text("Fans")
                    .size(21)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                container(
                    text(reading)
                        .size(11)
                        .font(mono)
                        .color(theme::rgb(t.data_primary))
                        .wrapping(iced::widget::text::Wrapping::None),
                )
                .padding([3, 10])
                .class(theme::chip_cls(Some(t.data_primary))),
                Space::new().width(Length::Fill),
            ]
            .push(inline_tabs)
            .spacing(10)
            .align_y(Alignment::Center),
            container(
                text(following)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3))
                    .width(Length::Fill),
            )
            .padding(indent(30.0)),
        ]
        .push(below_tabs.map(|tabs| container(tabs).padding(iced::Padding {
            top: 6.0,
            ..indent(30.0)
        })))
        .spacing(2)
        .into()
    };

    let override_banner: Option<Element<'a, Message>> = fan_override_active.then(|| {
        let msg = if active_name != selected_default_curve {
            format!(
                "Automation override active — running {} curve (selected default: {}).",
                cap_first(active_name),
                cap_first(selected_default_curve)
            )
        } else {
            format!(
                "Automation rule active — holding {} curve.",
                cap_first(active_name)
            )
        };
        container(
            row![
                status_dot(p.warm, 6.5),
                text(msg)
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2))
                    .width(Length::Fill),
                button(text("Pause automations").size(11).font(font))
                    .padding([4, 10])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::SetAutomationsPaused(true)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([6, 11])
        .width(Length::Fill)
        .style(theme::banner_style(t, p.warm))
        .into()
    });

    let curve_card_h = if narrow_fans { if fan_override_active { 516.0 } else { 425.0 } }
        else if t.chapters() && app.window_size.height>900.0 {
            (app.window_size.height-360.0).clamp(540.0,1120.0)
        }
        else { (app.window_size.height - 280.0).clamp(310.0, 540.0) };
    let curve_hero_card = container(
        column![
            hero_head,
        ]
        .push(override_banner)
        .push(
            container(mapped_canvas)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(theme::bento_stage_well_style(t)),
        )
        .push({
                let reset_btn = button(
                    row![
                        icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 13.0),
                        text("Reset curve").size(12).font(font),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([6, 13])
                .class(theme::btn_secondary_cls(false))
                .on_press_maybe(
                    matches!(active_name.as_str(), "silent" | "balanced" | "performance")
                        .then(|| Message::ResetFanCurve(active_name.clone())),
                );
                let footer: Element<'a, Message> = if narrow_fans {
                    column![
                        row![text("Sensor source").size(12.5),Space::new().width(Length::Fill),reset_btn]
                            .align_y(Alignment::Center),
                        src_pills.wrap().vertical_spacing(4),
                    ].spacing(5).into()
                } else if t.glass {
                    // The source picker wraps under its label in a narrow window, so the
                    // reset button always stays on screen.
                    row![
                        row![
                            text("Sensor source")
                                .size(12)
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                            container(src_pills)
                                .padding(3)
                                .style(theme::segmented_track_style(t)),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .wrap()
                        .vertical_spacing(8),
                        reset_btn,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .into()
                } else {
                    row![
                        row![
                            text("Sensor source:")
                                .size(12)
                                .font(theme::ui_semibold(t.design))
                                .color(theme::rgb(p.ink_2)),
                            container(src_pills)
                                .padding(3)
                                .style(theme::segmented_track_style(t)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .wrap()
                        .vertical_spacing(6),
                        reset_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                };
                footer
            })
        .spacing(if t.glass { 14 } else { 11 })
        .height(Length::Fill),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .height(Length::Fixed(curve_card_h))
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    // Live Thermal Session Recorder Card
    let rec_on = app.snapshot.cooling_recording;
    let rec_status = if rec_on {
        format!("Recording · {} samples", app.snapshot.cooling_sample_count)
    } else {
        match app.snapshot.cooling_session_count {
            0 => "No saved sessions".to_owned(),
            1 => "1 saved session".to_owned(),
            n => format!("{n} saved sessions"),
        }
    };

    let mut recorder_col = column![
        row![
            status_dot(if rec_on { p.hot } else { p.ink_3 }, 8.5),
            column![
                text("Thermal recorder")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                text(rec_status)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(
                row![
                    icon_canvas(
                        if rec_on { UiIcon::Stop } else { UiIcon::Record },
                        if rec_on { theme::danger_ink(t) } else { theme::rgb(t.primary_ink) },
                        12.5,
                    ),
                    text(if rec_on {
                        "Stop recording"
                    } else {
                        "Start recording"
                    })
                    .size(12)
                    .font(theme::ui_semibold(t.design)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([7, 14])
            .style(move |th, st| {
                if rec_on {
                    theme::btn_danger(t)(th, st)
                } else {
                    theme::btn_primary(t)(th, st)
                }
            })
            .on_press(Message::ToggleCoolingRecording),
            button(text("Export CSV").size(12).font(font))
                .padding([7, 13])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::ExportCoolingCsv),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(8);

    let rec_note = match source {
        FanSource::Live | FanSource::Native => None,
        FanSource::Partial => Some("Some temperatures are missing from this recording."),
        FanSource::Demo => Some("Temperature readings in this recording are simulated."),
        FanSource::Cached => Some("Temperature readings may repeat until sensors reconnect."),
        _ => Some("Temperature data will be missing until sensors connect."),
    };
    if let Some(note) = rec_note {
        recorder_col = recorder_col.push(text(note).size(12).font(font).color(theme::rgb(p.ink_2)));
    }

    if let Some(err) = app.snapshot.cooling_last_error.as_deref() {
        recorder_col = recorder_col.push(
            container(
                row![
                    status_dot(p.warm, 6.5),
                    text(err)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.warm))
                        .width(Length::Fill),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.warm)),
        );
    }

    if !app.snapshot.cooling_sessions.is_empty() {
        let mut sess_row = row![].spacing(8);
        for sess in app.snapshot.cooling_sessions.iter().take(3) {
            let cpu_s = sess
                .cpu_max
                .map(|v| format!("CPU {}", unit.format_temp(v as f32)))
                .unwrap_or_else(|| "CPU —".to_string());
            let gpu_s = sess
                .gpu_max
                .map(|v| format!("GPU {}", unit.format_temp(v as f32)))
                .unwrap_or_else(|| "GPU —".to_string());
            let name: Cow<'_, str> = if sess.annotation.is_empty() {
                Cow::Owned(format!("Run {}", sess.id.chars().take(6).collect::<String>()))
            } else {
                truncate_str(&sess.annotation, 16)
            };
            sess_row = sess_row.push(
                container(
                    column![
                        row![
                            text(name)
                                .size(11.5)
                                .font(theme::ui_semibold(t.design))
                                .color(theme::rgb(p.ink))
                                .width(Length::Fill),
                            button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_3), 10.5))
                                .padding([2, 4])
                                .class(quiet_btn_cls(false))
                                .on_press(Message::DeleteCoolingSession(sess.id.clone())),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                        text(format!(
                            "{:.0}s · {cpu_s} · {gpu_s}",
                            sess.duration_seconds
                        ))
                        .size(10.5)
                        .font(mono)
                        .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(2),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
            );
        }
        recorder_col = recorder_col.push(sess_row);
    }

    let recorder_card = container(recorder_col)
        .padding(gpad(t, 14, 16))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let stacked_fans = app.window_size.width < 960.0
        || (t.chapters() && app.window_size.height < 590.0);
    let tune_card = if sample && crate::launch_flags().preview && !tuning
        && app.snapshot.fan_tune.result.is_none() {
        crate::chapters::heat_test(app,t)
    } else {
        fan_tune_card(app, t, font, source, tune_status)
    };


    // -----------------------------------------------------------------------
    // RIGHT COLUMN (`FillPortion(5)`): Telemetry Strip + Tactile Channel Cards + Hysteresis
    // -----------------------------------------------------------------------
    let mini_thermal_pill = |label: &'static str,
                             val: Option<String>,
                             sub: Option<String>,
                             samples: &'a [f32],
                             range: (f32, f32),
                             accent: u32,
                             val_col: u32| {
        let title = row![
            text(label)
                .size(12)
                .font(row_name_font(t))
                .color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
        ]
        .push(sub.map(|value| text(value).size(11).font(font).color(theme::rgb(p.ink_3))))
        .align_y(Alignment::Center);
        let mut content = column![title].spacing(4);
        let chart_height = if t.glass { 30.0 } else { 34.0 };
        if let Some(value) = val {
            content = content.push(
                text(value)
                    .size(if t.chapters() && app.window_size.width >= 1230.0 { 32 } else if t.glass { 27 } else { 23 })
                    .font(if t.glass || t.chapters() {
                        theme::numeral_light(t.design)
                    } else {
                        theme::ui_bold(t.design)
                    })
                    .color(theme::rgb(val_col))
                    .wrapping(iced::widget::text::Wrapping::None),
            );
            if samples.len() >= 2 {
                content = content.push(
                    iced::widget::canvas(SparklineCanvas {
                        samples,
                        min_val: range.0,
                        max_val: range.1,
                        color: accent,
                        palette: p,
                        accent_override: t.accent_override,
                        anim_t: app.anim_t,
                        show_halo: source.is_live(),
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(chart_height)),
                );
            } else {
                content = content.push(Space::new().height(chart_height));
            }
        } else {
            content = content.push(
                container(
                    text("No reading")
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                )
                .center_y(Length::Fill),
            );
        }
        container(content)
            .padding(gpad(t, 11, 14))
            .width(Length::Fill)
            .height(Length::Fixed(116.0))
            .class(theme::rich_instrument_card_cls(card_tint(t, accent), false))
    };

    let telemetry_strip: Element<'a, Message> = if source.is_live() || source == FanSource::Demo {
        let missing = s.thermal_status();
        let watts = |w: f32| format!("{w:.0} W");
        let extra = |w: Option<f32>, partial: bool| {
            if t.chapters() && source == FanSource::Demo {
                None
            } else if source == FanSource::Demo {
                Some("Demo".to_owned())
            } else if partial {
                Some("Partial".to_owned())
            } else if app.window_size.width >= 1200.0 || stacked_fans {
                w.map(watts)
            } else {
                None
            }
        };
        let cpu_pill = mini_thermal_pill(
            "CPU",
            s.cpu_temp.map(|temp| unit.format_temp(temp)),
            extra(s.cpu_power_w, missing.cpu_missing),
            &app.snapshot.cpu_temp_history,
            (25.0, 95.0),
            t.data_primary,
            thermal_temp_color(s.cpu_temp, t, p.ink),
        );
        let gpu_pill = mini_thermal_pill(
            "GPU",
            s.gpu_temp.map(|temp| unit.format_temp(temp)),
            extra(s.gpu_power_w, missing.gpu_missing),
            &app.snapshot.gpu_temp_history,
            (25.0, 95.0),
            t.data_secondary,
            thermal_temp_color(s.gpu_temp, t, p.ink),
        );
        let third = if s.has_native_sensors() && s.liquid_temp.is_some() {
            mini_thermal_pill(
                "Coolant", s.liquid_temp.map(|v| unit.format_temp(v)), extra(None, missing.liquid_missing), &[], (20.0, 60.0),
                p.brass_hi, if s.liquid_temp.is_some_and(|v| v >= SAFETY_LIQUID_TEMP_C) { p.hot } else { p.ink },
            )
        } else if s.has_native_sensors() && s.gpu_hotspot.is_some() {
            mini_thermal_pill(
                "Hotspot", s.gpu_hotspot.map(|v| unit.format_temp(v)), extra(None, missing.hotspot_missing),
                &app.snapshot.gpu_hotspot_history, (25.0, 115.0), p.brass_hi,
                if s.gpu_hotspot.is_some_and(|v| v >= SAFETY_HOTSPOT_TEMP_C) { p.hot } else { p.ink },
            )
        } else if s.has_native_sensors() {
            mini_thermal_pill(
                "Drive", s.ssd_temp.map(|v| unit.format_temp(v)), None,
                &app.snapshot.ssd_temp_history, (20.0, 85.0), p.brass_hi, p.ink,
            )
        } else {
            mini_thermal_pill(
                "Est. power",
                s.total_power_w.map(watts),
                extra(None, false),
                &app.snapshot.total_power_history,
                (0.0, app.snapshot.power_peak_w.max(240.0)),
                p.brass_hi,
                p.ink,
            )
        };
        row![cpu_pill, gpu_pill, third].spacing(t.sp(10)).into()
    } else {
        let (headline, detail) = match source {
            _ if crate::launch_flags().preview => (
                "Sample temperatures are off",
                "You can still compare curves. Turn on sample readings to see temperatures, power and fan speeds.",
            ),
            FanSource::Cached => (
                "Waiting for fresh temperatures",
                "The last readings may be outdated. Airglow is reconnecting automatically.",
            ),
            _ if s.native.is_some() => (
                "No Linux temperatures available",
                "Airglow checks Linux sensors automatically. View Devices to see which readings are available.",
            ),
            FanSource::Disabled => (
                "Temperature sensors are off",
                "Enter the LibreHardwareMonitor web server address to see live temperatures.",
            ),
            FanSource::Connecting => (
                "Checking temperature sensors",
                "Waiting for the first reading from LibreHardwareMonitor.",
            ),
            _ => (
                "Temperature sensors offline",
                "Check the server address and make sure the LibreHardwareMonitor web server is running.",
            ),
        };
        let status = column![
            row![
                status_dot(
                    if source == FanSource::Connecting {
                        p.ink_3
                    } else {
                        p.warm
                    },
                    7.0
                ),
                text(headline)
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(detail).size(12).font(font).color(theme::rgb(p.ink_2)),
            button(
                text(if crate::launch_flags().preview {
                    "Show sample readings"
                } else {
                    "Sensor settings"
                })
                .size(12)
                .font(theme::ui_semibold(t.design))
            )
            .padding([6, 12])
            .class(theme::btn_secondary_cls(false))
            .on_press(if crate::launch_flags().preview {
                Message::ToggleDemoMode(true)
            } else {
                Message::JumpSettingsSection(SettingsSection::SensorsDevices)
            }),
        ]
        .spacing(8);
        container(status)
            .padding(gpad(t, 14, 16))
            .width(Length::Fill)
            .class(theme::rich_instrument_card_cls(card_tint(t, p.warm), false))
            .into()
    };

    // Tactile Fan Channel Cards (`Curve | Steady | Auto`)
    let mut channels_list = column![].spacing(list_gap(t, 9));
    if t.chapters() && !is_demo_fans && !app.engine_dead
        && let Some(idx) = app.cooling.channel
        && let Some((name, rpm)) = app.snapshot.fan_rpms.get(idx)
    {
        channels_list = channels_list.push(crate::chapters::channel_trace(app, t, name, *rpm, idx));
    }
    if !app.snapshot.lhm_channels.is_empty() {
        let (fan_count, controlled) = bulk_fan_counts(&app.snapshot.lhm_channels);
        if fan_count > 0 && controlled == 0 && source == FanSource::Live && fan_temp.is_some() {
            let opt_title = format!(
                "{fan_count} recognized fan {} on BIOS Auto",
                if fan_count == 1 { "header is" } else { "headers are" }
            );
            let opt_sub = if fan_count < app.snapshot.lhm_channels.len() {
                "Enable the curve for these fans. Pumps and unrecognized headers stay unchanged."
            } else {
                "Use the Airglow curve for these fans or choose a mode for each header below."
            };
            let stacked = fans_setup_actions_stacked(app);
            let opt_copy = column![
                text(opt_title)
                    .size(12.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                text(opt_sub)
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2))
                    .width(Length::Fill),
            ]
            .spacing(3);
            let opt_btn_label = text("Enable Airglow curve")
                .size(12)
                .font(theme::ui_semibold(t.design));
            let opt_btn = if stacked {
                button(container(opt_btn_label).center_x(Length::Fill))
                    .padding([8, 14])
                    .width(Length::Fill)
                    .style(theme::btn_primary(t))
                    .on_press(Message::ToggleLhmFanControl(true))
            } else {
                button(opt_btn_label)
                    .padding([7, 14])
                    .style(theme::btn_primary(t))
                    .on_press(Message::ToggleLhmFanControl(true))
            };
            let opt_content: Element<'a, Message> = if stacked {
                column![opt_copy, opt_btn].spacing(8).into()
            } else {
                row![opt_copy.width(Length::Fill), opt_btn]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .into()
            };
            channels_list = channels_list.push(
                container(opt_content)
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(theme::banner_style(t, t.data_primary)),
            );
        }
        for (ch_idx, ch) in app.snapshot.lhm_channels.iter().enumerate() {
            let is_auto = matches!(ch.mode, FanChannelMode::Auto);
            let is_curve = matches!(ch.mode, FanChannelMode::Curve);
            let steady_duty = match ch.mode {
                FanChannelMode::Steady { duty } => Some(duty),
                _ => None,
            };

            let duty_val = ch.duty.unwrap_or_default().clamp(0.0, 100.0);
            let rpm_str: Cow<'static, str> = ch
                .rpm
                .map(|r| Cow::Owned(format!("{r} RPM")))
                .unwrap_or(Cow::Borrowed("No RPM"));
            let badge_accent = if ch.is_pump {
                t.pink_rose
            } else {
                t.data_primary
            };

            let default_steady = ch
                .duty
                .unwrap_or(app.snapshot.fan_duty as f32)
                .round()
                .clamp(min_fan_duty as f32, 100.0) as u8;
            let mode_seg = container(
                row![
                    button(text("Curve").size(11).font(font))
                        .padding([4, 10])
                        .class(theme::segmented_pill_cls(is_curve))
                        .on_press(Message::SetFanChannelMode(ch.id.clone(), FanChannelMode::Curve)),
                    button(text("Steady").size(11).font(font))
                        .padding([4, 10])
                        .class(theme::segmented_pill_cls(steady_duty.is_some()))
                        .on_press(Message::SetFanChannelMode(
                            ch.id.clone(),
                            FanChannelMode::Steady {
                                duty: steady_duty.unwrap_or(default_steady),
                            },
                        )),
                    button(text("Auto").size(11).font(font))
                        .padding([4, 10])
                        .class(theme::segmented_pill_cls(is_auto))
                        .on_press(Message::SetFanChannelMode(ch.id.clone(), FanChannelMode::Auto)),
                ]
                .spacing(2),
            )
            .padding(2)
            .style(theme::segmented_track_style(t));

            let ch_title: Cow<'a, str> = if ch.is_pump && !ascii_contains_ignore_case(&ch.name, "pump") {
                Cow::Owned(format!("{} · Pump", ch.name))
            } else {
                Cow::Borrowed(ch.name.as_str())
            };
            let duty_pct_lbl = if ch.duty.is_some() {
                pct_cow(duty_val.round() as u8)
            } else {
                Cow::Borrowed("—")
            };

            let mut ch_col = if t.glass {
                column![
                    row![
                        icon_canvas(UiIcon::Fans, theme::rgb(badge_accent), 16.0),
                        column![
                            text(ch_title)
                                .size(13.5)
                                .font(row_name_font(t))
                                .color(theme::rgb(p.ink)),
                            text(truncate_str(&ch.hardware, 30))
                                .size(11)
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        mode_seg,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                    row![
                        Space::new().width(Length::Fixed(16.0)),
                        text(rpm_str)
                            .size(12)
                            .font(mono)
                            .color(theme::rgb(p.ink_2))
                            .width(Length::Fixed(78.0)),
                        glass_bar(duty_val / 100.0, badge_accent, Length::Fill),
                        text(duty_pct_lbl)
                            .size(12)
                            .font(mono)
                            .color(theme::rgb(p.ink))
                            .align_x(Alignment::End)
                            .width(Length::Fixed(40.0)),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                ]
                .spacing(10)
            } else {
            let meter = iced::widget::canvas(BarMeterCanvas {
                fraction: if duty_val <= 0.5 {
                    0.0
                } else {
                    (duty_val / 100.0).clamp(0.02, 1.0)
                },
                accent: badge_accent,
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: true,
            })
            .width(Length::Fill)
            .height(Length::Fixed(18.0));

            column![
                row![
                    container(icon_canvas(UiIcon::Fans, theme::rgb(badge_accent), 15.0))
                        .padding(6)
                        .class(theme::chip_cls(Some(badge_accent))),
                    column![
                        row![
                            text(ch_title)
                                .size(13.5)
                                .font(theme::ui_semibold(t.design))
                                .color(theme::rgb(p.ink)),
                        ]
                        .align_y(Alignment::Center),
                        text(truncate_str(&ch.hardware, 28))
                            .size(10.5)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                    mode_seg,
                ]
                .spacing(9)
                .align_y(Alignment::Center),
                row![
                    text(rpm_str)
                        .size(13)
                        .font(mono)
                        .color(theme::rgb(p.ink))
                        .width(Length::Fixed(86.0)),
                    meter,
                    container(
                        text(duty_pct_lbl)
                            .size(11)
                            .font(mono)
                            .color(theme::rgb(badge_accent)),
                    )
                    .padding([2, 8])
                    .class(theme::chip_cls(Some(badge_accent))),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(8)
            };

            if let Some(duty) = steady_duty {
                let channel_id = ch.id.clone();
                let mut duty_row = row![].spacing(8).align_y(Alignment::Center);
                if t.glass {
                    // Line the slider up under the reading row.
                    duty_row = duty_row.push(Space::new().width(Length::Fixed(20.0)));
                }
                ch_col = ch_col.push(
                    duty_row
                        .push(
                            text("Fixed duty")
                                .size(11)
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                        )
                        .push(
                            slider(
                                (min_fan_duty as f32)..=100.0,
                                duty.max(min_fan_duty) as f32,
                                move |v| {
                                    Message::SetFanChannelMode(
                                        channel_id.clone(),
                                        FanChannelMode::Steady {
                                            duty: v.round().clamp(min_fan_duty as f32, 100.0) as u8,
                                        },
                                    )
                                },
                            )
                            .style(theme::slider_style(t))
                            .width(Length::Fill),
                        )
                        .push(
                            text(pct_cow(duty))
                                .size(11)
                                .font(mono)
                                .color(theme::rgb(if t.glass { p.ink } else { p.brass_hi })),
                        ),
                );
            }
            if let Some(err) = &ch.error {
                ch_col = ch_col.push(
                    text(format!("Notice: {err}"))
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.warm)),
                );
            }

            if t.glass {
                channels_list = list_push(
                    t,
                    channels_list,
                    ch_idx,
                    ch_col.padding([12, 2]).width(Length::Fill),
                );
            } else {
                channels_list = list_push(
                    t,
                    channels_list,
                    ch_idx,
                    container(ch_col)
                        .padding([11, 11])
                        .width(Length::Fill)
                        .style(list_row_style(t)),
                );
            }
        }
    }
    if app.snapshot.lhm_channels.is_empty() || !usb_rpms.is_empty() {
        let speeds = if is_demo_fans {
            app.snapshot.fan_rpms.as_slice()
        } else {
            usb_rpms
        };
        for (idx, (label, rpm)) in speeds.iter().enumerate() {
            if t.chapters() && is_demo_fans {
                if idx > 0 {
                    channels_list = channels_list.push(crate::views::rule_line(theme::rgb(t.line_soft),true));
                }
                channels_list = channels_list.push(crate::chapters::channel_trace(app,t,label,*rpm,idx));
                continue;
            }
            let is_pump = ascii_contains_ignore_case(label, "pump")
                || ascii_contains_ignore_case(label, "aio");
            let badge_accent = if is_pump {
                t.pink_rose
            } else if idx % 2 == 0 {
                t.data_primary
            } else {
                t.data_secondary
            };
            let target = app.snapshot.fan_duty as f32;
            let meter = iced::widget::canvas(BarMeterCanvas {
                fraction: (target / 100.0).clamp(0.0, 1.0),
                accent: badge_accent,
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: true,
            })
            .width(Length::Fill)
            .height(Length::Fixed(18.0));

            let channel_sub = if is_demo_fans {
                "Demo mode · Simulated".to_owned()
            } else if tuning {
                "USB fan target · Auto-tune".to_owned()
            } else if fan_temp.is_none() || !source.is_live() {
                "USB fan target · No live temperature".to_owned()
            } else {
                format!("USB fan target · {}", cap_first(active_name))
            };
            let badge_tint = if is_demo_fans { p.warm } else { p.brass };
            let badge_ink = if is_demo_fans { p.warm } else { p.brass_hi };
            let mode_badge = container(
                text(if is_demo_fans { "Simulated" } else { "USB" })
                    .size(10.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(badge_ink)),
            )
            .padding([3, 9])
            .class(theme::chip_cls(Some(badge_tint)));

            if t.glass {
                let fan_accent = if is_pump { t.pink_rose } else { t.data_primary };
                channels_list = list_push(
                    t,
                    channels_list,
                    app.snapshot.lhm_channels.len() + idx,
                    container(
                        column![
                            row![
                                icon_canvas(UiIcon::Fans, theme::rgb(fan_accent), 16.0),
                                column![
                                    text(label.clone())
                                        .size(13.5)
                                        .font(row_name_font(t))
                                        .color(theme::rgb(p.ink)),
                                    text(channel_sub)
                                        .size(11)
                                        .font(font)
                                        .color(theme::rgb(if is_demo_fans { p.warm } else { p.ink_3 })),
                                ]
                                .spacing(2)
                                .width(Length::Fill),
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center),
                            row![
                                Space::new().width(Length::Fixed(16.0)),
                                text(format!("{rpm} RPM"))
                                    .size(12)
                                    .font(mono)
                                    .color(theme::rgb(p.ink_2))
                                    .width(Length::Fixed(78.0)),
                                glass_bar(target / 100.0, fan_accent, Length::Fill),
                                text(format!("{}%", app.snapshot.fan_duty))
                                    .size(12)
                                    .font(mono)
                                    .color(theme::rgb(p.ink))
                                    .align_x(Alignment::End)
                                    .width(Length::Fixed(40.0)),
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        ]
                        .spacing(10),
                    )
                    .padding([12, 2])
                    .width(Length::Fill)
                    .style(list_row_style(t)),
                );
                continue;
            }

            channels_list = channels_list.push(
                container(
                    column![
                        row![
                            container(icon_canvas(
                                UiIcon::Fans,
                                theme::rgb(badge_accent),
                                14.5
                            ))
                            .padding(5)
                            .class(theme::chip_cls(Some(badge_accent))),
                            column![
                                text(label.clone())
                                    .size(13)
                                    .font(theme::ui_semibold(t.design))
                                    .color(theme::rgb(p.ink)),
                                text(channel_sub)
                                    .size(10.5)
                                    .font(font)
                                    .color(theme::rgb(if is_demo_fans { p.warm } else { p.ink_3 })),
                            ]
                            .spacing(1)
                            .width(Length::Fill),
                            mode_badge,
                        ]
                        .spacing(9)
                        .align_y(Alignment::Center),
                        row![
                            text(format!("{rpm} RPM"))
                                .size(13)
                                .font(mono)
                                .color(theme::rgb(p.ink))
                                .width(Length::Fixed(86.0)),
                            meter,
                            container(
                                text(format!("{}%", app.snapshot.fan_duty))
                                    .size(11)
                                    .font(mono)
                                    .color(theme::rgb(badge_accent)),
                            )
                            .padding([2, 8])
                            .class(theme::chip_cls(Some(badge_accent))),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(7),
                )
                .padding(11)
                .width(Length::Fill)
                .style(theme::well_style(t)),
            );
        }

        if s.native.is_some() {
            // Hardware-monitor tachometers are independent of USB fan targets.
            // Never draw a control or an inferred duty next to a measured RPM.
            for (i, fan) in s.readings.iter().filter(|r| r.sensor_type == "fan").enumerate() {
                let speed = row![
                    icon_canvas(UiIcon::Fans, theme::rgb(t.data_secondary), 16.0),
                    column![
                        text(fan.name.as_str()).size(13).font(row_name_font(t)).color(theme::rgb(p.ink)),
                        text(fan.hardware.as_ref()).size(11).font(font).color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    text(format!("{:.0} RPM", fan.value)).size(13).font(mono).color(theme::rgb(p.ink)),
                ].spacing(10).align_y(Alignment::Center);
                channels_list = list_push(
                    t, channels_list, usb_rpms.len() + i,
                    container(speed).padding([11, 6]).width(Length::Fill).style(list_row_style(t)),
                );
            }
            let note = if s.readings.iter().any(|r| r.sensor_type == "fan") {
                "Linux reports these speeds in read-only mode. Airglow can change speed on supported USB controllers."
            } else {
                "Linux currently reports no fan speeds. Airglow will check again automatically."
            };
            channels_list = channels_list.push(
                text(note).size(12).font(font).color(theme::rgb(p.ink_2)),
            );
        } else if app.snapshot.lhm_channels.is_empty() && !crate::launch_flags().preview {
            let setup = &app.setup;
            let lhm_live = source.is_live() && s.lhm_connected;
            let reboot_note = setup.reboot_note_visible_for(
                lhm_live,
                windows_openrgb_check(app).ready(),
                settings.openrgb_enabled,
            );
            let offer_install = cfg!(windows)
                && is_default_lhm_url(&settings.lhm_url)
                && matches!(source, FanSource::Offline | FanSource::Demo)
                && !reboot_note;
            let mut hint = column![].spacing(10);
            if app.snapshot.fan_rpms.is_empty() || (is_demo_fans && !has_hub) {
                let item = |icon, name, detail| {
                    row![
                        icon_canvas(icon, theme::rgb(t.data_secondary), 17.0),
                        column![
                            text(name)
                                .size(13)
                                .font(theme::ui_semibold(t.design))
                                .color(theme::rgb(p.ink)),
                            text(detail).size(12).font(font).color(theme::rgb(p.ink_2)),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                    ]
                    .spacing(10)
                };
                let board_hint = if lhm_live {
                    "LibreHardwareMonitor is online but reports no adjustable headers. Check the controls it exposes on your board."
                } else if offer_install {
                    "Full install sets up LibreHardwareMonitor, fan control and OpenRGB. Windows will ask for administrator approval."
                } else if cfg!(target_os = "linux") {
                    "Airglow reads Linux fan speeds automatically. Use a supported USB controller to change speeds."
                } else {
                    "Check the sensor connection to find adjustable fan and pump headers on your motherboard."
                };
                let usb_hint = if has_hub {
                    "A USB controller is connected. Check its fan connections, then rescan to look for speed readings."
                } else {
                    "Connect a supported USB fan controller, then rescan to find its fans."
                };
                hint = hint
                    .push(item(UiIcon::Fans, "Motherboard headers", board_hint))
                    .push(item(UiIcon::Devices, "USB controller", usb_hint));
            }
            let mut actions = row![].spacing(8).align_y(Alignment::Center);
            if offer_install || setup.busy {
                let label =
                    fans_setup_label(setup.backend.as_ref(), setup.busy, setup.op, reboot_note);
                actions = actions.push(if setup.checking() || setup.check_failed() {
                    setup_check_action(t, setup.busy, setup.checking(), false)
                } else {
                    setup_primary_action(t, label, !setup.can_install(), false, true)
                });
            }
            if !setup.busy {
                actions = actions.push(
                    button(
                        row![
                            icon_canvas(UiIcon::Refresh, theme::rgb(p.ink_2), 13.0),
                            text("Rescan").size(12).font(theme::ui_semibold(t.design)),
                        ]
                        .align_y(Alignment::Center)
                        .spacing(6),
                    )
                    .padding([7, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::RescanHardware),
                );
                if !offer_install {
                    let (title, action) = if lhm_live {
                        ("View devices", Message::SelectTab(crate::Tab::Devices))
                    } else {
                        (
                            "Setup guide",
                            Message::OpenSetupGuide(crate::SetupGoal::Cooling),
                        )
                    };
                    actions = actions.push(
                        button(text(title).size(12).font(theme::ui_semibold(t.design)))
                            .padding([7, 12])
                            .style(theme::btn_primary(t))
                            .on_press(action),
                    );
                }
            }
            hint = hint.push(actions.wrap().vertical_spacing(8));
            if setup.busy {
                hint = hint.push(
                    text(setup.phase_text().to_owned())
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                );
            } else if let Some(err) = setup.error_message() {
                hint = hint.push(
                    text(err.to_owned())
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.warm)),
                );
            } else if reboot_note {
                hint = hint.push(
                    text(format!(
                        "Restart Windows to finish setup. {}",
                        setup.reboot_detail_text()
                    ))
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.warm)),
                );
            }
            channels_list = channels_list.push(
                container(hint)
                    .padding(if t.glass { [12, 2] } else { [8, 10] })
                    .width(Length::Fill)
                    .style(list_row_style(t)),
            );
        } else if crate::launch_flags().preview && !settings.demo_mode {
            channels_list = channels_list.push(
                text("Turn on sample readings to see example fan speeds while you edit the curve.")
                    .size(12.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
            );
        }
    }

    let channels_body: Element<'a, Message> = if stacked_fans {
        channels_list.into()
    } else {
        theme::styled_scrollable(
            container(channels_list)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
            t,
        )
        .id(crate::chapters::channel::LIST)
        .height(Length::Fill)
        .into()
    };
    let channels_hdr: Element<'a, Message> = {
        let title_grp = row![
            icon_canvas(UiIcon::Sliders, theme::rgb(head_icon(t, t.data_secondary)), 15.0),
            text("Fan and pump channels")
                .size(title_px(t))
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center);
        let count = app.snapshot.lhm_channels.len();
        let native_fans = s.readings.iter().filter(|r| s.has_native_sensors() && r.sensor_type == "fan").count();
        let (label, tone) = if native_fans > 0 {
            let mut label = format!("{native_fans} read-only");
            if !usb_rpms.is_empty() {
                label.push_str(&format!(" · {} USB", usb_rpms.len()));
            }
            (label, p.ok)
        } else if count > 0 || !usb_rpms.is_empty() {
            let cached = count > 0 && source == FanSource::Cached;
            (
                fan_channel_summary(count, usb_rpms.len(), cached),
                if cached { p.warm } else { p.ok },
            )
        } else if is_demo_fans {
            ("Simulated".to_owned(), p.warm)
        } else if source == FanSource::Connecting {
            ("Checking".to_owned(), p.ink_3)
        } else {
            ("None detected".to_owned(), p.warm)
        };
        let status_grp = row![
            status_dot(tone, 6.0),
            text(label).size(12).font(font).color(theme::rgb(p.ink_2)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if app.window_size.width < 600.0 {
            column![title_grp, status_grp].spacing(4).into()
        } else {
            row![title_grp, Space::new().width(Length::Fill), status_grp]
                .spacing(if t.glass { 8 } else { 7 })
                .align_y(Alignment::Center)
                .into()
        }
    };
    let channels_card = theme::shadow_wrap(
        container(
            column![channels_hdr, channels_body]
            .spacing(if t.glass { 8 } else { 10 })
            .height(if stacked_fans {
                Length::Shrink
            } else {
                Length::Fill
            }),
        )
        .padding(gpad(t, 15, 16))
        .width(Length::Fill)
        .height(if stacked_fans {
            Length::Shrink
        } else {
            Length::Fill
        })
        .class(theme::rich_instrument_card_cls(card_tint(t, t.data_secondary),
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill)
    .height(if stacked_fans {
        Length::Shrink
    } else {
        Length::Fill
    });

    // Acoustic Hysteresis (0–8°C / 0–14.4°F) & Configurable Minimum Fan Speed Card
    let (floor_dot_col, floor_status_txt) = if min_fan_duty == 0 {
        (p.warm, "Zero-RPM enabled (0% floor)".to_string())
    } else if min_fan_duty < MIN_FAN_DUTY {
        (p.warm, format!("Custom floor ≥ {min_fan_duty}%"))
    } else {
        (p.ok, format!("Anti-stall floor ≥ {MIN_FAN_DUTY}%"))
    };
    let floor_caution_note: Option<&'static str> = if min_fan_duty == 0 {
        Some("At 0% fans may stop completely when cool; keep liquid cooler pumps on Auto or a steady speed.")
    } else if min_fan_duty < MIN_FAN_DUTY {
        Some("Below 20% some fans may stall; run Auto-tune to verify where your fans keep spinning.")
    } else {
        None
    };
    let safety_override_note = format!(
        "Also triggers 100% at GPU hotspot ≥ {} or coolant ≥ {}",
        unit.format_temp(SAFETY_HOTSPOT_TEMP_C),
        unit.format_temp(SAFETY_LIQUID_TEMP_C),
    );
    let safety_rows: Element<'a, Message> = if t.glass {
        // Two quiet facts plus secondary hotspot/coolant note so narrow windows wrap cleanly.
        let mut col = column![
            row![
                row![
                    status_dot(floor_dot_col, 6.0),
                    text(floor_status_txt)
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    status_dot(p.hot, 6.0),
                    text(format!(
                        "Critical ≥ {} → 100%",
                        unit.format_temp(SAFETY_TEMP)
                    ))
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12)
            .wrap()
            .vertical_spacing(6),
            text(safety_override_note)
                .size(11)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(4);
        if let Some(caution) = floor_caution_note {
            col = col.push(
                text(caution)
                    .size(11)
                    .font(font)
                    .color(theme::rgb(p.warm)),
            );
        }
        col.into()
    } else {
        let floor_pill = container(
            row![
                status_dot(floor_dot_col, 6.5),
                text(floor_status_txt)
                    .size(11)
                    .font(mono)
                    .color(theme::rgb(p.ink_2)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 9])
        .width(Length::Fill)
        .style(theme::well_style(t));
        let crit_pill = container(
            row![
                status_dot(p.hot, 6.5),
                text(format!(
                    "Critical ≥ {} → 100%",
                    unit.format_temp(SAFETY_TEMP)
                ))
                .size(11)
                .font(mono)
                .color(theme::rgb(p.ink_2)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 9])
        .width(Length::Fill)
        .style(theme::well_style(t));
        let mut col = column![
            if app.window_size.width < 560.0 {
                Element::from(column![floor_pill, crit_pill].spacing(6))
            } else {
                Element::from(row![floor_pill, crit_pill].spacing(8))
            },
            text(safety_override_note)
                .size(10.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(5);
        if let Some(caution) = floor_caution_note {
            col = col.push(
                text(caution)
                    .size(10.5)
                    .font(font)
                    .color(theme::rgb(p.warm)),
            );
        }
        col.into()
    };
    let deadband_txt = format!("{} deadband", format_temp_delta(hyst, unit));
    let deadband: Element<'a, Message> = if t.glass {
        text(deadband_txt)
            .size(12)
            .font(mono)
            .color(theme::rgb(p.ink_2))
            .into()
    } else {
        container(
            text(deadband_txt)
                .size(11)
                .font(mono)
                .color(theme::rgb(p.brass_hi)),
        )
        .padding([2, 9])
        .class(theme::chip_cls(Some(p.brass)))
        .into()
    };
    let min_duty_badge_txt = if min_fan_duty == 0 {
        "0% · Zero-RPM".to_string()
    } else if min_fan_duty == MIN_FAN_DUTY {
        format!("{MIN_FAN_DUTY}% · Default")
    } else {
        format!("{min_fan_duty}% floor")
    };
    let min_duty_chip_col = if min_fan_duty < MIN_FAN_DUTY {
        p.warm
    } else {
        p.brass
    };
    let min_duty_badge: Element<'a, Message> = if t.glass {
        text(min_duty_badge_txt)
            .size(12)
            .font(mono)
            .color(theme::rgb(if min_fan_duty < MIN_FAN_DUTY {
                p.warm
            } else {
                p.ink_2
            }))
            .into()
    } else {
        container(
            text(min_duty_badge_txt)
                .size(11)
                .font(mono)
                .color(theme::rgb(if min_fan_duty < MIN_FAN_DUTY {
                    p.warm
                } else {
                    p.brass_hi
                })),
        )
        .padding([2, 9])
        .class(theme::chip_cls(Some(min_duty_chip_col)))
        .into()
    };
    let hyst_min_lbl = format_temp_delta_compact(0.0, unit);
    let hyst_max_lbl = format_temp_delta_compact(8.0, unit);
    let hysteresis_card = container(
        column![
            row![
                icon_canvas(UiIcon::Fans, theme::rgb(head_icon(t, p.brass_hi)), 14.5),
                text("Noise and safety")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                Space::new().width(Length::Fill),
                deadband,
            ]
            .spacing(if t.glass { 8 } else { 7 })
            .align_y(Alignment::Center),
            row![
                text(hyst_min_lbl)
                    .size(10.5)
                    .font(mono)
                    .color(theme::rgb(p.ink_3)),
                slider(0.0..=8.0, hyst, |v| {
                    let snapped = (v * 2.0).round() / 2.0;
                    Message::SetFanHysteresis(snapped)
                })
                .step(0.5_f32)
                .style(theme::slider_style(t))
                .width(Length::Fill),
                text(hyst_max_lbl)
                    .size(10.5)
                    .font(mono)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            column![
                row![
                    text("Minimum fan speed")
                        .size(11.5)
                        .font(if t.glass {
                            font
                        } else {
                            theme::ui_semibold(t.design)
                        })
                        .color(theme::rgb(p.ink_2)),
                    Space::new().width(Length::Fill),
                    min_duty_badge,
                ]
                .align_y(Alignment::Center),
                row![
                    text("0%")
                        .size(10.5)
                        .font(mono)
                        .color(theme::rgb(p.ink_3)),
                    slider(
                        0.0..=(MIN_FAN_DUTY as f32),
                        min_fan_duty as f32,
                        |v| Message::SetFanMinDuty(v.round().clamp(0.0, MIN_FAN_DUTY as f32) as u8),
                    )
                    .step(1.0_f32)
                    .style(theme::slider_style(t))
                    .width(Length::Fill),
                    text(format!("{MIN_FAN_DUTY}%"))
                        .size(10.5)
                        .font(mono)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(if t.glass { 6 } else { 5 }),
            safety_rows,
        ]
        .spacing(if t.glass { 12 } else { 9 }),
    )
    .padding(gpad(t, 14, 16))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let fans_body: Element<'a, Message> = if stacked_fans {
        // Put the connection check and channel controls directly after the
        // curve, before tools that depend on them, even on a short laptop.
        let content = column![
            curve_hero_card,
            telemetry_strip,
            channels_card,
            tune_card,
            recorder_card,
            hysteresis_card,
        ]
        .spacing(t.sp(14))
        .width(Length::Fill);
        theme::styled_scrollable(
            container(content)
                .padding(iced::Padding {
                    right: 10.0,
                    ..Default::default()
                })
                .width(Length::Fill),
            t,
        )
        .id(crate::chapters::channel::LIST)
        .height(Length::Fill)
        .into()
    } else {
        let left_col = theme::styled_scrollable(
            container(
                column![curve_hero_card, tune_card, recorder_card]
                    .spacing(t.sp(14))
                    .width(Length::Fill),
            )
            .padding(iced::Padding {
                right: 10.0,
                ..Default::default()
            })
            .width(Length::Fill),
            t,
        )
        .width(Length::FillPortion(7))
        .height(Length::Fill);
        let right_col = column![telemetry_strip, channels_card, hysteresis_card]
            .spacing(t.sp(12))
            .width(Length::FillPortion(5))
            .height(Length::Fill);
        row![left_col, right_col]
            .spacing(t.sp(16))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    container(fans_body)
        .padding(if narrow_fans { [10,12] } else { [18, 26] })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The user may edit Tuned or a rule may switch curves while results are
/// visible. Compare the actual points and effective curve on each redraw.
fn tune_review(
    saved: Option<&[CurvePoint]>,
    proposed: &[CurvePoint],
    default: &str,
    effective: &str,
) -> (Option<&'static str>, &'static str) {
    match saved {
        None => (
            Some("Save and apply"),
            "Apply to save this suggestion as Tuned and make it your default.",
        ),
        Some(points) if points != proposed => (
            Some("Replace and apply"),
            "Applying replaces your saved Tuned curve and makes it the default. Dismiss keeps your saved curve.",
        ),
        Some(_) if effective == TUNED_CURVE && default != TUNED_CURVE => (
            Some("Set as default"),
            "An automation is using Tuned. Set it as your default to keep using it when the rule ends.",
        ),
        Some(_) if effective == TUNED_CURVE => (None, "The Tuned curve is active."),
        Some(_) if default == TUNED_CURVE => (
            Some("Use Tuned now"),
            "Tuned is the default. An automation is using another curve.",
        ),
        Some(_) => (
            Some("Apply Tuned curve"),
            "Saved as Tuned. Apply to make it your default.",
        ),
    }
}

/// Start a run, follow it, and review or apply the proposed curve.
fn fan_tune_card<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
    source: FanSource,
    readiness: TuneReadiness,
) -> Element<'a, Message> {
    use airglow_core::autotune::FanTuneStage as Stage;
    let p = t.p;
    let mono = theme::mono_font();
    let unit = app.snapshot.config.settings.temp_unit;
    let st = &app.snapshot.fan_tune;
    let review = st.result.as_ref().map(|result| {
        tune_review(
            app.snapshot
                .config
                .fan_curves
                .get(TUNED_CURVE)
                .map(Vec::as_slice),
            &result.curve,
            &app.snapshot.config.active_curve,
            &app.snapshot.effective_curve,
        )
    });
    let small = |s: String, color: u32| text(s).size(12).font(font).color(theme::rgb(color));
    let data = |s: String| {
        text(s)
            .size(11)
            .font(mono)
            .color(theme::rgb(p.ink_2))
    };

    let (chip, chip_col) = match st.stage {
        Stage::Idle => (None, p.ink_3),
        Stage::Baseline => (Some("Step 1 of 2 · idle check".to_string()), t.data_primary),
        Stage::Sweep => (
            Some(format!("Step 1 of 2 · RPM sweep {}/{}", st.step + 1, st.steps)),
            t.data_primary,
        ),
        Stage::WaitLoad => (Some("Step 2 of 2 · waiting for load".to_string()), p.warm),
        Stage::Thermal => (
            Some(format!("Step 2 of 2 · speed {}/{}", st.step + 1, st.steps)),
            t.data_primary,
        ),
        Stage::Paused => (Some("Paused".to_string()), p.warm),
        Stage::Done => (Some("Finished".to_string()), p.ok),
        Stage::Stopped => (Some("Stopped".to_string()), p.hot),
    };

    let mut head = row![
        icon_canvas(UiIcon::Fans, theme::rgb(head_icon(t, t.data_primary)), 14.5),
        text("Auto-tune")
            .size(title_px(t))
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(p.ink)),
    ]
    .spacing(if t.glass { 8 } else { 7 })
    .align_y(Alignment::Center);
    if let Some(c) = chip {
        head = head.push(
            container(text(c).size(10.5).font(mono).color(theme::rgb(chip_col)))
                .padding([2, 9])
                .class(theme::chip_cls(Some(chip_col))),
        );
    }
    head = head.push(Space::new().width(Length::Fill));

    let primary = |label: &'static str, msg: Message| {
        button(text(label).size(12).font(theme::ui_semibold(t.design)))
            .padding([7, 14])
            .style(theme::btn_primary(t))
            .on_press(msg)
    };
    let secondary = |label: &'static str, msg: Message| {
        button(text(label).size(12).font(font))
            .padding([7, 13])
            .class(theme::btn_secondary_cls(false))
            .on_press(msg)
    };

    let mut body = column![].spacing(7);
    let mut actions = row![].spacing(8);
    let mut has_actions = false;
    let running = st.stage.is_running();
    let (why_blocked, remedy) = match readiness {
        _ if app.engine_dead => (Some("Restart Airglow to reconnect to your hardware."), None),
        _ if crate::launch_flags().preview => (
            Some(
                "Drag a point to change the curve. Auto-tune needs physical fans in the installed app.",
            ),
            None,
        ),
        TuneReadiness::Ready | TuneReadiness::NoSpeedFeedback => (None, None),
        TuneReadiness::NeedSensors if app.snapshot.sensors.native.is_some() => (
            Some("Auto-tune is unavailable with Linux sensors. Adjust the curve above for supported USB fans."),
            None,
        ),
        TuneReadiness::NeedSensors if source == FanSource::Partial => (
            Some("Auto-tune needs all previously detected temperatures. Check the missing readings in Devices."),
            Some(("Check sensors", Message::SelectTab(crate::Tab::Devices))),
        ),
        TuneReadiness::NeedSensors if app.snapshot.sensors.lhm_connected => (
            Some("Wait for fresh temperatures before tuning. You can keep editing the curve."),
            Some(("Rescan", Message::RescanHardware)),
        ),
        TuneReadiness::NeedSensors => (
            Some(
                "Tuning needs live temperatures and a controllable fan. You can edit the curve now.",
            ),
            Some((
                "Set up cooling",
                Message::OpenSetupGuide(crate::SetupGoal::Cooling),
            )),
        ),
        TuneReadiness::NeedTemperature => (
            Some(
                "The selected sensor has no temperature reading. Choose a working source beneath the curve.",
            ),
            Some(("Check sensors", Message::SelectTab(crate::Tab::Devices))),
        ),
        TuneReadiness::ChooseCurve => (
            Some(
                "Select Curve on a recognized fan header. Auto-tune skips pumps and unrecognized headers.",
            ),
            None,
        ),
        TuneReadiness::NeedFan => (
            Some(
                "Auto-tune needs a recognized fan header set to Curve or a supported USB fan reporting its speed.",
            ),
            Some(("Check devices", Message::SelectTab(crate::Tab::Devices))),
        ),
        TuneReadiness::NeedHubRpm => (
            Some(
                "Your USB controller hasn’t reported a spinning fan. Check the fan connection, then rescan.",
            ),
            Some(("Rescan", Message::RescanHardware)),
        ),
    };
    if running {
        if st.stage == Stage::WaitLoad && why_blocked.is_none() {
            head = head.push(secondary("Start now", Message::FanTuneStartLoadNow));
        }
        head = head.push(
            button(text("Cancel").size(12).font(theme::ui_semibold(t.design)))
                .padding([7, 14])
                .style(theme::btn_danger(t))
                .on_press(Message::CancelFanTune),
        );
        body = body.push(small(st.detail.clone(), p.ink));
        // Whole-run progress: idle check and sweep are the first quarter, thermal the rest.
        let frac = match st.stage {
            Stage::Baseline => 0.02,
            Stage::Sweep => 0.03 + 0.22 * st.step as f32 / st.steps.max(1) as f32,
            Stage::WaitLoad => 0.25,
            Stage::Thermal | Stage::Paused => {
                let within = (st.step_elapsed_s / 150.0).min(0.95);
                0.25 + 0.75 * (st.step as f32 + within) / st.steps.max(1) as f32
            }
            _ => 1.0,
        }
        .clamp(0.0, 1.0);
        let fill_portion = ((frac * 1000.0).round() as u16).max(1);
        let rest_portion = (1000u16.saturating_sub(fill_portion)).max(1);
        let bar_fill = t.data_primary;
        let bar_track = p.line;
        body = body.push(
            row![
                container(Space::new().height(Length::Fixed(4.0)))
                    .width(Length::FillPortion(fill_portion))
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(theme::rgb(bar_fill))),
                        border: iced::Border {
                            radius: 2.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                container(Space::new().height(Length::Fixed(4.0)))
                    .width(Length::FillPortion(rest_portion))
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(theme::rgba(bar_track, 0.6))),
                        border: iced::Border {
                            radius: 2.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            ]
            .spacing(2),
        );
        let mut live = Vec::new();
        if let Some(d) = st.duty {
            live.push(format!("fans {d}%"));
        }
        if let Some(v) = st.temp {
            live.push(unit.format_temp(v));
        }
        if let Some(w) = st.power_w {
            live.push(format!("{w:.0} W"));
        }
        for (name, rpm) in &st.live_rpms {
            live.push(match rpm {
                Some(r) => format!("{name} {r} rpm"),
                None => format!("{name} —"),
            });
        }
        if !live.is_empty() {
            body = body.push(data(live.join(" · ")));
        }
    } else {
        if let Some(reason) = why_blocked {
            body = body.push(small(reason.to_owned(), p.ink_2));
            if let Some((label, msg)) = remedy {
                head = head.push(secondary(label, msg));
            }
        } else if readiness == TuneReadiness::NoSpeedFeedback {
            body = body.push(small(
                "Some Curve fans report no speed. Airglow can measure cooling but can’t test those fans for stalls.".into(),
                p.warm,
            ));
        }
        match st.stage {
            Stage::Idle => {
                if why_blocked.is_none() {
                    head = head.push(primary("Start auto-tune", Message::StartFanTune));
                    body = body.push(small(
                        "Tests fan speeds and cooling for 2 minutes at idle, then 10–15 minutes with a game or benchmark. Review the suggested curve before applying it.".into(),
                        p.ink_3,
                    ));
                }
            }
            _ => {
                if let Some((Some(label), _)) = review {
                    actions = actions.push(primary(label, Message::ApplyFanTune));
                }
                if why_blocked.is_none() {
                    actions = actions.push(secondary("Run again", Message::StartFanTune));
                }
                actions = actions.push(secondary("Dismiss", Message::DismissFanTune));
                has_actions = true;
                if let Some(err) = &st.error {
                    body = body.push(small(err.clone(), p.warm));
                }
            }
        }
    }

    // Measurements so far (also shown live while the run is going).
    for ch in &st.channels {
        if ch.rpm_by_duty.is_empty() {
            continue;
        }
        let mut line = format!("{}: ", ch.name);
        line.push_str(
            &ch.rpm_by_duty
                .iter()
                .map(|(d, r)| format!("{d}% {r}"))
                .collect::<Vec<_>>()
                .join(" · "),
        );
        body = body.push(data(line));
        let verdict = match (ch.stall_duty, ch.restart_duty) {
            (Some(s), Some(r)) => format!("stops at {s}%, starts again at {r}%"),
            (Some(s), None) => format!("stops at {s}%"),
            (None, _) if !running || st.stage != Stage::Sweep => {
                let lowest = ch
                    .rpm_by_duty
                    .last()
                    .map(|(d, _)| *d)
                    .unwrap_or(app.snapshot.config.settings.fan_min_duty.clamp(5, MIN_FAN_DUTY));
                format!("keeps spinning down to {lowest}%")
            }
            _ => String::new(),
        };
        if !verdict.is_empty() {
            body = body.push(small(format!("{} {verdict}", ch.name), p.ink_3));
        }
    }
    if !st.thermal.is_empty() {
        let line = st
            .thermal
            .iter()
            .map(|pt| format!("{}% {}", pt.duty, unit.format_temp(pt.temp)))
            .collect::<Vec<_>>()
            .join(" · ");
        body = body.push(data(format!("Under load: {line}")));
    }
    if let Some(res) = &st.result {
        let curve = res
            .curve
            .iter()
            .map(|pt| format!("{}→{}%", unit.format_temp(pt.temp as f32), pt.duty))
            .collect::<Vec<_>>()
            .join("  ");
        body = body.push(small(
            format!(
                "Suggested minimum {}%. Cooling target under load {}%. Proposed curve: {curve}",
                res.floor,
                res.knee,
            ),
            p.ink,
        ));
        if res.untested_channels > 0 {
            body = body.push(small(
                format!(
                    "{} curve channel(s) report no RPM (an empty header or a fan without a speed \
                     wire), so they could not be stall-tested. They use the same lowest speed.",
                    res.untested_channels
                ),
                p.ink_3,
            ));
        }
        if let Some(why) = &res.partial {
            body = body.push(small(
                format!("Based on the speeds measured before the run stopped ({why})"),
                p.warm,
            ));
        }
        if let Some((_, detail)) = review {
            body = body.push(small(detail.to_string(), p.ink_2));
        }
    }

    let title: Element<'a, Message> = if st.stage == Stage::Idle {
        head.into()
    } else {
        head.wrap().vertical_spacing(8).into()
    };
    let mut card = column![title, body].spacing(if t.glass { 10 } else { 8 });
    if has_actions {
        card = card.push(actions.wrap().vertical_spacing(8));
    }
    container(card)
        .padding(gpad(t, 14, 16))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
            false,
        ))
        .into()
}

#[cfg(test)]
mod fans_tests {
    use super::*;
    use airglow_core::{config::AppSettings, engine::LhmChannelStatus, sensors::SensorSnapshot};

    fn header(mode: FanChannelMode, rpm: Option<u16>) -> LhmChannelStatus {
        LhmChannelStatus {
            id: "board/fan".into(),
            name: "Rear Fan".into(),
            hardware: "Board".into(),
            mode,
            rpm,
            is_pump: false,
            duty: None,
            target_duty: None,
            error: None,
        }
    }

    #[test]
    fn fan_source_distinguishes_disabled_waiting_demo_and_cached() {
        let mut settings = AppSettings {
            lhm_url: "http://127.0.0.1:8085".into(),
            ..AppSettings::default()
        };
        let mut s = SensorSnapshot::default();
        assert_eq!(
            fan_source(&s, &settings, None, false),
            FanSource::Connecting
        );
        assert_eq!(fan_source(&s, &settings, None, true), FanSource::Offline);
        settings.lhm_url.clear();
        assert_eq!(fan_source(&s, &settings, None, false), FanSource::Disabled);
        settings.demo_mode = true;
        s.online = true;
        s.cpu_temp = Some(42.0);
        assert_eq!(fan_source(&s, &settings, None, false), FanSource::Demo);
        s.lhm_connected = true;
        assert_eq!(
            fan_source(&s, &settings, Some(42.0), false),
            FanSource::Live
        );
        // A missing engine fan temperature with a reading still present can
        // mean the worker has stalled or the machine has just resumed.
        assert_eq!(fan_source(&s, &settings, None, false), FanSource::Cached);
        settings.temp_source = TempSource::Liquid;
        assert_eq!(fan_source(&s, &settings, None, false), FanSource::Live);
        s.is_cached_fallback = true;
        assert_eq!(
            fan_source(&s, &settings, Some(42.0), false),
            FanSource::Cached
        );
    }

    #[test]
    fn partial_telemetry_blocks_tuning_even_with_a_live_cpu_and_spinning_hub() {
        let settings = AppSettings {
            temp_source: TempSource::Cpu,
            ..AppSettings::default()
        };
        let mut s = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(52.0),
            gpu_temp: Some(51.0),
            ..Default::default()
        };
        let rpms = [("Fan 1".into(), 900)];
        let readiness = |s: &SensorSnapshot| {
            let source = fan_source(s, &settings, s.cpu_temp, false);
            tune_readiness(source, s.cpu_temp, &[], true, &rpms)
        };
        assert_eq!(readiness(&s), TuneReadiness::Ready);
        s.lhm_thermal.gpu_missing = true;
        assert_eq!(readiness(&s), TuneReadiness::NeedSensors);
        assert!(fan_source(&s, &settings, s.cpu_temp, false).is_live());
        assert_eq!(fan_source(&s, &settings, None, false), FanSource::Cached);
        s.lhm_thermal.gpu_missing = false;
        s.lhm_thermal.hotspot_missing = true;
        assert_eq!(readiness(&s), TuneReadiness::NeedSensors);
        s.lhm_thermal.hotspot_missing = false;
        s.lhm_thermal.liquid_missing = true;
        assert_eq!(readiness(&s), TuneReadiness::NeedSensors);
        s.is_cached_fallback = true;
        assert_eq!(fan_source(&s, &settings, s.cpu_temp, false), FanSource::Cached);
        s.is_cached_fallback = false;
        s.lhm_thermal.liquid_missing = false;
        assert_eq!(readiness(&s), TuneReadiness::Ready);
    }

    #[test]
    fn linux_hwmon_readings_support_usb_curves_but_never_enable_auto_tune() {
        use airglow_core::sensors::NativeSensorStatus;
        let mut settings = AppSettings::default();
        settings.lhm_url.clear();
        settings.demo_mode = true;
        settings.temp_source = TempSource::Cpu;
        let mut sample = SensorSnapshot {
            native: Some(NativeSensorStatus::default()),
            online: true,
            cpu_temp: Some(50.0),
            ..Default::default()
        };
        let source = fan_source(&sample, &settings, sample.cpu_temp, false);
        assert_eq!(source, FanSource::Native);
        assert_eq!(fan_curve_reading(source, sample.cpu_temp, false, 40, TempUnit::C), "50°C · Preview");
        assert_eq!(fan_curve_reading(source, sample.cpu_temp, true, 40, TempUnit::C), "50°C → 40% target");
        assert_eq!(tune_readiness(source, sample.cpu_temp, &[], true, &[("Fan".into(), 800)]), TuneReadiness::NeedSensors);
        sample.online = false;
        assert_eq!(fan_source(&sample, &settings, None, false), FanSource::Offline);
    }

    #[test]
    fn previews_and_nonlive_samples_never_claim_a_fan_target() {
        let curve = [header(FanChannelMode::Curve, Some(1100))];
        for source in [
            FanSource::Disabled,
            FanSource::Demo,
            FanSource::Connecting,
            FanSource::Offline,
            FanSource::Cached,
        ] {
            assert!(!fan_curve_reading(source, Some(50.0), true, 85, TempUnit::C).contains('%'));
            assert_eq!(
                tune_readiness(source, Some(50.0), &curve, true, &[]),
                TuneReadiness::NeedSensors
            );
        }
        assert!(!fan_curve_reading(FanSource::Live, None, true, 85, TempUnit::C).contains('%'));
        assert_eq!(
            fan_curve_reading(FanSource::Live, Some(50.0), false, 85, TempUnit::F),
            "122°F · Preview"
        );
        assert_eq!(
            fan_curve_reading(FanSource::Live, Some(50.0), true, 85, TempUnit::C),
            "50°C → 85% target"
        );
        assert_eq!(
            tune_readiness(FanSource::Live, None, &curve, false, &[]),
            TuneReadiness::NeedTemperature
        );
    }

    #[test]
    fn eligibility_matches_curve_and_pump_rules_in_the_engine() {
        let check = |channels: &[LhmChannelStatus]| {
            tune_readiness(FanSource::Live, Some(45.0), channels, false, &[])
        };
        let mut pump = header(FanChannelMode::Curve, Some(900));
        pump.is_pump = true;
        assert_eq!(check(&[]), TuneReadiness::NeedFan);
        assert_eq!(check(&[pump]), TuneReadiness::NeedFan);
        assert_eq!(
            check(&[header(FanChannelMode::Auto, Some(900))]),
            TuneReadiness::ChooseCurve
        );
        assert_eq!(
            check(&[header(FanChannelMode::Steady { duty: 40 }, Some(900))]),
            TuneReadiness::ChooseCurve
        );
        for rpm in [None, Some(0)] {
            assert_eq!(
                check(&[header(FanChannelMode::Curve, rpm)]),
                TuneReadiness::NoSpeedFeedback
            );
        }
        assert_eq!(
            check(&[header(FanChannelMode::Curve, Some(900))]),
            TuneReadiness::Ready
        );
    }

    #[test]
    fn fan_eligibility_excludes_unknown_headers_even_when_manually_configured() {
        let readiness = |headers: &[LhmChannelStatus]| {
            tune_readiness(FanSource::Live, Some(45.0), headers, false, &[])
        };
        for mode in [FanChannelMode::Curve, FanChannelMode::Auto, FanChannelMode::Steady { duty: 40 }] {
            let mut unknown = header(mode, Some(820));
            unknown.name = "Rear".into();
            assert_eq!(readiness(std::slice::from_ref(&unknown)), TuneReadiness::NeedFan);
            assert_eq!(
                readiness(&[unknown, header(FanChannelMode::Auto, None)]),
                TuneReadiness::ChooseCurve
            );
        }
    }

    #[test]
    fn fan_eligibility_bulk_curve_is_selective_but_auto_also_releases_unknowns() {
        let mut unknown = header(FanChannelMode::Auto, Some(900));
        unknown.name = "Rear".into();
        assert_eq!(bulk_fan_counts(std::slice::from_ref(&unknown)), (0, 0));
        unknown.mode = FanChannelMode::Curve;
        assert_eq!(bulk_fan_counts(std::slice::from_ref(&unknown)), (0, 1));
        let mut pump = header(FanChannelMode::Steady { duty: 80 }, Some(1600));
        pump.is_pump = true;
        assert_eq!(bulk_fan_counts(std::slice::from_ref(&pump)), (0, 0));
        assert_eq!(
            bulk_fan_counts(&[pump, unknown, header(FanChannelMode::Auto, None)]),
            (1, 1)
        );
    }

    #[test]
    fn only_a_spinning_usb_fan_can_qualify_without_a_board_curve() {
        let check = |channels: &[LhmChannelStatus], usb_rpms: &[(String, u16)]| {
            tune_readiness(FanSource::Live, Some(45.0), channels, true, usb_rpms)
        };
        let auto = [header(FanChannelMode::Auto, Some(900))];
        assert_eq!(check(&[], &[("Hub".into(), 0)]), TuneReadiness::NeedHubRpm);
        assert_eq!(check(&[], &[("Hub".into(), 900)]), TuneReadiness::Ready);
        assert_eq!(check(&auto, &[]), TuneReadiness::ChooseCurve);
        // A genuine USB reading can exactly match a motherboard header.
        assert_eq!(check(&auto, &[("Rear Fan".into(), 900)]), TuneReadiness::Ready);
        let mut pump = header(FanChannelMode::Auto, Some(900));
        pump.is_pump = true;
        assert_eq!(
            check(&[pump], &[("Rear Fan".into(), 900)]),
            TuneReadiness::Ready
        );
        assert_eq!(fan_channel_summary(1, 2, false), "1 header · 2 USB");
        assert_eq!(fan_channel_summary(1, 2, true), "Last readings · 2 USB");
        assert_eq!(fan_channel_summary(0, 1, false), "1 USB fan");
        assert_eq!(fan_channel_summary(2, 0, false), "2 headers");
    }

    #[test]
    fn tune_review_distinguishes_saved_edits_default_and_automation() {
        let saved = [CurvePoint { temp: 45, duty: 40 }];
        let edited = [CurvePoint { temp: 45, duty: 60 }];
        for default in ["balanced", TUNED_CURVE] {
            for effective in ["balanced", TUNED_CURVE] {
                let (action, text) = tune_review(Some(&edited), &saved, default, effective);
                assert_eq!(action, Some("Replace and apply"));
                assert!(text.contains("Dismiss keeps"));
            }
        }
        let action = |default, effective| tune_review(Some(&saved), &saved, default, effective).0;
        assert_eq!(action(TUNED_CURVE, TUNED_CURVE), None);
        assert_eq!(action("balanced", TUNED_CURVE), Some("Set as default"));
        assert_eq!(action(TUNED_CURVE, "balanced"), Some("Use Tuned now"));
        assert_eq!(action("balanced", "balanced"), Some("Apply Tuned curve"));
    }
}

// ===========================================================================
// 2. AUTOMATIONS — SMART RULES STUDIO
// ===========================================================================

pub fn view_automations<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let status = &app.snapshot.automation_status;
    let paused = app.snapshot.config.automations_paused;
    let unit = app.snapshot.config.settings.temp_unit;

    let active_count = status.active_ids.len();
    let enabled_count = app
        .snapshot
        .config
        .automations
        .iter()
        .filter(|rule| rule.enabled)
        .count();
    let at_limit =
        app.snapshot.config.automations.len() >= airglow_core::config::MAX_CONFIG_AUTOMATIONS;
    let can_submit = app
        .snapshot
        .config
        .can_add_automation(&app.draft_automation_action());
    let engine_label = if paused {
        "Paused".to_string()
    } else if active_count > 0 {
        format!("{active_count} active now")
    } else {
        format!("{enabled_count} enabled")
    };
    let engine_col = if paused {
        p.warm
    } else if active_count > 0 {
        p.ok
    } else {
        t.data_primary
    };
    let engine_state: Element<'a, Message> = if t.glass {
        row![
            status_dot(engine_col, 6.0),
            text(engine_label)
                .size(13)
                .font(font)
                .color(theme::rgb(p.ink_2)),
        ]
        .spacing(7)
        .align_y(Alignment::Center)
        .into()
    } else {
        container(
            text(engine_label)
                .size(10.5)
                .font(mono)
                .color(theme::rgb(engine_col)),
        )
        .padding([3, 9])
        .class(theme::chip_cls(Some(if paused { p.warm } else { t.data_primary }),
        ))
        .into()
    };
    let mut auto_hdr = row![
        icon_canvas(UiIcon::Automations, theme::rgb(head_icon(t, p.brass_hi)), 22.0),
        column![
            row![
                text("Automations")
                    .size(if t.glass { 26 } else { 23 })
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                engine_state,
            ]
            .spacing(if t.glass { 14 } else { 10 })
            .align_y(Alignment::Center),
            text(if at_limit {
                "Rule limit reached. Delete a rule to add another."
            } else if t.chapters() {
                "The first match wins for lights and fans separately."
            } else {
                "Rules run in priority order. The first matching rule for lighting and for cooling takes control."
            })
                .size(if t.glass { 13 } else { 12 })
                .font(font)
                .color(theme::rgb(if at_limit { p.warm } else { p.ink_3 })),
        ]
        .spacing(if t.glass { 4 } else { 2 })
        .width(Length::Fill),
    ]
    .spacing(if t.glass { 14 } else { 12 })
    .align_y(Alignment::Center);
    if let Some(moth) = &app.moth_art {
        auto_hdr = auto_hdr.push(
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(48.0))
                .height(Length::Fixed(44.0)),
        );
    }
    let pause_rules = button(
            row![
                icon_canvas(
                    UiIcon::Power,
                    theme::rgb(if paused { t.primary_ink } else { p.brass_hi }),
                    13.5,
                ),
                text(if paused {
                    "Resume rules"
                } else {
                    "Pause rules"
                })
                .size(12)
                .font(theme::ui_semibold(t.design)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 15])
        .style(move |th, st| {
            if paused {
                theme::btn_primary(t)(th, st)
            } else {
                theme::btn_secondary(t, false)(th, st)
            }
        })
        .on_press(Message::SetAutomationsPaused(!paused));
    let header_bar: Element<'a, Message> = if t.chapters() && app.window_size.width < 565.0 {
        column![auto_hdr,pause_rules].spacing(8).into()
    } else {
        auto_hdr.push(pause_rules).into()
    };

    // Starter rules share the same actions as the composer.
    let recipe_card = |icon: UiIcon,
                       badge: &'static str,
                       tint: u32,
                       title: &'static str,
                       flow: Cow<'static, str>,
                       desc: &'static str,
                       idea: StarterIdea| {
        let availability = app.snapshot.config.can_add_automation(&idea.action());
        if t.chapters() {
            return container(crate::chapters::recipe(app,t,idea,title,flow,availability))
                .width(Length::Fill);
        }
        let flow_el: Element<'a, Message> = if t.glass {
            text(flow)
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_2))
                .into()
        } else {
            container(
                text(flow)
                    .size(10.5)
                    .font(mono)
                    .color(theme::rgb(tint)),
            )
            .padding([3, 8])
            .style(theme::well_style(t))
            .into()
        };
        container(
            column![
                row![
                    icon_badge(t, icon, tint, 15.0, 5),
                    text(badge)
                        .size(if t.glass { 12.0 } else { 10.5 })
                        .font(if t.glass {
                            font
                        } else {
                            theme::ui_semibold(t.design)
                        })
                        .color(theme::rgb(if t.glass { p.ink_3 } else { tint })),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            icon_canvas(
                                UiIcon::Plus,
                                theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                                11.5
                            ),
                            text(if t.glass || app.window_size.width < 1280.0 {
                                "Add"
                            } else {
                                "Add recipe"
                            })
                            .size(11)
                            .font(theme::ui_semibold(t.design)),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 10])
                    .class(theme::btn_secondary_cls(false))
                    .on_press_maybe(
                        availability
                            .is_ok()
                            .then_some(Message::AddStarterAutomation(idea))
                    ),
                ]
                .spacing(if t.glass { 8 } else { 7 })
                .align_y(Alignment::Center),
                text(title)
                    .size(15)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                flow_el,
                text(if at_limit {
                    desc
                } else {
                    availability.err().unwrap_or(desc)
                })
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(font)
                .color(theme::rgb(if availability.is_err() && !at_limit {
                    p.warm
                } else {
                    p.ink_3
                })),
            ]
            .spacing(if t.glass { 8 } else { 6 }),
        )
        .padding(gpad(t, 13, 16))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, tint), false))
    };

    let r1 = recipe_card(
        UiIcon::Lighting,
        "Schedule",
        t.pink_rose,
        "Sunset dim",
        Cow::Borrowed("23:00–07:00  →  Dim 20%"),
        "Softly lowers rig brightness every evening until morning.",
        StarterIdea::SunsetDim,
    );
    let r2 = recipe_card(
        UiIcon::Sparkle,
        "App launch",
        p.brass_hi,
        "Gaming boost",
        Cow::Owned(format!("{}  →  Gaming", airglow_core::automations::EXAMPLE_GAME)),
        "Switches to the vivid Gaming profile the moment the game starts.",
        StarterIdea::GamingBoost,
    );
    let r3 = recipe_card(
        UiIcon::Fans,
        "Quiet",
        t.data_primary,
        "Quiet when idle",
        Cow::Borrowed("Idle ≥ 15 min  →  Silent curve"),
        "Drops the case fans to a whisper-quiet ramp while you are away.",
        StarterIdea::QuietWhenIdle,
    );
    let r4 = recipe_card(
        UiIcon::Sliders,
        "Thermal guard",
        p.warm,
        "Thermal boost",
        Cow::Owned(format!("Temp > {}  →  Performance", unit.format_temp(75.0))),
        "Adds cooling headroom under sustained heavy loads.",
        StarterIdea::ThermalBoost,
    );
    let stacked_auto = app.window_size.width < 960.0
        || (t.chapters() && app.window_size.height < 630.0);
    let recipes_row: Element<'a, Message> = if app.window_size.width < 580.0 {
        column![r1, r2, r3, r4].spacing(t.sp(10)).into()
    } else if app.window_size.width < 960.0 {
        column![
            row![r1, r2].spacing(t.sp(12)),
            row![r3, r4].spacing(t.sp(12)),
        ]
        .spacing(t.sp(12))
        .into()
    } else {
        row![r1, r2, r3, r4].spacing(t.sp(12)).into()
    };

    // Left Main Split (`FillPortion(6)`): Active Automation Rules
    let mut rules_list = column![].spacing(list_gap(t, 9));
    if app.snapshot.config.automations.is_empty() {
        rules_list = rules_list.push(
            container(
                column![
                    text("No automation rules configured yet")
                        .size(14)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ink)),
                    text("Add a recipe above or create a new rule.")
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(4),
            )
            .padding(18)
            .width(Length::Fill)
            .style(theme::well_style(t)),
        );
    } else {
        for (idx, rule) in app.snapshot.config.automations.iter().enumerate() {
            let is_light_win = status.light_winner.as_deref() == Some(&rule.id);
            let is_fan_win = status.fan_winner.as_deref() == Some(&rule.id);
            let is_active = status.active_ids.iter().any(|id| id == &rule.id);
            let in_control = is_light_win || is_fan_win;

            let (pill_lbl, pill_col) = if paused {
                ("Paused", p.warm)
            } else if !rule.enabled {
                ("Off", p.ink_3)
            } else if is_light_win {
                ("Running", p.brass_hi)
            } else if is_fan_win {
                ("Running", t.data_primary)
            } else if is_active {
                ("Overridden", p.ok)
            } else {
                ("Waiting", p.ink_3)
            };

            let trig_text = format_trigger_desc(&rule.trigger, unit);
            let act_text = rule.action.describe(&app.snapshot.config.presets);

            if t.glass {
                // A calm list row: rank, sentence, quiet state, switch, then ghost actions.
                let icon_btn = |icon: UiIcon, msg: Message| {
                    button(icon_canvas(icon, theme::rgb(p.ink_3), 12.0))
                        .padding([7, 8])
                        .class(theme::btn_ghost_cls(false))
                        .on_press(msg)
                };
                let row_el = container(
                    row![
                        text(format!("{}", idx + 1))
                            .size(13)
                            .font(mono)
                            .color(theme::rgb(if in_control { p.brass_hi } else { p.ink_3 }))
                            .width(Length::Fixed(18.0)),
                        column![
                            text(trig_text)
                                .size(13.5)
                                .font(row_name_font(t))
                                .color(theme::rgb(p.ink)),
                            text(format!("→ {act_text}"))
                                .size(12)
                                .font(font)
                                .color(theme::rgb(if in_control { p.brass_hi } else { p.ink_2 })),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                        row![
                            status_dot(pill_col, 6.0),
                            text(pill_lbl)
                                .size(12)
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        pill_toggle(t, rule.enabled, Message::ToggleAutomation(rule.id.clone())),
                        row![
                            icon_btn(UiIcon::ArrowUp, Message::MoveAutomation(rule.id.clone(), true)),
                            icon_btn(UiIcon::ArrowDown, Message::MoveAutomation(rule.id.clone(), false)),
                            icon_btn(UiIcon::Close, Message::DeleteAutomation(rule.id.clone())),
                        ]
                        .spacing(2)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(14)
                    .align_y(Alignment::Center),
                )
                .padding([12, 10])
                .width(Length::Fill);
                let row_el = if in_control {
                    row_el.style(glass_wash_style(p.brass, 0.12))
                } else {
                    row_el.style(list_row_style(t))
                };
                rules_list = list_push(t, rules_list, idx, row_el);
                continue;
            }

            let rank_badge = container(
                text(format!("#{}", idx + 1))
                    .size(11.5)
                    .font(mono)
                    .color(theme::rgb(if in_control { p.brass_hi } else { p.ink_2 })),
            )
            .padding([5, 9])
            .class(theme::chip_cls(if in_control { Some(p.brass_hi) } else { None },
            ));

            if t.chapters() {
                let heading = column![
                    text(trig_text).size(13.5).font(theme::ui_semibold(t.design)),
                    text(format!("→ {act_text}")).size(12).color(theme::rgb(p.ink_2)),
                ].width(Length::Fill).spacing(4);
                let command = |icon, msg| button(icon_canvas(icon, theme::rgb(p.ink_2), 12.0))
                    .padding([6,8]).class(theme::btn_secondary_cls(false)).on_press(msg);
                let actions = row![
                    text(pill_lbl).size(11.5).color(theme::rgb(pill_col)),
                    pill_toggle(t, rule.enabled, Message::ToggleAutomation(rule.id.clone())),
                    command(UiIcon::ArrowUp,Message::MoveAutomation(rule.id.clone(),true)),
                    command(UiIcon::ArrowDown,Message::MoveAutomation(rule.id.clone(),false)),
                    command(UiIcon::Close,Message::DeleteAutomation(rule.id.clone())),
                ].spacing(7).align_y(Alignment::Center);
                let rule_body: Element<'a, Message> = if app.window_size.width < 630.0 {
                    column![row![rank_badge,heading].spacing(8),actions].spacing(9).into()
                } else {
                    row![rank_badge,heading,actions].spacing(10).align_y(Alignment::Center).into()
                };
                rules_list = rules_list.push(container(rule_body)
                    .padding(t.pad(12)).width(Length::Fill)
                    .class(theme::active_card_box_cls(in_control)));
                continue;
            }

            rules_list = rules_list.push(
                container(
                    row![
                        rank_badge,
                        column![
                            row![
                                text(trig_text)
                                    .size(13.5)
                                    .font(theme::ui_semibold(t.design))
                                    .color(theme::rgb(p.ink)),
                                Space::new().width(Length::Fill),
                                container(
                                    text(pill_lbl)
                                        .size(10)
                                        .font(mono)
                                        .color(theme::rgb(pill_col)),
                                )
                                .padding([2, 8])
                                .class(theme::chip_cls(if in_control || is_active {
                                        Some(pill_col)
                                    } else {
                                        None
                                    },
                                )),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(format!("→ {act_text}"))
                                .size(12)
                                .font(font)
                                .color(theme::rgb(if in_control {
                                    p.brass_hi
                                } else {
                                    t.data_primary
                                })),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                        pill_toggle(t, rule.enabled, Message::ToggleAutomation(rule.id.clone())),
                        button(icon_canvas(UiIcon::ArrowUp, theme::rgb(p.ink_2), 12.0))
                            .padding([6, 8])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::MoveAutomation(rule.id.clone(), true)),
                        button(icon_canvas(UiIcon::ArrowDown, theme::rgb(p.ink_2), 12.0))
                            .padding([6, 8])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::MoveAutomation(rule.id.clone(), false)),
                        button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_2), 12.0))
                            .padding([6, 8])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::DeleteAutomation(rule.id.clone())),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center),
                )
                .padding(t.pad(12))
                .width(Length::Fill)
                .class(theme::active_card_box_cls(in_control)),
            );
        }
    }

    let light_ctrl_lbl = status
        .light_winner
        .as_deref()
        .and_then(|id| app.snapshot.config.automations.iter().find(|r| r.id == id))
        .map(|r| truncate_str(&r.action.describe(&app.snapshot.config.presets), 24).into_owned())
        .unwrap_or_else(|| "Manual scene".to_string());
    let fan_ctrl_lbl = status
        .fan_winner
        .as_deref()
        .and_then(|id| app.snapshot.config.automations.iter().find(|r| r.id == id))
        .map(|r| truncate_str(&r.action.describe(&app.snapshot.config.presets), 24).into_owned())
        .unwrap_or_else(|| format!("{} curve", cap_first(&app.snapshot.effective_curve)));
    let hot_temp = app
        .snapshot
        .sensors
        .cpu_temp
        .into_iter()
        .chain(app.snapshot.sensors.gpu_temp)
        .fold(None::<f32>, |acc, v| Some(acc.map_or(v, |a| a.max(v))));

    let hot_temp_str = hot_temp
        .map(|v| unit.format_temp(v))
        .unwrap_or_else(|| "—".to_string());
    let evaluator_guard_card: Element<'a, Message> = if t.glass {
        // On glass the live status is a quiet footer of the rules card, not a card in a card.
        let stat = |label: &'static str, value: String| {
            column![
                text(label).size(11.5).font(font).color(theme::rgb(p.ink_3)),
                text(value)
                    .size(22)
                    .font(theme::numeral_light(t.design))
                    .color(theme::rgb(p.ink)),
            ]
            .spacing(2)
            .width(Length::Fill)
        };
        let owner = |dot: u32, label: String| {
            row![
                status_dot(dot, 6.0),
                text(label).size(12).font(font).color(theme::rgb(p.ink_2)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fill)
        };
        column![
            hairline(),
            row![
                text("Live status")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                status_dot(if paused { p.warm } else { p.ok }, 6.0),
                text(if paused { "Paused" } else { "Checks every 250 ms" })
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                stat("Idle timer", format!("{}s", app.snapshot.idle_secs)),
                stat("Thermal peak", hot_temp_str.clone()),
                stat(
                    "Workstation",
                    if app.snapshot.workstation_locked {
                        "Locked".to_string()
                    } else {
                        "Unlocked".to_string()
                    },
                ),
            ]
            .spacing(16),
            row![
                owner(p.brass_hi, format!("Lights: {light_ctrl_lbl}")),
                owner(t.data_primary, format!("Fans: {fan_ctrl_lbl}")),
            ]
            .spacing(16),
        ]
        .spacing(14)
        .into()
    } else {
    container(
        column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(t.pink_rose), 14.0),
                text("Live status")
                    .size(13.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                Space::new().width(Length::Fill),
                container(
                    text(if paused { "Paused" } else { "250 ms poll" })
                        .size(10)
                        .font(mono)
                        .color(theme::rgb(if paused { p.warm } else { p.ok })),
                )
                .padding([2, 8])
                .class(theme::chip_cls(Some(if paused { p.warm } else { p.ok })
                )),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                container(
                    column![
                        text("Idle timer")
                            .size(9.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink_3)),
                        text(format!("{}s", app.snapshot.idle_secs))
                            .size(14)
                            .font(mono)
                            .color(theme::rgb(t.data_primary)),
                    ]
                    .spacing(2),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
                container(
                    column![
                        text("Thermal peak")
                            .size(9.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink_3)),
                        text(hot_temp_str)
                        .size(14)
                        .font(mono)
                        .color(theme::rgb(p.brass_hi)),
                    ]
                    .spacing(2),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
                container(
                    column![
                        text("Workstation")
                            .size(9.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink_3)),
                        text(if app.snapshot.workstation_locked {
                            "Locked"
                        } else {
                            "Unlocked"
                        })
                        .size(14)
                        .font(mono)
                        .color(theme::rgb(p.ok)),
                    ]
                    .spacing(2),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
            ]
            .spacing(8),
            row![
                container(
                    row![
                        status_dot(p.brass_hi, 6.5),
                        text(format!("Lights: {light_ctrl_lbl}"))
                            .size(11.5)
                            .font(font)
                            .color(theme::rgb(p.ink_2)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
                container(
                    row![
                        status_dot(t.data_primary, 6.5),
                        text(format!("Fans: {fan_ctrl_lbl}"))
                            .size(11.5)
                            .font(font)
                            .color(theme::rgb(p.ink_2)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(theme::well_style(t)),
            ]
            .spacing(8),
        ]
        .spacing(8),
    )
    .padding(t.pad(13))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(Some(t.pink_rose), false))
    .into()
    };

    let rules_body: Element<'a, Message> = if stacked_auto {
        rules_list.into()
    } else {
        theme::styled_scrollable(
            container(rules_list)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
            t,
        )
        .height(Length::Fill)
        .into()
    };
    let rules_hdr: Element<'a, Message> = {
        let title_grp = row![
            icon_canvas(UiIcon::Automations, theme::rgb(head_icon(t, t.data_primary)), 15.0),
            text("Rule priority")
                .size(title_px(t))
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center);
        let count_txt = text(format!(
            "{} saved · {enabled_count} enabled",
            app.snapshot.config.automations.len()
        ))
        .size(if t.glass { 12 } else { 11 })
        .font(if t.glass {
            theme::ui_font(t.design)
        } else {
            mono
        })
        .color(theme::rgb(p.ink_3));
        if app.window_size.width < 600.0 {
            column![title_grp, count_txt].spacing(4).into()
        } else {
            row![title_grp, Space::new().width(Length::Fill), count_txt]
                .spacing(if t.glass { 8 } else { 7 })
                .align_y(Alignment::Center)
                .into()
        }
    };
    let left_rules_card = container(
        column![rules_hdr, rules_body, evaluator_guard_card]
        .spacing(if t.glass { 12 } else { 10 })
        .height(if stacked_auto {
            Length::Shrink
        } else {
            Length::Fill
        }),
    )
    .padding(gpad(t, 15, 20))
    .width(if stacked_auto {
        Length::Fill
    } else {
        Length::FillPortion(6)
    })
    .height(if stacked_auto {
        Length::Shrink
    } else {
        Length::Fill
    })
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    // Right Main Split (`FillPortion(5)`): Spacious Rule Composer Card
    let compact_composer = (960.0..1320.0).contains(&app.window_size.width) || app.window_size.width < 630.0;
    let trig_seg_1 = row![
        button(text(if compact_composer { "Time" } else { "Time window" }).size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_trigger == AutoTriggerDraft::TimeWindow,
            ))
            .on_press(Message::SetAutoTriggerDraft(AutoTriggerDraft::TimeWindow)),
            button(text(if compact_composer || !cfg!(windows) { "App" } else { "App (.exe)" }).size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_trigger == AutoTriggerDraft::AppRunning,
            ))
            .on_press(Message::SetAutoTriggerDraft(AutoTriggerDraft::AppRunning)),
        button(text("Idle").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_trigger == AutoTriggerDraft::Idle,
            ))
            .on_press(Message::SetAutoTriggerDraft(AutoTriggerDraft::Idle)),
        button(text("Locked").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_trigger == AutoTriggerDraft::Locked,
            ))
            .on_press(Message::SetAutoTriggerDraft(AutoTriggerDraft::Locked)),
        button(text("Temp >").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_trigger == AutoTriggerDraft::TempAbove,
            ))
            .on_press(Message::SetAutoTriggerDraft(AutoTriggerDraft::TempAbove)),
    ]
    .spacing(3);

    let trig_detail: Element<'_, Message> = match app.auto_trigger {
        AutoTriggerDraft::TimeWindow => {
            let mut day_row = row![
                button(text("Daily").size(11).font(font))
                    .padding([4, 9])
                    .class(theme::btn_secondary_cls(app.auto_days_mask == ALL_DAYS_MASK))
                    .on_press(Message::SetAutoDaysMask(ALL_DAYS_MASK)),
            ]
            .spacing(4);
            for (idx, lbl) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
                let on = (app.auto_days_mask & (1u8 << idx)) != 0;
                day_row = day_row.push(
                    button(text(*lbl).size(11).font(font))
                        .padding([4, 8])
                        .class(theme::btn_secondary_cls(on))
                        .on_press(Message::ToggleAutoDay(idx as u8)),
                );
            }
            column![
                row![
                    text("Start:").size(12).font(font),
                    watch_text_input(
                        text_input("23:00", &app.auto_start_draft)
                            .font(mono)
                            .size(input_px(t))
                            .style(theme::text_input_style(t))
                            .on_input(Message::SetAutoStartDraft)
                            .width(Length::Fixed(80.0)),
                    ),
                    text("End:").size(12).font(font),
                    watch_text_input(
                        text_input("07:00", &app.auto_end_draft)
                            .font(mono)
                            .size(input_px(t))
                            .style(theme::text_input_style(t))
                            .on_input(Message::SetAutoEndDraft)
                            .width(Length::Fixed(80.0)),
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                day_row,
            ]
            .spacing(8)
            .into()
        }
        AutoTriggerDraft::AppRunning => column![
            text("Process executable name (case-insensitive):")
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            watch_text_input(
            text_input(if cfg!(windows) { "Cyberpunk2077.exe" } else { "Process name" }, &app.auto_exe_draft)
                    .font(mono)
                    .size(input_px(t))
                    .style(theme::text_input_style(t))
                    .on_input(Message::SetAutoExeDraft)
                    .width(Length::Fill),
            ),
        ]
        .spacing(6)
        .into(),
        AutoTriggerDraft::Idle => row![
            text("Trigger after").size(12).font(font),
            watch_text_input(
                text_input("10", &app.auto_idle_draft)
                    .font(mono)
                    .size(input_px(t))
                    .style(theme::text_input_style(t))
                    .on_input(Message::SetAutoIdleDraft)
                    .width(Length::Fixed(70.0)),
            ),
            text(if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some() {
                "minutes idle (requires an X11 session)".to_owned()
            } else { format!("minutes idle (now {}s)", app.snapshot.idle_secs) })
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        AutoTriggerDraft::Locked => text(
            if cfg!(target_os = "linux") {
                "Applies while your desktop reports a locked session to logind."
            } else { "Activates the moment Windows workstation locks (Win+L) and restores upon unlock." },
        )
        .size(12)
        .font(font)
        .color(theme::rgb(p.ink_2))
        .into(),
        AutoTriggerDraft::TempAbove => {
            let mut src_row = row![].spacing(3);
            for src in TempSource::ALL {
                let short = match src {
                    TempSource::Max => "Hotter",
                    TempSource::Cpu => "CPU",
                    TempSource::Gpu => "GPU",
                    TempSource::Liquid => "Coolant",
                };
                src_row = src_row.push(
                    button(text(short).size(11).font(font))
                        .padding([4, 9])
                        .class(theme::segmented_pill_cls(app.auto_temp_source == src))
                        .on_press(Message::SetAutoTempSource(src)),
                );
            }
            let hyst_note = format_temp_delta_compact(3.0, unit);
            let temp_placeholder = if unit == TempUnit::F { "176" } else { "80" };
            let equiv = format!("{} ({hyst_note} cooldown hysteresis)", unit.suffix());
            column![
                container(src_row.wrap().vertical_spacing(3))
                    .padding(2)
                    .style(theme::segmented_track_style(t)),
                row![
                    text("Exceeds").size(12).font(font),
                    watch_text_input(
                        text_input(temp_placeholder, &app.auto_temp_draft)
                            .font(mono)
                            .size(input_px(t))
                            .style(theme::text_input_style(t))
                            .on_input(Message::SetAutoTempDraft)
                            .width(Length::Fixed(70.0)),
                    ),
                    text(equiv).size(11.5).font(font).color(theme::rgb(p.ink_3)),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .vertical_spacing(4),
            ]
            .spacing(8)
            .into()
        }
    };

    let act_seg = row![
        button(text("Profile").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_action == AutoActionDraft::ApplyPreset,
            ))
            .on_press(Message::SetAutoActionDraft(AutoActionDraft::ApplyPreset)),
        button(text("Lights off").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_action == AutoActionDraft::LightsOff,
            ))
            .on_press(Message::SetAutoActionDraft(AutoActionDraft::LightsOff)),
        button(text("Dim %").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_action == AutoActionDraft::Dim,
            ))
            .on_press(Message::SetAutoActionDraft(AutoActionDraft::Dim)),
        button(text("Fan curve").size(11.5).font(font))
            .padding([6, 10])
            .width(Length::Fill)
            .class(theme::segmented_pill_cls(app.auto_action == AutoActionDraft::FanCurve,
            ))
            .on_press(Message::SetAutoActionDraft(AutoActionDraft::FanCurve)),
    ]
    .spacing(3);

    let act_detail: Element<'_, Message> = match app.auto_action {
        AutoActionDraft::ApplyPreset => {
            let mut grid = column![].spacing(6);
            for chunk in app.snapshot.config.presets.chunks(3) {
                let mut r = row![].spacing(6);
                for preset in chunk {
                    let active = app.auto_preset_draft == preset.id;
                    r = r.push(
                        button(
                            text(truncate_str(&preset.name, 13))
                                .size(11.5)
                                .font(if active {
                                    theme::ui_semibold(t.design)
                                } else {
                                    font
                                }),
                        )
                        .padding([6, 10])
                        .width(Length::Fill)
                        .class(theme::btn_secondary_cls(active))
                        .on_press(Message::SetAutoPresetDraft(preset.id.clone())),
                    );
                }
                for _ in chunk.len()..3 {
                    r = r.push(Space::new().width(Length::Fill));
                }
                grid = grid.push(r);
            }
            grid.into()
        }
        AutoActionDraft::LightsOff => text(
            "Smoothly fades all addressable LED zones to black while this rule stays active.",
        )
        .size(12)
        .font(font)
        .color(theme::rgb(p.ink_2))
        .into(),
        AutoActionDraft::Dim => labeled_slider(
            t,
            font,
            "Target brightness cap",
            format!("{}%", app.auto_dim_draft),
            5,
            80,
            app.auto_dim_draft as u16,
            |v| Message::SetAutoDimDraft(v as u8),
        ),
        AutoActionDraft::FanCurve => {
            let mut r = row![].spacing(6);
            for &(c, short, _) in crate::views::curve_choices(app) {
                let active = app.auto_curve_draft == c;
                r = r.push(
                    button(text(short).size(11.5).font(font))
                        .padding([6, 8])
                        .class(theme::btn_secondary_cls(active))
                        .on_press(Message::SetAutoCurveDraft(c.to_string())),
                );
            }
            r.wrap().vertical_spacing(6).into()
        }
    };

    let step_label = |label: &'static str| {
        text(label)
            .size(if t.glass { 12.5 } else { 10.5 })
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(if t.glass { p.ink_2 } else { p.ink_3 }))
    };
    let fields = column![
            column![
                step_label("1. When the condition matches"),
                container(trig_seg_1)
                    .padding(3)
                    .width(Length::Fill)
                    .style(theme::segmented_track_style(t)),
                container(trig_detail)
                    .padding(if t.glass { 14 } else { 12 })
                    .width(Length::Fill)
                    .style(theme::well_style(t)),
            ]
            .spacing(10),
            column![
                step_label("2. Then apply the override"),
                container(act_seg)
                    .padding(3)
                    .width(Length::Fill)
                    .style(theme::segmented_track_style(t)),
                container(act_detail)
                    .padding(if t.glass { 14 } else { 12 })
                    .width(Length::Fill)
                    .style(theme::well_style(t)),
            ]
            .spacing(10),
        ]
        .spacing(if t.glass { 16 } else { 10 });
    // Keep Add rule reachable when a long profile catalog or a short window
    // makes the form taller than the split view. Stacked mode scrolls outside.
    let fields: Element<'a, Message> = if stacked_auto {
        fields.into()
    } else {
        theme::styled_scrollable(
            container(fields)
                .width(Length::Fill)
                .padding(iced::Padding {
                    right: 12.0,
                    ..iced::Padding::ZERO
                }),
            t,
        )
        .height(Length::Fill)
        .into()
    };
    let composer_card = container(
        column![
            row![
                icon_canvas(UiIcon::Plus, theme::rgb(head_icon(t, p.brass_hi)), 15.0),
                text("New rule")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
            ]
            .spacing(if t.glass { 8 } else { 7 })
            .align_y(Alignment::Center),
            fields,
            button(
                container(
                    row![
                        icon_canvas(
                            UiIcon::Plus,
                            theme::rgb(if can_submit.is_ok() {
                                t.primary_ink
                            } else {
                                p.ink_3
                            }),
                            14.0
                        ),
                        text(can_submit.err().unwrap_or("Add rule"))
                            .size(13)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .padding([10, 18])
            .width(Length::Fill)
            .style(move |th, st| {
                if can_submit.is_ok() {
                    theme::btn_primary(t)(th, st)
                } else {
                    theme::btn_secondary(t, false)(th, st)
                }
            })
            .on_press_maybe(can_submit.is_ok().then_some(Message::AddAutomation)),
        ]
        .spacing(if t.glass { 20 } else { 10 })
        .height(if stacked_auto {
            Length::Shrink
        } else {
            Length::Fill
        }),
    )
    .padding(gpad(t, 16, 20))
    .width(if stacked_auto {
        Length::Fill
    } else {
        Length::FillPortion(5)
    })
    .height(if stacked_auto {
        Length::Shrink
    } else {
        Length::Fill
    })
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let main_split: Element<'a, Message> = if stacked_auto {
        column![left_rules_card, composer_card]
            .spacing(t.sp(14))
            .width(Length::Fill)
            .into()
    } else {
        row![left_rules_card, composer_card]
            .spacing(t.sp(16))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let auto_body: Element<'a, Message> = if stacked_auto {
        theme::styled_scrollable(
            container(
                column![header_bar, recipes_row, main_split]
                    .spacing(t.sp(14))
                    .width(Length::Fill),
            )
            .padding(iced::Padding {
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
        column![header_bar, recipes_row, main_split]
            .spacing(t.sp(14))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    container(auto_body)
        .padding([18, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ===========================================================================
// 3. DEVICES — HARDWARE TOPOLOGY & LIVE SENSOR DECK
// ===========================================================================

struct ColorOrderDots(ColorOrder);

impl iced::advanced::Widget<Message, Theme, iced::Renderer> for ColorOrderDots {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Length::Fixed(24.0), Length::Fixed(6.0))
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::Node::new(limits.resolve(
            Length::Fixed(24.0),
            Length::Fixed(6.0),
            iced::Size::ZERO,
        ))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::mouse::Cursor,
        _viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        const R: [u8; 3] = [245, 98, 98];
        const G: [u8; 3] = [108, 224, 148];
        const B: [u8; 3] = [96, 168, 252];
        let triplet = match self.0 {
            ColorOrder::Rgb => [R, G, B],
            ColorOrder::Grb => [G, R, B],
            ColorOrder::Bgr => [B, G, R],
            ColorOrder::Brg => [B, R, G],
            ColorOrder::Rbg => [R, B, G],
            ColorOrder::Gbr => [G, B, R],
        };
        let b = layout.bounds();
        for (i, rgb_arr) in triplet.into_iter().enumerate() {
            let c = iced::Color::from_rgb8(rgb_arr[0], rgb_arr[1], rgb_arr[2]);
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds: iced::Rectangle {
                        x: b.x + i as f32 * 9.0,
                        y: b.y,
                        width: 6.0,
                        height: 6.0,
                    },
                    border: iced::Border {
                        radius: iced::border::Radius::from(999.0),
                        ..Default::default()
                    },
                    shadow: iced::Shadow {
                        color: iced::Color { a: 0.45, ..c },
                        offset: iced::Vector::ZERO,
                        blur_radius: 7.0,
                    },
                    snap: true,
                },
                c,
            );
        }
    }
}

fn color_order_dots<'a>(order: ColorOrder) -> Element<'a, Message> {
    Element::new(ColorOrderDots(order))
}

fn color_order_label(order: ColorOrder) -> &'static str {
    match order {
        ColorOrder::Rgb => "RGB",
        ColorOrder::Grb => "GRB",
        ColorOrder::Bgr => "BGR",
        ColorOrder::Brg => "BRG",
        ColorOrder::Rbg => "RBG",
        ColorOrder::Gbr => "GBR",
    }
}

/// Borrow the visible names and allocate widgets only for the current page.
struct GlassSensorRowData<'a> {
    name: &'a str,
    sub_a: &'a str,
    sub_b: &'a str,
    val_override: Option<Cow<'a, str>>,
    value: f32,
    unit: &'a str,
    frac: f32,
    accent: u32,
    target: PinTarget,
}

struct GlassSensorList<'a> {
    rows: Vec<GlassSensorRowData<'a>>,
    workspace: &'a airglow_core::config::OverviewWorkspace,
    t: DesignTokens,
    font: iced::Font,
    row_name_f: iced::Font,
    mono: iced::Font,
    temp_unit: TempUnit,
}

#[derive(Default)]
struct GlassSensorListState {
    pressed_row: Option<usize>,
    pressed_target: Option<PinTarget>,
    /// `(hovered pin row, pressed row)` as last drawn, so a change can request a redraw.
    drawn: Option<(Option<usize>, Option<usize>)>,
}

const SENSOR_ROW_H: f32 = 54.0;
const SENSOR_ROW_STRIDE: f32 = SENSOR_ROW_H + 1.0;

impl GlassSensorList<'_> {
    // Character counts alone can let a wide device name wrap into the
    // subtitle on smaller windows. Measure the bounded visible prefix in
    // its actual font, with space for the ellipsis.
    fn fit_label(label: String, width: f32, font: iced::Font, size: f32) -> String {
        use iced::advanced::text::{Paragraph, Renderer};
        let label = label.replace(['\n', '\r', '\t'], " ");
        let fits = |content: &str| {
            let paragraph = <iced::Renderer as Renderer>::Paragraph::with_text(iced::advanced::Text {
                content,
                bounds: iced::Size::new(f32::INFINITY, size * 2.0),
                size: iced::Pixels(size),
                line_height: iced::widget::text::LineHeight::default(),
                font,
                align_x: iced::widget::text::Alignment::Left,
                align_y: iced::alignment::Vertical::Top,
                shaping: iced::widget::text::Shaping::Auto,
                wrapping: iced::widget::text::Wrapping::None,
            });
            paragraph.min_width() <= width - 2.0
        };
        let mut hi = label.chars().count();
        if (hi as f32 * size <= width - 2.0 && label.is_ascii()) || fits(&label) {
            return label;
        }
        let mut lo = 1;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if fits(&truncate_str(&label, mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        truncate_str(&label, lo).into_owned()
    }

    #[inline]
    fn pin_btn_rect(bounds: iced::Rectangle, idx: usize) -> iced::Rectangle {
        let row_y = bounds.y + idx as f32 * SENSOR_ROW_STRIDE;
        let btn_w = 48.0;
        let btn_h = 26.0;
        iced::Rectangle {
            x: bounds.x + bounds.width - 2.0 - btn_w,
            y: row_y + (SENSOR_ROW_H - btn_h) * 0.5,
            width: btn_w,
            height: btn_h,
        }
    }

    fn pin_row_at(&self, bounds: iced::Rectangle, pt: iced::Point) -> Option<usize> {
        if !bounds.contains(pt) || self.rows.is_empty() {
            return None;
        }
        let idx = ((pt.y - bounds.y) / SENSOR_ROW_STRIDE).floor() as isize;
        if idx < 0 || (idx as usize) >= self.rows.len() {
            return None;
        }
        let idx = idx as usize;
        if Self::pin_btn_rect(bounds, idx).contains(pt)
            && !self.rows[idx].target.pinned(self.workspace)
        {
            Some(idx)
        } else {
            None
        }
    }

    fn hovered_pin_row(&self, bounds: iced::Rectangle, cursor: iced::mouse::Cursor) -> Option<usize> {
        let pt = cursor.position()?;
        self.pin_row_at(bounds, pt)
    }
}

impl iced::advanced::Widget<Message, Theme, iced::Renderer> for GlassSensorList<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<GlassSensorListState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(GlassSensorListState::default())
    }

    fn size(&self) -> iced::Size<Length> {
        let h = if self.rows.is_empty() {
            0.0
        } else {
            self.rows.len() as f32 * SENSOR_ROW_H + (self.rows.len() - 1) as f32
        };
        iced::Size::new(Length::Fill, Length::Fixed(h))
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        let s = self.size();
        iced::advanced::layout::Node::new(limits.resolve(s.width, s.height, iced::Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        _viewport: &iced::Rectangle,
    ) {
        let state = tree.state.downcast_mut::<GlassSensorListState>();
        let bounds = layout.bounds();
        match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                if let Some(idx) = self.hovered_pin_row(bounds, cursor) {
                    state.pressed_row = Some(idx);
                    state.pressed_target = Some(self.rows[idx].target.clone());
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                if let Some(pressed) = state.pressed_row.take() {
                    let target = state.pressed_target.take();
                    if self.hovered_pin_row(bounds, cursor) == Some(pressed)
                        && let Some(row) = self.rows.get(pressed)
                        && target.as_ref() == Some(&row.target)
                    {
                        shell.publish(row.target.message());
                    }
                    shell.capture_event();
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => {
                if let Some(idx) = self.pin_row_at(bounds, *position) {
                    state.pressed_row = Some(idx);
                    state.pressed_target = Some(self.rows[idx].target.clone());
                    shell.capture_event();
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerLifted { position, .. }) => {
                if let Some(pressed) = state.pressed_row.take() {
                    let target = state.pressed_target.take();
                    if self.pin_row_at(bounds, *position) == Some(pressed)
                        && let Some(row) = self.rows.get(pressed)
                        && target.as_ref() == Some(&row.target)
                    {
                        shell.publish(row.target.message());
                    }
                    shell.capture_event();
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerLost { .. })
            | iced::Event::Window(iced::window::Event::Unfocused) => {
                state.pressed_row = None;
                state.pressed_target = None;
            }
            _ => {}
        }
        // iced redraws reactively: ask for a frame when the hovered or pressed pin changes.
        let current = (self.hovered_pin_row(bounds, cursor), state.pressed_row);
        if let iced::Event::Window(iced::window::Event::RedrawRequested(_)) = event {
            state.drawn = Some(current);
        } else if state.drawn.is_some_and(|drawn| drawn != current) {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        _viewport: &iced::Rectangle,
        _renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        if self.hovered_pin_row(layout.bounds(), cursor).is_some() {
            iced::mouse::Interaction::Pointer
        } else {
            iced::mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as _;

        let b = layout.bounds();
        if self.rows.is_empty() || b.width <= 0.0 {
            return;
        }
        let state = tree.state.downcast_ref::<GlassSensorListState>();
        let hovered_row = self.hovered_pin_row(b, cursor);
        let p = self.t.p;
        let ink = theme::rgb(p.ink);
        let ink_3 = theme::rgb(p.ink_3);
        let hairline_bg = Background::Color(theme::glass_fill(0.075));
        let trough_bg = Background::Color(theme::glass_fill(0.08));
        let pill_border = iced::Border {
            radius: iced::border::Radius::from(999.0),
            ..Default::default()
        };

        // Cull rows outside the visible scroll viewport.
        let first = (((viewport.y - b.y) / SENSOR_ROW_STRIDE).floor().max(0.0) as usize)
            .min(self.rows.len());
        let last = (((viewport.y + viewport.height - b.y) / SENSOR_ROW_STRIDE)
            .ceil()
            .max(0.0) as usize)
            .min(self.rows.len());

        let ghost_fn = theme::btn_ghost(self.t, false);

        for (idx, row) in self.rows[first..last].iter().enumerate() {
            let idx = first + idx;
            let row_y = b.y + idx as f32 * SENSOR_ROW_STRIDE;

            if idx > 0 {
                renderer.fill_quad(
                    iced::advanced::renderer::Quad {
                        bounds: iced::Rectangle {
                            x: b.x,
                            y: row_y - 1.0,
                            width: b.width,
                            height: 1.0,
                        },
                        border: iced::Border::default(),
                        shadow: iced::Shadow::default(),
                        snap: true,
                    },
                    hairline_bg,
                );
            }

            let btn_rect = Self::pin_btn_rect(b, idx);
            let show_bar = b.width >= 320.0;
            let val_w = if b.width < 240.0 { 64.0 } else { 78.0 };
            let val_gap = if b.width < 240.0 { 6.0 } else { 12.0 };
            let val_x = btn_rect.x - val_gap - val_w;
            let bar_w = 64.0;
            let bar_x = val_x - 12.0 - bar_w;
            let bar_y = row_y + (SENSOR_ROW_H - 4.0) * 0.5;
            let text_x = b.x + 2.0;
            let right_anchor = if show_bar { bar_x } else { val_x };
            let text_w = (right_anchor - 10.0 - text_x).max(40.0);

            // Name (top) & sub (bottom)
            let name_chars = ((text_w / 7.3) as usize).clamp(5, 48);
            let sub_chars = ((text_w / 6.1) as usize).clamp(6, 56);
            let name_txt = truncate_str(row.name, name_chars).into_owned();
            renderer.fill_text(
                iced::advanced::Text {
                    content: Self::fit_label(name_txt, text_w, self.row_name_f, 13.0),
                    bounds: iced::Size::new(text_w, 18.0),
                    size: iced::Pixels(13.0),
                    line_height: iced::widget::text::LineHeight::default(),
                    font: self.row_name_f,
                    align_x: iced::widget::text::Alignment::Left,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: iced::widget::text::Shaping::Auto,
                    wrapping: iced::widget::text::Wrapping::None,
                },
                iced::Point::new(text_x, row_y + 8.0),
                ink,
                *viewport,
            );

            let sub_txt = if row.sub_b.is_empty() || row.sub_a.chars().count() + 6 > sub_chars {
                truncate_str(row.sub_a, sub_chars).into_owned()
            } else {
                format_pair_truncated(row.sub_a, row.sub_b, sub_chars)
            };
            renderer.fill_text(
                iced::advanced::Text {
                    content: Self::fit_label(sub_txt, text_w, self.font, 11.0),
                    bounds: iced::Size::new(text_w, 16.0),
                    size: iced::Pixels(11.0),
                    line_height: iced::widget::text::LineHeight::default(),
                    font: self.font,
                    align_x: iced::widget::text::Alignment::Left,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: iced::widget::text::Shaping::Auto,
                    wrapping: iced::widget::text::Wrapping::None,
                },
                iced::Point::new(text_x, row_y + 26.0),
                ink_3,
                *viewport,
            );

            // Slim GlassBar (64x4) — hidden in very narrow columns so text and value stay readable.
            if show_bar {
                let bar_bounds = iced::Rectangle {
                    x: bar_x,
                    y: bar_y,
                    width: bar_w,
                    height: 4.0,
                };
                renderer.fill_quad(
                    iced::advanced::renderer::Quad {
                        bounds: bar_bounds,
                        border: pill_border,
                        shadow: iced::Shadow::default(),
                        snap: true,
                    },
                    trough_bg,
                );
                let f = row.frac.clamp(0.0, 1.0);
                if f > 0.005 {
                    let c = theme::rgb(row.accent);
                    let fill_w = (bar_w * f).max(4.0).min(bar_w);
                    renderer.fill_quad(
                        iced::advanced::renderer::Quad {
                            bounds: iced::Rectangle {
                                width: fill_w,
                                ..bar_bounds
                            },
                            border: pill_border,
                            shadow: iced::Shadow::default(),
                            snap: true,
                        },
                        Background::Gradient(iced::Gradient::Linear(
                            iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                                .add_stop(0.0, iced::Color { a: 0.72, ..c })
                                .add_stop(1.0, theme::mix_color(c, iced::Color::WHITE, 0.25)),
                        )),
                    );
                }
            }

            // Right-aligned mono value
            let val_txt = match &row.val_override {
                Some(s) => s.to_string(),
                None => format_sensor_explorer_val(row.value, row.unit, self.temp_unit),
            };
            renderer.fill_text(
                iced::advanced::Text {
                    content: val_txt,
                    bounds: iced::Size::new(val_w, 18.0),
                    size: iced::Pixels(12.5),
                    line_height: iced::widget::text::LineHeight::default(),
                    font: self.mono,
                    align_x: iced::widget::text::Alignment::Right,
                    align_y: iced::alignment::Vertical::Center,
                    shaping: iced::widget::text::Shaping::Auto,
                    wrapping: iced::widget::text::Wrapping::None,
                },
                iced::Point::new(val_x + val_w, row_y + SENSOR_ROW_H * 0.5),
                ink,
                *viewport,
            );

            // Pinned readings are status labels. They have no mouse or touch target.
            let pinned = row.target.pinned(self.workspace);
            let status = if state.pressed_row == Some(idx) && hovered_row == Some(idx) {
                button::Status::Pressed
            } else if hovered_row == Some(idx) {
                button::Status::Hovered
            } else {
                button::Status::Active
            };
            let btn_style = ghost_fn(theme, status);
            if let Some(bg) = btn_style.background {
                renderer.fill_quad(
                    iced::advanced::renderer::Quad {
                        bounds: btn_rect,
                        border: btn_style.border,
                        shadow: btn_style.shadow,
                        snap: btn_style.snap,
                    },
                    bg,
                );
            }
            renderer.fill_text(
                iced::advanced::Text {
                    content: if pinned { "Pinned" } else { "Pin" }.to_owned(),
                    bounds: btn_rect.size(),
                    size: iced::Pixels(11.5),
                    line_height: iced::widget::text::LineHeight::default(),
                    font: self.font,
                    align_x: iced::widget::text::Alignment::Center,
                    align_y: iced::alignment::Vertical::Center,
                    shaping: iced::widget::text::Shaping::Auto,
                    wrapping: iced::widget::text::Wrapping::None,
                },
                iced::Point::new(
                    btn_rect.x + btn_rect.width * 0.5,
                    btn_rect.y + btn_rect.height * 0.5,
                ),
                if pinned {
                    theme::rgb(self.t.data_primary)
                } else {
                    btn_style.text_color
                },
                *viewport,
            );
        }
    }
}

pub(crate) fn format_trigger_desc(
    trigger: &airglow_core::automations::Trigger,
    unit: TempUnit,
) -> String {
    match trigger {
        airglow_core::automations::Trigger::TempAbove { source, temp_c } => {
            let src = match source {
                TempSource::Max => "the hotter part",
                TempSource::Cpu => "processor",
                TempSource::Gpu => "graphics card",
                TempSource::Liquid => "coolant",
            };
            format!("When {src} is above {}", unit.format_temp(*temp_c as f32))
        }
        other => other.describe(),
    }
}

fn format_temp_delta(delta_c: f32, unit: TempUnit) -> String {
    match unit {
        TempUnit::C => format!("{delta_c:.1} °C"),
        TempUnit::F => format!("{:.1} °F", delta_c * 1.8),
    }
}

fn format_temp_delta_compact(delta_c: f32, unit: TempUnit) -> String {
    let val = match unit {
        TempUnit::C => delta_c,
        TempUnit::F => delta_c * 1.8,
    };
    if (val - val.round()).abs() < 0.05 {
        format!("{:.0}{}", val.round(), unit.suffix())
    } else {
        format!("{val:.1}{}", unit.suffix())
    }
}

fn normalize_angle_deg(angle: f32) -> u16 {
    if angle.is_finite() {
        (angle.rem_euclid(360.0).round() as u16) % 360
    } else {
        0
    }
}

fn format_sensor_explorer_val(val: f32, unit_str: &str, temp_unit: TempUnit) -> String {
    match unit_str {
        "°C" => format!("{:.1} {}", temp_unit.convert(val), temp_unit.suffix()),
        "°F" | "%" | "W" => format!("{val:.1} {unit_str}"),
        "RPM" | "MHz" => format!("{val:.0} {unit_str}"),
        "V" => format!("{val:.3} V"),
        _ if unit_str.is_empty() => format!("{val:.1}"),
        _ => format!("{val:.1} {unit_str}"),
    }
}

fn normalize_sensor_fraction(val: f32, sensor_type: &str, unit_str: &str) -> f32 {
    if unit_str == "%"
        || ascii_contains_ignore_case(sensor_type, "load")
        || ascii_contains_ignore_case(sensor_type, "control")
    {
        (val / 100.0).clamp(0.02, 1.0)
    } else if unit_str.contains('°') || ascii_contains_ignore_case(sensor_type, "temp") {
        ((val - 20.0) / 75.0).clamp(0.04, 1.0)
    } else if unit_str == "W" || ascii_contains_ignore_case(sensor_type, "power") {
        (val / 250.0).clamp(0.03, 1.0)
    } else if unit_str == "RPM" || ascii_contains_ignore_case(sensor_type, "fan") {
        (val / 2400.0).clamp(0.03, 1.0)
    } else if unit_str == "MHz" || ascii_contains_ignore_case(sensor_type, "clock") {
        (val / 5500.0).clamp(0.05, 1.0)
    } else if unit_str == "V" || ascii_contains_ignore_case(sensor_type, "voltage") {
        (val / 1.6).clamp(0.05, 1.0)
    } else {
        (val / 100.0).clamp(0.06, 1.0)
    }
}

/// Formats `"{a} · {b}"` truncated to `max_chars` in a single allocation.
fn format_pair_truncated(a: &str, b: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity((a.len() + 5 + b.len()).min(max_chars * 2 + 4));
    let mut chars = a.chars().chain(" · ".chars()).chain(b.chars());
    let limit = max_chars.saturating_sub(1);
    for ch in chars.by_ref().take(limit) {
        out.push(ch);
    }
    if let Some(last) = chars.next() {
        if chars.next().is_some() {
            out.push('…');
        } else {
            out.push(last);
        }
    }
    out
}

/// Both presentations must show exactly the readings we actually have.
/// In particular, the Windows fallback does not supply GPU load or temperatures.
fn builtin_sensor_rows(
    s: &sensors::SensorSnapshot,
    unit: TempUnit,
    t: DesignTokens,
) -> Vec<GlassSensorRowData<'_>> {
    let cpu = short_hw_str(&s.cpu_name);
    let gpu = short_hw_str(&s.gpu_name);
    let readings = [
        (
            "Processor temperature",
            cpu,
            s.cpu_temp,
            t.data_primary,
            OverviewTileKind::CpuTemp,
        ),
        (
            "Processor load",
            cpu,
            Some(s.cpu_load),
            t.data_primary,
            OverviewTileKind::CpuLoad,
        ),
        (
            "Graphics temperature",
            gpu,
            s.gpu_temp,
            t.data_secondary,
            OverviewTileKind::GpuTemp,
        ),
        (
            "Graphics load",
            gpu,
            crate::views::gpu_load_reading(s),
            t.data_secondary,
            OverviewTileKind::GpuLoad,
        ),
        (
            "System memory usage",
            "System RAM",
            Some(s.ram_load),
            t.pink_rose,
            OverviewTileKind::RamUsage,
        ),
        (
            "Total CPU + GPU power",
            "Package + board power",
            s.total_power_w,
            t.p.brass_hi,
            OverviewTileKind::PowerDraw,
        ),
        (
            "Drive temperature",
            "Primary storage",
            s.ssd_temp,
            t.p.ok,
            OverviewTileKind::DriveTemp,
        ),
        (
            "Network download",
            "Active adapter",
            s.net_down_bps,
            t.data_primary,
            OverviewTileKind::NetDown,
        ),
    ];
    readings
        .into_iter()
        .filter_map(|(name, sub_a, raw, accent, kind)| {
            let value = raw.filter(|v| v.is_finite())?;
            let (display, frac) = match kind {
                OverviewTileKind::CpuTemp
                | OverviewTileKind::GpuTemp
                | OverviewTileKind::DriveTemp => (
                    Cow::Owned(sensors::format_temp(Some(value), unit)),
                    (value - 20.0) / 75.0,
                ),
                OverviewTileKind::PowerDraw => (Cow::Owned(format!("{value:.0} W")), value / 280.0),
                OverviewTileKind::NetDown => (
                    Cow::Owned(sensors::format_throughput(Some(value))),
                    value / (5.0 * 1024.0 * 1024.0),
                ),
                _ => (
                    pct_cow(value.round().clamp(0.0, 100.0) as u8),
                    value / 100.0,
                ),
            };
            Some(GlassSensorRowData {
                name,
                sub_a,
                sub_b: "",
                value,
                unit: "",
                val_override: Some(display),
                frac: frac.clamp(0.0, 1.0),
                accent,
                target: PinTarget::Builtin(kind),
            })
        })
        .collect()
}

fn matches_builtin_reading(row: &GlassSensorRowData<'_>, query: &str) -> bool {
    let aliases = match &row.target {
        PinTarget::Builtin(OverviewTileKind::CpuTemp) => "CPU temperature",
        PinTarget::Builtin(OverviewTileKind::GpuTemp) => "GPU temperature",
        PinTarget::Builtin(OverviewTileKind::CpuLoad) => "CPU load %",
        PinTarget::Builtin(OverviewTileKind::GpuLoad) => "GPU load %",
        PinTarget::Builtin(OverviewTileKind::RamUsage) => "RAM load %",
        PinTarget::Builtin(OverviewTileKind::NetDown) => "Network throughput",
        PinTarget::Builtin(OverviewTileKind::DriveTemp) => "SSD NVMe temperature",
        _ => "",
    };
    query.split_whitespace().all(|word| {
        [
            row.name,
            row.sub_a,
            row.val_override.as_deref().unwrap_or(""),
            aliases,
        ]
        .iter()
        .any(|field| ascii_contains_ignore_case(field, word))
    })
}

fn device_sensor_status(
    s: &sensors::SensorSnapshot,
    engine_dead: bool,
) -> (&'static str, &'static str) {
    if engine_dead {
        ("Offline", "Restart Airglow")
    } else if s.is_cached_fallback {
        ("Cached", "Reconnecting")
    } else if s.has_live_sensors() {
        let provider = if s.has_native_sensors() { "Linux sensors" } else { "LibreHardwareMonitor" };
        (if s.thermal_incomplete() { "Partial" } else { "Live" }, provider)
    } else if s.is_simulated() {
        ("Demo", "Includes simulated data")
    } else {
        ("Basic", "System readings")
    }
}

pub fn view_devices<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;

    let total_zones = app.snapshot.config.zones.len();
    let enabled_zones = app
        .snapshot
        .config
        .zones
        .iter()
        .filter(|z| z.enabled)
        .count();
    let total_leds: usize = app
        .snapshot
        .config
        .zones
        .iter()
        .filter(|z| z.enabled)
        .map(|z| z.layout.total_leds())
        .sum();
    let mut builtin = if s.readings.is_empty() {
        builtin_sensor_rows(s, unit, t)
    } else {
        Vec::new()
    };
    let sensor_count = s.readings.len() + builtin.len();

    let body_width = app.window_size.width
        - if crate::shell::rail_mode(app) {
            crate::shell::RAIL_W
        } else {
            crate::shell::SIDEBAR_W
        };
    let compact = body_width < 900.0 || app.window_size.height < 670.0;
    let stack_zone_actions = body_width < 990.0;
    let summary_card = |icon: UiIcon,
                        label: &'static str,
                        big_val: Cow<'a, str>,
                        pill_txt: Cow<'a, str>,
                        sub: Cow<'a, str>,
                        accent: u32| {
        // Glass: label, big number, then one caption line that carries the state.
        let (head_tag, caption): (Element<'a, Message>, Cow<'a, str>) = if compact {
            (Space::new().width(0).into(), pill_txt)
        } else if t.glass {
            (
                Space::new().width(0).into(),
                Cow::Owned(format!("{pill_txt} · {sub}")),
            )
        } else {
            (tag(t, pill_txt, 10.0, mono, accent, [2, 8], Some(accent)), sub)
        };
        container(
            column![
                row![
                    icon_badge(t, icon, accent, 15.0, 5),
                    text(label)
                        .size(if t.glass { 12.5 } else { 11.0 })
                        .font(if t.glass {
                            font
                        } else {
                            theme::ui_semibold(t.design)
                        })
                        .color(theme::rgb(p.ink_2))
                        // The label yields to the state tag in narrow cards (it wraps; the
                        // tag keeps one line and stays inside the card).
                        .width(Length::Fill),
                    head_tag,
                ]
                .spacing(if t.glass { 8 } else { 7 })
                .align_y(Alignment::Center),
                text(big_val)
                    .size(if compact {
                        29
                    } else if t.glass {
                        44
                    } else {
                        36
                    })
                    .font(if t.glass {
                        theme::numeral_light(t.design)
                    } else {
                        theme::ui_bold(t.design)
                    })
                    .color(theme::rgb(p.ink)),
                text(caption)
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(if t.glass { 2 } else { 4 }),
        )
        .padding(if compact { 10 } else { gpad(t, 14, 16) })
        .width(Length::Fill)
        // Glass: one shared height so a two-line caption never leaves the row ragged.
        .height(if compact {
            Length::Fixed(100.0)
        } else if t.glass {
            Length::Fixed(144.0)
        } else {
            Length::Shrink
        })
        .class(theme::rich_instrument_card_cls(card_tint(t, accent), false))
    };

    let preview = crate::launch_flags().preview;
    let direct = app.snapshot.hid_devices.iter().filter(|d| d.online).count();
    let usb_busy = app.snapshot.hid_devices.len() - direct;
    let additional = app.snapshot.usb_controllers.len();
    let usb_online = direct + additional;
    let (usb_label, usb_detail) = match (usb_online, usb_busy) {
        _ if preview => ("Preview", "USB off"),
        _ if additional > 0 => ("Detected", "See device details"),
        (0, 0) => ("None found", "Direct USB"),
        (0, _) => ("Unavailable", "Check other RGB apps"),
        (_, 0) => ("Connected", "Direct USB"),
        _ => ("Connected", "Some devices busy"),
    };
    let orgb = &app.snapshot.openrgb;
    let (sdk_label, sdk_detail) = if preview {
        ("Preview", "Bridge off")
    } else if !app.snapshot.config.settings.openrgb_enabled {
        ("Off", "Enable in Settings")
    } else if orgb.starting {
        ("Starting", "Checking for lights")
    } else if !orgb.connected {
        ("Offline", "Check connections")
    } else if orgb.controller_count == 0 {
        ("Online", "No devices found")
    } else {
        ("Online", "Lighting service")
    };
    let (sensor_label, sensor_detail) = device_sensor_status(s, app.engine_dead);
    let partial = !app.engine_dead && s.has_live_sensors() && s.thermal_incomplete();
    let zone_detail = if app.snapshot.using_sample_zones {
        Cow::Borrowed("Sample layout")
    } else if !crate::views::has_rgb_controller(app) {
        Cow::Borrowed("Offline layout")
    } else {
        Cow::Owned(format!("{:.0} FPS", app.snapshot.fps))
    };
    let top_summary = row![
        summary_card(
            UiIcon::Devices,
            if compact { "USB" } else { "USB controllers" },
            if preview {
                Cow::Borrowed("—")
            } else {
                int_cow(usb_online as i32)
            },
            Cow::Borrowed(usb_label),
            Cow::Borrowed(usb_detail),
            p.ok,
        ),
        summary_card(
            UiIcon::Lighting,
            "OpenRGB",
            if preview {
                Cow::Borrowed("—")
            } else {
                int_cow(
                    if orgb.connected && app.snapshot.config.settings.openrgb_enabled {
                        orgb.controller_count as i32
                    } else {
                        0
                    },
                )
            },
            Cow::Borrowed(sdk_label),
            Cow::Borrowed(sdk_detail),
            t.data_secondary,
        ),
        summary_card(
            UiIcon::Sparkle,
            if compact { "LEDs" } else { "Enabled LEDs" },
            int_cow(total_leds as i32),
            if compact && app.snapshot.using_sample_zones {
                Cow::Borrowed("Sample layout")
            } else {
                Cow::Owned(format!("{enabled_zones} of {total_zones} zones"))
            },
            zone_detail.clone(),
            p.brass_hi,
        ),
        summary_card(
            UiIcon::Sliders,
            "Sensors",
            int_cow(sensor_count as i32),
            Cow::Borrowed(sensor_label),
            Cow::Borrowed(sensor_detail),
            if partial || app.engine_dead || s.is_cached_fallback { p.warm } else { t.data_primary },
        ),
    ]
    .spacing(t.sp(12));

    // Left Main Split (`FillPortion(6)`): Connected RGB & Fan Controllers + Zone Geometry Deck
    let mut hw_scroll_col = column![].spacing(list_gap(t, 10));

    // Connected USB HID / OpenRGB controller cards
    let row_pad: [u16; 2] = if t.glass { [12, 2] } else { [12, 12] };
    let mut hw_rows = 0usize;
    if additional == 0 && app.snapshot.hid_devices.is_empty() && app.snapshot.openrgb.controllers.is_empty() {
        hw_scroll_col = list_push(
            t,
            hw_scroll_col,
            hw_rows,
            container(
                row![
                    icon_badge(t, UiIcon::Devices, t.data_primary, 16.0, 7),
                    column![
                        text(if app.snapshot.using_sample_zones { "Sample layout" } else { "Saved layout" })
                            .size(13.5)
                            .font(theme::ui_semibold(t.design)),
                        text(if crate::launch_flags().preview {
                            "Experiment with lighting on the sample PC."
                        } else if compact {
                            "Connect a controller to use your lights."
                        } else {
                            "Preview your effects here. Connect a USB controller or OpenRGB to light your PC."
                        })
                        .size(12.0)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(text(if crate::launch_flags().preview { "Explore" } else { "Connect" }).size(12).font(theme::ui_semibold(t.design)))
                        .padding([6, 10])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::OpenSetupGuide(crate::SetupGoal::Lighting)),
                ]
                .spacing(if t.glass { 12 } else { 10 })
                .align_y(Alignment::Center),
            )
            .padding(row_pad)
            .width(Length::Fill)
            .style(list_row_style(t)),
        );
        hw_rows += 1;
    } else {
        if !preview && !app.engine_dead {
            for controller in app.snapshot.usb_controllers.iter() {
                hw_scroll_col = list_push(t, hw_scroll_col, hw_rows,
                    container(crate::usb_ui::view(app, controller, t, font))
                        .padding(row_pad).width(Length::Fill).style(list_row_style(t)));
                hw_rows += 1;
            }
        }
        for dev in app.snapshot.hid_devices.iter() {
            let health_col = if dev.online { p.ok } else { p.warm };
            let channel = crate::channel_ui::for_native(&app.snapshot.led_setup, &dev.id);
            let name = channel.map(|ch|ch.controller.as_str()).unwrap_or(dev.name.as_str());
            let action: Element<'_, Message> = if let Some(ch) = channel.filter(|_|dev.online) {
                button(text("LEDs").size(11.5).font(font)).padding([5,10])
                    .class(quiet_btn_cls(false))
                    .on_press(Message::ChannelSetup(crate::channel_ui::Action::OpenAt(ch.target.clone())))
                    .into()
            } else {
                text(if dev.online { "Healthy" } else { "Busy" })
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(if t.glass { p.ink_2 } else { health_col })).into()
            };
            hw_scroll_col = list_push(
                t,
                hw_scroll_col,
                hw_rows,
                container(
                    row![
                        icon_badge(t, UiIcon::Devices, health_col, 16.0, 7),
                        column![
                            row![
                                text(name)
                                    .size(13.5)
                                    .font(theme::ui_semibold(t.design)),
                                tag(t, "USB HID", 9.5, mono, t.data_primary, [2, 7], Some(t.data_primary)),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(format!("{} · {}", dev.kind, dev.note))
                                .size(if t.glass { 12.0 } else { 11.5 })
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(if t.glass { 3 } else { 2 })
                        .width(Length::Fill),
                        status_dot(health_col, if t.glass { 6.0 } else { 7.5 }),
                        action,
                    ]
                    .spacing(if t.glass { 12 } else { 10 })
                    .align_y(Alignment::Center),
                )
                .padding(row_pad)
                .width(Length::Fill)
                .style(list_row_style(t)),
            );
            hw_rows += 1;
        }
        for ctrl in &app.snapshot.openrgb.controllers {
            let (detail, status, ready) = crate::channel_ui::controller_summary(&app.snapshot, ctrl);
            let tint = if ready { p.ok } else { p.warm };
            let channel = crate::channel_ui::for_sdk(&app.snapshot.led_setup, ctrl.index);
            let name = channel.map(|ch|ch.controller.as_str()).or_else(|| {
                app.snapshot.openrgb_meta.iter().find(|m| m.index == ctrl.index)
                    .and_then(|m|m.network_lighting()).map(|lan|lan.provider.label())
            }).unwrap_or(ctrl.name.as_str());
            let short_name = match name.rsplit_once(" #") {
                Some((model, number)) if number.parse::<usize>().is_ok() =>
                    format!("{} #{number}",truncate_str(model,22)),
                _ => truncate_str(name,26).into(),
            };
            let action: Element<'_, Message> = if let Some(ch) = channel.filter(|ch|ch.blocked.is_none()) {
                let caption = if ch.paused() { "Review" }
                    else if ch.needs_setup() && ch.external_editor { "Steps" }
                    else if ch.needs_setup() { "Set up" } else { "LEDs" };
                button(text(caption).size(11.5).font(font))
                    .padding([5,10]).class(quiet_btn_cls(false))
                    .on_press(Message::ChannelSetup(crate::channel_ui::Action::OpenAt(ch.target.clone())))
                    .into()
            } else {
                text(status)
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(if t.glass { p.ink_2 } else { tint })).into()
            };
            hw_scroll_col = list_push(
                t,
                hw_scroll_col,
                hw_rows,
                container(
                    row![
                        icon_badge(t, UiIcon::Lighting, t.data_secondary, 15.0, 6),
                        column![
                            row![
                                text(short_name)
                                    .size(13)
                                    .font(theme::ui_semibold(t.design)),
                                tag(t, "OpenRGB TCP", 9.5, mono, t.data_secondary, [2, 7], Some(t.data_secondary)),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(detail)
                                .size(if t.glass { 12.0 } else { 11.0 })
                                .font(if t.glass { font } else { mono })
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(if t.glass { 3 } else { 2 })
                        .width(Length::Fill),
                        status_dot(tint, if t.glass { 6.0 } else { 7.0 }),
                        action,
                    ]
                    .spacing(if t.glass { 12 } else { 10 })
                    .align_y(Alignment::Center),
                )
                .padding(if t.glass { [12, 2] } else { [11, 11] })
                .width(Length::Fill)
                .style(list_row_style(t)),
            );
            hw_rows += 1;
        }
    }
    if !preview && !app.engine_dead {
        for reading in s.kraken_x3(&app.snapshot.config.settings.lhm_url) {
            let liquid = reading.coolant_c.map(|v|unit.format_temp(v)).unwrap_or_else(||"Unavailable".into());
            let pump = reading.pump_rpm.map(|v|format!("{v} RPM")).unwrap_or_else(||"Unavailable".into());
            let tint = if reading.pump_rpm == Some(0) { p.warm } else { t.data_primary };
            hw_scroll_col = list_push(t, hw_scroll_col, hw_rows, container(row![
                icon_badge(t, UiIcon::Fans, tint, 16.0, 7),
                column![
                    text(format!("NZXT Kraken X3 · 1E71:{:04X}",reading.pid)).size(13.5).font(theme::ui_semibold(t.design)),
                    text(format!("Pump {pump}   ·   Coolant {liquid}")).size(12.5).font(font).color(theme::rgb(tint)),
                    text(format!("Readings from {}",reading.source.label())).size(12.0).font(font).color(theme::rgb(p.ink_2)),
                ].spacing(3).width(Length::Fill)
            ].spacing(10).align_y(Alignment::Center))
            .padding(row_pad).width(Length::Fill).style(list_row_style(t)));
            hw_rows += 1;
        }
    }

    let mut zones_heading = row![
        text("Zones and colour order")
            .size(title_px(t))
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
        Space::new().width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !preview {
        zones_heading = zones_heading.push(button(
            row![
                icon_canvas(UiIcon::Refresh, theme::rgb(p.ink_2), 11.5),
                text("Rediscover zones").size(11).font(font),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 10])
        .class(quiet_btn_cls(false))
        .on_press(Message::RediscoverZones));
    }
    if t.glass {
        // A little air above the second group so it reads as its own list.
        hw_scroll_col = hw_scroll_col.push(
            container(zones_heading).padding(iced::Padding {
                top: 22.0,
                right: 0.0,
                bottom: 6.0,
                left: 2.0,
            }),
        );
    } else {
        hw_scroll_col = hw_scroll_col.push(zones_heading);
    }

    for (z_idx, z) in app.snapshot.config.zones.iter().enumerate() {
        let flashing = app.snapshot.identify_zone.as_deref() == Some(&z.id);
        let expanded = app.expanded_zone.as_deref() == Some(&z.id);
        let led_count = z.layout.total_leds();

        let zone_id = z.id.clone();
        let mut zone_check = checkbox(z.enabled)
            .label(truncate_str(&z.name, 26))
            .style(theme::checkbox_style(t))
            .on_toggle(move |_| Message::ToggleZone(zone_id.clone()));
        if t.glass {
            zone_check = zone_check.text_size(13.5).spacing(10);
        }

        let zone_meta = format!("{led_count} LEDs · {}", z.layout.shape_label());
        // Glass: the LED count sits under the name so the row actions never get pushed out.
        let zone_name: Element<'a, Message> = if t.glass {
            column![
                zone_check,
                container(text(zone_meta).size(11.5).font(font).color(theme::rgb(p.ink_3)))
                    .padding(iced::Padding {
                        left: 26.0,
                        ..Default::default()
                    }),
            ]
            .spacing(2)
            .width(Length::Fill)
            .into()
        } else {
            // The tag sits under the name too, so in a narrow window the row's actions keep
            // their full size instead of being squeezed to empty boxes.
            column![
                zone_check,
                container(tag(t, zone_meta, 10.5, mono, p.brass_hi, [2, 8], Some(p.brass)))
                    .padding(iced::Padding {
                        left: 26.0,
                        ..Default::default()
                    }),
            ]
            .spacing(4)
            .width(Length::Fill)
            .into()
        };

        let removal = crate::DeviceAction::RemoveZone(z.id.clone());
        let confirming = app.pending_device_action.as_ref() == Some(&removal);
        let identify = !preview
            && z.enabled
            && !app.snapshot.using_sample_zones
            && crate::views::has_rgb_controller(app);
        let mut actions = row![
            button(
                row![
                    color_order_dots(z.color_order),
                    text(color_order_label(z.color_order))
                        .size(10.5)
                        .font(mono),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 9])
            .class(quiet_btn_cls(false))
            .on_press(Message::CycleZoneColorOrder(z.id.clone())),
            button(
                text(if !identify {
                    "Edit lights"
                } else if flashing {
                    "Blinking…"
                } else {
                    "Identify"
                })
                .size(11)
                .font(font),
            )
            .padding([4, 10])
            .class(quiet_btn_cls(flashing))
            .on_press(if identify {
                Message::IdentifyZone(z.id.clone())
            } else {
                Message::EditZoneLighting(z.id.clone())
            }),
            button(
                text(if expanded { "Close" } else { "Geometry" })
                    .size(11)
                    .font(font),
            )
            .padding([4, 10])
            .class(quiet_btn_cls(expanded))
            .on_press(Message::ToggleExpandZone(z.id.clone())),
        ]
        .spacing(if t.glass { 8 } else { 6 })
        .align_y(Alignment::Center);
        if !preview {
            actions = actions.push(
                button(text("Remove…").size(11).font(font))
                    .padding([4, 8])
                    .class(quiet_btn_cls(false))
                    .on_press(Message::ReviewDeviceAction(Some(removal.clone()))),
            );
        }

        let header_row: Element<'a, Message> = if confirming {
            crate::views::device_confirmation(
                t,
                font,
                removal,
                format!(
                    "Remove “{}” from the layout? Its custom lighting settings will be cleared.",
                    z.name
                ),
                "Remove zone",
            )
        } else if stack_zone_actions {
            column![zone_name, actions]
                .spacing(6)
                .width(Length::Fill)
                .into()
        } else {
            row![zone_name, actions]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
        };
        let mut zone_col = column![header_row].spacing(if t.glass { 12 } else { 9 });
        if expanded && !confirming {
            zone_col = zone_col.push(zone_setup_editor(app,z,t,font));
        }

        if t.glass {
            hw_scroll_col = list_push(
                t,
                hw_scroll_col,
                z_idx,
                zone_col.padding([10, 2]).width(Length::Fill),
            );
        } else {
            hw_scroll_col = list_push(
                t,
                hw_scroll_col,
                z_idx,
                container(zone_col)
                    .padding([9, 11])
                    .width(Length::Fill)
                    .style(list_row_style(t)),
            );
        }
    }

    let left_controllers_inner = container(
        column![
            row![
                icon_canvas(UiIcon::Devices, theme::rgb(head_icon(t, p.brass_hi)), 16.0),
                text(if crate::launch_flags().preview { "Sample rig" } else { "Connected controllers" })
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        icon_canvas(if crate::launch_flags().preview { UiIcon::Lighting } else { UiIcon::Refresh }, theme::rgb(t.primary_ink), 13.0),
                        text(if crate::launch_flags().preview { "Lighting" } else { "Rescan" })
                            .size(12)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 14])
                .style(theme::btn_primary(t))
                .on_press(if crate::launch_flags().preview {
                    Message::SelectTab(crate::Tab::Lighting)
                } else {
                    Message::RescanHardware
                }),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            crate::channel_ui::entry_points(t, preview),
            theme::styled_scrollable(
                container(hw_scroll_col)
                    .padding(iced::Padding {
                        top: 0.0,
                        right: 12.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
        ]
        .spacing(if t.glass { 12 } else { 11 })
        .height(Length::Fill),
    )
    .padding(gpad(t, 15, 16))
    .width(Length::Fill)
    .height(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let left_controllers_card: Element<'a, Message> = if t.glass {
        left_controllers_inner
            .width(Length::FillPortion(6))
            .height(Length::Fill)
            .into()
    } else {
        theme::shadow_wrap(
            left_controllers_inner,
            t,
            theme::panel_radius_for(t),
            theme::card_shadow(t, false),
        )
        .width(Length::FillPortion(6))
        .height(Length::Fill)
        .into()
    };

    // Right Main Split (`FillPortion(5)`): Searchable Live Sensor Explorer + RGB Conflict Guard
    let q = app.sensor_search_query.trim();
    let page = crate::sensor_browser::Page::new(&s.readings, q, app.sensor_page);
    let (rows, match_count) = if s.readings.is_empty() {
        builtin.retain(|row| matches_builtin_reading(row, q));
        let count = builtin.len();
        (builtin, count)
    } else {
        let rows = page
            .rows
            .iter()
            .map(|&reading| {
                let accent = if reading.sensor_type.eq_ignore_ascii_case("Temperature") {
                    t.pink_rose
                } else if reading.sensor_type.eq_ignore_ascii_case("Load") {
                    t.data_primary
                } else if reading.sensor_type.eq_ignore_ascii_case("Power") {
                    p.brass_hi
                } else {
                    t.data_secondary
                };
                GlassSensorRowData {
                    name: &reading.name,
                    sub_a: &reading.hardware,
                    sub_b: &reading.sensor_type,
                    val_override: None,
                    value: reading.value,
                    unit: &reading.unit,
                    frac: normalize_sensor_fraction(
                        reading.value,
                        &reading.sensor_type,
                        &reading.unit,
                    ),
                    accent,
                    target: PinTarget::Sensor(reading.id.clone()),
                }
            })
            .collect();
        (rows, page.total)
    };

    let sensor_rows: Element<'a, Message> = if rows.is_empty() {
        container(
            column![
                text("No matching sensors")
                    .size(14)
                    .font(theme::ui_semibold(t.design)),
                text("Try a device name, a sensor type or a unit.")
                    .size(12.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                button(text("Clear search").size(12.5).font(font))
                    .padding([6, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::SensorSearchChanged(String::new())),
            ]
            .spacing(8),
        )
        .padding([12, 4])
        .into()
    } else if t.glass {
        Element::new(GlassSensorList {
            rows,
            workspace: app.snapshot.config.active_workspace(),
            t,
            font,
            row_name_f: row_name_font(t),
            mono,
            temp_unit: unit,
        })
    } else {
        let mut row_items = Column::with_capacity(rows.len()).spacing(list_gap(t, 7));
        for reading in rows {
            let pinned = reading
                .target
                .pinned(app.snapshot.config.active_workspace());
            let sparkbar = iced::widget::canvas(BarMeterCanvas {
                fraction: reading.frac,
                accent: reading.accent,
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: true,
            })
            .width(Length::Fixed(76.0))
            .height(Length::Fixed(16.0));
            let subtitle = if reading.sub_b.is_empty() {
                truncate_str(reading.sub_a, 36)
            } else {
                Cow::Owned(format_pair_truncated(reading.sub_a, reading.sub_b, 36))
            };
            let value = reading.val_override.unwrap_or_else(|| {
                Cow::Owned(format_sensor_explorer_val(
                    reading.value,
                    reading.unit,
                    unit,
                ))
            });
            let mut item = row![
                column![
                    text(truncate_str(reading.name, 26))
                        .size(12.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ink)),
                    text(subtitle)
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill)
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if app.window_size.width >= 1060.0 {
                item = item.push(sparkbar);
            }
            item = item
                .push(
                    text(value)
                        .size(12)
                        .font(mono)
                        .color(theme::rgb(p.ink))
                        .width(82)
                        .align_x(iced::alignment::Horizontal::Right),
                )
                .push(
                    button(
                        text(if pinned { "Pinned" } else { "Pin" })
                            .size(12)
                            .font(theme::ui_semibold(t.design)),
                    )
                    .padding([5, 9])
                    .class(theme::btn_secondary_cls(false))
                    .on_press_maybe((!pinned).then(|| reading.target.message())),
                );
            row_items = row_items.push(
                container(item)
                    .padding([7, 10])
                    .width(Length::Fill)
                    .style(theme::well_style(t)),
            );
        }
        row_items.into()
    };

    let mut explorer_col = column![
        row![
            icon_canvas(UiIcon::Search, theme::rgb(head_icon(t, t.data_primary)), 15.0),
            text("Sensors")
                .size(title_px(t))
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
            Space::new().width(Length::Fill),
            tag(
                t,
                if q.is_empty() {
                    format!(
                        "{match_count} {}",
                        if app.engine_dead {
                            "last known"
                        } else if s.is_cached_fallback {
                            "cached"
                        } else if s.readings.is_empty() || partial || !s.has_live_sensors() {
                            "available"
                        } else {
                            "live"
                        }
                    )
                } else {
                    format!("{match_count} found")
                },
                10.5,
                mono,
                t.data_primary,
                [2, 9],
                Some(t.data_primary),
            ),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center),
        watch_text_input(
            text_input(
                if compact {
                    "Search sensors…"
                } else {
                    "Search by name, device or unit…"
                },
                &app.sensor_search_query
            )
            .size(if t.glass { 13.0 } else { 12.5 })
            .padding(if t.glass { [8, 12] } else { [5, 5] })
            .style(theme::text_input_style(t))
            .on_input(Message::SensorSearchChanged)
            .width(Length::Fill),
        ),
    ]
    .spacing(if t.glass { 12 } else { 10 })
    .height(Length::Fill);

    if let Some(controls) = page.controls(t) {
        explorer_col = explorer_col.push(controls);
    }
    if app.engine_dead || partial {
        let detail = if app.engine_dead {
            "The hardware engine stopped. Restart Airglow to refresh these readings."
        } else {
            "A temperature sensor stopped reporting. Airglow checks for it automatically."
        };
        explorer_col = explorer_col.push(text(detail).size(12).font(font).color(theme::rgb(p.warm)));
    } else if s.has_native_sensors() {
        explorer_col = explorer_col.push(
            text("Linux hardware readings are read-only. Pin a sensor to track it on Overview.")
                .size(12).font(font).color(theme::rgb(p.ink_2)),
        );
    } else if !s.lhm_connected || s.is_cached_fallback {
        let detail = if s.is_cached_fallback {
            "Last readings shown. Reconnecting to LibreHardwareMonitor…"
        } else if s.native.is_some() {
            "No Linux hardware sensors are reporting. Airglow checks again automatically."
        } else if s.is_simulated() {
            "Demo readings include sample temperatures and power."
        } else if preview {
            "Sample readings are off. CPU and memory usage come from your system."
        } else {
            "Connect sensors to see temperatures and fan data."
        };
        explorer_col = explorer_col.push(
            row![
                text(detail)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_2))
                    .width(Length::Fill),
                button(
                    text(if crate::launch_flags().preview {
                        "Explore"
                    } else {
                        "Setup guide"
                    })
                    .size(12)
                    .font(theme::ui_semibold(t.design))
                )
                .padding([5, 9])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::OpenSetupGuide(crate::SetupGoal::Sensors)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    explorer_col = explorer_col.push(
        theme::styled_scrollable(
            container(sensor_rows)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
            t,
        )
        .id(iced::widget::Id::new(crate::sensor_browser::LIST_ID))
        .height(Length::Fill),
    );

    let sensor_explorer_inner = container(explorer_col)
        .padding(gpad(t, 15, 16))
    .width(Length::Fill)
    .height(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    let sensor_explorer_card: Element<'a, Message> = if t.glass {
        sensor_explorer_inner.into()
    } else {
        theme::shadow_wrap(
            sensor_explorer_inner,
            t,
            theme::panel_radius_for(t),
            theme::card_shadow(t, false),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    // RGB Conflict Guard Card anchored at bottom of Right column
    let conflict_guard_card: Element<'a, Message> =
        if let Some(banner) = view_conflict_banner(app, t, font) {
            container(theme::styled_scrollable(banner, t))
                .max_height((app.window_size.height * 0.25).clamp(120.0, 340.0))
                .width(Length::Fill)
                .into()
        } else if crate::launch_flags().preview {
            container(
                text("Device output and app controls are disabled in preview.")
                    .size(12.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
            )
            .padding(gpad(t, 12, 14))
            .width(Length::Fill)
            .class(theme::rich_instrument_card_cls(
                card_tint(t, t.data_primary),
                false,
            ))
            .into()
        } else if !app.snapshot.conflicts.is_empty() {
            container(
                row![
                    text("RGB apps detected. Warnings are hidden.")
                        .size(12.5)
                        .color(theme::rgb(p.ink_2))
                        .font(font)
                        .width(Length::Fill),
                    button(text("Manage").size(12).font(font))
                        .padding([5, 10])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::JumpSettingsSection(
                            crate::SettingsSection::General
                        )),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(gpad(t, 12, 14))
            .width(Length::Fill)
            .class(theme::rich_instrument_card_cls(card_tint(t, p.warm), false))
            .into()
        } else {
            container(
                row![
                    icon_badge(t, UiIcon::Check, p.ok, 14.0, 5),
                    column![
                        text("No RGB conflicts detected")
                            .size(if t.glass { 13.0 } else { 12.5 })
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(if t.glass { p.ink } else { p.ok })),
                        text(if compact { "Scan again after closing another app." } else { "No competing RGB apps found in the last scan." })
                            .size(if t.glass { 12.0 } else { 11.0 })
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(if t.glass { 2 } else { 1 })
                    .width(Length::Fill),
                    button(text("Scan").size(11.5).font(font))
                        .padding([5, 11])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::RescanHardware),
                ]
                .spacing(if t.glass { 12 } else { 9 })
                .align_y(Alignment::Center),
            )
            .padding(gpad(t, 12, 16))
            .width(Length::Fill)
            .class(theme::rich_instrument_card_cls(card_tint(t, p.ok), false))
            .into()
        };

    let right_col = column![sensor_explorer_card, conflict_guard_card]
        .spacing(t.sp(12))
        .width(Length::FillPortion(5))
        .height(Length::Fill);

    let top_summary: Element<'a, Message> = if t.chapters() {
        let live = (!preview).then(|| {
            let metric = |name: &'static str, count: usize, state: String, detail: String| {
                let mut line = row![
                    text(name).font(theme::ui_semibold(t.design)).size(13).width(78),
                    text(count.to_string()).size(20).font(theme::numeral_regular(t.design)).width(56),
                    text(state).size(12.5).font(font).color(theme::rgb(p.ink_2)).width(Length::Fill),
                ].spacing(5).align_y(Alignment::Center);
                if body_width >= 1100.0 || (480.0..760.0).contains(&body_width) {
                    line = line.push(text(detail).size(12).font(font).color(theme::rgb(p.ink_2)));
                }
                line
            };
            let sdk_count = if orgb.connected && app.snapshot.config.settings.openrgb_enabled {
                orgb.controller_count as usize
            } else {
                0
            };
            column![
                metric("USB", usb_online, usb_label.into(), usb_detail.into()),
                crate::views::rule_line(theme::rgb(t.line_soft), true),
                metric("OpenRGB", sdk_count, sdk_label.into(), sdk_detail.into()),
                crate::views::rule_line(theme::rgb(t.line_soft), true),
                metric("LEDs", total_leds, zone_detail.to_string(), format!("{enabled_zones} of {total_zones} zones")),
                crate::views::rule_line(theme::rgb(t.line_soft), true),
                metric("Sensors", sensor_count, sensor_label.into(), sensor_detail.into()),
            ].spacing(5).width(Length::Fill).into()
        });
        crate::chapters::devices(app, t, sensor_count, body_width, live)
    } else {
        top_summary.into()
    };
    if t.chapters() && (body_width < 850.0 || app.window_size.height < 548.0) {
        let stack = column![
            top_summary,
            container(left_controllers_card).width(Length::Fill).height(642.0),
            right_col.width(Length::Fill).height(695.0),
        ].spacing(13).width(Length::Fill);
        return theme::styled_scrollable(container(stack).padding([8,14])
            .width(Length::Fill),t).height(Length::Fill).into();
    }
    let main_split = row![left_controllers_card, right_col]
        .spacing(t.sp(16))
        .width(Length::Fill)
        .height(Length::Fill);

    container(
        column![top_summary, main_split]
            .spacing(t.sp(if compact { 10 } else { 14 }))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .padding(if compact { [12, 14] } else { [18, 26] })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn zone_setup_editor<'a>(
    app: &'a AirglowApp,
    z: &'a ZoneConfig,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let (cx, cy) = z.layout.center();
    let cur_leds = z.layout.total_leds().max(1);
    let setup = crate::channel_ui::for_layout(&app.snapshot.led_setup, &z.id);
    let fixed = airglow_core::devices::is_aura_onboard_zone(&z.id);
    let managed = fixed || app.snapshot.config.accessories.contains_key(&z.id);

    let to_fans = {
        let mut c = z.clone();
        c.layout = ZoneLayout::Fans {
            fans: 1,
            leds_per_fan: cur_leds.clamp(1, 48),
            x: cx,
            y: cy,
            angle: 0.0,
            size: 0.21,
            reverse: false,
        };
        c
    };
    let to_strip = {
        let mut c = z.clone();
        c.layout = ZoneLayout::Strip {
            leds: cur_leds.clamp(1, 120),
            x: cx,
            y: cy,
            angle: 0.0,
            length: 0.65,
            reverse: false,
        };
        c
    };
    let to_matrix = {
        let mut c = z.clone();
        c.layout = ZoneLayout::Matrix {
            leds: cur_leds.clamp(1, 144),
            rows: 4,
            cols: (cur_leds / 4).clamp(1, 24),
            x: cx,
            y: cy,
            angle: 0.0,
            length: 0.55,
            reverse: false,
            map: Vec::new(),
        };
        c
    };

    let shape_row = row![
        text("Geometry:").size(12).font(font),
        container(
            row![
                button(text("Fans").size(11).font(font))
                    .padding([4, 10])
                    .class(theme::segmented_pill_cls(matches!(z.layout, ZoneLayout::Fans { .. })
                    ))
                    .on_press_maybe((!matches!(z.layout, ZoneLayout::Fans {..})).then_some(Message::UpdateZone(to_fans))),
                button(text("Strip").size(11).font(font))
                    .padding([4, 10])
                    .class(theme::segmented_pill_cls(matches!(z.layout, ZoneLayout::Strip { .. })
                    ))
                    .on_press_maybe((!matches!(z.layout, ZoneLayout::Strip {..})).then_some(Message::UpdateZone(to_strip))),
                button(text("Matrix").size(11).font(font))
                    .padding([4, 10])
                    .class(theme::segmented_pill_cls(matches!(z.layout, ZoneLayout::Matrix { .. })
                    ))
                    .on_press_maybe((!matches!(z.layout, ZoneLayout::Matrix {..})).then_some(Message::UpdateZone(to_matrix))),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::segmented_track_style(t)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut shape_row = if fixed {
        row![text("Onboard LEDs · Fixed layout").size(12).font(font)]
            .spacing(8).align_y(Alignment::Center)
    } else if managed {
        row![text(format!("Saved layout · {cur_leds} positions")).size(12).font(font)]
            .spacing(8).align_y(Alignment::Center)
    } else { shape_row };
    if let Some(ch) = setup {
        let action = if fixed { "Check LEDs" } else { "Edit LEDs" };
        shape_row = shape_row.push(button(text(action).size(11.5).font(font))
            .padding([5,10]).class(quiet_btn_cls(false))
            .on_press(Message::ChannelSetup(crate::channel_ui::Action::OpenAt(ch.target.clone()))));
    } else if fixed {
        shape_row = shape_row.push(text("Reconnect to check lights.").size(11.5).font(font));
    } else if managed {
        shape_row = shape_row.push(text("Reconnect to edit LED counts.").size(11.5).font(font));
    }

    let controls: Element<'_, Message> = match &z.layout {
        ZoneLayout::Fans {
            fans,
            leds_per_fan,
            angle,
            size,
            reverse,
            ..
        } => {
            let z1 = z.clone();
            let z2 = z.clone();
            let z3 = z.clone();
            let z4 = z.clone();
            let mut z_rev = z.clone();
            if let ZoneLayout::Fans { reverse: r, .. } = &mut z_rev.layout {
                *r = !*reverse;
            }
            let angle_deg = normalize_angle_deg(*angle);
            let counts: Element<'_, Message> = if managed {
                Space::new().height(0).into()
            } else {
                row![
                    labeled_slider(
                        t,
                        font,
                        "Fan count",
                        format!("{fans}"),
                        1,
                        6,
                        *fans as u16,
                        move |v| {
                            let mut c = z1.clone();
                            if let ZoneLayout::Fans { fans, .. } = &mut c.layout {
                                *fans = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "LEDs per fan",
                        format!("{leds_per_fan}"),
                        1,
                        48,
                        *leds_per_fan as u16,
                        move |v| {
                            let mut c = z2.clone();
                            if let ZoneLayout::Fans { leds_per_fan, .. } = &mut c.layout {
                                *leds_per_fan = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                ]
                .spacing(14).into()
            };
            column![
                counts,
                row![
                    labeled_slider(
                        t,
                        font,
                        "Angle",
                        format!("{angle_deg}°"),
                        0,
                        359,
                        angle_deg,
                        move |v| {
                            let mut c = z3.clone();
                            if let ZoneLayout::Fans { angle, .. } = &mut c.layout {
                                *angle = v as f32;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "Fan size",
                        format!("{:.0}%", size * 100.0),
                        10,
                        45,
                        (size * 100.0).round() as u16,
                        move |v| {
                            let mut c = z4.clone();
                            if let ZoneLayout::Fans { size, .. } = &mut c.layout {
                                *size = v as f32 / 100.0;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                ]
                .spacing(14),
                checkbox(*reverse)
                    .label("Reverse LED order")
                    .style(theme::checkbox_style(t))
                    .on_toggle(move |_| Message::UpdateZone(z_rev.clone())),
            ]
            .spacing(10)
            .into()
        }
        ZoneLayout::Strip {
            leds,
            angle,
            length,
            reverse,
            ..
        } => {
            let z1 = z.clone();
            let z2 = z.clone();
            let z3 = z.clone();
            let mut z_rev = z.clone();
            if let ZoneLayout::Strip { reverse: r, .. } = &mut z_rev.layout {
                *r = !*reverse;
            }
            let angle_deg = normalize_angle_deg(*angle);
            let length_control: Element<'_, Message> = if managed {
                Space::new().width(0).into()
            } else {
                labeled_slider(
                        t,
                        font,
                        "LED count",
                        format!("{leds}"),
                        1,
                        120,
                        *leds as u16,
                        move |v| {
                            let mut c = z1.clone();
                            if let ZoneLayout::Strip { leds, .. } = &mut c.layout {
                                *leds = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    )
            };
            column![
                row![
                    length_control,
                    labeled_slider(
                        t,
                        font,
                        "Angle",
                        format!("{angle_deg}°"),
                        0,
                        359,
                        angle_deg,
                        move |v| {
                            let mut c = z2.clone();
                            if let ZoneLayout::Strip { angle, .. } = &mut c.layout {
                                *angle = v as f32;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "Length",
                        format!("{:.0}%", length * 100.0),
                        15,
                        140,
                        (length * 100.0).round() as u16,
                        move |v| {
                            let mut c = z3.clone();
                            if let ZoneLayout::Strip { length, .. } = &mut c.layout {
                                *length = v as f32 / 100.0;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                ]
                .spacing(14),
                checkbox(*reverse)
                    .label("Reverse LED order")
                    .style(theme::checkbox_style(t))
                    .on_toggle(move |_| Message::UpdateZone(z_rev.clone())),
            ]
            .spacing(10)
            .into()
        }
        ZoneLayout::Matrix {
            leds,
            rows,
            cols,
            angle,
            length,
            reverse,
            ..
        } => {
            let z1 = z.clone();
            let z2 = z.clone();
            let z3 = z.clone();
            let z4 = z.clone();
            let z5 = z.clone();
            let mut z_rev = z.clone();
            if let ZoneLayout::Matrix { reverse: r, .. } = &mut z_rev.layout {
                *r = !*reverse;
            }
            let angle_deg = normalize_angle_deg(*angle);
            column![
                row![
                    labeled_slider(
                        t,
                        font,
                        "LED count",
                        format!("{leds}"),
                        1,
                        256,
                        *leds as u16,
                        move |v| {
                            let mut c = z1.clone();
                            if let ZoneLayout::Matrix { leds, .. } = &mut c.layout {
                                *leds = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "Rows",
                        format!("{rows}"),
                        1,
                        12,
                        *rows as u16,
                        move |v| {
                            let mut c = z2.clone();
                            if let ZoneLayout::Matrix { rows, .. } = &mut c.layout {
                                *rows = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "Cols",
                        format!("{cols}"),
                        1,
                        24,
                        *cols as u16,
                        move |v| {
                            let mut c = z3.clone();
                            if let ZoneLayout::Matrix { cols, .. } = &mut c.layout {
                                *cols = v as usize;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                ]
                .spacing(14),
                row![
                    labeled_slider(
                        t,
                        font,
                        "Angle",
                        format!("{angle_deg}°"),
                        0,
                        359,
                        angle_deg,
                        move |v| {
                            let mut c = z4.clone();
                            if let ZoneLayout::Matrix { angle, .. } = &mut c.layout {
                                *angle = v as f32;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                    labeled_slider(
                        t,
                        font,
                        "Width",
                        format!("{:.0}%", length * 100.0),
                        15,
                        140,
                        (length * 100.0).round() as u16,
                        move |v| {
                            let mut c = z5.clone();
                            if let ZoneLayout::Matrix { length, .. } = &mut c.layout {
                                *length = v as f32 / 100.0;
                            }
                            Message::UpdateZone(c)
                        }
                    ),
                ]
                .spacing(14),
                checkbox(*reverse)
                    .label("Reverse LED order")
                    .style(theme::checkbox_style(t))
                    .on_toggle(move |_| Message::UpdateZone(z_rev.clone())),
            ]
            .spacing(10)
            .into()
        }
    };

    container(column![shape_row, controls].spacing(10))
        .padding(12)
        .style(theme::panel_style(t))
        .into()
}

// ===========================================================================
// 4. SETTINGS — FULL-WIDTH BALANCED 2-PANE ATELIER
// ===========================================================================

/// Below this logical window width the full-install card stacks its header, actions
/// and row statuses so the copy stays readable at 390 px.
const SETUP_STACK_BELOW_WIDTH: f32 = 740.0;

fn setup_actions_stacked(app: &AirglowApp) -> bool {
    app.window_size.width < SETUP_STACK_BELOW_WIDTH
}

/// The Fans hint lives in a narrower column, so it stacks as soon as the sidebar
/// folds to its rail.
fn fans_setup_actions_stacked(app: &AirglowApp) -> bool {
    crate::shell::is_narrow(app) || setup_actions_stacked(app)
}

fn setup_tone_color(t: DesignTokens, tone: SetupTone) -> u32 {
    match tone {
        SetupTone::Ok => t.p.ok,
        SetupTone::Info => t.p.brass_hi,
        SetupTone::Warm => t.p.warm,
        SetupTone::Neutral => t.p.ink_3,
    }
}

/// Primary full-install button used by the Settings card and Fans entry point.
/// Demotes to secondary styling when `emphasized` is false (e.g. healthy repair state).
fn setup_primary_action<'a>(
    t: DesignTokens,
    label: &'static str,
    disabled: bool,
    full_width: bool,
    emphasized: bool,
) -> Element<'a, Message> {
    let disabled = disabled || crate::launch_flags().preview;
    let label = if crate::launch_flags().preview {
        "Setup disabled in preview"
    } else {
        label
    };
    let icon_color = match (emphasized, disabled) {
        (true, true) => theme::rgba(t.primary_ink, 0.55),
        (true, false) => theme::rgb(t.primary_ink),
        (false, true) => theme::rgba(t.p.ink_3, 0.45),
        (false, false) => theme::rgb(t.p.ink),
    };
    let label_row = row![
        icon_canvas(UiIcon::ArrowDown, icon_color, 13.0),
        text(label)
            .size(12.5)
            .font(theme::ui_semibold(t.design)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let content: Element<'a, Message> = if full_width {
        container(label_row).center_x(Length::Fill).into()
    } else {
        label_row.into()
    };
    let button = button(content)
        .padding(if full_width { [9, 14] } else { [8, 16] })
        .style(move |th, st| {
            if emphasized {
                theme::btn_primary(t)(th, st)
            } else {
                theme::btn_secondary(t, false)(th, st)
            }
        });
    let button = if full_width {
        button.width(Length::Fill)
    } else {
        button
    };
    let button = if disabled {
        button
    } else {
        button.on_press(Message::RunFullSetup)
    };
    button.into()
}

fn setup_check_action<'a>(
    t: DesignTokens,
    busy: bool,
    checking: bool,
    full_width: bool,
) -> Element<'a, Message> {
    let icon_color = if busy || checking {
        theme::rgba(t.p.ink_3, 0.45)
    } else {
        theme::rgb(t.p.ink)
    };
    let label_row = row![
        icon_canvas(UiIcon::Refresh, icon_color, 12.5),
        text(if checking {
            "Checking…"
        } else {
            "Check again"
        })
        .size(12.0)
        .font(theme::ui_semibold(t.design)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let content: Element<'a, Message> = if full_width {
        container(label_row).center_x(Length::Fill).into()
    } else {
        label_row.into()
    };
    let button = button(content)
        .padding(if full_width { [9, 14] } else { [8, 14] })
        .class(theme::btn_secondary_cls(false));
    let button = if full_width {
        button.width(Length::Fill)
    } else {
        button
    };
    let button = if busy || checking {
        button
    } else {
        button.on_press(Message::RefreshSetupState)
    };
    button.into()
}

fn setup_warning_row<'a>(
    t: DesignTokens,
    warning: &'a str,
    font: iced::Font,
) -> Element<'a, Message> {
    row![
        status_dot(t.p.warm, 5.5),
        text(warning)
            .size(if t.glass { 11.5 } else { 11.0 })
            .font(font)
            .color(theme::rgb(t.p.ink_3))
            .width(Length::Fill),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

fn setup_row_view<'a>(
    t: DesignTokens,
    row: SetupRow,
    font: iced::Font,
    stacked: bool,
) -> Element<'a, Message> {
    let p = t.p;
    let status_color = setup_tone_color(t, row.tone);
    let status: Element<'a, Message> = if t.glass {
        row![
            status_dot(status_color, 6.0),
            text(row.status)
                .size(11.5)
                .font(font)
                .color(theme::rgb(status_color)),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    } else {
        container(
            text(row.status)
                .size(11.0)
                .font(theme::mono_font())
                .color(theme::rgb(status_color)),
        )
        .padding([2, 7])
        .class(theme::chip_cls(Some(status_color)))
        .into()
    };
    let body = column![
        text(row.title)
            .size(if t.glass { 13.0 } else { 12.5 })
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(p.ink)),
        text(row.detail)
            .size(12.0)
            .font(font)
            .color(theme::rgb(p.ink_2)),
    ]
    .spacing(2)
    .width(Length::Fill);
    let content: Element<'a, Message> = if stacked {
        column![body, status]
            .spacing(6)
            .align_x(Alignment::Start)
            .into()
    } else {
        row![body, status]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    };
    container(content)
        .padding(if t.glass {
            [10, 2]
        } else if stacked {
            [9, 8]
        } else {
            [9, 11]
        })
        .width(Length::Fill)
        .style(list_row_style(t))
        .into()
}

fn setup_removal_confirmation<'a>(
    t: DesignTokens,
    font: iced::Font,
    stacked: bool,
) -> Element<'a, Message> {
    let cancel = button(text("Cancel").size(12.5).font(theme::ui_semibold(t.design)))
        .padding([8, 14])
        .class(theme::btn_secondary_cls(false))
        .on_press(Message::CancelBackendRemoval);
    let confirm = button(
        text("Confirm removal")
            .size(12.5)
            .font(theme::ui_semibold(t.design)),
    )
    .padding([8, 14])
    .style(theme::btn_danger(t))
    .on_press(Message::UninstallBackend);
    let actions: Element<'a, Message> = if stacked {
        column![cancel, confirm].spacing(8).into()
    } else {
        row![cancel, confirm].spacing(8).into()
    };
    container(
        column![
            text("Remove the managed tools from this PC?")
                .size(13.0).font(theme::ui_semibold(t.design)).color(theme::rgb(t.p.warm)),
            text("This removes Airglow’s copies of LibreHardwareMonitor and OpenRGB and their sign-in tasks. Sensors, motherboard fan control and OpenRGB lighting may stop working. Airglow, profiles and the PawnIO driver stay installed.")
                .size(12.5).font(font).color(theme::rgb(t.p.ink_2)).width(Length::Fill),
            actions,
        ]
        .spacing(8),
    )
    .padding([12, 14])
    .width(Length::Fill)
    .style(theme::banner_style(t, t.p.warm))
    .into()
}

fn windows_openrgb_check(app: &AirglowApp) -> SetupOpenRgb {
    let settings = &app.snapshot.config.settings;
    let sdk = &app.snapshot.openrgb;
    SetupOpenRgb {
        enabled: settings.openrgb_enabled,
        starting: sdk.starting,
        live_count: sdk.connected.then_some(sdk.controller_count),
        service: local_openrgb_service(app.setup.backend.as_ref(), settings),
    }
}

fn view_full_install_card<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let setup = &app.setup;
    let state = setup.backend.as_ref();
    let settings = &app.snapshot.config.settings;
    let lhm_cached = app.snapshot.sensors.is_cached_fallback;
    let lhm_connected = app.snapshot.sensors.lhm_connected && !lhm_cached;
    let openrgb_enabled = settings.openrgb_enabled;
    let openrgb = windows_openrgb_check(app);
    let reboot_note =
        setup.reboot_note_visible_for(lhm_connected, openrgb.ready(), openrgb_enabled);
    let stacked = setup_actions_stacked(app);
    let endpoint_note = state.and_then(|st| {
        custom_endpoint_note(
            st.installed,
            &settings.lhm_url,
            openrgb_enabled,
            &settings.openrgb_host,
            settings.openrgb_port,
        )
    });
    let advice = setup.card_advice(
        SetupConnections {
            lhm_connected,
            lhm_cached,
            openrgb,
            custom_endpoints: endpoint_note.is_some(),
        },
        reboot_note,
    );
    let summary = advice.summary;
    let summary_color = setup_tone_color(t, summary.tone);

    let header: Element<'a, Message> = if stacked {
        column![
            row![
                card_header(t, UiIcon::Settings, p.brass_hi, "Full install"),
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Center),
            row![
                status_dot(summary_color, if t.glass { 6.5 } else { 8.0 }),
                text(summary.headline)
                    .size(if t.glass { 12.5 } else { 11.5 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(summary_color)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .into()
    } else {
        row![
            card_header(t, UiIcon::Settings, p.brass_hi, "Full install"),
            Space::new().width(Length::Fill),
            status_dot(summary_color, if t.glass { 6.5 } else { 8.0 }),
            text(summary.headline)
                .size(if t.glass { 12.5 } else { 11.5 })
                .font(if t.glass { font } else { mono })
                .color(theme::rgb(summary_color)),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center)
        .into()
    };

    let install = (!setup.checking() && !setup.check_failed()).then(|| {
        setup_primary_action(
            t,
            primary_label(state, setup.busy, setup.op),
            !setup.can_install(),
            stacked,
            advice.emphasize_install,
        )
    });
    let check = setup_check_action(t, setup.busy, setup.checking(), stacked);
    let guide_label = text("Setup guide")
        .size(12.5)
        .font(theme::ui_semibold(t.design));
    let guide_content: Element<'a, Message> = if stacked {
        container(guide_label).center_x(Length::Fill).into()
    } else {
        guide_label.into()
    };
    let guide = button(guide_content)
        .padding([8, 12])
        .class(theme::btn_secondary_cls(false))
        .on_press(Message::OpenSetupGuide(crate::SetupGoal::Sensors));
    let details = state
        .map(|_| {
            let (label, icon) = if setup.details_open() {
                ("Hide details", UiIcon::ChevronUp)
            } else {
                ("Show details", UiIcon::ChevronDown)
            };
            button(
                row![
                    text(label).size(12.5).font(theme::ui_semibold(t.design)),
                    icon_canvas(icon, theme::rgb(p.ink_2), 13.0),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 10])
            .class(quiet_btn_cls(false))
            .on_press(Message::ToggleSetupDetails)
        })
        .map(Element::from);
    let buttons: Element<'a, Message> = if stacked {
        column![]
            .extend(install)
            .push(check)
            .push(guide.width(Length::Fill))
            .extend(details)
            .spacing(8)
            .align_x(Alignment::Center)
            .into()
    } else {
        row![]
            .extend(install)
            .push(check)
            .push(guide)
            .push(Space::new().width(Length::Fill))
            .extend(details)
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    };

    let feedback: Option<Element<'a, Message>> = if setup.busy {
        Some(
            container(
                column![
                    row![
                        status_dot(p.brass_hi, 7.5),
                        text(setup.phase_text().to_string())
                            .size(if t.glass { 12.5 } else { 11.5 })
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.brass_hi))
                            .width(Length::Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text("Keep Airglow open. Check the taskbar if the Windows administrator prompt is behind another window.")
                        .size(if t.glass { 11.5 } else { 11.0 })
                        .font(font)
                        .color(theme::rgb(p.ink_3))
                        .width(Length::Fill),
                ]
                .spacing(6),
            )
            .padding([10, 12])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.brass))
            .into(),
        )
    } else if let Some(error) = setup.error_message() {
        let mut body = column![
            row![
                status_dot(p.warm, 7.5),
                text(setup.result_title())
                    .size(if t.glass { 12.5 } else { 11.5 })
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.warm)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(error)
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(font)
                .color(theme::rgb(p.ink_2))
                .width(Length::Fill),
        ]
        .spacing(4);
        if let Some(hint) = setup.recovery_hint() {
            body = body.push(
                text(hint)
                    .size(12.0)
                    .font(font)
                    .color(theme::rgb(p.ink))
                    .width(Length::Fill),
            );
        }
        for warning in setup.displayed_warnings() {
            body = body.push(setup_warning_row(t, warning, font));
        }
        if setup.has_helper_error_log() {
            body = body.push(
                text(format!("Setup log: {}", setup.log_path().display()))
                    .size(11.5)
                    .font(mono)
                    .color(theme::rgb(p.ink_3))
                    .width(Length::Fill),
            );
        }
        Some(
            container(body)
                .padding([10, 12])
                .width(Length::Fill)
                .style(theme::banner_style(t, p.warm))
                .into(),
        )
    } else if setup.show_success_banner(reboot_note) {
        let tone = if reboot_note || !setup.displayed_warnings().is_empty() {
            p.warm
        } else {
            p.ok
        };
        let mut body = column![
            row![
                status_dot(tone, 7.5),
                text(setup.result_title())
                    .size(if t.glass { 12.5 } else { 11.5 })
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(tone)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(setup.success_notice_message())
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(font)
                .color(theme::rgb(p.ink_2))
                .width(Length::Fill),
        ]
        .spacing(4);
        if reboot_note {
            body = body.push(
                row![
                    status_dot(p.warm, 6.5),
                    column![
                        text("Restart Windows to finish")
                            .size(if t.glass { 12.0 } else { 11.5 })
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.warm)),
                        text(setup.reboot_detail_text())
                            .size(if t.glass { 11.5 } else { 11.0 })
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        for warning in setup.displayed_warnings() {
            body = body.push(setup_warning_row(t, warning, font));
        }
        Some(
            container(body)
                .padding([10, 12])
                .width(Length::Fill)
                .style(theme::banner_style(t, tone))
                .into(),
        )
    } else {
        None
    };

    let mut body = column![header];
    if !advice.intro.is_empty() {
        body = body.push(
            text(advice.intro)
                .size(13.0)
                .font(font)
                .color(theme::rgb(p.ink_2))
                .width(Length::Fill),
        );
    }
    body = body.push(buttons);
    if let Some(panel) = feedback {
        body = body.push(panel);
    }
    if let Some(note) = endpoint_note {
        body = body.push(
            container(
                row![
                    status_dot(p.warm, 6.0),
                    text(note)
                        .size(if t.glass { 11.5 } else { 11.0 })
                        .font(font)
                        .color(theme::rgb(p.ink_2))
                        .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([8, 11])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.warm)),
        );
    }
    if setup.details_open()
        && let Some(state) = state
    {
        let mut sensors = sensors_row(
            state,
            lhm_connected,
            reboot_note && setup.pawnio_reboot_pending(),
        );
        let mut rgb = openrgb_row(state, openrgb);
        if !is_default_lhm_url(&settings.lhm_url) {
            sensors.detail = "Airglow is using the LibreHardwareMonitor address below.".into();
        }
        if lhm_cached {
            sensors.status = "Reconnecting";
            sensors.tone = SetupTone::Warm;
        }
        apply_sensor_health(&mut sensors, app);
        if openrgb_enabled
            && !is_default_openrgb_endpoint(&settings.openrgb_host, settings.openrgb_port)
        {
            rgb.detail = "Airglow is using the OpenRGB host and port below.".into();
        }
        let mut rows = column![].spacing(list_gap(t, 8));
        for (index, row) in [sensors, rgb, tasks_row(state), helper_row(state)]
            .into_iter()
            .enumerate()
        {
            rows = list_push(t, rows, index, setup_row_view(t, row, font, stacked));
        }
        body = body.push(rows);
        body = body.push(
            text(format!("Backend folder: {}", state.backend_dir.display()))
                .size(11.5)
                .font(mono)
                .color(theme::rgb(p.ink_3))
                .width(Length::Fill),
        );
        if state.installed && setup.confirming_removal() {
            body = body.push(setup_removal_confirmation(t, font, stacked));
        } else if state.installed && setup.can_run() {
            body = body.push(
                button(
                    text("Remove backend…")
                        .size(12.0)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([8, 12])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::RequestBackendRemoval),
            );
        }
    }

    container(body.spacing(if t.glass { 14 } else { 12 }))
        .padding(if stacked { 14 } else { gpad(t, 18, 20) })
        .width(Length::Fill)
        .style(theme::hero_panel_style(t))
        .into()
}

/// The isolated preview keeps its own profile. Show working alternatives in
/// sections where the normal controls would change the installed app or PC.
fn preview_settings<'a>(
    app: &'a AirglowApp,
    section: SettingsSection,
    t: DesignTokens,
    font: iced::Font,
) -> Option<Element<'a, Message>> {
    let (icon, title, detail, action, msg) = match section {
        SettingsSection::SensorsDevices => (
            UiIcon::Devices,
            "Explore the sample rig",
            "USB, OpenRGB and external sensors are off in Preview. Open Airglow without --preview to detect devices.",
            "View sample rig",
            Message::SelectTab(crate::Tab::Devices),
        ),
        SettingsSection::BackupDiagnostics => (
            UiIcon::Check,
            "Back up your preview",
            "Save your layouts, profiles, zones, rules and fan curves in the preview folder.",
            "Export preview backup",
            Message::ExportRigBundle,
        ),
        SettingsSection::Updates => (
            UiIcon::Sparkle,
            concat!("Airglow ", env!("CARGO_PKG_VERSION"), " preview"),
            "Open Airglow without --preview to check for updates.",
            "Explore Airglow",
            Message::OpenSetupGuide(crate::SetupGoal::Lighting),
        ),
        _ => return None,
    };
    if t.chapters() {
        let c=&app.snapshot.config;
        let (plate,detail_line)=match section {
            SettingsSection::Updates => (crate::Tab::Overview, None),
            SettingsSection::BackupDiagnostics => (crate::Tab::Lighting,
                Some(format!("{} profiles   /   {} workspaces   /   {} rules",
                    c.presets.len(),c.overview_workspaces.len(),c.automations.len()))),
            _ => (crate::Tab::Devices,
                Some(format!("{} active zones   /   {} LEDs",
                    c.zones.iter().filter(|z|z.enabled).count(),
                    c.zones.iter().filter(|z|z.enabled).map(|z|z.layout.total_leds()).sum::<usize>())))
        };
        let wide=app.window_size.width >= 900.0;
        let display=column![
            text(title).size(if wide {36} else {22}).font(theme::display_semibold(t.design)),
        ]
        .extend(detail_line.map(|counts| text(counts).size(13)
            .font(theme::ui_semibold(t.design)).color(theme::rgb(t.p.ink_2)).into()))
        .push(
            text(detail).size(14).font(font).color(theme::rgb(t.p.ink_2)),
        )
        .push(
            button(text(action).size(13).font(theme::ui_semibold(t.design)))
                .padding([10,16]).style(theme::btn_primary(t)).on_press(msg),
        ).spacing(14);
        let image=crate::chapters::figure(plate,if wide {310.0} else {180.0});
        let spread:Element<'a,Message>=if wide {
            row![container(display).max_width(500).width(Length::FillPortion(3)),
                container(image).width(Length::FillPortion(2))]
                .spacing(28).align_y(Alignment::Center).into()
        } else {
            column![display,image].spacing(16).into()
        };
        return Some(column![
            text(section.label()).size(23).font(theme::display_semibold(t.design)),
            container(spread).width(Length::Fill).padding(if wide {34} else {18})
                .style(theme::panel_style(t))
        ].spacing(18).into());
    }
    Some(
        column![
            settings_heading(t, section.label(), "Preview mode"),
            container(
                column![
                    card_header(t, icon, t.data_primary, title),
                    text(detail)
                        .size(13.0)
                        .font(font)
                        .color(theme::rgb(t.p.ink_2)),
                    button(text(action).size(12.5).font(theme::ui_semibold(t.design)))
                        .padding([8, 14])
                        .style(theme::btn_primary(t))
                        .on_press(msg),
                ]
                .spacing(13)
            )
            .padding(gpad(t, 18, 20))
            .width(Length::Fill)
            .style(theme::hero_panel_style(t)),
        ]
        .spacing(t.sp(16))
        .into(),
    )
}

pub fn view_settings<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    // Keep every section reachable on short windows and the icon rail. At high
    // scaling the buttons can wrap rather than hiding tabs in a scrollable strip.
    let section_strip: Option<Element<'a, Message>> = if crate::shell::settings_strip(app) {
        let mut strip = row![].spacing(2).align_y(Alignment::Center);
        for sec in SettingsSection::ALL {
            let active = app.settings_section == sec;
            let label = if app.window_size.width < 940.0 {
                match sec {
                    SettingsSection::Updates => "Updates",
                    SettingsSection::LightingCooling => "Lighting & cooling",
                    SettingsSection::SensorsDevices => "Sensors & devices",
                    SettingsSection::BackupDiagnostics => "Backup",
                    _ => sec.label(),
                }
            } else {
                sec.label()
            };
            strip = strip.push(
                button(text(label).size(12.5).font(if active {
                    theme::ui_semibold(t.design)
                } else {
                    font
                }))
                .padding([6, 11])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SelectSettingsSection(sec)),
            );
        }
        Some(
            container(strip.wrap())
                .padding(3)
                .style(theme::segmented_track_style(t))
                .into(),
        )
    } else {
        None
    };

    let content = if crate::launch_flags().preview
        && let Some(view) = preview_settings(app, app.settings_section, t, font)
    {
        view
    } else {
        match app.settings_section {
            SettingsSection::Appearance => view_settings_appearance(app, t, font),
            SettingsSection::Updates => view_settings_updates(app, t, font),
            SettingsSection::General => view_settings_general(app, t, font),
            SettingsSection::LightingCooling => view_settings_lighting_cooling(app, t, font),
            SettingsSection::SensorsDevices => view_settings_sensors_devices(app, t, font),
            SettingsSection::BackupDiagnostics => view_settings_backup(app, t, font),
        }
    };

    let right_pane = container(
        theme::styled_scrollable(
            container(content)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .max_width(if t.chapters(){1960.0}else{1480.0})
                .width(Length::Fill),
            t,
        )
        .id(iced::widget::Id::new("settings-content"))
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    let mut page = column![].spacing(t.sp(14)).width(Length::Fill).height(Length::Fill);
    if let Some(strip) = section_strip {
        page = page.push(strip);
    }
    page = page.push(right_pane);
    container(page)
        .padding([18, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_settings_appearance<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let settings = &app.snapshot.config.settings;
    let appr = &app.snapshot.config.appearance;

    let active_accent_name = match appr.accent_override {
        Some(rgb) => ACCENT_SWATCHES
            .iter()
            .find(|(_, c)| *c == rgb)
            .map(|(n, _)| *n)
            .unwrap_or("Custom"),
        None if crate::follows_live_accent(settings.design) => "Matches your lights",
        None => "Theme default",
    };

    let design_tag: Element<'a, Message> = if t.glass {
        text(format!(
            "{} · {}",
            settings.design.label(),
            active_accent_name
        ))
        .size(13)
        .font(font)
        .color(theme::rgb(p.ink_3))
        .into()
    } else {
        let label = text(format!("{} · {}", settings.design.label(), active_accent_name))
            .size(11)
            .font(theme::ui_semibold(t.design));
        container(if t.chapters() && p.is_light { label.color(theme::rgb(0x86270d)) } else { label })
        .padding([4, 10])
        .class(theme::chip_cls(Some(p.brass_hi)))
        .into()
    };
    let mut banner_row = row![
        column![
            row![
                text("Appearance")
                    .size(if t.glass { 26 } else { 24 })
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(if t.is_firefly() { 0xfff4e4 } else { p.ink })),
                Space::new().width(if t.glass { 12 } else { 8 }),
                design_tag,
            ]
            .align_y(Alignment::Center),
            text("Pick a design, an accent colour and how the rig is drawn. Saved looks keep combinations you like.")
                .size(if t.glass { 13.0 } else { 12.5 })
                .font(font)
                .color(theme::rgb(if t.is_firefly() {
                    0xe2d4df
                } else if t.glass {
                    p.ink_3
                } else {
                    p.ink_2
                })),
        ]
        .spacing(4)
        .width(Length::Fill),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if t.is_firefly()
        && let Some(moth) = &app.moth_art
    {
        banner_row = banner_row.push(
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(74.0))
                .height(Length::Fixed(68.0)),
        );
    }

    let hero_banner: Element<'a, Message> = if t.chapters() {
        let mode = row![
            text("Dark mode").size(13).font(theme::ui_semibold(t.design)),
            pill_toggle(t, appr.chapters_dark, Message::ToggleChaptersDark),
        ].spacing(10).align_y(Alignment::Center);
        let banner: Element<'a, Message> = if app.window_size.width < 720.0 {
            column![banner_row, mode].spacing(8).into()
        } else {
            banner_row.push(mode).into()
        };
        container(banner).padding([2, 4]).width(Length::Fill).into()
    } else if !t.is_firefly() {
        container(banner_row).padding([2, 4]).width(Length::Fill).into()
    } else {
        let dusk_bg: Element<'a, Message> = if let Some(dusk) = &app.dusk_art {
            row![
                Space::new().width(Length::Fill),
                container(
                    image(dusk)
                        .content_fit(ContentFit::Contain)
                        .width(Length::Fixed(310.0))
                        .height(Length::Fixed(96.0)),
                )
                .padding(iced::Padding {
                    top: 2.0,
                    right: 4.0,
                    bottom: 2.0,
                    left: 0.0,
                }),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .into()
        } else {
            Space::new()
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        let scrim = container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::hero_scrim_style(t));
        let particles = iced::widget::canvas(FireflyParticlesCanvas {
            palette: p,
            accent_override: t.accent_override,
            anim_t: app.anim_t,
            enabled: appr.firefly_particles,
            show_lantern_aura: true,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        theme::shadow_wrap(
        container(
            stack![
                dusk_bg,
                scrim,
                particles,
                container(banner_row)
                    .padding([12, 20])
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fixed(96.0)),
        )
        .width(Length::Fill)
        .clip(true)
        .style(theme::hero_panel_style(t)),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, true),
    )
    .width(Length::Fill)
    .into()
    };

    let available = app.window_size.width - if crate::shell::rail_mode(app) {
        crate::shell::RAIL_W
    } else { crate::shell::SIDEBAR_W };
    let stacked = t.chapters() && available < 944.0;
    let slim = t.chapters() && available < 510.0;
    let columns = if slim { 2 } else if t.chapters() { 3 } else { 4 };
    let default_label = if crate::follows_live_accent(settings.design) {
        "Match my lights"
    } else { "Default" };
    let options = std::iter::once((default_label, None))
        .chain(ACCENT_SWATCHES.iter().map(|&(name, rgb)| (name, Some(rgb))))
        .collect::<Vec<_>>();
    let mut accent_rows = column![].spacing(7);
    for chunk in options.chunks(columns) {
        let mut line = row![].spacing(7);
        for &(name, value) in chunk {
            let selected = appr.accent_override == value;
            let dot = match value {
                Some(c) => color_dot(c, 10.0),
                None => status_dot(settings.design.palette_for(appr.chapters_dark).brass, 9.5),
            };
            line = line.push(button(row![dot, text(name).size(11.5)
                .font(if selected { theme::ui_semibold(t.design) } else { font })]
                .spacing(6).align_y(Alignment::Center))
                .padding([6,10]).width(Length::Fill)
                .class(theme::card_button_cls(selected))
                .on_press(Message::SetAccentOverride(value)));
        }
        for _ in chunk.len()..columns {
            line = line.push(Space::new().width(Length::Fill));
        }
        accent_rows = accent_rows.push(line);
    }

    let custom_hex_preview = airglow_core::config::parse_hex_rgb(&app.accent_hex_draft)
        .or(appr.accent_override)
        .unwrap_or_else(|| theme::hex_to_rgb_arr(settings.design.palette_for(appr.chapters_dark).brass));

    let accent_card = container(
        column![
            row![
                icon_canvas(UiIcon::Sparkle, theme::rgb(head_icon(t, t.pink_rose)), 14.5),
                text("Accent colour")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
            ]
            .spacing(if t.glass { 8 } else { 6 })
            .align_y(Alignment::Center),
            accent_rows,
            row![
                text(if slim { "Hex" } else if t.glass { "Custom colour" } else { "Custom #HEX:" })
                    .size(12)
                    .font(font)
                    .color(theme::rgb(if t.glass { p.ink_3 } else { p.ink_2 })),
                color_dot(custom_hex_preview, 12.0),
                watch_text_input(
                    text_input("#F48FB1", &app.accent_hex_draft)
                        .font(mono)
                        .size(input_px(t))
                        .style(theme::text_input_style(t))
                        .on_input(Message::AccentHexDraftChanged)
                        .on_submit(Message::ApplyAccentHex)
                        .width(Length::Fill),
                ),
                button(
                    text("Apply")
                        .size(11.5)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([6, 13])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::ApplyAccentHex),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(if t.glass { 12 } else { 10 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.pink_rose), false));

    let mut looks_rows: Vec<Element<'a, Message>> =
        Vec::with_capacity(app.snapshot.config.saved_looks.len().div_ceil(2));
    for chunk in app.snapshot.config.saved_looks.chunks(if slim { 1 } else { 2 }) {
        let mut r_items: Vec<Element<'a, Message>> = Vec::with_capacity(2);
        for look in chunk {
            let is_active = settings.design == look.design
                && appr.accent_override == look.accent_override
                && appr.rig_style == look.rig_style
                && (!t.chapters() || appr.chapters_dark == look.chapters_dark);
            let dot_rgb = look
                .accent_override
                .unwrap_or_else(|| theme::hex_to_rgb_arr(look.design.palette_for(look.chapters_dark).brass));
            let is_builtin = matches!(
                look.id.as_str(),
                "firefly-pink" | "firefly-classic" | "midnight-blueprint" | "kiln-ember"
            );

            let mut top_row = row![
                color_dot(dot_rgb, 10.0),
                text(truncate_str(&look.name, 22))
                    .size(12)
                    .font(theme::ui_semibold(t.design))
                    .width(Length::Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            if is_active {
                top_row = top_row.push(status_dot(p.brass_hi, 6.0));
            }

            let card_btn = button(
                column![
                    top_row,
                    text(format!(
                        "{} · {} rig",
                        look.design.label(),
                        look.rig_style.label()
                    ))
                    .size(10.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                ]
                .spacing(3),
            )
            .padding([7, 10])
            .width(Length::Fill)
            .class(theme::card_button_cls(is_active))
            .on_press(Message::ApplyLook(look.id.clone()));

            if is_builtin {
                r_items.push(card_btn.into());
            } else {
                r_items.push(
                    row![
                        card_btn,
                        button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_2), 11.0))
                            .padding([7, 7])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::DeleteLook(look.id.clone())),
                    ]
                    .spacing(4)
                    .width(Length::Fill)
                    .into(),
                );
            }
        }
        if !slim && chunk.len() == 1 {
            r_items.push(Space::new().width(Length::Fill).into());
        }
        looks_rows.push(Row::with_children(r_items).spacing(7).into());
    }
    let looks_grid = Column::with_children(looks_rows).spacing(7);

    let look_title = row![
        icon_canvas(UiIcon::Customize, theme::rgb(head_icon(t, p.brass_hi)), 14.5),
        text("Saved looks")
            .size(title_px(t))
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
        Space::new().width(Length::Fill),
        watch_text_input(
            text_input("Name this look…", &app.look_name_draft)
                .size(if t.glass { 12.5 } else { 12.0 })
                .padding(if t.glass { [6, 10] } else { [5, 5] })
                .style(theme::text_input_style(t))
                .on_input(Message::LookNameDraftChanged)
                .on_submit(Message::SaveLook)
                .width(Length::Fixed(156.0)),
        ),
        button(
            text(if t.glass { "Save" } else { "+ Save" })
                .size(11.5)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([6, 12])
        .style(theme::btn_primary(t))
        .on_press(Message::SaveLook),
    ]
    .spacing(if t.glass { 8 } else { 7 })
    .align_y(Alignment::Center);
    let look_title: Element<'a, Message> = if slim {
        look_title.wrap().vertical_spacing(6).into()
    } else {
        look_title.into()
    };
    let looks_card = container(
        column![
            look_title,
            looks_grid,
        ]
        .spacing(if t.glass { 12 } else { 10 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let top_bento_row: Element<'a, Message> = if stacked {
        column![accent_card,looks_card].spacing(t.sp(12)).into()
    } else {
        row![accent_card, looks_card].spacing(t.sp(if t.glass { 16 } else { 14 })).into()
    };

    // Rig Visuals, GPU Power Mode, Viewport & UI Scale (`Auto (HiDPI) | 100% | 115% | 125% | 140%`)
    let mut scale_btns: Vec<Element<'a, Message>> = Vec::with_capacity(UI_SCALE_PRESETS.len());
    for &(pct, raw_lbl) in UI_SCALE_PRESETS {
        let lbl = if pct == 0 { "Auto (HiDPI)" } else { raw_lbl };
        let active = appr.ui_scale_pct == pct;
        scale_btns.push(
            button(
                text(lbl).size(11.5).font(if active {
                    theme::ui_semibold(t.design)
                } else {
                    font
                }),
            )
            .padding([5, 11])
            .class(theme::segmented_pill_cls(active))
            .on_press(Message::SetUiScalePct(pct))
            .into(),
        );
    }
    let scale_seg = Row::with_children(scale_btns).spacing(3);

    let mut fps_btns: Vec<Element<'a, Message>> = Vec::with_capacity(3);
    for (fps, label) in [
        (15u8, "Eco (15 FPS)"),
        (30, "Balanced (30 FPS)"),
        (60, "Smooth (60 FPS)"),
    ] {
        let active = appr.ui_fps_cap == fps;
        fps_btns.push(
            button(text(label).size(11.5).font(font))
                .padding([5, 11])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SetUiFpsCap(fps))
                .into(),
        );
    }
    let fps_seg = Row::with_children(fps_btns).spacing(3);

    let mut rig_btns: Vec<Element<'a, Message>> = Vec::with_capacity(RigStyle::ALL.len());
    for style in RigStyle::ALL {
        let active = appr.rig_style == style;
        rig_btns.push(
            button(text(style.label()).size(11.5).font(font))
                .padding([5, 11])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SetRigStyle(style))
                .into(),
        );
    }
    let rig_seg = Row::with_children(rig_btns).spacing(3);

    let mut motion_btns: Vec<Element<'a, Message>> =
        Vec::with_capacity(airglow_core::config::MotionPref::ALL.len());
    for pref in airglow_core::config::MotionPref::ALL {
        let active = appr.motion == pref;
        motion_btns.push(
            button(text(pref.label()).size(11.5).font(font))
                .padding([5, 11])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SetMotion(pref))
                .into(),
        );
    }
    let motion_seg = Row::with_children(motion_btns).spacing(3);

    let perf_body: Element<'a, Message> = if t.chapters() {
        let bold = theme::ui_semibold(t.design);
        let group = |name: &'static str, choices: Row<'a, Message>| -> Element<'a, Message> {
            let label = text(name).font(bold).size(12.5).color(theme::rgb(p.ink_2));
            let options = container(choices.wrap().vertical_spacing(4)).padding(3)
                .style(theme::segmented_track_style(t));
            if available < 590.0 {
                column![label,options].spacing(4).into()
            } else {
                row![label.width(110.0),options].spacing(6).align_y(Alignment::Center).into()
            }
        };
        let toggle = |label: &'static str, on: bool, action: Message| {
            row![pill_toggle(t,on,action),text(label).size(12.5)].spacing(6).align_y(Alignment::Center)
        };
        let controls = column![
            row![text("Rig and display").font(bold).size(16),
                text("Zoom   Ctrl +   Ctrl −   Ctrl 0").font(font).size(12).color(theme::rgb(p.ink_3))]
                .spacing(22).align_y(Alignment::Center).wrap().vertical_spacing(4),
            group("Interface scale",scale_seg),
            group("Motion",motion_seg),
            group("Frame rate",fps_seg),
            group("Rig style",rig_seg),
        ].spacing(12).width(Length::FillPortion(3));
        let mut rig_row = row![controls].spacing(18).align_y(Alignment::Center);
        if app.appearance_preview_visible() {
            rig_row = rig_row.push(crate::chapters::setup_preview(app));
        }
        column![
            rig_row,
            crate::views::rule_line(theme::rgb(t.line_soft),true),
            row![
                toggle("Airflow ribbons",appr.airflow_lines,Message::ToggleAirflowLines),
                toggle("Spinning fans",appr.spinning_fans,Message::ToggleSpinningFans),
                toggle("LED bloom",appr.ambient_bloom,Message::ToggleAmbientBloom),
                toggle("Atmospheric motes",appr.firefly_particles,Message::ToggleFireflyParticles),
                toggle("Animate lighting on Overview",appr.overview_stage_animated,
                    Message::ToggleOverviewStageAnimation),
                toggle("Compact density",appr.compact_density,Message::ToggleCompactDensity),
                toggle("Fill ultrawide displays",app.snapshot.config.fullscreen_fill_width,
                    Message::SetFullscreenFillWidth(!app.snapshot.config.fullscreen_fill_width)),
            ].spacing(18).align_y(Alignment::Center).wrap().vertical_spacing(10)
        ].spacing(12).into()
    } else if t.glass {
        // Glass: a settings list. Label and hint on the left, the control on the right.
        let setting = |title: &'static str, hint: &'static str, control: Element<'a, Message>| {
            row![
                column![
                    text(title).size(13).font(font).color(theme::rgb(p.ink)),
                    text(hint).size(11.5).font(font).color(theme::rgb(p.ink_3)),
                ]
                .spacing(2)
                .width(Length::Fill),
                control,
            ]
            .spacing(16)
            .padding([12, 2])
            .width(Length::Fill)
            .align_y(Alignment::Center)
        };
        let switch = |on: bool, msg: Message, label: &'static str| {
            row![
                text(label)
                    .size(13)
                    .font(font)
                    .color(theme::rgb(p.ink))
                    .width(Length::Fill),
                pill_toggle(t, on, msg),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .width(Length::Fill)
        };
        let pair = |a: Element<'a, Message>, b: Element<'a, Message>| {
            row![a, b]
                .spacing(40)
                .padding([11, 2])
                .width(Length::Fill)
                .align_y(Alignment::Center)
        };
        column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(p.ink_2), 15.0),
                text("Rig visuals and performance")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                text("Zoom with Ctrl +, Ctrl − and Ctrl 0")
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            column![
                setting(
                    "Interface scale",
                    "Auto scales 2560×1440 to 1.25× and 4K to 1.50×.",
                    container(scale_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t))
                        .into(),
                ),
                hairline(),
                setting(
                    "Motion",
                    if cfg!(target_os = "linux") {
                        "Set how much the interface, charts and background move."
                    } else { "Page transitions, chart animations and the living backdrop. Match Windows follows its Animation effects switch." },
                    container(motion_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t))
                        .into(),
                ),
                hairline(),
                setting(
                    "Frame rate",
                    "How often the interface redraws its animations.",
                    container(fps_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t))
                        .into(),
                ),
                hairline(),
                setting(
                    "Rig style",
                    "How the rig is drawn on Overview.",
                    container(rig_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t))
                        .into(),
                ),
                hairline(),
                pair(
                    switch(appr.airflow_lines, Message::ToggleAirflowLines, "Airflow ribbons").into(),
                    switch(appr.spinning_fans, Message::ToggleSpinningFans, "Spinning fans").into(),
                ),
                hairline(),
                pair(
                    switch(appr.ambient_bloom, Message::ToggleAmbientBloom, "LED bloom").into(),
                    switch(
                        appr.firefly_particles,
                        Message::ToggleFireflyParticles,
                        "Atmospheric motes",
                    )
                    .into(),
                ),
                hairline(),
                pair(
                    switch(
                        appr.overview_stage_animated,
                        Message::ToggleOverviewStageAnimation,
                        "Lighting canvas animation",
                    )
                    .into(),
                    switch(appr.compact_density, Message::ToggleCompactDensity, "Compact density")
                        .into(),
                ),
                hairline(),
                pair(
                    switch(
                        app.snapshot.config.fullscreen_fill_width,
                        Message::SetFullscreenFillWidth(!app.snapshot.config.fullscreen_fill_width),
                        "Ultrawide edge-to-edge",
                    )
                    .into(),
                    Space::new().width(Length::Fill).into(),
                ),
            ],
        ]
        .spacing(8)
        .into()
    } else {
    column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(t.data_primary), 15.0),
                text("Rig visuals and performance")
                    .size(13.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                Space::new().width(Length::Fill),
                container(
                    text("Shortcuts: Ctrl + / Ctrl - / Ctrl 0")
                        .size(10.5)
                        .font(mono)
                        .color(theme::rgb(t.data_primary)),
                )
                .padding([3, 9])
                .class(theme::chip_cls(Some(t.data_primary))),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            row![
                column![
                    text("Interface scale (HiDPI and widescreen)")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design)),
                    text("Auto scales 2560×1440 to 1.25× and 4K to 1.50× cleanly.")
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill),
                container(scale_seg)
                    .padding(3)
                    .style(theme::segmented_track_style(t)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text("Motion:").size(12).font(font),
                container(motion_seg.wrap().vertical_spacing(3))
                    .padding(3)
                    .style(theme::segmented_track_style(t)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(6),
            row![
                row![
                    text("UI frame rate:").size(12).font(font),
                    container(fps_seg.wrap().vertical_spacing(3))
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text("Rig style:").size(12).font(font),
                    container(rig_seg.wrap().vertical_spacing(3))
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(14)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(8),
            row![
                row![
                    pill_toggle(t, appr.airflow_lines, Message::ToggleAirflowLines),
                    text("Airflow ribbons").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    pill_toggle(t, appr.spinning_fans, Message::ToggleSpinningFans),
                    text("Spinning fans").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    pill_toggle(t, appr.ambient_bloom, Message::ToggleAmbientBloom),
                    text("LED bloom").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    pill_toggle(t, appr.firefly_particles, Message::ToggleFireflyParticles),
                    text("Atmospheric motes").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(8),
            row![
                row![
                    pill_toggle(
                        t,
                        appr.overview_stage_animated,
                        Message::ToggleOverviewStageAnimation
                    ),
                    column![
                        text("Lighting canvas animation").size(12).font(font),
                        text("Pauses Overview lighting animation while keeping the rig board and temps visible")
                            .size(10.5)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(1),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    pill_toggle(t, appr.compact_density, Message::ToggleCompactDensity),
                    text("Compact density").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    pill_toggle(
                        t,
                        app.snapshot.config.fullscreen_fill_width,
                        Message::SetFullscreenFillWidth(!app.snapshot.config.fullscreen_fill_width),
                    ),
                    text("Ultrawide edge-to-edge").size(12).font(font),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .into()
    };
    let perf_card = container(perf_body)
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    // Keep every preview and its selection button usable on narrow windows.
    let preview_cols = if slim { 1 } else if stacked { 2 } else { 3 };
    let mut grid_rows: Vec<Element<'a, Message>> =
        Vec::with_capacity(DesignId::ALL.len().div_ceil(3));
    for chunk in DesignId::ALL.chunks(preview_cols) {
        let mut r_items: Vec<Element<'a, Message>> = Vec::with_capacity(3);
        for &d in chunk {
            let selected = settings.design == d;
            // Previews show each design's own palette; only a manual accent carries over
            // (Nightlight's live accent belongs to Nightlight alone).
            let preview = iced::widget::canvas(DesignPreviewCanvas {
                design: d,
                chapters_dark: d == DesignId::Chapters && appr.chapters_dark,
                accent_override: appr.accent_override,
                selected,
                anim_t: app.anim_t,
            })
            .width(Length::Fill)
            .height(Length::Fixed(94.0));

            let title_el: Element<'a, Message> = if selected {
                let mut title_row = row![
                    text(d.label())
                        .size(14)
                        .font(theme::display_semibold(t.design))
                        .color(theme::rgb(if !t.glass { p.brass_hi } else { p.ink })),
                    Space::new().width(Length::Fill),
                ]
                .align_y(Alignment::Center);
                if t.glass {
                    title_row = title_row.push(
                        row![
                            status_dot(p.brass_hi, 6.0),
                            text("In use").size(12).font(font).color(theme::rgb(p.ink_2)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    );
                } else {
                    title_row = title_row.push(
                        container(
                            text("In use")
                                .size(9.5)
                                .font(theme::ui_semibold(t.design)),
                        )
                        .padding([2, 8])
                        .class(theme::chip_cls(Some(p.brass))),
                    );
                }
                title_row.into()
            } else {
                text(d.label())
                    .size(14)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink))
                    .into()
            };

            r_items.push(
                button(
                    column![
                        container(preview).clip(true),
                        title_el,
                        text(d.tagline())
                            .size(if t.glass { 12.0 } else { 11.0 })
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(if t.glass { 6 } else { 7 }),
                )
                .padding(if t.glass { 12 } else { 10 })
                .width(Length::Fill)
                .class(theme::card_button_cls(selected))
                .on_press(Message::SetDesign(d))
                .into(),
            );
        }
        for _ in chunk.len()..preview_cols {
            r_items.push(Space::new().width(Length::Fill).into());
        }
        grid_rows.push(Row::with_children(r_items).spacing(12).into());
    }
    let grid = Column::with_children(grid_rows).spacing(12);

    column![
        hero_banner,
        top_bento_row,
        perf_card,
        container(
            column![
                text("Designs")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                grid,
            ]
            .spacing(if t.glass { 16 } else { 12 }),
        )
        .padding(gpad(t, 16, 20))
        .width(Length::Fill)
        .style(theme::panel_style(t)),
    ]
    .spacing(t.sp(if t.glass { 16 } else { 14 }))
    .into()
}

fn view_settings_updates<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let cfg = &app.snapshot.config;
    let status = &app.snapshot.update_status;
    let s = &app.snapshot.sensors;

    let can_check = status.can_check_or_change_channel();
    let mut ch_seg = row![].spacing(3);
    for ch in UpdateChannel::ALL {
        let active = cfg.update_channel == ch;
        ch_seg = ch_seg.push(
            button(text(ch.label()).size(11.5).font(font))
                .padding([5, 14])
                .class(theme::segmented_pill_cls(active))
                .on_press_maybe(can_check.then_some(Message::SetUpdateChannel(ch))),
        );
    }

    let status_panel: Element<'a, Message> = match status {
        UpdateStatus::Idle => container(
            row![
                status_dot(t.data_primary, 8.0),
                column![
                    text("Ready to check GitHub releases")
                        .size(13.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ink)),
                    text(if cfg!(target_os = "linux") {
                        "Airglow checks for Linux updates in the same package format you installed."
                    } else {
                        "Airglow checks for Windows x64 updates only."
                    })
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::well_style(t))
        .into(),

        UpdateStatus::Checking => container(
            row![
                status_dot(p.brass_hi, 8.0),
                column![
                    text("Checking GitHub releases…")
                        .size(13.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.brass_hi)),
                    text(format!(
                        "Channel: {} · Contacting api.github.com",
                        cfg.update_channel.label()
                    ))
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::banner_style(t, p.brass))
        .into(),

        UpdateStatus::UpToDate {
            current,
            checked_at,
        } => container(
            row![
                status_dot(p.ok, 8.5),
                column![
                    text(format!("Up to date — Airglow v{current}"))
                        .size(14)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ok)),
                    text(format!(
                        "No newer {} release for this system · Checked at {checked_at}",
                        cfg.update_channel.label().to_ascii_lowercase()
                    ))
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::banner_style(t, p.ok))
        .into(),

        UpdateStatus::Available {
            current,
            latest,
            notes,
            html_url,
            exe_url,
            is_prerelease,
            ..
        } => {
            let mut head_row = row![
                status_dot(p.brass_hi, 9.0),
                text(format!("Airglow {latest} available!"))
                    .size(16)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.brass_hi)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if *is_prerelease {
                head_row = head_row.push(
                    container(text("Beta").size(9.5).font(mono).color(theme::rgb(p.warm)))
                        .padding([2, 7])
                        .class(theme::chip_cls(Some(p.warm))),
                );
            }

            let mut actions = row![].spacing(8).align_y(Alignment::Center);
            if cfg!(windows) && exe_url.is_some() {
                actions = actions.push(
                    button(
                        text("Download Windows update")
                            .size(12)
                            .font(theme::ui_semibold(t.design)),
                    )
                    .padding([8, 16])
                    .style(theme::btn_primary(t))
                    .on_press(Message::DownloadAndStageUpdate),
                );
            }
            if cfg!(target_os = "linux") {
                let label = if html_url.ends_with(".deb") { "Download .deb" } else { "Download .rpm" };
                actions = actions.push(
                    button(text(label).size(12).font(theme::ui_semibold(t.design)))
                        .padding([8, 16])
                        .style(theme::btn_primary(t))
                        .on_press(Message::OpenUrl(html_url.clone())),
                );
            }
            actions = actions.push(
                button(text("Release notes").size(12).font(font))
                    .padding([8, 14])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::OpenUrl(platform_release_page(latest))),
            );

            let notes_text = if notes.trim().is_empty() {
                "No release notes published for this tag.".to_string()
            } else {
                notes.clone()
            };

            container(
                column![
                    row![
                        head_row,
                        Space::new().width(Length::Fill),
                        text(format!("v{current} → {latest}"))
                            .size(11.5)
                            .font(mono)
                            .color(theme::rgb(p.ink_2)),
                    ]
                    .align_y(Alignment::Center),
                    container(
                        theme::styled_scrollable(
                            container(
                                text(notes_text)
                                    .size(11.5)
                                    .font(font)
                                    .color(theme::rgb(p.ink_2)),
                            )
                            .padding(iced::Padding {
                                top: 0.0,
                                right: 12.0,
                                bottom: 0.0,
                                left: 0.0,
                            })
                            .width(Length::Fill),
                            t,
                        )
                        .height(Length::Fixed(110.0)),
                    )
                    .padding(10)
                    .width(Length::Fill)
                    .style(theme::well_style(t)),
                    actions,
                ]
                .spacing(10),
            )
            .padding(14)
            .width(Length::Fill)
            .style(theme::banner_style(t, p.brass))
            .into()
        }

        UpdateStatus::Downloading {
            latest,
            progress_pct,
        } => {
            let bar = iced::widget::canvas(BarMeterCanvas {
                fraction: (*progress_pct as f32 / 100.0).clamp(0.0, 1.0),
                accent: p.brass_hi,
                palette: p,
                accent_override: t.accent_override,
                anim_t: app.anim_t,
                show_halo: true,
            })
            .width(Length::Fill)
            .height(Length::Fixed(18.0));

            container(
                column![
                    row![
                        status_dot(p.brass_hi, 8.0),
                        text(format!("Downloading Airglow {latest}…"))
                            .size(13.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink)),
                        Space::new().width(Length::Fill),
                        text(format!("{progress_pct}%"))
                            .size(13)
                            .font(mono)
                            .color(theme::rgb(p.brass_hi)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    bar,
                    text("Verifying SHA-256 checksum automatically after download completes.")
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(8),
            )
            .padding(14)
            .width(Length::Fill)
            .style(theme::banner_style(t, p.brass))
            .into()
        }

        UpdateStatus::ReadyToRestart { latest, .. } => container(
            row![
                status_dot(p.ok, 9.0),
                column![
                    text(format!("Airglow {latest} is ready to install"))
                        .size(14.5)
                        .font(theme::display_semibold(t.design))
                        .color(theme::rgb(p.ok)),
                    text(if app.setup.busy {
                        "You can restart when hardware setup finishes."
                    } else {
                        "Update verified. Restart Airglow to install it."
                    })
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    text("Restart to update")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([8, 16])
                .style(theme::btn_primary(t))
                .on_press_maybe((!app.setup.busy).then_some(Message::ApplyStagedUpdateAndRestart)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::banner_style(t, p.ok))
        .into(),

        UpdateStatus::Restarting => container(
            row![
                status_dot(p.ok, 9.0),
                column![
                    text("Restarting to apply update…")
                        .size(14.5)
                        .font(theme::display_semibold(t.design))
                        .color(theme::rgb(p.ok)),
                    text("Applying the staged update and relaunching Airglow cleanly.")
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::banner_style(t, p.ok))
        .into(),

        UpdateStatus::Error(err) => container(
            row![
                status_dot(p.warm, 8.5),
                column![
                    text("Update check encountered an issue")
                        .size(13.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.warm)),
                    text(err)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(text("Retry").size(11.5).font(theme::ui_semibold(t.design)))
                    .padding([6, 13])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::CheckForUpdates),
                button(text("Dismiss").size(11.5).font(font))
                    .padding([6, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::DismissUpdateError),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::banner_style(t, p.warm))
        .into(),
    };

    let mut updater_hdr = row![].spacing(14).align_y(Alignment::Center);
    if let Some(moth) = &app.moth_art {
        updater_hdr = updater_hdr.push(
            image(moth)
                .content_fit(ContentFit::Contain)
                .width(Length::Fixed(54.0))
                .height(Length::Fixed(50.0)),
        );
    } else {
        updater_hdr = updater_hdr.push(
            container(
                iced::widget::canvas(crate::canvas_widgets::BrandMarkCanvas {
                    palette: p,
                    accent_override: t.accent_override,
                })
                .width(Length::Fixed(34.0))
                .height(Length::Fixed(34.0)),
            )
            .padding(6)
            .style(theme::brand_badge_style(t)),
        );
    }
    let mut updater_hero_col = column![
        updater_hdr
            .push(
                column![
                    row![
                        text(format!("Airglow v{}", current_version()))
                            .size(if t.glass { 26 } else { 22 })
                            .font(theme::display_semibold(t.design))
                            .color(theme::rgb(p.ink)),
                        Space::new().width(if t.glass { 12 } else { 8 }),
                        tag(
                            t,
                            cfg.update_channel.label(),
                            10.0,
                            mono,
                            p.brass_hi,
                            [3, 8],
                            Some(p.brass),
                        ),
                    ]
                    .align_y(Alignment::Center),
                    text("Native Rust and Iced 0.14 GPU UI · Pure-Rust HID and OpenRGB engine · Zero telemetry")
                        .size(if t.glass { 13.0 } else { 12.0 })
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(if t.glass { 4 } else { 3 })
                .width(Length::Fill),
            )
            .push(
                button(
                    row![
                        icon_canvas(UiIcon::Refresh, theme::rgb(t.primary_ink), 13.5),
                        text(match status {
                            UpdateStatus::Checking => "Checking…",
                            UpdateStatus::Downloading { .. } => "Downloading…",
                            UpdateStatus::ReadyToRestart { .. } => "Update ready",
                            UpdateStatus::Restarting => "Restarting…",
                            _ => "Check for updates",
                        })
                        .size(12)
                        .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 16])
                .style(theme::btn_primary(t))
                .on_press_maybe(can_check.then_some(Message::CheckForUpdates)),
            ),
        status_panel,
    ]
    .spacing(if t.glass { 16 } else { 14 });

    if !matches!(app.snapshot.update_status, UpdateStatus::Error(_))
        && let Some(err) = app.snapshot.update_last_error.as_deref()
    {
        updater_hero_col = updater_hero_col.push(
            container(
                row![
                    status_dot(p.warm, 7.5),
                    text(err)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink))
                        .width(Length::Fill),
                    button(text("Dismiss").size(11).font(font))
                        .padding([5, 11])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::DismissUpdateError),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([10, 14])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.warm)),
        );
    }

    let updater_hero_card = container(
        updater_hero_col.push(
            row![
                row![
                    pill_toggle(
                        t,
                        cfg.auto_check_updates,
                        Message::ToggleAutoCheckUpdates(!cfg.auto_check_updates)
                    ),
                    column![
                        text("Check for updates automatically")
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                        text("Runs one quiet background check 10 seconds after launch.")
                            .size(11)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(1),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .width(Length::Fill),
                row![
                    text("Release channel:")
                        .size(12)
                        .font(font)
                        .color(theme::rgb(p.ink_2)),
                    container(ch_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .style(theme::hero_panel_style(t));

    // 2-Column Bento Row: Release Highlights (left) | System & Runtime Info (right)
    let highlight_item = |title: &'static str, desc: &'static str, col: u32| {
        container(
            row![
                // On glass every highlight shares the one live accent.
                container(status_dot(if t.glass { p.brass_hi } else { col }, if t.glass { 6.0 } else { 7.0 }))
                    .padding(iced::Padding {
                        top: if t.glass { 6.0 } else { 0.0 },
                        ..Default::default()
                    }),
                column![
                    text(title)
                        .size(if t.glass { 13.0 } else { 12.5 })
                        .font(row_name_font(t))
                        .color(theme::rgb(p.ink)),
                    text(desc)
                        .size(if t.glass { 12.0 } else { 11.0 })
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(if t.glass { 3 } else { 1 })
                .width(Length::Fill),
            ]
            .spacing(if t.glass { 12 } else { 9 })
            .align_y(Alignment::Start),
        )
        .padding(if t.glass { [11, 2] } else { [8, 11] })
        .width(Length::Fill)
        .style(list_row_style(t))
    };
    let mut highlights = column![].spacing(list_gap(t, 9));
    for (h_idx, (title, desc, col)) in [
        (
            "Set up lighting by channel",
            "In Devices, select a fan or strip, check how the signal travels and test the first and last LEDs.",
            p.brass_hi,
        ),
        (
            "Review a hardware report",
            "Mark what worked or failed. Review the report before copying it. Nothing is sent automatically.",
            t.data_primary,
        ),
        (
            "Kraken X3 readings",
            if cfg!(target_os = "linux") {
                "Check Devices for coolant temperature and pump speed when the kernel exposes them."
            } else {
                "Check Devices for coolant temperature and pump speed when LibreHardwareMonitor exposes them locally."
            },
            t.pink_rose,
        ),
        if cfg!(target_os = "linux") {
            (
                "Linux package updates",
                "Open the downloaded .deb or .rpm in your software installer to update Airglow.",
                p.ok,
            )
        } else {
            (
                "Windows x64 updates",
                "Airglow checks the Windows file type and SHA-256 checksum before an update can restart the app.",
                p.ok,
            )
        },
    ]
    .into_iter()
    .enumerate()
    {
        highlights = list_push(t, highlights, h_idx, highlight_item(title, desc, col));
    }

    let release_highlights_card = container(
        column![
            row![
                icon_canvas(UiIcon::Sparkle, theme::rgb(head_icon(t, t.pink_rose)), 15.0),
                text("What's new")
                    .size(title_px(t))
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
            ]
            .spacing(if t.glass { 8 } else { 7 })
            .align_y(Alignment::Center),
            highlights,
            row![
                button(
                    text("View this release ↗")
                        .size(12)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([7, 14])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::OpenUrl(platform_release_page(current_version()))),
                button(
                    text("Keyboard shortcuts")
                        .size(12)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([7, 14])
                .class(theme::btn_secondary_cls(app.show_shortcuts))
                .on_press(Message::ToggleShortcuts),
            ]
            .spacing(8),
        ]
        .spacing(if t.glass { 12 } else { 9 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.pink_rose), false));

    // Key and value rows. Glass: open rows with hairlines, values in Geist ink. Elsewhere:
    // recessed wells with tinted mono values.
    let kv_row = |k: &'static str, v: String, v_col: u32| -> Element<'a, Message> {
        if t.glass {
            container(
                row![
                    text(k).size(12).font(font).color(theme::rgb(p.ink_3)),
                    Space::new().width(Length::Fill),
                    text(v).size(12).font(font).color(theme::rgb(p.ink)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([10, 2])
            .width(Length::Fill)
            .style(list_row_style(t))
            .into()
        } else {
            container(
                row![
                    text(k).size(11.5).font(font).color(theme::rgb(p.ink_3)),
                    Space::new().width(Length::Fill),
                    text(v).size(11.5).font(mono).color(theme::rgb(v_col)),
                ]
                .align_y(Alignment::Center),
            )
            .padding([7, 11])
            .width(Length::Fill)
            .style(theme::well_style(t))
            .into()
        }
    };
    let kv_list = |rows: Vec<Element<'a, Message>>| {
        let mut col = column![].spacing(list_gap(t, 8));
        for (i, r) in rows.into_iter().enumerate() {
            col = list_push(t, col, i, r);
        }
        col
    };
    let card_head = |icon: UiIcon, hex: u32, title: &'static str| {
        row![
            icon_canvas(icon, theme::rgb(head_icon(t, hex)), 15.0),
            text(title)
                .size(title_px(t))
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center)
    };

    let scale_lbl = if cfg.appearance.ui_scale_pct == 0 {
        "Auto (HiDPI)".to_string()
    } else {
        format!("{}%", cfg.appearance.ui_scale_pct)
    };
    let active_zones = app.snapshot.frames.iter().filter(|f| f.enabled).count();
    let total_leds: usize = app
        .snapshot
        .frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();

    let ram_bar: Element<'a, Message> = if t.glass {
        container(glass_bar(s.ram_load / 100.0, t.data_secondary, Length::Fill))
            .padding(iced::Padding {
                top: 0.0,
                right: 2.0,
                bottom: 8.0,
                left: 2.0,
            })
            .into()
    } else {
        iced::widget::canvas(SegmentedBarCanvas {
            fraction: (s.ram_load / 100.0).clamp(0.04, 1.0),
            accent: t.data_secondary,
            palette: p,
            accent_override: t.accent_override,
            segments: 24,
        })
        .width(Length::Fill)
        .height(Length::Fixed(10.0))
        .into()
    };
    let memory_value = s
        .ram_total_gb
        .map(|tot| format!("{:.1} / {tot:.0} GB ({:.0}%)", s.ram_used_gb.unwrap_or(0.0), s.ram_load))
        .unwrap_or_else(|| format!("{:.0}% used", s.ram_load));
    let memory_rows: Element<'a, Message> = if t.glass {
        // The bar sits under its own row so the hairline list stays intact.
        column![kv_row("System memory", memory_value, t.data_secondary), ram_bar].into()
    } else {
        column![kv_row("System memory", memory_value, t.data_secondary), ram_bar]
            .spacing(8)
            .into()
    };

    let system_info_card = container(
        column![
            card_head(UiIcon::Devices, t.data_primary, "System"),
            kv_list(vec![
                kv_row("Processor", truncate_str(&short_hw_name(&s.cpu_name), 32).into_owned(), p.ink),
                kv_row("Graphics", truncate_str(&short_hw_name(&s.gpu_name), 32).into_owned(), p.ink),
                memory_rows,
                kv_row(
                    "RGB engine stream",
                    format!("{active_zones} zones · {total_leds} LEDs · {:.0} FPS", app.snapshot.fps.max(1.0)),
                    p.brass_hi,
                ),
                kv_row(
                    "Viewport and scale",
                    format!("{:.0}×{:.0} · {scale_lbl}", app.window_size.width, app.window_size.height),
                    t.data_primary,
                ),
                kv_row(
                    "Process footprint",
                    format!("{:.1}% CPU · {:.0} MB working set", s.app_cpu_pct, s.app_mem_mb),
                    p.ok,
                ),
            ]),
            row![
                button(text("Open data folder").size(12).font(font))
                    .padding([7, 14])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::OpenConfigFolder),
                button(text("Export diagnostics").size(12).font(font))
                    .padding([7, 14])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::ExportDiagnostics),
            ]
            .spacing(8),
        ]
        .spacing(if t.glass { 12 } else { 8 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    let security_card = container(
        column![
            card_head(UiIcon::Check, p.ok, if cfg!(target_os = "linux") { "Linux updates" } else { "Update integrity" }),
            kv_list(if cfg!(target_os = "linux") {
                vec![
                    kv_row("Download", "Full Linux installer".to_string(), p.ink),
                    kv_row("Installation", "System package manager".to_string(), p.ink_2),
                    kv_row("Source", "GitHub Releases".to_string(), t.data_primary),
                ]
            } else { vec![
                kv_row("Release verification", "SHA256SUMS.txt enforced".to_string(), p.ok),
                kv_row(
                    "Staging path",
                    "%LOCALAPPDATA%\\Airglow\\Airglow.new.exe".to_string(),
                    p.ink_2,
                ),
                kv_row(
                    "Transport",
                    "Rustls TLS 1.3 · api.github.com".to_string(),
                    t.data_primary,
                ),
            ] }),
        ]
        .spacing(if t.glass { 12 } else { 8 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.ok), false));

    let drivers_links_card = container(
        column![
            card_head(UiIcon::Lighting, t.data_secondary, "Drivers and links"),
            kv_list(vec![
                kv_row(
                    "Direct USB HID",
                    quantity(
                        app.snapshot.hid_devices.iter().filter(|d| d.online).count(),
                        "controller",
                        "controllers"
                    ),
                    p.brass_hi,
                ),
                kv_row(
                    "OpenRGB SDK bridge",
                    if app.snapshot.openrgb.connected {
                        format!(
                            "Connected ({})",
                            quantity(
                                app.snapshot.openrgb.controller_count as usize,
                                "device",
                                "devices"
                            )
                        )
                    } else if !cfg.settings.openrgb_enabled {
                        "Disabled".to_string()
                    } else if app.snapshot.openrgb.starting {
                        "Starting".to_string()
                    } else {
                        format!(
                            "Standby ({}:{})",
                            cfg.settings.openrgb_host, cfg.settings.openrgb_port
                        )
                    },
                    t.data_secondary,
                ),
                kv_row(
                    "Sensor bridge",
                    if app.engine_dead {
                        "Offline · Restart Airglow".to_owned()
                    } else if s.is_cached_fallback {
                        "Last readings · Reconnecting".to_string()
                    } else if s.has_live_sensors() && s.thermal_incomplete() {
                        let provider = if s.has_native_sensors() { "Linux" } else { "LHM" };
                        format!("{provider} · Partial ({} readings)", s.readings.len())
                    } else if s.lhm_connected {
                        format!("LHM active ({} sensors)", s.readings.len())
                    } else if s.has_native_sensors() {
                        format!("Linux ({} readings)", s.readings.len())
                    } else if s.is_simulated() {
                        "Demo readings".to_string()
                    } else {
                        "System readings only".to_string()
                    },
                    t.data_primary,
                ),
            ]),
        ]
        .spacing(if t.glass { 12 } else { 8 }),
    )
    .padding(gpad(t, 16, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_secondary),
        false,
    ));

    let gap = t.sp(if t.glass { 16 } else { 14 });
    column![
        updater_hero_card,
        row![release_highlights_card, system_info_card].spacing(gap),
        row![security_card, drivers_links_card].spacing(gap),
    ]
    .spacing(gap)
    .into()
}

fn view_settings_general<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let settings = &app.snapshot.config.settings;
    let mono = theme::mono_font();

    let temp_seg = container(
        row![
            button(text("Celsius (°C)").size(12).font(font))
                .padding([5, 13])
                .class(theme::segmented_pill_cls(settings.temp_unit == TempUnit::C))
                .on_press(Message::SetTempUnit(TempUnit::C)),
            button(text("Fahrenheit (°F)").size(12).font(font))
                .padding([5, 13])
                .class(theme::segmented_pill_cls(settings.temp_unit == TempUnit::F))
                .on_press(Message::SetTempUnit(TempUnit::F)),
        ]
        .spacing(3),
    )
    .padding(3)
    .style(theme::segmented_track_style(t));

    let mut pulse_seg = row![].spacing(3);
    for sp in PulseSpan::ALL {
        pulse_seg = pulse_seg.push(
            button(text(sp.label()).size(11.5).font(font))
                .padding([5, 12])
                .class(theme::segmented_pill_cls(app.pulse_span == sp))
                .on_press(Message::SetPulseSpan(sp)),
        );
    }

    let estimate = match app.snapshot.sensors.total_power_w {
        Some(watts) => {
            let hourly = watts * settings.energy_price_eur_kwh / 1000.0;
            let monthly = hourly * 6.0 * 30.0;
            format!("Now {watts:.0} W ≈ €{hourly:.3} an hour, €{monthly:.1} a month at 6 h a day")
        }
        None => "Connect a power sensor to see an estimate.".to_string(),
    };

    let units_body: Element<'a, Message> = if t.chapters() && app.window_size.width < 625.0 {
        column![
            text("Temperature").size(14).font(theme::ui_semibold(t.design)),
            temp_seg,
            text("Electricity price per kWh").size(14).font(theme::ui_semibold(t.design)),
            row![text("€").size(14),
                watch_text_input(text_input("0.3797", &app.tariff_draft)
                    .font(mono).size(input_px(t))
                    .style(theme::text_input_style(t))
                    .on_input(Message::SetTariffDraft)
                    .width(Length::Fixed(110.0))),
            ].spacing(8).align_y(Alignment::Center),
            text(estimate).size(12).color(theme::rgb(p.ink_2)),
            text("Overview history").size(14).font(theme::ui_semibold(t.design)),
            container(pulse_seg.wrap()).padding(3).style(theme::segmented_track_style(t)),
        ].spacing(10).into()
    } else if t.glass {
        column![
            card_header(t, UiIcon::Sliders, t.data_primary, "Units, energy price and history"),
            column![
                setting_line(t, font, "Temperature unit", None, temp_seg),
                hairline(),
                setting_line(
                    t,
                    font,
                    "Electricity tariff (€/kWh)",
                    Some(estimate),
                    row![
                        text("€").size(13).font(font).color(theme::rgb(p.ink_3)),
                        watch_text_input(
                            text_input("0.3797", &app.tariff_draft)
                                .font(mono)
                                .size(input_px(t))
                                .padding([6, 10])
                                .style(theme::text_input_style(t))
                                .on_input(Message::SetTariffDraft)
                                .width(Length::Fixed(96.0)),
                        ),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ),
                hairline(),
                setting_line(
                    t,
                    font,
                    "Overview history",
                    Some("Time range for Overview charts and their min–max readings.".to_string()),
                    container(pulse_seg)
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ),
            ],
        ]
        .spacing(8)
        .into()
    } else {
        column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(t.data_primary), 15.0),
                text("Units, energy price and history")
                    .size(13.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            row![
                text("Temperature unit:").size(13).font(font),
                Space::new().width(Length::Fill),
                temp_seg,
            ]
            .align_y(Alignment::Center),
            container(column![
                row![
                    column![
                        text("Electricity tariff (€/kWh)")
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                        text(estimate)
                            .size(11)
                            .font(mono)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    text("€").size(13).font(mono).color(theme::rgb(p.ink_2)),
                    watch_text_input(
                        text_input("0.3797", &app.tariff_draft)
                            .font(mono)
                            .size(input_px(t))
                            .style(theme::text_input_style(t))
                            .on_input(Message::SetTariffDraft)
                            .width(Length::Fixed(96.0)),
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ])
            .padding(11)
            .width(Length::Fill)
            .style(theme::well_style(t)),
            row![
                column![
                    text("Overview history")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design)),
                    text("Time range for Overview charts and their min–max readings.")
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(2)
                .width(Length::Fill),
                container(pulse_seg)
                    .padding(3)
                    .style(theme::segmented_track_style(t)),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(13)
        .into()
    };
    let units_card = container(units_body)
        .padding(gpad(t, 18, 20))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
            false,
        ));

    let mut startup_list = column![].spacing(list_gap(t, 10));
    for (i, (on, title, desc, msg)) in [
        (
            settings.start_with_windows,
            "Start Airglow at sign-in",
            if cfg!(target_os = "linux") {
                "Restore lighting and cooling when you sign in. Airglow opens a window if your desktop has no tray."
            } else { "Start in the system tray and restore your lighting and cooling settings." },
            Message::ToggleStartWithWindows(!settings.start_with_windows),
        ),
        (
            settings.minimize_to_tray_on_close,
            "Keep running when I close the window",
            if cfg!(target_os = "linux") {
                "On desktops with a system tray, closing the window keeps lighting and fan control active. Use Quit Airglow to exit."
            } else { "Keep lighting and fan control active in the system tray. To exit, press Ctrl + K and search for Quit Airglow." },
            Message::ToggleMinimizeToTray(!settings.minimize_to_tray_on_close),
        ),
        (
            settings.global_hotkeys_enabled,
            "Use shortcuts while other apps are active",
            "Ctrl+Alt+Shift+L toggles lights · Ctrl+Alt+Shift+P cycles profiles · Ctrl+Alt+Shift+A opens Airglow.",
            Message::ToggleGlobalHotkeys(!settings.global_hotkeys_enabled),
        ),
        (
            settings.demo_mode,
            if crate::launch_flags().preview { "Show sample temperatures and fan speeds" } else { "Show simulated readings before sensors connect" },
            "Demo mode can show sample temperatures, fan speeds and power. CPU and memory usage still come from this PC.",
            Message::ToggleDemoMode(!settings.demo_mode),
        ),
    ]
    .into_iter()
    .filter(|(_, _, _, msg)| cfg!(windows) || !matches!(msg, Message::ToggleGlobalHotkeys(_)))
    .filter(|(_, _, _, msg)| !crate::launch_flags().preview || !crate::preview_blocks(msg))
    .enumerate()
    {
        startup_list = list_push(t, startup_list, i, switch_row(t, font, on, msg, title, desc));
    }

    let windows_card = container(
        column![
            card_header(
                t,
                UiIcon::Settings,
                p.brass_hi,
                if crate::launch_flags().preview {
                    "Preview data"
                } else {
                    "Startup and tray"
                }
            ),
            startup_list,
        ]
        .spacing(if t.glass { 8 } else { 10 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let workspaces_summary = container(
        row![
            icon_canvas(UiIcon::Overview, theme::rgb(head_icon(t, t.data_secondary)), 16.0),
            column![
                text(format!(
                    "Active workspace: {} ({} tiles)",
                    app.snapshot.config.active_workspace().name,
                    app.snapshot.config.active_workspace().tiles.len()
                ))
                .size(13)
                .font(row_name_font(t)),
                text("Tip: drag any Overview card header to reorder it, or drag its bottom-right corner to resize.")
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(if t.glass { 3 } else { 2 })
            .width(Length::Fill),
            button(text("Open Overview →").size(12).font(theme::ui_semibold(t.design)))
                .padding([7, 14])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::SelectTab(crate::Tab::Overview)),
        ]
        .spacing(if t.glass { 14 } else { 12 })
        .align_y(Alignment::Center),
    )
    .padding(gpad(t, 15, 20))
    .width(Length::Fill)
    .style(theme::panel_style(t));

    let gap = t.sp(if t.glass { 16 } else { 14 });
    let settings_pair: Element<'a,Message> = if t.chapters() && app.window_size.width < 1090.0 {
        column![units_card,windows_card].spacing(gap).into()
    } else {
        row![units_card,windows_card].spacing(gap).into()
    };
    let mut page = column![
        settings_heading(t, "General", if crate::launch_flags().preview {
            "Units, energy price and sample readings."
        } else { "Units, energy price, startup and the tray." }),
        settings_pair,
        workspaces_summary,
    ]
    .spacing(gap);

    let hidden = &app.snapshot.config.hidden_conflict_warnings;
    if !hidden.is_empty() {
        let mut list = column![].spacing(list_gap(t, 8));
        for (i, name) in hidden.iter().enumerate() {
            let line = row![
                text(name.as_str())
                    .size(13)
                    .font(row_name_font(t))
                    .width(Length::Fill),
                button(text("Show again").size(11.5).font(font))
                    .padding([5, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::SetConflictWarningHidden(name.clone(), false)),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            list = list_push(t, list, i, line);
        }
        let hidden_card = container(
            column![
                card_header(t, UiIcon::Settings, p.warm, "Hidden RGB software warnings"),
                text("Airglow won't warn when these apps are running.")
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                list,
            ]
            .spacing(if t.glass { 8 } else { 10 }),
        )
        .padding(gpad(t, 18, 20))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, p.warm), false));
        page = page.push(hidden_card);
    }

    page.into()
}

fn view_settings_lighting_cooling<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let settings = &app.snapshot.config.settings;
    let mono = theme::mono_font();
    let hyst = settings.fan_hysteresis_c;

    let mut sleep_btns = row![].spacing(6).align_y(Alignment::Center);
    for mins in [15u16, 30, 60] {
        sleep_btns = sleep_btns.push(
            button(text(format!("{mins} min")).size(11.5).font(font))
                .padding([5, 11])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::StartSleepTimer(mins)),
        );
    }
    if app.snapshot.sleep_timer_remaining_s.is_some() {
        sleep_btns = sleep_btns.push(
            button(text("Cancel").size(11.5).font(font))
                .padding([5, 11])
                .style(theme::btn_danger(t))
                .on_press(Message::CancelSleepTimer),
        );
    }

    let sleep_hint = match app.snapshot.sleep_timer_remaining_s {
        Some(rem) => format!("Counting down: {:02}m {:02}s remaining", rem / 60, rem % 60),
        None => "Dims gently over the final 2 minutes.".to_string(),
    };
    let sleep_row: Element<'a, Message> = if t.glass {
        setting_line(t, font, "Sleep timer", Some(sleep_hint), sleep_btns)
    } else {
        container(
            row![
                column![
                    text("Sleep timer")
                        .size(12.5)
                        .font(theme::ui_semibold(t.design)),
                    text(sleep_hint)
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill),
                sleep_btns,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([9, 11])
        .style(theme::well_style(t))
        .into()
    };

    let mut lighting_list = column![].spacing(list_gap(t, 10));
    lighting_list = list_push(
        t,
        lighting_list,
        0,
        switch_row(
            t,
            font,
            settings.lights_off_on_sleep,
            Message::ToggleLightsOffSleep(!settings.lights_off_on_sleep),
            "Turn lights off when the PC sleeps",
            "Fades zones off before suspend and restores smoothly on wake.",
        ),
    );
    lighting_list = list_push(
        t,
        lighting_list,
        1,
        switch_row(
            t,
            font,
            settings.lights_off_on_lock,
            Message::ToggleLightsOffLock(!settings.lights_off_on_lock),
            if cfg!(target_os = "linux") { "Turn lights off when the desktop reports a locked session" } else { "Turn lights off while Windows is locked (Win+L)" },
            "Saves OLED and LED wear whenever your workstation is locked.",
        ),
    );
    lighting_list = list_push(t, lighting_list, 2, sleep_row);

    let lighting_card = container(
        column![
            card_header(t, UiIcon::Lighting, t.pink_rose, "Lighting power and sleep"),
            lighting_list,
        ]
        .spacing(if t.glass { 8 } else { 10 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.pink_rose), false));

    let mut curve_seg = row![].spacing(3);
    for &(name, _, full) in crate::views::curve_choices(app) {
        let active = app.snapshot.effective_curve == name;
        curve_seg = curve_seg.push(
            button(text(full).size(11.5).font(font))
                .padding([5, 10])
                .class(theme::segmented_pill_cls(active))
                .on_press(Message::SelectFanCurve(name.to_string())),
        );
    }

    let mut src_seg = row![].spacing(3);
    for src in TempSource::ALL {
        let short = match src {
            TempSource::Max => "Hotter",
            TempSource::Cpu => "CPU",
            TempSource::Gpu => "GPU",
            TempSource::Liquid => "Coolant",
        };
        src_seg = src_seg.push(
            button(text(short).size(11.5).font(font))
                .padding([5, 10])
                .class(theme::segmented_pill_cls(settings.temp_source == src))
                .on_press(Message::SelectTempSource(src)),
        );
    }

    let hyst_txt = format_temp_delta(hyst, settings.temp_unit);
    let hyst_value: Element<'a, Message> = if t.glass {
        text(hyst_txt)
            .size(12.5)
            .font(mono)
            .color(theme::rgb(p.ink))
            .into()
    } else {
        container(
            text(hyst_txt)
                .size(11)
                .font(mono)
                .color(theme::rgb(p.brass_hi)),
        )
        .padding([2, 9])
        .class(theme::chip_cls(Some(p.brass)))
        .into()
    };
    let hyst_block = container(
        column![
            row![
                text("Temperature drop before slowing fans")
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        font
                    } else {
                        theme::ui_semibold(t.design)
                    })
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                hyst_value,
            ]
            .align_y(Alignment::Center),
            slider(0.0..=8.0, hyst, |v| {
                let snapped = (v * 2.0).round() / 2.0;
                Message::SetFanHysteresis(snapped)
            })
            .step(0.5_f32)
            .style(theme::slider_style(t)),
            text("Fans respond to rising temperatures immediately. A larger drop reduces small speed changes as the PC cools.")
                .size(11.5).font(font).color(theme::rgb(p.ink_2)),
        ]
        .spacing(if t.glass { 10 } else { 6 }),
    )
    .padding(if t.glass { [12, 2] } else { [9, 11] })
    .style(list_row_style(t));

    let min_fan_duty = settings.fan_min_duty.min(MIN_FAN_DUTY);
    let min_duty_txt = if min_fan_duty == 0 {
        "0% (Zero-RPM)".to_string()
    } else if min_fan_duty == MIN_FAN_DUTY {
        format!("{MIN_FAN_DUTY}% (Default)")
    } else {
        format!("{min_fan_duty}%")
    };
    let min_duty_value: Element<'a, Message> = if t.glass {
        text(min_duty_txt)
            .size(12.5)
            .font(mono)
            .color(theme::rgb(if min_fan_duty < MIN_FAN_DUTY {
                p.warm
            } else {
                p.ink
            }))
            .into()
    } else {
        let chip_col = if min_fan_duty < MIN_FAN_DUTY {
            p.warm
        } else {
            p.brass
        };
        container(
            text(min_duty_txt)
                .size(11)
                .font(mono)
                .color(theme::rgb(if min_fan_duty < MIN_FAN_DUTY {
                    p.warm
                } else {
                    p.brass_hi
                })),
        )
        .padding([2, 9])
        .class(theme::chip_cls(Some(chip_col)))
        .into()
    };
    let min_duty_block = container(
        column![
            row![
                text("Minimum fan speed")
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        font
                    } else {
                        theme::ui_semibold(t.design)
                    })
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                min_duty_value,
            ]
            .align_y(Alignment::Center),
            slider(
                0.0..=(MIN_FAN_DUTY as f32),
                min_fan_duty as f32,
                |v| Message::SetFanMinDuty(v.round().clamp(0.0, MIN_FAN_DUTY as f32) as u8),
            )
            .step(1.0_f32)
            .style(theme::slider_style(t)),
            text("Lower to 0% to allow Zero-RPM fan stop when cool (20% anti-stall default).")
                .size(11)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(if t.glass { 8 } else { 5 }),
    )
    .padding(if t.glass { [12, 2] } else { [9, 11] })
    .style(list_row_style(t));

    let (eligible, controlled) = bulk_fan_counts(&app.snapshot.lhm_channels);
    let title = "Motherboard and AIO fan header control";
    let lhm_switch = if controlled > 0 {
        switch_row(
            t, font, true, Message::ToggleLhmFanControl(false), title,
            format!("Turn off to return {} to Auto. Pumps stay unchanged.",
                quantity(controlled, "assigned header", "assigned headers")),
        )
    } else if eligible > 0 {
        switch_row(
            t, font, false, Message::ToggleLhmFanControl(true), title,
            format!("Turn on to use Curve for {}. Other headers stay unchanged.",
                quantity(eligible, "recognized fan header", "recognized fan headers")),
        )
    } else {
        let detail = if !app.snapshot.lhm_channels.is_empty() {
            "No recognized fan headers. Check individual channels in Fans."
        } else if cfg!(target_os = "linux") && settings.lhm_url.trim().is_empty() {
            "Linux fan speeds are read-only. Use a supported USB controller to adjust fans."
        } else if cfg!(windows) && !app.setup.backend.as_ref().is_some_and(|b| b.installed) {
            "Run Full install under Sensors and devices to manage board fan headers."
        } else {
            "Waiting for the sensor server to report board fan headers."
        };
        setting_line(t, font, title, Some(detail.into()), Space::new())
    };

    let cooling_body: Element<'a, Message> = if t.glass {
        column![
            card_header(t, UiIcon::Fans, t.data_primary, "Cooling"),
            column![
                setting_line(
                    t,
                    font,
                    "Default fan curve",
                    None,
                    container(curve_seg.wrap().vertical_spacing(3))
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ),
                hairline(),
                setting_line(
                    t,
                    font,
                    "Thermal input",
                    None,
                    container(src_seg.wrap().vertical_spacing(3))
                        .padding(3)
                        .style(theme::segmented_track_style(t)),
                ),
                hairline(),
                hyst_block,
                hairline(),
                min_duty_block,
                hairline(),
                lhm_switch,
            ],
        ]
        .spacing(8)
        .into()
    } else {
        column![
            row![
                icon_canvas(UiIcon::Fans, theme::rgb(t.data_primary), 15.0),
                text("Cooling")
                    .size(13.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            row![
                text("Default fan curve:").size(12.5).font(font),
                Space::new().width(Length::Fill),
                container(curve_seg.wrap().vertical_spacing(3))
                    .padding(3)
                    .style(theme::segmented_track_style(t)),
            ]
            .align_y(Alignment::Center),
            row![
                text("Thermal input:").size(12.5).font(font),
                Space::new().width(Length::Fill),
                container(src_seg.wrap().vertical_spacing(3))
                    .padding(3)
                    .style(theme::segmented_track_style(t)),
            ]
            .align_y(Alignment::Center),
            hyst_block,
            min_duty_block,
            lhm_switch,
        ]
        .spacing(10)
        .into()
    };

    let cooling_card = container(cooling_body)
        .padding(gpad(t, 18, 20))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
            false,
        ));

    let gap = t.sp(if t.glass { 16 } else { 14 });
    let panels: Element<'a,Message> = if t.chapters() && app.window_size.width < 1185.0 {
        column![lighting_card, cooling_card].spacing(gap).into()
    } else {
        row![lighting_card, cooling_card].spacing(gap).into()
    };
    column![
        settings_heading(
            t,
            "Lighting and cooling",
            "Set sleep behavior, temperature sources and fan response.",
        ),
        panels,
    ]
    .spacing(gap)
    .into()
}

/// The service status continues to describe the saved address during an edit.
/// Loading a local default is also a draft, so a custom server is never replaced
/// until the user applies it.
fn endpoint_actions<'a>(
    app: &AirglowApp,
    t: DesignTokens,
    endpoint: Endpoint,
) -> Option<Element<'a, Message>> {
    let drafts = &app.endpoint_drafts;
    let changed = drafts.changed(endpoint, &app.snapshot.config.settings);
    let local = drafts.is_local_default(endpoint);
    if !changed && local {
        return None;
    }
    let error = drafts
        .validate(endpoint, app.snapshot.fan_tune.stage.is_running())
        .err();
    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    let label = |s: &'static str| text(s).size(12.0).font(theme::ui_semibold(t.design));
    if changed {
        actions = actions
            .push(
                button(label("Apply"))
                    .padding([7, 14])
                    .style(theme::btn_primary(t))
                    .on_press_maybe(error.is_none().then_some(Message::ApplyEndpoint(endpoint))),
            )
            .push(
                button(label("Revert"))
                    .padding([7, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::RevertEndpoint(endpoint)),
            );
    }
    if !local {
        actions = actions.push(
            button(label(if cfg!(target_os = "linux") && endpoint == Endpoint::Sensors { "Use Linux sensors" } else { "Use local address" }))
                .padding([7, 10])
                .class(quiet_btn_cls(false))
                .on_press(Message::UseLocalEndpoint(endpoint)),
        );
    }
    let warning = if changed && endpoint == Endpoint::Sensors {
        let assigned_fans = app
            .snapshot
            .config
            .fan_channels
            .values()
            .any(|mode| !matches!(mode, FanChannelMode::Auto));
        sensor_address_notice(app.snapshot.lhm_auth_configured, assigned_fans)
    } else {
        None
    };
    let hint = error
        .or(warning)
        .or(changed.then_some("Unsaved address. Status reflects the current connection."));
    let mut body = column![].spacing(8);
    if let Some(hint) = hint {
        body = body.push(
            text(hint)
                .size(12.0)
                .font(theme::ui_font(t.design))
                .color(theme::rgb(if error.is_some() || warning.is_some() {
                    t.p.warm
                } else {
                    t.p.ink_2
                }))
                .width(Length::Fill),
        );
    }
    Some(body.push(actions.wrap()).into())
}

/// The Linux package already contains the bridge and USB rules. Start with
/// what is connected. Custom server addresses are an optional second step.
fn linux_hardware_card<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
    sensors: SetupRow,
    rgb: SetupRow,
) -> Element<'a, Message> {
    let settings = &app.snapshot.config.settings;
    let devices = &app.snapshot.hid_devices;
    let direct = devices.iter().filter(|d| d.online).count();
    let usb = if direct < devices.len() {
        SetupRow {
            title: "Direct USB",
            status: "Check access",
            detail: "Close other controller apps, reconnect the device and rescan. If needed, sign out and back in to refresh USB access.".into(),
            tone: SetupTone::Warm,
        }
    } else if direct > 0 {
        SetupRow {
            title: "Direct USB",
            status: "Connected",
            detail: format!("{} connected directly. Open Devices to check each channel.", quantity(direct, "controller", "controllers")),
            tone: SetupTone::Ok,
        }
    } else {
        SetupRow {
            title: "Direct USB",
            status: "No controllers",
            detail: "Supported NZXT and ASUS Aura controllers appear here. Other lighting devices connect through OpenRGB.".into(),
            tone: SetupTone::Neutral,
        }
    };
    let stacked = setup_actions_stacked(app);
    let buttons = row![
        button(text("Rescan").size(12.5).font(theme::ui_semibold(t.design)))
            .padding([8, 15]).style(theme::btn_primary(t))
            .on_press_maybe((!app.engine_dead).then_some(Message::RescanHardware)),
        button(text("View devices").size(12.5).font(font))
            .padding([8, 14]).class(theme::btn_secondary_cls(false))
            .on_press(Message::SelectTab(crate::Tab::Devices)),
        button(text("PC layout").size(12.5).font(font))
            .padding([8, 14]).class(theme::btn_secondary_cls(false))
            .on_press(Message::OpenPcLayout),
        button(text(if app.setup.details_open() { "Hide server addresses" } else { "Custom servers" }).size(12.5).font(font))
            .padding([8, 14]).class(quiet_btn_cls(false))
            .on_press(Message::ToggleSetupDetails),
    ].spacing(8).align_y(Alignment::Center).wrap();
    let mut list = column![card_header(t, UiIcon::Devices, t.data_primary, "Hardware connections")].spacing(6);
    for line in [usb, sensors, rgb] {
        list = list.push(hairline()).push(setup_row_view(t, line, font, stacked));
    }
    let toggle = switch_row(t, font, settings.openrgb_enabled,
        Message::ToggleOpenRgb(!settings.openrgb_enabled), "Use OpenRGB",
        "Airglow reuses a local server or starts its included bridge. Turning this off keeps direct USB lighting available.");
    container(list.push(hairline()).push(toggle).push(buttons))
        .width(Length::Fill)
        .padding(gpad(t, 18, 20))
        .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary), false))
        .into()
}

fn apply_sensor_health(row: &mut SetupRow, app: &AirglowApp) {
    let s = &app.snapshot.sensors;
    if app.engine_dead {
        row.status = "Offline";
        row.tone = SetupTone::Warm;
        row.detail = "The hardware engine stopped. Restart Airglow to reconnect.".into();
    } else if s.has_live_sensors() && s.thermal_incomplete() {
        row.status = "Partial";
        row.tone = SetupTone::Warm;
        row.detail = missing_temperature_hint(s).into();
    }
}

fn linux_connections(app: &AirglowApp) -> (SetupRow, SetupRow) {
    let settings = &app.snapshot.config.settings;
    let s = &app.snapshot.sensors;
    let mut sensor = sensor_connection(s.lhm_connected, s.is_cached_fallback, settings.demo_mode && s.online, s.readings.len());
    if settings.lhm_url.trim().is_empty() {
        sensor = if s.has_native_sensors() {
            SetupRow {
                title: "Linux sensors",
                status: "Live",
                tone: SetupTone::Ok,
                detail: format!("{} from Linux. Motherboard fan speeds are read-only. Supported USB controllers can adjust fans.", quantity(s.readings.len(), "reading", "readings")),
            }
        } else if s.is_simulated() {
            SetupRow { title: "Linux sensors", status: "Demo", tone: SetupTone::Info,
                detail: "Showing sample readings. Turn off demo mode in General to see only real data.".into() }
        } else {
            SetupRow { title: "Linux sensors", status: "System only", tone: SetupTone::Neutral,
                detail: "Linux has no hardware readings available yet. Airglow keeps checking and shows CPU and memory use on Overview.".into() }
        };
    } else if !s.lhm_connected && !s.is_cached_fallback {
        sensor.detail = "Check your custom LibreHardwareMonitor address or select Use Linux sensors to return to local readings.".into();
    }
    let orgb = &app.snapshot.openrgb;
    let mut rgb = openrgb_connection(settings.openrgb_enabled, orgb.connected, orgb.controller_count);
    if settings.openrgb_enabled && !orgb.connected && !is_default_openrgb_endpoint(&settings.openrgb_host, settings.openrgb_port) {
        rgb.detail = "Check your custom OpenRGB address, or select Use local address to start the included service.".into();
    } else if settings.openrgb_enabled && is_default_openrgb_endpoint(&settings.openrgb_host, settings.openrgb_port) {
        if orgb.starting {
            rgb.status = "Starting";
            rgb.tone = SetupTone::Info;
            rgb.detail = "Airglow is starting the included service and checking for lights.".into();
        } else if orgb.connected && orgb.controller_count == 0 {
            rgb.detail = "Connected and listening for lights. If a device is missing, reconnect it and select Rescan.".into();
            rgb.tone = SetupTone::Neutral;
        } else if !orgb.connected {
            if orgb.message.contains("included OpenRGB") {
                rgb.detail.clone_from(&orgb.message);
            } else {
                rgb.status = "Connecting";
                rgb.tone = SetupTone::Info;
                rgb.detail = "Airglow checks the local bridge automatically. If this continues, close other lighting apps and rescan.".into();
            }
        }
    }
    (sensor, rgb)
}

fn view_settings_sensors_devices<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let settings = &app.snapshot.config.settings;
    let s = &app.snapshot.sensors;
    let input_pad: [u16; 2] = if t.glass { [6, 10] } else { [5, 5] };
    let field_label = |label: &'static str| {
        text(if t.glass { label.trim_end_matches(':') } else { label })
            .size(if t.glass { 12.5 } else { 12.0 })
            .font(font)
            .color(theme::rgb(if t.glass { p.ink_3 } else { p.ink }))
    };

    let (mut lhm, orgb) = if cfg!(target_os = "linux") {
        linux_connections(app)
    } else {
        (
            sensor_connection(s.lhm_connected, s.is_cached_fallback, settings.demo_mode && s.online, s.readings.len()),
            checked_openrgb_connection(windows_openrgb_check(app)),
        )
    };
    apply_sensor_health(&mut lhm, app);
    let full_install_card = if cfg!(target_os = "linux") {
        linux_hardware_card(app, t, font, lhm.clone(), orgb.clone())
    } else {
        view_full_install_card(app, t, font)
    };
    let lhm_changed = app.endpoint_drafts.changed(Endpoint::Sensors, settings);
    let openrgb_changed = app.endpoint_drafts.changed(Endpoint::OpenRgb, settings);
    let native = cfg!(target_os = "linux") && settings.lhm_url.trim().is_empty();
    let lhm_valid = native || sensors::validate_lhm_url_syntax(&settings.lhm_url).is_ok();
    let lhm_col = setup_tone_color(t, lhm.tone);
    let endpoint = watch_text_input(
        text_input(if cfg!(target_os = "linux") { "Local Linux sensors" } else { "http://127.0.0.1:8085" }, &app.endpoint_drafts.lhm_url)
            .font(mono)
            .size(input_px(t))
            .padding(input_pad)
            .style(theme::text_input_style(t))
            .on_input(Message::SetLhmUrl)
            .on_submit(Message::ApplyEndpoint(Endpoint::Sensors))
            .width(Length::Fill),
    );
    let reconnect = button(
        row![
            icon_canvas(UiIcon::Refresh, theme::rgb(p.ink_2), 12.5),
            text("Reconnect")
                .size(12)
                .font(theme::ui_semibold(t.design)),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    )
    .padding([7, 12])
    .class(theme::btn_secondary_cls(false))
    .on_press_maybe((!lhm_changed && lhm_valid).then_some(Message::RescanHardware));
    let endpoint_controls: Element<'a, Message> = if setup_actions_stacked(app) {
        column![field_label("Address:"), endpoint, reconnect]
            .spacing(8)
            .into()
    } else {
        row![field_label("Address:"), endpoint, reconnect]
            .spacing(if t.glass { 10 } else { 8 })
            .align_y(Alignment::Center)
            .into()
    };
    let mut lhm_col_body = column![
        card_header(t, UiIcon::Sliders, t.data_primary, if cfg!(target_os = "linux") { "Sensor server" } else { lhm.title })
            .push(Space::new().width(Length::Fill))
            .push(status_dot(lhm_col, if t.glass { 6.0 } else { 7.5 }))
            .push(
                text(lhm.status)
                .size(if t.glass { 12.0 } else { 11.0 })
                .font(if t.glass { font } else { mono })
                .color(theme::rgb(if t.glass { p.ink_2 } else { lhm_col })),
            ),
        text(if native {
            "Leave the address empty to read Linux sensors, or enter an HTTP address for your own LibreHardwareMonitor server.".to_string()
        } else { lhm.detail })
            .size(12.5)
            .font(font)
            .color(theme::rgb(p.ink_2)),
        endpoint_controls,
    ]
    .extend(endpoint_actions(app, t, Endpoint::Sensors))
    .spacing(if t.glass { 14 } else { 12 });

    if !lhm_changed
        && !s.lhm_connected
        && lhm_valid
        && let Some(err) = app.snapshot.lhm_last_error.as_deref()
    {
        lhm_col_body = lhm_col_body.push(
            container(
                row![
                    status_dot(p.warm, 6.5),
                    text(err)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.warm))
                        .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([7, 11])
            .width(Length::Fill)
            .style(theme::banner_style(t, p.warm)),
        );
    }

    if !native || lhm_changed {
    lhm_col_body = lhm_col_body.push(
        container(
            row![
                status_dot(
                    if app.snapshot.lhm_auth_configured {
                        p.ok
                    } else {
                        p.ink_3
                    },
                    if t.glass { 6.0 } else { 6.5 },
                ),
                text(if app.snapshot.lhm_auth_configured {
                    "Airglow loaded the credentials in lhm-auth.json."
                } else {
                    "For HTTP Basic Auth, add lhm-auth.json to the config folder."
                })
                .size(if t.glass { 12.0 } else { 11.0 })
                .font(font)
                .color(theme::rgb(p.ink_3)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(if t.glass { [4, 2] } else { [8, 11] })
        .width(Length::Fill)
        .style(list_row_style(t)),
    );

    }
    let lhm_card = container(lhm_col_body)
        .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    let orgb_col = setup_tone_color(t, orgb.tone);
    let orgb_card = container(
        column![
            card_header(t, UiIcon::Lighting, t.data_secondary, orgb.title)
                .push(Space::new().width(Length::Fill))
                .push(status_dot(orgb_col, if t.glass { 6.0 } else { 7.5 }))
                .push(
                    text(orgb.status)
                    .size(if t.glass { 12.0 } else { 11.0 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(if t.glass { p.ink_2 } else { orgb_col })),
                ),
            text(orgb.detail)
                .size(12.5)
                .font(font)
                .color(theme::rgb(p.ink_2)),
            row![
                pill_toggle(
                    t,
                    settings.openrgb_enabled,
                    Message::ToggleOpenRgb(!settings.openrgb_enabled),
                ),
                text("Enable SDK bridge")
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        font
                    } else {
                        theme::ui_semibold(t.design)
                    }),
                Space::new().width(Length::Fill),
                button(text("Rescan").size(12).font(font))
                    .padding([6, 13])
                    .class(theme::btn_secondary_cls(false))
                    .on_press_maybe(
                        (settings.openrgb_enabled && !openrgb_changed)
                            .then_some(Message::RescanHardware)
                    ),
            ]
            .spacing(if t.glass { 10 } else { 8 })
            .align_y(Alignment::Center),
            row![
                field_label("Host:"),
                watch_text_input(
                    text_input("127.0.0.1", &app.endpoint_drafts.openrgb_host)
                        .font(mono)
                        .size(input_px(t))
                        .padding(input_pad)
                        .style(theme::text_input_style(t))
                        .on_input(Message::SetOpenRgbHost)
                        .on_submit(Message::ApplyEndpoint(Endpoint::OpenRgb))
                        .width(Length::Fill),
                ),
                field_label("Port:"),
                watch_text_input(
                    text_input("6742", &app.endpoint_drafts.openrgb_port)
                        .font(mono)
                        .size(input_px(t))
                        .padding(input_pad)
                        .style(theme::text_input_style(t))
                        .on_input(Message::SetOpenRgbPort)
                        .on_submit(Message::ApplyEndpoint(Endpoint::OpenRgb))
                        .width(Length::Fixed(82.0)),
                ),
            ]
            .spacing(if t.glass { 10 } else { 8 })
            .align_y(Alignment::Center),
        ]
        .extend(endpoint_actions(app, t, Endpoint::OpenRgb))
        .spacing(if t.glass { 14 } else { 12 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_secondary),
        false,
    ));

    let conflict_card: Element<'a, Message> =
        if let Some(banner) = view_conflict_banner(app, t, font) {
            banner
        } else {
            container(
                row![
                    icon_badge(t, UiIcon::Check, p.ok, 15.0, 6),
                    column![
                        text("Conflict guard: all clear")
                            .size(if t.glass { 14.0 } else { 13.5 })
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(if t.glass { p.ink } else { p.ok })),
                    text(if cfg!(target_os = "linux") {
                        "Airglow hasn't detected another lighting or fan controller app."
                    } else { "No competing vendor RGB daemons (iCUE, NZXT CAM, SignalRGB, Armoury Crate, MSI Center) detected." })
                            .size(if t.glass { 12.0 } else { 11.5 })
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(if t.glass { 3 } else { 2 })
                    .width(Length::Fill),
                    button(text("Scan now").size(12).font(font))
                        .padding([7, 14])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::RescanHardware),
                ]
                .spacing(if t.glass { 14 } else { 10 })
                .align_y(Alignment::Center),
            )
            .padding(gpad(t, 16, 20))
            .width(Length::Fill)
            .style(theme::panel_style(t))
            .into()
        };

    let ipc_col = if settings.ipc_enabled { p.ok } else { p.ink_3 };
    let ipc_card = container(
        column![
            card_header(t, UiIcon::Sliders, t.data_primary, "Local Stream Deck & HTTP IPC")
                .push(Space::new().width(Length::Fill))
                .push(status_dot(ipc_col, if t.glass { 6.0 } else { 7.5 }))
                .push(
                    text(if settings.ipc_enabled {
                        "127.0.0.1:17421"
                    } else {
                        "Disabled"
                    })
                    .size(if t.glass { 12.0 } else { 11.0 })
                    .font(if t.glass { font } else { mono })
                    .color(theme::rgb(if t.glass { p.ink_2 } else { ipc_col })),
                ),
            text("Exposes a loopback-only JSON control API for Stream Deck plugins and local scripts. Protected by strict Host verification and a per-user Bearer token in ipc.token.")
                .size(if t.glass { 12.0 } else { 11.5 })
                .font(font)
                .color(theme::rgb(p.ink_3)),
            row![
                pill_toggle(
                    t,
                    settings.ipc_enabled,
                    Message::ToggleIpcServer(!settings.ipc_enabled),
                ),
                text("Enable local HTTP IPC server")
                    .size(if t.glass { 13.0 } else { 12.5 })
                    .font(if t.glass {
                        font
                    } else {
                        theme::ui_semibold(t.design)
                    }),
            ]
            .spacing(if t.glass { 10 } else { 8 })
            .align_y(Alignment::Center),
        ]
        .spacing(if t.glass { 14 } else { 12 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    let gap = t.sp(if t.glass { 16 } else { 14 });
    let connections: Element<'a, Message> = if app.window_size.width < 980.0 {
        column![lhm_card, orgb_card].spacing(gap).into()
    } else {
        row![lhm_card, orgb_card].spacing(gap).into()
    };
    column![
        settings_heading(
            t,
            "Sensors and devices",
            if cfg!(target_os = "linux") { "Airglow checks local sensors and supported USB devices automatically." } else {
                "Let Airglow manage your sensor and lighting tools, or connect your own below."
            },
        ),
        full_install_card,
        (!cfg!(target_os = "linux") || app.setup.details_open()).then_some(connections),
        ipc_card,
        conflict_card,
    ]
    .spacing(gap)
    .into()
}

fn view_settings_backup<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let cfg = &app.snapshot.config;

    let restore_block: Element<'a, Message> = {
        let body = column![
            text("Restore a rig backup")
                .size(if t.glass { 13.0 } else { 12.0 })
                .font(if t.glass {
                    font
                } else {
                    theme::ui_semibold(t.design)
                })
                .color(theme::rgb(p.ink)),
            row![
                watch_text_input(
                    text_input(
                        "Choose a backup or paste its path",
                        &app.import_backup_path_draft
                    )
                    .font(mono)
                    .size(input_px(t))
                    .padding(if t.glass { [6, 10] } else { [5, 5] })
                    .style(theme::text_input_style(t))
                    .on_input(Message::ImportBackupPathChanged)
                    .on_submit(Message::ImportRigBundle)
                    .width(Length::Fill),
                ),
                button(
                    text("Browse…")
                        .size(12)
                        .font(font),
                )
                .padding([7, 12])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::BrowseBackupFile),
                button(
                    text("Restore…")
                        .size(12)
                        .font(theme::ui_semibold(t.design)),
                )
                .padding([7, 14])
                // One filled button per card on glass: export leads, import follows.
                .style(move |th, st| {
                    if t.glass {
                        theme::btn_secondary(t, false)(th, st)
                    } else {
                        theme::btn_primary(t)(th, st)
                    }
                })
                .on_press_maybe((!app.import_backup_path_draft.trim().is_empty())
                    .then_some(Message::ImportRigBundle)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text("Airglow keeps one recovery copy of your setup from before the last import.")
                .size(12.0).font(font).color(theme::rgb(p.ink_2)),
            button(text("Restore previous setup…").size(12.0).font(theme::ui_semibold(t.design)))
                .padding([7, 11])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::SelectRecoveryBackup),
        ]
        .spacing(if t.glass { 10 } else { 7 });
        if t.glass {
            column![hairline(), container(body).padding([4, 2])]
                .spacing(12)
                .into()
        } else {
            container(body)
                .padding(11)
                .width(Length::Fill)
                .style(theme::well_style(t))
                .into()
        }
    };

    let export_import_card = container(
        column![
            card_header(t, UiIcon::Check, p.brass_hi, "Rig backup and restore"),
            text(format!(
                "Save {}, {}, {}, {} and your fan curves in one JSON file.",
                quantity(cfg.overview_workspaces.len(), "workspace", "workspaces"),
                quantity(cfg.presets.len(), "profile", "profiles"),
                quantity(cfg.zones.len(), "zone", "zones"),
                quantity(cfg.automations.len(), "automation", "automations")
            ))
            .size(if t.glass { 12.0 } else { 11.5 })
            .font(font)
            .color(theme::rgb(p.ink_3)),
            button(
                container(
                    row![
                        icon_canvas(UiIcon::Plus, theme::rgb(t.primary_ink), 13.5),
                        text("Export rig backup")
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .padding([9, 16])
            .width(Length::Fill)
            .style(theme::btn_primary(t))
            .on_press(Message::ExportRigBundle),
            restore_block,
        ]
        .spacing(if t.glass { 14 } else { 12 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, p.brass), false));

    let diag_row = |title: &'static str, hint: &'static str, action: Element<'a, Message>| -> Element<'a, Message> {
        if t.glass {
            setting_line(t, font, title, Some(hint.to_string()), action)
        } else {
            container(
                row![
                    column![
                        text(title)
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                        text(hint)
                            .size(11)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                    action,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::well_style(t))
            .into()
        }
    };
    let mut diag_list = column![].spacing(list_gap(t, 11));
    diag_list = list_push(
        t,
        diag_list,
        0,
        diag_row(
            "Data folder",
            "Inspect config.json, cooling CSV logs, and optional lhm-auth.json.",
            button(text("Open folder").size(12).font(if t.glass { font } else { theme::ui_semibold(t.design) }))
                .padding([7, 14])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::OpenConfigFolder)
                .into(),
        ),
    );
    diag_list = list_push(
        t,
        diag_list,
        1,
        diag_row(
            "Hardware diagnostics",
            "Save a diagnostics report as JSON. Check the file before sharing it.",
            button(text("Export report").size(12).font(font))
                .padding([7, 14])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::ExportDiagnostics)
                .into(),
        ),
    );
    if t.glass {
        diag_list = diag_list.push(hairline());
    }

    let diagnostics_card = container(
        column![
            card_header(t, UiIcon::Settings, t.data_primary, "Diagnostics and reset"),
            diag_list,
            row![
                cfg!(windows).then(|| button(text("Import from Airglow 1.x").size(12).font(font))
                    .padding([7, 14])
                    .width(Length::Fill)
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::ImportPythonSettings)),
                button(
                    row![
                        icon_canvas(UiIcon::Reset, theme::danger_ink(t), 13.0),
                        text("Reset workspace")
                            .size(12)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 14])
                .style(theme::btn_danger(t))
                .on_press(Message::ResetActiveWorkspace),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(if t.glass { 12 } else { 11 }),
    )
    .padding(gpad(t, 18, 20))
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(card_tint(t, t.data_primary),
        false,
    ));

    let gap = t.sp(if t.glass { 16 } else { 14 });
    let cards: Element<'a, Message> = if app.window_size.width < 980.0 {
        column![export_import_card, diagnostics_card]
            .spacing(gap)
            .into()
    } else {
        row![export_import_card, diagnostics_card]
            .spacing(gap)
            .into()
    };
    column![
        settings_heading(
            t,
            "Backup and diagnostics",
            "Save your setup, restore a previous version or export a diagnostics report.",
        ),
        cards,
    ]
    .spacing(gap)
    .into()
}

#[cfg(test)]
mod tests {
    use super::{
        format_sensor_explorer_val, format_temp_delta, format_temp_delta_compact,
        normalize_angle_deg,
    };
    use airglow_core::config::TempUnit;

    #[test]
    fn partial_telemetry_device_summary_keeps_provider_and_prioritizes_cached_or_stopped() {
        use airglow_core::sensors::{NativeSensorStatus, SensorSnapshot};
        let mut sample = SensorSnapshot {
            online: true,
            lhm_connected: true,
            gpu_temp: Some(53.0),
            ..Default::default()
        };
        assert_eq!(super::device_sensor_status(&sample, false).0, "Live");
        sample.lhm_thermal.gpu_missing = true;
        assert_eq!(super::device_sensor_status(&sample, false), ("Partial", "LibreHardwareMonitor"));
        assert!(super::missing_temperature_hint(&sample).contains("GPU"));
        sample.is_cached_fallback = true;
        assert_eq!(super::device_sensor_status(&sample, false).0, "Cached");
        assert_eq!(super::device_sensor_status(&sample, true).0, "Offline");
        sample.is_cached_fallback = false;
        sample.lhm_connected = false;
        sample.native = Some(NativeSensorStatus { liquid_missing: true, ..Default::default() });
        assert_eq!(super::device_sensor_status(&sample, false), ("Partial", "Linux sensors"));
        assert!(super::missing_temperature_hint(&sample).contains("coolant"));
        sample.online = false;
        assert_eq!(super::device_sensor_status(&sample, false).0, "Basic");
    }

    #[test]
    fn sensor_rows_preserve_real_zeroes_and_omit_missing_or_invalid_readings() {
        let mut sample = airglow_core::sensors::SensorSnapshot {
            cpu_load: 0.0,
            ram_load: 32.0,
            gpu_temp: Some(f32::NAN),
            net_down_bps: Some(0.0),
            ..Default::default()
        };
        let t = crate::theme::active_tokens();
        let rows = super::builtin_sensor_rows(&sample, TempUnit::C, t);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].value, 0.0);
        assert!(super::matches_builtin_reading(&rows[0], "cpu %"));
        assert!(!super::matches_builtin_reading(&rows[0], "GPU"));
        assert!(
            rows.iter()
                .all(|r| r.frac.is_finite() && !r.name.contains("Graphics"))
        );
        sample.lhm_connected = true;
        sample.online = true;
        sample.gpu_load = 0.0;
        sample.gpu_temp = Some(52.0);
        // A temperature alone is no evidence for a GPU load reading. The
        // parser also uses 0.0 when the load sensor is missing.
        let rows = super::builtin_sensor_rows(&sample, TempUnit::F, t);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.name != "Graphics load"));
        sample.readings.push(airglow_core::sensors::SensorReading {
            id: "/gpu/0/load/0".into(),
            hardware: "Graphics".into(),
            hw_kind: "gpu".into(),
            name: "GPU core".into(),
            sensor_type: "load".into(),
            value: 0.0,
            unit: "%".into(),
        });
        let rows = super::builtin_sensor_rows(&sample, TempUnit::F, t);
        assert_eq!(rows.len(), 5);
        assert!(
            rows.iter()
                .any(|r| super::matches_builtin_reading(r, "gpu °F"))
        );
        assert!(
            rows.iter()
                .any(|r| r.name == "Graphics load" && r.value == 0.0)
        );
    }

    #[test]
    fn normalize_angle_deg_wraps_negatives_and_guards_nan() {
        assert_eq!(normalize_angle_deg(0.0), 0);
        assert_eq!(normalize_angle_deg(-45.0), 315);
        assert_eq!(normalize_angle_deg(-360.0), 0);
        assert_eq!(normalize_angle_deg(-0.0001), 0);
        assert_eq!(normalize_angle_deg(359.6), 0);
        assert_eq!(normalize_angle_deg(360.0), 0);
        assert_eq!(normalize_angle_deg(405.0), 45);
        assert_eq!(normalize_angle_deg(f32::NAN), 0);
        assert_eq!(normalize_angle_deg(f32::INFINITY), 0);
        assert_eq!(format!("{}°", normalize_angle_deg(-45.0)), "315°");
        assert_eq!(format!("{}°", normalize_angle_deg(359.6)), "0°");
        assert_eq!(format!("{}°", normalize_angle_deg(f32::NAN)), "0°");
    }

    #[test]
    fn temp_deltas_and_lhm_celsius_readings_follow_temp_unit() {
        assert_eq!(format_temp_delta(3.0, TempUnit::C), "3.0 °C");
        assert_eq!(format_temp_delta(3.0, TempUnit::F), "5.4 °F");
        assert_eq!(format_temp_delta_compact(8.0, TempUnit::C), "8°C");
        assert_eq!(format_temp_delta_compact(8.0, TempUnit::F), "14.4°F");
        assert_eq!(format_temp_delta_compact(1.0, TempUnit::C), "1°C");
        assert_eq!(format_temp_delta_compact(1.0, TempUnit::F), "1.8°F");
        assert_eq!(format_sensor_explorer_val(50.0, "°C", TempUnit::C), "50.0 °C");
        assert_eq!(format_sensor_explorer_val(50.0, "°C", TempUnit::F), "122.0 °F");
        assert_eq!(format_sensor_explorer_val(1200.0, "RPM", TempUnit::F), "1200 RPM");
    }

    #[test]
    fn automation_temp_trigger_desc_respects_temp_unit() {
        use super::format_trigger_desc;
        use airglow_core::automations::Trigger;
        use airglow_core::config::TempSource;

        let trig = Trigger::TempAbove {
            source: TempSource::Gpu,
            temp_c: 75,
        };
        assert_eq!(
            format_trigger_desc(&trig, TempUnit::C),
            "When graphics card is above 75°C"
        );
        assert_eq!(
            format_trigger_desc(&trig, TempUnit::F),
            "When graphics card is above 167°F"
        );
    }
}
