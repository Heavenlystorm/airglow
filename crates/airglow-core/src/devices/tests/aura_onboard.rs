use super::*;

fn board() -> HidOutputManager {
    let mut mgr = fake_hubs(1);
    let ctrl = &mut mgr.controllers[0];
    ctrl.family = Family::AsusAura;
    ctrl.vid = ASUS_VID;
    ctrl.pid = ASUS_AURA_19AF_PID;
    ctrl.id = "asus-19af-12345678".into();
    ctrl.max_leds_written = vec![120; 4];
    ctrl.active_leds_written = vec![0; 4];
    ctrl.last_sent.truncate(4);
    let spec = &mut mgr.last_specs[0];
    spec.id = ctrl.id.clone();
    spec.vid = ctrl.vid;
    spec.pid = ctrl.pid;
    spec.rgb_channels = 3;
    spec.fan_ports = 0;
    spec.is_nzxt = false;
    spec.is_asus_aura = true;
    mgr
}

fn config(fixed: u8, rgb: u8) -> Vec<u8> {
    let mut report = vec![0; 65];
    report[..2].copy_from_slice(&[0xEC, 0x30]);
    report[6] = 3;
    report[31] = fixed;
    report[33] = rgb;
    report
}

fn detect(mgr: &mut HidOutputManager, mode: ScanMode) {
    // Keep tests independent of the host's motherboard.
    mgr.controllers[0].detect_onboard(&mut mgr.last_specs[0], mode, false);
}

fn configured() -> HidOutputManager {
    let mut mgr = board();
    // A zero-size read ends the stale report drain. Then the device replies.
    fake(&mgr, 0)
        .reports
        .borrow_mut()
        .extend([vec![], config(3, 1)]);
    detect(&mut mgr, ScanMode::Startup);
    assert_eq!(mgr.last_specs[0].rgb_channels, 4);
    assert_eq!(mgr.last_specs[0].aura_onboard_leds, 2);
    fake(&mgr, 0).packets.borrow_mut().clear();
    mgr
}

#[test]
fn passive_probe_and_addressable_only_controllers_do_not_query_the_board() {
    let mut mgr = board();
    detect(&mut mgr, ScanMode::Probe);
    mgr.controllers[0].after_scan(ScanMode::Probe, true);
    for pid in [0x1867, 0x1872, 0x1876, 0x18A3, 0x18A5, 0x1889, 0xFFFF] {
        mgr.controllers[0].pid = pid;
        detect(&mut mgr, ScanMode::Startup);
    }
    assert!(fake(&mgr, 0).packets.borrow().is_empty());
    assert_eq!(mgr.last_specs[0].rgb_channels, 3);
    for pid in [0x18F3, 0x1939, 0x19AF, 0x1AA6, 0x1BED] {
        assert!(aura::motherboard_pid(pid));
    }
}

#[test]
fn config_query_is_bounded_cached_and_revalidated_on_resume() {
    let mut mgr = board();
    let io = fake(&mgr, 0);
    io.reports
        .borrow_mut()
        .extend([config(10, 0), vec![], vec![0xEC, 2], config(4, 1)]);
    detect(&mut mgr, ScanMode::Startup);
    assert_eq!(mgr.last_specs[0].aura_onboard_leds, 3);
    detect(&mut mgr, ScanMode::Normal);
    let mut request = vec![0; 65];
    request[..2].copy_from_slice(&[0xEC, 0xB0]);
    assert_eq!(*fake(&mgr, 0).packets.borrow(), [request]);
    detect(&mut mgr, ScanMode::Resume); // timeout
    assert_eq!(mgr.last_specs[0].rgb_channels, 3);
    assert!(mgr.last_specs[0].onboard_zone().is_none());
    fake(&mgr, 0)
        .reports
        .borrow_mut()
        .extend([vec![], config(1, 0)]);
    detect(&mut mgr, ScanMode::Normal);
    assert_eq!(mgr.last_specs[0].aura_onboard_leds, 1);
    fake(&mgr, 0)
        .reports
        .borrow_mut()
        .extend([vec![], config(2, 2)]);
    detect(&mut mgr, ScanMode::Resume);
    assert_eq!(mgr.last_specs[0].rgb_channels, 3);
    assert!(mgr.last_specs[0].onboard_zone().is_none());
}

#[test]
fn optional_query_failures_keep_all_header_writes_and_ignore_saved_onboard_ids() {
    for failure in 0..5 {
        let mut mgr = board();
        let io = fake(&mgr, 0);
        match failure {
            0 => io.results.borrow_mut().push_back(Ok(64)),
            1 => io.fail_reads.set(true),
            2 => io.reports.borrow_mut().extend([vec![], vec![0xEC, 0x30]]),
            3 => io.reports.borrow_mut().extend(vec![config(2, 0); 12]),
            _ => io.reports.borrow_mut().extend([vec![], vec![0xEC, 0x02]]),
        }
        detect(&mut mgr, ScanMode::Startup);
        mgr.controllers[0].after_open(ScanMode::Startup, None);
        assert!(!mgr.has_error());
        assert_eq!(mgr.last_specs[0].rgb_channels, 3);
        fake(&mgr, 0).packets.borrow_mut().clear();
        let ids = [
            "asus-19af-12345678/mainboard",
            "asus-aura/argb1",
            "asus-aura/argb2",
            "asus-aura/argb3",
            "asus-aura/argb4",
        ]
        .map(str::to_string);
        mgr.write_zone_slices(|_| Some(&[[1, 2, 3]]), |_| ColorOrder::Rgb, &ids, &[]);
        let channels: Vec<_> = fake(&mgr, 0)
            .packets
            .borrow()
            .iter()
            .map(|p| p[2])
            .collect();
        assert_eq!(channels, [0x80, 0x81, 0x82]);
    }
}

#[test]
fn reordered_board_uses_direct_four_and_never_touches_a_trailing_rgb_header() {
    let mut mgr = configured();
    let ids = [
        "asus-aura/argb3",
        "asus-19af-12345678/mainboard",
        "asus-aura/argb1",
        "asus-aura/argb2",
        "asus-aura/argb4",
    ]
    .map(str::to_string);
    let colors = [
        vec![[3, 0, 0]],
        vec![[11, 22, 33]; 24],
        vec![[1, 0, 0]],
        vec![[2, 0, 0]],
        vec![[99, 99, 99]],
    ];
    let orders = [ColorOrder::Rgb, ColorOrder::Grb];
    mgr.write_zone_colors(&colors, &orders, &ids);
    let packets = fake(&mgr, 0).packets.take();
    assert_eq!(packets.len(), 4);
    for (index, packet) in packets[..3].iter().enumerate() {
        assert_eq!(
            &packet[..8],
            &[0xEC, 0x40, 0x80 + index as u8, 0, 1, index as u8 + 1, 0, 0]
        );
    }
    assert_eq!(
        &packets[3][..11],
        &[0xEC, 0x40, 0x84, 0, 2, 22, 11, 33, 22, 11, 33]
    );
    assert!(packets[3][11..].iter().all(|&b| b == 0));
    mgr.write_zone_colors(&colors, &orders, &ids);
    assert!(fake(&mgr, 0).packets.borrow().is_empty());
    mgr.write_zone_slices(
        |i| Some(&colors[i]),
        |i| orders.get(i).copied().unwrap_or(ColorOrder::Rgb),
        &ids,
        &ids[1..2],
    );
    let clear = fake(&mgr, 0).packets.take();
    assert_eq!(clear.len(), 1);
    assert_eq!(&clear[0][..5], &[0xEC, 0x40, 0x84, 0, 2]);
    assert!(clear[0][5..].iter().all(|&v| v == 0));
    mgr.blackout();
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x84]), 0);
}

#[test]
fn onboard_route_stays_with_one_device_as_a_duplicate_appears_and_disappears() {
    let mut mgr = configured();
    let base = mgr.controllers[0].id.clone();
    let left = format!("{base}-aaaa0001");
    let right = format!("{base}-bbbb0002");
    mgr.last_specs[0].path_alias = Some(left.clone());
    let ids = [format!("{left}/mainboard"), format!("{right}/mainboard")];
    let colors = [vec![[1, 0, 0]; 2], vec![[2, 0, 0]; 2]];
    mgr.write_zone_colors(&colors, &[], &ids);
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x84, 0, 2, 1]), 1);
    let mut other = configured();
    mgr.controllers.append(&mut other.controllers);
    mgr.last_specs.append(&mut other.last_specs);
    for (i, id) in [left, right.clone()].into_iter().enumerate() {
        mgr.controllers[i].id.clone_from(&id);
        mgr.last_specs[i].id = id;
        mgr.last_specs[i].path_alias = None;
    }
    mgr.last_specs.reverse();
    mgr.last_zone_ids.clear();
    mgr.write_zone_colors(&colors, &[], &ids);
    assert_eq!(fake(&mgr, 0).packets.borrow().len(), 1);
    assert_eq!(fake(&mgr, 1).count(&[0xEC, 0x40, 0x84, 0, 2, 2]), 1);
    mgr.controllers.remove(0);
    mgr.last_specs.truncate(1);
    mgr.controllers[0].id.clone_from(&base);
    mgr.last_specs[0].id = base;
    mgr.last_specs[0].path_alias = Some(right);
    mgr.last_zone_ids.clear();
    mgr.write_zone_colors(&colors, &[], &ids);
    assert_eq!(fake(&mgr, 0).packets.borrow().len(), 1);
    assert_eq!(mgr.controllers[0].channel_routes[aura::BOARD_SLOT], Some(1));
}

#[test]
fn failed_onboard_writes_do_not_disable_cached_argb_headers() {
    let mut mgr = configured();
    let ids = ["asus-aura/argb1", "asus-19af-12345678/mainboard"].map(str::to_string);
    let mut colors = [vec![[1, 2, 3]], vec![[4, 5, 6]; 2]];
    mgr.write_zone_colors(&colors, &[], &ids);
    fake(&mgr, 0).packets.borrow_mut().clear();
    colors[1][0][0] = 7;
    fake(&mgr, 0).results.borrow_mut().extend([Ok(0), Ok(0)]);
    // Both failed attempts are for the board. The static header is cached.
    for _ in 0..3 {
        mgr.write_zone_colors(&colors, &[], &ids);
    }
    assert!(mgr.needs_fast_rescan());
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x84]), 2);
    colors[0][0][0] = 8;
    mgr.write_zone_colors(&colors, &[], &ids);
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x80, 0, 1, 8, 2, 3]), 1);
    mgr.controllers[0].after_scan(ScanMode::Normal, false);
    mgr.write_zone_colors(&colors, &[], &ids);
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x84]), 3);
    assert!(!mgr.has_error());
}

#[test]
fn onboard_has_no_positional_fallback_and_blackout_only_clears_its_own_positions() {
    let mut mgr = configured();
    let legacy = ["a", "b", "c", "d"].map(str::to_string);
    mgr.write_zone_slices(|_| Some(&[[1, 2, 3]]), |_| ColorOrder::Rgb, &legacy, &[]);
    mgr.blackout();
    assert_eq!(fake(&mgr, 0).count(&[0xEC, 0x40, 0x84]), 0);
    let ids = ["asus-19af-12345678/mainboard".to_string()];
    fake(&mgr, 0).packets.borrow_mut().clear();
    fake(&mgr, 0).results.borrow_mut().push_back(Ok(64));
    mgr.write_zone_colors(&[vec![[4, 5, 6]; 2]], &[], &ids);
    assert_eq!(mgr.controllers[0].active_leds_written[3], 0);
    mgr.write_zone_colors(&[vec![[4, 5, 6]; 2]], &[], &ids);
    assert_eq!(mgr.controllers[0].active_leds_written[3], 2);
    mgr.blackout();
    let packets = fake(&mgr, 0).packets.take();
    assert_eq!(packets.len(), 3);
    assert!(packets.iter().all(|p| p[..5] == [0xEC, 0x40, 0x84, 0, 2]));
    assert!(packets[2][5..].iter().all(|&v| v == 0));
    assert!(is_hardware_namespaced_zone_id(&ids[0]));
    assert_eq!(resolve_family_channels(&ids, "nzxt-hub/ch", 5), [None; 8]);
}
