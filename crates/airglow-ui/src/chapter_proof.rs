//! Offline native acceptance captures. Runs only in a separate test process.
use super::*;
use airglow_core::{
    config::{ConfigStore, MotionPref},
    engine,
};
use iced::advanced::{
    clipboard, graphics, mouse,
    renderer::{self, Headless},
};
use iced_runtime::{UserInterface, user_interface::Cache};
use std::path::PathBuf;

#[path = "chapter_journey.rs"]
mod journey;

#[path = "chapter_film.rs"]
mod film;

fn test_app() -> AirglowApp {
    let dir = engine::active_profile_dir();
    assert!(engine::preview_mode() && engine::hardware_output_disabled());
    let root = PathBuf::from(std::env::var_os("CHAPTER_TEST_PROFILE").expect("isolated temp root"));
    assert!(dir.starts_with(root) && dir.ends_with("Preview"));
    let mut app = AirglowApp::new_headless(EngineHandle::start());
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(40));
        app.apply_engine_snapshot();
        if app.snapshot.sensors.cpu_temp.is_some()
            && !app.snapshot.fan_rpms.is_empty()
            && !app.snapshot.frames.is_empty()
        {
            break;
        }
    }
    assert!(app.snapshot.config.settings.demo_mode);
    assert!(!app.snapshot.config.settings.ipc_enabled);
    assert!(app.snapshot.fan_rpm_source == engine::FanRpmSource::Demo);
    println!(
        "Simulated CPU {:?} GPU {:?} RPM {:?} curve {:?} {}% sensors {}",
        app.snapshot.sensors.cpu_temp,
        app.snapshot.sensors.gpu_temp,
        app.snapshot.fan_rpms,
        app.snapshot.fan_temp,
        app.snapshot.fan_duty,
        app.snapshot.sensors.readings.len()
    );
    app.motion.set_pref(MotionPref::Off);
    app
}

fn new_renderer() -> iced::Renderer {
    let mut fonts = graphics::text::font_system().write().unwrap();
    for data in [
        include_bytes!("../assets/fonts/Geist-Light.ttf").as_slice(),
        include_bytes!("../assets/fonts/Geist-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/Geist-Medium.ttf").as_slice(),
        include_bytes!("../assets/fonts/Geist-SemiBold.ttf").as_slice(),
        include_bytes!("../assets/fonts/Geist-Bold.ttf").as_slice(),
        include_bytes!("../assets/fonts/GeistMono-Regular.ttf").as_slice(),
    ] {
        fonts.load_font(std::borrow::Cow::Borrowed(data));
    }
    drop(fonts);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(<iced::Renderer as Headless>::new(
            theme::ui_font(DesignId::Chapters),
            iced::Pixels(16.0),
            Some("tiny-skia"),
        ))
        .unwrap()
}

fn paint(
    app: &AirglowApp,
    renderer: &mut iced::Renderer,
    cache: Cache,
    cursor: mouse::Cursor,
    scale: f32,
) -> (Cache, Size<u32>, Vec<u8>) {
    let id = app.main_window.unwrap();
    let theme = app.theme(id).unwrap();
    let view = app.view(id);
    let mut ui = UserInterface::build(view, app.window_size, cache, renderer);
    let _ = ui.update(
        &[Event::Window(
            window::Event::RedrawRequested(Instant::now()),
        )],
        cursor,
        renderer,
        &mut clipboard::Null,
        &mut Vec::new(),
    );
    ui.draw(
        renderer,
        &theme,
        &renderer::Style {
            text_color: theme.palette().text,
        },
        cursor,
    );
    let size = Size::new(
        (app.window_size.width * scale).round() as u32,
        (app.window_size.height * scale).round() as u32,
    );
    let rgba = renderer.screenshot(size, scale, theme.palette().background);
    (ui.into_cache(), size, rgba)
}

fn png(path: &std::path::Path, size: Size<u32>, rgba: &[u8]) {
    use ::image::ImageEncoder;
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    ::image::codecs::png::PngEncoder::new(file)
        .write_image(
            rgba,
            size.width,
            size.height,
            ::image::ExtendedColorType::Rgba8,
        )
        .unwrap();
}

// Run a complete Iced operation, including the follow-up step used by Tab
// traversal and the scroll to the selected channel after a layout change.
fn operate(
    ui: &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    mut operation: impl iced::advanced::widget::Operation,
) {
    use iced::advanced::widget::operation::Outcome;
    ui.operate(renderer, &mut operation);
    let mut result = operation.finish();
    while let Outcome::Chain(mut next) = result {
        ui.operate(renderer, &mut next);
        result = next.finish();
    }
}

fn keyboard_channel(app: &AirglowApp, r: &mut iced::Renderer, index: usize) -> (Cache, Message) {
    use iced::advanced::widget::{Id, operation::focusable};
    use iced::keyboard::{
        self,
        key::{Code, Named, Physical},
    };
    let mut ui = UserInterface::build(
        app.view(app.main_window.unwrap()),
        app.window_size,
        Cache::default(),
        r,
    );
    operate(&mut ui, r, focusable::focus(Id::new("rpm-front")));
    for _ in 0..index {
        operate(&mut ui, r, focusable::focus_next());
    }
    if index == 1 {
        operate(&mut ui, r, focusable::focus_next());
        operate(&mut ui, r, focusable::focus_previous());
    }
    let (named, code) = if index == 1 {
        (Named::Space, Code::Space)
    } else {
        (Named::Enter, Code::Enter)
    };
    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(named),
        modified_key: keyboard::Key::Named(named),
        physical_key: Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut out = vec![];
    let _ = ui.update(
        &[event],
        mouse::Cursor::Unavailable,
        r,
        &mut clipboard::Null,
        &mut out,
    );
    assert!(
        matches!(out.as_slice(), [Message::OpenFanChannel(i)] if *i == index),
        "{out:?}"
    );
    (ui.into_cache(), out.pop().unwrap())
}

fn revealed_channel(app: &AirglowApp, r: &mut iced::Renderer) -> Cache {
    use crate::chapters::channel::Reveal;
    let mut ui = UserInterface::build(
        app.view(app.main_window.unwrap()),
        app.window_size,
        Cache::default(),
        r,
    );
    operate(&mut ui, r, Reveal::default());
    let mut after = Reveal::default();
    ui.operate(r, &mut after);
    assert!(
        after.visible(),
        "channel {:?} clipped at {:?}",
        app.cooling.channel,
        app.window_size
    );
    ui.into_cache()
}

#[test]
#[ignore = "Run in a dedicated hardware-disabled process with an isolated preview folder"]
fn screens() {
    let root = PathBuf::from(std::env::var_os("CHAPTER_CAPTURES").unwrap());
    std::fs::create_dir_all(&root).unwrap();
    let mut app = test_app();
    let mut renderer = new_renderer();
    if std::env::var_os("CHAPTER_DARK").is_some() && !app.snapshot.config.appearance.chapters_dark {
        drop(app.update(Message::ToggleChaptersDark));
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(30));
            app.apply_engine_snapshot();
            if app.snapshot.config.appearance.chapters_dark {
                break;
            }
        }
        assert!(app.snapshot.config.appearance.chapters_dark);
    }
    let cases = std::env::var("CHAPTER_CASES").unwrap_or_else(|_| "overview:1440x900".into());
    let public = std::env::var_os("CHAPTER_GALLERY").is_some();
    let scale = std::env::var("CHAPTER_SCALE")
        .ok().and_then(|value| value.parse::<f32>().ok()).unwrap_or(1.0);
    assert!((1.0..=3.0).contains(&scale));
    if public && cases.contains("fans:") {
        // Fill a real 30-second history in Preview before photographing it.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(31) {
            std::thread::sleep(Duration::from_millis(100));
            app.apply_engine_snapshot();
        }
    }
    for item in cases.split(',') {
        let (kind, wh) = item.split_once(':').unwrap();
        let (w, h) = wh.split_once('x').unwrap();
        app.window_size = Size::new(w.parse().unwrap(), h.parse().unwrap());
        app.compact_window = false;
        app.theater_rig = false;
        app.palette_open = false;
        app.customize_open = false;
        app.edit_tiles_mode = false;
        app.add_tile_open = false;
        app.show_shortcuts = false;
        app.setup_guide = None;
        app.channel_setup = None;
        app.report = None;
        app.workspaces_bar_open = false;
        app.profile_menu_open = false;
        app.toast = None;
        drop(app.update(Message::SelectTab(
            parse_tab_name(kind).unwrap_or(Tab::Overview),
        )));
        app.settings_section = SettingsSection::Appearance;
        app.arrange_mode = false;
        app.engine_dead = false;
        app.review = None;
        app.palette_query.clear();
        let mut cursor = mouse::Cursor::Unavailable;
        if matches!(kind, "steady" | "temperature-hover") {
            for _ in 0..150 {
                app.apply_engine_snapshot();
                if app.snapshot.cpu_temp_history.len() >= 7 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(app.snapshot.cpu_temp_history.len() >= 2);
            if kind == "temperature-hover" {
                cursor = mouse::Cursor::Available(Point::new(387.0, 221.0));
            }
        }
        app.selected_zone = None;
        app.cooling.test_at(&mut app.snapshot, None);
        if kind == "desk" {
            use airglow_core::geometry::{LayoutEdit, PcPreset};
            assert!(app.send_engine(EngineCommand::EditLayout(LayoutEdit::Apply(PcPreset::DeskLeft))));
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(30));
                app.apply_engine_snapshot();
                if app.snapshot.config.pc_layout.is_some_and(|p| p.preset == PcPreset::DeskLeft) {
                    break;
                }
            }
            assert!(app.snapshot.config.pc_layout.is_some_and(|p| p.preset == PcPreset::DeskLeft));
        }
        if app.tab == Tab::Studio {
            for _ in 0..60 {
                std::thread::sleep(Duration::from_millis(20));
                app.apply_engine_snapshot();
                if !app.snapshot.studio_preview_frames.is_empty() {
                    break;
                }
            }
            assert!(!app.snapshot.studio_preview_frames.is_empty());
        }
        let backup = app.snapshot.clone();
        if public {
            // The Preview rig simulates temperatures, but the system monitor
            // can still report the host processor model and memory capacity.
            let sensors = Arc::make_mut(&mut app.snapshot.sensors);
            sensors.cpu_name = "Processor".into();
            sensors.ram_used_gb = None;
            sensors.ram_total_gb = None;
        }
        let original_motion = app.snapshot.config.appearance.motion;
        app.motion.set_pref(MotionPref::Off);
        app.toast = None;
        match kind {
            "compact" => app.compact_window = true,
            "theater" | "desk" => app.theater_rig = true,
            "guide" => app.setup_guide = Some(SetupGoal::Lighting),
            "palette" => app.palette_open = true,
            "shortcuts" => app.show_shortcuts = true,
            "profiles" => app.profile_menu_open = true,
            "workspaces" => app.workspaces_bar_open = true,
            "fahrenheit" => {
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .settings
                    .temp_unit = TempUnit::F
            }
            "density" => {
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .appearance
                    .compact_density = true
            }
            "fan-f" => {
                app.tab = Tab::Fans;
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .settings
                    .temp_unit = TempUnit::F;
            }
            "arrange" => {
                app.tab = Tab::Lighting;
                app.arrange_mode = true;
            }
            "recording" | "recording-hover" => {
                app.tab = Tab::Fans;
                app.snapshot.cooling_recording = true;
                app.snapshot.cooling_sample_count = 45;
                if kind == "recording-hover" {
                    cursor = mouse::Cursor::Available(Point::new(700.0, 758.0));
                }
            }
            "hot" => {
                app.tab = Tab::Fans;
                app.cooling.test_at(&mut app.snapshot, Some(97));
            }
            "quiet" => {
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .appearance
                    .spinning_fans = false;
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .appearance
                    .airflow_lines = false;
            }
            "accent" => {
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .appearance
                    .accent_override = Some([243, 250, 138])
            }
            "night" => {
                app.tab = Tab::Lighting;
                std::sync::Arc::make_mut(&mut app.snapshot.config)
                    .appearance
                    .accent_override = Some([15, 20, 51]);
            }
            "original" => {
                let id = std::sync::Arc::make_mut(&mut app.snapshot.config).overview_workspaces[1]
                    .id
                    .clone();
                std::sync::Arc::make_mut(&mut app.snapshot.config).switch_workspace(&id);
            }
            "zone" => {
                app.tab = Tab::Lighting;
                app.selected_zone = Some(app.snapshot.config.zones[1].id.clone());
            }
            "wire-hover" => {
                app.tab = Tab::Devices;
                cursor = mouse::Cursor::Available(Point::new(394.0, 132.0));
            }
            "empty" => {
                app.tab = Tab::Devices;
                Arc::make_mut(&mut app.snapshot.config).zones.clear();
            }
            "no-results" => {
                app.palette_open = true;
                app.palette_query = "absent entry".into();
            }
            "overlong" => {
                let c = Arc::make_mut(&mut app.snapshot.config);
                c.active_workspace_mut().name = "Long workspace name for wrap testing".into();
                c.presets[0].name = "Long custom preset name for wrap testing".into();
            }
            "disconnected" => {
                app.engine_dead = true;
                app.snapshot.fan_rpms.clear();
                app.snapshot.fan_temp = None;
                let s = Arc::make_mut(&mut app.snapshot.sensors);
                s.cpu_temp = None;
                s.gpu_temp = None;
            }
            "tuned" => {
                let c = Arc::make_mut(&mut app.snapshot.config);
                c.fan_curves
                    .insert(engine::TUNED_CURVE.into(), c.fan_curves["balanced"].clone());
            }
            "architectural" | "minimal" => {
                app.tab = Tab::Lighting;
                Arc::make_mut(&mut app.snapshot.config).appearance.rig_style = if kind == "minimal"
                {
                    RigStyle::Minimal
                } else {
                    RigStyle::Architectural
                };
            }
            "review" => {
                app.tab = Tab::Automations;
                let id = app.snapshot.config.automations[0].id.clone();
                drop(app.update(Message::DeleteAutomation(id)));
                assert!(app.reviewing_change());
            }
            "transition" => {
                app.tab = Tab::Lighting;
                app.motion.set_pref(MotionPref::Full);
                app.set_window_state_for_bench(true, false);
                app.motion
                    .navigated(0, 1, Instant::now() - Duration::from_millis(86));
            }
            "curve-hover" => cursor = mouse::Cursor::Available(Point::new(1112.0, 307.0)),
            "cooling-small" | "cooling-dark" | "cooling-edit" => {
                let c = Arc::make_mut(&mut app.snapshot.config);
                c.settings.design = DesignId::Darkroom;
                app.edit_tiles_mode = kind == "cooling-edit";
                if kind == "cooling-small" {
                    c.resize_overview_tile("temperatures-1", 1, 1);
                    c.resize_overview_tile("fan-curve-1", 1, 1);
                }
                app.sync_backdrop();
                app.sync_cached_ui_state();
            }
            "customize" => app.customize_open = true,
            "edit" => app.edit_tiles_mode = true,
            "catalog" => {
                app.edit_tiles_mode = true;
                app.add_tile_open = true
            }
            "report" => {
                app.tab = Tab::Devices;
                drop(app.update(Message::HardwareReport(report_ui::Action::Open)))
            }
            "channels" => {
                app.tab = Tab::Devices;
                drop(app.update(Message::ChannelSetup(channel_ui::Action::Open)))
            }
            _ => {
                if parse_tab_name(kind).is_none()
                    && let Some(section) = parse_settings_section(kind)
                {
                    app.tab = Tab::Settings;
                    app.settings_section = section;
                }
            }
        }
        let path = root.join(format!("{kind}-{wh}.png"));
        let cache = match kind {
            "focus" => keyboard_channel(&app, &mut renderer, 1).0,
            "front" | "radiator" | "rear" => {
                let i = match kind {
                    "front" => 0,
                    "radiator" => 1,
                    _ => 2,
                };
                let (_, message) = keyboard_channel(&app, &mut renderer, i);
                drop(app.update(message));
                revealed_channel(&app, &mut renderer)
            }
            _ => Cache::default(),
        };
        let (_, size, rgba) = paint(&app, &mut renderer, cache, cursor, scale);
        png(&path, size, &rgba);
        app.snapshot = backup;
        if kind.starts_with("cooling-") {
            app.sync_backdrop();
            app.sync_cached_ui_state();
        }
        app.motion.set_pref(original_motion);
        println!("Captured {kind} {wh}");
    }
    app.engine.shutdown();
}

#[test]
#[ignore = "Use an empty, isolated desktop profile with hardware output disabled"]
fn desktop() {
    let dir = engine::active_profile_dir();
    let root = PathBuf::from(std::env::var_os("CHAPTER_TEST_PROFILE").expect("isolated temp root"));
    let captures = PathBuf::from(std::env::var_os("CHAPTER_CAPTURES").unwrap());
    assert!(!engine::preview_mode() && engine::hardware_output_disabled());
    assert!(dir.starts_with(root) && !dir.exists());
    let mut cfg = airglow_core::config::AppConfig { auto_check_updates: false, ..Default::default() };
    cfg.settings.design = DesignId::Aurora;
    cfg.settings.lhm_url.clear();
    cfg.settings.global_hotkeys_enabled = false;
    cfg.settings.openrgb_enabled = false;
    cfg.settings.ipc_enabled = false;
    ConfigStore::new(dir).save(&cfg).unwrap();
    std::fs::create_dir_all(&captures).unwrap();
    let mut app = AirglowApp::new_headless(EngineHandle::start());
    let mut renderer = new_renderer();
    assert!(app.snapshot.config.active_workspace().cooling);
    assert!(!app.snapshot.config.settings.demo_mode);
    app.motion.set_pref(MotionPref::Off);
    // Mirror the Linux tray check on a 1280 × 800 display. Capture the
    // previous destinations too so a visible but stale window can be rejected.
    app.window_size = Size::new(1252.0, 744.0);
    for (name, action) in [
        ("overview", Message::SelectTab(Tab::Overview)),
        ("lighting", Message::SelectTab(Tab::Lighting)),
        ("arrange", Message::OpenPcLayout),
        ("guide", Message::OpenSetupGuide(SetupGoal::Lighting)),
    ] {
        drop(app.update(action));
        app.toast = None;
        assert_eq!(app.arrange_mode, name == "arrange");
        assert_eq!(app.setup_guide.is_some(), name == "guide");
        let (_, size, rgba) = paint(
            &app, &mut renderer, Cache::default(), mouse::Cursor::Unavailable, 1.0,
        );
        png(&captures.join(format!("tray-{name}.png")), size, &rgba);
    }
    drop(app.update(Message::SelectTab(Tab::Overview)));
    let mut capture = |app: &mut AirglowApp, view: &str, tab: Tab| {
        app.tab = tab;
        app.toast = None;
        app.setup_guide = None;
        for (w, h) in [(1440, 900), (1024, 600), (600, 720)] {
            app.window_size = Size::new(w as f32, h as f32);
            let (_, size, rgba) = paint(app, &mut renderer, Cache::default(), mouse::Cursor::Unavailable, 1.0);
            png(&captures.join(format!("{view}-{w}x{h}.png")), size, &rgba);
        }
    };
    capture(&mut app, "disconnected", Tab::Overview);
    // Work on a private display snapshot only, without sending any commands.
    let s = &mut app.snapshot;
    let sensors = Arc::make_mut(&mut s.sensors);
    sensors.lhm_connected = true;
    sensors.online = true;
    sensors.cpu_temp = Some(57.0);
    sensors.gpu_temp = Some(49.0);
    s.fan_temp = Some(57.0);
    s.fan_duty = 47;
    s.fan_rpms = vec![("CPU fan".into(), 945)];
    s.fan_rpm_source = engine::FanRpmSource::Motherboard;
    app.cooling.project(s);
    assert_eq!(views_system::curve_status(&app).marker(), None);
    capture(&mut app, "read-only", Tab::Overview);
    let s = &mut app.snapshot;
    s.fan_rpm_source = engine::FanRpmSource::Usb;
    s.fan_rpms = vec![
        ("Controller 1 · Pump".into(), 3220), ("Radiator".into(), 1040),
        ("Front intake".into(), 1080), ("Rear exhaust".into(), 950),
    ];
    app.cooling.project(s);
    app.cooling.test_at(s, Some(99));
    assert_eq!(s.fan_duty, 47);
    assert_eq!(views_system::curve_status(&app).marker(), Some(57.0));
    capture(&mut app, "usb", Tab::Overview);
    drop(app.update(Message::OpenFanChannel(0)));
    assert_eq!(app.cooling.channel, Some(0));
    capture(&mut app, "usb-fans", Tab::Fans);
    capture(&mut app, "usb-devices", Tab::Devices);
    capture(&mut app, "desktop-settings", Tab::Settings);
    Arc::make_mut(&mut app.snapshot.sensors).is_cached_fallback = true;
    app.cooling.project(&mut app.snapshot);
    assert!(app.cooling.channel.is_none());
    assert_eq!(views_system::curve_status(&app).marker(), None);
    capture(&mut app, "cached", Tab::Overview);
    app.engine.shutdown();
}

#[test]
#[ignore = "Run in a separate process with its own preview profile"]
fn all_designs() {
    let mut app = test_app();
    let mut r = new_renderer();
    app.window_size = Size::new(1280.0, 800.0);
    for design in DesignId::ALL {
        Arc::make_mut(&mut app.snapshot.config).settings.design = design;
        app.sync_backdrop();
        app.sync_firefly_assets();
        app.sync_cached_ui_state();
        app.cooling.project(&mut app.snapshot);
        for tab in Tab::ALL {
            app.tab = tab;
            let (_, size, rgba) = paint(
                &app,
                &mut r,
                Cache::default(),
                mouse::Cursor::Unavailable,
                1.0,
            );
            assert_eq!(rgba.len(), (size.width * size.height * 4) as usize);
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .step_by(97)
                    .any(|p| p != &rgba[0..4])
            );
            assert_eq!(app.tokens().design, design);
        }
        println!("{} rendered across seven tabs", design.label());
    }
    app.engine.shutdown();
}

/// Feed actual native pointer events through Iced's widget tree. These test
/// coordinates are logical pixels on the default preview surface at 1x.
fn gesture(app: &mut AirglowApp, renderer: &mut iced::Renderer, at: Point, end: Point) {
    let mut out = vec![];
    {
        let view = app.view(app.main_window.unwrap());
        let mut ui = UserInterface::build(view, app.window_size, Cache::default(), renderer);
        for (pt, action) in [
            (at, mouse::Event::CursorMoved { position: at }),
            (at, mouse::Event::ButtonPressed(mouse::Button::Left)),
            (end, mouse::Event::CursorMoved { position: end }),
            (end, mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            let _ = ui.update(
                &[Event::Mouse(action)],
                mouse::Cursor::Available(pt),
                renderer,
                &mut clipboard::Null,
                &mut out,
            );
        }
    }
    assert!(!out.is_empty(), "no signal at {at:?} → {end:?}");
    for msg in out {
        println!("  {at:?} → {end:?} {msg:?}");
        drop(app.update(msg));
    }
}

fn click(app: &mut AirglowApp, renderer: &mut iced::Renderer, x: f32, y: f32) {
    let p = Point::new(x, y);
    gesture(app, renderer, p, p);
}

#[test]
#[ignore = "Run alone in an isolated preview folder"]
fn cooling_tiles() {
    use airglow_core::config::OverviewTileKind::{FanCurve, Temperatures};
    let mut app = test_app();
    let mut renderer = new_renderer();
    app.window_size = Size::new(1440.0, 900.0);
    let original = app.snapshot.config.fan_curves.clone();
    click(&mut app, &mut renderer, 1350.0, 70.0);
    assert!(app.edit_tiles_mode);
    for kind in [FanCurve, Temperatures] {
        gesture(
            &mut app,
            &mut renderer,
            Point::new(1112.0, 340.0),
            Point::new(480.0, 340.0),
        );
        assert_eq!(app.snapshot.config.active_workspace().tiles[0].kind, kind);
    }
    assert_eq!(app.snapshot.config.fan_curves, original);
    assert_eq!(app.tab, Tab::Overview);
    // The handle sits at the shortened card's visible corner.
    gesture(
        &mut app,
        &mut renderer,
        Point::new(817.0, 474.0),
        Point::new(525.0, 315.0),
    );
    let resized = &app.snapshot.config.active_workspace().tiles[0];
    assert_eq!((resized.span, resized.rows), (1, 1));
    gesture(
        &mut app,
        &mut renderer,
        Point::new(525.0, 315.0),
        Point::new(817.0, 474.0),
    );
    let restored = &app.snapshot.config.active_workspace().tiles[0];
    assert_eq!((restored.span, restored.rows), (2, 2));
    // Both panels occupy the first slot in turn after the preceding removal.
    for kind in [Temperatures, FanCurve] {
        click(&mut app, &mut renderer, 798.0, 202.0);
        assert!(!app.snapshot.config.active_workspace().shows(&kind));
    }
    click(&mut app, &mut renderer, 990.0, 75.0);
    assert!(app.add_tile_open);
    for (x, kind) in [(592.0, Temperatures), (969.0, FanCurve)] {
        click(&mut app, &mut renderer, x, 400.0);
        assert_eq!(
            app.snapshot
                .config
                .active_workspace()
                .tiles
                .last()
                .unwrap()
                .kind,
            kind
        );
    }
    app.engine.shutdown();
}

#[test]
#[ignore = "Run alone in an isolated preview folder"]
fn interactions() {
    let mut app = test_app();
    let mut renderer = new_renderer();
    app.window_size = Size::new(1440.0, 900.0);
    assert_eq!(app.tab, Tab::Overview);
    assert_eq!(app.snapshot.effective_curve, "balanced");
    let start = app.snapshot.fan_rpms[0].1;
    let original = app.snapshot.config.fan_curves["balanced"].clone();
    gesture(
        &mut app,
        &mut renderer,
        Point::new(1112.0, 307.0),
        Point::new(1104.0, 284.0),
    );
    let changed = app.snapshot.config.fan_curves["balanced"].clone();
    assert_ne!(changed, original);
    assert!(app.snapshot.fan_rpms[0].1 > start);
    click(&mut app, &mut renderer, 882.0, 438.0);
    assert_eq!(app.snapshot.effective_curve, "silent");
    let quiet = app.snapshot.fan_rpms[0].1;
    click(&mut app, &mut renderer, 1038.0, 438.0);
    assert_eq!(app.snapshot.effective_curve, "performance");
    let fast = app.snapshot.fan_rpms[0].1;
    assert!(quiet < start && start < fast);
    println!("Front intake {quiet} / {start} / {fast} RPM");
    for (index, y) in [291.0, 334.0, 377.0].into_iter().enumerate() {
        click(&mut app, &mut renderer, 426.0, y);
        assert_eq!(app.tab, Tab::Fans);
        assert_eq!(app.cooling.channel, Some(index));
        drop(app.update(Message::SelectTab(Tab::Overview)));
        assert_eq!(app.cooling.channel, None);
    }
    for (w, h) in [
        (390, 370),
        (870, 650),
        (960, 590),
        (960, 648),
        (1280, 720),
        (1440, 900),
    ] {
        app.window_size = Size::new(w as f32, h as f32);
        for i in 0..3 {
            let (_, message) = keyboard_channel(&app, &mut renderer, i);
            drop(app.update(message));
            assert_eq!(app.cooling.channel, Some(i));
            let _ = revealed_channel(&app, &mut renderer);
            drop(app.update(Message::SelectTab(Tab::Overview)));
        }
        println!("Verified front, top and rear keyboard targets at {w}x{h}");
    }
    click(&mut app, &mut renderer, 1353.0, 136.0);
    assert_eq!(app.tab, Tab::Fans);
    assert_eq!(app.cooling.channel, None);
    let cpu = app.snapshot.sensors.cpu_temp;
    let gpu = app.snapshot.sensors.gpu_temp;
    gesture(
        &mut app,
        &mut renderer,
        Point::new(490.0, 666.0),
        Point::new(837.0, 666.0),
    );
    assert!(app.cooling.testing());
    assert!(app.snapshot.fan_temp.unwrap() >= 95.0);
    assert_eq!(app.snapshot.fan_duty, 100);
    assert_eq!(app.snapshot.fan_rpms[0].1, 1820);
    assert_eq!(app.snapshot.sensors.cpu_temp, cpu);
    assert_eq!(app.snapshot.sensors.gpu_temp, gpu);
    assert!(app.engine.rx.borrow().fan_temp.is_none());
    click(&mut app, &mut renderer, 830.0, 636.0);
    assert!(!app.cooling.testing());
    assert_eq!(app.snapshot.fan_rpms[0].1, fast);
    click(&mut app, &mut renderer, 665.0, 666.0);
    assert!(app.cooling.testing());
    for (tab, y) in [
        (Tab::Lighting, 240.0),
        (Tab::Studio, 275.0),
        (Tab::Automations, 387.0),
        (Tab::Devices, 464.0),
        (Tab::Settings, 498.0),
        (Tab::Overview, 205.0),
    ] {
        click(&mut app, &mut renderer, 90.0, y);
        assert_eq!(app.tab, tab);
        assert!(!app.cooling.testing());
    }
    click(&mut app, &mut renderer, 425.0, 70.0);
    assert!(app.workspaces_bar_open);
    drop(app.update(Message::ToggleWorkspacesBar));
    click(&mut app, &mut renderer, 1364.0, 69.0);
    assert!(app.edit_tiles_mode);
    drop(app.update(Message::ToggleEditTilesMode));
    click(&mut app, &mut renderer, 1190.0, 70.0);
    assert!(app.customize_open);
    drop(app.update(Message::ToggleCustomizeDrawer));
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(40));
        app.apply_engine_snapshot();
        if app.snapshot.effective_curve == "performance"
            && app.snapshot.config.fan_curves["balanced"] == changed
        {
            break;
        }
    }
    assert_eq!(app.snapshot.config.fan_curves["balanced"], changed);
    assert_eq!(app.snapshot.effective_curve, "performance");
    assert!(
        app.engine.rx.borrow().fan_temp.is_none(),
        "Preview-only input must never propagate into the control loop"
    );
    assert_eq!(app.snapshot.fan_rpm_source, engine::FanRpmSource::Demo);
    assert!(app.snapshot.lhm_channels.is_empty());
    assert!(app.snapshot.hid_devices.is_empty());
    assert!(app.snapshot.using_sample_zones);
    assert!(!app.snapshot.config.settings.ipc_enabled);
    assert!(engine::preview_mode() && engine::hardware_output_disabled());
    app.engine.shutdown();
}
