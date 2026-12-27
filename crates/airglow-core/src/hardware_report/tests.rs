use super::*;
use crate::config::AppConfig;
use crate::engine::build_initial_snapshot_for_test;
use crate::openrgb::{OpenRgbLink, OpenRgbZoneInfo, OpenRgbZoneType};
use serde_json::{Value, json};
use std::sync::Arc;

fn snapshot() -> EngineSnapshot {
    let mut config = AppConfig::default();
    config.settings.lhm_url = "http://secret_user:password@192.0.2.1:8085".into();
    config.settings.openrgb_host = "my-private-room".into();
    let mut state = build_initial_snapshot_for_test(&config);
    state.hid_devices = Arc::new(vec![DiscoveredDevice {
        id: "nzxt-2022-deadbeef-UNIQUE-SERIAL".into(),
        name: r"C:\Users\Private\password.txt".into(),
        note: "192.0.2.2:4567?token=abcdef".into(),
        kind: "private family".into(),
        rgb_channels: 5,
        fan_ports: 5,
        online: false,
    }]);
    state.openrgb.connected = true;
    state.openrgb.controller_count = 1;
    state.openrgb.message = "192.0.2.1 --token Hunter2".into();
    state
}

fn controller() -> OpenRgbControllerMeta {
    OpenRgbControllerMeta {
        index: 42,
        device_type: 4,
        name: "Corsair Lighting Node Pro".into(),
        slug: "private-slug".into(),
        vendor: "someone@example.org".into(),
        description: "192.0.2.99".into(),
        version: "secret-hardware-serial".into(),
        serial: "UNIQUE-SERIAL".into(),
        location: r"HID: \\?\hid#vid_1b1c&pid_0c0b#SECRET".into(),
        location_key: "permanent fingerprint".into(),
        led_count: 0,
        zones: vec![OpenRgbZoneInfo {
            index: 0,
            name: "my-private-room".into(),
            zone_type: OpenRgbZoneType::Linear,
            led_count: 0,
            leds_min: 0,
            leds_max: 120,
            start_led: 0,
            matrix_rows: 0,
            matrix_cols: 0,
            matrix_map: Vec::new(),
            setup: Default::default(),
        }],
        active_mode: 0,
        direct_mode_index: Some(0),
        has_direct_mode: true,
        usb_vid_pid: Some((0x1B1C, 0x0C0B)),
        remote_sdk: false,
        link: OpenRgbLink {
            valid: true,
            protocol: 5,
            server_protocol: 6,
            session_id: 123456789,
            mode: OpenRgbModeStatus::CustomRequested,
            ..Default::default()
        },
    }
}

fn parsed(report: &HardwareReport) -> Value {
    serde_json::from_str(&report.to_json()).unwrap()
}

#[test]
fn only_selected_rows_and_closed_fields_leave_the_draft() {
    let mut report = HardwareReport::from_snapshot(&snapshot(), &[controller()]);
    assert_eq!(report.selected_count(), 0);
    assert_eq!(parsed(&report)["devices"], json!([]));
    report.devices[0].included = true;
    assert_eq!(
        parsed(&report)["devices"],
        json!([{
            "hardware_id":"1E71:2022","model":"NZXT Control Hub","backend":"native",
            "backend_version":APP_VERSION,"rgb_channels":5,"fan_ports":5,"accessible":false,"results":{}
        }])
    );
    report.devices[0].included = false;
    report.devices[1].included = true;
    report.set_installed_versions(Some("1.1"), Some("0.9.6"));
    assert_eq!(
        parsed(&report)["devices"],
        json!([{
            "hardware_id":"1B1C:0C0B","model":"Corsair Lighting Node Pro","backend":"openrgb",
            "backend_version":"1.1","led_count":0,"zone_count":1,"empty_zones":1,
            "direct_advertised":true,"sdk_protocol":5,"mode":"custom_requested",
            "native_owned":false,"results":{}
        }])
    );
    let draft = format!("{report:?} {}", report.to_json()).to_ascii_lowercase();
    for secret in [
        "deadbeef",
        "serial",
        "private",
        "secret",
        "password",
        "@",
        "192.0.2.",
        "hunter2",
        "abcdef",
        "token",
        "123456789",
        "fingerprint",
    ] {
        assert!(!draft.contains(secret));
    }
}

#[test]
fn exact_name_and_usb_pair_are_both_required_for_candidate_models() {
    let mut sdk = controller();
    for name in [
        r"C:\Users\alice",
        "user@company",
        "192.0.2.1",
        "password=foo",
        "Corsair Lighting Node Pro /secret",
        "USB #00000",
        "my rig",
        "",
    ] {
        sdk.name = name.to_owned();
        let row = ReportDevice::from_sdk(&sdk).unwrap();
        assert_eq!(row.entry.model, None);
        assert!(row.label().starts_with("1B1C:0C0B"));
    }
    sdk.name = "Corsair Lighting Node Pro".into();
    sdk.usb_vid_pid = Some((0x0416, 0xc345));
    assert_eq!(ReportDevice::from_sdk(&sdk).unwrap().entry.model, None);
    sdk.usb_vid_pid = None;
    let row = ReportDevice::from_sdk(&sdk).unwrap();
    assert_eq!(row.entry.hardware_id, None);
    assert_eq!(row.entry.model, None);
}

#[test]
fn malformed_sdk_metadata_never_leaves_a_partial_link_or_untrusted_label() {
    let mut sdk = controller();
    sdk.link.protocol = 256;
    sdk.link.ambiguous = true;
    let row = ReportDevice::from_sdk(&sdk).unwrap();
    assert!(row.entry.sdk_protocol.is_none());
    assert!(row.entry.mode.is_none());
    assert!(row.entry.native_owned.is_none());
    assert!(row.entry.model.is_none());
    if let Some(too_many) = (u32::MAX as usize).checked_add(1) {
        sdk.led_count = too_many;
        assert!(ReportDevice::from_sdk(&sdk).is_none());
    }
}

#[test]
fn missing_device_is_opt_in_negative_evidence_only_for_valid_product_ids() {
    let mut report = HardwareReport::from_snapshot(&snapshot(), &[]);
    for raw in [
        "1E71:2022",
        "USB\\VID_1B1C&PID_0C0B",
        "DEAD:BEEF:path",
        "10DE:1234:2345",
        "192.0.2.1",
        "FFFF:0102",
        "0000:0001",
        "1234:+123",
        "1B1C:0C0B#SERIAL",
        "2a2a:ＷＸＹＺ",
    ] {
        assert!(!report.add_missing(raw));
    }
    assert!(report.add_missing(" 10de:2786:1458:40e6 "));
    assert!(!report.add_missing("10DE:2786:1458:40E6"));
    assert!(report.add_missing("0416:c345"));
    let data = parsed(&report);
    assert_eq!(data["devices"][0]["hardware_id"], "10DE:2786:1458:40E6");
    assert_eq!(data["devices"][1]["results"], json!({"detection":"failed"}));
    assert_eq!(data["devices"][1]["model"], Value::Null);
    assert_eq!(report.selected_count(), 2);
}

#[test]
fn no_sample_remote_or_stale_inventory_can_be_claimed() {
    let mut state = snapshot();
    let mut remote = controller();
    remote.remote_sdk = true;
    assert_eq!(
        HardwareReport::from_snapshot(&state, &[remote])
            .devices
            .len(),
        1
    );
    state.openrgb.controller_count = 2;
    assert_eq!(
        HardwareReport::from_snapshot(&state, &[controller()])
            .devices
            .len(),
        1
    );
    state.openrgb.controller_count = 1;
    state.openrgb.connected = false;
    assert_eq!(
        HardwareReport::from_snapshot(&state, &[controller()])
            .devices
            .len(),
        1
    );
    Arc::make_mut(&mut state.config).settings.demo_mode = true;
    let mut report = HardwareReport::from_snapshot(&state, &[controller()]);
    assert!(report.is_preview());
    assert!(report.devices.is_empty());
    assert!(!report.add_missing("1B1C:0C0B"));
    assert_eq!(parsed(&report)["devices"], json!([]));
}

#[test]
fn outcome_and_elapsed_seconds_are_separate_for_each_device_and_test() {
    let mut report = HardwareReport::from_snapshot(&snapshot(), &[controller()]);
    let row = &mut report.devices[0];
    for feature in Feature::ALL {
        assert_eq!(row.result(feature), Outcome::Untested);
        row.set_seconds(feature, Some(12));
        assert_eq!(row.seconds(feature), None);
    }
    row.included = true;
    row.set_result(Feature::Reconnect, Outcome::Failed);
    row.set_result(Feature::Wake, Outcome::Works);
    row.set_result(Feature::FanControl, Outcome::Requested);
    row.set_result(Feature::LiveEffects, Outcome::Partial);
    row.set_result(Feature::Lcd, Outcome::NotApplicable);
    row.set_seconds(Feature::Wake, Some(0));
    row.set_seconds(Feature::Reconnect, Some(60));
    row.set_seconds(Feature::LiveEffects, Some(10));
    assert_eq!(
        parsed(&report)["devices"][0]["seconds"],
        json!({"wake":0,"reconnect":60})
    );
    assert_eq!(
        parsed(&report)["devices"][0]["results"],
        json!({
            "reconnect":"failed","wake":"works","live_effects":"partial",
            "fan_control":"requested","lcd":"not_applicable"
        })
    );
    assert_eq!(
        report.devices[1].result(Feature::Reconnect),
        Outcome::Untested
    );
    report.devices[0].set_seconds(Feature::Wake, Some(86_401));
    report.devices[0].set_result(Feature::Reconnect, Outcome::Untested);
    assert!(parsed(&report)["devices"][0].get("seconds").is_none());
}

#[test]
fn sensor_providers_never_export_names_urls_or_arbitrary_version_strings() {
    let mut state = snapshot();
    let sensors = Arc::make_mut(&mut state.sensors);
    sensors.online = true;
    sensors.cpu_name = "owner's processor".into();
    sensors.lhm_connected = true;
    for url in [
        "http://192.0.2.1:8085",
        "http://192.0.2.1:8085/127.0.0.1",
        "http://localhost.example:8085",
        "http://user:password@localhost",
    ] {
        Arc::make_mut(&mut state.config).settings.lhm_url = url.into();
        assert_eq!(HardwareReport::from_snapshot(&state, &[]).devices.len(), 1);
    }
    Arc::make_mut(&mut state.config).settings.lhm_url = "http://localhost:8085/data.json".into();
    let mut report = HardwareReport::from_snapshot(&state, &[controller()]);
    for device in &mut report.devices {
        device.included = true;
    }
    report.set_installed_versions(Some("1.1"), Some("0.9.6"));
    assert_eq!(parsed(&report)["devices"][2]["backend_version"], "0.9.6");
    for invalid in [
        "192.0.2.1",
        "1.1-beta.6-token",
        "alice",
        "/opt/1.1",
        "1..2",
        "000000.2",
        "1.2\\secret",
        "2.3.4.5",
    ] {
        report.set_installed_versions(Some(invalid), Some(invalid));
        let data = parsed(&report);
        assert_eq!(data["devices"][0]["backend_version"], APP_VERSION);
        assert!(data["devices"][1]["backend_version"].is_null());
        assert!(data["devices"][2]["backend_version"].is_null());
        assert!(!report.to_json().contains("owner"));
    }
    Arc::make_mut(&mut state.sensors).is_cached_fallback = true;
    assert_eq!(HardwareReport::from_snapshot(&state, &[]).devices.len(), 1);
}

#[test]
fn kraken_units_stay_separate_without_live_values_controls_or_private_ids() {
    use crate::sensors::SensorReading;

    for kernel in [false, true] {
        let mut state = snapshot();
        Arc::make_mut(&mut state.hid_devices).clear();
        Arc::make_mut(&mut state.config).settings.lhm_url = "http://localhost:8085".into();
        let sensors = Arc::make_mut(&mut state.sensors);
        sensors.online = true;
        sensors.lhm_connected = !kernel;
        sensors.native = kernel.then(Default::default);
        sensors.readings.clear();
        for (index, pid) in ["2007", "2007", "2014", "3008"].iter().enumerate() {
            let id = if kernel {
                format!("/linux/hwmon/x53/private/0003:1E71:{pid}.{index:04}/fan1_input")
            } else {
                format!("/usbhid/1E71/{pid}/private-{index}/fan/0")
            };
            sensors.readings.push(SensorReading {
                id,
                name: "private".into(),
                hardware: "private".into(),
                hw_kind: "cooler".into(),
                sensor_type: "fan".into(),
                unit: "RPM".into(),
                value: 1579.0,
            });
        }
        let mut report = HardwareReport::from_snapshot(&state, &[]);
        assert_eq!(report.selected_count(), 0);
        assert_eq!(report.devices.len(), 4);
        assert!(!report.devices[3].is_kraken_telemetry());
        for (index, device) in report.devices[..3].iter_mut().enumerate() {
            assert!(device.is_kraken_telemetry());
            device.included = true;
            device.set_result(Feature::FanControl, Outcome::Works);
            device.set_result(Feature::Wake, Outcome::Failed);
            device.set_seconds(Feature::Wake, Some(4));
            device.set_result(
                Feature::Rpm,
                if index == 0 {
                    Outcome::Failed
                } else {
                    Outcome::Works
                },
            );
        }
        let data = parsed(&report);
        let rows = data["devices"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            json!({
                "hardware_id": "1E71:2007", "model": "NZXT Kraken X3 family",
                "backend": if kernel {"hwmon"} else {"libre_hardware_monitor"},
                "backend_version": null, "results": {"rpm":"failed"}
            })
        );
        assert_eq!(rows[1]["hardware_id"], rows[0]["hardware_id"]);
        assert_eq!(rows[1]["results"], json!({"rpm": "works"}));
        assert_eq!(rows[2]["hardware_id"], "1E71:2014");
        assert_eq!(rows[2]["model"], "NZXT Kraken X3 RGB family");
        let draft = format!("{report:?} {}", report.to_json());
        assert!(!draft.contains("private") && !draft.contains("1579"));
        report.devices[0].included = false;
        assert_eq!(report.selected_count(), 2);
        assert_eq!(
            parsed(&report)["devices"][0]["results"],
            json!({"rpm": "works"})
        );
    }
}

#[test]
fn draft_is_bounded_even_for_large_synthetic_inventories() {
    let mut state = snapshot();
    state.hid_devices = Arc::new(vec![state.hid_devices[0].clone(); MAX_DEVICES + 1]);
    let mut report = HardwareReport::from_snapshot(&state, &[controller()]);
    assert_eq!(report.devices.len(), MAX_DEVICES);
    assert!(!report.add_missing("1234:5678"));
}

#[test]
fn cli_fixture_matches_selected_json_on_both_platforms() {
    let mut state = snapshot();
    Arc::make_mut(&mut state.config).settings.lhm_url = "http://127.0.0.1:8085".into();
    Arc::make_mut(&mut state.sensors).lhm_connected = true;
    let mut report = HardwareReport::from_snapshot(&state, &[controller()]);
    report.set_installed_versions(Some("1.1"), Some("0.9.6"));
    for row in &mut report.devices {
        row.included = true;
    }
    let usb = &mut report.devices[0];
    usb.set_result(Feature::Detection, Outcome::Works);
    usb.set_result(Feature::Rpm, Outcome::Requested);
    usb.set_result(Feature::FanControl, Outcome::Failed);
    let sdk = &mut report.devices[1];
    sdk.set_result(Feature::LiveEffects, Outcome::Partial);
    sdk.set_result(Feature::Wake, Outcome::Works);
    sdk.set_result(Feature::Reconnect, Outcome::Failed);
    sdk.set_seconds(Feature::Wake, Some(3));
    sdk.set_seconds(Feature::Reconnect, Some(60));
    report.devices[2].set_result(Feature::Sensors, Outcome::Works);
    assert!(report.add_missing("1234:ABCD"));
    let mut expected: Value =
        serde_json::from_str(include_str!("../../../../tools/hardware/fixture.json")).unwrap();
    expected["platform"] = json!(std::env::consts::OS);
    expected["os_version"] = json!(report.os_version);
    expected["app_version"] = json!(APP_VERSION);
    expected["devices"][0]["backend_version"] = json!(APP_VERSION);
    assert_eq!(parsed(&report), expected);
}

#[test]
fn additional_usb_reports_keep_product_and_explicit_outcomes_only() {
    use crate::lighting_usb::{Reading, Status};
    let mut device=Controller::fixture((0x264a,0x232e));
    device.name="PRIVATE SERIAL";
    device.status=Status::Failed("secret endpoint");
    device.readings=vec![Reading{label:"Personal",unit:"rpm",value:1234.0}].into();
    let mut state=snapshot();
    state.usb_controllers=Arc::new(vec![device.clone(),device,Controller::fixture((0x3904,0xf001)),
        Controller::fixture((0x0c70,0xf00f))]);
    let mut report=HardwareReport::from_snapshot(&state,&[]);
    assert_eq!(report.devices.len(),4);
    assert_eq!(report.selected_count(),0);
    for row in &mut report.devices[1..] {
        assert!(row.label().contains("USB product ID"));
        assert_eq!(row.result(Feature::Detection),Outcome::Untested);
        row.included=true;
        row.set_result(Feature::Rpm,Outcome::Works);
        row.set_result(Feature::FanControl,Outcome::Works);
        row.set_result(Feature::StaticColor,Outcome::Partial);
        row.set_result(Feature::LiveEffects,Outcome::Works);
    }
    assert_eq!(parsed(&report)["devices"],json!([
        {"hardware_id":"264A:232E","backend":"unknown","backend_version":null,"model":null,"results":{"static_color":"partial"}},
        {"hardware_id":"3904:F001","backend":"unknown","backend_version":null,"model":null,"results":{"rpm":"works"}},
        {"hardware_id":"0C70:F00F","backend":"unknown","backend_version":null,"model":null,"results":{}}
    ]));
    Arc::make_mut(&mut state.config).settings.demo_mode = true;
    assert!(HardwareReport::from_snapshot(&state,&[]).devices.is_empty());
}
