//! Cooling overview and test controls. Commands use the same handlers as Fans.
use crate::{
    AirglowApp, Message, Tab,
    canvas_ambient::{UiIcon, icon_canvas},
    theme::{self, DesignTokens, rgb},
    views, views_system,
};
use airglow_core::{
    config::{DesignId, TempSource},
    engine::{self, EngineSnapshot, FanRpmSource},
    fans::{self, FanHysteresis},
};
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, row, slider, text},
};

#[derive(Default)]
pub(crate) struct Cooling {
    pub(crate) channel: Option<usize>,
    history: super::traces::History,
    rpm_source: Option<FanRpmSource>,
    labels: Vec<String>,
    source: Option<TempSource>,
    hold: FanHysteresis,
    test: Option<u8>,
}

impl Cooling {
    fn record(&mut self, s: &EngineSnapshot) {
        // The dashboard indexes the first three displayed channels. Never join
        // two different devices into a single trace after a rescan or standby.
        let names = s.fan_rpms.iter().take(3).map(|(name, _)| name);
        if self.rpm_source != Some(s.fan_rpm_source) || self.labels.iter().ne(names.clone()) {
            self.rpm_source = Some(s.fan_rpm_source);
            self.labels = names.cloned().collect();
            self.history.clear();
            self.channel = None;
        }
        self.history.record(&s.fan_rpms, std::time::Instant::now());
    }

    /// This is a private copy of the snapshot received by the GUI. Engine code
    /// correctly refuses simulated temperatures for hardware control. Evaluate
    /// those samples here for display only, never on a hardware worker.
    pub(crate) fn project(&mut self, s: &mut EngineSnapshot) {
        let config = &s.config;
        let settings = &config.settings;
        if settings.design != DesignId::Chapters
            || !settings.demo_mode
            || s.fan_rpm_source != FanRpmSource::Demo
            || !s.sensors.is_simulated()
            || !engine::preview_mode()
            || !engine::hardware_output_disabled()
            || s.safety_override_reason.is_some()
            || s.fan_tune.stage.is_running()
        {
            self.source = None;
            self.test = None;
            if settings.design == DesignId::Chapters && !s.sensors.is_cached_fallback
                && matches!(s.fan_rpm_source, FanRpmSource::Usb | FanRpmSource::Motherboard | FanRpmSource::Native)
            {
                self.record(s);
            } else {
                self.channel = None;
                self.rpm_source = None;
                self.history.clear();
            }
            return;
        }
        let source = settings.temp_source;
        if self.source != Some(source) {
            self.source = Some(source);
            self.hold = FanHysteresis::new();
            self.test = None;
        }
        s.fan_temp = self.hold.update(
            fans::source_temp(&s.sensors, source),
            settings.fan_hysteresis_c,
        );
        let Some(temp) = s.fan_temp else {
            self.history.clear();
            self.test = None;
            return;
        };
        let temp = self.test.map_or(temp, f32::from);
        s.fan_temp = Some(temp);
        let Some(points) = config.fan_curves.get(&s.effective_curve) else {
            return;
        };
        s.fan_target =
            fans::interpolate_curve_with_floor(points, temp, source, settings.fan_min_duty);
        s.fan_duty = s.fan_target.round().clamp(0.0, 100.0) as u8;
        engine::update_display_fan_rpms(&mut s.fan_rpms, &[], &s.sensors, true, s.fan_duty);
        self.record(s);
    }

    pub(crate) fn testing(&self) -> bool {
        self.test.is_some()
    }

    pub(crate) fn test_at(&mut self, s: &mut EngineSnapshot, value: Option<u8>) {
        if self.source.is_none() {
            return;
        }
        self.test = value.map(|temp| temp.clamp(20, 100));
        self.project(s);
    }
}

pub(crate) fn fan_curve(
    app: &AirglowApp,
    t: DesignTokens,
    width: f32,
    height: f32,
) -> Element<'_, Message> {
    let s = &app.snapshot;
    let p = t.p;
    let bold = theme::ui_semibold(t.design);
    let narrow = width < 415.0;
    let live = views_system::curve_status(app).marker();
    let editing = app.edit_tiles_mode;
    let reading = live.filter(|_| !narrow).map(|value| {
        row![
            views::solid_bar(rgb(if t.p.is_light { 0xd83913 } else { t.data_secondary }), 8.0, 8.0, 4.0),
            text(format!(
                "{}   →   {}% target",
                s.config.settings.temp_unit.format_temp(value),
                s.fan_duty
            ))
            .size(13.5)
            .font(bold)
            .color(rgb(p.ink))
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    });
    let control_label = if width < 255.0 {
        "Fans".to_owned()
    } else if s.fan_rpms.len() > 3 {
        format!("{} channels", s.fan_rpms.len())
    } else {
        "Fan controls".to_owned()
    };
    let heading = row![
        text("Fan curve")
            .size(if narrow { 17 } else { 21 })
            .font(bold),
        reading,
        Space::new().width(Length::Fill),
        (!editing).then(|| button(
            row![
                text(control_label).size(13).font(bold),
                icon_canvas(UiIcon::ArrowUpRight, rgb(p.brass_hi), 15.0),
            ]
            .spacing(5)
            .align_y(Alignment::Center)
        )
        .padding([5, 6])
        .style(theme::btn_frameless(t))
        .on_press(Message::SelectTab(Tab::Fans)))
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    // Keep pointer gestures on the tile while arranging it. The full editor
    // also needs enough space for its axes and draggable control points.
    let compact = height < 215.0 || width < 350.0;
    let plot = if editing || compact {
        let points = s.config.fan_curves.get(&s.effective_curve);
        let curve = crate::canvas_widgets::MiniFanCurveCanvas::from_curve_points(
            points.map(Vec::as_slice).unwrap_or_default(),
            live,
            f32::from(s.fan_duty),
            app.anim_t,
            false,
            p,
            t.accent_override,
            false,
        )
        .with_temp_unit(s.config.settings.temp_unit);
        iced::widget::canvas(curve)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        views_system::curve_editor(app, t, live.is_some())
    };
    let mut presets = row![].spacing(2);
    let choices = views::curve_choices(app);
    for &(id, small, full) in choices {
        let active = s.effective_curve == id;
        presets = presets.push(
            button(
                text(if narrow { small } else { full })
                    .size(if width < 250.0 { 11.0 } else { 12.5 })
                    .font(if active {
                        bold
                    } else {
                        theme::ui_font(t.design)
                    }),
            )
            .padding([
                5,
                if width < 250.0 {
                    3
                } else if narrow {
                    6
                } else {
                    10
                },
            ])
            .class(theme::segmented_pill_cls(active))
            .on_press(Message::SelectFanCurveStatic(id)),
        );
    }
    let source = match s.config.settings.temp_source {
        TempSource::Max => "CPU/GPU max",
        TempSource::Cpu => "CPU",
        TempSource::Gpu => "GPU",
        TempSource::Liquid => "Coolant",
    };
    let target = if app.engine_dead {
        "Offline".into()
    } else if s.safety_override_reason.is_some() {
        "Safety override".into()
    } else if s.fan_tune.stage.is_running() {
        "Tuning".into()
    } else if s.sensors.is_cached_fallback {
        "Waiting for readings".into()
    } else if live.is_some() && !narrow {
        source.into()
    } else if live.is_some() {
        format!("{source}   →   {}%", s.fan_duty)
    } else if s.fan_temp.is_some() {
        format!("{source} · Curve preview")
    } else {
        format!("{source} unavailable")
    };
    let meter = text(target).size(12.5).font(bold).color(rgb(p.brass_hi));
    let footer: Element<'_, Message> = if editing {
        meter.into()
    } else if width < if choices.len() == 4 { 491.0 } else { 415.0 } {
        column![presets, meter].spacing(5).into()
    } else {
        row![presets, Space::new().width(Length::Fill), meter]
            .align_y(Alignment::Center)
            .spacing(8)
            .into()
    };
    column![heading, plot, footer]
        .height(height)
        .width(Length::Fill)
        .spacing(if compact { 4 } else { 10 })
        .into()
}

/// Test a point on the response without changing any sensor, recorder sample
/// or rule input. The override is local to the Fans page and is never saved.
pub(crate) fn heat_test(app: &AirglowApp, t: DesignTokens) -> Element<'static, Message> {
    let s = &app.snapshot;
    let unit = s.config.settings.temp_unit;
    let temp = s.fan_temp.unwrap_or_default().round().clamp(20.0, 100.0) as u8;
    let bold = theme::ui_semibold(t.design);
    let short = app.window_size.width < 525.0;
    let caption = if short {
        "Test"
    } else if app.cooling.testing() {
        "Test temperature"
    } else {
        "Test the curve"
    };
    let reset = button(
        text(if short {
            "Reset test"
        } else {
            "Follow sensors"
        })
        .size(12)
        .font(bold),
    )
    .padding([5, 8])
    .class(theme::btn_secondary_cls(false))
    .on_press_maybe(
        app.cooling
            .testing()
            .then_some(Message::TestFanTemperature(None)),
    );
    let head = row![
        text(caption).size(15).font(bold).color(rgb(t.p.ink)),
        text(unit.format_temp(f32::from(temp)))
            .size(15)
            .font(bold)
            .color(rgb(t.p.hot)),
        Space::new().width(Length::Fill),
        reset,
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let strip = row![
        text(unit.format_temp(20.0)).size(12).color(rgb(t.p.ink_2)),
        slider(20..=100, temp, |v| Message::TestFanTemperature(Some(v)))
            .step(1)
            .style(theme::slider_style(t))
            .width(Length::Fill),
        text(unit.format_temp(100.0)).size(12).color(rgb(t.p.ink_2)),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    container(
        column![
            head,
            strip,
            text("Simulates fan response only. Auto-tune requires physical fans.")
                .size(12)
                .color(rgb(t.p.ink_2))
        ]
        .spacing(7),
    )
    .padding([10, 16])
    .width(Length::Fill)
    .class(theme::rich_instrument_card_cls(None, false))
    .into()
}

pub(crate) fn channel_trace<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    name: &str,
    rpm: u16,
    index: usize,
) -> Element<'a, Message> {
    let slim = app.window_size.width < 512.0;
    let large = app.window_size.height >= 821.0 && app.window_size.width >= 1180.0;
    let selected = app.cooling.channel == Some(index);
    let ink = if selected { t.data_primary } else { t.p.ink };
    let title = text(name.to_owned())
        .size(if large { 16 } else { 13 })
        .font(theme::ui_semibold(t.design))
        .color(rgb(ink));
    let detail = match app.snapshot.fan_rpm_source {
        FanRpmSource::Demo => format!("{}% duty", app.snapshot.fan_duty),
        FanRpmSource::Usb => "USB".into(),
        FanRpmSource::Motherboard => "Motherboard".into(),
        FanRpmSource::Native => "Read only".into(),
        FanRpmSource::None => String::new(),
    };
    let duty = text(detail)
        .size(12)
        .color(rgb(t.p.ink_2));
    let speed = row![
        text(rpm.to_string())
            .size(if large { 34 } else { 24 })
            .font(theme::numeral_regular(t.design))
            .color(rgb(ink)),
        text("RPM")
            .size(11)
            .font(theme::mono_font())
            .color(rgb(t.p.ink_2))
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let chart = iced::widget::canvas(app.cooling.history.chart(index, t.data_primary, t.data_secondary))
        .width(Length::Fill)
        .height(if large {
            ((app.window_size.height - 528.0) * 0.20).clamp(74.0, 148.0)
        } else if slim {
            48.0
        } else {
            60.0
        });
    let body: Element<'a, Message> = if slim {
        column![
            row![column![title, duty].width(Length::Fill), speed].align_y(Alignment::Center),
            chart
        ]
        .spacing(5)
        .into()
    } else {
        row![
            column![title, speed, duty]
                .spacing(3)
                .width(if large { 150 } else { 123 }),
            chart
        ]
        .align_y(Alignment::Center)
        .spacing(13)
        .into()
    };
    let channel = container(body)
        .width(Length::Fill)
        .padding([if large { 12 } else { 5 }, 6]);
    if selected {
        channel
            .id(super::channel::SELECTED)
            .style(move |_| container::Style {
                background: Some(theme::rgba(t.data_primary, 0.09).into()),
                border: iced::Border::default()
                    .color(rgb(t.data_primary))
                    .width(1.5)
                    .rounded(5),
                ..Default::default()
            })
            .into()
    } else {
        channel.into()
    }
}
