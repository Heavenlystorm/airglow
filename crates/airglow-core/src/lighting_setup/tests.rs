use super::*;
use crate::{config::ConfigStore, openrgb::parse_controller_data};

fn node(configured: bool) -> OpenRgbControllerMeta {
    let descriptor: &[u8] = if configured {
        include_bytes!("../openrgb/fixtures/node-pro-v5-12.bin")
    } else {
        include_bytes!("../openrgb/fixtures/node-pro-v5-0.bin")
    };
    let mut meta = parse_controller_data(0, descriptor, 5).0;
    meta.link.server_protocol = 6;
    meta.link.session_id = 23;
    meta
}

fn native() -> [HidControllerSpec; 1] {
    [HidControllerSpec {
        id: "nzxt-2022-sample".into(),
        path_alias: None,
        name: "NZXT Control Hub".into(),
        vid: 0x1e71,
        pid: 0x2022,
        rgb_channels: 5,
        fan_ports: 5,
        online: true,
        is_nzxt: true,
        is_asus_aura: false,
        aura_onboard_leds: 0,
    }]
}

#[test]
fn aura_onboard_is_opt_in_and_keeps_saved_headers_and_sdk_ownership() {
    let mut cfg = independent();
    let mut hid = [HidControllerSpec {
        id: "asus-19af-12345678".into(),
        path_alias: Some("asus-19af-12345678-abcdef12".into()),
        name: "ASUS Aura USB".into(),
        vid: devices::ASUS_VID,
        pid: devices::ASUS_AURA_19AF_PID,
        rgb_channels: 3,
        fan_ports: 0,
        online: true,
        is_nzxt: false,
        is_asus_aura: true,
        aura_onboard_leds: 0,
    }];
    // Three 4.0.2 headers, including a disabled channel and a custom name.
    cfg.zones = geometry::synthesize_hardware_zones(&hid, &[]);
    cfg.zones[1].enabled = false;
    cfg.zones[2].name = "Radiator".into();
    cfg.zones.swap(0, 2);
    let previous = cfg.zones.clone();
    hid[0].rgb_channels = 4;
    hid[0].aura_onboard_leds = 1;
    let mut duplicate = node(true);
    duplicate.usb_vid_pid = Some((hid[0].vid, hid[0].pid));
    let sdk = [duplicate];
    let scan =
        |cfg: &AppConfig| Inventory::build(cfg, &hid, &sdk, Bridge::Managed, Change::Idle, false);
    let merge = |cfg: &AppConfig, explicit| {
        geometry::merge_hardware_zones(&cfg.zones, &hid, &sdk, &cfg.dismissed_zone_ids, explicit)
    };
    assert_eq!(merge(&cfg, false), previous);
    let all = geometry::synthesize_hardware_zones(&hid, &sdk);
    assert_eq!(all.len(), 4);
    assert_eq!(
        geometry::merge_discovered_zones_auto(&[], &all, Vec::<String>::new()).len(),
        3
    );
    let inv = scan(&cfg);
    assert_eq!(
        inv.channels[..3]
            .iter()
            .map(|c| c.output.as_str())
            .collect::<Vec<_>>(),
        ["ARGB 1", "ARGB 2", "ARGB 3"]
    );
    assert!(
        inv.channels[..3]
            .iter()
            .all(|c| c.configured.is_none() && c.limit == 255)
    );
    assert_eq!(inv.channels.len(), 4 + sdk[0].zones.len());
    assert!(inv.channels[4..].iter().all(|c| c.blocked.is_some()));
    let board = &inv.channels[3];
    assert_eq!(board.output, "Onboard LEDs");
    assert_eq!((board.min, board.limit, board.configured), (1, 1, Some(1)));
    assert!(board.fixed_native() && !board.adjustable);
    let target = board.target.clone();
    assert_eq!(target.id, "asus-19af-12345678-abcdef12/mainboard");
    let now = Instant::now();
    apply(
        Action::Include(target.clone()),
        &mut cfg,
        &inv,
        &hid,
        &sdk,
        now,
    )
    .unwrap();
    assert_eq!(cfg.zones.len(), 4);
    assert_eq!(cfg.zones[..3], previous);
    assert_eq!(cfg.zones[3].id, target.id);
    assert_eq!(cfg.zones[3].layout.total_leds(), 1);
    assert_eq!(merge(&cfg, true), cfg.zones);
    let mut layout = AccessoryLayout::from_zone(&cfg.zones[3]).unwrap();
    assert_eq!(board.validate(&layout, false), Ok(1));
    let save = Action::Save {
        target: target.clone(),
        layout: layout.clone(),
        confirmed: true,
    };
    assert!(apply(save, &mut cfg, &inv, &hid, &sdk, now).is_err());
    assert!(cfg.accessories.is_empty());
    cfg.scene.on = true;
    cfg.scene.brightness = 32;
    let check = Action::Check {
        target: target.clone(),
        layout: layout.clone(),
    };
    assert!(matches!(
        apply(check, &mut cfg, &inv, &hid, &sdk, now),
        Ok(Effect::Check(_))
    ));
    layout.leds = 2;
    assert!(board.validate(&layout, true).is_err());
    let remove = Action::SetUnused {
        target: target.clone(),
        unused: true,
    };
    apply(remove, &mut cfg, &inv, &hid, &sdk, now).unwrap();
    let mut loaded: AppConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
    loaded.normalize();
    let removed = scan(&loaded);
    assert!(removed.resolve(&target).unwrap().dismissed);
    assert_eq!(merge(&loaded, false), previous);
    let restore = Action::SetUnused {
        target: target.clone(),
        unused: false,
    };
    apply(restore, &mut loaded, &removed, &hid, &sdk, now).unwrap();
    assert_eq!(merge(&loaded, false), previous);
    let restored = merge(&loaded, true);
    assert_eq!(restored.len(), 4);
    assert_eq!(restored[3].id, target.id);
    hid[0].aura_onboard_leds = 0;
    hid[0].rgb_channels = 3;
    let missing = Inventory::build(&loaded, &hid, &sdk, Bridge::Managed, Change::Idle, false);
    assert!(missing.resolve(&target).is_err());
}

fn inventory(config: &AppConfig, meta: &OpenRgbControllerMeta, bridge: Bridge) -> Inventory {
    Inventory::build(
        config,
        &[],
        std::slice::from_ref(meta),
        bridge,
        Change::Idle,
        false,
    )
}

fn arctic(units: usize, mirrored: bool) -> AccessoryLayout {
    let part = catalog::components()
        .iter()
        .find(|p| p.model == "ARCTIC P12 PWM PST A-RGB")
        .unwrap();
    AccessoryLayout {
        profile: Some(part.id.to_owned()),
        ring: true,
        leds: 12,
        units,
        mirrored,
    }
}

fn independent() -> AppConfig {
    AppConfig {
        zones: vec![],
        ..Default::default()
    }
}

#[test]
fn empty_channels_are_visible_but_no_layout_or_color_writes_are_inferred() {
    let mut config = independent();
    let meta = node(false);
    let inv = inventory(&config, &meta, Bridge::Managed);
    assert_eq!(inv.channels.len(), 2);
    let header = &inv.channels[1];
    let target = header.target.clone();
    assert_eq!(header.output, "Corsair RGB Header 2");
    assert_eq!(header.status(), "Set up LEDs");
    assert_eq!(header.limit, 204);
    let now = Instant::now();
    for action in [
        Action::Include(target.clone()),
        Action::Check {
            target: target.clone(),
            layout: arctic(1, false),
        },
        Action::Save {
            target: target.clone(),
            layout: arctic(1, false),
            confirmed: true,
        },
        Action::Resize {
            target: target.clone(),
            count: 12,
            confirmed: false,
        },
        Action::Resize {
            target: target.clone(),
            count: 205,
            confirmed: true,
        },
        Action::Resize {
            target: target.clone(),
            count: 0,
            confirmed: true,
        },
    ] {
        assert!(
            apply(
                action,
                &mut config,
                &inv,
                &[],
                std::slice::from_ref(&meta),
                now
            )
            .is_err()
        );
    }
    let request = Action::Resize {
        target: target.clone(),
        count: 12,
        confirmed: true,
    };
    let Ok(Effect::Resize(req)) = apply(
        request.clone(),
        &mut config,
        &inv,
        &[],
        std::slice::from_ref(&meta),
        now,
    ) else {
        panic!("confirmed request should be submitted")
    };
    assert_eq!((req.zone_index, req.led_count), (1, 12));
    assert!(config.zones.is_empty() && config.accessories.is_empty());
    let mut replaced = meta.clone();
    replaced.link.session_id += 1;
    assert!(apply(request, &mut config, &inv, &[], &[replaced], now).is_err());
}

#[test]
fn private_profile_control_never_transfers_to_another_server_or_session() {
    let mut config = independent();
    let meta = node(false);
    let inv = inventory(&config, &meta, Bridge::Managed);
    let target = inv.channels[0].target.clone();
    let action = Action::Resize {
        target: target.clone(),
        count: 12,
        confirmed: true,
    };
    for bridge in [Bridge::External, Bridge::Checking, Bridge::Offline] {
        let other = inventory(&config, &meta, bridge);
        assert!(other.channels.iter().all(|c| !c.adjustable));
        assert!(
            apply(
                action.clone(),
                &mut config,
                &other,
                &[],
                std::slice::from_ref(&meta),
                Instant::now()
            )
            .is_err()
        );
    }
    let mut duplicate = inv.clone();
    duplicate.channels.push(duplicate.channels[0].clone());
    assert!(duplicate.resolve(&target).is_err());
    let mut pending = inv.clone();
    pending.change = Change::Applying {
        id: target.id.clone(),
        count: 12,
    };
    assert!(
        apply(
            action.clone(),
            &mut config,
            &pending,
            &[],
            std::slice::from_ref(&meta),
            Instant::now()
        )
        .is_err()
    );
    let mut changed = meta;
    changed.link.session_id += 1;
    assert!(
        inventory(&config, &changed, Bridge::Managed)
            .resolve(&target)
            .is_err()
    );
    changed.remote_sdk = true;
    assert!(
        inventory(&config, &changed, Bridge::Managed)
            .channels
            .iter()
            .all(|c| !c.adjustable)
    );
}

#[test]
fn deliberate_zero_fixed_firmware_and_native_routes_have_distinct_reasons() {
    let config = independent();
    let mut meta = node(false);
    meta.zones[1].setup.flags |= 1 << 12;
    let inv = inventory(&config, &meta, Bridge::Managed);
    assert_eq!(inv.channels[1].status(), "Unused");
    assert!(inv.channels[1].adjustable);
    meta.zones[1].setup.flags = 1;
    meta.zones[0].setup.flags = 0;
    let inv = inventory(&config, &meta, Bridge::Managed);
    assert!(
        inv.channels[0]
            .blocked
            .as_ref()
            .unwrap()
            .contains("no manual")
    );
    assert!(
        inv.channels[1]
            .blocked
            .as_ref()
            .unwrap()
            .contains("firmware")
    );
    meta.link.native_owned = true;
    let inv = inventory(&config, &meta, Bridge::Managed);
    assert!(
        inv.channels
            .iter()
            .all(|c| !c.adjustable && c.blocked.as_ref().unwrap().contains("native"))
    );
}

#[test]
fn explicit_include_and_restore_touch_only_the_selected_output() {
    let mut config = independent();
    let meta = [node(true)];
    let discovery = |cfg: &AppConfig| inventory(cfg, &meta[0], Bridge::Managed);
    let first = discovery(&config).channels[0].target.clone();
    let second = discovery(&config).channels[1].target.clone();
    let act = |cfg: &mut AppConfig, action| {
        let inventory = discovery(cfg);
        apply(action, cfg, &inventory, &[], &meta, Instant::now())
    };
    assert!(
        act(
            &mut config,
            Action::SetUnused {
                target: first.clone(),
                unused: true
            }
        )
        .is_ok()
    );
    assert!(act(&mut config, Action::Include(second.clone())).is_ok());
    assert!(act(&mut config, Action::Include(second.clone())).is_err());
    assert_eq!(config.zones[0].id, second.id);
    assert!(
        act(
            &mut config,
            Action::Save {
                target: second.clone(),
                layout: arctic(2, true),
                confirmed: true
            }
        )
        .is_ok()
    );
    assert!(config.accessories.contains_key(&second.id));
    assert!(
        act(
            &mut config,
            Action::SetUnused {
                target: second.clone(),
                unused: true
            }
        )
        .is_ok()
    );
    assert!(!config.accessories.contains_key(&second.id));
    assert!(config.zones.is_empty());
    assert!(act(&mut config, Action::Include(second.clone())).is_err());
    assert!(
        act(
            &mut config,
            Action::SetUnused {
                target: second.clone(),
                unused: false
            }
        )
        .is_ok()
    );
    assert_eq!(config.dismissed_zone_ids, vec![first.id]);
    assert!(act(&mut config, Action::Include(second.clone())).is_ok());
    config.zones.push(config.zones[0].clone());
    assert!(act(&mut config, Action::Include(second.clone())).is_err());
    assert!(
        act(
            &mut config,
            Action::SetUnused {
                target: second,
                unused: true
            }
        )
        .is_err()
    );
}

#[test]
fn confirmed_accessory_persists_without_replaying_or_inventing_a_count() {
    let mut config = independent();
    let meta = node(true);
    let inv = inventory(&config, &meta, Bridge::Managed);
    let id = meta.zone_id(1);
    let target = inv.channels[1].target.clone();
    let act = |cfg: &mut AppConfig, action| {
        apply(
            action,
            cfg,
            &inv,
            &[],
            std::slice::from_ref(&meta),
            Instant::now(),
        )
    };
    assert!(act(&mut config, Action::Include(target.clone())).is_ok());
    let layout = arctic(3, true);
    assert!(
        act(
            &mut config,
            Action::Save {
                target: target.clone(),
                layout: layout.clone(),
                confirmed: false
            }
        )
        .is_err()
    );
    assert!(config.accessories.is_empty());
    assert!(
        act(
            &mut config,
            Action::Save {
                target: target.clone(),
                layout: arctic(3, false),
                confirmed: true
            }
        )
        .is_err()
    );
    assert!(
        act(
            &mut config,
            Action::Save {
                target: target.clone(),
                layout: layout.clone(),
                confirmed: true
            }
        )
        .is_ok()
    );
    let path = std::env::temp_dir().join(format!(
        "airglow-layout-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    ConfigStore::new(&path).save(&config).unwrap();
    let mut loaded = ConfigStore::new(&path).load_or_default();
    std::fs::remove_file(path.join("config.json")).unwrap();
    std::fs::remove_dir(path).unwrap();
    assert_eq!(loaded.accessories.get(&id), Some(&layout));
    assert_eq!(loaded.zones[0].layout.total_leds(), 12);
    let cold = inventory(&loaded, &node(false), Bridge::Managed);
    assert_eq!(cold.change, Change::Idle);
    assert_eq!(cold.channels[1].configured, Some(0));
    assert!(cold.channels[1].validate(&layout, false).is_err());
    loaded.accessories.get_mut(&id).unwrap().leds = 13;
    loaded.normalize();
    assert!(loaded.accessories.is_empty());
    let mut json = serde_json::to_value(&loaded).unwrap();
    json.as_object_mut().unwrap().remove("accessories");
    assert!(
        serde_json::from_value::<AppConfig>(json)
            .unwrap()
            .accessories
            .is_empty()
    );
}

#[test]
fn native_sizing_respects_each_output_bound_and_preserves_pose() {
    let mut config = independent();
    let hardware = native();
    config.zones = geometry::synthesize_hardware_zones(&hardware, &[]);
    let inv = Inventory::build(
        &config,
        &hardware,
        &[],
        Bridge::Offline,
        Change::Idle,
        false,
    );
    let ch = &inv.channels[0];
    assert_eq!(ch.limit, 40);
    assert_eq!(inv.channels.len(), 5);
    assert!(ch.validate(&arctic(4, false), true).is_err());
    let mut zone = config.zones[0].clone();
    assert!(matches!(zone.layout, ZoneLayout::Strip { .. }));
    let original = zone.layout.center();
    for (mirrored, total) in [(true, 12), (false, 36)] {
        let layout = arctic(3, mirrored);
        layout.apply_to(&mut zone).unwrap();
        assert_eq!(zone.layout.total_leds(), total);
        assert!(layout.matches(&zone));
        assert_eq!(zone.layout.center(), original);
    }
    let mut invalid = arctic(2, true);
    invalid.units = usize::MAX;
    assert!(invalid.positions().is_err());
    invalid.units = 1;
    invalid.leds = 13;
    assert!(invalid.positions().is_err());
    invalid.profile = Some("unknown-future-part".into());
    assert!(invalid.positions().is_err());
    invalid.profile = None;
    invalid.ring = false;
    invalid.leds = 512;
    assert_eq!(invalid.positions().unwrap(), 512);
    invalid.units = 2;
    invalid.mirrored = false;
    assert!(invalid.positions().is_err());
}

#[test]
fn color_check_uses_only_the_selected_output_while_enabled_and_never_saves() {
    let mut cfg = independent();
    cfg.scene.on = true;
    cfg.scene.brightness = 40;
    let hid = native();
    cfg.zones = geometry::synthesize_hardware_zones(&hid, &[]);
    let inv = Inventory::build(&cfg, &hid, &[], Bridge::Offline, Change::Idle, false);
    let target = inv.channels[0].target.clone();
    let now = Instant::now();
    let action = Action::Check {
        target: target.clone(),
        layout: arctic(2, false),
    };
    let original = cfg.zones[0].clone();
    let Ok(Effect::Check(mut test)) = apply(action.clone(), &mut cfg, &inv, &hid, &[], now) else {
        panic!("test should start")
    };
    assert_eq!(test.target, target);
    let mut colors = vec![[255, 0, 0]; 300];
    test.paint(now, &mut colors);
    assert_eq!(colors.len(), 24);
    assert_eq!(colors[0], [0, 92, 0]);
    assert_eq!(colors[23], [0, 22, 112]);
    test.paint(now + Duration::from_secs(3), &mut colors);
    assert_eq!(colors.iter().filter(|&&c| c == [74; 3]).count(), 1);
    assert_eq!(colors[12], [74; 3]);
    test.positions = 1;
    test.paint(now + Duration::from_secs(4), &mut colors);
    assert_eq!(colors, vec![[0, 22, 112]]);
    assert_eq!(cfg.zones[0].layout, original.layout);
    assert!(cfg.accessories.is_empty());
    cfg.zones[0].enabled = false;
    assert!(apply(action.clone(), &mut cfg, &inv, &hid, &[], now).is_err());
    cfg.zones[0].enabled = true;
    cfg.scene.on = false;
    assert!(apply(action, &mut cfg, &inv, &hid, &[], now).is_err());
}

#[test]
fn all_catalog_parts_validate_with_both_wiring_options() {
    for profile in catalog::components() {
        for mirrored in [true, false] {
            let layout = AccessoryLayout {
                profile: Some(profile.id.into()),
                ring: profile.shape == Shape::Ring,
                leds: profile.leds,
                units: 2,
                mirrored,
            };
            assert_eq!(
                layout.positions().unwrap(),
                profile.leds * if mirrored { 1 } else { 2 }
            );
        }
    }
}

fn included_node() -> (AppConfig, OpenRgbControllerMeta) {
    let mut cfg = independent();
    let m = node(true);
    cfg.zones = geometry::synthesize_hardware_zones(&[], std::slice::from_ref(&m));
    assert_eq!(cfg.zones.len(), 1);
    (cfg, m)
}

#[test]
fn historical_path_and_model_only_layouts_keep_their_key_when_saved_checked_or_removed() {
    for legacy in [true, false] {
        let (mut cfg, mut meta) = included_node();
        cfg.scene.on = true;
        cfg.scene.brightness = 32;
        meta.link.location_alias = Some("old-port".to_owned());
        let old = if legacy {
            format!("openrgb:{}/z1", meta.slug)
        } else {
            format!("openrgb:{}:old-port/z1", meta.slug)
        };
        cfg.zones[0].id = old.clone();
        let inv = inventory(&cfg, &meta, Bridge::Managed);
        let target = inv.channels[1].target.clone();
        assert_ne!(target.id, old);
        assert_eq!(*inv.channels[1].layout_id(), old);
        let act = |cfg: &mut AppConfig, action| {
            let inv = inventory(cfg, &meta, Bridge::Managed);
            apply(
                action,
                cfg,
                &inv,
                &[],
                std::slice::from_ref(&meta),
                Instant::now(),
            )
        };
        assert!(act(&mut cfg, Action::Include(target.clone())).is_err());
        let layout = arctic(2, true);
        assert!(
            act(
                &mut cfg,
                Action::Save {
                    target: target.clone(),
                    layout: layout.clone(),
                    confirmed: true
                }
            )
            .is_ok()
        );
        assert_eq!(cfg.accessories.get(&old), Some(&layout));
        let Ok(Effect::Check(check)) = act(
            &mut cfg,
            Action::Check {
                target: target.clone(),
                layout,
            },
        ) else {
            panic!("missing route")
        };
        assert_eq!(check.target, target);
        assert_eq!(check.layout_id, old);
        assert!(
            act(
                &mut cfg,
                Action::SetUnused {
                    target: target.clone(),
                    unused: true
                }
            )
            .is_ok()
        );
        assert!(cfg.accessories.is_empty() && cfg.zones.is_empty());
        assert_eq!(cfg.dismissed_zone_ids, std::slice::from_ref(&target.id));
        cfg.dismissed_zone_ids = vec![old, meta.zone_id(0)];
        assert!(
            act(
                &mut cfg,
                Action::SetUnused {
                    target,
                    unused: false
                }
            )
            .is_ok()
        );
        assert_eq!(cfg.dismissed_zone_ids, [meta.zone_id(0)]);
    }
}

#[test]
fn adding_a_legacy_sibling_never_moves_the_existing_output_even_if_the_server_has_twins() {
    let (mut cfg, mut m) = included_node();
    let old = format!("openrgb:{}/z1", m.slug);
    cfg.zones[0].id = old.clone();
    m.zones[0].led_count = 12;
    m.led_count = 24;
    let mut second = m.clone();
    second.index += 1;
    second.location_key = "zzz-secondary".to_owned();
    m.location_key = "aaa-primary".to_owned();
    let target = inventory(&cfg, &m, Bridge::Managed).channels[0]
        .target
        .clone();
    let both = [m.clone(), second];
    let inv = Inventory::build(&cfg, &[], &both, Bridge::Managed, Change::Idle, false);
    assert!(inv.channels[0].controller.ends_with("#1"));
    assert_eq!(inv.channels[0].controller, inv.channels[1].controller);
    assert!(inv.channels[2].controller.ends_with("#2"));
    assert_eq!(*inv.channels[1].layout_id(), old);
    assert_eq!(inv.channels[3].layout_id(), &inv.channels[3].target.id);
    assert!(
        apply(
            Action::Include(target.clone()),
            &mut cfg,
            &inv,
            &[],
            &both,
            Instant::now()
        )
        .is_err()
    );
    assert_eq!(cfg.zones.len(), 1);
    let inv = inventory(&cfg, &m, Bridge::Managed);
    assert!(
        apply(
            Action::Include(target),
            &mut cfg,
            &inv,
            &[],
            std::slice::from_ref(&m),
            Instant::now()
        )
        .is_ok()
    );
    assert_eq!(cfg.zones[1].id, format!("openrgb:{}/z0", m.slug));
    let ids: Vec<_> = cfg.zones.iter().map(|z| z.id.clone()).collect();
    let after = routes::routes(&[m], &[], &ids, &[]);
    assert_eq!(after.get(&(0, 1)), Some(&old.as_str()));
    assert_eq!(after.len(), 2);
}

#[test]
fn activating_or_removing_a_hub_cannot_steal_a_model_only_group() {
    let (mut cfg, mut current) = included_node();
    cfg.zones[0].id = format!("openrgb:{}/z1", current.slug);
    let mut empty = node(false);
    empty.location_key = "aaa-first".into();
    current.index = 1;
    current.location_key = "zzz-active".into();
    let inventory = [empty, current];
    let inv = Inventory::build(&cfg, &[], &inventory, Bridge::Managed, Change::Idle, false);
    let target = inv.channels[0].target.clone();
    assert!(
        apply(
            Action::Resize {
                target: target.clone(),
                count: 12,
                confirmed: true
            },
            &mut cfg,
            &inv,
            &[],
            &inventory,
            Instant::now()
        )
        .is_err()
    );
    let mut inventory = inventory;
    inventory[0].zones[0].led_count = 12;
    inventory[0].led_count = 12;
    let mut explicit = cfg.zones[0].clone();
    explicit.id = target.id.clone();
    cfg.zones.push(explicit);
    let inv = Inventory::build(&cfg, &[], &inventory, Bridge::Managed, Change::Idle, false);
    assert!(
        apply(
            Action::SetUnused {
                target,
                unused: true
            },
            &mut cfg,
            &inv,
            &[],
            &inventory,
            Instant::now()
        )
        .is_err()
    );
    assert_eq!(cfg.zones.len(), 2);
    assert!(cfg.dismissed_zone_ids.is_empty());
}

#[test]
fn cold_start_zero_retains_the_older_layout_without_enabling_a_write() {
    let (mut cfg, _) = included_node();
    let m = node(false);
    cfg.zones[0].id = format!("openrgb:{}/z1", m.slug);
    let inv = inventory(&cfg, &m, Bridge::Managed);
    assert_eq!(inv.channels[1].layout_id(), &cfg.zones[0].id);
    assert!(inv.channels[1].needs_setup());
    assert!(inv.channels[1].validate(&arctic(1, false), false).is_err());
    let mut duplicate = cfg.zones[0].clone();
    duplicate.id = m.zone_id(1);
    cfg.zones.push(duplicate);
    let inv = inventory(&cfg, &m, Bridge::Managed);
    assert!(inv.channels[1].blocked.is_some());
    assert!(!inv.channels[1].adjustable);
}

#[test]
fn damaged_optional_layout_cannot_reset_fan_settings_or_intact_siblings() {
    let (mut cfg, _) = included_node();
    let mut second = cfg.zones[0].clone();
    second.id = "other".into();
    cfg.zones.push(second);
    let id = cfg.zones[0].id.clone();
    let layout = arctic(1, false);
    layout.apply_to(&mut cfg.zones[0]).unwrap();
    cfg.accessories.insert(id.clone(), layout.clone());
    cfg.fan_channels.insert(
        "one".into(),
        crate::config::FanChannelMode::Steady { duty: 73 },
    );
    let mut raw = serde_json::to_value(&cfg).unwrap();
    raw["accessories"]["other"] = serde_json::json!({"leds":"bad", "profile":55});
    let mut restored: AppConfig = serde_json::from_value(raw.clone()).unwrap();
    restored.normalize();
    assert_eq!(restored.accessories.get(&id), Some(&layout));
    assert_eq!(restored.accessories.len(), 1);
    assert_eq!(cfg.fan_channels, restored.fan_channels);
    for malformed in [
        serde_json::Value::Null,
        serde_json::json!([]),
        serde_json::json!(42),
    ] {
        raw["accessories"] = malformed;
        let restored: AppConfig = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(cfg.fan_channels, restored.fan_channels);
        assert!(restored.accessories.is_empty());
    }
}

#[test]
fn devices_remove_never_retargets_legacy_groups_or_mutes_a_twin() {
    let (mut cfg, mut a) = included_node();
    let mut b = a.clone();
    a.location_key = "a".into();
    a.zones[0].led_count = 12;
    a.led_count += 12;
    b.index = 1;
    b.location_key = "b".into();
    let old = format!("openrgb:{}/z1", a.slug);
    cfg.zones[0].id = old.clone();
    let mut zone = cfg.zones[0].clone();
    zone.id = a.zone_id(0);
    cfg.zones.push(zone);
    let hubs = [a, b];
    // Deleting A0 frees the first slot and would silently move B1 to A1.
    assert!(remove_zone(&mut cfg, 1, &[], &hubs, &Change::Idle).is_err());
    assert_eq!(cfg.zones.len(), 2);
    assert!(cfg.dismissed_zone_ids.is_empty());
    assert!(
        remove_zone(
            &mut cfg,
            0,
            &[],
            &hubs,
            &Change::Applying {
                id: hubs[0].zone_id(0),
                count: 10
            }
        )
        .is_err()
    );
    assert_eq!(cfg.zones.len(), 2);
    // Deleting the model-only key must dismiss only its actual owner.
    let mut a1 = cfg.zones[0].clone();
    a1.id = hubs[0].zone_id(1);
    cfg.zones.push(a1);
    let removed = remove_zone(&mut cfg, 0, &[], &hubs, &Change::Idle).unwrap();
    assert_eq!(removed.id, old);
    assert_eq!(cfg.dismissed_zone_ids, [hubs[1].zone_id(1)]);
    let ids: Vec<_> = cfg.zones.iter().map(|z| z.id.clone()).collect();
    let actual = routes::routes(&hubs, &[], &ids, &cfg.dismissed_zone_ids);
    assert_eq!(actual.len(), 2);
    assert_eq!(actual[&(0, 1)], hubs[0].zone_id(1));
}

#[test]
fn devices_remove_preserves_an_offline_twin_and_live_matrix_assignments() {
    let (mut cfg, mut meta) = included_node();
    meta.location_key = "a".into();
    meta.zones[1].zone_type = OpenRgbZoneType::Matrix;
    let legacy = format!("openrgb:{}/z1", meta.slug);
    cfg.zones[0].id = legacy.clone();
    let mut explicit = cfg.zones[0].clone();
    explicit.id = meta.zone_id(1);
    cfg.zones.push(explicit);
    let original = cfg.clone();
    remove_zone(&mut cfg, 0, &[], &[], &Change::Idle).unwrap();
    assert!(cfg.dismissed_zone_ids.is_empty());
    assert_eq!(cfg.zones[0].id, meta.zone_id(1));
    let mut cfg = original;
    // The duplicate wildcard has no active route because the explicit
    // layout already owns this matrix. Removing it must preserve the route.
    remove_zone(&mut cfg, 0, &[], std::slice::from_ref(&meta), &Change::Idle).unwrap();
    assert!(cfg.dismissed_zone_ids.is_empty());
    assert_eq!(cfg.zones.len(), 1);
    remove_zone(&mut cfg, 0, &[], std::slice::from_ref(&meta), &Change::Idle).unwrap();
    assert_eq!(cfg.dismissed_zone_ids, [meta.zone_id(1)]);
    assert!(cfg.zones.is_empty());
}

#[test]
fn coupled_outputs_require_every_live_route_for_resize_and_light_checks() {
    let (mut cfg, mut meta) = included_node();
    meta.zones[0].led_count = 12;
    // Both headers were explicitly configured in this synthetic descriptor.
    meta.zones[0].setup = meta.zones[1].setup.clone();
    meta.zones[1].start_led = 12;
    meta.led_count = 24;
    let sdk = [meta];
    let inv = inventory(&cfg, &sdk[0], Bridge::Managed);
    assert!(sdk[0].requires_full_frame());
    assert!(inv.channels[0].needs_route());
    assert_eq!(inv.channels[1].coverage, Coverage::WaitingForSibling);
    assert!(!inv.channels[1].adjustable);
    let resize = Action::Resize {
        target: inv.channels[1].target.clone(),
        count: 24,
        confirmed: true,
    };
    let check = Action::Check {
        target: inv.channels[1].target.clone(),
        layout: arctic(1, false),
    };
    cfg.scene.on = true;
    cfg.scene.brightness = 32;
    cfg.zones[0].enabled = true;
    for command in [check.clone(), resize.clone()] {
        assert!(apply(command, &mut cfg, &inv, &[], &sdk, Instant::now()).is_err());
    }
    let include = Action::Include(inv.channels[0].target.clone());
    apply(include, &mut cfg, &inv, &[], &sdk, Instant::now()).unwrap();
    let inv = inventory(&cfg, &sdk[0], Bridge::Managed);
    assert!(
        inv.channels
            .iter()
            .all(|c| c.coverage == Coverage::Complete)
    );
    assert!(matches!(
        apply(check.clone(), &mut cfg, &inv, &[], &sdk, Instant::now()),
        Ok(Effect::Check(_))
    ));
    assert!(matches!(
        apply(resize.clone(), &mut cfg, &inv, &[], &sdk, Instant::now()),
        Ok(Effect::Resize(_))
    ));
    // Simulate a second queued action from a stale UI snapshot.
    cfg.dismissed_zone_ids.push(sdk[0].zone_id(0));
    for command in [check, resize] {
        assert!(apply(command, &mut cfg, &inv, &[], &sdk, Instant::now()).is_err());
    }
}

#[test]
fn local_and_remote_openrgb_setup_have_distinct_recovery_steps() {
    let cfg = independent();
    let mut m = node(false);
    let local = inventory(&cfg, &m, Bridge::External);
    for c in local.channels {
        assert!(c.external_editor);
        assert!(c.backend_note.contains("zone editor"));
        assert_eq!(
            c.backend_note.contains("Repair full install"),
            cfg!(windows)
        );
    }
    m.remote_sdk = true;
    for c in inventory(&cfg, &m, Bridge::External).channels {
        assert!(!c.backend_note.contains("Repair full install"));
        assert!(c.backend_note.contains("computer running"));
    }
}
