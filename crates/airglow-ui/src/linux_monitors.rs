//! Linux launch geometry. X11 replies are advisory and may be absent, even on a
//! healthy desktop. Wayland placement belongs to the compositor, not Xwayland.
use crate::platform::MonitorWorkArea;
use std::env;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::{
    randr::ConnectionExt as _,
    xproto::{AtomEnum, ConnectionExt as _, Window},
};

/// Avoid remote X connections and never let a stalled server hold up startup.
/// A pending query also suppresses additional workers on restore/reopen.
pub fn query_monitors() -> Vec<MonitorWorkArea> {
    let display = env::var("DISPLAY").unwrap_or_default();
    let Some(display) = local_display(
        &display,
        &env::var("XDG_SESSION_TYPE").unwrap_or_default(),
        ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .into_iter()
            .any(|k| env::var_os(k).is_some_and(|s| !s.is_empty())),
    ) else {
        return Vec::new();
    };
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Vec::new();
    }
    let (send, receive) = mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("airglow-monitors".into())
        .spawn(move || {
            let result = read_x11(&display).unwrap_or_default();
            BUSY.store(false, Ordering::Release);
            let _ = send.send(result);
        })
        .is_err()
    {
        BUSY.store(false, Ordering::Release);
        return Vec::new();
    }
    receive
        .recv_timeout(Duration::from_millis(150))
        .unwrap_or_default()
}

fn local_display(display: &str, session: &str, wayland: bool) -> Option<String> {
    if wayland || session.eq_ignore_ascii_case("wayland") {
        return None;
    }
    let (host, number) = display.split_once(':')?;
    if !matches!(host, "" | "unix" | "unix/" | "local/") {
        return None;
    }
    let (display, screen) = number.split_once('.').unwrap_or((number, "0"));
    let valid = |v: &str| v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u16>().is_ok();
    (valid(display) && valid(screen)).then(|| format!(":{number}"))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn new(left: i32, top: i32, width: u32, height: u32) -> Option<Self> {
        let right = left.checked_add(i32::try_from(width).ok()?)?;
        let bottom = top.checked_add(i32::try_from(height).ok()?)?;
        (width > 0 && height > 0).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        (left < right && top < bottom).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }
}

#[derive(Clone, Copy)]
struct Output {
    rect: Rect,
    mm: (u32, u32),
    primary: bool,
}

fn read_x11(display: &str) -> Option<Vec<MonitorWorkArea>> {
    let (conn, index) = x11rb::connect(Some(display)).ok()?;
    let screen = conn.setup().roots.get(index)?;
    let root = screen.root;
    let mut outputs = active_outputs(&conn, root).unwrap_or_default();
    if outputs.is_empty() {
        outputs.push(Output {
            rect: Rect::new(
                0,
                0,
                screen.width_in_pixels.into(),
                screen.height_in_pixels.into(),
            )?,
            mm: (
                screen.width_in_millimeters.into(),
                screen.height_in_millimeters.into(),
            ),
            primary: true,
        });
    }
    let scale = configured_scale(
        &env::var("WINIT_X11_SCALE_FACTOR").unwrap_or_default(),
        xft_dpi(&conn, root),
    );
    Some(work_areas(outputs, desktop_area(&conn, root), scale))
}

fn active_outputs(conn: &impl Connection, root: Window) -> Option<Vec<Output>> {
    let v = conn.randr_query_version(1, 5).ok()?.reply().ok()?;
    let version = (v.major_version, v.minor_version);
    if version >= (1, 5)
        && let Some(reply) = conn
            .randr_get_monitors(root, true)
            .ok()
            .and_then(|c| c.reply().ok())
    {
        let outputs: Vec<_> = reply
            .monitors
            .into_iter()
            .filter_map(|m| {
                Some(Output {
                    rect: Rect::new(m.x.into(), m.y.into(), m.width.into(), m.height.into())?,
                    mm: (m.width_in_millimeters, m.height_in_millimeters),
                    primary: m.primary,
                })
            })
            .collect();
        if !outputs.is_empty() {
            return Some(outputs);
        }
    }
    // Older servers offer active CRTCs instead of logical monitors.
    if version < (1, 3) {
        return None;
    }
    let primary = conn
        .randr_get_output_primary(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.output);
    let resources = conn
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    let at = resources.config_timestamp;
    Some(
        resources
            .crtcs
            .into_iter()
            .filter_map(|id| {
                let c = conn.randr_get_crtc_info(id, at).ok()?.reply().ok()?;
                let rect = Rect::new(c.x.into(), c.y.into(), c.width.into(), c.height.into())?;
                let output = *c.outputs.first()?;
                let mm = conn
                    .randr_get_output_info(output, at)
                    .ok()
                    .and_then(|r| r.reply().ok())
                    .map_or((0, 0), |info| (info.mm_width, info.mm_height));
                Some(Output {
                    rect,
                    mm,
                    primary: primary.is_some_and(|p| c.outputs.contains(&p)),
                })
            })
            .collect(),
    )
}

/// EWMH stores four CARDINALs per virtual desktop, in root coordinates.
fn desktop_area(conn: &impl Connection, root: Window) -> Option<Rect> {
    let property = |name: &[u8], offset, len| {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        if atom == x11rb::NONE {
            return None;
        }
        conn.get_property(false, root, atom, AtomEnum::CARDINAL, offset, len)
            .ok()?
            .reply()
            .ok()
    };
    let desktop = property(b"_NET_CURRENT_DESKTOP", 0, 1)
        .and_then(|p| p.value32()?.next())
        .unwrap_or(0);
    let work = property(b"_NET_WORKAREA", desktop.checked_mul(4)?, 4)?;
    let mut values = work.value32()?;
    Rect::new(
        values.next()? as i32,
        values.next()? as i32,
        values.next()?,
        values.next()?,
    )
}

fn xft_dpi(conn: &impl Connection, root: Window) -> Option<f32> {
    let resource = conn
        .get_property(
            false,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            0,
            16384,
        )
        .ok()?
        .reply()
        .ok()?;
    String::from_utf8_lossy(&resource.value)
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case("Xft.dpi")
                .then(|| value.trim().parse().ok())?
        })
}

fn configured_scale(winit: &str, dpi: Option<f32>) -> Option<f32> {
    if winit.eq_ignore_ascii_case("randr") {
        return None;
    }
    winit
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .or_else(|| dpi.filter(|v| v.is_finite() && *v > 0.0).map(|v| v / 96.0))
        .map(|s| s.clamp(0.5, 4.0))
}

impl Output {
    /// Use the same 1/12-step quantization as winit's XRandR backend. Calculate
    /// density before clipping panels, with a safe default for bogus EDID data.
    fn scale(self) -> f32 {
        let w = f64::from(self.rect.right - self.rect.left);
        let h = f64::from(self.rect.bottom - self.rect.top);
        let area = f64::from(self.mm.0) * f64::from(self.mm.1);
        if area == 0.0 {
            return 1.0;
        }
        let factor = ((w * h / area).sqrt() * (12.0 * 25.4 / 96.0)).round() / 12.0;
        if factor > 20.0 {
            1.0
        } else {
            factor.clamp(1.0, 4.0) as f32
        }
    }
}

fn work_areas(
    outputs: Vec<Output>,
    work: Option<Rect>,
    scale: Option<f32>,
) -> Vec<MonitorWorkArea> {
    // Prefer the primary output when two mirrored connectors share a rectangle.
    let primary = outputs
        .iter()
        .position(|o| o.primary)
        .or_else(|| {
            outputs.iter().position(|o| {
                o.rect.left <= 0 && o.rect.top <= 0 && o.rect.right > 0 && o.rect.bottom > 0
            })
        })
        .unwrap_or(0);
    let mut areas: Vec<MonitorWorkArea> = Vec::new();
    for (i, output) in outputs.into_iter().enumerate() {
        let r = work
            .and_then(|w| output.rect.intersect(w))
            .unwrap_or(output.rect);
        let monitor = MonitorWorkArea {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
            scale_factor: scale.unwrap_or_else(|| output.scale()),
            is_primary: i == primary,
        };
        if let Some(existing) = areas
            .iter_mut()
            .find(|m| (m.left, m.top, m.right, m.bottom) == (r.left, r.top, r.right, r.bottom))
        {
            if monitor.is_primary {
                *existing = monitor;
            }
        } else {
            areas.push(monitor);
        }
    }
    areas
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::resolve_window_rect;

    #[test]
    fn skips_wayland_remote_and_malformed_displays() {
        for display in [":0", ":2.1", "unix:2", "unix/:3.0", "local/:17"] {
            assert!(local_display(display, "x11", false).is_some());
            assert!(local_display(display, "Wayland", false).is_none());
            assert!(local_display(display, "", true).is_none());
        }
        for display in [
            "",
            ":",
            ":1.",
            ":-2",
            ":9.0.0",
            "host:0",
            "localhost:10.0",
            "tcp/:1",
        ] {
            assert!(local_display(display, "", false).is_none());
        }
    }

    #[test]
    fn small_primary_and_offset_monitor_use_usable_pixels() {
        let primary = Output {
            rect: Rect::new(0, 0, 1024, 600).unwrap(),
            primary: true,
            mm: (0, 0),
        };
        let left = Output {
            rect: Rect::new(-1440, 80, 1440, 900).unwrap(),
            primary: false,
            mm: (0, 0),
        };
        let work = Rect::new(-1440, 32, 2464, 900);
        let areas = work_areas(vec![left, primary], work, None);
        assert_eq!(
            (areas[0].left, areas[0].top, areas[0].bottom),
            (-1440, 80, 932)
        );
        assert_eq!((areas[1].top, areas[1].height()), (32, 568));
        let (size, _, dpi) = resolve_window_rect(None, (1440.0, 900.0), &areas);
        assert_eq!((size, dpi), ((996.0, 512.0), 1.0));
    }

    #[test]
    fn malformed_or_stale_workarea_does_not_remove_displays() {
        assert!(Rect::new(i32::MAX, 0, 2, 1).is_none());
        assert!(Rect::new(0, 0, 1, u32::MAX).is_none());
        assert!(Rect::new(0, 0, 0, 600).is_none());
        let m = Output {
            rect: Rect::new(0, 0, 1920, 1080).unwrap(),
            primary: false,
            mm: (0, 0),
        };
        let clone = Output {
            primary: true,
            mm: (254, 143),
            ..m
        };
        let areas = work_areas(vec![m, clone], Rect::new(-500, 0, 500, 1024), None);
        assert_eq!(areas.len(), 1);
        assert!(areas[0].is_primary);
        assert_eq!((areas[0].width(), areas[0].scale_factor), (1920, 2.0));
    }

    #[test]
    fn honors_explicit_winit_scale_before_font_dpi_or_physical_size() {
        assert_eq!(configured_scale("1.25", Some(192.0)), Some(1.25));
        assert_eq!(configured_scale("", Some(144.0)), Some(1.5));
        assert_eq!(configured_scale("RaNdR", Some(144.0)), None);
        assert_eq!(configured_scale("NaN", Some(0.0)), None);
        let o = Output {
            rect: Rect::new(0, 0, 2560, 1600).unwrap(),
            primary: false,
            mm: (1, 1),
        };
        assert_eq!(o.scale(), 1.0);
        let areas = work_areas(vec![o], None, Some(1.5));
        assert!(areas[0].is_primary);
        assert_eq!(areas[0].safe_scale(), 1.5);
    }
}
