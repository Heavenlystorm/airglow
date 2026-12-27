use super::*;
use crate::config::{AppConfig, ColorOrder};
use crate::geometry::sample_case_zones;
use crate::lighting_setup::{Bridge, Change, Inventory};
use crate::openrgb::parse_controller_data;

fn controller(index: u32, key: &str) -> OpenRgbControllerMeta {
    let descriptor = include_bytes!("../../openrgb/fixtures/node-pro-v5-12.bin");
    let mut m = parse_controller_data(index, descriptor, 5).0;
    m.slug = "ram".into();
    m.name = "RAM".into();
    m.serial = key.into();
    m.location_key = key.into();
    m.link.location_alias = Some(format!("port-{key}"));
    m.link.session_id = 42;
    m.zones[0].led_count = 12;
    m.zones[0].setup.configured_leds = 12;
    m.zones[1].start_led = 12;
    m.led_count = 24;
    m
}

fn custom(id: &str) -> ZoneConfig {
    let mut zone = sample_case_zones().remove(0);
    zone.id = id.into();
    zone.name = "My saved layout".into();
    zone.color_order = ColorOrder::Grb;
    zone
}

/// Check the merged layout through both the frame writer's mapping and
/// the editor. Duplicate physical bindings would silently drop a writer
/// and make the editor refuse to edit that output.
fn check_routes(zones: &[ZoneConfig], controllers: &[OpenRgbControllerMeta]) {
    let ids: Vec<_> = zones.iter().map(|z| z.id.clone()).collect();
    let plan = inventory_routes(controllers, &[], &ids, &[]);
    let config = AppConfig {
        zones: zones.to_vec(),
        ..Default::default()
    };
    let editor = Inventory::build(
        &config,
        &[],
        controllers,
        Bridge::External,
        Change::Idle,
        false,
    );
    let mut seen = HashSet::new();
    for (slot, pairs) in plan.route_zones {
        for (number, index) in pairs {
            let key = controllers[slot].zone_id(number as usize);
            assert!(seen.insert(key.clone()));
            let output = editor.channels.iter().find(|c| c.target.id == key).unwrap();
            assert_eq!(output.layout_id(), &ids[index]);
            assert_eq!(output.blocked, None);
        }
    }
    assert_eq!(seen.len(), zones.len());
}

#[test]
fn explicit_rescan_extends_a_saved_group_without_claiming_its_original_output() {
    let units = [controller(0, "a")];
    for key in [
        "openrgb:ram/z1",
        "openrgb:ram:port-a/z1",
        "openrgb:ram:a/z1",
    ] {
        let saved = [custom(key)];
        let auto = merge_hardware_zones(&saved, &[], &units, &[], false);
        assert_eq!(auto, saved);
        let all = merge_hardware_zones(&saved, &[], &units, &[], true);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], saved[0]);
        assert_eq!(
            all[1].id,
            if key == "openrgb:ram/z1" {
                "openrgb:ram/z0"
            } else {
                "openrgb:ram:a/z0"
            }
        );
        check_routes(&all, &units);
        for explicit in [false, true] {
            assert_eq!(merge_hardware_zones(&all, &[], &units, &[], explicit), all);
        }
    }
}

#[test]
fn both_scan_modes_keep_model_only_bindings_and_discover_only_the_new_twin() {
    let saved = [custom("openrgb:ram/z1")];
    for units in [
        [controller(0, "a"), controller(1, "b")],
        [controller(0, "b"), controller(1, "a")],
    ] {
        for explicit in [false, true] {
            let merged = merge_hardware_zones(&saved, &[], &units, &[], explicit);
            assert_eq!(merged.len(), 3);
            assert_eq!(merged[0], saved[0]);
            assert_eq!(merged[1].id, "openrgb:ram:b/z0");
            assert_eq!(merged[2].id, "openrgb:ram:b/z1");
            let a = units.iter().position(|u| u.location_key == "a").unwrap();
            assert_eq!(bindings(&units, &[], &merged, &[])[0], Some((a, 1)));
            check_routes(&merged, &units);
            assert_eq!(
                merge_hardware_zones(&merged, &[], &units, &[], explicit),
                merged
            );
        }
    }
}

#[test]
fn dismissed_aliases_and_native_ownership_are_respected_on_fresh_discovery() {
    let mut native = controller(1, "native");
    native.link.native_owned = true;
    let units = [controller(0, "a"), native];
    for key in [
        "openrgb:ram/z1",
        "openrgb:ram:port-a/z1",
        "openrgb:ram:a/z1",
    ] {
        let dismissed = [key.to_string()];
        let auto = merge_hardware_zones(&sample_case_zones(), &[], &units, &dismissed, false);
        assert_eq!(auto.len(), 1);
        assert_eq!(auto[0].id, "openrgb:ram:a/z0");
        let all = merge_hardware_zones(&auto, &[], &units, &dismissed, true);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].id, "openrgb:ram:a/z1");
        check_routes(&all, &units);
    }
}

#[test]
fn a_dormant_model_group_cannot_wake_on_a_twin_or_block_unrelated_devices() {
    let saved = [custom("openrgb:ram/z1")];
    let mut a = controller(0, "a");
    a.zones[1].led_count = 0;
    a.zones[1].setup.configured_leds = 0;
    a.led_count = 12;
    let mut keyboard = controller(2, "c");
    keyboard.slug = "keyboard".into();
    let units = [a, controller(1, "b"), keyboard];
    assert_eq!(bindings(&units, &[], &saved, &[]), [None]);
    for explicit in [false, true] {
        let merged = merge_hardware_zones(&saved, &[], &units, &[], explicit);
        assert_eq!(merged[0], saved[0]);
        assert_eq!(merged.len(), 3);
        assert_eq!(
            bindings(&units, &[], &merged, &[]),
            [None, Some((2, 0)), Some((2, 1))]
        );
        assert_eq!(
            merge_hardware_zones(&merged, &[], &units, &[], explicit),
            merged
        );
    }
}

#[test]
fn explicit_rescan_adds_the_live_sibling_of_a_dormant_saved_output() {
    let mut hub = controller(0, "a");
    hub.zones[1].led_count = 0;
    hub.zones[1].setup.configured_leds = 0;
    hub.led_count = 12;
    let hubs = [hub];
    for (saved_id, expected) in [
        ("openrgb:ram:a/z1", "openrgb:ram:a/z0"),
        ("openrgb:ram:port-a/z1", "openrgb:ram:a/z0"),
        ("openrgb:ram/z1", "openrgb:ram/z0"),
    ] {
        let saved = [custom(saved_id)];
        let auto = merge_hardware_zones(&saved, &[], &hubs, &[], false);
        assert_eq!(auto, saved);
        let merged = merge_hardware_zones(&saved, &[], &hubs, &[], true);
        assert_eq!(merged.len(), 2, "{saved_id}");
        assert_eq!(merged[0], saved[0]);
        assert_eq!(merged[1].id, expected);
        assert_eq!(bindings(&hubs, &[], &merged, &[]), [None, Some((0, 0))]);
        for explicit in [false, true] {
            assert_eq!(
                merge_hardware_zones(&merged, &[], &hubs, &[], explicit),
                merged
            );
        }
    }
    let unknown = [custom("openrgb:ram:other/z1")];
    assert_eq!(
        merge_hardware_zones(&unknown, &[], &hubs, &[], true),
        unknown
    );
}
