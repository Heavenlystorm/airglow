use super::*;

#[test]
fn catalog_picker_supports_model_and_parts_with_punctuation() {
    let part = catalog::component("corsair-ll120-rgb").unwrap();
    for q in ["LL 120", "ll120", "CO 9050072 ww", "corsair ll120", ""] {
        assert!(editor::part_matches(part, q), "{q}");
    }
    assert!(!editor::part_matches(part, "LL140"));
    assert!(!editor::part_matches(part, "!!!"));
}

use airglow_core::{engine::EngineHandle, openrgb::parse_controller_data};
use std::sync::Arc;

fn loaded(
    config: &airglow_core::config::AppConfig,
    session: u64,
    changed: bool,
    bridge: Bridge,
    change: Change,
) -> Inventory {
    let descriptor: &[u8] = if changed {
        include_bytes!("../../../airglow-core/src/openrgb/fixtures/node-pro-v5-12.bin")
    } else {
        include_bytes!("../../../airglow-core/src/openrgb/fixtures/node-pro-v5-0.bin")
    };
    let mut m = parse_controller_data(0, descriptor, 5).0;
    m.link.session_id = session;
    m.link.server_protocol = 6;
    Inventory::build(config, &[], &[m], bridge, change, false)
}

#[test]
fn blank_channel_cannot_write_without_an_explicit_count_and_wiring() {
    let config = Default::default();
    let inv = loaded(&config, 77, false, Bridge::Managed, Change::Idle);
    let channel = preferred(&inv).unwrap();
    assert!(channel.needs_setup());
    let mut d = Draft {
        target: channel.target.clone(),
        original_count: Some(0),
        profile: None,
        ring: false,
        leds: String::new(),
        units: "3".into(),
        mirrored: None,
        search: None,
        review: None,
        submitted: None,
        test_started: None,
        test_seen: false,
    };
    assert!(d.layout().is_err());
    d.set_part("corsair-ll120-rgb");
    assert!(d.layout().is_err());
    for (mirror, expected) in [(true, 16), (false, 48)] {
        d.mirrored = Some(mirror);
        assert!(d.command(&inv, Operation::Save).is_err());
        assert!(
            matches!(d.command(&inv,Operation::Resize),Ok(Command::Resize{count,confirmed:true,..}) if count==expected)
        );
    }
    let external = loaded(&config, 77, false, Bridge::External, Change::Idle);
    assert!(external.channels[0].needs_setup());
    assert!(d.command(&external, Operation::Resize).is_err());
    let reconnected = loaded(&config, 78, false, Bridge::Managed, Change::Idle);
    assert!(d.command(&reconnected, Operation::Resize).is_err());
    d.units = "32".into();
    assert!(d.command(&inv, Operation::Resize).is_err());
    for invalid in ["-3", "+4", "1.5", "03X", "12345", "١٢"] {
        assert!(number(invalid.to_owned()).is_err())
    }
}

#[test]
fn restoring_the_previous_count_is_bound_to_the_acknowledging_session() {
    let config = Default::default();
    let original = loaded(&config, 10, false, Bridge::Managed, Change::Idle);
    let id = original.channels[1].target.id.clone();
    let change = Change::Verified {
        id,
        count: 12,
        previous: 0,
        session: 11,
    };
    let now = loaded(&config, 11, true, Bridge::Managed, change.clone());
    let d = Draft {
        target: now.channels[1].target.clone(),
        original_count: Some(12),
        profile: None,
        ring: false,
        leds: "12".into(),
        units: "1".into(),
        mirrored: None,
        search: None,
        review: None,
        submitted: None,
        test_started: None,
        test_seen: false,
    };
    assert!(matches!(
        d.command(&now, Operation::RestoreCount),
        Ok(Command::Resize { count: 0, .. })
    ));
    for later in [
        loaded(&config, 12, true, Bridge::Managed, change.clone()),
        loaded(&config, 11, true, Bridge::External, change.clone()),
        loaded(&config, 11, false, Bridge::Managed, change.clone()),
    ] {
        assert_eq!(later.change, Change::Idle);
        assert!(d.command(&later, Operation::RestoreCount).is_err());
    }
}

fn isolated_ui() -> Option<AirglowApp> {
    use std::{env, fs, process};
    const CHILD: &str = "AIRGLOW_TEST_CHANNELS_PRIVATE";
    let Some(root) = env::var_os(CHILD) else {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("airglow-channels-{}-{nonce}", process::id()));
        fs::create_dir(&root).unwrap();
        let result = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "channel_ui::tests::editor_wiring_review_and_navigation_are_isolated",
                "--nocapture",
            ])
            .env(CHILD, &root)
            .env("XDG_CONFIG_HOME", root.join("Config"))
            .env("XDG_CACHE_HOME", root.join("Cache"))
            .env("APPDATA", root.join("Roaming"))
            .env("LOCALAPPDATA", root.join("Local"))
            .env("AIRGLOW_PREVIEW", "1")
            .env("AIRGLOW_NO_HARDWARE", "1")
            .output()
            .unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return None;
    };
    assert!(airglow_core::engine::hardware_output_disabled());
    let profile = airglow_core::engine::active_profile_dir();
    assert!(
        profile.starts_with(&root) && profile.ends_with("Preview"),
        "{profile:?}"
    );
    Some(AirglowApp::new_headless(EngineHandle::start()))
}

fn draft(app: &AirglowApp) -> &Draft {
    app.channel_setup.as_ref().unwrap().draft.as_ref().unwrap()
}

fn press(app: &mut AirglowApp, a: Action) {
    drop(app.update(message(a)));
}

#[tokio::test]
async fn editor_wiring_review_and_navigation_are_isolated() {
    use crate::{Tab, theme};
    use iced::{
        Pixels, Renderer, Size,
        advanced::{layout, renderer::Headless, widget::Tree},
    };
    fn bounds(node: &layout::Node, x: f32, width: f32) {
        let b = node.bounds();
        let start = x + b.x;
        assert!(
            start >= -1.0 && start + b.width <= width + 1.0,
            "{b:?} at {x} outside {width}"
        );
        for child in node.children() {
            bounds(child, start, width)
        }
    }
    let Some(mut app) = isolated_ui() else {
        return;
    };
    let tokens = app.tokens();
    let font = theme::ui_font(tokens.design);
    let mut renderer = Renderer::new(font, Pixels(14.0), Some("tiny-skia"))
        .await
        .unwrap();
    // Optional screenshots use exactly the widget tree under test. Only the
    // isolated Preview process can exercise this synthetic controller.
    let directory = std::env::var_os("AIRGLOW_TEST_CHANNEL_IMAGES").map(std::path::PathBuf::from);
    let mut render = |app: &mut AirglowApp, view_name: &str| {
        for (window, width, height) in [
            (565.0, 352.0, 480.0),
            (800.0, 570.0, 480.0),
            (840.0, 610.0, 500.0),
            (1024.0, 799.0, 608.0),
            (1360.0, 1135.0, 730.0),
        ] {
            app.window_size = Size::new(window, height);
            let area = Size::new(width, height);
            let mut element = view(app, tokens, font);
            let mut tree = Tree::new(element.as_widget());
            let root = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, area),
            );
            assert_eq!(root.size(), area);
            bounds(&root, 0.0, width);
            if let Some(dir) = directory.as_ref()
                && matches!(width as i32, 352 | 610 | 1135)
            {
                use iced::advanced::{mouse, renderer};
                let theme = theme::iced_theme_with_accent(
                    app.snapshot.config.settings.design,
                    app.effective_accent(),
                );
                let rect = iced::Rectangle::with_size(area);
                iced::advanced::Renderer::reset(&mut renderer, rect);
                let mut messages = Vec::new();
                element.as_widget_mut().update(
                    &mut tree,
                    &iced::Event::Window(iced::window::Event::RedrawRequested(Instant::now())),
                    layout::Layout::new(&root),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut iced::advanced::Shell::new(&mut messages),
                    &rect,
                );
                assert!(messages.is_empty());
                element.as_widget().draw(
                    &tree,
                    &mut renderer,
                    &theme,
                    &renderer::Style::default(),
                    layout::Layout::new(&root),
                    mouse::Cursor::Unavailable,
                    &rect,
                );
                let size = Size::new(width as u32, height as u32);
                let rgba = renderer.screenshot(size, 1.0, theme::rgb(tokens.appbar_left));
                assert_eq!(rgba.len(), size.width as usize * size.height as usize * 4);
                let name = dir.join(format!("fixture-{view_name}-{width}.png"));
                image::save_buffer(
                    name,
                    &rgba,
                    size.width,
                    size.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
    };
    app.snapshot.led_setup = Arc::new(Inventory::build(
        &app.snapshot.config,
        &[],
        &[],
        Bridge::Offline,
        Change::Idle,
        true,
    ));
    drop(app.update(Message::ShowChannelSetup));
    assert_eq!(app.tab, Tab::Devices);
    assert!(matches!(draft(&app).target.binding, Binding::Preview));
    render(&mut app, "preview");
    press(&mut app, Action::PickPart);
    render(&mut app, "picker");
    press(&mut app, Action::Profile("corsair-ll120-rgb"));
    press(&mut app, Action::Units("3".into()));
    assert!(draft(&app).layout().is_err());
    press(&mut app, Action::Mirror(true));
    assert_eq!(draft(&app).layout().unwrap().positions(), Ok(16));
    press(&mut app, Action::Review(Operation::Save));
    render(&mut app, "save");
    assert!(draft(&app).review.is_some());
    drop(app.update(Message::EscapePressed));
    assert!(draft(&app).review.is_none());
    press(&mut app, Action::Confirm);
    assert!(app.channel_setup.as_ref().unwrap().error.is_some());
    assert!(app.snapshot.config.accessories.is_empty());
    let empty = loaded(
        &app.snapshot.config,
        501,
        false,
        Bridge::Managed,
        Change::Idle,
    );
    let target = empty.channels[1].target.clone();
    app.snapshot.led_setup = Arc::new(empty);
    press(&mut app, Action::Back);
    assert!(app.channel_setup.is_none());
    press(&mut app, Action::OpenAt(target.clone()));
    assert_eq!(draft(&app).target, target);
    assert_eq!(
        for_sdk(&app.snapshot.led_setup, 0).unwrap().target,
        app.snapshot.led_setup.channels[0].target
    );
    assert!(for_sdk(&app.snapshot.led_setup, 1).is_none());
    render(&mut app, "empty");
    press(&mut app, Action::Outputs);
    assert!(app.channel_setup.as_ref().unwrap().outputs_open);
    render(&mut app, "outputs");
    press(&mut app, Action::Select(target.clone()));
    assert!(!app.channel_setup.as_ref().unwrap().outputs_open);
    press(&mut app, Action::Leds("12".into()));
    press(&mut app, Action::Review(Operation::Resize));
    assert!(draft(&app).review.is_some());
    render(&mut app, "resize");
    app.snapshot.led_setup = Arc::new(loaded(
        &app.snapshot.config,
        502,
        false,
        Bridge::Managed,
        Change::Idle,
    ));
    app.channel_setup.as_mut().unwrap().refresh(&app.snapshot);
    assert!(draft(&app).review.is_none());
    assert!(draft(&app).resolve(&app.snapshot.led_setup).is_err());
    press(&mut app, Action::NetworkHelp);
    render(&mut app, "network");
    press(&mut app, Action::Back);
    press(&mut app, Action::Back);
    assert!(app.channel_setup.is_none());
    press(&mut app, Action::OpenAt(target.clone()));
    assert!(
        app.channel_setup.is_none(),
        "a stale click cannot open another device"
    );
    app.snapshot.led_setup = Arc::new(loaded(
        &app.snapshot.config,
        503,
        false,
        Bridge::External,
        Change::Idle,
    ));
    let external = preferred(&app.snapshot.led_setup).unwrap().target.clone();
    press(&mut app, Action::OpenAt(external));
    assert!(
        draft(&app)
            .command(&app.snapshot.led_setup, Operation::Resize)
            .is_err()
    );
    render(&mut app, "external");
    let empty = loaded(
        &app.snapshot.config,
        504,
        false,
        Bridge::Managed,
        Change::Idle,
    );
    let header = empty.channels[1].target.clone();
    app.snapshot.led_setup = Arc::new(empty);
    press(&mut app, Action::Select(header.clone()));
    press(&mut app, Action::Profile("arctic-p12-pwm-pst-a-rgb"));
    press(&mut app, Action::Units("3".into()));
    press(&mut app, Action::Mirror(true));
    let before = draft(&app).layout().unwrap();
    assert_eq!(before.positions(), Ok(12));
    app.channel_setup
        .as_mut()
        .unwrap()
        .draft
        .as_mut()
        .unwrap()
        .submitted = Some((0, 12));
    let verified = Change::Verified {
        id: header.id.clone(),
        count: 12,
        previous: 0,
        session: 505,
    };
    app.snapshot.led_setup = Arc::new(loaded(
        &app.snapshot.config,
        505,
        true,
        Bridge::Managed,
        verified,
    ));
    app.channel_setup.as_mut().unwrap().refresh(&app.snapshot);
    assert_eq!(draft(&app).layout().unwrap(), before);
    assert_eq!(draft(&app).previous_count(&app.snapshot.led_setup), Some(0));
    render(&mut app, "verified");
    let mut zone = app.snapshot.config.zones[0].clone();
    zone.id = header.id.clone();
    before.apply_to(&mut zone).unwrap();
    Arc::make_mut(&mut app.snapshot.config).zones = vec![zone];
    app.snapshot.checking_leds = Some(header.id.clone());
    app.channel_setup
        .as_mut()
        .unwrap()
        .draft
        .as_mut()
        .unwrap()
        .test_started = Some(Instant::now());
    app.channel_setup.as_mut().unwrap().refresh(&app.snapshot);
    assert!(draft(&app).test_seen);
    app.snapshot.checking_leds = None;
    render(&mut app, "checked");
    press(&mut app, Action::Units("2".into()));
    assert!(!draft(&app).test_seen);

    // Reuse a synthetic channel without opening a device. A fixed native
    // count comes from the motherboard, even with an older saved layout.
    let mut board = Inventory::build(
        &app.snapshot.config, &[], &[], Bridge::Offline, Change::Idle, true,
    );
    let mut ch = board.channels.pop().unwrap();
    ch.target.id = "asus-19af-12345678/mainboard".into();
    ch.target.binding = Binding::Native { device_id: "asus-19af-12345678".into() };
    ch.output = "Onboard LEDs".into();
    ch.usb = Some((0x0b05, 0x19af));
    ch.mode = "Native USB".into();
    ch.controller = "ASUS Aura USB".into();
    ch.limit = 255;
    let mut zones = Vec::new();
    for i in 1..=3 {
        let mut header = ch.clone();
        header.target.id = format!("asus-aura/argb{i}");
        header.output = format!("ARGB {i}");
        let mut zone = app.snapshot.config.zones[0].clone();
        zone.id.clone_from(&header.target.id);
        zones.push(zone);
        board.channels.push(header);
    }
    Arc::make_mut(&mut app.snapshot.config).zones = zones;
    ch.configured = Some(1);
    ch.limit = 1;
    ch.backend_note = "These lights are built into the motherboard. Several LEDs may share one color.".into();
    let target = ch.target.clone();
    board.channels.push(ch);
    app.snapshot.led_setup = Arc::new(board);
    press(&mut app, Action::Select(target.clone()));
    assert_eq!(draft(&app).layout().unwrap().positions(), Ok(1));
    assert!(draft(&app).command(&app.snapshot.led_setup, Operation::Resize).is_err());
    assert!(draft(&app).command(&app.snapshot.led_setup, Operation::Save).is_err());
    render(&mut app, "onboard-available");
    press(&mut app, Action::Review(Operation::Include));
    assert!(draft(&app).review.is_some());
    render(&mut app, "onboard-confirm");
    press(&mut app, Action::Cancel);
    let mut onboard = app.snapshot.config.zones[0].clone();
    onboard.id.clone_from(&target.id);
    Arc::make_mut(&mut app.snapshot.config).zones.push(onboard);
    press(&mut app, Action::Select(target));
    assert_eq!(draft(&app).layout().unwrap().positions(), Ok(1));
    render(&mut app, "onboard");
    drop(app.update(Message::SelectTab(Tab::Overview)));
    assert!(app.channel_setup.is_none());
    app.engine.shutdown();
}
