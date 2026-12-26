//! Reproducible, low-noise, zero-dependency benchmark harness for `airglow-ui`.
//!
//! Run with:
//!   cargo bench -p airglow-ui --bench ui_perf
//!
//! Optional environment variables / flags:
//!   AIRGLOW_BENCH_JSON=<path>  or --json <path>   Write machine-readable JSON results
//!   AIRGLOW_BENCH_LABEL=<str>  or --label <str>   Label recorded in JSON metadata
//!   AIRGLOW_BENCH_FILTER=<sub> or --filter <sub>  Run only benchmarks containing substring

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use airglow_core::config::{
    ColorOrder, DesignId, FanChannelMode, MotionPref, SceneConfig, ZoneConfig,
};
use airglow_core::effects::{EffectId, HARMONIES, SceneParams};
use airglow_core::engine::{EngineCommand, EngineHandle, LhmChannelStatus, ZoneFrame};
use airglow_core::geometry::{ZoneGeometry, ZoneLayout, sample_case_zones};
use airglow_core::sensors::{SensorReading, SensorSnapshot};

use airglow_ui::bento_grid::{BentoSpec, pack_bento_2d};
use airglow_ui::brand::{app_icon_rgba, tray_mark_rgba};
use airglow_ui::live_accent::{LiveAccent, tune_for_ui};
use airglow_ui::motion::Motion;
use airglow_ui::stage_smooth::StageSmoother;
use airglow_ui::theme::{DesignTokens, iced_theme_with_accent};
use airglow_ui::views_palette::filtered_palette_items;
use airglow_ui::{AirglowApp, Message, SettingsSection, Tab, build_backdrop_rgba};

// ---------------------------------------------------------------------------
// Thread-scoped Counting Global Allocator
//
// Background `airglow-engine` / `airglow-sensors` threads run while `AirglowApp`
// is alive; `COUNT_THIS_THREAD` ensures only benchmark-thread allocations are
// counted, and `COUNTING_ENABLED` keeps the timing pass free of TLS/atomic work.
// ---------------------------------------------------------------------------

struct CountingAlloc;

static COUNTING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static REALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static COUNT_THIS_THREAD: Cell<bool> = const { Cell::new(false) };
}

#[inline]
fn should_count() -> bool {
    COUNTING_ENABLED.load(Ordering::Relaxed)
        && COUNT_THIS_THREAD.try_with(Cell::get).unwrap_or(false)
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if should_count() {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if should_count() {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if should_count() {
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
        self.bench_cfg(name, category, units_per_iter, 15, Duration::from_millis(6), f);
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
        COUNT_THIS_THREAD.with(|c| c.set(false));

        // Warmup (~60ms or >= 5 iters, capped at 5000)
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

        // Dedicated thread-scoped allocation pass
        let alloc_iters = if est_ns > 2_000_000.0 {
            5
        } else if est_ns > 100_000.0 {
            20
        } else {
            100
        };
        reset_alloc_counters();
        COUNT_THIS_THREAD.with(|c| c.set(true));
        COUNTING_ENABLED.store(true, Ordering::SeqCst);
        for _ in 0..alloc_iters {
            f();
        }
        COUNTING_ENABLED.store(false, Ordering::SeqCst);
        COUNT_THIS_THREAD.with(|c| c.set(false));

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

    fn write_json(&self, path: &str, label: &str) {
        let mut out = String::with_capacity(self.records.len() * 256 + 256);
        let _ = writeln!(out, "{{");
        let _ = writeln!(out, "  \"suite\": \"airglow-ui\",");
        let _ = writeln!(out, "  \"label\": \"{}\",", json_escape(label));
        let _ = writeln!(out, "  \"benchmarks\": [");
        for (i, r) in self.records.iter().enumerate() {
            let comma = if i + 1 < self.records.len() { "," } else { "" };
            let nsu = match r.ns_per_unit {
                Some(v) => format!("{v:.2}"),
                None => "null".to_string(),
            };
            let _ = writeln!(
                out,
                "    {{\"name\":\"{}\",\"category\":\"{}\",\"units_per_iter\":{},\"samples\":{},\"batch_iters\":{},\"median_ns\":{:.2},\"p95_ns\":{:.2},\"min_ns\":{:.2},\"mad_pct\":{:.2},\"ns_per_unit\":{},\"allocs_per_iter\":{:.2},\"reallocs_per_iter\":{:.2},\"bytes_per_iter\":{:.2}}}{}",
                json_escape(&r.name),
                json_escape(&r.category),
                r.units_per_iter,
                r.samples,
                r.batch_iters,
                r.median_ns,
                r.p95_ns,
                r.min_ns,
                r.mad_pct,
                nsu,
                r.allocs_per_iter,
                r.reallocs_per_iter,
                r.bytes_per_iter,
                comma
            );
        }
        let _ = writeln!(out, "  ]");
        let _ = writeln!(out, "}}");

        if let Some(parent) = std::path::Path::new(path).parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(path, out).expect("write ui bench json");
        println!("Saved UI benchmark JSON -> {path}");
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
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
// Deterministic UI Fixtures
// ---------------------------------------------------------------------------

fn large_rig_zones() -> Vec<ZoneConfig> {
    let kb_map: Vec<i32> = (0..128).collect();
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

fn build_zone_frames_pair(
    zones: &[ZoneConfig],
    color_a: [u8; 3],
    color_b: [u8; 3],
) -> (Arc<Vec<ZoneFrame>>, Arc<Vec<ZoneFrame>>) {
    let geoms: Vec<ZoneGeometry> = zones.iter().map(ZoneGeometry::from_layout).collect();
    let make = |c: [u8; 3]| {
        Arc::new(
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
                    colors: vec![c; g.len()],
                })
                .collect::<Vec<_>>(),
        )
    };
    (make(color_a), make(color_b))
}

fn populate_realistic_snapshot(app: &mut AirglowApp) {
    let mut readings = Vec::with_capacity(200);
    for i in 0..200 {
        readings.push(SensorReading {
            id: format!("/sensor/hw/{i}"),
            name: format!("Sensor #{i}"),
            hardware: if i < 80 {
                "AMD Ryzen 7 9800X3D".into()
            } else if i < 140 {
                "NVIDIA GeForce RTX 5080".into()
            } else {
                "Nuvoton NCT6798D".into()
            },
            hw_kind: if i < 80 {
                "cpu".into()
            } else if i < 140 {
                "gpu".into()
            } else {
                "board".into()
            },
            sensor_type: if i % 4 == 0 {
                "temperature".into()
            } else if i % 4 == 1 {
                "load".into()
            } else if i % 4 == 2 {
                "power".into()
            } else {
                "fan".into()
            },
            unit: if i % 4 == 0 {
                "°C".into()
            } else if i % 4 == 1 {
                "%".into()
            } else if i % 4 == 2 {
                "W".into()
            } else {
                "RPM".into()
            },
            value: 35.0 + (i % 50) as f32 * 0.8,
        });
    }
    app.snapshot.sensors = Arc::new(SensorSnapshot {
        online: true,
        lhm_connected: true,
        cpu_temp: Some(61.5),
        gpu_temp: Some(52.0),
        gpu_hotspot: Some(64.0),
        liquid_temp: Some(33.8),
        ssd_temp: Some(41.0),
        cpu_load: 36.2,
        gpu_load: 54.0,
        ram_load: 45.8,
        ram_used_gb: Some(14.7),
        ram_total_gb: Some(32.0),
        net_down_bps: Some(8.4 * 1024.0 * 1024.0),
        net_up_bps: Some(920.0 * 1024.0),
        cpu_power_w: Some(74.2),
        gpu_power_w: Some(168.5),
        total_power_w: Some(272.7),
        cpu_name: "AMD Ryzen 7 9800X3D".into(),
        gpu_name: "NVIDIA GeForce RTX 5080".into(),
        lhm_fan_channels: Vec::new(),
        readings,
        app_cpu_pct: 0.4,
        app_mem_mb: 88.5,
        ..SensorSnapshot::default()
    });

    let hist = |base: f32, amp: f32| -> Arc<Vec<f32>> {
        Arc::new(
            (0..150)
                .map(|i| base + ((i as f32) * 0.14).sin() * amp)
                .collect(),
        )
    };
    app.snapshot.cpu_temp_history = hist(58.0, 7.0);
    app.snapshot.gpu_temp_history = hist(50.0, 5.5);
    app.snapshot.ssd_temp_history = hist(40.0, 2.0);
    app.snapshot.net_down_history = hist(6_000_000.0, 3_500_000.0);
    app.snapshot.cpu_power_history = hist(70.0, 15.0);
    app.snapshot.gpu_power_history = hist(165.0, 32.0);
    app.snapshot.cpu_load_history = hist(35.0, 18.0);
    app.snapshot.gpu_load_history = hist(52.0, 22.0);
    app.snapshot.gpu_hotspot_history = hist(62.0, 6.0);
    app.snapshot.cost_history = hist(0.11, 0.03);
    app.snapshot.fan_temp = Some(61.5);
    app.snapshot.fan_target = 54.0;
    app.snapshot.fan_duty = 54;
    app.snapshot.fan_rpms = vec![
        ("Front Intake".into(), 1180),
        ("Top Radiator".into(), 1120),
        ("Rear Exhaust".into(), 1240),
    ];
    app.snapshot.lhm_channels = Arc::new(
        (0..6)
            .map(|i| LhmChannelStatus {
                id: format!("/lpc/nct6798d/0/control/{i}"),
                name: if i == 1 {
                    "AIO Pump".into()
                } else {
                    format!("Chassis Fan #{}", i + 1)
                },
                hardware: "Nuvoton NCT6798D".into(),
                rpm: Some(1050 + i * 240),
                duty: Some(42.0 + i as f32 * 6.0),
                is_pump: i == 1,
                mode: if i == 1 {
                    FanChannelMode::Steady { duty: 80 }
                } else {
                    FanChannelMode::Curve
                },
                target_duty: Some(if i == 1 { 80 } else { 54 }),
                error: None,
            })
            .collect(),
    );
    app.snapshot.cpu_temp_peak = 72.0;
    app.snapshot.gpu_temp_peak = 64.0;
    app.snapshot.power_peak_w = 310.0;
}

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

    // Isolate APPDATA + disable hardware before starting EngineHandle
    let tmp_appdata = std::env::temp_dir().join(format!("airglow-ui-bench-{}", std::process::id()));
    let _ = fs::create_dir_all(&tmp_appdata);
    // SAFETY: Called single-threaded at process entry before spawning any worker threads.
    unsafe {
        std::env::set_var("APPDATA", &tmp_appdata);
        std::env::set_var("AIRGLOW_NO_HARDWARE", "1");
    }

    println!("=== airglow-ui benchmark suite (label={label}) ===");
    let mut runner = Runner::new(filter);

    // -----------------------------------------------------------------------
    // 1. StageSmoother (120 LEDs & 512 LEDs, active glide & settled)
    // -----------------------------------------------------------------------
    {
        let zones_120 = sample_case_zones();
        let (f120_a, f120_b) = build_zone_frames_pair(&zones_120, [244, 143, 177], [107, 203, 247]);
        let mut smoother = StageSmoother::default();
        let t0 = Instant::now();
        smoother.retarget(&f120_a, t0);
        smoother.step(t0, true);
        let mut toggle = false;
        let mut tick = 1u64;
        runner.bench("stage_smooth/retarget_step_frames_120", "canvas", 120, || {
            toggle = !toggle;
            tick += 1;
            let now = t0 + Duration::from_millis(tick * 16);
            let target = if toggle { &f120_b } else { &f120_a };
            smoother.retarget(target, now);
            smoother.step(now + Duration::from_millis(8), true);
            black_box(smoother.frames(target.as_slice(), now + Duration::from_millis(8)));
        });

        let zones_512 = large_rig_zones();
        let (f512_a, f512_b) = build_zone_frames_pair(&zones_512, [255, 47, 180], [0, 229, 255]);
        let mut smoother_512 = StageSmoother::default();
        smoother_512.retarget(&f512_a, t0);
        smoother_512.step(t0, true);
        let mut toggle512 = false;
        let mut tick512 = 1u64;
        runner.bench("stage_smooth/retarget_step_frames_512", "canvas", 512, || {
            toggle512 = !toggle512;
            tick512 += 1;
            let now = t0 + Duration::from_millis(tick512 * 16);
            let target = if toggle512 { &f512_b } else { &f512_a };
            smoother_512.retarget(target, now);
            smoother_512.step(now + Duration::from_millis(8), true);
            black_box(smoother_512.frames(target.as_slice(), now + Duration::from_millis(8)));
        });

        // Settled case: repeated step() long after arrival
        let settled_at = t0 + Duration::from_secs(10);
        smoother_512.step(settled_at, true);
        runner.bench("stage_smooth/step_settled_512", "canvas", 512, || {
            smoother_512.step(black_box(settled_at), true);
            black_box(smoother_512.frames(f512_a.as_slice(), settled_at));
        });
    }

    // -----------------------------------------------------------------------
    // 2. Motion Engine (11-metric jitter tracking & per-frame query burst)
    // -----------------------------------------------------------------------
    {
        let mut motion = Motion::new(MotionPref::Full);
        let t0 = Instant::now();
        let keys = [
            "cpu_temp",
            "gpu_temp",
            "ssd_temp",
            "cpu_load",
            "gpu_load",
            "ram_load",
            "cpu_power",
            "gpu_power",
            "total_power",
            "net_down",
            "fan_duty",
        ];
        for (i, &k) in keys.iter().enumerate() {
            motion.track(k, 40.0 + i as f32 * 3.0, t0);
        }
        let mut delta = 0.002f32;
        runner.bench("motion/track_11_metrics_jitter", "motion", 11, || {
            delta = -delta;
            let now = Instant::now();
            for (i, &k) in keys.iter().enumerate() {
                motion.track(k, 40.0 + i as f32 * 3.0 + delta, now);
            }
            black_box(motion.busy());
        });

        runner.bench("motion/frame_queries_40x", "motion", 40, || {
            let mut sum = motion.page()
                + motion.overlay()
                + motion.toast()
                + motion.flare_level()
                + motion.sample_phase()
                + motion.seconds();
            for i in 0..12 {
                sum += motion.stagger(i);
            }
            for i in 0..4 {
                sum += motion.reveal(i);
            }
            for (i, &k) in keys.iter().enumerate() {
                sum += motion.value(k, 40.0 + i as f32);
            }
            black_box((sum, motion.busy(), motion.wants_frames(true)));
        });
    }

    // -----------------------------------------------------------------------
    // 3. Live Accent (deep-blue luminance lift, 30 Hz retarget, crossfade step)
    // -----------------------------------------------------------------------
    {
        runner.bench("live_accent/tune_for_ui_deep_blue", "canvas", 1, || {
            black_box(tune_for_ui(black_box([24, 42, 235])));
        });

        let mut la = LiveAccent::new(DesignId::Aurora.palette().brass);
        let deep_blue_scene = SceneConfig {
            on: true,
            brightness: 100,
            effect: EffectId::Solid,
            params: SceneParams {
                color: [24, 42, 235],
                ..SceneParams::default()
            },
            ..SceneConfig::default()
        };
        let brass = DesignId::Aurora.palette().brass;
        la.retarget(&deep_blue_scene, brass, true);
        runner.bench("live_accent/retarget_same_scene_30hz", "canvas", 1, || {
            la.retarget(black_box(&deep_blue_scene), brass, false);
            black_box(la.current());
        });

        let pink_scene = SceneConfig {
            on: true,
            brightness: 100,
            effect: EffectId::Solid,
            params: SceneParams {
                color: HARMONIES[0].colors[0],
                ..SceneParams::default()
            },
            ..SceneConfig::default()
        };
        runner.bench("live_accent/step_crossfade", "canvas", 1, || {
            la.retarget(&deep_blue_scene, brass, true);
            la.retarget(&pink_scene, brass, false);
            black_box(la.step(0.033));
        });
    }

    // -----------------------------------------------------------------------
    // 4. Atmospheric Backdrops (320x180 = 57,600 px) & Brand Icons
    // -----------------------------------------------------------------------
    for (name, design, accent) in [
        ("backdrop/aurora_320x180", DesignId::Aurora, Some([180u8, 120, 255])),
        ("backdrop/firefly_320x180", DesignId::Firefly, None),
        ("backdrop/nightlight_320x180", DesignId::Nightlight, Some([244u8, 143, 177])),
        ("backdrop/graphite_320x180", DesignId::Graphite, None),
    ] {
        runner.bench_slow(name, "backdrop", 320 * 180, || {
            black_box(build_backdrop_rgba(black_box(design), black_box(accent)));
        });
    }

    runner.bench("brand/app_icon_rgba_64", "brand", 64 * 64, || {
        black_box(app_icon_rgba(64));
    });
    runner.bench("brand/tray_mark_rgba_32", "brand", 32 * 32, || {
        black_box(tray_mark_rgba(32, black_box([244, 143, 177])));
    });

    // -----------------------------------------------------------------------
    // 5. Bento 2D Packing & Theme Tokens / Iced Theme Cache
    // -----------------------------------------------------------------------
    {
        let specs = vec![
            BentoSpec::new("hero", 2, 2),
            BentoSpec::new("cpu", 1, 1),
            BentoSpec::new("gpu", 1, 1),
            BentoSpec::new("power", 2, 1),
            BentoSpec::new("fans", 1, 1),
            BentoSpec::new("ram", 1, 1),
            BentoSpec::new("ssd", 1, 1),
            BentoSpec::new("net", 1, 1),
            BentoSpec::new("scenes", 2, 1),
            BentoSpec::new("auto", 1, 1),
            BentoSpec::new("desk", 1, 1),
            BentoSpec::new("custom1", 1, 1),
            BentoSpec::new("custom2", 1, 1),
            BentoSpec::new("custom3", 2, 1),
            BentoSpec::new("custom4", 1, 1),
            BentoSpec::new("custom5", 1, 1),
        ];
        runner.bench("bento/pack_2d_16tiles_4cols", "layout", specs.len(), || {
            black_box(pack_bento_2d(black_box(&specs), 4, 1200.0, 170.0, 12.0));
        });
    }

    runner.bench("theme/tokens_for_appearance_aurora", "theme", 1, || {
        black_box(DesignTokens::for_appearance(
            black_box(DesignId::Aurora),
            black_box(Some([180, 140, 255])),
            false,
        ));
    });
    runner.bench("theme/iced_theme_with_accent_hit", "theme", 1, || {
        black_box(iced_theme_with_accent(
            black_box(DesignId::Aurora),
            black_box(Some([180, 140, 255])),
        ));
    });
    {
        let mut flip = false;
        runner.bench("theme/iced_theme_with_accent_miss", "theme", 1, || {
            flip = !flip;
            let acc = if flip {
                Some([180, 140, 255])
            } else {
                Some([244, 143, 177])
            };
            black_box(iced_theme_with_accent(DesignId::Aurora, black_box(acc)));
        });
    }

    // -----------------------------------------------------------------------
    // 6. Headless AirglowApp: palette, view(), update(), subscription()
    // -----------------------------------------------------------------------
    {
        let engine = EngineHandle::start();
        // Keep background engine quiet in idle/static state so it uses ~0% CPU during UI benches
        let _ = engine.send(EngineCommand::SetUiLivePreview(false));
        let _ = engine.send(EngineCommand::SetPower(false));
        let mut app = AirglowApp::new_headless(engine);
        populate_realistic_snapshot(&mut app);
        app.set_window_state_for_bench(true, false);

        // Command palette filtering
        app.palette_query.clear();
        runner.bench("palette/filtered_items_empty", "palette", 1, || {
            black_box(filtered_palette_items(black_box(&app)));
        });
        app.palette_query = "aurora".into();
        runner.bench("palette/filtered_items_query_aurora", "palette", 1, || {
            black_box(filtered_palette_items(black_box(&app)));
        });
        app.palette_query.clear();

        // Full widget-tree construction (`view_headless()`) across every tab & key design
        let view_cases: &[(&str, Tab, SettingsSection, DesignId, bool)] = &[
            ("view/overview_aurora", Tab::Overview, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/overview_firefly", Tab::Overview, SettingsSection::Appearance, DesignId::Firefly, false),
            ("view/lighting_aurora", Tab::Lighting, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/studio_aurora", Tab::Studio, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/fans_aurora", Tab::Fans, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/automations_aurora", Tab::Automations, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/devices_aurora", Tab::Devices, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/settings_appearance_aurora", Tab::Settings, SettingsSection::Appearance, DesignId::Aurora, false),
            ("view/settings_general_aurora", Tab::Settings, SettingsSection::General, DesignId::Aurora, false),
            ("view/overview_palette_open", Tab::Overview, SettingsSection::Appearance, DesignId::Aurora, true),
        ];

        for &(bname, tab, sec, design, pal_open) in view_cases {
            app.tab = tab;
            app.settings_section = sec;
            app.palette_open = pal_open;
            app.palette_query = if pal_open { "fan".into() } else { String::new() };
            Arc::make_mut(&mut app.snapshot.config).settings.design = design;
            // Re-sync backdrop & firefly assets before measuring steady-state view()
            let _ = app.update(Message::Noop);
            runner.bench(bname, "view", 1, || {
                let el = app.view_headless();
                black_box(el);
            });
        }

        // `update()` hot paths
        app.tab = Tab::Overview;
        app.palette_open = false;
        Arc::make_mut(&mut app.snapshot.config).settings.design = DesignId::Aurora;
        let _ = app.update(Message::Noop);

        runner.bench("update/anim_tick_overview", "update", 1, || {
            let task = app.update(Message::AnimTick);
            let _ = black_box(task);
        });
        runner.bench("update/motion_tick_overview", "update", 1, || {
            let task = app.update(Message::MotionTick);
            let _ = black_box(task);
        });

        let tab_cycle = [Tab::Overview, Tab::Lighting, Tab::Fans, Tab::Devices];
        let mut ti = 0usize;
        runner.bench("update/select_tab_cycle", "update", 1, || {
            ti = (ti + 1) % tab_cycle.len();
            let task = app.update(Message::SelectTab(tab_cycle[ti]));
            let _ = black_box(task);
        });

        // `subscription()` evaluation
        app.tab = Tab::Overview;
        runner.bench("subscription/eval_overview_active", "subscription", 1, || {
            let _ = black_box(app.subscription());
        });
        app.tab = Tab::Devices;
        runner.bench("subscription/eval_devices_static", "subscription", 1, || {
            let _ = black_box(app.subscription());
        });

        // Clean shutdown of background engine thread
        app.engine.shutdown();
    }

    let _ = fs::remove_dir_all(&tmp_appdata);

    if let Some(ref path) = json_path {
        runner.write_json(path, &label);
    }
}
