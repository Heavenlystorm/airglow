//! A synthetic SDK peer with one active output. Capture every byte on the
//! original TCP connection across cancellation and an optional blackout.
use super::*;
use crate::{config::ColorOrder, engine::ZoneFrame, geometry::ZoneLayout, openrgb::encode_packet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc;

const LIMIT: Duration = Duration::from_secs(3);

fn connected() -> (OpenRgbClient, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let peer = thread::spawn(move || {
        let until = Instant::now() + LIMIT;
        let mut conn = loop {
            if let Ok((conn, _)) = listener.accept() {
                break conn;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        };
        drop(listener);
        conn.set_nonblocking(false).unwrap();
        conn.set_read_timeout(Some(LIMIT)).unwrap();
        conn.set_write_timeout(Some(LIMIT)).unwrap();
        // Queue the deterministic v5 handshake replies. Nothing here
        // answers an SDK 6 negotiation or accepts a resize.
        let descriptor = include_bytes!("../../../openrgb/fixtures/node-pro-v5-12.bin");
        for packet in [
            encode_packet(0, 40, &6u32.to_le_bytes()),
            encode_packet(0, 0, &1u32.to_le_bytes()),
            encode_packet(0, 1, descriptor),
        ] {
            conn.write_all(&packet).unwrap();
        }
        let mut trace = Vec::new();
        conn.take(1024 * 1024).read_to_end(&mut trace).unwrap();
        trace
    });
    let mut sdk = OpenRgbClient::new();
    assert!(sdk.ensure_connected("127.0.0.1", port).connected);
    (sdk, peer)
}

fn packets(mut bytes: &[u8]) -> Vec<u32> {
    let mut trace = Vec::new();
    while !bytes.is_empty() {
        assert_eq!(&bytes[..4], b"ORGB");
        let kind = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let size = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let body = &bytes[16..16 + size];
        if kind == 1050 {
            assert_eq!(body.len(), 6 + 4 * 12);
            assert!(body[6..].iter().all(|byte| *byte == 0));
        }
        trace.push(kind);
        bytes = &bytes[16 + size..];
    }
    trace
}

#[test]
fn cancellation_returns_the_same_stream_for_one_blackout_and_never_replays_a_resize() {
    for wake in [false, true] {
        let (mut sdk, peer) = connected();
        let endpoints = sdk.endpoints().unwrap();
        let request = OpenRgbResizeRequest {
            controller: sdk.controller_meta()[0].clone(),
            zone_index: 1,
            led_count: 24,
            confirmed: true,
        };
        let (entered, waiting) = mpsc::channel();
        let (release, stalled) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let work = thread::spawn(move || {
            let result = sdk.resize_zone(
                &request,
                |local, server| {
                    assert_eq!((local, server), endpoints);
                    entered.send(()).unwrap();
                    stalled.recv_timeout(LIMIT).unwrap();
                    assert!(stop.load(Ordering::Acquire));
                    false
                },
                &[],
            );
            assert!(result.is_err());
            (sdk, result)
        });
        let mut worker = Worker::default();
        worker.transaction = Some(Transaction {
            routing: queued().routing(),
            id: "output".into(),
            count: 24,
            previous: 12,
            cancelled,
            work,
        });
        let mut client = OpenRgbClient::new();
        waiting.recv_timeout(LIMIT).unwrap();
        let desired = suspended();
        assert!(worker.park(&mut client, None));
        if wake {
            desired.0.lock().unwrap().resume_fans();
        }
        release.send(()).unwrap();
        // Retire the deliberately blocked job before checking the public
        // generation gate so scheduler jitter cannot consume the sleep budget.
        let end = Instant::now() + LIMIT;
        while !worker.transaction.as_ref().unwrap().work.is_finished() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        let ready = worker.reclaim_blackout(&mut client, &desired, Some((1, 0)));
        assert_eq!(ready, !wake);
        if ready {
            assert_eq!(client.endpoints(), Some(endpoints));
            let id = client.controller_meta()[0].zone_id(1);
            let plan = client.build_routes_for_zones(std::slice::from_ref(&id), &[]);
            let frame = ZoneFrame {
                zone_id: id,
                zone_name: "test".into(),
                enabled: true,
                layout: ZoneLayout::Strip {
                    leds: 12,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.4,
                    reverse: false,
                },
                canvas_pos: Arc::default(),
                fan_rings: Arc::default(),
                colors: vec![[0; 3]; 12],
            };
            client.push_routed_plan_with_orders(&plan, &[frame], &[ColorOrder::Rgb]);
        } else {
            assert!(worker.poll(&mut client, true).is_none());
        }
        assert!(worker.take_rescan());
        client.disconnect();
        let trace = packets(&peer.join().unwrap());
        assert_eq!(trace[..4], [40, 50, 0, 1]);
        assert!(!trace.contains(&1000));
        assert_eq!(
            trace.iter().filter(|&&kind| kind == 1050).count(),
            usize::from(!wake)
        );
        assert_eq!(&trace[4..], if wake { &[][..] } else { &[1101, 1050][..] });
    }
}
