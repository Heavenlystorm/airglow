//! Reproducible, low-noise, zero-dependency benchmark harness for `airglow-core`.
//!
//! Run with:
//!   cargo bench -p airglow-core --bench core_perf
//!
//! Optional environment variables / flags:
//!   AIRGLOW_BENCH_JSON=<path>  or --json <path>   Write machine-readable JSON results
//!   AIRGLOW_BENCH_LABEL=<str>  or --label <str>   Label recorded in JSON metadata
//!   AIRGLOW_BENCH_FILTER=<sub > or --filter <sub> Run only benchmarks containing substring

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashSet;
use std::fs;
use std::hint::black_box;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use airglow_core::automations::{
    ALL_DAYS_MASK, Action, AutomationContext, AutomationRule, Trigger, evaluate_rules,
};
use airglow_core::config::{AppConfig, ColorOrder, TempSource, ZoneConfig, default_curves};
use airglow_core::cooling::{
    CoolingChannelSample, CoolingCurveMeta, CoolingRecorder, CoolingSampleInput,
};
use airglow_core::devices::{
    aura_direct_packets, nzxt_fan_packet, nzxt_parse_fans, nzxt_stream_packets,
};
use airglow_core::effects::{
    BlendMode, EffectId, EffectScratch, HARMONIES, Layer, LayerKind, LayerStack, SceneParams,
    default_studio_effects, render_effect_into,
};
use airglow_core::engine::{RgbCrossfader, ZoneFrame};
use airglow_core::fans::{FanHysteresis, curve_duty, source_temp, step_toward, target_duty};
use airglow_core::geometry::{ZoneGeometry, ZoneLayout, sample_case_zones};
use airglow_core::inputs::{
    FFT_SIZE, InputContext, SCREEN_H, SCREEN_W, ScreenFrame, SpectrumProcessor, synthetic_test_beat,
};
use airglow_core::openrgb::{
    OpenRgbClient, encode_packet_into, encode_update_leds_into, slugify,
};
use airglow_core::sensors::{SensorPoller, SensorSnapshot, parse_lhm_bytes};

// ---------------------------------------------------------------------------
// Counting Global Allocator (disabled during timing pass, enabled in alloc pass)
// ---------------------------------------------------------------------------

struct CountingAlloc;

static COUNTING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static REALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            REALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn reset_alloc_counters() {
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    REALLOC_COUNT.store(0, Ordering::SeqCst);
    ALLOC_BYTES.store(0, Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// Harness Core
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
struct BenchRecord {
    name: String,
    category: String,
    units_per_iter: usize,
    samples: usize,
    batch_iters: usize,
    median_ns: f64,
    p95_ns: f64,
    min_ns: f64,
    mad_pct: f64,
    ns_per_unit: Option<f64>,
    allocs_per_iter: f64,
    reallocs_per_iter: f64,
    bytes_per_iter: f64,
}

#[derive(serde::Serialize)]
struct BenchReport {
    suite: String,
    label: String,
    benchmarks: Vec<BenchRecord>,
}

struct Runner {
    filter: Option<String>,
    records: Vec<BenchRecord>,
}

impl Runner {
    fn new(filter: Option<String>) -> Self {
        Self {
            filter,
            records: Vec::new(),
        }
    }

    fn bench<F: FnMut()>(&mut self, name: &str, category: &str, units_per_iter: usize, f: F) {
        self.bench_cfg(name, category, units_per_iter, 31, Duration::from_millis(3), f);
    }

    fn bench_slow<F: FnMut()>(&mut self, name: &str, category: &str, units_per_iter: usize, f: F) {
        self.bench_cfg(name, category, units_per_iter, 15, Duration::from_millis(8), f);
    }

    fn bench_cfg<F: FnMut()>(
        &mut self,
        name: &str,
        category: &str,
        units_per_iter: usize,
        sample_count: usize,
        target_sample_dur: Duration,
        mut f: F,
    ) {
        if let Some(ref flt) = self.filter
            && !name.contains(flt.as_str())
        {
            return;
        }

        COUNTING_ENABLED.store(false, Ordering::SeqCst);

        // Warmup (~60ms or at least 5 iters, capped at 5000)
        let warm_start = Instant::now();
        let mut warm_iters = 0usize;
        while warm_iters < 5 || (warm_start.elapsed() < Duration::from_millis(60) && warm_iters < 5000)
        {
            f();
            warm_iters += 1;
        }
        let warm_elapsed = warm_start.elapsed().as_nanos().max(1) as f64;
        let est_ns = warm_elapsed / warm_iters as f64;
        let target_ns = target_sample_dur.as_nanos() as f64;
        let batch_iters = ((target_ns / est_ns).ceil() as usize).clamp(1, 50_000);

        let mut samples = Vec::with_capacity(sample_count);
        for _ in 0..sample_count {
            let t0 = Instant::now();
            for _ in 0..batch_iters {
                f();
            }
            let dt = t0.elapsed().as_nanos() as f64 / batch_iters as f64;
            samples.push(dt);
        }
        samples.sort_by(|a, b| a.total_cmp(b));

        let median_ns = percentile(&samples, 0.50);
        let p95_ns = percentile(&samples, 0.95);
        let min_ns = samples[0];
        let mut abs_devs: Vec<f64> = samples.iter().map(|&x| (x - median_ns).abs()).collect();
        abs_devs.sort_by(|a, b| a.total_cmp(b));
        let mad = percentile(&abs_devs, 0.50);
        let mad_pct = if median_ns > 0.0 {
            (mad / median_ns) * 100.0
        } else {
            0.0
        };

        // Isolated allocation counting pass (after timing so atomics never perturb latency)
        let alloc_iters = if est_ns > 2_000_000.0 {
            5
        } else if est_ns > 100_000.0 {
            20
        } else {
            100
        };
        reset_alloc_counters();
        COUNTING_ENABLED.store(true, Ordering::SeqCst);
        for _ in 0..alloc_iters {
            f();
        }
        COUNTING_ENABLED.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst) as f64 / alloc_iters as f64;
        let reallocs = REALLOC_COUNT.load(Ordering::SeqCst) as f64 / alloc_iters as f64;
        let bytes = ALLOC_BYTES.load(Ordering::SeqCst) as f64 / alloc_iters as f64;

        let ns_per_unit = if units_per_iter > 0 {
            Some(median_ns / units_per_iter as f64)
        } else {
            None
        };

        let unit_str = match ns_per_unit {
            Some(u) => format!("{u:6.1} ns/u"),
            None => "          ".to_string(),
        };
        println!(
            "{:<48} {:>10.1} ns  p95={:>10.1}  mad={:>4.1}%  {}  allocs={:>6.1}  bytes={:>8.0}",
            name, median_ns, p95_ns, mad_pct, unit_str, allocs, bytes
        );

        self.records.push(BenchRecord {
            name: name.to_string(),
            category: category.to_string(),
            units_per_iter,
            samples: sample_count,
            batch_iters,
            median_ns: round2(median_ns),
            p95_ns: round2(p95_ns),
            min_ns: round2(min_ns),
            mad_pct: round2(mad_pct),
            ns_per_unit: ns_per_unit.map(round2),
            allocs_per_iter: round2(allocs),
            reallocs_per_iter: round2(reallocs),
            bytes_per_iter: round2(bytes),
        });
    }
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ---------------------------------------------------------------------------
// Deterministic Fixtures
// ---------------------------------------------------------------------------

fn large_rig_zones() -> Vec<ZoneConfig> {
    // 8 zones totaling 512 LEDs:
    // - 3x front intake (3x20 = 60)
    // - 3x top radiator (3x20 = 60)
    // - 3x side intake (3x20 = 60)
    // - 1x rear exhaust (1x24 = 24)
    // - 2x PSU/case strips (60 + 60 = 120)
    // - 1x GPU/motherboard OpenRGB strip (60)
    // - 1x 16x8 keyboard matrix (128)
    // Total = 60+60+60+24+60+60+60+128 = 512 LEDs
    let mut kb_map = Vec::with_capacity(128);
    for i in 0..128i32 {
        kb_map.push(i);
    }
    vec![
        ZoneConfig {
            id: "nzxt-hub/ch1".into(),
            name: "Front intake (3x120)".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 3,
                leds_per_fan: 20,
                x: 1.38,
                y: 0.50,
                angle: 90.0,
                size: 0.21,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "nzxt-hub/ch2".into(),
            name: "Top radiator (3x120)".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 3,
                leds_per_fan: 20,
                x: 0.78,
                y: 0.16,
                angle: 0.0,
                size: 0.21,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "nzxt-hub/ch3".into(),
            name: "Side intake (3x120)".into(),
            enabled: true,
            color_order: ColorOrder::Grb,
            layout: ZoneLayout::Fans {
                fans: 3,
                leds_per_fan: 20,
                x: 1.05,
                y: 0.52,
                angle: 90.0,
                size: 0.20,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "nzxt-hub/ch4".into(),
            name: "Rear exhaust (1x140)".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 1,
                leds_per_fan: 24,
                x: 0.20,
                y: 0.36,
                angle: 0.0,
                size: 0.23,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "asus-aura/argb1".into(),
            name: "PSU shroud strip".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 60,
                x: 0.72,
                y: 0.84,
                angle: 0.0,
                length: 1.05,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "asus-aura/argb2".into(),
            name: "Desk edge strip".into(),
            enabled: true,
            color_order: ColorOrder::Grb,
            layout: ZoneLayout::Strip {
                leds: 60,
                x: 0.80,
                y: 0.94,
                angle: 0.0,
                length: 1.40,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "openrgb:gigabyte-rtx-5080:gpu/z0".into(),
            name: "RTX 5080".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 60,
                x: 0.68,
                y: 0.58,
                angle: 0.0,
                length: 0.56,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "openrgb:keychron-k2-he:usb/z0".into(),
            name: "Keyboard Matrix".into(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Matrix {
                leds: 128,
                rows: 8,
                cols: 16,
                x: 0.80,
                y: 0.72,
                angle: 0.0,
                length: 0.76,
                reverse: false,
                map: kb_map,
            },
        },
    ]
}

fn fixture_sensors() -> SensorSnapshot {
    SensorSnapshot {
        online: true,
        lhm_connected: true,
        cpu_temp: Some(64.5),
        gpu_temp: Some(58.0),
        gpu_hotspot: Some(71.2),
        liquid_temp: Some(34.8),
        ssd_temp: Some(42.0),
        cpu_load: 38.5,
        gpu_load: 62.0,
        ram_load: 44.2,
        ram_used_gb: Some(14.1),
        ram_total_gb: Some(32.0),
        net_down_bps: Some(12.5 * 1024.0 * 1024.0),
        net_up_bps: Some(1.2 * 1024.0 * 1024.0),
        cpu_power_w: Some(78.4),
        gpu_power_w: Some(185.0),
        total_power_w: Some(293.4),
        cpu_name: "AMD Ryzen 7 9800X3D".into(),
        gpu_name: "NVIDIA GeForce RTX 5080".into(),
        ..SensorSnapshot::default()
    }
}

fn fixture_inputs() -> InputContext {
    let mut pixels = Vec::with_capacity(SCREEN_W * SCREEN_H);
    for y in 0..SCREEN_H {
        for x in 0..SCREEN_W {
            let u = x as f32 / (SCREEN_W - 1) as f32;
            let v = y as f32 / (SCREEN_H - 1) as f32;
            pixels.push([
                0.2 + 0.7 * u,
                0.15 + 0.65 * v,
                0.85 - 0.5 * u * v,
            ]);
        }
    }
    let screen = ScreenFrame::from_grid(SCREEN_W, SCREEN_H, pixels);
    let audio = synthetic_test_beat(1.25);
    InputContext::new(Some(screen), Some(audio))
}

fn fixture_studio_stack() -> LayerStack {
    let mut stack = default_studio_effects()[0].stack.clone();
    let mut beat = Layer::preset(stack.next_id, LayerKind::Beat);
    beat.blend = BlendMode::Add;
    beat.opacity = 55;
    beat.react = 65;
    stack.layers.push(beat);
    stack.next_id += 1;
    stack
}

fn fixture_params() -> SceneParams {
    SceneParams {
        color: HARMONIES[0].colors[0],
        secondary: [14, 10, 26],
        colors: HARMONIES[0].colors.to_vec(),
        speed: 55,
        angle: 35,
        size: 52,
        saturation: 95,
        tail: 50,
        reverse: false,
        cool_temp: 40,
        hot_temp: 80,
        mirror: false,
        display: 1,
        sensitivity: 65,
        hue_shift: 18,
        floor: 12,
        temp_source: TempSource::Max,
        hot_color: [255, 52, 24],
    }
}

fn build_lhm_250_sensor_json() -> Vec<u8> {
    // Realistic ~250-sensor LibreHardwareMonitor `/data.json` tree matching a Ryzen + RTX + LPC rig.
    let mut s = String::with_capacity(64 * 1024);
    s.push_str(r#"{"Text":"Computer","Children":["#);

    // 1. CPU: 80 sensors (temps, clocks, loads, powers, voltages)
    s.push_str(r#"{"Text":"AMD Ryzen 7 9800X3D","HardwareId":"/amdcpu/0","ImageURL":"images_icon/cpu.png","Children":["#);
    s.push_str(r#"{"Text":"Temperatures","Children":["#);
    s.push_str(r#"{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"61,4 \u00b0C"},"#);
    s.push_str(r#"{"SensorId":"/amdcpu/0/temperature/3","Text":"CCD1 (Tdie)","Type":"Temperature","Value":"59.8 \u00b0C"}"#);
    for c in 0..16 {
        s.push_str(&format!(
            r#",{{"SensorId":"/amdcpu/0/temperature/{}","Text":"Core #{}","Type":"Temperature","Value":"{:.1} \u00b0C"}}"#,
            10 + c,
            c + 1,
            46.0 + (c as f32) * 0.7
        ));
    }
    s.push_str(r#"]},{"Text":"Load","Children":[{"SensorId":"/amdcpu/0/load/0","Text":"CPU Total","Type":"Load","Value":"34.2 %""#);
    s.push('}');
    for t in 0..16 {
        s.push_str(&format!(
            r#",{{"SensorId":"/amdcpu/0/load/{}","Text":"CPU Core #{}","Type":"Load","Value":"{:.1} %"}}"#,
            t + 1,
            t + 1,
            15.0 + ((t * 7) % 60) as f32
        ));
    }
    s.push_str(r#"]},{"Text":"Clocks","Children":["#);
    for c in 0..16 {
        if c > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/amdcpu/0/clock/{}","Text":"Core #{}","Type":"Clock","Value":"{:.1} MHz"}}"#,
            c + 1,
            c + 1,
            5125.0 + (c as f32) * 5.0
        ));
    }
    s.push_str(r#"]},{"Text":"Powers","Children":[{"SensorId":"/amdcpu/0/power/0","Text":"Package","Type":"Power","Value":"72.6 W"}"#);
    for c in 0..16 {
        s.push_str(&format!(
            r#",{{"SensorId":"/amdcpu/0/power/{}","Text":"Core #{}","Type":"Power","Value":"{:.2} W"}}"#,
            c + 1,
            c + 1,
            3.2 + (c as f32) * 0.15
        ));
    }
    s.push_str(r#"]},{"Text":"Voltages","Children":["#);
    for c in 0..12 {
        if c > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/amdcpu/0/voltage/{}","Text":"Core #{} VID","Type":"Voltage","Value":"1.{:03} V"}}"#,
            c,
            c + 1,
            180 + c * 4
        ));
    }
    s.push_str(r#"]}]}, "#);

    // 2. Discrete GPU: 45 sensors
    s.push_str(r#"{"Text":"NVIDIA GeForce RTX 5080","HardwareId":"/gpu-nvidia/0","ImageURL":"images_icon/nvidia.png","Children":["#);
    s.push_str(r#"{"Text":"Temperatures","Children":[{"SensorId":"/gpu-nvidia/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"52.0 \u00b0C"},{"SensorId":"/gpu-nvidia/0/temperature/2","Text":"GPU Hot Spot","Type":"Temperature","Value":"63.5 \u00b0C"},{"SensorId":"/gpu-nvidia/0/temperature/3","Text":"GPU Memory Junction","Type":"Temperature","Value":"58.0 \u00b0C"}]},"#);
    s.push_str(r#"{"Text":"Load","Children":[{"SensorId":"/gpu-nvidia/0/load/0","Text":"GPU Core","Type":"Load","Value":"48.0 %"},{"SensorId":"/gpu-nvidia/0/load/1","Text":"GPU Frame Buffer","Type":"Load","Value":"22.0 %"},{"SensorId":"/gpu-nvidia/0/load/2","Text":"GPU Video Engine","Type":"Load","Value":"4.0 %"},{"SensorId":"/gpu-nvidia/0/load/3","Text":"GPU Memory","Type":"Load","Value":"31.0 %"}]},"#);
    s.push_str(r#"{"Text":"Powers","Children":[{"SensorId":"/gpu-nvidia/0/power/0","Text":"GPU Package","Type":"Power","Value":"162.4 W"}]},"#);
    s.push_str(r#"{"Text":"Fans","Children":[{"SensorId":"/gpu-nvidia/0/fan/0","Text":"GPU Fan 1","Type":"Fan","Value":"1320 RPM"},{"SensorId":"/gpu-nvidia/0/fan/1","Text":"GPU Fan 2","Type":"Fan","Value":"1340 RPM"}]},"#);
    s.push_str(r#"{"Text":"Controls","Children":[{"SensorId":"/gpu-nvidia/0/control/0","Text":"GPU Fan 1","Type":"Control","Value":"42.0 %"},{"SensorId":"/gpu-nvidia/0/control/1","Text":"GPU Fan 2","Type":"Control","Value":"42.0 %"}]},"#);
    s.push_str(r#"{"Text":"Clocks","Children":["#);
    for i in 0..33 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/gpu-nvidia/0/data/{}","Text":"D3D Metric {}","Type":"SmallData","Value":"{:.1} MB"}}"#,
            i,
            i,
            128.0 + (i as f32) * 14.5
        ));
    }
    s.push_str(r#"]}]}, "#);

    // 3. Integrated GPU: 6 sensors
    s.push_str(r#"{"Text":"AMD Radeon(TM) Graphics","HardwareId":"/gpu-amd/0","ImageURL":"images_icon/amd.png","Children":[{"SensorId":"/gpu-amd/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"41.0 \u00b0C"},{"SensorId":"/gpu-amd/0/load/0","Text":"GPU Core","Type":"Load","Value":"2.0 %"},{"SensorId":"/gpu-amd/0/power/0","Text":"GPU Core","Type":"Power","Value":"5.1 W"}]}, "#);

    // 4. Motherboard + Nuvoton LPC with 6 fan + 6 control + 24 voltage + 16 temp sensors
    s.push_str(r#"{"Text":"ASUS ROG STRIX X870E","HardwareId":"/motherboard","ImageURL":"images_icon/mainboard.png","Children":[{"Text":"Nuvoton NCT6798D","HardwareId":"/lpc/nct6798d/0","ImageURL":"images_icon/chip.png","Children":["#);
    s.push_str(r#"{"Text":"Fans","Children":["#);
    let fan_names = [
        "CPU Fan",
        "AIO Pump",
        "Chassis Fan #1",
        "Chassis Fan #2",
        "Chassis Fan #3",
        "Chassis Fan #4",
    ];
    for (i, fname) in fan_names.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/lpc/nct6798d/0/fan/{}","Text":"{}","Type":"Fan","Value":"{} RPM"}}"#,
            i,
            fname,
            950 + i * 260
        ));
    }
    s.push_str(r#"]},{"Text":"Controls","Children":["#);
    for (i, fname) in fan_names.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/lpc/nct6798d/0/control/{}","Text":"{}","Type":"Control","Value":"{:.1} %"}}"#,
            i,
            fname,
            35.0 + (i as f32) * 8.0
        ));
    }
    s.push_str(r#"]},{"Text":"Voltages","Children":["#);
    for i in 0..24 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/lpc/nct6798d/0/voltage/{}","Text":"Voltage #{}","Type":"Voltage","Value":"{:.3} V"}}"#,
            i,
            i + 1,
            0.85 + (i as f32) * 0.05
        ));
    }
    s.push_str(r#"]},{"Text":"Temperatures","Children":["#);
    for i in 0..16 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"SensorId":"/lpc/nct6798d/0/temperature/{}","Text":"Temperature #{}","Type":"Temperature","Value":"{:.1} \u00b0C"}}"#,
            i,
            i + 1,
            31.0 + (i as f32) * 0.9
        ));
    }
    s.push_str(r#"]}]}]}, "#);

    // 5. AIO Cooler (liquid temp)
    s.push_str(r#"{"Text":"NZXT Kraken Elite","HardwareId":"/nzxt/kraken/0","Children":[{"SensorId":"/nzxt/kraken/0/temperature/0","Text":"Liquid Temperature","Type":"Temperature","Value":"33.6 \u00b0C"},{"SensorId":"/nzxt/kraken/0/fan/0","Text":"Pump","Type":"Fan","Value":"2550 RPM"},{"SensorId":"/nzxt/kraken/0/control/0","Text":"Pump","Type":"Control","Value":"80.0 %"}]}, "#);

    // 6. Memory (6 sensors)
    s.push_str(r#"{"Text":"Generic Memory","HardwareId":"/ram","ImageURL":"images_icon/ram.png","Children":[{"SensorId":"/ram/load/0","Text":"Memory","Type":"Load","Value":"42.5 %"},{"SensorId":"/ram/data/0","Text":"Memory Used","Type":"Data","Value":"13.6 GB"},{"SensorId":"/ram/data/1","Text":"Memory Available","Type":"Data","Value":"18.4 GB"}]}, "#);

    // 7. 2x NVMe SSDs (30 sensors)
    for d in 0..2 {
        s.push_str(&format!(
            r#"{{"Text":"Samsung 990 PRO #{}","HardwareId":"/nvme/{}","ImageURL":"images_icon/hdd.png","Children":[{{"SensorId":"/nvme/{}/temperature/0","Text":"Composite Temperature","Type":"Temperature","Value":"{:.1} \u00b0C"}}"#,
            d + 1,
            d,
            d,
            40.0 + (d as f32) * 3.0
        ));
        for m in 1..15 {
            s.push_str(&format!(
                r#",{{"SensorId":"/nvme/{}/data/{}","Text":"SMART Metric {}","Type":"Data","Value":"{:.1} GB"}}"#,
                d,
                m,
                m,
                100.0 + (m as f32) * 25.0
            ));
        }
        s.push_str(r#"]}, "#);
    }

    // 8. 2x NICs (30 sensors)
    for n in 0..2 {
        if n > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#"{{"Text":"Ethernet #{}","HardwareId":"/nic/{}","ImageURL":"images_icon/nic.png","Children":[{{"SensorId":"/nic/{}/throughput/7","Text":"Download Speed","Type":"Throughput","Value":"{:.2} MB/s"}},{{"SensorId":"/nic/{}/throughput/8","Text":"Upload Speed","Type":"Throughput","Value":"{:.2} KB/s"}}"#,
            n + 1,
            n,
            n,
            4.25 + n as f32,
            n,
            640.0 + (n as f32) * 120.0
        ));
        for k in 0..13 {
            s.push_str(&format!(
                r#",{{"SensorId":"/nic/{}/data/{}","Text":"NIC Counter {}","Type":"Data","Value":"{:.2} GB"}}"#,
                n,
                k,
                k,
                12.5 + k as f32
            ));
        }
        s.push_str(r#"]}"#);
    }

    s.push_str("]}");
    s.into_bytes()
}

fn make_zone_frames(zones: &[ZoneConfig], geoms: &[ZoneGeometry]) -> Vec<ZoneFrame> {
    zones
        .iter()
        .zip(geoms.iter())
        .map(|(z, g)| ZoneFrame {
            zone_id: g.zone_id.clone(),
            zone_name: g.zone_name.clone(),
            enabled: z.enabled,
            layout: z.layout.clone(),
            canvas_pos: Arc::clone(&g.canvas_pos),
            fan_rings: Arc::clone(&g.fan_rings),
            colors: vec![[32, 96, 180]; g.len()],
        })
        .collect()
}

fn avg_rgb(frames: &[ZoneFrame]) -> [u8; 3] {
    let (mut r, mut g, mut b, mut count) = (0u64, 0u64, 0u64, 0u64);
    for frame in frames {
        for &c in &frame.colors {
            r += c[0] as u64;
            g += c[1] as u64;
            b += c[2] as u64;
            count += 1;
        }
    }
    if count == 0 {
        return [0, 0, 0];
    }
    [(r / count) as u8, (g / count) as u8, (b / count) as u8]
}

// ---------------------------------------------------------------------------
// Main Entry
// ---------------------------------------------------------------------------

fn main() {
    let mut json_path = std::env::var("AIRGLOW_BENCH_JSON").ok();
    let mut label = std::env::var("AIRGLOW_BENCH_LABEL").unwrap_or_else(|_| "baseline".to_string());
    let mut filter = std::env::var("AIRGLOW_BENCH_FILTER").ok();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--json" {
            json_path = args.next();
        } else if let Some(v) = arg.strip_prefix("--json=") {
            json_path = Some(v.to_string());
        } else if arg == "--label" {
            if let Some(v) = args.next() {
                label = v;
            }
        } else if let Some(v) = arg.strip_prefix("--label=") {
            label = v.to_string();
        } else if arg == "--filter" {
            filter = args.next();
        } else if let Some(v) = arg.strip_prefix("--filter=") {
            filter = Some(v.to_string());
        }
    }

    println!("=== airglow-core benchmark suite (label={label}) ===");
    let mut runner = Runner::new(filter);

    let default_zones = sample_case_zones();
    let default_geoms: Vec<ZoneGeometry> = default_zones
        .iter()
        .map(ZoneGeometry::from_layout)
        .collect();
    let default_leds: usize = default_geoms.iter().map(ZoneGeometry::len).sum();
    assert_eq!(default_leds, 108);

    let large_zones = large_rig_zones();
    let large_geoms: Vec<ZoneGeometry> = large_zones
        .iter()
        .map(ZoneGeometry::from_layout)
        .collect();
    let large_leds: usize = large_geoms.iter().map(ZoneGeometry::len).sum();
    assert_eq!(large_leds, 512);

    let params = fixture_params();
    let studio = fixture_studio_stack();
    let sensors = fixture_sensors();
    let inputs = fixture_inputs();

    // -----------------------------------------------------------------------
    // 1. All 20 Effects on 120 LEDs (default_case, 4 zones)
    // -----------------------------------------------------------------------
    let mut scratch = EffectScratch::new();
    let mut out_120: Vec<Vec<[u8; 3]>> = default_geoms
        .iter()
        .map(|g| Vec::with_capacity(g.len()))
        .collect();
    for eff in EffectId::ALL {
        let bname = format!("effect_120/{:?}", eff);
        let mut t = 12.5_f64;
        let step_dt = if eff.is_journey() { 37.0 } else { 0.033 };
        // Warm scratch capacity once before benchmarking
        for (g, buf) in default_geoms.iter().zip(out_120.iter_mut()) {
            render_effect_into(
                eff,
                &params,
                &studio,
                g,
                t,
                100,
                true,
                &sensors,
                &inputs,
                &mut scratch,
                buf,
            );
        }
        runner.bench(&bname, "effects_120", default_leds, || {
            t += step_dt;
            for (g, buf) in default_geoms.iter().zip(out_120.iter_mut()) {
                render_effect_into(
                    eff,
                    black_box(&params),
                    black_box(&studio),
                    black_box(g),
                    black_box(t),
                    100,
                    true,
                    black_box(&sensors),
                    black_box(&inputs),
                    &mut scratch,
                    buf,
                );
            }
            black_box(&out_120);
        });
    }

    // -----------------------------------------------------------------------
    // 2. Heavy Effects on 512 LEDs (large_rig, 8 zones)
    // -----------------------------------------------------------------------
    let mut out_512: Vec<Vec<[u8; 3]>> = large_geoms
        .iter()
        .map(|g| Vec::with_capacity(g.len()))
        .collect();
    let heavy_effects = [
        EffectId::Rainbow,
        EffectId::Gradient,
        EffectId::Comet,
        EffectId::Aurora,
        EffectId::FireflySwarm,
        EffectId::MeteorShower,
        EffectId::Heatmap,
        EffectId::Screen,
        EffectId::Spectrum,
        EffectId::Studio,
        EffectId::CelestialOdyssey,
        EffectId::AbyssalReef,
        EffectId::TempestNocturne,
        EffectId::SolarGenesis,
    ];
    for eff in heavy_effects {
        let bname = format!("effect_512/{:?}", eff);
        let mut t = 18.0_f64;
        let step_dt = if eff.is_journey() { 37.0 } else { 0.033 };
        for (g, buf) in large_geoms.iter().zip(out_512.iter_mut()) {
            render_effect_into(
                eff,
                &params,
                &studio,
                g,
                t,
                100,
                true,
                &sensors,
                &inputs,
                &mut scratch,
                buf,
            );
        }
        runner.bench(&bname, "effects_512", large_leds, || {
            t += step_dt;
            for (g, buf) in large_geoms.iter().zip(out_512.iter_mut()) {
                render_effect_into(
                    eff,
                    black_box(&params),
                    black_box(&studio),
                    black_box(g),
                    black_box(t),
                    100,
                    true,
                    black_box(&sensors),
                    black_box(&inputs),
                    &mut scratch,
                    buf,
                );
            }
            black_box(&out_512);
        });
    }

    // -----------------------------------------------------------------------
    // 3. Geometry, Crossfader, Inputs (FFT & Screen)
    // -----------------------------------------------------------------------
    runner.bench("geometry/from_layout_default_4zones", "geometry", default_leds, || {
        let geoms: Vec<ZoneGeometry> = default_zones
            .iter()
            .map(|z| ZoneGeometry::from_layout(black_box(z)))
            .collect();
        black_box(geoms);
    });

    let kb_zone = &large_zones[7];
    runner.bench("geometry/from_layout_matrix_16x8_mapped", "geometry", 128, || {
        black_box(ZoneGeometry::from_layout(black_box(kb_zone)));
    });

    let matrix_unmapped = ZoneConfig {
        id: "matrix-256".into(),
        name: "Matrix 16x16".into(),
        enabled: true,
        color_order: ColorOrder::Rgb,
        layout: ZoneLayout::Matrix {
            leds: 256,
            rows: 16,
            cols: 16,
            x: 0.8,
            y: 0.5,
            angle: 15.0,
            length: 0.8,
            reverse: false,
            map: Vec::new(),
        },
    };
    runner.bench("geometry/from_layout_matrix_16x16_unmapped", "geometry", 256, || {
        black_box(ZoneGeometry::from_layout(black_box(&matrix_unmapped)));
    });

    {
        let mut frames = make_zone_frames(&default_zones, &default_geoms);
        let mut xfade = RgbCrossfader::new(Duration::from_millis(350));
        let t0 = Instant::now();
        xfade.apply(&mut frames, t0);
        let t_mid = t0 + Duration::from_millis(120);
        runner.bench("crossfader/apply_active_120", "engine", default_leds, || {
            xfade.trigger(t0);
            black_box(xfade.apply(&mut frames, black_box(t_mid)));
        });
        // Settle crossfader and measure steady-state overhead when inactive
        xfade.apply(&mut frames, t0 + Duration::from_secs(2));
        let t_idle = t0 + Duration::from_secs(3);
        runner.bench("crossfader/apply_idle_120", "engine", default_leds, || {
            black_box(xfade.apply(&mut frames, black_box(t_idle)));
        });
    }

    {
        let mut frames = make_zone_frames(&large_zones, &large_geoms);
        let mut xfade = RgbCrossfader::new(Duration::from_millis(350));
        let t0 = Instant::now();
        xfade.apply(&mut frames, t0);
        let t_mid = t0 + Duration::from_millis(120);
        runner.bench("crossfader/apply_active_512", "engine", large_leds, || {
            xfade.trigger(t0);
            black_box(xfade.apply(&mut frames, black_box(t_mid)));
        });
    }

    {
        let mut proc = SpectrumProcessor::new(48_000);
        let pcm: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let x = i as f32 / 48_000.0;
                0.5 * (2.0 * std::f32::consts::PI * 110.0 * x).sin()
                    + 0.3 * (2.0 * std::f32::consts::PI * 880.0 * x).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * 4400.0 * x).sin()
            })
            .collect();
        let mut now_s = 0.0f32;
        runner.bench("inputs/spectrum_fft_1024", "inputs", FFT_SIZE, || {
            now_s += 0.021;
            black_box(proc.process_mono(black_box(&pcm), now_s));
        });
    }

    {
        let mut pixels = Vec::with_capacity(SCREEN_W * SCREEN_H);
        for i in 0..(SCREEN_W * SCREEN_H) {
            pixels.push([(i % 48) as f32 / 47.0, (i / 48) as f32 / 26.0, 0.5]);
        }
        let sf = ScreenFrame::from_grid(SCREEN_W, SCREEN_H, pixels);
        runner.bench("inputs/screen_sample_boosted_120", "inputs", default_leds, || {
            let mut acc = [0.0f32; 3];
            for g in &default_geoms {
                for &pos in &g.norm_pos {
                    let c = sf.sample_boosted(black_box(pos), false, 80);
                    acc[0] += c[0];
                    acc[1] += c[1];
                    acc[2] += c[2];
                }
            }
            black_box(acc);
        });
    }

    // -----------------------------------------------------------------------
    // 4. Synthetic 30 Hz Engine Tick
    // -----------------------------------------------------------------------
    {
        let mut frames = make_zone_frames(&default_zones, &default_geoms);
        let mut prev_colors: Vec<Vec<[u8; 3]>> = frames.iter().map(|f| f.colors.clone()).collect();
        let mut xfade = RgbCrossfader::new(Duration::from_millis(350));
        let t0 = Instant::now();
        xfade.apply(&mut frames, t0);
        let t_idle = t0 + Duration::from_secs(2);
        let mut sim_t = 10.0_f64;

        runner.bench("engine/synthetic_tick_aurora_120", "engine", default_leds, || {
            sim_t += 0.033;
            for (g, frame) in default_geoms.iter().zip(frames.iter_mut()) {
                render_effect_into(
                    EffectId::Aurora,
                    &params,
                    &studio,
                    g,
                    sim_t,
                    100,
                    true,
                    &sensors,
                    &inputs,
                    &mut scratch,
                    &mut frame.colors,
                );
            }
            let _ = xfade.apply(&mut frames, t_idle);
            let changed = prev_colors
                .iter()
                .zip(frames.iter())
                .any(|(p, f)| p.as_slice() != f.colors.as_slice());
            if changed {
                for (slot, frame) in prev_colors.iter_mut().zip(frames.iter()) {
                    slot.clear();
                    slot.extend_from_slice(&frame.colors);
                }
            }
            black_box((changed, avg_rgb(&frames)));
        });
    }

    {
        let mut frames = make_zone_frames(&large_zones, &large_geoms);
        let mut prev_colors: Vec<Vec<[u8; 3]>> = frames.iter().map(|f| f.colors.clone()).collect();
        let mut xfade = RgbCrossfader::new(Duration::from_millis(350));
        let t0 = Instant::now();
        xfade.apply(&mut frames, t0);
        let t_idle = t0 + Duration::from_secs(2);
        let mut sim_t = 10.0_f64;

        runner.bench("engine/synthetic_tick_studio_512", "engine", large_leds, || {
            sim_t += 0.033;
            for (g, frame) in large_geoms.iter().zip(frames.iter_mut()) {
                render_effect_into(
                    EffectId::Studio,
                    &params,
                    &studio,
                    g,
                    sim_t,
                    100,
                    true,
                    &sensors,
                    &inputs,
                    &mut scratch,
                    &mut frame.colors,
                );
            }
            let _ = xfade.apply(&mut frames, t_idle);
            let changed = prev_colors
                .iter()
                .zip(frames.iter())
                .any(|(p, f)| p.as_slice() != f.colors.as_slice());
            if changed {
                for (slot, frame) in prev_colors.iter_mut().zip(frames.iter()) {
                    slot.clear();
                    slot.extend_from_slice(&frame.colors);
                }
            }
            black_box((changed, avg_rgb(&frames)));
        });
    }

    // -----------------------------------------------------------------------
    // 5. OpenRGB & HID Serialization
    // -----------------------------------------------------------------------
    {
        let colors_120: Vec<[u8; 3]> = (0..120)
            .map(|i| [(i * 7) as u8, (i * 13) as u8, (i * 29) as u8])
            .collect();
        let colors_512: Vec<[u8; 3]> = (0..512)
            .map(|i| [(i * 5) as u8, (i * 11) as u8, (i * 17) as u8])
            .collect();
        let mut payload = Vec::with_capacity(4096);
        let mut pkt = Vec::with_capacity(4096);
        encode_update_leds_into(&colors_512, ColorOrder::Grb, &mut payload);
        encode_packet_into(0, 1050, &payload, &mut pkt);

        runner.bench("openrgb/encode_update_leds_into_120_rgb", "openrgb", 120, || {
            encode_update_leds_into(black_box(&colors_120), ColorOrder::Rgb, &mut payload);
            black_box(&payload);
        });
        runner.bench("openrgb/encode_update_leds_into_512_grb", "openrgb", 512, || {
            encode_update_leds_into(black_box(&colors_512), ColorOrder::Grb, &mut payload);
            black_box(&payload);
        });
        runner.bench("openrgb/encode_packet_into_512", "openrgb", 512, || {
            encode_packet_into(0, 1050, black_box(&payload), &mut pkt);
            black_box(&pkt);
        });
        runner.bench("openrgb/slugify_controller_name", "openrgb", 0, || {
            black_box(slugify(black_box("Gigabyte GeForce RTX 5080 Gaming OC")));
        });

        // Loopback OpenRGB push benchmark (2 mock controllers)
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock OpenRGB");
        let addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_bg = Arc::clone(&stop_srv);
        let server = thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                let mut hdr = [0u8; 16];
                // Handshake: protocol version
                if s.read_exact(&mut hdr).is_ok() {
                    let len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
                    let mut body = vec![0u8; len];
                    let _ = s.read_exact(&mut body);
                    let mut resp = Vec::new();
                    encode_packet_into(0, 40, &3u32.to_le_bytes(), &mut resp);
                    let _ = s.write_all(&resp);
                }
                // Client name
                if s.read_exact(&mut hdr).is_ok() {
                    let len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
                    let mut body = vec![0u8; len];
                    let _ = s.read_exact(&mut body);
                }
                // Controller count -> reply 2
                if s.read_exact(&mut hdr).is_ok() {
                    let mut resp = Vec::new();
                    encode_packet_into(0, 0, &2u32.to_le_bytes(), &mut resp);
                    let _ = s.write_all(&resp);
                }
                // Enumerate both complete protocol-3 controllers before activation.
                for name in [b"Gigabyte RTX 5080\0".as_slice(), b"Keychron K2 HE\0".as_slice()] {
                    if s.read_exact(&mut hdr).is_ok() {
                        let dev = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                        let len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
                        let mut body = vec![0u8; len];
                        let _ = s.read_exact(&mut body);
                        let mut data = Vec::with_capacity(10 + name.len());
                        data.extend_from_slice(&0u32.to_le_bytes());
                        data.extend_from_slice(&0i32.to_le_bytes());
                        data.extend_from_slice(&(name.len() as u16).to_le_bytes());
                        data.extend_from_slice(name);
                        // Empty vendor, description, version, serial and location.
                        for _ in 0..5 {
                            data.extend_from_slice(&[1, 0, 0]);
                        }
                        data.extend_from_slice(&0u16.to_le_bytes()); // modes
                        data.extend_from_slice(&0i32.to_le_bytes()); // active mode
                        data.extend_from_slice(&0u16.to_le_bytes()); // no named zones
                        data.extend_from_slice(&120u16.to_le_bytes());
                        for led in 0..120u32 {
                            data.extend_from_slice(&[1, 0, 0]);
                            data.extend_from_slice(&led.to_le_bytes());
                        }
                        data.extend_from_slice(&120u16.to_le_bytes());
                        data.resize(data.len() + 120 * 4, 0);
                        let size = data.len() as u32;
                        data[..4].copy_from_slice(&size.to_le_bytes());
                        let mut resp = Vec::new();
                        encode_packet_into(dev, 1, &data, &mut resp);
                        let _ = s.write_all(&resp);
                    }
                }
                // Drain mode switches and incoming UpdateLEDs frames continuously.
                let mut drain = [0u8; 8192];
                while !stop_srv_bg.load(Ordering::Relaxed) {
                    match s.read(&mut drain) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(_) => {}
                    }
                }
            }
        });

        let mut client = OpenRgbClient::new();
        let st = client.ensure_connected("127.0.0.1", addr.port());
        assert!(st.connected && st.controller_count == 2);

        let mut frame_flip = colors_120.clone();
        let mut tick_byte = 0u8;
        runner.bench("openrgb/push_colors_loopback_changed_2ctrl", "openrgb", 120, || {
            // Step by more than the creep threshold so every iteration is a real send.
            tick_byte = tick_byte.wrapping_add(37);
            frame_flip[0][0] = tick_byte;
            client.push_colors(black_box(&frame_flip), ColorOrder::Rgb);
        });
        runner.bench("openrgb/push_colors_loopback_unchanged_2ctrl", "openrgb", 120, || {
            client.push_colors(black_box(&frame_flip), ColorOrder::Rgb);
        });
        stop_srv.store(true, Ordering::SeqCst);
        client.disconnect();
        let _ = server.join();
    }

    {
        let ch_colors = vec![[120u8, 64, 240]; 40];
        let aura_colors = vec![[120u8, 64, 240]; 60];
        let fan_duties = [(0u8, 45u8), (1, 50), (2, 55), (3, 60), (4, 65)];
        let mut rpm_report = [0u8; 64];
        rpm_report[0] = 0x67;
        rpm_report[1] = 0x02;
        for i in 0..5 {
            let rpm: u16 = 1100 + (i as u16) * 120;
            rpm_report[24 + i * 2] = (rpm & 0xff) as u8;
            rpm_report[25 + i * 2] = (rpm >> 8) as u8;
            rpm_report[40 + i] = 45 + (i as u8) * 5;
        }
        runner.bench("hid/nzxt_stream_packets_5ch_40led", "hid", 200, || {
            let mut total = 0usize;
            for ch in 0..5u8 {
                total += nzxt_stream_packets(black_box(&ch_colors), ch, ColorOrder::Rgb).len();
            }
            black_box(total);
        });
        runner.bench("hid/aura_direct_packets_3ch_60led", "hid", 180, || {
            let mut total = 0usize;
            for ch in 0..3u8 {
                total += aura_direct_packets(ch, black_box(&aura_colors), ColorOrder::Grb).len();
            }
            black_box(total);
        });
        runner.bench("hid/nzxt_fan_packet_5port", "hid", 5, || {
            black_box(nzxt_fan_packet(black_box(&fan_duties), 5));
        });
        runner.bench("hid/nzxt_parse_fans_5port", "hid", 5, || {
            black_box(nzxt_parse_fans(black_box(&rpm_report), 5));
        });
    }

    // -----------------------------------------------------------------------
    // 6. Sensors (LHM JSON parse, keep-alive poll, sysinfo process scan)
    // -----------------------------------------------------------------------
    let lhm_bytes = build_lhm_250_sensor_json();
    let parsed_check = parse_lhm_bytes(&lhm_bytes).expect("parse 250-sensor fixture");
    let sensor_count = parsed_check.readings.len();
    assert!(sensor_count >= 200, "expected >=200 sensors, got {sensor_count}");

    runner.bench("sensors/parse_lhm_bytes_250", "sensors", sensor_count, || {
        black_box(parse_lhm_bytes(black_box(&lhm_bytes)));
    });

    {
        // Loopback keep-alive LHM HTTP server to benchmark SensorPoller::poll_arc end-to-end
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM");
        let addr = listener.local_addr().unwrap();
        let stop_lhm = Arc::new(AtomicBool::new(false));
        let stop_lhm_bg = Arc::clone(&stop_lhm);
        let body = Arc::new(lhm_bytes.clone());
        let body_bg = Arc::clone(&body);
        let srv = thread::spawn(move || {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                body_bg.len()
            );
            let _ = listener.set_nonblocking(true);
            while !stop_lhm_bg.load(Ordering::Relaxed) {
                if let Ok((mut s, _)) = listener.accept() {
                    let _ = s.set_nodelay(true);
                    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut req = [0u8; 1024];
                    while !stop_lhm_bg.load(Ordering::Relaxed) {
                        match s.read(&mut req) {
                            Ok(0) => break,
                            Ok(_) => {
                                if s.write_all(header.as_bytes()).is_err()
                                    || s.write_all(&body_bg).is_err()
                                {
                                    break;
                                }
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) => {}
                            Err(_) => break,
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let url = format!("http://{addr}");
        let mut poller = SensorPoller::new();
        let check = poller.poll_arc(&url, None, false, 1.0);
        assert!(check.lhm_connected);

        let mut elapsed = 2.0f32;
        runner.bench_slow("sensors/poller_poll_arc_lhm_keepalive", "sensors", 1, || {
            elapsed += 2.0;
            black_box(poller.poll_arc(&url, None, false, elapsed));
        });

        runner.bench_slow("sensors/poller_poll_processes_both", "sensors", 1, || {
            black_box(poller.poll_processes(true, true));
        });

        stop_lhm.store(true, Ordering::SeqCst);
        let _ = srv.join();
    }

    // -----------------------------------------------------------------------
    // 7. Fans & Automations
    // -----------------------------------------------------------------------
    {
        let curves = default_curves();
        let balanced = &curves["balanced"];
        let mut hyst = FanHysteresis::new();
        let mut temp = 58.0f32;
        let mut cur_duty = Some(48u8);

        runner.bench("fans/curve_duty", "fans", 1, || {
            temp = if temp > 75.0 { 42.0 } else { temp + 0.3 };
            black_box(curve_duty(black_box(balanced), black_box(temp)));
        });
        runner.bench("fans/eval_full_tick", "fans", 1, || {
            let t = source_temp(black_box(&sensors), TempSource::Max);
            let eff = hyst.update(t, 2.0);
            let tgt = target_duty(black_box(balanced), eff, 30);
            let next = step_toward(cur_duty, tgt, 5);
            cur_duty = Some(next);
            black_box(next);
        });
    }

    {
        let cfg = AppConfig::default();
        let mut running_exes: HashSet<String> = HashSet::with_capacity(220);
        for i in 0..200 {
            running_exes.insert(format!("svchost_worker_{i:03}.exe"));
        }
        running_exes.insert("cyberpunk2077.exe".into());

        let rules = vec![
            AutomationRule {
                id: "night-dim".into(),
                enabled: true,
                trigger: Trigger::TimeWindow {
                    start_hour: 23,
                    start_min: 0,
                    end_hour: 7,
                    end_min: 0,
                    days_mask: ALL_DAYS_MASK,
                },
                action: Action::Dim { brightness: 25 },
            },
            AutomationRule {
                id: "work-hours".into(),
                enabled: true,
                trigger: Trigger::TimeWindow {
                    start_hour: 9,
                    start_min: 0,
                    end_hour: 17,
                    end_min: 30,
                    days_mask: 0b001_1111,
                },
                action: Action::FanCurve {
                    curve: "silent".into(),
                },
            },
            AutomationRule {
                id: "game-1".into(),
                enabled: true,
                trigger: Trigger::AppRunning {
                    exe: "Valorant.exe".into(),
                },
                action: Action::ApplyPreset {
                    preset: "gaming".into(),
                },
            },
            AutomationRule {
                id: "game-2".into(),
                enabled: true,
                trigger: Trigger::AppRunning {
                    exe: "eldenring.exe".into(),
                },
                action: Action::ApplyPreset {
                    preset: "gaming".into(),
                },
            },
            AutomationRule {
                id: "game-3".into(),
                enabled: true,
                trigger: Trigger::AppRunning {
                    exe: "Cyberpunk2077.exe".into(),
                },
                action: Action::ApplyPreset {
                    preset: "gaming".into(),
                },
            },
            AutomationRule {
                id: "idle-quiet".into(),
                enabled: true,
                trigger: Trigger::Idle { minutes: 10 },
                action: Action::FanCurve {
                    curve: "silent".into(),
                },
            },
            AutomationRule {
                id: "lock-dark".into(),
                enabled: true,
                trigger: Trigger::Locked,
                action: Action::LightsOff,
            },
            AutomationRule {
                id: "temp-cpu".into(),
                enabled: true,
                trigger: Trigger::TempAbove {
                    source: TempSource::Cpu,
                    temp_c: 82,
                },
                action: Action::FanCurve {
                    curve: "performance".into(),
                },
            },
            AutomationRule {
                id: "temp-gpu".into(),
                enabled: true,
                trigger: Trigger::TempAbove {
                    source: TempSource::Gpu,
                    temp_c: 78,
                },
                action: Action::FanCurve {
                    curve: "performance".into(),
                },
            },
            AutomationRule {
                id: "temp-max".into(),
                enabled: true,
                trigger: Trigger::TempAbove {
                    source: TempSource::Max,
                    temp_c: 85,
                },
                action: Action::FanCurve {
                    curve: "performance".into(),
                },
            },
        ];
        let mut prev_active = HashSet::new();
        prev_active.insert("game-3".to_string());
        let ctx = AutomationContext {
            running_exes: &running_exes,
            local_hm: (21, 15),
            weekday_mon0: 2,
            idle_secs: 45,
            locked: false,
            sensors: &sensors,
        };
        runner.bench("automations/evaluate_10_rules_200_exes", "automations", rules.len(), || {
            black_box(evaluate_rules(
                black_box(&rules),
                false,
                black_box(&ctx),
                black_box(&prev_active),
                black_box(&cfg.presets),
            ));
        });
    }

    // -----------------------------------------------------------------------
    // 8. Config Serde & Normalize + Cooling CSV Export
    // -----------------------------------------------------------------------
    {
        let cfg = AppConfig::default();
        let cfg_json = serde_json::to_string_pretty(&cfg).expect("serialize default AppConfig");

        runner.bench("config/serialize_pretty_default", "config", cfg_json.len(), || {
            black_box(serde_json::to_string_pretty(black_box(&cfg)).unwrap());
        });
        runner.bench("config/deserialize_default", "config", cfg_json.len(), || {
            black_box(serde_json::from_str::<AppConfig>(black_box(&cfg_json)).unwrap());
        });
        runner.bench("config/normalize_default", "config", 1, || {
            let mut c = cfg.clone();
            c.normalize();
            black_box(c);
        });
    }

    {
        let tmp_dir = std::env::temp_dir().join(format!(
            "airglow-bench-cooling-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&tmp_dir);
        let mut rec = CoolingRecorder::new(&tmp_dir);
        let session_id = rec.start("bench-load").expect("start cooling session");
        let curve_meta = CoolingCurveMeta {
            name: "balanced".into(),
            source: "max".into(),
            failsafe: 30,
            points: vec![[40, 30], [60, 50], [80, 90]],
        };
        let chs = vec![
            CoolingChannelSample {
                id: "/lpc/nct6798d/0/control/0".into(),
                name: "CPU Fan".into(),
                mode: Some("curve".into()),
                rpm: Some(1250.0),
                target: Some(48.0),
                duty: Some(47.5),
            },
            CoolingChannelSample {
                id: "/lpc/nct6798d/0/control/1".into(),
                name: "AIO Pump".into(),
                mode: Some("steady".into()),
                rpm: Some(2550.0),
                target: Some(80.0),
                duty: Some(80.0),
            },
            CoolingChannelSample {
                id: "/lpc/nct6798d/0/control/2".into(),
                name: "Chassis Fan #1".into(),
                mode: Some("curve".into()),
                rpm: Some(1050.0),
                target: Some(48.0),
                duty: Some(48.0),
            },
            CoolingChannelSample {
                id: "/lpc/nct6798d/0/control/3".into(),
                name: "Chassis Fan #2".into(),
                mode: Some("curve".into()),
                rpm: Some(1040.0),
                target: Some(48.0),
                duty: Some(48.0),
            },
        ];
        for i in 0..600 {
            let elapsed = (i * 2) as f64;
            rec.record_sample_at(
                CoolingSampleInput {
                    cpu: Some(55.0 + (i % 20) as f32 * 0.5),
                    gpu: Some(50.0 + (i % 15) as f32 * 0.6),
                    liquid: Some(33.5),
                    temp: Some(60.0),
                    duty: Some(48.0),
                    rpm: Some(1200.0),
                    curve: Some(curve_meta.clone()),
                    channels: chs.clone(),
                },
                elapsed,
                1_700_000_000.0 + elapsed,
            );
        }
        assert_eq!(rec.active_sample_count(), 600);
        let rows = 600 * 4;
        runner.bench_slow("cooling/export_csv_600x4ch", "cooling", rows, || {
            black_box(rec.export_csv(black_box(&session_id)).unwrap());
        });
        runner.bench("cooling/summaries_600", "cooling", 600, || {
            black_box(rec.summaries());
        });
        drop(rec);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    // -----------------------------------------------------------------------
    // Save JSON report if requested
    // -----------------------------------------------------------------------
    if let Some(path) = json_path {
        let report = BenchReport {
            suite: "airglow-core".to_string(),
            label,
            benchmarks: runner.records,
        };
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = fs::create_dir_all(parent);
        }
        let text = serde_json::to_string_pretty(&report).expect("serialize bench report");
        fs::write(&path, text).expect("write bench json");
        println!("Saved core benchmark JSON -> {path}");
    }
}
