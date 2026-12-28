//! An interactive version of the website's routing drawing. The order and
//! enabled states come from the layout, not a second list of devices.
use super::{AirglowApp, DesignTokens, Element, Length, Message, rgb, theme};
use airglow_core::{config::ZoneConfig, geometry::ZoneLayout};
use iced::{
    Alignment, Point, Rectangle, Renderer, Size, Theme, mouse, touch,
    widget::{
        canvas::{self, Action, Frame, Geometry, Path, Stroke},
        column, container, row, text,
    },
};
use std::f32::consts::TAU;

struct Patchbay<'a> {
    palette: super::DesignPalette,
    zones: &'a [ZoneConfig],
}

#[derive(Default)]
struct Focus {
    hover: Option<usize>,
    pressed: Option<usize>,
}

impl Patchbay<'_> {
    fn index(&self, pos: Option<Point>, size: Size) -> Option<usize> {
        let pt = pos?;
        if pt.x >= size.width - 36.0 || pt.y >= size.height || pt.x < 0.0 || pt.y < 0.0 {
            return None;
        }
        let idx = (pt.y / size.height * self.zones.len() as f32) as usize;
        self.zones.get(idx).map(|_| idx)
    }
}

impl canvas::Program<Message> for Patchbay<'_> {
    type State = Focus;
    fn update(
        &self,
        state: &mut Focus,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let pos = match event {
            canvas::Event::Touch(
                touch::Event::FingerPressed { position, .. }
                | touch::Event::FingerLifted { position, .. },
            ) => Some(Point::new(position.x - bounds.x, position.y - bounds.y)),
            _ => cursor.position_in(bounds),
        };
        let idx = self.index(pos, bounds.size());
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | canvas::Event::Touch(touch::Event::FingerPressed { .. }) => {
                state.pressed = idx;
                idx.map(|_| Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | canvas::Event::Touch(touch::Event::FingerLifted { .. }) => {
                let pressed = state.pressed.take()?;
                if idx == Some(pressed) {
                    let zone = self.zones.get(pressed)?;
                    return Some(
                        Action::publish(Message::EditZoneLighting(zone.id.clone())).and_capture(),
                    );
                }
                Some(Action::request_redraw())
            }
            canvas::Event::Touch(touch::Event::FingerLost { .. }) => {
                state.pressed = None;
                None
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
                if state.hover != idx =>
            {
                state.hover = idx;
                Some(Action::request_redraw())
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        _: &Focus,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self
            .index(cursor.position_in(bounds), bounds.size())
            .is_some()
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        _: &Focus,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if self.zones.is_empty() || w < 180.0 {
            return vec![];
        }
        let hover = self.index(cursor.position_in(bounds), bounds.size());
        let pitch = h / self.zones.len() as f32;
        let hub = w - 45.0;
        let header = 10.0;
        let panel = Path::rounded_rectangle(
            Point::new(hub, header),
            Size::new(42.0, h - 2.0 * header),
            iced::border::Radius::from(4.0),
        );
        let p = self.palette;
        let ink = rgb(if p.is_light { p.ink } else { p.raised });
        frame.fill(&panel, ink);
        for (i, z) in self.zones.iter().enumerate() {
            let y = (i as f32 + 0.5) * pitch;
            let port = header + y * (h - 2.0 * header) / h;
            let active = hover == Some(i);
            let hue = if !z.enabled {
                if p.is_light { 0x746e5a } else { p.ink_3 }
            } else if !p.is_light {
                [0xff9e72, 0x95b6ff, p.ink, p.warm][i % 4]
            } else {
                [0xc63315, 0x163f9f, 0x27221c, 0x8e4403][i % 4]
            };
            let tone = rgb(hue);
            let start = if w > 375.0 { 135.0 } else { 14.0 };
            let r = (pitch * 0.34)
                .min(16.0)
                .min((w - start - 64.0) / 10.0)
                .max(4.0);
            let weight = if active { 2.2 } else { 1.15 };
            let stroke = || Stroke::default().with_width(weight).with_color(tone);
            if active {
                frame.fill_rectangle(
                    Point::new(0.0, y - pitch * 0.48),
                    Size::new(hub - 6.0, pitch * 0.96),
                    theme::rgba(hue, 0.07),
                );
            }
            if w > 375.0 {
                frame.fill_text(canvas::Text {
                    content: crate::views::truncate_str(
                        z.name.split(" (").next().unwrap_or(&z.name),
                        17,
                    )
                    .to_string(),
                    position: Point::new(5.0, y),
                    // Labels need more contrast than the fine wiring on ivory.
                    color: match hue {
                        0xc63315 => rgb(0x9d240d),
                        0x746e5a => rgb(0x5c5745),
                        _ => tone,
                    },
                    size: iced::Pixels(12.0),
                    font: theme::ui_semibold(super::DesignId::Chapters),
                    align_y: iced::alignment::Vertical::Center,
                    ..Default::default()
                });
            }
            let node = |f: &mut Frame, at: Point| {
                f.fill(&Path::circle(at, 2.1), rgb(p.panel));
                f.stroke(
                    &Path::circle(at, 2.1),
                    Stroke::default().with_width(1.2).with_color(tone),
                );
            };
            let end = match z.layout {
                ZoneLayout::Fans {
                    fans, leds_per_fan, ..
                } => {
                    let count = fans.min(3);
                    let mut right = start;
                    for k in 0..count {
                        let c = Point::new(start + k as f32 * r * 2.45, y);
                        frame.stroke(&Path::circle(c, r), stroke());
                        for mark in 0..leds_per_fan.min(16) {
                            let angle = mark as f32 * TAU / leds_per_fan.min(16) as f32;
                            node(
                                &mut frame,
                                Point::new(c.x + angle.cos() * r, c.y + angle.sin() * r),
                            );
                        }
                        right = c.x + r;
                    }
                    right
                }
                _ => {
                    let end = start + r * 5.0;
                    frame.stroke(
                        &Path::line(Point::new(start - r, y), Point::new(end, y)),
                        stroke(),
                    );
                    for j in 0..=8 {
                        node(&mut frame, Point::new(start - r + j as f32 * r * 0.75, y));
                    }
                    end
                }
            };
            let lane = hub - end;
            for k in -2..=2 {
                let spread = k as f32;
                let anchor_y = y + spread * 2.9;
                let bend = (i as f32 - (self.zones.len() as f32 - 1.0) * 0.5) * 6.0;
                let line = Path::new(|path| {
                    path.move_to(Point::new(end, anchor_y));
                    path.bezier_curve_to(
                        Point::new(end + lane * 0.44, anchor_y + bend + spread * 4.4),
                        Point::new(hub - lane * 0.31, port - bend * 1.6 + spread * 2.2),
                        Point::new(hub + 5.0, port + spread * 1.25),
                    );
                });
                frame.stroke(
                    &line,
                    Stroke::default()
                        .with_width(if active { 1.5 } else { 0.88 })
                        .with_color(theme::rgba(hue, if active { 1.0 } else { 0.84 })),
                );
            }
            let socket = Path::rectangle(Point::new(hub + 5.0, port - 5.0), Size::new(15.0, 10.0));
            frame.fill(&socket, if active { rgb(0xffde9d) } else { rgb(0xfff3d9) });
            for k in 0..3 {
                frame.fill_rectangle(
                    Point::new(hub + 8.0 + k as f32 * 4.0, port - 2.5),
                    Size::new(2.0, 5.0),
                    ink,
                );
            }
            frame.fill_text(canvas::Text {
                content: (i + 1).to_string(),
                position: Point::new(hub + 27.0, port),
                color: rgb(0xfff1d8),
                font: theme::mono_font(),
                size: iced::Pixels(11.0),
                align_y: iced::alignment::Vertical::Center,
                ..Default::default()
            });
        }
        vec![frame.into_geometry()]
    }
}

pub(crate) fn devices<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    sensors: usize,
    available: f32,
    live: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let p = t.p;
    let zones = &app.snapshot.config.zones;
    let enabled = zones.iter().filter(|z| z.enabled).count();
    let leds: usize = zones
        .iter()
        .filter(|z| z.enabled)
        .map(|z| z.layout.total_leds())
        .sum();
    let small = available < 760.0;
    let size = if small { 32 } else { 46 };
    let stat = |value: usize, label: &'static str| {
        column![
            text(value.to_string())
                .size(size)
                .font(theme::numeral_light(t.design))
                .color(rgb(p.ink)),
            text(label)
                .size(12.5)
                .font(theme::ui_semibold(t.design))
                .color(rgb(p.ink_2))
        ]
        .spacing(0)
    };
    let summary = live.unwrap_or_else(|| column![
        row![
            stat(leds, "LEDs"),
            stat(enabled, "Active zones"),
            stat(sensors, "Sensors")
        ]
        .spacing(if small { 24 } else { 36 })
        .align_y(Alignment::Center),
        text("Sample layout   /   USB and OpenRGB off")
            .size(12)
            .color(rgb(p.ink_2)),
    ]
    .spacing(7).into());
    if zones.is_empty() || zones.len() > 6 {
        return summary;
    }
    let height = (app.window_size.height * 0.21)
        .clamp(128.0, 196.0)
        .max(zones.len() as f32 * 28.0);
    let graphic = iced::widget::canvas(Patchbay { zones, palette: p })
        .width(Length::Fill)
        .height(height);
    if small {
        column![summary, graphic].spacing(10).into()
    } else {
        row![
            container(graphic).width(Length::FillPortion(3)),
            container(summary).center_x(Length::FillPortion(2))
        ]
        .align_y(Alignment::Center)
        .spacing(26)
        .into()
    }
}
