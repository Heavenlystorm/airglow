//! Run these tests individually, each with a fresh preview profile.
use super::*;

fn eventually(app: &mut AirglowApp, what: &str, ok: impl Fn(&AirglowApp) -> bool) {
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(32));
        app.apply_engine_snapshot();
        if ok(app) {
            println!("Verified {what}");
            return;
        }
    }
    panic!("Expected {what}");
}

#[test]
#[ignore = "Requires a fresh preview directory and no hardware access"]
fn chapters_dark_mode() {
    let mut app = test_app();
    let mut renderer = new_renderer();
    app.window_size = Size::new(1440.0, 900.0);
    drop(app.update(Message::SelectTab(Tab::Settings)));
    app.settings_section = SettingsSection::Appearance;
    assert!(app.tokens().p.is_light);
    click(&mut app, &mut renderer, 1375.0, 89.0);
    assert!(!app.tokens().p.is_light);
    drop(app.update(Message::LookNameDraftChanged("Night".into())));
    drop(app.update(Message::SaveLook));
    eventually(&mut app, "saved dark look", |a| {
        a.snapshot.config.saved_looks.iter().any(|l| l.name == "Night" && l.chapters_dark)
    });
    let id = app.snapshot.config.saved_looks.iter().find(|l| l.name == "Night").unwrap().id.clone();
    drop(app.update(Message::ToggleChaptersDark));
    eventually(&mut app, "original paper palette", |a| a.tokens().p.is_light);
    drop(app.update(Message::ApplyLook(id)));
    eventually(&mut app, "restored dark look", |a| !a.tokens().p.is_light);
    for tab in Tab::ALL {
        drop(app.update(Message::SelectTab(tab)));
        assert!(!app.tokens().p.is_light, "{tab:?}");
    }
    drop(app.update(Message::SetDesign(DesignId::Aurora)));
    assert_eq!(app.tokens().p.ground, DesignId::Aurora.palette().ground);
    drop(app.update(Message::SetDesign(DesignId::Chapters)));
    assert!(!app.tokens().p.is_light);
    app.engine.shutdown();
}

#[test]
#[ignore = "Requires a fresh preview directory and no hardware access"]
fn journey() {
    let mut app = test_app();
    let mut r = new_renderer();
    let global_id = app.snapshot.config.active_workspace_id.clone();
    let classic_id = app.snapshot.config.overview_workspaces[1].id.clone();
    let initial_rules = app.snapshot.config.automations.len();
    let front = app.snapshot.config.zones[0].id.clone();
    let name = app.snapshot.config.zones[0].name.clone();
    let initial = app.snapshot.config.scene.brightness;
    assert!(app.snapshot.config.zones[0].enabled);

    // Check an input path from the interactive wiring diagram to the zone editor.
    drop(app.update(Message::SelectTab(Tab::Devices)));
    click(&mut app, &mut r, 419.0, 87.0);
    assert_eq!(app.tab, Tab::Lighting);
    assert_eq!(app.selected_zone.as_deref(), Some(front.as_str()));
    println!("Opened {name}");
    drop(app.update(Message::SelectEffect(EffectId::Solid)));
    eventually(&mut app, "zone override", |a| {
        a.snapshot.config.scene.zone_overrides.contains_key(&front)
    });
    assert_eq!(app.snapshot.config.scene.brightness, initial);
    assert_eq!(
        app.snapshot.config.scene.zone_overrides[&front].effect,
        EffectId::Solid
    );
    drop(app.update(Message::LightingColorPicked([2, 126, 222])));
    eventually(&mut app, "zone colour", |a| {
        a.snapshot.config.scene.zone_overrides[&front].params.color == [2, 126, 222]
    });
    drop(app.update(Message::SetBrightness(48)));
    eventually(&mut app, "master brightness", |a| {
        a.snapshot.config.scene.brightness == 48
    });
    drop(app.update(Message::SelectTab(Tab::Devices)));
    drop(app.update(Message::ToggleZone(front.clone())));
    eventually(&mut app, "disabled wire", |a| {
        !a.snapshot.config.zones[0].enabled
    });
    drop(app.update(Message::ToggleZone(front.clone())));
    eventually(&mut app, "reactivated wire", |a| {
        a.snapshot.config.zones[0].enabled
    });

    drop(app.update(Message::SelectTab(Tab::Studio)));
    eventually(&mut app, "independent Studio output", |a| {
        !a.snapshot.studio_preview_frames.is_empty()
    });
    drop(app.update(Message::ToggleStudioPaused));
    eventually(&mut app, "Studio paused", |a| a.snapshot.studio_paused);
    drop(app.update(Message::ToggleStudioPaused));
    eventually(&mut app, "Studio resumed", |a| !a.snapshot.studio_paused);
    drop(app.update(Message::SetStudioSpeedMult(2.0)));
    eventually(&mut app, "Studio speed", |a| {
        a.snapshot.studio_speed_mult == 2.0
    });

    drop(app.update(Message::SelectTab(Tab::Automations)));
    click(&mut app, &mut r, 1326.0, 164.0);
    eventually(&mut app, "new thermal recipe", |a| {
        a.snapshot.config.automations.len() == initial_rules + 1
    });
    let id = app
        .snapshot
        .config
        .automations
        .iter()
        .find(|r| r.id.starts_with("thermal-boost"))
        .unwrap()
        .id
        .clone();
    drop(app.update(Message::ToggleAutomation(id.clone())));
    eventually(&mut app, "toggle rule", |a| {
        a.snapshot
            .config
            .automations
            .iter()
            .any(|r| r.id == id && !r.enabled)
    });
    drop(app.update(Message::DeleteAutomation(id)));
    assert!(app.reviewing_change());
    drop(app.update(Message::ConfirmReview));
    eventually(&mut app, "delete rule", |a| {
        a.snapshot.config.automations.len() == initial_rules
    });

    drop(app.update(Message::SelectTab(Tab::Overview)));
    drop(app.update(Message::SwitchWorkspace(classic_id.clone())));
    eventually(&mut app, "original workspace", |a| {
        a.snapshot.config.active_workspace_id == classic_id
    });
    drop(app.update(Message::SwitchWorkspace(global_id.clone())));
    eventually(&mut app, "Cooling workspace", |a| {
        a.snapshot.config.active_workspace_id == global_id
    });
    drop(app.update(Message::SetTempUnit(TempUnit::F)));
    eventually(&mut app, "Fahrenheit", |a| {
        a.snapshot.config.settings.temp_unit == TempUnit::F
    });
    drop(app.update(Message::SetTempUnit(TempUnit::C)));
    eventually(&mut app, "Celsius", |a| {
        a.snapshot.config.settings.temp_unit == TempUnit::C
    });
    drop(app.update(Message::SetMotion(MotionPref::Reduced)));
    eventually(&mut app, "reduced motion", |a| {
        a.snapshot.config.appearance.motion == MotionPref::Reduced
    });
    app.set_window_state_for_bench(true, false);
    assert!(!app.stage_motion());
    drop(app.update(Message::SetMotion(MotionPref::Full)));
    eventually(&mut app, "full motion", |a| {
        a.snapshot.config.appearance.motion == MotionPref::Full
    });
    assert!(app.stage_motion());
    app.set_window_state_for_bench(true, true);
    assert!(!app.is_live_preview_active());
    app.set_window_state_for_bench(false, false);
    assert!(!app.stage_motion());
    app.set_window_state_for_bench(true, false);

    drop(app.update(Message::SelectTab(Tab::Fans)));
    drop(app.update(Message::SelectTempSource(TempSource::Gpu)));
    eventually(&mut app, "GPU control source", |a| {
        a.snapshot.config.settings.temp_source == TempSource::Gpu
    });
    assert_eq!(app.snapshot.fan_temp, app.snapshot.sensors.gpu_temp);
    drop(app.update(Message::TestFanTemperature(Some(100))));
    assert_eq!(app.snapshot.fan_duty, 100);
    drop(app.update(Message::SelectTempSource(TempSource::Cpu)));
    eventually(&mut app, "CPU control source", |a| {
        a.snapshot.config.settings.temp_source == TempSource::Cpu
    });
    assert!(!app.cooling.testing());
    assert_eq!(app.snapshot.fan_temp, app.snapshot.sensors.cpu_temp);
    drop(app.update(Message::SelectFanCurveStatic("performance")));
    eventually(&mut app, "performance curve", |a| {
        a.snapshot.config.active_curve == "performance"
    });

    for action in [
        Message::ToggleStartWithWindows(true),
        Message::ToggleIpcServer(true),
        Message::ToggleOpenRgb(true),
        Message::ToggleGlobalHotkeys(true),
        Message::RescanHardware,
        Message::StartFanTune,
        Message::CheckForUpdates,
    ] {
        assert!(preview_blocks(&action));
        drop(app.update(action));
    }
    app.engine.shutdown();
    let saved = ConfigStore::new(engine::active_profile_dir()).load_or_default();
    assert_eq!(saved.active_curve, "performance");
    assert_eq!(saved.active_workspace_id, global_id);
    assert_eq!(saved.settings.temp_source, TempSource::Cpu);
    assert!(
        !saved.settings.start_with_windows
            && !saved.settings.ipc_enabled
            && !saved.settings.global_hotkeys_enabled
            && !saved.auto_check_updates
    );
    println!("Saved only to {:?}", engine::active_profile_dir());
}

#[test]
#[ignore = "Requires an isolated preview directory"]
fn guards() {
    let mut app = test_app();
    drop(app.update(Message::SelectTab(Tab::Fans)));
    for source in [
        engine::FanRpmSource::None,
        engine::FanRpmSource::Native,
        engine::FanRpmSource::Motherboard,
        engine::FanRpmSource::Usb,
    ] {
        let mut sample = app.engine.rx.borrow().clone();
        sample.fan_rpm_source = source;
        let speeds = sample.fan_rpms.clone();
        let duty = sample.fan_duty;
        app.cooling.project(&mut sample);
        if source != engine::FanRpmSource::None {
            app.cooling.channel = Some(0);
            app.cooling.project(&mut sample);
            assert_eq!(app.cooling.channel, Some(0));
            let mut changed = sample.clone();
            changed.fan_rpms[0].0 = "Different header".into();
            app.cooling.project(&mut changed);
            assert_eq!(app.cooling.channel, None);
        }
        app.cooling.test_at(&mut sample, Some(100));
        assert_eq!(sample.fan_rpms, speeds);
        assert_eq!(sample.fan_duty, duty);
        assert!(!app.cooling.testing());
    }
    let mut sample = app.engine.rx.borrow().clone();
    app.cooling.project(&mut sample);
    app.cooling.test_at(&mut sample, Some(100));
    assert!(app.cooling.testing());
    sample.safety_override_reason = Some("test safety condition".into());
    sample.fan_duty = 87;
    app.cooling.project(&mut sample);
    assert_eq!(sample.fan_duty, 87);
    assert!(!app.cooling.testing());
    let mut fresh = app.engine.rx.borrow().clone();
    assert!(fresh.fan_temp.is_none());
    std::sync::Arc::make_mut(&mut fresh.config)
        .settings
        .demo_mode = false;
    app.cooling.project(&mut fresh);
    app.cooling.test_at(&mut fresh, Some(97));
    assert!(!app.cooling.testing());
    assert!(fresh.fan_temp.is_none());
    app.engine.shutdown();
}
