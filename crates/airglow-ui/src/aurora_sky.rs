//! Aurora's living sky: the backdrop texture drawn slightly oversized so it can drift and
//! breathe without revealing an edge, plus a brief bloom ("flare") when the lighting changes.
//! One textured quad per layer per frame; when ambient motion is off it is a still image.

use std::cell::Cell;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SkyCacheKey {
    w_half: u32,
    h_half: u32,
    handle_id: iced::advanced::image::Id,
    live: bool,
    dx_q: i32,
    dy_q: i32,
    breathe_q: i32,
    veil_q: i32,
    flare_q: i32,
}

#[derive(Default)]
pub struct AuroraSkyState {
    cache: canvas::Cache,
    key: Cell<Option<SkyCacheKey>>,
}

fn layer(handle: &image::Handle, opacity: f32) -> iced::advanced::image::Image {
    iced::advanced::image::Image {
        opacity,
        filter_method: iced::advanced::image::FilterMethod::Linear,
        ..iced::advanced::image::Image::new(handle.clone())
    }
}

impl<Message> canvas::Program<Message> for AuroraSky {
    type State = AuroraSkyState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let (w, h) = (bounds.width, bounds.height);
        let t = self.t;
        let (dx, dy, breathe, veil) = if self.live {
            (
                (t * 0.047).sin() * 0.032 * w + (t * 0.019).sin() * 0.012 * w,
                (t * 0.036).cos() * 0.028 * h,
                (t * 0.21).sin() * 0.016,
                0.16 + (t * 0.13).sin() * 0.06,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        let flare = self.flare.max(0.0);
        let key = SkyCacheKey {
            w_half: (w * 2.0).round() as u32,
            h_half: (h * 2.0).round() as u32,
            handle_id: self.handle.id(),
            live: self.live,
            dx_q: (dx * 4.0).round() as i32,
            dy_q: (dy * 4.0).round() as i32,
            breathe_q: (breathe * 2000.0).round() as i32,
            veil_q: (veil * 255.0).round() as i32,
            flare_q: (flare * 255.0).round() as i32,
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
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
            draw_at(frame, base_scale, dx, dy, 1.0);
            if self.live {
                // A second, counter-drifting veil makes the colour fields seem to move
                // independently, like light through cloud.
                draw_at(frame, 1.32, -dx * 1.6, -dy * 1.4, veil);
            }
            if flare > 0.0 {
                draw_at(
                    frame,
                    base_scale * (1.0 + 0.10 * flare),
                    dx,
                    dy,
                    0.55 * flare,
                );
            }
        });
        vec![geom]
    }
}
