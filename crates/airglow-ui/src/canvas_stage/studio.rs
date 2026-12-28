//! LED points as photographed on black. Reuse the real stage topology and
//! per-diode colours, so the preview follows layout edits and zone overrides.
use super::*;

pub(super) fn suits(stage: &CaseStageCanvas<'_>, topo: &CachedStageTopo) -> bool {
    let p = stage.palette;
    stage.rig_style == RigStyle::Living
        && !stage.arrange_mode
        && (crate::chapters::is_wind(p) || matches!(p.ground, 0x100d0f | 0x0f1019))
        && stage.pc_layout.is_none()
        && !topo.zones.iter().any(|zone| zone.is_matrix)
}

pub(super) fn cabinet(
    frame: &mut Frame,
    stage: &CaseStageCanvas<'_>,
    topo: &CachedStageTopo,
    bounds: Rectangle,
    chassis: Rectangle,
    scale: f32,
    still: bool,
) {
    let base = rgb(0x0b090a);
    let at = Point::new(chassis.x, chassis.y);
    frame.fill_rectangle(Point::ORIGIN, bounds.size(), base);
    let case = Path::rounded_rectangle(at, chassis.size(), iced::border::Radius::from(10.0));
    let black = gradient::Linear::new(at, Point::new(at.x + chassis.width, at.y + chassis.height))
        .add_stop(0.0, rgb(0x1e1a19))
        .add_stop(0.55, rgb(0x0f0d0e))
        .add_stop(1.0, rgb(0x171414));
    frame.fill(&case, Fill::from(Gradient::Linear(black)));
    frame.stroke(
        &case,
        Stroke::default()
            .with_width(1.0)
            .with_color(rgba(0xffefd9, 0.19)),
    );
    // A soft contact shadow and four flush fasteners keep the scale of the
    // case legible without a grid or a second set of controls.
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let c = Point::new(
            at.x + 8.0 + x * (chassis.width - 16.0),
            at.y + 8.0 + y * (chassis.height - 16.0),
        );
        frame.fill(&Path::circle(c, 1.65), rgba(0xffe6c6, 0.32));
        frame.fill(&Path::circle(c, 0.85), rgb(0x100e0b));
    }
    for (zone, topology) in stage.frames.iter().zip(&topo.zones) {
        if !zone.enabled {
            continue;
        }
        for ring in &topology.fan_rings {
            let c = ring.center;
            let r = ring.r.max(4.0);
            let edge = Path::circle(c, r * 1.14);
            frame.fill(&edge, rgba(0x0c0a0a, 0.92));
            frame.stroke(
                &edge,
                Stroke::default()
                    .with_width(1.0)
                    .with_color(rgba(0xfde5c6, 0.23)),
            );
            frame.stroke(
                &ring.full_circle,
                Stroke::default()
                    .with_width((r * 0.095).max(1.0))
                    .with_color(rgba(0xf6d8b8, 0.09)),
            );
            if still {
                draw_fan_blades(frame, c, r * 0.91, 0.0, false, false, scale);
                frame.fill(&Path::circle(c, r * 0.3), rgb(0x191718));
            }
        }
        for chain in &topology.strip_chains {
            frame.stroke(
                &chain.line_path,
                Stroke::default()
                    .with_width(topology.led_r * 2.7)
                    .with_color(rgba(0xffe1b4, 0.10))
                    .with_line_cap(LineCap::Round),
            );
        }
        if !stage.animate_lighting {
            let dots = Path::new(|b| {
                for &pt in &topology.screen_pts {
                    b.circle(pt, topology.led_r * 0.76);
                }
            });
            frame.fill(&dots, rgb(0x494344));
        }
    }
}

pub(super) fn emit(frame: &mut Frame, topo: &CachedZoneTopo, colors: &[[u8; 3]], bloom: bool) {
    // At high densities the original renderer batches long runs into tubes.
    // The per-emitter path is deliberately capped for dense controllers.
    let pitch = topo
        .fan_rings
        .iter()
        .map(|ring| ring.r * std::f32::consts::TAU / ring.led_indices.len().max(1) as f32)
        .fold(f32::INFINITY, f32::min);
    let radius = (topo.led_r * 0.84).min(pitch * 0.24).clamp(1.45, 6.7);
    for (&pt, &c) in topo.screen_pts.iter().zip(colors) {
        let intensity = led_glow_level(c);
        if intensity < 0.002 {
            continue;
        }
        let r = radius * (0.65 + 0.35 * intensity);
        if bloom {
            fill_radial_bloom(frame, pt, r * 5.5, led_color(c, 1.0), 0.29 * intensity, 8);
            fill_radial_bloom(frame, pt, r * 2.7, led_color(c, 1.0), 0.46 * intensity, 5);
        }
        frame.fill(&Path::circle(pt, r), led_color(c, 1.0));
        frame.fill(
            &Path::circle(pt, r * 0.74),
            mix_color(led_color(c, 1.0), rgb(0xfffcf6), 0.77 * intensity),
        );
    }
}

pub(super) fn stream(frame: &mut Frame, path: &Path, pts: &[Point; 4], tint: Color, phase: f32) {
    let u = phase.rem_euclid(1.0);
    let v = 1.0 - u;
    let sample = |a: f32, b: f32, c: f32, d: f32| {
        v * v * v * a + 3.0 * v * v * u * b + 3.0 * v * u * u * c + u * u * u * d
    };
    let [a, b, c, d] = *pts;
    frame.stroke(
        path,
        Stroke::default()
            .with_width(0.95)
            .with_color(Color { a: 0.29, ..tint }),
    );
    frame.fill(
        &Path::circle(
            Point::new(sample(a.x, b.x, c.x, d.x), sample(a.y, b.y, c.y, d.y)),
            1.6,
        ),
        Color { a: 0.74, ..tint },
    );
}
