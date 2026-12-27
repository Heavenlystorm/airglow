//! Exercise the actual SDK layouts emitted by the pinned serializer. The
//! simulated service is a loopback peer only and every peer thread is joined.
use super::compatibility::{connect_worker, worker_session};
use super::*;

#[derive(Clone, Copy)]
struct SizingFixture {
    zone: usize,
    empty_v5: &'static [u8],
    empty_v6: &'static [u8],
    twelve_v5: &'static [u8],
    twelve_v6: &'static [u8],
}

macro_rules! fixture {
    ($model:literal, $zone:literal) => {
        SizingFixture {
            zone: $zone,
            empty_v5: include_bytes!(concat!("fixtures/", $model, "-v5-0.bin")),
            empty_v6: include_bytes!(concat!("fixtures/", $model, "-v6-0.bin")),
            twelve_v5: include_bytes!(concat!("fixtures/", $model, "-v5-12.bin")),
            twelve_v6: include_bytes!(concat!("fixtures/", $model, "-v6-12.bin")),
        }
    };
}
const PRO: SizingFixture = fixture!("node-pro", 1);
const CORE: SizingFixture = fixture!("node-core", 0);
const NOLLIE8: SizingFixture = fixture!("nollie8", 7);
const NOLLIE16: SizingFixture = fixture!("nollie16", 15);
const RAZER: SizingFixture = fixture!("razer-argb", 5);
const EMPTY_V5: &[u8] = PRO.empty_v5;
const EMPTY_V6: &[u8] = PRO.empty_v6;
const TWELVE_V5: &[u8] = PRO.twelve_v5;
const TWELVE_V6: &[u8] = PRO.twelve_v6;
const DEVICE_ID: u32 = 0x502;

/// Compile the pinned request handlers in a temporary directory. This is
/// separate from the ordinary fixture tests, which need no compiler or tar.
#[test]
#[ignore = "requires AIRGLOW_OPENRGB_SOURCE, Python 3 and a C++17 compiler"]
fn pinned_cpp_server_roundtrip() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    assert_eq!(std::env::var("AIRGLOW_NO_HARDWARE").as_deref(), Ok("1"));
    let archive =
        std::env::var_os("AIRGLOW_OPENRGB_SOURCE").expect("path to the local 8e16de2 tar.gz");
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/openrgb/fixtures/generate.py");
    let mut child = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg("-B")
        .arg(script)
        .arg(archive)
        .arg("--serve")
        .stdout(Stdio::piped())
        .spawn()
        .expect("start isolated C++ proof");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut port = String::new();
    out.read_line(&mut port).unwrap();
    let Ok(port) = port.trim().parse::<u16>() else {
        panic!("no loopback port from compiled peer: {:?}", child.wait());
    };
    let mut client = OpenRgbClient::new();
    let host = "127.0.0.1";
    let endpoint: SocketAddr = ([127, 0, 0, 1], port).into();
    let result = (|| {
        let status = client.ensure_connected(host, port);
        if !status.connected || client.controller_meta().len() != 1 {
            return Err(status.message);
        }
        let request = setup(&client);
        if request.controller.link.server_protocol != 6 || request.controller.led_count != 0 {
            return Err("unexpected initial descriptor".into());
        }
        let status = client.resize_zone(
            &request,
            |local, peer| local.ip().is_loopback() && peer == endpoint,
            &[],
        )?;
        let next = &client.controller_meta()[0];
        if status.controllers[0].led_count != 12
            || !next.zones[1].manually_configured()
            || next.link.protocol != 5
            || request.controller.link.session_id == next.link.session_id
        {
            return Err("unexpected indexed readback".into());
        }
        Ok(())
    })();
    client.disconnect();
    let mut trace = String::new();
    out.read_to_string(&mut trace).unwrap();
    let status = child.wait().unwrap();
    eprintln!("Pinned OpenRGB controller requests and reload\n{trace}");
    assert_eq!(result, Ok(()));
    assert!(status.success());
    assert_eq!(
        trace.lines().collect::<Vec<_>>(),
        [
            "40 0 4 5",
            "50 0 8",
            "0 0 0",
            "1 0 4 5",
            "0 0 0",
            "1 0 4 5",
            "40 0 4 6",
            "0 0 0",
            "1 1282 0",
            "1000 1282 8 1 12",
            "1 1282 0",
            "0 0 0",
            "40 0 4 5",
            "0 0 0",
            "1 0 4 5",
            "Verified 0 + 12 LEDs after a new process loaded Configuration.json."
        ]
    );
}

fn setup(client: &OpenRgbClient) -> OpenRgbResizeRequest {
    OpenRgbResizeRequest {
        controller: client.controller_meta()[0].clone(),
        zone_index: 1,
        led_count: 12,
        confirmed: true,
    }
}

#[test]
fn pinned_node_pro_descriptors_preserve_deferred_channels_and_live_offsets() {
    for (version, empty, twelve) in [(5, EMPTY_V5, TWELVE_V5), (6, EMPTY_V6, TWELVE_V6)] {
        for (body, count) in [(empty, 0), (twelve, 12)] {
            let (meta, direct) = parse_controller_data(0, body, version);
            assert!(meta.link.valid, "version {version} count {count}");
            assert!(direct.is_some() && meta.has_direct_mode);
            assert_eq!(meta.link.mode, OpenRgbModeStatus::DirectActive);
            assert_eq!(meta.link.flags, 1);
            assert_eq!(meta.zones.len(), 2);
            assert_eq!(meta.led_count, count);
            assert_eq!(meta.zones[1].name, "Corsair RGB Header 2");
            assert_eq!(meta.zones[1].setup.configured_leds, count);
            assert_eq!(meta.zones[1].start_led, 0);
            assert_eq!(meta.zones[1].manually_configured(), count == 12);
            assert!(meta.zones[0].is_resizable());
            assert_eq!(meta.zones[0].led_count, 0);
            assert_eq!(meta.zones[0].leds_min, 0);
            assert_eq!(meta.zones[0].leds_max, 204);
            assert!(meta.zone_id(1).ends_with("/z1"));
        }
    }
}

#[test]
fn restore_excludes_only_the_exact_channel_and_all_of_its_prior_keys() {
    let (mut client, mut peer) = worker_session(6, &[TWELVE_V5.to_vec()]);
    let controllers = client.controller_meta();
    let m = &controllers[0];
    let alias = m.link.location_alias.as_deref().unwrap();
    let legacy = format!("openrgb:{}/z1", m.slug);
    let path = format!("openrgb:{}:{alias}/z1", m.slug);
    let target = m.zone_id(1);
    let prior = [target.clone(), path.clone(), legacy.clone()];
    let mut ids = prior.to_vec();
    ids.extend([m.zone_id(0), "openrgb:elsewhere/z1".into()]);
    assert_eq!(
        m.restorable_dismissals(1, &ids, controllers, &[]),
        Ok(prior.to_vec())
    );
    assert!(m.restorable_dismissals(2, &ids, controllers, &[]).is_err());
    for id in prior {
        assert!(m.matches_zone_dismissal(1, &id));
        assert!(!m.matches_zone_dismissal(0, &id));
        assert_eq!(
            client.build_skip_mask_with_dismissed(&[], &[], std::slice::from_ref(&id)),
            [true]
        );
        let routes =
            client.build_routes_for_zones_with_dismissed(std::slice::from_ref(&target), &[], &[id]);
        assert!(routes.routes.is_empty());
    }
    let mut resize = setup(&client);
    resize.led_count = 16;
    for id in [legacy, path] {
        let e = client
            .resize_zone(&resize, |_, _| panic!("owner must not be checked"), &[id])
            .unwrap_err();
        assert!(e.contains("dismissed"));
    }
    client.disconnect();
    ended(&mut peer);
}

#[test]
fn legacy_restoration_cannot_revive_a_live_or_offline_sibling() {
    let mut other = replace_serial(TWELVE_V5);
    let path = b"fixture-instance";
    let at = other.windows(path.len()).position(|s| s == path).unwrap();
    other[at] = b'x';
    let (mut client, mut peer) = worker_session(6, &[TWELVE_V5.to_vec(), other]);
    let list = client.controller_meta();
    let [a, b] = list else {
        panic!("two controllers")
    };
    assert_ne!(a.location_key, b.location_key);
    assert!(!a.link.ambiguous && !b.link.ambiguous);
    let mixed = [a.zone_id(1), b.zone_id(1), a.zone_id(0)];
    assert_eq!(
        a.restorable_dismissals(1, &mixed, list, &[]),
        Ok(vec![a.zone_id(1)])
    );
    let legacy = format!("openrgb:{}/z1", a.slug);
    assert!(
        a.restorable_dismissals(1, std::slice::from_ref(&legacy), list, &[])
            .is_err()
    );
    let alone = std::slice::from_ref(a);
    let offline = [b.zone_id(0)];
    assert!(
        a.restorable_dismissals(1, std::slice::from_ref(&legacy), alone, &offline)
            .is_err()
    );
    assert!(
        a.restorable_dismissals(1, &[legacy, b.zone_id(0)], alone, &[])
            .is_err()
    );
    assert!(b.restorable_dismissals(1, &mixed, alone, &[]).is_err());
    client.disconnect();
    ended(&mut peer);
}

#[test]
fn truncated_and_future_sdk6_descriptors_never_supply_setup_capabilities() {
    for end in (4..TWELVE_V6.len()).step_by(9).chain([TWELVE_V6.len() - 1]) {
        let mut truncated = TWELVE_V6[..end].to_vec();
        truncated[..4].copy_from_slice(&(end as u32).to_le_bytes());
        let (meta, mode) = parse_controller_data(0, &truncated, 6);
        assert!(meta.zones.is_empty() && !meta.link.valid && mode.is_none());
    }
    assert!(parse_controller_data(0, EMPTY_V6, 7).0.zones.is_empty());
}

#[test]
fn raw_sdk6_segments_keep_local_matrix_and_group_flags() {
    let mut body = TWELVE_V6.to_vec();
    let name = b"Corsair RGB Header 2\0";
    let at = body.windows(name.len()).position(|n| n == name).unwrap() + name.len() + 18;
    assert_eq!(&body[at..at + 2], &[0, 0]);
    let mut segment = vec![1, 0, 4, 0, b'F', b'a', b'n', 0];
    for field in [2u32, 0, 12] {
        segment.extend(field.to_le_bytes());
    }
    segment.extend(16u16.to_le_bytes());
    for field in [1u32, 2, 0, 11, 1] {
        segment.extend(field.to_le_bytes());
    }
    body.splice(at..at + 2, segment);
    let len = body.len() as u32;
    body[..4].copy_from_slice(&len.to_le_bytes());
    let meta = parse_controller_data(0, &body, 6).0;
    assert_eq!(meta.led_count, 12);
    let fan = &meta.zones[1].setup.segments[0];
    assert_eq!(
        (fan.name.as_str(), fan.zone_type, fan.led_count, fan.flags),
        ("Fan", OpenRgbZoneType::Matrix, 12, 1)
    );
    assert_eq!(fan.matrix_map, [0, 11]);
    assert!(meta.resize_support(1).is_err());
}

#[test]
fn model_allowlist_handles_physical_headers_and_aggregate_limits() {
    for (fixture, usb, zones, limit) in [
        (PRO, (0x1b1c, 0x0c0b), 2, 204),
        (CORE, (0x1b1c, 0x0c1a), 2, 204),
        (NOLLIE8, (0x16d2, 0x1f01), 8, 126),
        (NOLLIE16, (0x3061, 0x4716), 16, 256),
        (RAZER, (0x1532, 0x0f1f), 6, 80),
    ] {
        for body in [fixture.empty_v6, fixture.twelve_v6] {
            let mut meta = parse_controller_data(0, body, 6).0;
            assert_eq!(meta.usb_vid_pid, Some(usb));
            assert!(meta.requires_full_frame());
            assert_eq!(meta.zones.len(), zones);
            for i in 0..=fixture.zone {
                assert_eq!(meta.resize_limit(i), Ok(limit), "{} / {i}", meta.name);
            }
            // The common Corsair driver advertises a second header on the single-port Core.
            if fixture.zone + 1 < zones {
                assert!(meta.resize_support(1).is_err());
            }
            meta.name.push_str(" OS2");
            assert!(meta.resize_support(0).is_err());
        }
    }
    // Load the real six-zone descriptor, then model a nearly full rig.
    let mut other = parse_controller_data(0, RAZER.empty_v6, 6).0;
    for suffix in ["", "&mi_01", "&mi_00&mi_01", "&mi_00&mi_00"] {
        let mut wrong_interface = other.clone();
        wrong_interface.location = other.location.replace("&mi_00", suffix);
        assert!(wrong_interface.resize_support(0).is_err());
    }
    for (i, z) in other.zones.iter_mut().enumerate() {
        z.start_led = other.led_count;
        z.led_count = [80, 80, 65, 0, 0, 0][i];
        z.setup.configured_leds = z.led_count;
        z.setup.flags |= setup::CONFIGURED_SIZE;
        other.led_count += z.led_count;
    }
    assert_eq!(other.resize_limit(5), Ok(15));
    assert_eq!(other.resize_limit(2), Ok(80));
    assert!(other.zones[5].manually_configured());
    let mut pair = [other.clone(), other];
    pair[1].serial = "Other-Unit".into();
    pair[1].location = pair[1].location.replace("#fixture-instance", "#other");
    setup::mark_inventory(&mut pair);
    assert!(
        pair.iter()
            .all(|m| m.link.ambiguous && m.resize_support(0).is_err())
    );
}

#[test]
fn strict_setup_does_not_infer_support_from_names_or_nonzero_ranges() {
    let valid = parse_controller_data(0, EMPTY_V6, 6).0;
    assert!(valid.resize_support(1).is_ok());
    let edits: [fn(&mut OpenRgbControllerMeta); 15] = [
        |m| m.link.flags = 2,
        |m| m.link.flags = 4,
        |m| m.zones[1].setup.flags |= ZONE_SIZE_EFFECTS_ONLY,
        |m| m.zones[0].setup.flags = 0,
        |m| m.zones[0].name = "Edited".into(),
        |m| m.zones[0].leds_max = 205,
        |m| m.serial = "0000".into(),
        |m| m.version = "0.0.0".into(),
        |m| m.version = "+1.2.3".into(),
        |m| m.version = "01.2.3".into(),
        |m| m.location = "HID: invalid".into(),
        |m| m.link.server_protocol = 5,
        |m| m.usb_vid_pid = Some((0x1b1c, 0x0c10)),
        |m| m.has_direct_mode = false,
        |m| m.remote_sdk = true,
    ];
    for edit in edits {
        let mut bad = valid.clone();
        edit(&mut bad);
        assert!(bad.resize_support(1).is_err());
    }
}

fn expect(peer: &mut TcpStream, device: u32, kind: u32, body: &[u8]) {
    assert_eq!(read_packet(peer), Some((device, kind, body.to_vec())));
}
fn reply(peer: &mut TcpStream, device: u32, kind: u32, body: &[u8]) {
    peer.write_all(&encode_packet(device, kind, body)).unwrap();
}
fn ack(peer: &mut TcpStream, device: u32, kind: u32, status: u32) {
    reply(
        peer,
        device,
        10,
        &[kind.to_le_bytes(), status.to_le_bytes()].concat(),
    );
}
fn ended(peer: &mut TcpStream) {
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    // In particular, no fallback to indexed packet 1000 or mode activation.
    match peer.read(&mut [0u8]) {
        Ok(0) => (),
        Err(e) if e.kind() == ErrorKind::ConnectionReset => (),
        other => panic!("unexpected data after setup: {other:?}"),
    }
}
fn inventory(peer: &mut TcpStream, body: &[u8]) {
    expect(peer, 0, 0, &[]);
    reply(peer, 0, 0, &1u32.to_le_bytes());
    expect(peer, 0, 1, &5u32.to_le_bytes());
    reply(peer, 0, 1, body);
}

fn inventory_ids(peer: &mut TcpStream, id: u32) {
    expect(peer, 0, 0, &[]);
    reply(peer, 0, 0, &[1u32.to_le_bytes(), id.to_le_bytes()].concat());
    ack(peer, 0, 0, 0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Success,
    DifferentUnit,
    Hotplug,
    QueuedHotplug,
    ChangedOwner,
    Nack,
    WrongAck,
    Stall,
    NoChange,
    ReplacedAfter,
    InconsistentReturn,
}

fn replace_serial(body: &[u8]) -> Vec<u8> {
    let mut next = body.to_vec();
    let serial = b"AIRGLOW-FIXTURE-01";
    let at = body
        .windows(serial.len())
        .position(|w| w == serial)
        .unwrap();
    next[at + serial.len() - 1] = b'2';
    next
}

fn service(mut peer: TcpStream, case: Case, fixture: SizingFixture) -> TcpStream {
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    inventory(&mut peer, fixture.empty_v5);
    expect(&mut peer, 0, 40, &6u32.to_le_bytes());
    reply(&mut peer, 0, 40, &6u32.to_le_bytes());
    reply(&mut peer, 0, 51, b"Fixture\0");
    ack(&mut peer, 0, 40, 0);
    inventory_ids(&mut peer, DEVICE_ID);
    expect(&mut peer, DEVICE_ID, 1, &[]);
    if case == Case::Hotplug {
        reply(&mut peer, 0, 100, &[]);
        return peer;
    }
    if case == Case::DifferentUnit {
        reply(&mut peer, DEVICE_ID, 1, &replace_serial(fixture.empty_v6));
    } else {
        reply(&mut peer, DEVICE_ID, 1, fixture.empty_v6);
    }
    if case == Case::QueuedHotplug {
        // The entire ACK and the start of the next message arrive together.
        // At this point no configuration command has been attempted.
        let mut bytes = encode_packet(DEVICE_ID, 10, &[1, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&encode_packet(0, 100, &[])[..3]);
        peer.write_all(&bytes).unwrap();
        return peer;
    }
    ack(&mut peer, DEVICE_ID, 1, 0);
    if matches!(case, Case::DifferentUnit | Case::ChangedOwner) {
        return peer;
    }
    // Non-positional server ID. Body is signed zone index and signed count.
    expect(
        &mut peer,
        DEVICE_ID,
        1000,
        &[fixture.zone as u8, 0, 0, 0, 12, 0, 0, 0],
    );
    match case {
        Case::Stall => return peer,
        Case::Nack => {
            ack(&mut peer, DEVICE_ID, 1000, 3);
            return peer;
        }
        Case::WrongAck => {
            ack(&mut peer, 0, 1000, 0);
            return peer;
        }
        _ => {}
    }
    // A real server may signal before or after ACK. It is not a readback.
    let mut signal = Vec::new();
    signal.extend(((fixture.twelve_v6.len() + 4) as u32).to_le_bytes());
    signal.extend(3u32.to_le_bytes());
    signal.extend(&fixture.twelve_v6[4..]);
    reply(&mut peer, DEVICE_ID, 1150, &signal);
    ack(&mut peer, DEVICE_ID, 1000, 0);
    expect(&mut peer, DEVICE_ID, 1, &[]);
    reply(
        &mut peer,
        DEVICE_ID,
        1,
        if case == Case::NoChange {
            fixture.empty_v6
        } else {
            fixture.twelve_v6
        },
    );
    ack(&mut peer, DEVICE_ID, 1, 0);
    if case == Case::NoChange {
        return peer;
    }
    if case == Case::ReplacedAfter {
        inventory_ids(&mut peer, DEVICE_ID + 1);
        return peer;
    }
    inventory_ids(&mut peer, DEVICE_ID);
    expect(&mut peer, 0, 40, &5u32.to_le_bytes());
    reply(&mut peer, 0, 40, &6u32.to_le_bytes());
    inventory(
        &mut peer,
        if case == Case::InconsistentReturn {
            fixture.empty_v5
        } else {
            fixture.twelve_v5
        },
    );
    peer
}

#[test]
fn confirmed_setup_rebinds_only_after_ack_and_two_independent_reads() {
    for (fixture, limit) in [
        (PRO, 204),
        (CORE, 204),
        (NOLLIE8, 126),
        (NOLLIE16, 256),
        (RAZER, 80),
    ] {
        confirmed_setup(fixture, limit);
    }
}

fn confirmed_setup(fixture: SizingFixture, limit: usize) {
    let (mut client, peer) = worker_session(6, &[fixture.empty_v5.to_vec()]);
    let zone = fixture.zone;
    let request = OpenRgbResizeRequest {
        zone_index: zone,
        ..setup(&client)
    };
    assert_eq!(request.controller.resize_limit(zone), Ok(limit));
    let local = peer.peer_addr().unwrap();
    let remote = peer.local_addr().unwrap();
    assert_eq!(client.endpoints(), Some((local, remote)));
    let old_plan = client.build_routes_for_zones(&[request.controller.zone_id(zone)], &[]);
    assert!(old_plan.routes.is_empty());
    let server = thread::spawn(move || service(peer, Case::Success, fixture));
    let mut owner_calls = 0;
    let status = client
        .resize_zone(
            &request,
            |a, b| {
                owner_calls += 1;
                (a, b) == (local, remote)
            },
            &[],
        )
        .unwrap();
    let mut peer = server.join().unwrap();
    assert_eq!(owner_calls, 2);
    assert_eq!(status.controllers[0].led_count, 12);
    let next = client.controller_meta()[0].clone();
    for (i, header) in next.zones.iter().enumerate() {
        assert_eq!(header.led_count, if i == zone { 12 } else { 0 });
        assert_eq!(header.manually_configured(), i == zone);
    }
    assert_ne!(next.link.session_id, request.controller.link.session_id);
    assert_eq!(next.zone_id(zone), request.controller.zone_id(zone));
    let plan = client.build_routes_for_zones(&[next.zone_id(zone)], &[]);
    assert_ne!(plan.session_id, old_plan.session_id);
    assert_eq!(plan.route_zones, vec![(0, vec![(zone as u32, 0)])]);
    assert!(client.resize_zone(&request, |_, _| true, &[]).is_err());
    let frames = [compatibility::frame(
        next.zone_id(zone),
        vec![[2, 3, 4]; 12],
    )];
    client.push_routed_plan_with_orders(&plan, &frames, &[ColorOrder::Rgb]);
    let (slot, kind, _) = read_packet(&mut peer).unwrap();
    assert_eq!((slot, kind), (0, 1101));
    expect(
        &mut peer,
        0,
        1050,
        &encode_update_leds(&frames[0].colors, ColorOrder::Rgb),
    );
    client.disconnect();
    ended(&mut peer);

    // Reconnect to a fixture simulating the server loading Configuration.json.
    // The local client must neither issue a resize nor acquire the device.
    let mut restarted = connect_worker(&mut client, 6, &[fixture.twelve_v5.to_vec()]);
    assert_eq!(client.controller_meta()[0].zones[zone].led_count, 12);
    assert_eq!(
        client.controller_meta()[0].zone_id(zone),
        next.zone_id(zone)
    );
    assert_ne!(
        client.controller_meta()[0].link.session_id,
        next.link.session_id
    );
    client.disconnect();
    ended(&mut restarted);
}

#[test]
fn rejected_ambiguous_stale_or_interrupted_changes_never_replay() {
    for case in [
        Case::DifferentUnit,
        Case::ChangedOwner,
        Case::Hotplug,
        Case::QueuedHotplug,
        Case::Nack,
        Case::WrongAck,
        Case::Stall,
        Case::NoChange,
        Case::ReplacedAfter,
        Case::InconsistentReturn,
    ] {
        let (mut client, peer) = worker_session(6, &[EMPTY_V5.to_vec()]);
        let request = setup(&client);
        let server = thread::spawn(move || service(peer, case, PRO));
        let start = Instant::now();
        let mut checked = false;
        let err = client
            .resize_zone(
                &request,
                |_, _| {
                    let authorized = !checked || case != Case::ChangedOwner;
                    checked = true;
                    authorized
                },
                &[],
            )
            .unwrap_err();
        let mut peer = server.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(2), "{case:?}");
        assert_eq!(
            err.contains("may have changed"),
            !matches!(
                case,
                Case::DifferentUnit | Case::ChangedOwner | Case::Hotplug | Case::QueuedHotplug
            ),
            "{case:?} {err}"
        );
        assert!(!client.is_connected() && client.controller_meta().is_empty());
        assert!(client.resize_zone(&request, |_, _| true, &[]).is_err());
        ended(&mut peer);
    }
}

#[test]
fn external_unconfirmed_overlimit_owned_dismissed_or_reconnected_never_issue_resize() {
    let (mut client, mut peer) = worker_session(6, &[EMPTY_V5.to_vec()]);
    let original = setup(&client);
    let mut request = original.clone();
    request.confirmed = false;
    assert!(client.resize_zone(&request, |_, _| panic!(), &[]).is_err());
    request.confirmed = true;
    for n in [0, 205, usize::MAX] {
        request.led_count = n;
        assert!(client.resize_zone(&request, |_, _| panic!(), &[]).is_err());
    }
    request = original.clone();
    assert!(client.resize_zone(&request, |_, _| false, &[]).is_err());
    let dismissed = request.controller.zone_id(1);
    assert!(
        client
            .resize_zone(&request, |_, _| panic!(), &[dismissed])
            .is_err()
    );
    client.set_native_rgb_paths(vec![("fixture".to_string(), 0x1b1c, 0x0c0b)]);
    assert!(
        client
            .resize_zone(&setup(&client), |_, _| panic!(), &[])
            .is_err()
    );
    client.disconnect();
    ended(&mut peer);
    client.set_native_rgb_paths(Vec::new());
    let mut next = connect_worker(&mut client, 6, &[EMPTY_V5.to_vec()]);
    assert!(client.resize_zone(&original, |_, _| panic!(), &[]).is_err());
    client.disconnect();
    ended(&mut next);
    let mut duplicate = connect_worker(&mut client, 6, &[EMPTY_V5.to_vec(), EMPTY_V5.to_vec()]);
    assert!(client.controller_meta().iter().all(|m| m.link.ambiguous));
    assert!(
        client
            .resize_zone(&setup(&client), |_, _| panic!(), &[])
            .is_err()
    );
    client.disconnect();
    ended(&mut duplicate);
}
