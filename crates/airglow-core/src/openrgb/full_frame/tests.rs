use crate::openrgb::{
    compatibility::{frame, worker_session},
    tests::{build_mock_controller_data, write_bstring},
    *,
};

const NODE: &[u8] = include_bytes!("../fixtures/node-pro-v5-12.bin");

/// Build a synthetic SDK 5 stream descriptor with the exact driver identity
/// and two live outputs separated by empty channels where applicable.
fn descriptor(name: &str) -> Vec<u8> {
    let (vendor, description, pair, channels) = match name {
        "Corsair Lighting Node Pro" => (
            "Corsair",
            "Corsair Lighting Node Device",
            "vid_1b1c&pid_0c0b",
            2,
        ),
        "Corsair Lighting Node Core" => (
            "Corsair",
            "Corsair Lighting Node Device",
            "vid_1b1c&pid_0c1a",
            2,
        ),
        "Nollie 8CH" => ("Nollie", "Nollie Controller Device", "vid_16d2&pid_1f01", 8),
        "Nollie 16CH" => (
            "Nollie",
            "Nollie Controller Device",
            "vid_3061&pid_4716",
            16,
        ),
        "Razer Chroma Addressable RGB Controller" => (
            "Razer",
            "Razer Addressable Device",
            "vid_1532&pid_0f1f&mi_00",
            6,
        ),
        _ => panic!("unknown test model"),
    };
    let mut zones = vec![("empty", 1, 0); channels];
    zones[0] = ("first", 1, 3);
    if !name.ends_with("Core") {
        zones[channels - 1] = ("last", 1, 2);
    }
    let mut body = build_mock_controller_data(
        name,
        vendor,
        "test-serial",
        &format!(r"HID: \\?\hid#{pair}#fixture"),
        &["Direct"],
        &zones,
        5,
    );
    body[4..8].copy_from_slice(&4i32.to_le_bytes());
    let mut original = Vec::new();
    write_bstring(&mut original, "Mock device");
    let start = body
        .windows(original.len())
        .position(|field| field == original)
        .unwrap();
    let mut replacement = Vec::new();
    write_bstring(&mut replacement, description);
    body.splice(start..start + original.len(), replacement);
    let len = body.len() as u32;
    body[..4].copy_from_slice(&len.to_le_bytes());
    body
}

fn no_more_packets(mut client: OpenRgbClient, mut peer: TcpStream) {
    client.disconnect();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}

#[test]
fn guarded_identity_is_exact_and_is_never_permission_to_resize() {
    for name in [
        "Corsair Lighting Node Pro",
        "Corsair Lighting Node Core",
        "Nollie 8CH",
        "Nollie 16CH",
        "Razer Chroma Addressable RGB Controller",
    ] {
        let m = parse_controller_data(0, &descriptor(name), 5).0;
        assert!(m.requires_full_frame(), "{name}");
        assert!(m.resize_support(0).is_err());
        let mut external = m.clone();
        external.remote_sdk = true;
        external.location = "HID: /dev/hidraw7".into();
        external.usb_vid_pid = None;
        assert!(external.requires_full_frame());
        assert!(external.resize_support(0).is_err());
        external.location = "DDP: 192.0.2.1:4048".into();
        assert!(!external.requires_full_frame());
        for edit in [
            (|m: &mut OpenRgbControllerMeta| m.vendor.clear()) as fn(&mut OpenRgbControllerMeta),
            |m| m.name.push_str(" Plus"),
            |m| m.description.push_str(" v2"),
            |m| m.usb_vid_pid = Some((0x1234, 0xabcd)),
            |m| m.device_type = 1,
        ] {
            let mut other = m.clone();
            edit(&mut other);
            assert!(!other.requires_full_frame(), "{other:?}");
        }
    }
}

#[test]
fn route_coverage_requires_real_contiguous_outputs_and_no_duplicates() {
    let mut m = parse_controller_data(0, &descriptor("Nollie 16CH"), 5).0;
    assert!(m.has_full_route([15, 0]));
    assert!(!m.has_full_route([0]));
    assert!(!m.has_full_route([0, 15, 15]));
    assert!(!m.has_full_route([0, 15, 16]));
    assert!(!m.has_full_route([0, 15, 4]));
    m.led_count += 1;
    assert!(!m.has_full_route([0, 15]));
    m.led_count -= 1;
    m.zones[15].start_led -= 1;
    assert!(!m.has_full_route([0, 15]));
    let empty = parse_controller_data(0, include_bytes!("../fixtures/node-pro-v5-0.bin"), 5).0;
    assert!(empty.has_full_route([]));
    assert!(!empty.has_full_route([0]));
}

#[test]
fn complete_old_layouts_are_fitted_per_channel_and_sent_in_one_commit() {
    for name in [
        "Corsair Lighting Node Pro",
        "Nollie 8CH",
        "Nollie 16CH",
        "Razer Chroma Addressable RGB Controller",
    ] {
        let (mut client, mut peer) = worker_session(6, &[descriptor(name)]);
        let m = &client.controller_meta()[0];
        let last = m.zones.len() - 1;
        // The layout is in reverse order. One legacy alias has one color,
        // the other has a two-stop gradient. No interpolation across zones.
        let ids = [
            format!("openrgb:{}/z{last}", m.slug),
            format!("openrgb:{}/z0", m.slug),
        ];
        let frames = [
            frame(ids[0].clone(), vec![[20, 30, 40]]),
            frame(ids[1].clone(), vec![[0, 0, 0], [100, 50, 10]]),
        ];
        let order = [ColorOrder::Bgr, ColorOrder::Grb];
        let plan = client.build_routes_for_zones(&ids, &[]);
        client.push_routed_plan_with_orders(&plan, &frames, &order);
        let (index, kind, _) = read_packet(&mut peer).unwrap();
        assert_eq!((index, kind), (0, PKT_UPDATE_MODE));
        let expected = [
            [0, 0, 0],
            [25, 50, 5],
            [50, 100, 10],
            [40, 30, 20],
            [40, 30, 20],
        ];
        assert_eq!(
            read_packet(&mut peer).unwrap(),
            (
                0,
                PKT_UPDATE_LEDS,
                encode_update_leds(&expected, ColorOrder::Rgb)
            )
        );
        // A subsequent unchanged frame remains deduplicated.
        client.push_routed_plan_with_orders(&plan, &frames, &order);
        no_more_packets(client, peer);
    }
}

#[test]
fn missing_dismissed_or_mismatched_frames_never_arm_the_driver_or_use_a_fallback() {
    for name in [
        "Corsair Lighting Node Pro",
        "Nollie 8CH",
        "Nollie 16CH",
        "Razer Chroma Addressable RGB Controller",
    ] {
        let (mut client, peer) = worker_session(6, &[descriptor(name)]);
        let m = client.controller_meta()[0].clone();
        let ids = [m.zone_id(0), m.zone_id(m.zones.len() - 1)];
        let mut frames = [
            frame(ids[0].clone(), vec![[1; 3]; 3]),
            frame(ids[1].clone(), vec![[2; 3]; 2]),
        ];
        let plan = client.build_routes_for_zones(&ids, &[]);
        let partial = client.build_routes_for_zones(&ids[..1], &[]);
        let removed = client.build_routes_for_zones_with_dismissed(&ids, &[], &ids[1..]);
        assert_eq!(partial.route_zones, removed.route_zones);
        assert_eq!(removed.route_zones, [(0, vec![(0, 0)])]);
        client.push_routed_plan_with_orders(&partial, &frames, &[]);
        client.push_routed_frames(&partial.routes, &frames);
        client.push_routed_plan_with_orders(&plan, &frames[..1], &[]);
        frames[1].colors.clear();
        client.push_routed_plan_with_orders(&plan, &frames, &[]);
        frames[1] = frame("openrgb:unrelated/z1".into(), vec![[7; 3]; 2]);
        client.push_routed_plan_with_orders(&plan, &frames, &[]);
        assert_eq!(
            client.build_skip_mask_with_dismissed(&[], &ids, &[]),
            [true]
        );
        client.push_colors(&[[3; 3]], ColorOrder::Rgb);
        client.push_controller_colors(&HashMap::from([(m.slug, vec![[9; 3]])]));
        assert!(!client.pending_modes[0].active);
        no_more_packets(client, peer);
    }
}

#[test]
fn partial_after_full_or_rearmed_native_handoff_cannot_touch_a_removed_sibling() {
    let (mut client, mut peer) = worker_session(6, &[descriptor("Nollie 8CH")]);
    let m = &client.controller_meta()[0];
    let ids = [m.zone_id(0), m.zone_id(7)];
    let plan = client.build_routes_for_zones(&ids, &[]);
    let partial = client.build_routes_for_zones_with_dismissed(&ids, &[], &ids[1..]);
    let mut frames = [
        frame(ids[0].clone(), vec![[1; 3]; 3]),
        frame(ids[1].clone(), vec![[2; 3]; 2]),
    ];
    client.push_routed_plan_with_orders(&plan, &frames, &[]);
    assert_eq!(read_packet(&mut peer).unwrap().1, PKT_UPDATE_MODE);
    assert_eq!(read_packet(&mut peer).unwrap().1, PKT_UPDATE_LEDS);
    frames[0].colors.fill([60, 70, 80]);
    client.push_routed_plan_with_orders(&partial, &frames, &[]);
    client.set_native_rgb_paths(vec![("fixture".to_owned(), 0x16d2, 0x1f01)]);
    client.set_native_rgb_paths(Vec::new());
    client.push_routed_plan_with_orders(&partial, &frames, &[]);
    assert!(!client.pending_modes[0].active);
    no_more_packets(client, peer);
}

#[test]
fn dismissal_of_a_live_sibling_prevents_resize_before_any_socket_or_owner_io() {
    let (mut client, peer) = worker_session(6, &[NODE.to_vec()]);
    let request = OpenRgbResizeRequest {
        controller: client.controller_meta()[0].clone(),
        zone_index: 0,
        led_count: 7,
        confirmed: true,
    };
    assert!(request.controller.resize_support(0).is_ok());
    let sibling = format!("openrgb:{}/z1", request.controller.slug);
    let rejected = client
        .resize_zone(
            &request,
            |_, _| panic!("unnecessary ownership check"),
            &[sibling],
        )
        .unwrap_err();
    assert!(rejected.contains("dismissed"));
    no_more_packets(client, peer);
}
