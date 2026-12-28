//! The four starter rules as a row of small printed scores. Their targets
//! are the actual profiles and curves. The controls still call AddStarterAutomation.
use super::{AirglowApp, DesignTokens, Element, Length, Message, rgb, theme};
use crate::{
    StarterIdea,
    canvas_ambient::{UiIcon, icon_canvas},
};
use iced::{
    Alignment, Point, Rectangle, Renderer, Size, Theme, mouse,
    widget::{
        Space, button,
        canvas::{self, Frame, Geometry, Path, Stroke},
        column, row, text,
    },
};
use std::borrow::Cow;

struct Score {
    dark: bool,
    idea: StarterIdea,
    // These are illustrative trigger diagrams, not a sensor history.
    ramp: [f32; 41],
}

impl Score {
    fn new(app: &AirglowApp, idea: StarterIdea) -> Self {
        let c = &app.snapshot.config;
        let mut ramp = [0.0; 41];
        if let airglow_core::automations::Action::FanCurve { curve } = idea.action()
            && let Some(points) = c.fan_curves.get(&curve)
        {
            for (i, speed) in ramp.iter_mut().enumerate() {
                *speed = airglow_core::fans::interpolate_curve_with_floor(
                    points,
                    20.0 + i as f32 * 2.0,
                    c.settings.temp_source,
                    c.settings.fan_min_duty,
                ) / 100.0;
            }
        }
        Self { idea, ramp, dark: c.appearance.chapters_dark }
    }
}
impl canvas::Program<Message> for Score {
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
        let w = bounds.width;
        let h = bounds.height - 4.0;
        if w < 54.0 || h < 8.0 {
            return Vec::new();
        }
        let line = |x1, y1, x2, y2| Path::line(Point::new(x1, y1), Point::new(x2, y2));
        let (ink, metal) = if self.dark {
            (0x7adfba, 0xffa479)
        } else {
            (0x095947, 0xc13e1d)
        };
        let stroke = |c, width| Stroke::default().with_width(width).with_color(rgb(c));
        match self.idea {
            StarterIdea::SunsetDim => {
                // A 24-hour shutter, from noon through the night to noon.
                let pitch = w / 24.0;
                for i in 0..24 {
                    let hour = (i + 12) % 24;
                    let night = !(7..23).contains(&hour);
                    let height = if night { h * 0.2 } else { h };
                    let x = i as f32 * pitch;
                    f.fill_rectangle(
                        Point::new(x + 1.0, 2.0 + h - height),
                        Size::new((pitch - 2.0).max(0.9), height),
                        rgb(if night { ink } else { metal }),
                    );
                    if night {
                        f.stroke(&line(x + 1.0, 2.0, x + pitch - 1.0, 2.0), stroke(ink, 1.0));
                    }
                }
            }
            StarterIdea::GamingBoost => {
                // A stack of RGB ribbons opening out from a single trigger.
                let ribbons = if self.dark {
                    [0xff806f, 0xffa479, 0xffd26e, 0x7adfba, 0x57c9d2, 0x84baff, 0xc1acff]
                } else {
                    [0xa62e14, 0xe9541e, 0xe88e0c, 0x0c8063, 0x04655f, 0x2545a6, 0x473388]
                };
                for (i, color) in ribbons.into_iter().enumerate() {
                    let spread = i as f32 / 6.0 - 0.5;
                    let start = 0.5 * h + 2.0 + spread * h * 0.26;
                    let end = 0.5 * h + 2.0 + spread * (h - 5.0);
                    let path = Path::new(|p| {
                        p.move_to(Point::new(0.0, start));
                        p.line_to(Point::new(w * 0.21, start));
                        p.bezier_curve_to(
                            Point::new(w * 0.52, start),
                            Point::new(w * 0.48, end),
                            Point::new(w * 0.8, end),
                        );
                        p.line_to(Point::new(w, end));
                    });
                    f.stroke(&path, stroke(color, (h / 8.5).clamp(1.0, 4.0)));
                }
            }
            StarterIdea::QuietWhenIdle | StarterIdea::ThermalBoost => {
                let boost = self.idea == StarterIdea::ThermalBoost;
                let xstep = w / 41.0;
                let at = |i: usize| {
                    Point::new(
                        xstep * (i as f32 + 0.5),
                        2.0 + (h - 2.0) * (1.0 - self.ramp[i]),
                    )
                };
                for i in 0..=40 {
                    let pt = at(i);
                    let c = if boost && (20 + 2 * i) > 75 {
                        metal
                    } else {
                        ink
                    };
                    f.stroke(
                        &line(pt.x, pt.y + 1.0, pt.x, 2.0 + h),
                        stroke(c, xstep * 0.41),
                    );
                    if i > 0 {
                        f.stroke(&Path::line(at(i - 1), pt), stroke(c, 2.25));
                    }
                }
            }
        }
        vec![f.into_geometry()]
    }
}

pub(crate) fn recipe(
    app: &AirglowApp,
    t: DesignTokens,
    idea: StarterIdea,
    title: &'static str,
    flow: Cow<'static, str>,
    availability: Result<(), &'static str>,
) -> Element<'static, Message> {
    let p = t.p;
    let bold = theme::ui_semibold(t.design);
    let status = availability.err();
    let add = if status.is_some() {
        p.ink_3
    } else {
        p.brass_hi
    };
    let graphic = iced::widget::canvas(Score::new(app, idea))
        .width(Length::Fill)
        .height(if app.window_size.height < 730.0 {
            31
        } else {
            50
        });
    let action = row![
        text(title).font(bold).size(15).color(rgb(p.ink)),
        Space::new().width(Length::Fill),
        icon_canvas(UiIcon::Plus, rgb(add), 12.0),
        text("Add").size(12).font(bold).color(rgb(add))
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let caption = text(status.map_or(flow, Cow::Borrowed))
        .size(12)
        .font(theme::ui_font(t.design))
        .color(rgb(if status.is_some() { p.hot } else { p.ink_2 }));
    button(column![graphic, action, caption].spacing(7))
        .width(Length::Fill)
        .padding([12, 14])
        .class(theme::card_button_cls(false))
        .on_press_maybe(
            availability
                .is_ok()
                .then_some(Message::AddStarterAutomation(idea)),
        )
        .into()
}
