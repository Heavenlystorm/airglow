use super::OpenRgbNetworkProvider;
use crate::openrgb::{
    ColorOrder, OpenRgbControllerMeta, OpenRgbResizeRequest,
    compatibility::{frame, worker_session},
    encode_update_leds, parse_controller_data, read_packet,
};
use std::io::Read;

const DDP: &[u8] = include_bytes!("../fixtures/ddp.bin");
const DDP_GROUP: &[u8] = include_bytes!("../fixtures/ddp-group.bin");
const BARS: &[u8] = include_bytes!("../fixtures/govee-H6046.bin");
const FALLBACK: &[u8] = include_bytes!("../fixtures/govee-H9999.bin");
const NO_REPLY: &[u8] = include_bytes!("../fixtures/govee-unknown.bin");

fn parse(body: &[u8]) -> OpenRgbControllerMeta {
    parse_controller_data(0, body, 5).0
}

#[test]
fn pinned_govee_shapes_distinguish_direct_from_single_color_fallback() {
    for (bytes, count, layout) in [
        (
            include_bytes!("../fixtures/govee-H6022.bin").as_slice(),
            132,
            "matrix",
        ),
        (BARS, 20, "bars"),
        (include_bytes!("../fixtures/govee-H612F.bin"), 12, "Linear"),
        (include_bytes!("../fixtures/govee-H619A.bin"), 20, "Linear"),
        (include_bytes!("../fixtures/govee-H70B1.bin"), 20, "Linear"),
        (include_bytes!("../fixtures/govee-H607C.bin"), 174, "Linear"),
        (FALLBACK, 1, "One color"),
        (NO_REPLY, 1, "No model reply"),
    ] {
        let mut meta = parse(bytes);
        assert!(meta.has_direct_mode);
        assert!(meta.resize_support(0).is_err());
        let info = meta
            .network_lighting()
            .unwrap_or_else(|| panic!("{}", meta.name));
        assert_eq!(info.provider, OpenRgbNetworkProvider::Govee);
        assert_eq!(info.positions, count);
        assert!(info.layout.contains(layout));
        assert!(!info.external);
        assert!(!format!("{info:?}").contains("192.168."));
        meta.remote_sdk = true;
        assert!(meta.network_lighting().unwrap().external);
    }
}

#[test]
fn ddp_has_no_wled_identity_and_shared_destinations_warn_about_overlap() {
    let mut device = parse(DDP);
    let info = device.network_lighting().unwrap();
    assert_eq!(info.provider, OpenRgbNetworkProvider::Ddp);
    assert_eq!(info.positions, 24);
    assert!(info.provider.setup().contains("4048"));
    assert!(info.guidance.contains("does not identify"));
    device.name = "WLED".into();
    device.zones[0].name = "WLED".into();
    assert_eq!(device.network_lighting(), Some(info));
    assert!(device.resize_support(0).is_err());
    let group = parse(DDP_GROUP).network_lighting().unwrap();
    assert!(group.guidance.contains("overlap"));
    assert!(!format!("{group:?}").contains("192.168."));
}

#[test]
fn mismatched_provider_location_or_modified_layout_gets_no_guidance() {
    for location in [
        "DDP: 127.0.0.1:4048",
        "DDP: 192.168.42.92:80",
        "DDP: example.invalid:4048",
        "DDP: 10.1.1.255:4048",
        "DDP: 224.0.0.1:4048",
        "DDP: 203.0.113.1:4048",
    ] {
        let mut device = parse(DDP);
        device.location = location.into();
        assert!(device.network_lighting().is_none());
    }
    let mut bars = parse(BARS);
    bars.zones[0].matrix_map.swap(0, 11);
    assert!(bars.network_lighting().is_none());
    let mut wrong_sku = parse(FALLBACK);
    wrong_sku.name = "Govee H6046".into();
    assert!(wrong_sku.network_lighting().is_none());
    let mut bad = parse(BARS);
    bad.version.clear();
    assert!(bad.network_lighting().is_none());
    let mut spoof = parse(DDP);
    spoof.vendor = "Govee".into();
    assert!(spoof.network_lighting().is_none());
    for bytes in [BARS, DDP, NO_REPLY] {
        let mut truncated = bytes[..bytes.len() - 1].to_vec();
        let size = truncated.len() as u32;
        truncated[..4].copy_from_slice(&size.to_le_bytes());
        assert!(parse(&truncated).network_lighting().is_none());
        let mut mutable = parse(bytes);
        mutable.zones[0].leds_max += 1;
        assert!(mutable.network_lighting().is_none());
    }
}

#[test]
fn duplicate_destinations_and_attempted_setup_are_read_only() {
    let (mut client, mut peer) = worker_session(6, &[DDP.to_vec(), DDP.to_vec(), BARS.to_vec()]);
    for i in 0..3 {
        let controller = client.controller_meta()[i].clone();
        let info = controller.network_lighting().unwrap();
        assert_eq!(info.guidance.contains("competing"), i < 2);
        let req = OpenRgbResizeRequest {
            controller,
            zone_index: 0,
            led_count: 7,
            confirmed: true,
        };
        assert!(
            client
                .resize_zone(&req, |_, _| panic!("no owner check needed"), &[])
                .is_err()
        );
    }
    client.disconnect();
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}

#[test]
fn existing_routes_send_only_the_selected_sdk_color_slots() {
    let (mut client, mut peer) =
        worker_session(6, &[BARS.to_vec(), DDP.to_vec(), FALLBACK.to_vec()]);
    for (idx, count, mode) in [(1usize, 24, 0i32), (2, 1, 1)] {
        let meta = &client.controller_meta()[idx];
        assert_eq!(meta.network_lighting().unwrap().positions, count);
        let id = meta.zone_id(0);
        let plan = client.build_routes_for_zones(std::slice::from_ref(&id), &[]);
        let colors = vec![[55, 60, 70]; count];
        client.push_routed_plan_with_orders(&plan, &[frame(id, colors.clone())], &[]);
        let (slot, kind, packet) = read_packet(&mut peer).unwrap();
        assert_eq!((slot, kind), (idx as u32, 1101));
        assert_eq!(&packet[4..8], &mode.to_le_bytes());
        assert_eq!(
            read_packet(&mut peer).unwrap(),
            (
                idx as u32,
                1050,
                encode_update_leds(&colors, ColorOrder::Rgb)
            )
        );
    }
    client.disconnect();
    assert_eq!(peer.read(&mut [0u8; 1]).unwrap(), 0);
}
