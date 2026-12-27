//! Real TCP framing against loopback-only SDK fixtures. No device I/O.
use super::tests::{build_mock_controller_data, write_bstring};
use super::*;
use crate::{engine::ZoneFrame, geometry::ZoneLayout};
use std::net::TcpListener;

fn sdk_peer(listener: &TcpListener, version: u32, records: &[Vec<u8>]) -> TcpStream {
    let (mut peer, _) = listener.accept().expect("SDK connection");
    peer.set_nodelay(true).unwrap();
    let hello = read_packet(&mut peer).expect("protocol request");
    assert_eq!(hello, (0, 40, 5u32.to_le_bytes().to_vec()));
    // Original SDK 0 knows nothing about packet 40 and simply ignores it.
    if version != 0 {
        peer.write_all(&encode_packet(0, 40, &version.to_le_bytes()))
            .unwrap();
    }
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (0, 50, b"Airglow\0".to_vec())
    );
    assert_eq!(read_packet(&mut peer).unwrap(), (0, 0, Vec::new()));
    peer.write_all(&encode_packet(0, 0, &(records.len() as u32).to_le_bytes()))
        .unwrap();
    for (index, record) in records.iter().enumerate() {
        let request = read_packet(&mut peer).expect("controller request");
        let payload = if version == 0 {
            Vec::new()
        } else {
            version.min(5).to_le_bytes().to_vec()
        };
        assert_eq!(request, (index as u32, 1, payload));
        peer.write_all(&encode_packet(index as u32, 1, record))
            .unwrap();
    }
    peer
}

pub(super) fn worker_session(version: u32, records: &[Vec<u8>]) -> (OpenRgbClient, TcpStream) {
    let mut client = OpenRgbClient::new();
    let peer = connect_worker(&mut client, version, records);
    (client, peer)
}

pub(super) fn connect_worker(client: &mut OpenRgbClient, version: u32, records: &[Vec<u8>]) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    client.poll_connect("127.0.0.1", listener.local_addr().unwrap().port());
    let peer = sdk_peer(&listener, version, records);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = client.check_probe_ready() {
            assert!(status.connected, "{}", status.message);
            assert_eq!(status.controller_count as usize, records.len());
            break;
        }
        assert!(Instant::now() < deadline, "probe did not complete");
        thread::sleep(Duration::from_millis(1));
    }
    peer
}

// An inventory notification can arrive *between* the count and descriptor
// zero. Exercise both count and identity changes over the real SDK framing.
fn changed_during_enumeration(at: u32, final_count: u32, repeat: bool) -> OpenRgbStatus {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let probe = thread::spawn(move || probe_server("127.0.0.1", port));
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_nodelay(true).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let ver = 5u32.to_le_bytes();
    assert_eq!(read_packet(&mut peer).unwrap(), (0, 40, ver.to_vec()));
    peer.write_all(&encode_packet(0, 40, &ver)).unwrap();
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (0, 50, b"Airglow\0".to_vec())
    );
    for pass in 0..=1 {
        let count = if pass == 0 { at + 1 } else { final_count };
        assert_eq!(
            read_packet(&mut peer),
            Some((0, PKT_REQUEST_CONTROLLER_COUNT, Vec::new())),
            "a stale count cannot be used for lighting"
        );
        peer.write_all(&encode_packet(0, 0, &count.to_le_bytes()))
            .unwrap();
        for index in 0..count {
            assert_eq!(read_packet(&mut peer).unwrap(), (index, 1, ver.to_vec()));
            if (pass == 0 && index == at) || (pass == 1 && repeat) {
                peer.write_all(&encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[]))
                    .unwrap();
            }
            let name = if pass == 0 {
                "Stale".into()
            } else {
                format!("Fresh {index}")
            };
            let record = build_mock_controller_data(
                &name,
                "Test",
                &name,
                "USB",
                &["Direct"],
                &[("Edge", 0, 7)],
                5,
            );
            peer.write_all(&encode_packet(index, 1, &record)).unwrap();
        }
    }
    let status = probe.join().unwrap();
    // Discovery, including a busy repeated change, sends no lighting commands.
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
    status
}

#[test]
fn topology_change_during_first_or_later_descriptor_refreshes_all_ids() {
    for (at, count) in [(0, 2), (0, 1), (0, 0), (1, 1)] {
        let status = changed_during_enumeration(at, count, false);
        assert!(status.connected, "{}", status.message);
        assert_eq!(status.controller_count, count);
        assert_eq!(status.controllers.len(), count as usize);
        for (index, ctrl) in status.controllers.iter().enumerate() {
            assert_eq!(ctrl.name, format!("Fresh {index}"));
        }
    }
}

#[test]
fn topology_change_repeated_during_refresh_is_bounded_and_never_uses_stale_ids() {
    let status = changed_during_enumeration(0, 1, true);
    assert!(!status.connected && !status.has_controllers());
    assert!(status.controllers.is_empty());
}

pub(super) fn frame(id: String, colors: Vec<[u8; 3]>) -> ZoneFrame {
    ZoneFrame {
        zone_id: id,
        zone_name: "test".into(),
        enabled: true,
        layout: ZoneLayout::Strip {
            leds: colors.len(),
            x: 0.5,
            y: 0.5,
            angle: 0.0,
            length: 0.3,
            reverse: false,
        },
        canvas_pos: Arc::new(Vec::new()),
        fan_rings: Arc::new(Vec::new()),
        colors,
    }
}

fn composite_v5() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(0u32.to_le_bytes());
    b.extend(5i32.to_le_bytes());
    for name in [
        "Keyboard",
        "SDK",
        "Composite",
        "1",
        "abc",
        "HID: /dev/hidraw7",
    ] {
        write_bstring(&mut b, name);
    }
    b.extend(0u16.to_le_bytes()); // no modes
    b.extend(0i32.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    for (name, kind, count) in [("Unused", 1i32, 0u32), ("Edge", 1, 64), ("Keys", 2, 3)] {
        write_bstring(&mut b, name);
        b.extend(kind.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(count.to_le_bytes());
        b.extend(count.to_le_bytes());
        if kind == 2 {
            b.extend(32u16.to_le_bytes());
            for value in [2u32, 3, 2, u32::MAX, 1, 0, u32::MAX, 0] {
                b.extend(value.to_le_bytes());
            }
        } else {
            b.extend(0u16.to_le_bytes());
        }
        if name == "Edge" {
            b.extend(2u16.to_le_bytes());
            for offset in [0u32, 32] {
                write_bstring(&mut b, "Strip");
                b.extend(1u32.to_le_bytes());
                b.extend(offset.to_le_bytes());
                b.extend(32u32.to_le_bytes());
            }
            b.extend(1u32.to_le_bytes()); // size configurable for hardware effects only
        } else {
            b.extend(0u16.to_le_bytes());
            b.extend(0u32.to_le_bytes());
        }
    }
    b.extend(4u16.to_le_bytes());
    for i in 0..4u32 {
        write_bstring(&mut b, "LED");
        b.extend(i.to_le_bytes());
    }
    b.extend(4u16.to_le_bytes());
    b.extend([0u8; 16]);
    b.extend(1u16.to_le_bytes());
    write_bstring(&mut b, "Alternate name");
    b.extend(1u32.to_le_bytes()); // local controller
    let size = b.len() as u32;
    b[..4].copy_from_slice(&size.to_le_bytes());
    b
}

#[test]
fn old_and_current_servers_use_the_negotiated_layout_without_discovery_writes() {
    for version in 0..=6u32 {
        let record = build_mock_controller_data(
            "Headset",
            "Vendor",
            "serial",
            "USB",
            &["Static", "Direct"],
            &[("Left", 0, 1), ("Right", 0, 1)],
            version.min(5),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let probe = thread::spawn(move || probe_server("127.0.0.1", port));
        let mut peer = sdk_peer(&listener, version, &[record]);
        let result = probe.join().unwrap();
        assert!(result.connected, "v{version}: {}", result.message);
        assert_eq!(result.controllers[0].led_count, 2);
        // The diagnostic connection must close without activating Direct.
        assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
    }
}

#[test]
fn v6_server_negotiates_v5_and_sparse_matrix_keeps_physical_zone_ids() {
    let (mut client, mut peer) = worker_session(6, &[composite_v5()]);
    assert_eq!(client.protocol, 5);
    let meta = &client.controller_meta()[0];
    assert_eq!((meta.device_type, meta.led_count), (5, 4));
    assert_eq!(meta.zones[1].led_count, 1);
    assert_eq!(meta.link.mode, OpenRgbModeStatus::NoDirect);
    let edge = &meta.zones[1];
    assert!(edge.effects_only() && !edge.is_resizable());
    assert_eq!(edge.setup.configured_leds, 64);
    assert_eq!(edge.setup.segments.len(), 2);
    assert_eq!(edge.setup.segments[1].name, "Strip");
    assert_eq!(edge.setup.segments[1].start_led, 32);
    assert_eq!(edge.setup.segments[1].led_count, 32);
    let keys = &meta.zones[2];
    assert_eq!(
        (
            keys.index,
            keys.start_led,
            keys.matrix_rows,
            keys.matrix_cols
        ),
        (2, 1, 2, 3)
    );
    assert_eq!(keys.matrix_map, [2, -1, 1, 0, -1, 0]);
    let ids = [meta.zone_id(0), meta.zone_id(2), meta.zone_id(99)];
    let plan = client.build_routes_for_zones(&ids, &[]);
    assert_eq!(plan.route_zones, [(0, vec![(2, 1)])]);
    let frames = [
        frame(ids[0].clone(), vec![[255, 0, 0]]),
        frame(ids[1].clone(), vec![[1, 2, 3]; 3]),
    ];
    client.push_routed_plan_with_orders(&plan, &frames, &[ColorOrder::Rgb, ColorOrder::Grb]);
    assert_eq!(read_packet(&mut peer).unwrap(), (0, 1100, vec![]));
    assert_eq!(client.controller_meta()[0].link.mode, OpenRgbModeStatus::CustomRequested);
    let (device, kind, payload) = read_packet(&mut peer).unwrap();
    assert_eq!((device, kind), (0, 1051));
    assert_eq!(&payload[..10], &[22, 0, 0, 0, 2, 0, 0, 0, 3, 0]);
    assert_eq!(&payload[10..], &[2, 1, 3, 0].repeat(3));
}

#[test]
fn late_slots_send_once_and_unmapped_controllers_are_not_activated() {
    let records: Vec<_> = (0..70)
        .map(|id| {
            let name = [
                "Memory",
                "GPU",
                "Keyboard",
                "Mouse",
                "Headset",
                "LED strip",
                "Fans",
            ][id % 7];
            build_mock_controller_data(
                name,
                "OEM",
                &format!("SN{id}"),
                "USB",
                &["Static", "Direct"],
                &[("RGB", 1, 4)],
                5,
            )
        })
        .collect();
    let (mut client, mut peer) = worker_session(6, &records);
    let id = client.controller_meta()[69].zone_id(0);
    let plan = client.build_routes_for_zones(std::slice::from_ref(&id), &[]);
    let frames = [frame(id, vec![[20, 40, 60]; 4])];
    for _ in 0..2 {
        client.push_routed_plan_with_orders(&plan, &frames, &[]);
    }
    let (slot, kind, mode) = read_packet(&mut peer).unwrap();
    assert_eq!((slot, kind), (69, 1101));
    assert_eq!(&mode[4..8], &1i32.to_le_bytes());
    assert_eq!(read_packet(&mut peer).unwrap().0, 69);
    let mut skip = vec![true; 70];
    skip[64] = false;
    for _ in 0..2 {
        client.push_colors_with_skip(&[[55, 60, 70]; 4], ColorOrder::Rgb, &skip);
    }
    assert_eq!(read_packet(&mut peer).unwrap().0, 64);
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (
            64,
            1050,
            encode_update_leds(&[[55, 60, 70]; 4], ColorOrder::Rgb)
        )
    );
    client.push_colors_with_skip(&[[2, 3, 4]], ColorOrder::Rgb, &skip);
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (
            64,
            1050,
            encode_update_leds(&[[2, 3, 4]; 4], ColorOrder::Rgb)
        )
    );
    client.disconnect();
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}

#[test]
fn native_hidraw_ownership_changes_block_even_cached_routes_and_release_cleanly() {
    let (mut client, mut peer) = worker_session(5, &[composite_v5()]);
    let id = client.controller_meta()[0].zone_id(2);
    let plan = client.build_routes_for_zones(std::slice::from_ref(&id), &[]);
    let frames = [frame(id, vec![[12, 34, 56]; 3])];
    assert!(client.set_native_rgb_paths(vec![("/dev/hidraw7".into(), 0x0b05, 0x19af)]));
    assert_eq!(
        client.controller_meta()[0].usb_vid_pid,
        Some((0x0b05, 0x19af))
    );
    client.push_routed_plan_with_orders(&plan, &frames, &[]);
    client.push_colors(&[[1, 2, 3]], ColorOrder::Rgb);
    assert!(client.set_native_rgb_paths(Vec::new()));
    assert_eq!(client.controller_meta()[0].usb_vid_pid, None);
    client.push_colors(&[[4, 5, 6]], ColorOrder::Rgb);
    assert_eq!(read_packet(&mut peer).unwrap().1, 1100);
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (
            0,
            1050,
            encode_update_leds(&[[4, 5, 6]; 4], ColorOrder::Rgb)
        )
    );
    let paths = vec![("/dev/hidraw7".into(), 0x0b05, 0x19af)];
    client.set_native_rgb_paths(paths);
    client.set_native_rgb_paths(Vec::new());
    client.push_colors(&[[4, 5, 6]], ColorOrder::Rgb);
    assert_eq!(read_packet(&mut peer).unwrap().1, 1100);
    assert_eq!(read_packet(&mut peer).unwrap().1, 1050);
}

#[test]
fn device_change_preempts_even_the_next_active_frame() {
    let (mut client, mut peer) = worker_session(5, &[composite_v5()]);
    peer.write_all(&encode_packet(0, 100, &[])).unwrap();
    let mut byte = [0];
    assert_eq!(client.stream.as_ref().unwrap().peek(&mut byte).unwrap(), 1);
    client.push_colors(&[[255, 1, 2]], ColorOrder::Rgb);
    assert!(!client.is_connected());
    assert!(client.controller_meta().is_empty());
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}

#[test]
fn reconnect_drops_cached_routes_and_rebinds_by_identity_when_slots_reverse() {
    let dimm = |slot: u8| {
        build_mock_controller_data(
            "Memory",
            "",
            "00000000",
            &format!("I2C: 0x{slot:02x}"),
            &["Direct"],
            &[("DIMM", 1, 8)],
            4,
        )
    };
    let (mut client, peer) = worker_session(4, &[dimm(0x58), dimm(0x59)]);
    let ids = [client.controller_meta()[0].zone_id(0)];
    let old_plan = client.build_routes_for_zones(&ids, &[]);
    let frames = [frame(ids[0].clone(), vec![[77, 12, 31]; 8])];
    client.disconnect();
    drop(peer);
    let mut peer = connect_worker(&mut client, 4, &[dimm(0x59), dimm(0x58)]);
    client.push_routed_plan_with_orders(&old_plan, &frames, &[]);
    let new_plan = client.build_routes_for_zones(&ids, &[]);
    client.push_routed_plan_with_orders(&new_plan, &frames, &[]);
    let mode = read_packet(&mut peer).unwrap();
    assert_eq!((mode.0, mode.1), (1, 1101));
    assert_eq!(
        read_packet(&mut peer).unwrap(),
        (
            1,
            1050,
            encode_update_leds(&frames[0].colors, ColorOrder::Rgb)
        )
    );
}

#[test]
fn large_zone_less_controller_resamples_to_full_color_buffer() {
    let mut record = build_mock_controller_data("Lighting", "", "", "", &["Direct"], &[], 3);
    record.truncate(record.len() - 2);
    record.extend(1024u16.to_le_bytes());
    record.resize(record.len() + 1024 * 4, 0);
    let len = record.len() as u32;
    record[..4].copy_from_slice(&len.to_le_bytes());
    let (mut client, mut peer) = worker_session(3, &[record]);
    let ids = [client.controller_meta()[0].zone_id(0)];
    let plan = client.build_routes_for_zones(&ids, &[]);
    let frames = [frame(ids[0].clone(), vec![[0, 10, 20], [200, 210, 220]])];
    client.push_routed_plan_with_orders(&plan, &frames, &[ColorOrder::Bgr]);
    assert_eq!(read_packet(&mut peer).unwrap().1, 1101);
    let (_, kind, colors) = read_packet(&mut peer).unwrap();
    assert_eq!(kind, 1050);
    assert_eq!(colors.len(), 6 + 4 * 1024);
    assert_eq!(&colors[6..10], &[20, 10, 0, 0]);
    assert_eq!(&colors[colors.len() - 4..], &[220, 210, 200, 0]);
}

#[test]
fn remote_sdk_requires_distinct_known_addresses_on_the_connected_socket() {
    let address = |text: &str| Some(text.parse::<SocketAddr>().unwrap());
    let local = address("192.0.2.10:41000");
    let peer = address("192.0.2.11:6742");
    assert!(remote_sdk_peer(local, peer));
    assert!(remote_sdk_peer(
        address("[2001:db8::1]:41000"),
        address("[2001:db8::2]:6742")
    ));
    for alias in [
        "127.0.0.1:6742",
        "127.18.6.1:6742",
        "[::1]:6742",
        "[::ffff:127.0.0.7]:6742",
        "192.0.2.10:6742",
        "[::ffff:192.0.2.10]:6742",
        "0.0.0.0:6742",
        "255.255.255.255:6742",
        "224.0.0.1:6742",
    ] {
        assert!(!remote_sdk_peer(local, address(alias)), "{alias}");
    }
    assert!(!remote_sdk_peer(
        address("[::1]:41000"),
        address("[::1]:6742")
    ));
    assert!(!remote_sdk_peer(address("127.0.0.2:41000"), peer));
    assert!(!remote_sdk_peer(None, peer));
    assert!(!remote_sdk_peer(local, None));
}

#[test]
fn identical_remote_models_require_routed_frames_and_ignore_local_hid_ownership() {
    for location in [
        r"HID: \\?\hid#vid_1e71&pid_2022#abc",
        "HID: /dev/hidraw7",
        "HID: unknown",
    ] {
        let record = build_mock_controller_data(
            "NZXT Control Hub",
            "NZXT",
            "SN42",
            location,
            &["Direct"],
            &[("RGB", 1, 2)],
            5,
        );
        let (mut client, mut peer) = worker_session(6, &[record]);
        let native = [(0x1e71, 0x2022)];
        let paths = vec![("/dev/hidraw7".into(), 0x1e71, 0x2022)];
        client.set_native_rgb_paths(paths.clone());
        let ids = [client.controller_meta()[0].zone_id(0)];
        assert!(!client.controller_meta()[0].remote_sdk);
        assert!(
            client
                .build_routes_for_zones(&ids, &native)
                .routes
                .is_empty()
        );

        // Keep the transport on loopback. Substitute a verified remote peer
        // in the metadata before reapplying local USB ownership.
        client.set_native_rgb_paths(Vec::new());
        client.controller_meta[0].remote_sdk = true;
        client.set_native_rgb_paths(paths);
        if location.contains("/dev/hidraw") {
            assert_eq!(client.controller_meta()[0].usb_vid_pid, None);
        }
        assert_eq!(
            client.build_skip_mask_with_dismissed(&native, &[], &[]),
            [true]
        );
        client.push_colors(&[[255, 0, 0]], ColorOrder::Rgb);
        assert!(!client.pending_modes[0].active);
        let plan = client.build_routes_for_zones(&ids, &native);
        assert_eq!(plan.routes, [(0, vec![0])]);
        let colors = vec![[1, 2, 3], [4, 5, 6]];
        let frames = [frame(ids[0].clone(), colors.clone())];
        client.push_routed_plan_with_orders(&plan, &frames, &[]);
        assert_eq!(read_packet(&mut peer).unwrap().1, 1101);
        assert_eq!(
            read_packet(&mut peer).unwrap(),
            (0, 1050, encode_update_leds(&colors, ColorOrder::Rgb))
        );
    }
}

#[test]
fn a_fan_only_hidraw_sibling_keeps_its_openrgb_lighting_path() {
    let nzxt = |node: u8| {
        build_mock_controller_data(
            "NZXT RGB & Fan Controller",
            "NZXT",
            &format!("SN{node}"),
            &format!("HID: /dev/hidraw{node}"),
            &["Direct"],
            &[("Strip", 1, 8)],
            5,
        )
    };
    let (mut client, mut peer) = worker_session(5, &[nzxt(1), nzxt(2)]);
    client.set_native_rgb_paths(vec![("/dev/hidraw1".into(), 0x1e71, 0x2022)]);
    let ids: Vec<_> = client
        .controller_meta()
        .iter()
        .map(|m| m.zone_id(0))
        .collect();
    let plan = client.build_routes_for_zones(&ids, &[(0x1e71, 0x2022)]);
    assert_eq!(plan.skip_fallback, [true, false]);
    assert_eq!(plan.routes, [(1, vec![1])]);
    client.push_colors(&[[1, 2, 3]], ColorOrder::Rgb);
    assert_eq!(read_packet(&mut peer).unwrap().0, 1);
    assert_eq!(read_packet(&mut peer).unwrap().0, 1);
}

#[test]
fn invalid_topology_cannot_trigger_an_output_or_allocate_unbounded_frames() {
    let record = composite_v5();
    for end in 4..record.len() {
        let mut truncated = record[..end].to_vec();
        truncated[..4].copy_from_slice(&(end as u32).to_le_bytes());
        let (meta, mode) = parse_controller_data(0, &truncated, 5);
        assert!(meta.zones.is_empty() && meta.led_count == 0 && mode.is_none());
    }
    let mut hidden = record;
    let flags = hidden.len() - 4;
    hidden[flags..].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(parse_controller_data(0, &hidden, 5).0.led_count, 0);
    let mut oversized =
        build_mock_controller_data("Strip", "", "", "", &["Direct"], &[("ARGB", 1, 2)], 3);
    let start = oversized.windows(5).position(|w| w == b"ARGB\0").unwrap() + 5 + 12;
    oversized[start..start + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let (mut client, mut peer) = worker_session(3, &[oversized]);
    client.push_colors(&[[1, 2, 3]], ColorOrder::Rgb);
    client.disconnect();
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}

#[test]
fn non_ascii_controllers_and_platform_locations_have_usable_ids() {
    let record =
        build_mock_controller_data("キーボード", "", "", "", &["Direct"], &[("Keys", 1, 3)], 3);
    let (meta, _) = parse_controller_data(0, &record, 3);
    assert!(meta.zone_id(0).starts_with("openrgb:device-"));
    assert_eq!(
        parse_vid_pid_from_location("HID: /sys/devices/0003:0B05:19AF.000A/hidraw"),
        Some((0x0b05, 0x19af))
    );
    assert_eq!(parse_vid_pid_from_location("HID: 0001:0005:00"), None);
    assert_eq!(parse_vid_pid_from_location("VID_0B050&PID_19AF"), None);
}
