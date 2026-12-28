//! The whole thermal readout is a single instrument. Values on top, recent
//! temperatures underneath, then comparable speed scales for the three fans.
use super::{AirglowApp, DesignTokens, Element, Length, Message, Tab, rgb, theme};
use crate::views;
use airglow_core::config::TempUnit;
use iced::{
    Alignment, Background, Point, Rectangle, Renderer, Size, Theme, mouse,
    widget::{
        Space, button,
        canvas::{self, Frame, Geometry, Path, Stroke},
        column, container, row, text,
    },
};

struct TemperatureHistory<'a> {
    samples: &'a [f32],
    current: Option<f32>,
    unit: TempUnit,
    tint: u32,
    low: f32,
    high: f32,
}

impl canvas::Program<Message> for TemperatureHistory<'_> {
    type State = bool;
    fn update(
        &self,
        active: &mut bool,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if matches!(
            event,
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        ) {
            let prev = *active;
            *active = cursor.is_over(bounds);
            if *active || prev {
                return Some(canvas::Action::request_redraw());
            }
        }
        None
    }
    fn mouse_interaction(
        &self,
        _: &bool,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) && !self.samples.is_empty() {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
    fn draw(
        &self,
        _: &bool,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if self.current.is_none() || bounds.width < 40.0 || bounds.height < 18.0 {
            return vec![];
        }
        let mut f = Frame::new(renderer, bounds.size());
        let w = bounds.width - 10.0;
        let h = bounds.height - 9.0;
        let tint = self.tint;
        let left = 5.0;
        let line = |x1, y1, x2, y2| Path::line(Point::new(x1, y1), Point::new(x2, y2));
        let pen = |alpha, width| {
            Stroke::default()
                .with_width(width)
                .with_color(theme::rgba(tint, alpha))
        };
        let n = self.samples.len();
        let coords = |i: usize, v: f32| {
            let x = if n < 2 {
                w
            } else {
                w * i as f32 / (n - 1) as f32
            };
            let y = h * ((self.high - v) / (self.high - self.low)).clamp(0.0, 1.0);
            Point::new(left + x, 4.0 + y)
        };
        // At launch show the measured position on a Celsius scale. A history
        // line only appears after a second, independent sample arrives.
        if n < 2 {
            let temp = self.current.unwrap_or_default().clamp(0.0, 100.0);
            for k in 0..=50 {
                let x = left + w * k as f32 / 50.0;
                let len = if k % 5 == 0 { h * 0.68 } else { h * 0.37 };
                let active = k as f32 * 2.0 <= temp;
                f.stroke(
                    &line(x, 4.0 + h * 0.5 - len * 0.5, x, 4.0 + h * 0.5 + len * 0.5),
                    pen(
                        if active { 0.86 } else { 0.19 },
                        if active { 1.8 } else { 1.1 },
                    ),
                );
            }
            let x = left + w * temp / 100.0;
            f.stroke(&line(x, 3.0, x, h + 5.0), pen(1.0, 2.4));
            return vec![f.into_geometry()];
        }
        let axis = 4.0 + h;
        for i in 0..=24 {
            let x = left + w * i as f32 / 24.0;
            f.stroke(&line(x, axis - 3.0, x, axis), pen(0.28, 1.0));
        }
        // Closely spaced contours fade toward the axis. All follow measured
        // samples and keep memory gaps open. No decorative values are inserted.
        let mut last = None;
        for pass in (0..=7).rev() {
            let path = Path::new(|p| {
                let mut start = true;
                for (i, &sample) in self.samples.iter().enumerate() {
                    if !sample.is_finite() {
                        start = true;
                        continue;
                    }
                    let mut at = coords(i, sample);
                    at.y += (axis - at.y) * pass as f32 / 8.0;
                    if start {
                        p.move_to(at);
                    } else {
                        p.line_to(at);
                    }
                    start = false;
                    last = Some(at);
                }
            });
            f.stroke(
                &path,
                if pass == 0 {
                    pen(1.0, 2.0)
                } else {
                    pen(0.25 - pass as f32 * 0.023, 0.85)
                },
            );
        }
        if let Some(at) = last {
            f.fill(&Path::circle(at, 3.4), rgb(tint));
        }
        if let Some(pt) = cursor.position_in(bounds) {
            let i = (((pt.x - left) / w).clamp(0.0, 1.0) * (n - 1) as f32).round() as usize;
            if let Some(&v) = self.samples.get(i).filter(|v| v.is_finite()) {
                let at = coords(i, v);
                f.stroke(&line(at.x, 1.0, at.x, bounds.height - 1.0), pen(0.70, 1.15));
                f.fill(&Path::circle(at, 4.0), rgb(tint));
                let x = if at.x < w * 0.5 {
                    at.x + 5.0
                } else {
                    at.x - 57.0
                };
                let rect = Path::rounded_rectangle(
                    Point::new(x, 0.0),
                    Size::new(52.0, 18.0),
                    iced::border::Radius::from(4.0),
                );
                f.fill(&rect, rgb(tint));
                f.fill_text(canvas::Text {
                    content: self.unit.format_temp(v),
                    position: Point::new(x + 26.0, 9.0),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    color: rgb(theme::readable_ink_for_rgb(theme::hex_to_rgb_arr(tint), false)),
                    font: theme::mono_font(),
                    size: iced::Pixels(11.0),
                    ..Default::default()
                });
            }
        }
        vec![f.into_geometry()]
    }
}

struct SpeedScale {
    rpm: u16,
    ceiling: u16,
    ink: u32,
}
impl canvas::Program<Message> for SpeedScale {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        if bounds.width < 28.0 {
            return vec![];
        }
        let n = (bounds.width / 4.5).clamp(10.0, 100.0).floor();
        let step = bounds.width / n;
        let level = (f32::from(self.rpm) / f32::from(self.ceiling)) * n;
        for i in 0..n as usize {
            let lit = (level - i as f32).clamp(0.0, 1.0);
            let height = if i % 5 == 0 {
                bounds.height
            } else {
                bounds.height * 0.68
            };
            let x = step * (i as f32 + 0.5);
            let y = (bounds.height - height) / 2.0;
            f.stroke(
                &Path::line(Point::new(x, y), Point::new(x, y + height)),
                Stroke::default()
                    .with_width((step * 0.49).clamp(1.3, 3.0))
                    .with_color(theme::rgba(self.ink, 0.15 + 0.82 * lit)),
            );
        }
        vec![f.into_geometry()]
    }
}

fn temperature<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    cpu: bool,
    area: f32,
    height: f32,
    range: (f32, f32),
) -> Element<'a, Message> {
    let s = &app.snapshot;
    let u = s.config.settings.temp_unit;
    let (label, val, tint, history) = if cpu {
        (
            "CPU",
            s.sensors.cpu_temp,
            t.data_primary,
            app.pulse_span.recent(&s.cpu_temp_history),
        )
    } else {
        (
            "GPU",
            s.sensors.gpu_temp,
            t.data_secondary,
            app.pulse_span.recent(&s.gpu_temp_history),
        )
    };
    let temp = val.filter(|v| v.is_finite() && !app.engine_dead);
    let value = temp.map_or_else(|| String::from("—"), |v| format!("{:.0}", u.convert(v)));
    let digits = value.chars().count() as f32;
    let size = (area / (digits * 0.62 + 0.5))
        .min(height * 0.51)
        .clamp(28.0, 79.0);
    let ink = rgb(views::thermal_temp_color(temp, t, t.p.ink));
    let plot = iced::widget::canvas(TemperatureHistory {
        samples: history,
        current: temp,
        unit: u,
        tint,
        low: range.0,
        high: range.1,
    })
    .width(Length::Fill)
    .height(Length::Fill);
    if height < 85.0 {
        let value = temp.map_or_else(|| "—".into(), |v| u.format_temp(v));
        return column![
            text(format!("{label}  {value}"))
                .size(if area < 100.0 { 12 } else { 15 })
                .font(theme::ui_semibold(t.design))
                .color(ink),
            plot
        ]
        .height(height)
        .width(Length::Fill)
        .into();
    }
    let measure = row![
        text(value)
            .size(size)
            .font(theme::numeral_light(t.design))
            .line_height(iced::widget::text::LineHeight::Relative(1.0))
            .color(ink),
        container(
            text(if temp.is_some() { u.suffix() } else { "" })
                .size((size * 0.34).max(13.0))
                .font(theme::ui_semibold(t.design))
                .color(ink)
        )
        .padding(iced::Padding {
            top: size * 0.12,
            ..Default::default()
        })
    ]
    .spacing(3);
    let peak = history
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .reduce(f32::max);
    let sub = peak
        .filter(|_| temp.is_some() && area >= 153.0 && history.len() > 1 && !app.edit_tiles_mode)
        .map(|p| {
            text(format!("Peak {}", u.format_temp(p)))
                .size(12.0)
                .color(rgb(t.p.ink_2))
        });
    let head = row![
        views::solid_bar(rgb(tint), 14.0, 3.0, 1.5),
        text(label)
            .size(14)
            .font(theme::ui_semibold(t.design))
            .color(rgb(t.p.ink)),
        Space::new().width(Length::Fill),
        sub
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    column![head, measure, plot]
        .height(height)
        .width(Length::Fill)
        .spacing(3)
        .into()
}

pub(crate) fn readings(
    app: &AirglowApp,
    t: DesignTokens,
    width: f32,
    height: f32,
) -> Element<'_, Message> {
    let s = &app.snapshot;
    let n = s.fan_rpms.len().min(3);
    let ceiling = s
        .fan_rpms
        .iter()
        .map(|(_, rpm)| *rpm)
        .max()
        .unwrap_or(0)
        .max(2000);
    let editing = app.edit_tiles_mode;
    let top = if editing && width < 345.0 { 22.0 } else { 0.0 };
    let height = height - top;
    let small = width < 390.0 || height < 205.0;
    let temps_only = editing && height < 110.0;
    let h = if temps_only {
        height
    } else if n < 3 || app.engine_dead {
        (height - 49.0 * n.clamp(1, 2) as f32).max(height * 0.50)
    } else if height < 230.0 {
        height * 0.48
    } else {
        height * 0.505
    };
    let gap = if small { 16.0 } else { 32.0 };
    let area = (width - gap) * 0.5;
    let cpu = app.pulse_span.recent(&s.cpu_temp_history);
    let gpu = app.pulse_span.recent(&s.gpu_temp_history);
    let mut low = 100.0_f32;
    let mut high = 0.0_f32;
    for &value in cpu.iter().chain(gpu).filter(|v| v.is_finite()) {
        low = low.min(value);
        high = high.max(value);
    }
    if high < low {
        low = 0.0;
        high = 100.0;
    }
    let center = (high + low) * 0.5;
    let half = ((high - low) * 0.6).max(8.0);
    let range = (center - half, center + half);
    let temps = row![
        temperature(app, t, true, area, h, range),
        temperature(app, t, false, area, h, range)
    ]
    .spacing(gap)
    .height(h)
    .width(Length::Fill);
    let mut block = column![Space::new().height(top), temps]
        .width(Length::Fill)
        .height(height + top);
    if temps_only {
        return block.into();
    }
    block = block.push(Space::new().height(7));
    if n == 0 || app.engine_dead {
        return block
            .push(
                button(
                    text(if width < 265.0 {
                        "No fan readings"
                    } else {
                        "No fan readings  ·  Open fan controls"
                    })
                    .size(13),
                )
                .style(theme::btn_frameless(t))
                .padding(8)
                .on_press_maybe((!editing).then_some(Message::SelectTab(Tab::Fans))),
            )
            .into();
    }
    let line_h = ((height - h - 8.0) / n as f32 - 1.0).min(58.0);
    let label_w = if small {
        (width * 0.36).min(104.0)
    } else {
        129.0
    };
    let number_w = if small { 81.0 } else { 107.0 };
    for (index, (name, rpm)) in s.fan_rpms.iter().take(n).enumerate() {
        let scale = iced::widget::canvas(SpeedScale {
            rpm: *rpm,
            ceiling,
            ink: t.data_primary,
        })
        .width(Length::Fill)
        .height(if small { 10.0 } else { 15.0 });
        let value = row![
            text(rpm.to_string())
                .size(if line_h < 21.0 {
                    13
                } else if small {
                    18
                } else {
                    24
                })
                .font(theme::numeral_regular(t.design))
                .color(rgb(t.p.ink)),
            text("RPM")
                .size(10.5)
                .font(theme::mono_font())
                .color(rgb(t.p.ink_2))
        ]
        .spacing(5)
        .align_y(Alignment::Center);
        let line = row![
            text(views::truncate_str(
                name,
                if small { (label_w / 7.0) as usize } else { 19 }
            ))
            .width(label_w)
            .size(if small { 12.0 } else { 13.0 })
            .font(theme::ui_semibold(t.design))
            .color(rgb(t.p.ink))
            .wrapping(iced::widget::text::Wrapping::None),
            scale,
            container(value).align_right(number_w)
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let line = container(line).center_y(line_h).width(Length::Fill);
        block = block.push(views::rule_line(rgb(t.line_soft), true));
        if editing {
            block = block.push(line);
            continue;
        }
        let control = button(line)
            .width(Length::Fill)
            .padding([0, 2])
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                    .then(|| Background::Color(theme::rgba(t.p.panel, 0.56))),
                text_color: rgb(t.p.ink),
                ..Default::default()
            })
            .on_press(Message::OpenFanChannel(index));
        block = block.push(super::channel::focusable(
            control,
            index,
            rgb(t.data_primary),
        ));
    }
    block.into()
}
