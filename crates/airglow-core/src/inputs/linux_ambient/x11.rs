//! Native X11 only. The server scales to 192x108, keeping full desktop frames out of the app.
use super::{PixelLayout, Region, SUBSAMPLES, WAYLAND_ERROR, local_display, select_region};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictOp, Transform};
use x11rb::protocol::xproto::{
    ConnectionExt as _, ImageFormat, ImageOrder, SubwindowMode, VisualClass,
};
use x11rb::rust_connection::RustConnection;

pub(crate) struct ScreenCaptureSession(Option<Desktop>);

impl ScreenCaptureSession {
    pub(crate) fn new() -> Self {
        Self(None)
    }

    pub(crate) fn close(&mut self) {
        // X cleans up pictures and pixmaps belonging to this connection on disconnect.
        self.0 = None;
    }

    pub(crate) fn capture_into(
        &mut self,
        display: u8,
        width: usize,
        height: usize,
        out: &mut Vec<[f32; 3]>,
    ) -> Result<(), String> {
        let captured = (|| -> Result<()> {
            if self.0.is_none() {
                let present = |name| std::env::var_os(name).is_some_and(|s| !s.is_empty());
                let address = local_display(
                    std::env::var("DISPLAY").ok().as_deref(),
                    std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
                    present("WAYLAND_DISPLAY"),
                    present("WAYLAND_SOCKET"),
                )
                .map_err(anyhow::Error::msg)?;
                self.0 = Some(Desktop::open(&address)?);
            }
            self.0
                .as_mut()
                .context("X11 connection lost")?
                .sample(display, width, height, out)
        })();
        captured.map_err(|error| {
            self.close();
            format!("{error:#}")
        })
    }
}

struct Desktop {
    conn: RustConnection,
    root: u32,
    source: u32,
    destination: u32,
    pixmap: u32,
    layout: PixelLayout,
    monitors_supported: bool,
    selection: Option<(u8, Instant)>,
}

const WIDTH: u16 = (crate::inputs::SCREEN_W * SUBSAMPLES) as u16;
const HEIGHT: u16 = (crate::inputs::SCREEN_H * SUBSAMPLES) as u16;

impl Desktop {
    fn open(address: &str) -> Result<Self> {
        let (conn, screen_index) = RustConnection::connect(Some(address))
            .context("Cannot connect to the local X11 display")?;
        ensure!(
            !conn.query_extension(b"XWAYLAND")?.reply()?.present,
            WAYLAND_ERROR
        );
        let randr = conn
            .randr_query_version(1, 5)
            .context("This display needs RandR 1.3 or later")?
            .reply()?;
        ensure!(
            (randr.major_version, randr.minor_version) >= (1, 3),
            "RandR 1.3 is required"
        );
        let render = conn
            .render_query_version(0, 11)
            .context("X11 Render is unavailable")?
            .reply()?;
        ensure!(
            (render.major_version, render.minor_version) >= (0, 6),
            "X11 Render 0.6 is required"
        );
        let setup = conn.setup();
        let screen = setup.roots.get(screen_index).context("No X11 screen")?;
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|v| v.visual_id == screen.root_visual && v.class == VisualClass::TRUE_COLOR)
            .context("A TrueColor desktop is required")?;
        let format = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth)
            .context("No compatible pixmap format")?;
        let layout = PixelLayout::new(
            format.bits_per_pixel,
            format.scanline_pad,
            setup.image_byte_order == ImageOrder::MSB_FIRST,
            [visual.red_mask, visual.green_mask, visual.blue_mask],
        )
        .context("Unsupported X11 pixel layout")?;
        let pictures = conn.render_query_pict_formats()?.reply()?;
        let picture = pictures
            .screens
            .get(screen_index)
            .context("Missing X11 Render screen")?
            .depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual == screen.root_visual)
            .context("No X11 Render format for the desktop")?;
        let source = conn.generate_id()?;
        let destination = conn.generate_id()?;
        let pixmap = conn.generate_id()?;
        conn.create_pixmap(screen.root_depth, pixmap, root, WIDTH, HEIGHT)?
            .check()?;
        conn.render_create_picture(
            source,
            root,
            picture.format,
            &CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS),
        )?
        .check()?;
        conn.render_create_picture(
            destination,
            pixmap,
            picture.format,
            &CreatePictureAux::new(),
        )?
        .check()?;
        conn.render_set_picture_filter(source, b"bilinear", &[])?
            .check()?;
        Ok(Self {
            conn,
            root,
            source,
            destination,
            pixmap,
            layout,
            monitors_supported: (randr.major_version, randr.minor_version) >= (1, 5),
            selection: None,
        })
    }

    fn set_region(&mut self, display: u8) -> Result<()> {
        let conn = &self.conn;
        let geometry = conn.get_geometry(self.root)?.reply()?;
        let desktop = Region {
            x: 0,
            y: 0,
            width: geometry.width,
            height: geometry.height,
        };
        let resources = conn
            .randr_get_screen_resources_current(self.root)?
            .reply()?;
        // Older Xwayland servers lack the XWAYLAND extension. Check output names before the
        // first composite, including when a launcher stripped the user's Wayland variables.
        for &id in &resources.outputs {
            let output = conn
                .randr_get_output_info(id, resources.config_timestamp)?
                .reply()?;
            ensure!(
                !output.name.to_ascii_uppercase().starts_with(b"XWAYLAND"),
                WAYLAND_ERROR
            );
        }
        let mut displays = Vec::new();
        if self.monitors_supported {
            let monitors = conn.randr_get_monitors(self.root, true)?.reply()?;
            for monitor in monitors.monitors {
                displays.push((
                    monitor.primary,
                    Region {
                        x: monitor.x.try_into()?,
                        y: monitor.y.try_into()?,
                        width: monitor.width,
                        height: monitor.height,
                    },
                ));
            }
        } else {
            let primary = conn.randr_get_output_primary(self.root)?.reply()?.output;
            for &id in &resources.crtcs {
                let crtc = conn
                    .randr_get_crtc_info(id, resources.config_timestamp)?
                    .reply()?;
                if crtc.mode != 0 && !crtc.outputs.is_empty() {
                    displays.push((
                        crtc.outputs.contains(&primary),
                        Region {
                            x: crtc.x.try_into()?,
                            y: crtc.y.try_into()?,
                            width: crtc.width,
                            height: crtc.height,
                        },
                    ));
                }
            }
        }
        let rect =
            select_region(desktop, &mut displays, display).context("Invalid display dimensions")?;
        let ratio = |src: u16, dst: u16| (i32::from(src) * 65536) / i32::from(dst);
        let transform = Transform {
            matrix11: ratio(rect.width, WIDTH),
            matrix13: i32::from(rect.x) << 16,
            matrix22: ratio(rect.height, HEIGHT),
            matrix23: i32::from(rect.y) << 16,
            matrix33: 1 << 16,
            matrix12: 0,
            matrix21: 0,
            matrix31: 0,
            matrix32: 0,
        };
        conn.render_set_picture_transform(self.source, transform)?
            .check()?;
        self.selection = Some((display, Instant::now()));
        Ok(())
    }

    fn sample(
        &mut self,
        display: u8,
        width: usize,
        height: usize,
        out: &mut Vec<[f32; 3]>,
    ) -> Result<()> {
        if self
            .selection
            .is_none_or(|(id, at)| id != display || at.elapsed() >= Duration::from_secs(2))
        {
            self.set_region(display)?;
        }
        let composite = self.conn.render_composite(
            PictOp::SRC,
            self.source,
            x11rb::NONE,
            self.destination,
            0,
            0,
            0,
            0,
            0,
            0,
            WIDTH,
            HEIGHT,
        )?;
        let image = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.pixmap,
                0,
                0,
                WIDTH,
                HEIGHT,
                u32::MAX,
            )?
            .reply()?;
        composite.check()?;
        ensure!(
            self.layout.decode(&image.data, width, height, out),
            "Incomplete X11 image"
        );
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a dedicated Xvfb display with a known solid background"]
fn isolated_solid_display() {
    let rgb = std::env::var("AIRGLOW_TEST_X11_RGB").expect("set the synthetic Xvfb color");
    assert_eq!(rgb.len(), 6);
    let rgb = u32::from_str_radix(&rgb, 16).unwrap().to_be_bytes();
    let mut session = ScreenCaptureSession::new();
    let mut grid = Vec::new();
    for display in [0, 1, 99] {
        session
            .capture_into(
                display,
                crate::inputs::SCREEN_W,
                crate::inputs::SCREEN_H,
                &mut grid,
            )
            .unwrap();
        assert_eq!(
            grid.len(),
            crate::inputs::SCREEN_W * crate::inputs::SCREEN_H
        );
        for pixel in &grid {
            for (&component, &target) in pixel.iter().zip(&rgb[1..]) {
                assert!(
                    (component * 255.0 - f32::from(target)).abs() <= 2.0,
                    "{pixel:?}"
                );
            }
        }
    }
}
