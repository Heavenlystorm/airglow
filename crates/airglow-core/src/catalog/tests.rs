use super::evidence::{self, Outcome};
use serde_json::{Value, json};

#[path = "../../../../hardware/build/native.rs"]
mod native;
#[path = "../../../../hardware/build/components.rs"]
mod parts;
#[path = "../../../../hardware/build/validate.rs"]
mod validate;

fn layouts() -> Vec<parts::Component> {
    native::parse(
        "components",
        include_str!("../../../../hardware/components.json"),
    )
    .unwrap()
}

fn records() -> evidence::Registry {
    native::parse(
        "evidence",
        include_str!("../../../../hardware/evidence.json"),
    )
    .unwrap()
}

#[test]
fn profiles_are_addressed_by_stable_ids_and_preserve_unknowns() {
    let source = layouts();
    assert_eq!(super::components().len(), source.len());
    for input in source {
        let p = super::component(&input.id()).unwrap();
        assert_eq!(p.model, input.model);
        assert_eq!(p.aliases, input.aliases);
        assert_eq!(p.controller, input.controller.as_deref());
        assert_eq!(p.source, input.source);
        assert_eq!(p.leds, input.leds);
        assert_eq!(format!("{:?}", p.shape), format!("{:?}", input.shape));
        assert_eq!(format!("{:?}", p.wiring), format!("{:?}", input.wiring));
        assert_eq!(p.layout.is_some(), input.layout.is_some());
    }
    let ll = super::component("corsair-ll120-rgb").unwrap();
    assert_eq!((ll.leds, ll.controller), (16, Some("1B1C:0C0B")));
    assert_eq!(super::component("corsair-sp120-rgb-elite").unwrap().leds, 8);
    let p12 = super::component("arctic-p12-pwm-pst-a-rgb").unwrap();
    assert_eq!((p12.wiring, p12.controller), (super::Wiring::Unknown, None));
    assert!(super::component("LL120").is_none());
    assert!(super::native(0x1B1C, 0x0C0B).is_none());
    assert!(super::native(0x1E71, 0x19AF).is_none());
}

#[test]
fn riing_sizes_use_the_documented_positions_per_fan() {
    for (id, count) in [
        ("thermaltake-riing-trio-12", 30),
        ("thermaltake-riing-trio-14", 30),
        ("thermaltake-riing-trio-20", 60),
        ("thermaltake-riing-quad-12", 54),
        ("thermaltake-riing-quad-14", 54),
    ] {
        assert_eq!(super::component(id).unwrap().leds, count, "{id}");
    }
    let trio = super::component("thermaltake-riing-trio-20").unwrap();
    assert!(trio.aliases.contains(&"CL-F083-PL20SW-A"));
    assert!(super::component("thermaltake-riing-quad-20").is_none());
}

#[test]
fn neon_saved_ids_resolve_to_the_same_strips_after_sku_clarification() {
    for (id, sku, count) in [
        ("phanteks-neon-m4-400mm", "PH-NELEDKT_CMBO", 28),
        ("phanteks-neon-m5-550mm", "PH-NELEDKT_M5", 38),
        ("phanteks-neon-m1-1000mm", "PH-NELEDKT_M1", 70),
    ] {
        let strip = super::component(id).unwrap();
        assert!(strip.model.contains(sku));
        assert!(strip.aliases.contains(&sku));
        assert_eq!((strip.shape, strip.leds), (super::Shape::Strip, count));
    }
}

#[test]
fn component_counts_distinguish_revisions_and_single_units() {
    for (id, count) in [
        ("nzxt-f120-rgb-26mm-ring-lit", 18),
        ("nzxt-f120-rgb-duo", 20),
        ("nzxt-f120-rgb-core", 8),
        ("nzxt-f120u-ultra-rgb", 32),
        ("nzxt-rgb-underglow-200mm", 10),
        ("nzxt-rgb-underglow-300mm", 15),
        ("corsair-icue-ls100-250mm", 15),
        ("corsair-icue-ls100-450mm", 27),
        ("cooler-master-masterfan-mf120-halo-2", 24),
        ("arctic-p14-pwm-pst-a-rgb", 12),
        ("be-quiet-light-wings-140mm-pwm-reverse", 20),
        ("fractal-design-prisma-al-18-argb-pwm", 12),
    ] {
        let part = super::component(id).unwrap();
        assert_eq!(part.leds, count, "{id}");
        assert_eq!(part.controller, None);
        assert_eq!(part.wiring, super::Wiring::Unknown);
    }
    // The hub-lit 2026 versions reuse these names and have conflicting counts.
    for name in ["NZXT F120 RGB", "NZXT F140 RGB"] {
        assert!(
            super::components()
                .iter()
                .all(|part| part.model != name && !part.aliases.contains(&name))
        );
    }
}

#[test]
fn mixed_nzxt_detector_keeps_the_correct_owner_on_both_platforms() {
    let (_, _, windows) = native::read(false).unwrap();
    let (_, _, linux) = native::read(true).unwrap();
    let shared = "NZXT RGB & Fan Controller";
    assert!(!windows.iter().any(|d| d == shared));
    assert!(linux.iter().any(|d| d == shared));
    assert_eq!(windows.len(), 6);
    assert_eq!(linux.len(), 7);
    for detector in &windows {
        assert!(linux.contains(detector));
    }
    assert!(linux.iter().all(|d| !d.contains("six-channel")));
    let here = if cfg!(target_os = "linux") {
        linux
    } else {
        windows
    };
    assert_eq!(here, airglow_setup::openrgb::NATIVE_DETECTORS);
    let hub = super::native(0x1E71, 0x2022).unwrap();
    assert_eq!((hub.model, hub.rgb, hub.pwm), ("NZXT Control Hub", 5, 5));
    assert!(hub.aliases.contains(&"NZXT RGB & Fan Controller 2024"));
    for (pid, rgb) in [
        (0x2009, 2),
        (0x200E, 2),
        (0x2010, 2),
        (0x2011, 0),
        (0x2019, 0),
        (0x201F, 0),
        (0x2020, 6),
    ] {
        let d = super::native(0x1E71, pid).unwrap();
        assert_eq!(
            (d.model, d.rgb, d.pwm),
            ("NZXT RGB & Fan Controller", rgb, 3)
        );
    }
}

#[test]
fn unsupported_protocol_duplicates_and_unsafe_ownership_fail_validation() {
    let (mut products, mut profiles, _) = native::read(false).unwrap();
    profiles.native_models[0].protocol_version = 2;
    assert!(native::validate(&products, &profiles, false).is_err());
    profiles.native_models[0].protocol_version = 1;
    let hybrid = products.iter_mut().find(|p| p.id == "1E71:2011").unwrap();
    hybrid.rgb = 6;
    assert!(native::validate(&products, &profiles, true).is_err());
    products
        .iter_mut()
        .find(|p| p.id == "1E71:2011")
        .unwrap()
        .rgb = 0;
    products[0].id = products[1].id.clone();
    assert!(native::validate(&products, &profiles, true).is_err());
    for bad in [
        "0000:19AF",
        "0b05:19af",
        "1E71:*",
        "1E71:2022:0001",
        "1E71:2022:",
    ] {
        assert!(native::usb(bad).is_none());
    }
}

#[test]
fn reject_ambiguous_names_unknown_controllers_and_invalid_component_profiles() {
    let (products, profiles, _) = native::read(false).unwrap();
    let mut list = layouts();
    let check = |rows: &[parts::Component]| parts::validate(rows, &products, &profiles);
    check(&list).unwrap();
    list[0].aliases.push("sp-120 RGB elite".into());
    assert!(check(&list).is_err());
    list[0].aliases.pop();
    list[0].id = Some(list[1].id());
    assert!(check(&list).is_err());
    list[0].id = None;
    for invalid in [0, 513] {
        list[0].leds = invalid;
        assert!(check(&list).is_err());
    }
    list[0].leds = 16;
    list[0].controller = Some("1E71:2011".into());
    assert!(check(&list).is_err());
    list[0].controller = None;
    list[0].source = "file:///tmp/fixture".into();
    assert!(check(&list).is_err());
    let mut row: Value =
        serde_json::from_str::<Value>(include_str!("../../../../hardware/components.json"))
            .unwrap()[0]
            .take();
    row["script"] = json!("not executable");
    assert!(serde_json::from_value::<parts::Component>(row).is_err());
}

#[test]
fn layout_requires_complete_permutation_and_distinct_bounded_coordinates() {
    let (products, profiles, _) = native::read(false).unwrap();
    let mut rows = layouts();
    rows[0].leds = 2;
    let mut layout = parts::Layout {
        order: vec![1, 0],
        coordinates: vec![[0, 1000], [500, 0]],
        source: rows[0].source.clone(),
    };
    let mut check = |p: &parts::Layout| {
        rows[0].layout = Some(p.clone());
        parts::validate(&rows, &products, &profiles).is_ok()
    };
    assert!(check(&layout));
    for bad in [vec![0], vec![0, 0], vec![0, 2]] {
        layout.order = bad;
        assert!(!check(&layout));
    }
    layout.order = vec![0, 1];
    for bad in [vec![[0, 0]], vec![[0, 0], [0, 0]], vec![[1001, 0], [0, 0]]] {
        layout.coordinates = bad;
        assert!(!check(&layout));
    }
}

#[test]
fn native_test_claims_need_exact_platform_revision_and_backend() {
    let (products, _, _) = native::read(false).unwrap();
    let original = records();
    validate::evidence(&original, &products).unwrap();
    assert_eq!(super::evidence().len(), original.tests.len());
    let index = original
        .tests
        .iter()
        .position(|t| t.id == "windows-nzxt-2022-reference")
        .unwrap();
    assert_eq!(original.tests[index].results.rpm, Outcome::Untested);
    for change in 0..5 {
        let mut data = records();
        let t = &mut data.tests[index];
        match change {
            0 => t.platform = evidence::Platform::Linux,
            1 => t.backend = evidence::Backend::Openrgb,
            2 => t.hardware_id = Some("1E71:2020".into()),
            3 => t.results.detection = Outcome::Failed,
            _ => t.results.static_color = Outcome::Partial,
        }
        if change == 4 {
            t.limitations.clear();
        }
        assert!(validate::evidence(&data, &products).is_err());
    }
}

#[test]
fn partial_physical_result_needs_provenance_and_complete_pci_identity() {
    let (products, _, _) = native::read(false).unwrap();
    let fixture = json!({
        "id":"fixture-pci","kind":"physical","hardware_id":"10DE:2786:1458:40E6",
        "model":"Fixture graphics board","connection":"pci","platform":"linux",
        "os_version":"Ubuntu 24.04","app_version":"3.4.1","backend":"openrgb",
        "backend_version":"1.1","date":"2024-02-29","steps":["Run the fixture."],
        "results":{"detection":"works","live_effects":"partial","reconnect":"failed"},
        "limitations":["Only the first zone reacted."],"source":"https://example.org/fixture"
    });
    let check = |value: Value| {
        let mut data = records();
        let Ok(t) = serde_json::from_value(value) else {
            return false;
        };
        data.tests.push(t);
        validate::evidence(&data, &products).is_ok()
    };
    assert!(check(fixture.clone()));
    for (key, value) in [
        ("hardware_id", json!("10DE:2786")),
        ("hardware_id", json!(null)),
        ("usb_interface", json!(0)),
        ("limitations", json!([])),
        ("steps", json!([])),
        ("date", json!("2026-02-29")),
        ("date", json!(null)),
        ("backend_version", json!(null)),
        ("results", json!({"detection":"requested"})),
        ("results", json!({"rgb":"works"})),
        ("results", json!({"rpm":"works"})),
        ("app_version", json!("3.x")),
        ("source", json!("https://owner:secret@example.org/log")),
        ("id", json!("windows-nzxt-2022-reference")),
        ("serial", json!("redacted")),
    ] {
        let mut bad = fixture.clone();
        bad[key] = value;
        assert!(!check(bad), "accepted {key}");
    }
}
