use super::*;

#[test]
fn rejects_wayland_and_remote_or_invalid_displays_before_opening_x11() {
    for display in [":1.0", "unix:1.0", "unix/:1.0", "local/:1.0"] {
        assert_eq!(
            local_display(Some(display), Some("x11"), false, false).unwrap(),
            "unix/:1.0"
        );
        for (session, socket, name) in [
            (Some("Wayland"), false, false),
            (None, true, false),
            (None, false, true),
        ] {
            assert_eq!(
                local_display(Some(display), session, name, socket),
                Err(WAYLAND_ERROR)
            );
        }
    }
    for display in [
        None,
        Some(""),
        Some("remote:0"),
        Some("localhost:10.0"),
        Some(":"),
        Some(":1.2.3"),
        Some(":65536.0"),
        Some(":0.65536"),
    ] {
        assert_eq!(
            local_display(display, None, false, false),
            Err(DISPLAY_ERROR)
        );
    }
}

#[test]
fn selects_virtual_primary_and_secondary_without_offscreen_reads() {
    let desktop = Region {
        x: 0,
        y: 0,
        width: 2560,
        height: 1080,
    };
    let left = Region {
        width: 1280,
        ..desktop
    };
    let right = Region { x: 1280, ..left };
    let mut monitors = [(false, left), (true, right)];
    assert_eq!(select_region(desktop, &mut monitors, 0), Some(desktop));
    assert_eq!(select_region(desktop, &mut monitors, 1), Some(right));
    assert_eq!(select_region(desktop, &mut monitors, 2), Some(left));
    assert_eq!(select_region(desktop, &mut monitors, 3), Some(right));
    assert_eq!(select_region(desktop, &mut [], 1), Some(desktop));
    for bad in [
        Region { x: 1281, ..right },
        Region { width: 0, ..left },
        Region {
            y: u16::MAX,
            ..left
        },
    ] {
        assert_eq!(select_region(desktop, &mut [(true, bad)], 1), None);
    }
}

#[test]
fn decodes_truecolor_rgb565_packed24_bgra_and_ten_bit_visuals() {
    let mut grid = Vec::new();
    for (bits, masks, msb, pixel) in [
        (16, [0xf800, 0x07e0, 0x001f], false, vec![0x1f, 0xf8]),
        (16, [0xf800, 0x07e0, 0x001f], true, vec![0xf8, 0x1f]),
        (24, [0xff0000, 0xff00, 0xff], true, vec![0xff, 0, 0xff]),
        (
            32,
            [0xff0000, 0xff00, 0xff],
            false,
            vec![0xff, 0, 0xff, 0x80],
        ),
        (
            32,
            [0x3ff00000, 0xffc00, 0x3ff],
            false,
            vec![0xff, 0x03, 0xf0, 0x3f],
        ),
    ] {
        let layout = PixelLayout::new(bits, 32, msb, masks).unwrap();
        let data = pixel.repeat(SUBSAMPLES * SUBSAMPLES);
        assert!(layout.decode(&data, 1, 1, &mut grid));
        assert_eq!(grid, vec![[1., 0., 1.]]);
        assert!(!layout.decode(&data[..data.len() - 1], 1, 1, &mut grid));
        assert!(!layout.decode(&data, usize::MAX, 1, &mut grid));
    }
}

#[test]
fn averages_each_screen_cell_independently_and_rejects_bad_masks() {
    let masks = [0xff0000, 0xff00, 0xff];
    let layout = PixelLayout::new(32, 32, false, masks).unwrap();
    let mut data = Vec::new();
    for y in 0..SUBSAMPLES * 2 {
        for x in 0..SUBSAMPLES * 2 {
            data.extend([
                if x % 2 == 0 { 0 } else { 255 },
                if x < SUBSAMPLES { 255 } else { 0 },
                if y < SUBSAMPLES { 255 } else { 0 },
                0,
            ]);
        }
    }
    let mut grid = Vec::new();
    assert!(layout.decode(&data, 2, 2, &mut grid));
    assert_eq!(
        grid,
        [[1., 1., 0.5], [1., 0., 0.5], [0., 1., 0.5], [0., 0., 0.5]]
    );
    for invalid in [[0, 2, 4], [3, 2, 4], [5, 2, 8], [1, 2, 1 << 20]] {
        assert!(PixelLayout::new(16, 16, false, invalid).is_none());
    }
    assert!(PixelLayout::new(8, 8, false, masks).is_none());
    assert!(PixelLayout::new(32, 0, false, masks).is_none());
}

#[test]
fn never_falls_back_to_input_and_refuses_a_moved_monitor() {
    for name in [c"", c"@DEFAULT_SOURCE@", c"@DEFAULT_MONITOR@"] {
        assert!(Monitor::from_sink(1, name).is_none());
    }
    assert!(Monitor::from_sink(u32::MAX, c"speakers.monitor").is_none());
    let monitor = Monitor::from_sink(7, c"speakers.monitor").unwrap();
    assert!(monitor.matches(7, c"speakers.monitor"));
    assert!(!monitor.matches(7, c"microphone"));
    assert!(!monitor.matches(8, c"speakers.monitor"));
}

#[test]
fn fragmented_mono_audio_reaches_the_existing_fft_and_ignores_nonfinite_samples() {
    let mut playback = Playback::new();
    let tone: Vec<u8> = (0..FFT_SIZE)
        .flat_map(|i| {
            let time = i as f32 / DEFAULT_SAMPLE_RATE as f32;
            (0.5 * (std::f32::consts::TAU * 440.0 * time).sin()).to_le_bytes()
        })
        .collect();
    assert!(playback.push(&tone[..28], 0.1).unwrap().is_none());
    let frame = playback.push(&tone[28..], 0.2).unwrap().unwrap();
    assert!(frame.level > 0.0 && frame.bands.iter().any(|b| *b > 0.0));
    let frame = playback
        .push(&f32::NAN.to_le_bytes().repeat(FFT_SIZE), 0.3)
        .unwrap()
        .unwrap();
    assert!(frame.level.is_finite() && frame.bands.iter().all(|b| b.is_finite()));
    assert!(playback.push(&[0, 1, 2], 0.4).is_err());
    assert!(playback.push(&vec![0; MAX_PACKET_BYTES + 4], 0.4).is_err());
}

#[test]
fn input_workers_are_lazy_and_unit_tests_never_use_the_live_desktop_or_microphone() {
    use crate::inputs::{AudioAnalyzer, InputContext, ScreenSampler};
    let mut screen = ScreenSampler::new();
    let mut audio = AudioAnalyzer::new();
    let context = InputContext::capture(&mut screen, false, 1, &mut audio, false, 0.0);
    assert!(screen.worker.is_none() && context.screen.is_none());
    assert!(audio.worker.is_none() && context.audio.is_none());
    audio.set_test_beat(true);
    audio.set_active(true);
    assert!(audio.worker.is_none() && !audio.is_capturing());
    audio.set_test_beat(false);
    assert!(audio.worker.is_none() && audio.last_error().unwrap().contains("disabled"));
    audio.set_active(false);
    assert!(audio.last_error().is_none());
}

#[test]
fn switching_display_or_stopping_discards_a_pending_frame() {
    use crate::inputs::{ScreenWorker, ScreenWorkerShared};
    let worker = ScreenWorker {
        shared: std::sync::Arc::new(ScreenWorkerShared::default()),
        handle: None,
    };
    worker.configure(true, 1);
    let initial = worker.lock().generation;
    worker.lock().latest = Some((1, vec![[1.0; 3]]));
    worker.configure(false, 1);
    worker.configure(true, 1);
    assert!(worker.lock().latest.is_none());
    assert_ne!(worker.lock().generation, initial);
    worker.lock().latest = Some((1, vec![[0.5; 3]]));
    worker.configure(true, 2);
    assert!(worker.lock().latest.is_none());
}

#[test]
fn stale_display_and_connection_failure_clear_the_grid_until_recovery() {
    use crate::inputs::{
        SCREEN_H, SCREEN_W, ScreenFrame, ScreenSampler, ScreenWorker, ScreenWorkerShared,
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let mut sampler = ScreenSampler::from_frame(ScreenFrame::from_grid(1, 1, vec![[1.; 3]]));
    let shared = Arc::new(ScreenWorkerShared::default());
    sampler.worker = Some(ScreenWorker {
        shared: shared.clone(),
        handle: None,
    });
    sampler.last_capture = Some(Instant::now() - Duration::from_secs(3));
    assert!(!sampler.refresh_if_due());
    assert!(sampler.last_error().is_some() && sampler.frame().is_none());
    {
        let mut state = shared.state.lock().unwrap();
        state.seq = 1;
        state.latest = Some((1, vec![[0.25; 3]; SCREEN_W * SCREEN_H]));
    }
    assert!(sampler.refresh_if_due());
    assert!(sampler.last_error().is_none());
    assert_eq!(sampler.sample([0., 0.], false), [0.25; 3]);
    {
        let mut state = shared.state.lock().unwrap();
        state.error_seq = 1;
        state.last_error = Some("display disconnected".into());
    }
    assert!(!sampler.refresh_if_due());
    assert!(sampler.frame().is_none() && sampler.smooth_buf.is_empty());
    assert_eq!(sampler.last_error(), Some("display disconnected"));
}
