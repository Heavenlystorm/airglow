//! Procedural Airglow brand mark & dynamic live-tinted tray icon RGBA generator.

use std::sync::OnceLock;

static APP_ICON_64: OnceLock<Vec<u8>> = OnceLock::new();
static TRAY_LIT_OFFSETS_32: OnceLock<Box<[u16]>> = OnceLock::new();
static APP_WINDOW_ICON: OnceLock<Option<iced::window::Icon>> = OnceLock::new();

pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    if size == 64 {
        return APP_ICON_64
            .get_or_init(|| {
                render_mark(64, Some([18, 20, 24]), [236, 235, 230], [110, 240, 160])
            })
            .clone();
    }
    render_mark(size, Some([18, 20, 24]), [236, 235, 230], [110, 240, 160])
}

/// Cache the horizon mark for the desktop window and task switcher.
pub fn cached_app_window_icon() -> Option<iced::window::Icon> {
    APP_WINDOW_ICON
        .get_or_init(|| {
            let png = ::image::load_from_memory_with_format(
                include_bytes!("../assets/chapters/icon.png"),
                ::image::ImageFormat::Png,
            ).ok()?.to_rgba8();
            let (w, h) = png.dimensions();
            iced::window::icon::from_rgba(png.into_raw(), w, h).ok()
        })
        .clone()
}

pub fn tray_mark_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let tinted = tray_tint(rgb);
    if size == 32 {
        let offsets = TRAY_LIT_OFFSETS_32.get_or_init(build_lit_offsets_32);
        let mut out = vec![0u8; 32 * 32 * 4];
        let px_word = u32::from_ne_bytes([tinted[0], tinted[1], tinted[2], 255]);
        let ptr = out.as_mut_ptr();
        for &byte_off in offsets.iter() {
            // SAFETY: `byte_off` is `i * 4` with `i < 1024`, so `byte_off + 4 <= 4096 == out.len()`.
            unsafe {
                std::ptr::write_unaligned(ptr.add(byte_off as usize) as *mut u32, px_word);
            }
        }
        return out;
    }
    render_mark(size, None, tinted, tinted)
}

/// Precomputes byte offsets of lit pixels (`cls >= 2`) for the 32×32 tray brand mark.
fn build_lit_offsets_32() -> Box<[u16]> {
    let mask = build_mark_mask_32();
    let mut offsets = Vec::with_capacity(256);
    for (i, &cls) in mask.iter().enumerate() {
        if cls >= 2 {
            offsets.push((i * 4) as u16);
        }
    }
    offsets.into_boxed_slice()
}

/// Precomputes pixel classes for the 32×32 brand mark:
/// `0` = transparent, `1` = tile bg, `2` = planet/horizon body, `3` = airglow arc.
fn build_mark_mask_32() -> [u8; 32 * 32] {
    let mut mask = [0u8; 32 * 32];
    let size = 32u32;
    let s = size as f32;
    let cx = s * 0.5;
    let cy = s * 0.68;
    let r_glow = s * 0.34;
    let r_planet = s * 0.19;
    let stroke = (s * 0.075).max(1.5);
    let half_stroke = stroke * 0.5;
    let corner_r = s * 0.22;

    for y in 0..size {
        let py = y as f32 + 0.5;
        let dy = py - cy;
        let on_horizon_y = dy.abs() <= half_stroke;
        for x in 0..size {
            let px = x as f32 + 0.5;
            let mut cls = if inside_rounded_rect(px, py, s, s, corner_r) {
                1u8
            } else {
                0u8
            };
            let dx = px - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if (py <= cy && dist <= r_planet) || (on_horizon_y && px >= s * 0.12 && px <= s * 0.88) {
                cls = 2;
            }
            if (dist - r_glow).abs() <= half_stroke {
                let ang = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                if (195.0..=345.0).contains(&ang) {
                    cls = 3;
                }
            }
            mask[(y * size + x) as usize] = cls;
        }
    }
    mask
}

pub fn tray_tint(rgb: [u8; 3]) -> [u8; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    if peak <= 8 {
        return [140, 146, 154];
    }
    if peak < 170 {
        let scale = 170.0 / peak as f32;
        [
            (rgb[0] as f32 * scale).round().min(255.0) as u8,
            (rgb[1] as f32 * scale).round().min(255.0) as u8,
            (rgb[2] as f32 * scale).round().min(255.0) as u8,
        ]
    } else {
        rgb
    }
}

fn render_mark(size: u32, bg: Option<[u8; 3]>, body: [u8; 3], glow: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let cx = s * 0.5;
    let cy = s * 0.68;
    let r_glow = s * 0.34;
    let r_planet = s * 0.19;
    let stroke = (s * 0.075).max(1.5);
    let corner_r = s * 0.22;

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            let mut col = [0.0f32; 4];

            if let Some(bg_rgb) = bg {
                let in_tile = inside_rounded_rect(px, py, s, s, corner_r);
                if in_tile {
                    col = [bg_rgb[0] as f32, bg_rgb[1] as f32, bg_rgb[2] as f32, 255.0];
                }
            }

            let dx = px - cx;
            let dy = py - cy;
            let dist = (dx * dx + dy * dy).sqrt();

            // Planet half-disc above horizon
            if py <= cy && dist <= r_planet {
                col = [body[0] as f32, body[1] as f32, body[2] as f32, 255.0];
            }

            // Horizon line
            if (py - cy).abs() <= stroke * 0.5 && px >= s * 0.12 && px <= s * 0.88 {
                col = [body[0] as f32, body[1] as f32, body[2] as f32, 255.0];
            }

            // Airglow arc (195° to 345° in screen space, i.e. above horizon)
            if (dist - r_glow).abs() <= stroke * 0.5 {
                let ang = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                if (195.0..=345.0).contains(&ang) {
                    col = [glow[0] as f32, glow[1] as f32, glow[2] as f32, 255.0];
                }
            }

            let idx = ((y * size + x) * 4) as usize;
            out[idx] = col[0].round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = col[1].round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = col[2].round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = col[3].round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn inside_rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
    let rx = x.clamp(r, w - r);
    let ry = y.clamp(r, h - r);
    let dx = x - rx;
    let dy = y - ry;
    dx * dx + dy * dy <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_tint_lifts_dim_colors_and_preserves_bright_ones() {
        assert_eq!(tray_tint([0, 0, 0]), [140, 146, 154]);
        assert_eq!(tray_tint([200, 100, 50]), [200, 100, 50]);
        let lifted = tray_tint([0, 40, 80]);
        assert_eq!(lifted[2], 170);
    }

    #[test]
    fn app_icon_has_expected_rgba_length() {
        assert_eq!(app_icon_rgba(32).len(), 32 * 32 * 4);
    }

    #[test]
    fn cached_brand_marks_match_exact_rasterizer() {
        assert_eq!(
            app_icon_rgba(64),
            render_mark(64, Some([18, 20, 24]), [236, 235, 230], [110, 240, 160])
        );
        for rgb in [[0, 0, 0], [244, 143, 177], [0, 155, 222], [18, 40, 90]] {
            let tinted = tray_tint(rgb);
            assert_eq!(
                tray_mark_rgba(32, rgb),
                render_mark(32, None, tinted, tinted)
            );
        }
    }
}
