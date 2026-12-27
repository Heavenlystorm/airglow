use super::*;
use crate::config::TempSource;
use crate::fans::{source_temp, thermal_checks};
use crate::sensors::SensorPoller;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("airglow-sysfs-{}-{n}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn sampler(&self) -> Sampler {
        Sampler::new(self.0.clone())
    }

    fn chip(&self, n: u32, name: &str, attrs: &[(&str, &str)]) -> PathBuf {
        let dir = self.0.join(format!("class/hwmon/hwmon{n}"));
        write(&dir, &[("name", name)]);
        write(&dir, attrs);
        dir
    }

    fn zone(&self, n: u32, name: &str, temp: &str) -> PathBuf {
        let dir = self.0.join(format!("class/thermal/thermal_zone{n}"));
        write(&dir, &[("type", name), ("temp", temp)]);
        dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(dir: &Path, attrs: &[(&str, &str)]) {
    for (attr, value) in attrs {
        let path = dir.join(attr);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{value}\n")).unwrap();
    }
}

#[test]
fn package_limits_and_core_margins_do_not_trigger_fans() {
    let f = Fixture::new();
    f.chip(
        0,
        "coretemp",
        &[
            ("temp1_label", "Package thermal limit"),
            ("temp1_input", "100000"),
            ("temp2_label", "Core 1 thermal margin"),
            ("temp2_input", "99000"),
            ("temp3_label", "Core 1"),
            ("temp3_input", "44000"),
        ],
    );
    f.chip(
        1,
        "amdgpu",
        &[("temp1_label", "GPU Hot-Spot"), ("temp1_input", "99000")],
    );
    let sample = f.sampler().sample();
    assert_eq!(sample.cpu_temp, Some(44.0));
    assert_eq!(sample.gpu_temp, None);
    assert_eq!(sample.gpu_hotspot, Some(99.0));
    assert!(!crate::fans::safety_override_triggered(&sample));
}

#[test]
fn dual_socket_packages_and_multiple_drives_have_distinct_ids_and_hottest_peers() {
    let f = Fixture::new();
    f.chip(
        10,
        "coretemp",
        &[
            ("temp1_label", "Package id 1"),
            ("temp1_input", "73500"),
            ("temp3_label", "Core 1"),
            ("temp3_input", "83000"),
        ],
    );
    f.chip(
        2,
        "coretemp",
        &[
            ("temp1_label", "Package id 0"),
            ("temp1_input", "43500"),
            ("temp3_label", "Distance to TjMax"),
            ("temp3_input", "90000"),
        ],
    );
    f.chip(
        3,
        "nvme",
        &[
            ("temp1_label", "Composite"),
            ("temp1_input", "41750"),
            ("temp2_label", "Sensor 1"),
            ("temp2_input", "88000"),
        ],
    );
    f.chip(
        4,
        "nvme",
        &[("temp1_label", "Composite"), ("temp1_input", "61500")],
    );
    f.chip(5, "drivetemp", &[("temp1_input", "54000")]);
    let mut sampler = f.sampler();
    let s = sampler.sample();
    assert_eq!(s.cpu_temp, Some(73.5));
    assert_eq!(s.ssd_temp, Some(61.5));
    assert_eq!(s.gpu_temp, None);
    assert_eq!(s.readings.len(), 8);
    let ids: HashSet<_> = s.readings.iter().map(|r| &r.id).collect();
    assert_eq!(ids.len(), s.readings.len());
    assert_ne!(s.readings[0].hardware, s.readings.last().unwrap().hardware);
    assert_eq!(s, sampler.sample());
    assert!(s.has_native_sensors() && s.has_live_sensors());
    assert!(!s.lhm_connected && !s.is_cached_fallback);
}

#[test]
fn amd_die_precedes_control_offset_and_core_fallbacks() {
    let f = Fixture::new();
    let cpu = f.chip(
        0,
        "k10temp",
        &[
            ("temp1_label", "Tctl"),
            ("temp1_input", "81000"),
            ("temp2_label", "Tdie"),
            ("temp2_input", "62375"),
            ("temp3_label", "Tccd1"),
            ("temp3_input", "70000"),
            ("temp4_label", "Tccd2"),
            ("temp4_input", "87000"),
        ],
    );
    assert_eq!(f.sampler().sample().cpu_temp, Some(62.375));
    write(&cpu, &[("temp2_fault", "1")]);
    assert_eq!(f.sampler().sample().cpu_temp, Some(81.0));
    write(&cpu, &[("temp1_enable", "0")]);
    assert_eq!(f.sampler().sample().cpu_temp, Some(87.0));
    write(
        &cpu,
        &[("temp1_enable", "1"), ("temp1_label", "Tctl / Tdie")],
    );
    assert_eq!(f.sampler().sample().cpu_temp, Some(81.0));
}

#[test]
fn gpu_uses_only_edge_and_real_junction_without_inventing_a_hotspot() {
    let f = Fixture::new();
    let gpu = f.chip(
        1,
        "amdgpu",
        &[
            ("temp1_label", "edge"),
            ("temp1_input", "71500"),
            ("temp2_label", "junction"),
            ("temp2_input", "99500"),
            ("temp3_label", "mem"),
            ("temp3_input", "113000"),
            ("temp4_label", "Memory Junction"),
            ("temp4_input", "128000"),
            ("temp5_label", "VRM"),
            ("temp5_input", "110000"),
            ("device/gpu_busy_percent", "93"),
        ],
    );
    f.chip(4, "nouveau", &[("temp1_input", "52000")]);
    let mut sampler = f.sampler();
    let s = sampler.sample();
    assert_eq!(s.gpu_temp, Some(71.5));
    assert_eq!(s.gpu_hotspot, Some(99.5));
    assert_eq!(s.gpu_load, 93.0);
    assert_eq!(s.gpu_load_reading(), Some(93.0));
    assert!(s.gpu_name.contains("amdgpu"));
    write(
        &gpu,
        &[("temp2_fault", "1"), ("device/gpu_busy_percent", "101")],
    );
    let s = sampler.sample();
    assert_eq!(s.gpu_hotspot, None);
    assert!(s.native.unwrap().hotspot_missing);
    assert_eq!(s.gpu_load_reading(), None);
    assert!(!s.readings.iter().any(|r| r.sensor_type == "load"));
    write(&gpu, &[("device/gpu_busy_percent", "0")]);
    assert_eq!(sampler.sample().gpu_load_reading(), Some(0.0));
    write(&gpu, &[("device/power/runtime_status", "suspended")]);
    let s = sampler.sample();
    assert_eq!(s.gpu_temp, Some(52.0));
    assert!(s.native_core_missing());
    assert_eq!(source_temp(&s, TempSource::Gpu), None);
    assert!(s.readings.iter().all(|r| !r.hardware.contains("amdgpu")));
    write(
        &gpu,
        &[
            ("device/power/runtime_status", "active"),
            ("temp2_fault", "0"),
            ("temp2_label", "GPU Hot Spot"),
        ],
    );
    let s = sampler.sample();
    assert_eq!(s.gpu_hotspot, Some(99.5));
    assert!(!s.native_core_missing());
}

#[test]
fn board_and_cooler_rpms_are_read_only_including_stopped_fans() {
    let f = Fixture::new();
    let board = f.chip(
        0,
        "nct6798",
        &[
            ("fan1_label", "CPU Fan"),
            ("fan1_input", "1234"),
            ("fan1_enable", "1"),
            ("fan2_input", "0"),
            ("fan3_input", "650"),
            ("fan3_fault", "1"),
            ("fan4_input", "2100"),
            ("fan4_enable", "0"),
            ("fan1_target", "2900"),
            ("temp1_label", "CPUTIN"),
            ("temp1_input", "68500"),
            ("temp2_label", "System"),
            ("temp2_input", "72000"),
            ("pwm1", "85"),
            ("pwm1_enable", "2"),
        ],
    );
    f.chip(
        1,
        "nzxt_kraken2",
        &[
            ("temp1_label", "Coolant Temperature"),
            ("temp1_input", "34250"),
            ("fan1_label", "Pump"),
            ("fan1_input", "2415"),
        ],
    );
    let s = f.sampler().sample();
    assert_eq!(s.cpu_temp, None);
    assert_eq!(s.liquid_temp, Some(34.25));
    let rpms: Vec<_> = s
        .readings
        .iter()
        .filter(|r| r.sensor_type == "fan")
        .map(|r| (r.name.as_str(), r.value, r.unit.as_ref()))
        .collect();
    assert_eq!(
        rpms,
        [
            ("CPU Fan", 1234.0, "RPM"),
            ("Fan 2", 0.0, "RPM"),
            ("Pump", 2415.0, "RPM")
        ]
    );
    assert!(s.lhm_fan_channels.is_empty());
    assert!(
        s.readings
            .iter()
            .all(|r| r.sensor_type != "control" && !r.id.contains("pwm"))
    );
    assert_eq!(fs::read_to_string(board.join("pwm1")).unwrap(), "85\n");
    assert_eq!(
        fs::read_to_string(board.join("pwm1_enable")).unwrap(),
        "2\n"
    );
}

#[test]
fn sensor_units_follow_the_kernel_and_do_not_create_estimated_totals() {
    let f = Fixture::new();
    f.chip(1, "fam15h_power", &[("power1_average", "61250000")]);
    f.chip(
        2,
        "amdgpu",
        &[
            ("power1_average", "112000000"),
            ("power1_input", "105125000"),
            ("power1_cap", "250000000"),
            ("in0_input", "875"),
            ("curr1_input", "2750"),
            ("freq1_input", "2175000000"),
        ],
    );
    let s = f.sampler().sample();
    assert_eq!(s.cpu_power_w, Some(61.25));
    assert_eq!(s.gpu_power_w, Some(105.125));
    assert_eq!(s.total_power_w, None);
    assert_eq!(s.readings.len(), 6);
    for (sensor, value, unit) in [
        ("voltage", 0.875, "V"),
        ("current", 2.75, "A"),
        ("clock", 2175.0, "MHz"),
    ] {
        let r = s.readings.iter().find(|r| r.sensor_type == sensor).unwrap();
        assert_eq!((r.value, r.unit.as_ref()), (value, unit));
    }
}

#[test]
fn malformed_disabled_faulty_and_out_of_range_inputs_are_not_live() {
    let f = Fixture::new();
    let chip = f.chip(
        0,
        "coretemp",
        &[
            ("temp1_input", "NaN"),
            ("temp2_input", "50.2"),
            ("temp3_input", "44 C"),
            ("temp4_input", "0"),
            ("temp5_input", "-273150"),
            ("temp6_input", "255000"),
            ("temp7_input", "66000"),
            ("temp7_fault", "bad"),
            ("temp8_input", "51000"),
            ("temp8_enable", "2"),
            ("temp9_input", "50000\n60000"),
            ("temp10_input", "53000"),
            ("temp10_label", "a\0b"),
            ("temp11_input", "54000"),
            ("temp11_fault", ""),
            ("temp0_input", "45000"),
            ("temp01_input", "55000"),
            ("temp1_max", "95000"),
            ("temp1_crit", "100000"),
            ("temp12_input_backup", "77000"),
            ("fan0_input", "1000"),
            ("fan1_input", "-1"),
            ("fan2_input", "65535"),
            ("freq1_input", "999999999999999999999999"),
            ("in0_input", "99999999999"),
            ("power1_input", "-55000"),
            ("power1_average_max", "34500000"),
        ],
    );
    fs::write(chip.join("temp12_input"), [0xff, 0x80]).unwrap();
    let mut sampler = f.sampler();
    let s = sampler.sample();
    assert!(s.readings.is_empty(), "{:?}", s.readings);
    assert!(!s.online && !s.has_native_sensors() && !s.has_live_sensors());
    assert_eq!(s.cpu_temp, None);
    write(&chip, &[("temp1_input", "97000"), ("temp1_alarm", "1")]);
    assert_eq!(
        sampler.sample().cpu_temp,
        Some(97.0),
        "an alarm is not a sensor fault"
    );
}

#[test]
fn thermal_zones_fill_absent_roles_without_guessing_from_acpi_or_trip_points() {
    let f = Fixture::new();
    f.zone(0, "acpitz", "102000");
    assert_eq!(f.sampler().sample().cpu_temp, None);
    f.zone(1, "x86_pkg_temp", "45500");
    f.zone(2, "cpu-thermal", "46250");
    f.zone(3, "gpu_thermal", "52500");
    let disabled = f.zone(4, "CPU", "130000");
    write(
        &disabled,
        &[("mode", "disabled"), ("trip_point_0_temp", "110000")],
    );
    f.zone(5, "cpu-thermal", "0");
    let s = f.sampler().sample();
    assert_eq!(s.cpu_temp, Some(46.25));
    assert_eq!(s.gpu_temp, Some(52.5));
    assert_eq!(s.gpu_hotspot, None);
    assert_eq!(s.readings.len(), 4);
    f.chip(0, "coretemp", &[("temp1_input", "37000")]);
    f.chip(1, "acpitz", &[("temp1_input", "102000")]);
    let s = f.sampler().sample();
    assert_eq!(s.cpu_temp, Some(37.0));
    assert_eq!(s.gpu_temp, Some(52.5));
    assert_eq!(s.readings.iter().filter(|r| r.value == 102.0).count(), 1);
}

#[test]
fn newly_loaded_hwmon_driver_cannot_hide_a_still_hot_thermal_zone() {
    let f = Fixture::new();
    let zone = f.zone(1, "x86_pkg_temp", "98000");
    let mut sampler = f.sampler();
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(true));
    f.chip(0, "x86_pkg_temp", &[("temp1_input", "48500")]);
    let transition = sampler.sample();
    assert_eq!(thermal_checks(&transition)[0].1, Some(true));
    assert_eq!(source_temp(&transition, TempSource::Max), None);
    write(&zone, &[("temp", "48000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(false));
    let current = sampler.sample();
    assert_eq!(current.readings.len(), 1);
    assert_eq!(source_temp(&current, TempSource::Max), Some(48.5));
}

#[test]
fn zone_first_crossing_its_limit_during_driver_handover_trips_until_cool() {
    for (role, zone_name, chip_name) in [
        (0, "x86_pkg_temp", "x86_pkg_temp"),
        (1, "gpu_thermal", "amdgpu"),
    ] {
        let f = Fixture::new();
        let zone = f.zone(1, zone_name, "45000");
        let mut sampler = f.sampler();
        assert_eq!(thermal_checks(&sampler.sample())[role].1, Some(false));
        write(&zone, &[("temp", "98000")]);
        f.chip(0, chip_name, &[("temp1_input", "48500")]);
        let transition = sampler.sample();
        assert_eq!(thermal_checks(&transition)[role].1, Some(true));
        assert_eq!(source_temp(&transition, TempSource::Max), None);
        assert_eq!([transition.cpu_temp, transition.gpu_temp][role], Some(98.0));
        fs::remove_file(zone.join("temp")).unwrap();
        assert_eq!(thermal_checks(&sampler.sample())[role].1, None);
        write(&zone, &[("temp", "48000")]);
        let recovered = sampler.sample();
        assert_eq!(thermal_checks(&recovered)[role].1, Some(false));
        assert_eq!(source_temp(&recovered, TempSource::Max), Some(48.5));
    }
}

#[test]
fn similarly_named_board_and_memory_sensors_are_not_die_readings() {
    let f = Fixture::new();
    f.zone(1, "cpu-vrm-thermal", "89000");
    f.zone(2, "gpu-memory-thermal", "98000");
    let gpu = f.chip(
        0,
        "amdgpu",
        &[
            ("temp1_label", "VRAM"),
            ("temp1_input", "55000"),
            ("temp2_label", "Memory Junction Temperature"),
            ("temp2_input", "113000"),
        ],
    );
    let mut sampler = f.sampler();
    let s = sampler.sample();
    assert_eq!((s.cpu_temp, s.gpu_temp, s.gpu_hotspot), (None, None, None));
    assert_eq!(s.readings.len(), 4);
    f.zone(3, "cpu0-thermal", "42250");
    write(
        &gpu,
        &[
            ("temp1_label", "GPU Core Temperature"),
            ("temp2_label", "GPU Hot Spot Temperature"),
        ],
    );
    let s = sampler.sample();
    assert_eq!(
        (s.cpu_temp, s.gpu_temp, s.gpu_hotspot),
        (Some(42.25), Some(55.0), Some(113.0))
    );
}

#[test]
fn peer_and_fallback_cannot_clear_a_missing_package_while_other_data_remains_usable() {
    let f = Fixture::new();
    let hot = f.chip(
        0,
        "coretemp",
        &[("temp1_input", "98000"), ("temp2_input", "46000")],
    );
    let cool = f.chip(1, "coretemp", &[("temp1_input", "42500")]);
    f.chip(2, "amdgpu", &[("temp1_input", "47000")]);
    f.zone(1, "cpu_thermal", "41000");
    let mut sampler = f.sampler();
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(true));
    fs::remove_file(hot.join("temp1_input")).unwrap();
    let s = sampler.sample();
    assert_eq!(s.cpu_temp, Some(46.0));
    assert_eq!(source_temp(&s, TempSource::Cpu), None);
    assert_eq!(source_temp(&s, TempSource::Max), None);
    assert_eq!(source_temp(&s, TempSource::Gpu), Some(47.0));
    assert_eq!(thermal_checks(&s)[0].1, None);
    write(&cool, &[("temp1_input", "99000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(true));
    write(&cool, &[("temp1_fault", "1")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, None);
    write(&hot, &[("temp1_input", "41500")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, None);
    write(&cool, &[("temp1_fault", "0"), ("temp1_input", "42000")]);
    let recovered = sampler.sample();
    assert_eq!(thermal_checks(&recovered)[0].1, Some(false));
    assert_eq!(source_temp(&recovered, TempSource::Max), Some(47.0));
}

#[test]
fn hotter_socket_with_only_core_readings_drives_the_curve_and_tracks_loss() {
    for (a, b) in [(0, 1), (1, 0)] {
        let f = Fixture::new();
        f.chip(
            a,
            "coretemp",
            &[("temp1_label", "Package id 0"), ("temp1_input", "42000")],
        );
        let second = f.chip(
            b,
            "coretemp",
            &[
                ("temp2_label", "Core 0"),
                ("temp2_input", "90000"),
                ("temp3_label", "Core 1"),
                ("temp3_input", "61000"),
            ],
        );
        let mut sampler = f.sampler();
        let sample = sampler.sample();
        assert_eq!(source_temp(&sample, TempSource::Cpu), Some(90.0));
        assert_eq!(source_temp(&sample, TempSource::Max), Some(90.0));
        assert_eq!(thermal_checks(&sample)[0].1, Some(false));
        write(&second, &[("temp2_fault", "1")]);
        let partial = sampler.sample();
        assert_eq!(partial.cpu_temp, Some(61.0));
        assert_eq!(source_temp(&partial, TempSource::Cpu), None);
        assert_eq!(thermal_checks(&partial)[0].1, None);
        write(&second, &[("temp2_fault", "0"), ("temp2_input", "43000")]);
        assert_eq!(source_temp(&sampler.sample(), TempSource::Max), Some(61.0));
    }
}

#[test]
fn cool_peer_package_cannot_mask_an_independent_socket_emergency() {
    for (a, b) in [(0, 1), (1, 0)] {
        let f = Fixture::new();
        let chip = f.chip(
            a,
            "coretemp",
            &[
                ("temp1_label", "Package id 0"),
                ("temp1_input", "54000"),
                ("temp2_label", "Core 0"),
                ("temp2_input", "62000"),
                ("temp3_label", "Core 1"),
                ("temp3_input", "64000"),
            ],
        );
        f.chip(
            b,
            "coretemp",
            &[("temp1_label", "Package id 1"), ("temp1_input", "42500")],
        );
        let mut sampler = f.sampler();
        assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(false));
        fs::remove_file(chip.join("temp1_input")).unwrap();
        write(&chip, &[("temp2_input", "99000"), ("temp3_input", "95000")]);
        let tripped = sampler.sample();
        assert_eq!(tripped.cpu_temp, Some(99.0));
        assert_eq!(source_temp(&tripped, TempSource::Max), None);
        assert_eq!(thermal_checks(&tripped)[0].1, Some(true));
        assert_eq!(crate::fans::safety_override_reason(&tripped), Some("CPU"));

        // A missing second hot channel still holds the latch after the first
        // cools and the package comes back.
        fs::remove_file(chip.join("temp3_input")).unwrap();
        write(&chip, &[("temp1_input", "45000"), ("temp2_input", "47000")]);
        let partial = sampler.sample();
        assert_eq!(thermal_checks(&partial)[0].1, None);
        assert_eq!(source_temp(&partial, TempSource::Cpu), None);
        write(&chip, &[("temp3_input", "46000")]);
        let recovered = sampler.sample();
        assert_eq!(thermal_checks(&recovered)[0].1, Some(false));
        assert_eq!(source_temp(&recovered, TempSource::Max), Some(45.0));
    }
}

#[test]
fn valid_die_on_the_same_socket_suppresses_a_control_offset() {
    let f = Fixture::new();
    let chip = f.chip(
        0,
        "k10temp",
        &[
            ("temp1_label", "Tctl"),
            ("temp1_input", "99000"),
            ("temp2_label", "Tdie"),
            ("temp2_input", "56000"),
        ],
    );
    f.chip(
        1,
        "k10temp",
        &[("temp2_label", "Tdie"), ("temp2_input", "43000")],
    );
    let mut sampler = f.sampler();
    let initial = sampler.sample();
    assert_eq!(thermal_checks(&initial)[0].1, Some(false));
    assert_eq!(source_temp(&initial, TempSource::Max), Some(56.0));
    write(&chip, &[("temp2_fault", "1")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(true));
    write(&chip, &[("temp1_fault", "1")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, None);
    write(&chip, &[("temp2_fault", "0")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, None);
    write(&chip, &[("temp1_fault", "0"), ("temp1_input", "60000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(false));
}

#[test]
fn alternating_thermal_native_coolant_requires_a_cool_reading_from_the_hot_outlet() {
    let f = Fixture::new();
    let chip = f.chip(
        0,
        "aquacomputer",
        &[("temp1_label", "Water In"), ("temp2_label", "Water Out")],
    );
    let mut sampler = f.sampler();
    let mut poll = |inlet: &str, outlet: &str| {
        write(&chip, &[("temp1_input", inlet), ("temp2_input", outlet)]);
        let s = sampler.sample();
        (
            s.liquid_temp,
            s.thermal_status().liquid_missing,
            thermal_checks(&s)[3].1,
        )
    };
    assert_eq!(poll("30000", "-"), (Some(30.0), false, Some(false)));
    assert_eq!(poll("-", "60000"), (Some(60.0), true, Some(true)));
    for invalid in ["-", "255000", "-"] {
        assert_eq!(poll("32000", invalid), (Some(32.0), true, None));
    }
    assert_eq!(poll("32000", "36000"), (Some(36.0), false, Some(false)));
}

#[test]
fn a_missing_hot_fallback_cannot_be_cleared_by_the_returning_package() {
    let f = Fixture::new();
    let chip = f.chip(
        0,
        "coretemp",
        &[("temp1_input", "44000"), ("temp2_input", "41000")],
    );
    let mut sampler = f.sampler();
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(false));
    fs::remove_file(chip.join("temp1_input")).unwrap();
    write(&chip, &[("temp2_input", "99000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(true));
    fs::remove_file(chip.join("temp2_input")).unwrap();
    write(&chip, &[("temp1_input", "42000")]);
    let transition = sampler.sample();
    assert_eq!(transition.cpu_temp, Some(42.0));
    assert_eq!(thermal_checks(&transition)[0].1, None);
    assert_eq!(source_temp(&transition, TempSource::Max), None);
    write(&chip, &[("temp2_input", "96000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, None);
    write(&chip, &[("temp2_input", "47000")]);
    assert_eq!(thermal_checks(&sampler.sample())[0].1, Some(false));
    fs::remove_file(chip.join("temp2_input")).unwrap();
    assert_eq!(source_temp(&sampler.sample(), TempSource::Max), Some(42.0));
}

#[test]
fn legacy_physical_attributes_are_used_only_when_the_class_has_no_inputs() {
    let f = Fixture::new();
    let chip = f.chip(
        3,
        "it8688",
        &[
            ("device/fan1_input", "830"),
            ("device/fan1_label", "Rear Exhaust"),
        ],
    );
    assert_eq!(f.sampler().sample().readings[0].name, "Rear Exhaust");
    write(&chip, &[("fan1_input", "650")]);
    let s = f.sampler().sample();
    assert_eq!(s.readings.len(), 1);
    assert_eq!(s.readings[0].value, 650.0);
}

#[cfg(target_os = "linux")]
#[test]
fn renumbered_class_symlinks_keep_bus_identity() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let class = f.0.join("class/hwmon");
    fs::create_dir_all(&class).unwrap();
    let device = f.0.join("devices/pci0000:00/0000:01:00.0");
    let hwmon = device.join("hwmon/hwmon2");
    write(&hwmon, &[("name", "amdgpu"), ("temp1_input", "63000")]);
    symlink(&device, hwmon.join("device")).unwrap();
    symlink(&hwmon, class.join("hwmon2")).unwrap();
    let mut sampler = f.sampler();
    let first = sampler.sample();
    assert!(first.readings[0].id.contains("0000:01:00.0"));
    fs::rename(class.join("hwmon2"), class.join("hwmon7")).unwrap();
    assert_eq!(sampler.sample(), first);
}

#[test]
fn poller_requires_opt_in_and_does_not_replace_lost_native_data_with_demo_or_cache() {
    let f = Fixture::new();
    let dir = f.chip(0, "coretemp", &[("temp1_input", "52500")]);
    let mut poller = SensorPoller::new();
    assert!(poller.native.is_none());
    let demo = poller.poll_arc("", None, true, 0.0);
    assert!(demo.online && !demo.has_live_sensors() && demo.native.is_none());
    poller.native = Some(f.sampler());
    let local = poller.poll_arc("", None, true, 1.0);
    assert!(local.has_native_sensors() && !local.lhm_connected);
    assert_eq!(local.cpu_temp, Some(52.5));
    fs::remove_dir_all(dir).unwrap();
    let offline = poller.poll_arc("", None, true, 2.0);
    assert!(!offline.online && !offline.has_live_sensors());
    assert!(offline.readings.is_empty() && offline.native_core_missing());
    assert_eq!(offline.cpu_temp, None);
    assert_eq!(offline.gpu_temp, None);
    assert!(!offline.is_cached_fallback);
    f.chip(0, "coretemp", &[("temp1_input", "42000")]);
    let local = poller.poll_arc("", None, false, 3.0);
    assert_eq!(local.cpu_temp, Some(42.0));
    assert!(!local.native_core_missing());
    let remote = poller.poll_arc("https://unsupported.invalid", None, false, 4.0);
    assert!(!remote.online && remote.native.is_none() && remote.cpu_temp.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn kraken_x3_is_a_read_only_projection_of_the_kernel_owner() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let mut inputs=Vec::new();
    for (n,pid) in ["2007","2014","3008"].iter().enumerate() {
        let path=f.0.join(format!("devices/pci/usb/0003:1E71:{pid}.000{n}"));
        let chip=f.chip(n as u32,"x53",&[
            ("temp1_input","24300"),("fan1_input","1605"),("pwm1","111"),("pwm1_enable","2")
        ]);
        fs::create_dir_all(&path).unwrap();
        symlink(path,chip.join("device")).unwrap();
        inputs.push(chip);
    }
    let mut sampler=f.sampler();
    let result=sampler.sample();
    let readings=result.kraken_x3("");
    assert_eq!(readings.len(),2);
    assert_eq!((readings[0].pid,readings[1].pid),(0x2007,0x2014));
    for r in &readings {
        assert_eq!(r.coolant_c,Some(24.3));
        assert_eq!(r.pump_rpm,Some(1605));
    }
    assert!(result.readings.iter().any(|r| r.name=="Pump" && r.hw_kind=="cooler"));
    assert!(result.lhm_fan_channels.is_empty());
    assert!(result.liquid_temp.is_none());
    assert!(result.readings.iter().all(|r|!r.id.contains("pwm")));
    write(&inputs[0],&[("fan1_fault","1")]);
    let fault=sampler.sample().kraken_x3("");
    assert_eq!(fault[0].pump_rpm,None);
    assert_eq!(fault[1].pump_rpm,Some(1605));
    fs::remove_file(inputs[0].join("device")).unwrap();
    let detached=sampler.sample().kraken_x3("");
    assert_eq!(detached.len(),1);
    assert_eq!(detached[0].pid,0x2014);
    assert_eq!(fs::read_to_string(inputs[0].join("pwm1")).unwrap(),"111\n");
    assert_eq!(fs::read_to_string(inputs[0].join("pwm1_enable")).unwrap(),"2\n");
}

#[cfg(target_os = "linux")]
mod usb {
    use super::*;
    fn usb_fixture_chip(
        f: &Fixture,
        n: u32,
        pair: &str,
        name: &str,
        attrs: &[(&str, &str)],
    ) -> PathBuf {
        let path = f.0.join(format!("devices/pci/usb/0003:{pair}.{n:04X}"));
        let chip = f.chip(n, name, attrs);
        fs::create_dir_all(&path).unwrap();
        std::os::unix::fs::symlink(path, chip.join("device")).unwrap();
        chip
    }

    fn show_usb(service: &mut crate::lighting_usb::Service, sensors: SensorSnapshot) {
        let snapshot = std::sync::Arc::new(sensors);
        let env = crate::lighting_usb::Environment {
            lhm_local: false,
            blocked: false,
            lights_on: false,
            sdk_pending: false,
            peer: None,
            sensors_fresh: true,
            sdk: &[],
            conflicts: &[],
            sensors: &snapshot,
        };
        assert!(service.tick(env, std::time::Instant::now()).is_none());
    }

    #[test]
    fn usb_high_flow_hwmon_shows_physical_units_never_fan_duty_or_rpm() {
        use crate::lighting_usb::{Capability, Service, Status};
        let f = Fixture::new();
        let attrs = [
            ("fan1_input", "2065"),
            ("fan2_input", "8683"),
            ("fan3_input", "177"),
            ("fan1_label", "Flow [dL/h]"),
            ("fan3_label", "Conductivity [nS/cm]"),
            ("temp1_input", "29100"),
            ("temp2_input", "30500"),
            ("pwm1", "125"),
            ("power1_input", "99999999"),
        ];
        let chip = usb_fixture_chip(&f, 1, "0C70:F012", "highflownext", &attrs);
        usb_fixture_chip(&f, 2, "0C70:F011", "highflownext", &attrs);
        let mut sampler = f.sampler();
        let mut service = Service::default();
        let sample = sampler.sample();
        assert!(sample.lhm_fan_channels.is_empty());
        assert!(
            sample
                .readings
                .iter()
                .all(|r| r.sensor_type != "fan" && r.sensor_type != "power")
        );
        assert_eq!(sample.liquid_temp, None);
        show_usb(&mut service, sample);
        assert_eq!(service.snapshot.len(), 1);
        let row = &service.snapshot[0];
        assert_eq!(row.capability, Capability::Kernel);
        assert_eq!(row.status, Status::Monitoring);
        let key = row.key;
        for (label, unit, expected) in [
            ("Coolant", "°C", 29.1),
            ("External", "°C", 30.5),
            ("Flow", "L/h", 206.5),
            ("Water quality", "%", 86.83),
            ("Conductivity", "µS/cm", 17.7),
        ] {
            assert!(
                row.readings.iter().any(|r| r.label == label
                    && r.unit == unit
                    && (r.value - expected).abs() < 0.001),
                "{row:?}"
            );
        }
        write(
            &chip,
            &[
                ("fan1_fault", "1"),
                ("fan2_input", "10001"),
                ("fan3_input", "65535"),
                ("temp2_fault", "1"),
            ],
        );
        show_usb(&mut service, sampler.sample());
        assert_eq!(service.snapshot[0].key, key);
        assert_eq!(service.snapshot[0].readings.len(), 1);
        assert_eq!(service.snapshot[0].readings[0].label, "Coolant");
        assert_eq!(fs::read_to_string(chip.join("pwm1")).unwrap(), "125\n");
        fs::remove_file(chip.join("device")).unwrap();
        show_usb(&mut service, sampler.sample());
        assert!(service.snapshot.is_empty());
    }

    #[test]
    fn usb_read_only_kernel_projection_keeps_physical_peers_and_exact_limits() {
        use crate::lighting_usb::{Capability, Service};
        let f = Fixture::new();
        let attrs = [
            ("temp1_input", "31900"),
            ("fan1_input", "1512"),
            ("fan2_input", "902"),
            ("fan3_input", "700"),
            ("fan6_input", "650"),
            ("fan8_input", "940"),
            ("fan9_input", "810"),
            ("fan10_input", "725"),
            ("fan11_input", "231"),
            ("pwm1", "60"),
            ("pwm1_enable", "2"),
        ];
        let mut chips = vec![];
        for (n, (pair, name)) in [
            ("3904:F001", "arctic_fan"),
            ("3904:F001", "arctic_fan"),
            ("1532:0F3C", "razer_pwm_pc_fan_controller"),
            ("0B05:1988", "rog_ryujin"),
            ("0B05:1AA2", "rog_ryujin"),
            ("1E71:3008", "z53"),
            ("1E71:300E", "kraken2023"),
            ("1E71:300C", "kraken2023elite"),
            ("0C70:F00E", "d5next"),
            ("0C70:F010", "farbwerk360"),
            ("1E71:3014", "kraken2023"),
            ("0B05:1AA3", "rog_ryujin"),
            ("1044:7A4D", "waterforce"),
            ("1044:7A46", "waterforce"),
            ("264A:2329", "thermaltakepsu"),
            ("264A:232C", "thermaltakepsu"),
        ]
        .into_iter()
        .enumerate()
        {
            chips.push(usb_fixture_chip(&f, n as u32, pair, name, &attrs));
        }
        let mut sampler = f.sampler();
        let mut service = Service::default();
        let first = sampler.sample();
        assert!(first.lhm_fan_channels.is_empty());
        assert!(first.kraken_x3("").is_empty());
        // The Razer driver itself is named razer_pwm_pc_fan_controller.
        assert!(first.readings.iter().all(|r| {
            r.sensor_type != "control" && !r.id.rsplit('/').next().unwrap().starts_with("pwm")
        }));
        show_usb(&mut service, first);
        assert_eq!(service.snapshot.len(), 12, "{:?}", service.snapshot);
        let fans: Vec<_> = service
            .snapshot
            .iter()
            .filter(|r| r.id() == "3904:F001")
            .map(|r| r.key)
            .collect();
        assert_eq!(fans.len(), 2);
        assert_ne!(fans[0], fans[1]);
        for row in service.snapshot.iter() {
            assert_eq!(row.capability, Capability::Kernel);
            let labels: Vec<_> = row.readings.iter().map(|r| r.label).collect();
            match row.usb {
                (0x3904, _) => assert_eq!(
                    labels,
                    [
                        "Fan 1", "Fan 2", "Fan 3", "Fan 6", "Fan 8", "Fan 9", "Fan 10"
                    ]
                ),
                (0x1532, _) => assert_eq!(labels, ["Fan 1", "Fan 2", "Fan 3", "Fan 6", "Fan 8"]),
                (0x0b05, 0x1988) => assert!(labels.contains(&"External fan 4")),
                (0x0b05, 0x1aa2) => assert!(labels.contains(&"Internal fan") && labels.len() == 3),
                (0x0c70, 0xf010) => assert_eq!(labels, ["Sensor 1"]),
                (0x264a, 0x2329) => assert!(labels.contains(&"PSU") && labels.contains(&"Fan") && labels.len() == 2),
                (0x1044, 0x7a4d) => {
                    assert_eq!(row.readings.iter().find(|r| r.label == "Fan").unwrap().value, 1512.);
                    assert_eq!(row.readings.iter().find(|r| r.label == "Pump").unwrap().value, 902.);
                    assert_eq!(row.readings.iter().find(|r| r.label == "Coolant").unwrap().value, 31.9);
                }
                _ => assert!(
                    labels.contains(&"Coolant") && labels.contains(&"Pump") && labels.len() == 3
                ),
            }
        }
        fs::remove_file(chips[0].join("device")).unwrap();
        show_usb(&mut service, sampler.sample());
        assert_eq!(service.snapshot.len(), 11);
        assert!(service.snapshot.iter().any(|r| r.key == fans[1]));
        let mut stale = sampler.sample();
        stale.is_cached_fallback = true;
        show_usb(&mut service, stale);
        assert!(service.snapshot.is_empty());
        for chip in chips {
            assert_eq!(fs::read_to_string(chip.join("pwm1")).unwrap(), "60\n");
            assert_eq!(fs::read_to_string(chip.join("pwm1_enable")).unwrap(), "2\n");
        }
    }
}
