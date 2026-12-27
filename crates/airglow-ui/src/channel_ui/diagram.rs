//! Use the same reviewed wire order as the renderer. Without a physical map,
//! the diagram illustrates only the number of LEDs and the signal path.
use crate::{
    Message,
    theme::{self, DesignTokens},
};
use airglow_core::lighting_setup::{AccessoryLayout, CHECK_DURATION};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Theme, mouse};

struct Diagram {
    layout: AccessoryLayout,
    t: DesignTokens,
    elapsed_ms: Option<usize>,
    columns: usize,
}

fn point(ring: bool, area: Rectangle, index: usize, leds: usize) -> Point {
    let fraction = index as f32 / leds.max(1) as f32;
    if ring {
        let angle = fraction * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let radius = area.width.min(area.height) * 0.39;
        Point::new(
            area.center_x() + angle.cos() * radius,
            area.center_y() + angle.sin() * radius,
        )
    } else {
        let x = if leds <= 1 {
            0.5
        } else {
            index as f32 / (leds - 1) as f32
        };
        Point::new(area.x + area.width * (0.08 + 0.84 * x), area.center_y())
    }
}

fn wire_position(layout: &AccessoryLayout, part: usize, led: usize) -> usize {
    if layout.mirrored {
        led
    } else {
        part * layout.leds + led
    }
}

fn color(t: DesignTokens, i: usize, count: usize, elapsed: Option<usize>) -> Color {
    if i == 0 && (count > 1 || elapsed.unwrap_or(0) < 3000) {
        return Color::from_rgb8(79, 233, 141);
    }
    if i + 1 == count {
        return Color::from_rgb8(82, 160, 255);
    }
    if let Some(ms) = elapsed {
        if count > 2 && (900..5100).contains(&ms) && i == 1 + (ms - 900) * (count - 2) / 4200 {
            return Color::WHITE;
        }
        return theme::rgb(t.p.ink_3).scale_alpha(0.35);
    }
    let a = theme::rgb(t.data_primary);
    let b = theme::rgb(t.data_secondary);
    let mix = i as f32 / count as f32;
    Color::from_rgba(
        a.r + (b.r - a.r) * mix,
        a.g + (b.g - a.g) * mix,
        a.b + (b.b - a.b) * mix,
        0.78,
    )
}

impl canvas::Program<Message> for Diagram {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let layout = &self.layout;
        let Ok(total) = layout.positions() else {
            return vec![];
        };
        let rows = layout.units.div_ceil(self.columns);
        let map = layout.physical_map();
        let width =
            (bounds.width / self.columns as f32).min(if layout.ring { 116.0 } else { 580.0 });
        let height = bounds.height / rows as f32;
        let stroke = Stroke::default()
            .with_width(1.0)
            .with_color(theme::rgb(self.t.p.ink_3).scale_alpha(0.4));
        for part in 0..layout.units {
            let row = part / self.columns;
            let col = part % self.columns;
            let row_size = self.columns.min(layout.units - row * self.columns);
            let area = Rectangle {
                x: (bounds.width - width * row_size as f32) * 0.5 + width * col as f32,
                y: row as f32 * height,
                width,
                height,
            };
            let at = |i| {
                if let Some([px, py]) = map.and_then(|m| m.point(i)) {
                    let span = if layout.ring {
                        width.min(height) * 0.78
                    } else {
                        width * 0.84
                    };
                    let depth = if layout.ring { span } else { height * 0.78 };
                    Point::new(
                        area.center_x() + span * (px - 0.5),
                        area.center_y() + depth * (py - 0.5),
                    )
                } else {
                    point(layout.ring, area, i, layout.leds)
                }
            };
            if layout.ring {
                let radius = width.min(height) * 0.39;
                frame.stroke(&Path::circle(area.center(), radius), stroke);
                frame.stroke(&Path::circle(area.center(), radius * 0.42), stroke);
            } else if map.is_some() {
                let path = Path::new(|path| {
                    path.move_to(at(0));
                    for j in 1..layout.leds {
                        path.line_to(at(j));
                    }
                });
                frame.stroke(&path, stroke);
            } else {
                frame.stroke(&Path::line(at(0), at(layout.leds - 1)), stroke);
            }
            if col > 0 && !layout.mirrored {
                frame.stroke(
                    &Path::line(
                        Point::new(area.x - width * 0.065, area.center_y()),
                        Point::new(area.x + width * 0.065, area.center_y()),
                    ),
                    stroke,
                );
            }
            let length = if layout.ring {
                width.min(height) * 2.45
            } else {
                0.84 * width
            };
            let radius = (0.32 * length / layout.leds as f32).clamp(0.65, 4.0);
            for led in 0..layout.leds {
                let pos = wire_position(layout, part, led);
                let paint = color(self.t, pos, total, self.elapsed_ms);
                let r = if pos == 0 || pos + 1 == total || paint == Color::WHITE {
                    radius.max(2.0) + 0.7
                } else {
                    radius
                };
                frame.fill(&Path::circle(at(led), r), paint);
            }
        }
        vec![frame.into_geometry()]
    }
}

pub(super) fn view<'a>(
    layout: &AccessoryLayout,
    t: DesignTokens,
    elapsed_ms: Option<usize>,
    narrow: bool,
) -> Element<'a, Message> {
    let columns = if layout.ring {
        layout.units.min(if narrow { 5 } else { 8 })
    } else {
        layout.units.min(if layout.units < 5 { 1 } else { 3 })
    }
    .max(1);
    let rows = layout.units.div_ceil(columns).max(1);
    let row_height = if layout.ring {
        (195.0 / rows as f32).clamp(31.0, 91.0)
    } else {
        (118.0 / rows as f32).clamp(14.0, 46.0)
    };
    let elapsed_ms = elapsed_ms.map(|v| v.min(CHECK_DURATION.as_millis() as usize));
    Canvas::new(Diagram {
        layout: layout.clone(),
        t,
        elapsed_ms,
        columns,
    })
    .width(Length::Fill)
    .height(Length::Fixed(row_height * rows as f32))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mirrors_repeat_the_same_indices_while_series_continues() {
        let mut layout = AccessoryLayout {
            profile: None,
            ring: true,
            leds: 12,
            units: 3,
            mirrored: false,
        };
        assert_eq!(wire_position(&layout, 2, 11), 35);
        layout.mirrored = true;
        assert_eq!(wire_position(&layout, 2, 11), 11);
    }
}
