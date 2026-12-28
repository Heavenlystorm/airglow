//! A 30-second display history for the channels on the Cooling workspace.
//! Never written to the recorder or controller. All traces share a scale.
use crate::{
    Message,
    theme::{self, rgb},
};
use iced::{
    Point, Rectangle, Renderer, Theme, mouse,
    widget::canvas::{self, Frame, Geometry, Path, Stroke},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const SPAN: Duration = Duration::from_secs(30);
const PERIOD: Duration = Duration::from_millis(125);
const MAX_GAP: Duration = Duration::from_secs(4);
const CHANNELS: usize = 3;

#[derive(Default)]
pub(super) struct History(VecDeque<(Instant, [u16; CHANNELS])>);

impl History {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    pub(super) fn record(&mut self, values: &[(String, u16)], now: Instant) {
        if values.is_empty() {
            self.clear();
            return;
        }
        while self
            .0
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > SPAN)
        {
            self.0.pop_front();
        }
        let speeds = std::array::from_fn(|i| values.get(i).map_or(0, |v| v.1));
        // Keep the latest value for each sample interval, including during
        // a long curve drag. Anchor the bucket so repeated frames can't extend it.
        if let Some((at, value)) = self.0.back_mut()
            && now.saturating_duration_since(*at) < PERIOD
        {
            *value = speeds;
        } else {
            self.0.push_back((now, speeds));
        }
    }

    pub(super) fn chart(&self, index: usize, ink: u32, highlight: u32) -> Trace<'_> {
        Trace {
            history: self,
            index,
            ink,
            highlight,
        }
    }
}

pub(super) struct Trace<'a> {
    history: &'a History,
    index: usize,
    ink: u32,
    highlight: u32,
}

impl canvas::Program<Message> for Trace<'_> {
    type State = bool;
    fn update(
        &self,
        inside: &mut bool,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if matches!(
            event,
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        ) {
            let was_inside = *inside;
            *inside = cursor.is_over(bounds);
            if was_inside || *inside {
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
        if cursor.is_over(bounds) && !self.history.0.is_empty() {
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
        let points = &self.history.0;
        let Some((last, _)) = points.back() else {
            return vec![];
        };
        if self.index >= CHANNELS || bounds.width < 74.0 || bounds.height < 38.0 {
            return vec![];
        }
        let mut f = Frame::new(renderer, bounds.size());
        let w = bounds.width - 8.0;
        let h = bounds.height - 22.0;
        let ink = self.ink;
        let ceiling = points.iter().flat_map(|(_, speeds)| speeds).copied()
            .max().unwrap_or(0).max(2000);
        let x_at = |dt: Duration| 4.0 + w * (1.0 - dt.as_secs_f32() / SPAN.as_secs_f32());
        let marker = |at: Instant, rpm: u16| {
            Point::new(
                x_at(last.saturating_duration_since(at)),
                4.0 + h * (1.0 - f32::from(rpm) / f32::from(ceiling)),
            )
        };
        for fraction in [0.0, 0.5, 1.0] {
            let y = 4.0 + h * fraction;
            f.stroke(
                &Path::line(Point::new(4.0, y), Point::new(w + 4.0, y)),
                Stroke::default().with_color(theme::rgba(ink, 0.16)),
            );
        }
        let mut nearest = None;
        let mut distance = f32::MAX;
        let cursor = cursor.position_in(bounds);
        let mut prev = None;
        let trace = Path::new(|pen| {
            for &(time, values) in points {
                let rpm = values[self.index];
                let pt = marker(time, rpm);
                if let Some((t, _)) = prev
                    && time.saturating_duration_since(t) <= MAX_GAP
                {
                    pen.line_to(pt);
                } else {
                    pen.move_to(pt);
                    f.fill(&Path::circle(pt, 1.8), rgb(ink));
                }
                if let Some(c) = cursor
                    && (pt.x - c.x).abs() < distance
                {
                    distance = (pt.x - c.x).abs();
                    nearest = Some((pt, rpm, last.saturating_duration_since(time)));
                }
                prev = Some((time, pt));
            }
        });
        f.stroke(
            &trace,
            Stroke::default().with_width(1.9).with_color(rgb(ink)),
        );
        if let Some((_, pt)) = prev {
            f.fill(&Path::circle(pt, 3.0), rgb(ink));
        }
        let (caption, tint) = if let Some((pt, rpm, ago)) = nearest {
            let tint = self.highlight;
            f.stroke(
                &Path::line(Point::new(pt.x, 2.0), Point::new(pt.x, h + 6.0)),
                Stroke::default().with_color(rgb(tint)),
            );
            f.fill(&Path::circle(pt, 3.5), rgb(tint));
            (format!("{}s  {}", ago.as_secs(), rpm), tint)
        } else {
            ("30 s".to_owned(), ink)
        };
        f.fill_text(canvas::Text {
            content: caption,
            position: Point::new(4.0, h + 7.0),
            font: theme::mono_font(),
            size: iced::Pixels(10.5),
            color: rgb(tint),
            ..Default::default()
        });
        vec![f.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_is_bounded_even_while_dragging_and_expires_after_a_pause() {
        let mut samples = History::default();
        let start = Instant::now();
        let mut values = vec![(String::new(), 0u16); 3];
        for i in 0..=45_000u16 {
            values[0].1 = i;
            samples.record(&values, start + Duration::from_millis(u64::from(i)));
        }
        assert!(samples.0.len() <= 241);
        assert!(samples.0.front().unwrap().0 >= start + Duration::from_secs(15));
        assert_eq!(samples.0.back().unwrap().1[0], 45000);
        samples.record(&values, start + Duration::from_secs(90));
        assert_eq!(samples.0.len(), 1);
        samples.record(&values[..2], start + Duration::from_secs(91));
        assert_eq!(samples.0.back().unwrap().1, [45000, 0, 0]);
        samples.record(&[], start + Duration::from_secs(92));
        assert!(samples.0.is_empty());
    }
}
