//! Exercise the real UI message handlers and engine, without a window or device access.
//! A child process isolates the user's profile without mutating Cargo's test environment.

use airglow_core::config::{AppConfig, ConfigStore, default_data_dir};
use airglow_core::engine::{EngineHandle, active_profile_dir, hardware_output_disabled};
use airglow_ui::setup_ui::Endpoint;
use airglow_ui::{AirglowApp, DeviceAction, Message, SettingsSection, SetupGoal, Tab};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
fn setup_and_device_journey() {
    isolated("setup_and_device_journey", false, exercise_ui);
}

#[test]
fn keyboard_quit_preserves_the_tray_preference() {
    isolated("keyboard_quit_preserves_the_tray_preference", false, || {
        let store = ConfigStore::new(default_data_dir());
        let mut config = AppConfig::default();
        config.settings.lhm_url.clear();
        config.settings.openrgb_enabled = false;
        config.settings.minimize_to_tray_on_close = true;
        config.auto_check_updates = false;
        store.save(&config).unwrap();
        let mut app = AirglowApp::new_headless(EngineHandle::start());
        for action in [Message::CancelReview, Message::ConfirmReview] {
            dispatch(&mut app, Message::ToggleCommandPalette);
            dispatch(&mut app, Message::PaletteQueryChanged("quit".into()));
            dispatch(&mut app, Message::PaletteExecuteIfOpen);
            assert!(app.reviewing_change() && app.engine.is_alive());
            dispatch(&mut app, action.clone());
            assert!(!app.reviewing_change());
            assert_eq!(
                app.engine.is_alive(),
                matches!(action, Message::CancelReview)
            );
        }
        assert!(
            store
                .load_with_report()
                .config
                .settings
                .minimize_to_tray_on_close
        );
    });
}

#[test]
fn upgrade_preserves_the_previous_workspace_and_an_explicit_return_to_aurora() {
    isolated("upgrade_preserves_the_previous_workspace_and_an_explicit_return_to_aurora", false, || {
        use airglow_core::config::DesignId;
        let store = ConfigStore::new(default_data_dir());
        let mut cfg = AppConfig { auto_check_updates: false, ..Default::default() };
        cfg.settings.design = DesignId::Aurora;
        cfg.settings.global_hotkeys_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.settings.lhm_url.clear();
        cfg.settings.openrgb_enabled = false;
        cfg.scene.brightness = 46;
        let id = cfg.create_workspace("Editing", Some("quiet-studio")).unwrap();
        store.save(&cfg).unwrap();
        let mut app = AirglowApp::new_headless(EngineHandle::start());
        assert_eq!(app.snapshot.config.settings.design, DesignId::Chapters);
        assert!(app.snapshot.config.active_workspace().cooling);
        assert_eq!(app.snapshot.config.scene.brightness, 46);
        assert_eq!(app.snapshot.config.fan_curves, cfg.fan_curves);
        assert!(!app.snapshot.config.settings.demo_mode);
        dispatch(&mut app, Message::SwitchWorkspace(id.clone()));
        dispatch(&mut app, Message::SetDesign(DesignId::Aurora));
        app.engine.shutdown();
        let mut reopened = AirglowApp::new_headless(EngineHandle::start());
        let after = &reopened.snapshot.config;
        assert_eq!(after.settings.design, DesignId::Aurora);
        assert_eq!(after.active_workspace(), cfg.active_workspace());
        assert_eq!(after.overview_workspaces.len(), cfg.overview_workspaces.len() + 1);
        reopened.engine.shutdown();
    });
}

#[test]
fn review_saved_changes_and_recover_an_import() {
    isolated(
        "review_saved_changes_and_recover_an_import",
        false,
        exercise_recovery,
    );
}

#[test]
fn preview_cannot_overwrite_the_main_profile() {
    isolated(
        "preview_cannot_overwrite_the_main_profile",
        true,
        exercise_preview,
    );
}

fn isolated(test_name: &str, preview: bool, test: fn()) {
    const CHILD: &str = "AIRGLOW_ISOLATED_UI_TEST";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = std::path::PathBuf::from(root);
        assert!(root.starts_with(std::env::temp_dir()));
        let relative = if cfg!(target_os = "linux") { "Config/airglow" } else { "Roaming/Airglow-rs" };
        assert_eq!(default_data_dir(), root.join(relative));
        assert!(hardware_output_disabled());
        assert!(!ConfigStore::new(default_data_dir()).exists());
        test();
        return;
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // Parallel test threads can read the same Windows clock tick.
    static NEXT_ID: AtomicU32 = AtomicU32::new(0);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("airglow_ui_{}_{nonce}_{id}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD, &root)
        .env("XDG_CONFIG_HOME", root.join("Config"))
        .env("XDG_CACHE_HOME", root.join("Cache"))
        .env("APPDATA", root.join("Roaming"))
        .env("LOCALAPPDATA", root.join("Local"))
        .env("AIRGLOW_NO_HARDWARE", if preview { "0" } else { "1" })
        .env("AIRGLOW_PREVIEW", if preview { "1" } else { "0" })
        .env("AIRGLOW_INSTANCE_TAG", format!("test{id}_{nonce}"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        result.status.success(),
        "isolated UI test failed: {result:?}"
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
}

fn dispatch(app: &mut AirglowApp, message: Message) {
    // Widget focus and scrolling tasks require a window. The state transition
    // and engine command are synchronous and can be verified here.
    drop(app.update(message));
    drop(app.view_headless());
}

fn wait_until(app: &mut AirglowApp, ready: impl Fn(&AirglowApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        dispatch(app, Message::EngineUpdated);
        if ready(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no matching snapshot from the test engine"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn exercise_preview() {
    let primary = ConfigStore::new(default_data_dir());
    let preview = ConfigStore::new(default_data_dir().join("Preview"));
    assert_eq!(active_profile_dir(), preview.dir());
    let mut config = AppConfig::default();
    config.settings.openrgb_port = 3456;
    primary.save(&config).unwrap();
    let original = std::fs::read(default_data_dir().join("config.json")).unwrap();
    let main_log = primary.dir().join("airglow-crash.log");
    std::fs::write(&main_log, b"existing log").unwrap();
    let mut app = AirglowApp::new_headless(EngineHandle::start());
    let settings = &app.snapshot.config.settings;
    assert!(settings.demo_mode);
    assert!(!settings.ipc_enabled && !settings.global_hotkeys_enabled);
    assert!(!settings.minimize_to_tray_on_close && !settings.start_with_windows);
    assert!(settings.lhm_url.is_empty());
    assert!(!app.snapshot.config.auto_check_updates);
    assert_ne!(settings.openrgb_port, 3456);
    dispatch(&mut app, Message::ToggleIpcServer(true));
    assert!(!app.snapshot.config.settings.ipc_enabled);
    dispatch(&mut app, Message::SelectRecoveryBackup);
    dispatch(&mut app, Message::ImportPythonSettings);
    assert!(!app.reviewing_change());
    for section in [
        SettingsSection::SensorsDevices,
        SettingsSection::Updates,
        SettingsSection::BackupDiagnostics,
    ] {
        dispatch(&mut app, Message::JumpSettingsSection(section));
        assert_eq!(app.settings_section, section);
    }
    dispatch(&mut app, Message::ToggleCompactMode);
    assert!(app.compact_window);
    dispatch(&mut app, Message::ToggleTheaterRig);
    assert!(app.theater_rig && !app.compact_window);
    dispatch(&mut app, Message::ToggleTheaterRig);
    assert!(!app.theater_rig);

    dispatch(&mut app, Message::ExportRigBundle);
    wait_until(&mut app, |app| {
        app.snapshot
            .last_notice
            .as_deref()
            .is_some_and(|msg| msg.starts_with("Exported rig backup to "))
    });
    let backup = std::fs::read_dir(preview.dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("airglow-rig-backup-")
                && path.extension().is_some_and(|ext| ext == "json")
        })
        .expect("preview rig backup");
    let saved = airglow_core::system::import_rig_bundle(&backup).unwrap();
    assert!(saved.settings.demo_mode);
    assert_ne!(saved.settings.openrgb_port, config.settings.openrgb_port);
    dispatch(&mut app, Message::ToggleDemoMode(false));
    wait_until(&mut app, |app| {
        !app.engine.rx.borrow().config.settings.demo_mode
    });
    app.engine.shutdown();
    // Exercise the same logger used for a crash without causing a panic.
    dispatch(&mut app, Message::EngineDisconnected);
    let preview_log = std::fs::read_to_string(preview.dir().join("airglow-crash.log")).unwrap();
    assert!(preview_log.contains("Hardware engine disconnected"));
    assert_eq!(std::fs::read(main_log).unwrap(), b"existing log");
    assert!(preview.exists());
    assert!(!preview.load_or_default().settings.demo_mode);
    assert_eq!(
        std::fs::read(default_data_dir().join("config.json")).unwrap(),
        original
    );
}

fn exercise_recovery() {
    let store = ConfigStore::new(default_data_dir());
    let mut cfg = AppConfig {
        // Recovery restores a workspace chosen after the first upgrade.
        chapters_initialized: true,
        auto_check_updates: false,
        ..Default::default()
    };
    cfg.settings.global_hotkeys_enabled = false;
    cfg.settings.lhm_url.clear();
    cfg.settings.openrgb_enabled = false;
    cfg.settings.ipc_enabled = false;
    let id = cfg.create_workspace("Editing", None).unwrap();
    store.save(&cfg).unwrap();
    let mut other = cfg.clone();
    other.create_workspace("From another rig", None).unwrap();
    other.settings.demo_mode = true;
    other.auto_check_updates = true;
    other.settings.global_hotkeys_enabled = true;
    let backup = airglow_core::system::export_rig_bundle_to_dir(&other, store.dir()).unwrap();
    let previous = store.dir().join(airglow_core::system::RIG_RECOVERY_FILE);
    let mut app = AirglowApp::new_headless(EngineHandle::start());

    for request in [
        Message::DeleteWorkspace(id.clone()),
        Message::DeleteAutomation(cfg.automations[0].id.clone()),
        Message::DeleteStudioEffect(cfg.studio_effects[0].id.clone()),
        Message::ResetFanCurve(cfg.active_curve.clone()),
        Message::ResetActiveWorkspace,
        #[cfg(windows)]
        Message::ImportPythonSettings,
    ] {
        dispatch(&mut app, request);
        assert!(app.reviewing_change());
        dispatch(&mut app, Message::EscapePressed);
        assert!(!app.reviewing_change());
        dispatch(&mut app, Message::ConfirmReview);
    }
    #[cfg(target_os = "linux")]
    {
        dispatch(&mut app, Message::ImportPythonSettings);
        assert!(!app.reviewing_change(), "the Windows migrator must stay inactive");
    }
    dispatch(&mut app, Message::DeleteWorkspace(id.clone()));
    dispatch(&mut app, Message::SelectTab(Tab::Devices));
    assert!(!app.reviewing_change());
    dispatch(&mut app, Message::ConfirmReview);
    assert_eq!(app.snapshot.config.active_workspace().id, id);

    dispatch(
        &mut app,
        Message::JumpSettingsSection(SettingsSection::BackupDiagnostics),
    );
    dispatch(&mut app, Message::SelectRecoveryBackup);
    assert!(!app.reviewing_change());
    let path = backup.to_string_lossy().into_owned();
    dispatch(&mut app, Message::ImportBackupPathChanged(path.clone()));
    dispatch(&mut app, Message::ImportRigBundle);
    assert!(app.reviewing_change());
    dispatch(
        &mut app,
        Message::ImportBackupPathChanged("a different path".into()),
    );
    dispatch(&mut app, Message::ConfirmReview);
    assert!(!previous.exists());
    assert_eq!(app.snapshot.config.active_workspace().id, id);
    dispatch(&mut app, Message::ImportBackupPathChanged(path));
    dispatch(&mut app, Message::ImportRigBundle);
    assert!(app.reviewing_change());
    dispatch(&mut app, Message::ConfirmReview);
    assert!(!app.reviewing_change());
    wait_until(&mut app, |app| {
        app.snapshot.config.active_workspace().name == "From another rig"
    });
    assert!(previous.is_file());
    assert!(!app.snapshot.config.settings.global_hotkeys_enabled);
    assert!(!app.snapshot.config.settings.demo_mode);
    assert!(!app.snapshot.config.auto_check_updates);
    dispatch(&mut app, Message::SelectRecoveryBackup);
    assert!(app.reviewing_change());
    dispatch(&mut app, Message::ConfirmReview);
    wait_until(&mut app, |app| {
        app.snapshot.config.active_workspace().id == id
    });
    app.engine.shutdown();
    let restored = store.load_or_default();
    assert_eq!(restored.overview_workspaces, cfg.overview_workspaces);
    assert_eq!(restored.studio_effects, cfg.studio_effects);
    assert_eq!(restored.automations, cfg.automations);
    let recovery = airglow_core::system::import_rig_bundle(&previous).unwrap();
    assert_eq!(recovery.active_workspace().name, "From another rig");
}

fn exercise_ui() {
    let store = ConfigStore::new(default_data_dir());
    assert_eq!(active_profile_dir(), store.dir());
    let mut config = AppConfig {
        auto_check_updates: false,
        ..Default::default()
    };
    config.settings.global_hotkeys_enabled = false;
    config.settings.lhm_url.clear();
    config.settings.openrgb_enabled = false;
    config.settings.ipc_enabled = false;
    store.save(&config).unwrap();

    let mut app = AirglowApp::new_headless(EngineHandle::start());
    dispatch(&mut app, Message::ToggleCommandPalette);
    dispatch(&mut app, Message::PaletteQueryChanged("setup guide".into()));
    dispatch(&mut app, Message::PaletteExecuteIfOpen);
    assert_eq!(app.setup_guide, Some(SetupGoal::Lighting));
    dispatch(&mut app, Message::CycleSetupGoal(true));
    assert_eq!(app.setup_guide, Some(SetupGoal::Cooling));
    dispatch(&mut app, Message::ToggleShortcuts);
    dispatch(&mut app, Message::CycleSetupGoal(true));
    assert_eq!(app.setup_guide, Some(SetupGoal::Cooling));
    dispatch(&mut app, Message::EscapePressed);
    dispatch(&mut app, Message::PaletteExecuteIfOpen);
    assert_eq!(app.tab, Tab::Settings);
    assert_eq!(app.settings_section, SettingsSection::SensorsDevices);
    assert_eq!(app.setup_guide, None);

    // Invalid drafts and changes to a different service must not be persisted.
    dispatch(&mut app, Message::SetLhmUrl("https://bad address".into()));
    dispatch(&mut app, Message::ApplyEndpoint(Endpoint::Sensors));
    assert!(app.snapshot.config.settings.lhm_url.is_empty());
    assert!(app.toast.is_some());
    dispatch(&mut app, Message::SetOpenRgbPort("7654".into()));
    dispatch(&mut app, Message::ApplyEndpoint(Endpoint::OpenRgb));
    assert_eq!(app.endpoint_drafts.lhm_url, "https://bad address");
    dispatch(&mut app, Message::RevertEndpoint(Endpoint::Sensors));
    assert!(app.endpoint_drafts.lhm_url.is_empty());
    dispatch(&mut app, Message::OpenSetupGuide(SetupGoal::Sensors));
    assert_eq!(app.setup_guide, Some(SetupGoal::Sensors));
    dispatch(&mut app, Message::EscapePressed);
    assert_eq!(app.tab, Tab::Overview);
    assert_eq!(app.setup_guide, None);

    dispatch(&mut app, Message::SelectTab(Tab::Devices));
    assert!(app.snapshot.config.active_workspace().cooling);
    let pins = app.snapshot.config.active_workspace().tiles.len();
    dispatch(
        &mut app,
        Message::AddOverviewTile(airglow_core::config::OverviewTileKind::CpuTemp),
    );
    assert_eq!(app.snapshot.config.active_workspace().tiles.len(), pins);
    dispatch(
        &mut app,
        Message::EditZoneLighting(config.zones[1].id.clone()),
    );
    assert_eq!(app.tab, Tab::Lighting);
    assert_eq!(app.selected_zone.as_ref(), Some(&config.zones[1].id));
    dispatch(&mut app, Message::SelectTab(Tab::Devices));
    dispatch(&mut app, Message::SensorPage(3));
    dispatch(&mut app, Message::SensorSearchChanged("cpu".into()));
    assert_eq!(app.sensor_page, 0);
    let first = DeviceAction::RemoveZone(config.zones[0].id.clone());
    let other = DeviceAction::RemoveZone(config.zones[1].id.clone());
    dispatch(&mut app, Message::ReviewDeviceAction(Some(first.clone())));
    dispatch(&mut app, Message::EscapePressed);
    assert!(app.pending_device_action.is_none());
    dispatch(&mut app, Message::ConfirmDeviceAction(first.clone()));
    dispatch(&mut app, Message::ReviewDeviceAction(Some(first.clone())));
    dispatch(&mut app, Message::ConfirmDeviceAction(other));
    dispatch(&mut app, Message::ReviewDeviceAction(Some(first.clone())));
    dispatch(&mut app, Message::ConfirmDeviceAction(first));
    wait_until(&mut app, |app| {
        app.snapshot.config.zones.len() + 1 == config.zones.len()
            && app.snapshot.config.settings.openrgb_port == 7654
    });
    app.engine.shutdown();
    let saved = store.load_with_report();
    assert!(!saved.loaded_from_corrupt);
    assert_eq!(saved.config.settings.openrgb_port, 7654);
    assert!(saved.config.settings.lhm_url.is_empty());
    assert_eq!(saved.config.zones[0].id, config.zones[1].id);
    assert_eq!(saved.config.zones.len(), config.zones.len() - 1);
    assert_eq!(saved.config.fan_channels, config.fan_channels);
    assert_eq!(saved.config.fan_curves, config.fan_curves);
}
