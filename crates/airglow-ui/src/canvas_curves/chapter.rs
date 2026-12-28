//! Printing-style grid and control marks for the wind chapter. Input, value
//! conversion, safety clipping and all caches live in the parent editor.
use super::*;
use iced::alignment::{Horizontal, Vertical};

fn label(frame: &mut Frame, at: Point, content: String, align: Horizontal, ink: u32) {
    frame.fill_text(canvas::Text {
        content,
        position: at,
        color: rgb(ink),
        size: iced::Pixels(11.5),
        font: glass_label_font(),
        align_x: align.into(),
        align_y: Vertical::Center,
        ..canvas::Text::default()
    });
}

fn line(frame: &mut Frame, a: Point, b: Point, color: Color, width: f32) {
    frame.stroke(
        &Path::line(a, b),
        Stroke::default().with_color(color).with_width(width),
    );
}

pub(super) fn grid(
    frame: &mut Frame,
    plot: Rectangle,
    p: DesignPalette,
    unit: TempUnit,
    floor: u8,
) {
    let (left, top, right, bottom) = (plot.x, plot.y, plot.x + plot.width, plot.y + plot.height);
    let limit = to_screen(plot, SAFETY_TEMP, 100.0).x;
    let stall = to_screen(plot, TEMP_MIN, f32::from(floor)).y;
    if floor > 0 {
        frame.fill_rectangle(
            Point::new(left, stall),
            Size::new(plot.width, bottom - stall),
            rgba(p.ink, 0.045),
        );
        line(
            frame,
            Point::new(left, stall),
            Point::new(right, stall),
            rgba(p.ink_3, 0.42),
            1.0,
        );
    }
    // Preserve the critical band at the right edge, even on a narrow panel.
    frame.fill_rectangle(
        Point::new(limit, top),
        Size::new(right - limit, plot.height),
        rgba(p.hot, 0.09),
    );
    let mut y = top;
    let dx = right - limit;
    while y < bottom + dx {
        let start = (y - bottom).max(0.0);
        let end = (y - top).min(dx);
        line(
            frame,
            Point::new(limit + start, y - start),
            Point::new(limit + end, y - end),
            rgba(p.hot, 0.25),
            0.75,
        );
        y += 7.0;
    }
    line(
        frame,
        Point::new(limit, top),
        Point::new(limit, bottom),
        rgba(p.hot, 0.72),
        1.0,
    );
    for duty in (0..=100).step_by(if plot.height < 132.0 { 50 } else { 25 }) {
        let y = to_screen(plot, TEMP_MIN, duty as f32).y;
        line(
            frame,
            Point::new(left, y),
            Point::new(right, y),
            rgba(p.ink, if duty == 0 { 0.35 } else { 0.15 }),
            1.0,
        );
        label(
            frame,
            Point::new(left - 10.0, y),
            format!("{duty}%"),
            Horizontal::Right,
            p.ink_2,
        );
    }
    let step = if plot.width < 220.0 {
        40
    } else if plot.width < 428.0 {
        20
    } else {
        10
    };
    for temp in (20..=100).step_by(5) {
        let x = to_screen(plot, temp as f32, 0.0).x;
        let tick = (temp - 20) % step == 0;
        line(
            frame,
            Point::new(x, bottom),
            Point::new(x, bottom + if tick { 5.0 } else { 2.5 }),
            rgba(p.ink, 0.40),
            1.0,
        );
        if tick {
            line(
                frame,
                Point::new(x, top),
                Point::new(x, bottom),
                rgba(p.ink, 0.115),
                0.9,
            );
            let text = format!("{:.0}°", unit.convert(temp as f32));
            label(
                frame,
                Point::new(x, bottom + 16.0),
                text,
                Horizontal::Center,
                p.ink_2,
            );
        }
    }
    if plot.width >= 180.0 {
        label(
            frame,
            Point::new(left, top - 16.0),
            if floor > 0 {
                format!("{floor}% floor")
            } else {
                "Zero RPM".into()
            },
            Horizontal::Left,
            p.ink_2,
        );
        label(
            frame,
            Point::new(right, top - 16.0),
            format!("{} limit", unit.format_temp(SAFETY_TEMP)),
            Horizontal::Right,
            p.hot,
        );
    }
}

pub(super) fn trace(frame: &mut Frame, plot: Rectangle, points: &[Point], p: DesignPalette) {
    let line = Path::new(|b| {
        b.move_to(points[0]);
        for pt in &points[1..] {
            b.line_to(*pt);
        }
    });
    let bottom = plot.y + plot.height;
    let wash = Path::new(|b| {
        b.move_to(Point::new(points[0].x, bottom));
        for pt in points {
            b.line_to(*pt);
        }
        b.line_to(Point::new(points[points.len() - 1].x, bottom));
        b.close();
    });
    let shade = gradient::Linear::new(Point::new(0.0, plot.y), Point::new(0.0, bottom))
        .add_stop(0.0, rgba(p.brass_hi, 0.16))
        .add_stop(1.0, rgba(p.brass_hi, 0.015));
    frame.fill(&wash, Fill::from(Gradient::Linear(shade)));
    frame.stroke(
        &line,
        Stroke {
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
                .with_width(2.8)
                .with_color(rgb(p.brass_hi))
        },
    );
}

pub(super) fn handle(frame: &mut Frame, pos: Point, active: bool, hover: bool, p: DesignPalette) {
    let r = if active || hover { 7.5 } else { 5.8 };
    if hover || active {
        frame.fill(&Path::circle(pos, 12.5), rgba(p.brass_hi, 0.16));
    }
    frame.fill(
        &Path::circle(pos, r),
        rgb(if active { p.brass_hi } else { p.panel }),
    );
    frame.stroke(
        &Path::circle(pos, r),
        Stroke::default()
            .with_width(2.2)
            .with_color(rgb(p.brass_hi)),
    );
    if active {
        frame.fill(&Path::circle(pos, 2.4), rgb(p.panel));
    }
}

pub(super) fn target(frame: &mut Frame, pos: Point, plot: Rectangle, p: DesignPalette) {
    let mut y = pos.y + 7.0;
    while y < plot.y + plot.height {
        line(
            frame,
            Point::new(pos.x, y),
            Point::new(pos.x, (y + 4.0).min(plot.y + plot.height)),
            rgba(p.hot, 0.8),
            1.4,
        );
        y += 7.0;
    }
    frame.fill(&Path::circle(pos, 7.2), rgb(p.panel));
    let marker = if p.is_light { 0xd83913 } else { crate::chapters::wind_colors(true).1 };
    frame.fill(&Path::circle(pos, 5.5), rgb(marker));
}
