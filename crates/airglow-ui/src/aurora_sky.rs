//! Aurora's living sky: the backdrop texture drawn slightly oversized so it can drift and
//! breathe without revealing an edge, plus a brief bloom ("flare") when the lighting changes.
//! One textured quad per layer per frame; when ambient motion is off it is a still image.

use iced::widget::canvas::{self, Frame, Geometry};
use iced::widget::image;
use iced::{Rectangle, Renderer, Theme, mouse};

pub struct AuroraSky {
    pub handle: image::Handle,
    /// Ambient clock in seconds.
    pub t: f32,
    /// Ambient drift/breathing enabled.
    pub live: bool,
    /// Flare intensity (0..1).
    pub flare: f32,
}

fn layer(handle: &image::Handle, opacity: f32) -> iced::advanced::image::Image {
    iced::advanced::image::Image {
        opacity,
        filter_method: iced::advanced::image::FilterMethod::Linear,
        ..iced::advanced::image::Image::new(handle.clone())
    }
}

impl<Message> canvas::Program<Message> for AuroraSky {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let t = self.t;
        let (dx, dy, breathe) = if self.live {
            (
                (t * 0.047).sin() * 0.032 * w + (t * 0.019).sin() * 0.012 * w,
                (t * 0.036).cos() * 0.028 * h,
                (t * 0.21).sin() * 0.016,
            )
        } else {
            (0.0, 0.0, 0.0)
        };
        let base_scale = 1.10 + breathe;
        let draw_at = |frame: &mut Frame, scale: f32, ox: f32, oy: f32, opacity: f32| {
            let sw = w * scale;
            let sh = h * scale;
            frame.draw_image(
                Rectangle {
                    x: (w - sw) / 2.0 + ox,
                    y: (h - sh) / 2.0 + oy,
                    width: sw,
                    height: sh,
                },
                layer(&self.handle, opacity),
            );
        };
        draw_at(&mut frame, base_scale, dx, dy, 1.0);
        if self.live {
            // A second, counter-drifting veil makes the colour fields seem to move
            // independently, like light through cloud.
            let veil = 0.16 + (t * 0.13).sin() * 0.06;
            draw_at(&mut frame, 1.32, -dx * 1.6, -dy * 1.4, veil);
        }
        if self.flare > 0.0 {
            draw_at(&mut frame, base_scale * (1.0 + 0.10 * self.flare), dx, dy, 0.55 * self.flare);
        }
        vec![frame.into_geometry()]
    }
}
