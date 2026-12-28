//! Short, cut-paper transition between workspaces. This is a draw-only layer.
//! The new page begins responding immediately and keeps its widget tree.
use crate::{
    AirglowApp, Message, Tab,
    theme::{DesignTokens, rgb},
};
use iced::{
    Element, Length, Point, Rectangle, Renderer, Theme, mouse,
    widget::{
        canvas::{self, Frame, Geometry, Path},
        stack,
    },
};

pub(crate) fn page<'a>(
    app: &AirglowApp,
    t: DesignTokens,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    let idx = usize::from(app.motion.nav_from);
    let src = Tab::ALL.get(idx).copied().unwrap_or(app.tab);
    let dest = Tab::ALL.get(usize::from(app.motion.nav_to)).copied();
    let progress = if app.motion.ambient() && src != app.tab && dest == Some(app.tab) {
        app.motion.page_time()
    } else {
        1.0
    };
    let curtain = Cut {
        progress,
        reverse: app.motion.nav_from > app.motion.nav_to,
        paper: if progress < 1.0 {
            super::tokens(src, None, false, app.snapshot.config.appearance.chapters_dark).p.ground
        } else {
            t.p.ground
        },
        ink: t.p.ink,
        accent: t.data_primary,
    };
    stack![
        body,
        iced::widget::canvas(curtain)
            .width(Length::Fill)
            .height(Length::Fill)
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

struct Cut {
    progress: f32,
    reverse: bool,
    paper: u32,
    ink: u32,
    accent: u32,
}

impl canvas::Program<Message> for Cut {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        if self.progress >= 1.0 {
            return vec![];
        }
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let t = self.progress;
        let d = (h * 0.34).min(w * 0.36);
        let x = (w + d * 2.0 + 65.0) * (t * (2.0 - t)) - d;
        let at = |x: f32, y: f32| Point::new(if self.reverse { w - x } else { x }, y);
        // Parallel edges follow the same cut as the relief on the wordmark.
        // Overdraw only a thin sliver at the leading edge, never the full panel.
        let layers = [
            (0.0, self.ink),
            (3.0, 0xfff0d7),
            (9.0, 0xf44429),
            (24.0, 0xffdeb8),
            (27.0, self.accent),
            (33.0, self.paper),
        ];
        for (i, (offset, ink)) in layers.iter().copied().enumerate() {
            let path = Path::new(|p| {
                let left = x + offset;
                let right = x + layers.get(i + 1).map_or(offset, |v| v.0) + 0.75;
                p.move_to(at(left, 0.0));
                p.bezier_curve_to(at(left + d, h * 0.33), at(left + d, h * 0.67), at(left, h));
                if i + 1 == layers.len() {
                    p.line_to(at(w + d, h));
                    p.line_to(at(w + d, 0.0));
                } else {
                    p.line_to(at(right, h));
                    p.bezier_curve_to(
                        at(right + d, h * 0.67),
                        at(right + d, h * 0.33),
                        at(right, 0.0),
                    );
                }
                p.close();
            });
            frame.fill(&path, rgb(ink));
        }
        vec![frame.into_geometry()]
    }
}
