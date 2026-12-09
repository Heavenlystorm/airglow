//! Threaded lighting, automation, and fan controller engine communicating with the Iced UI.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::watch;

use crate::automations::{self, Action, AutomationContext, AutomationRule, AutomationStatus};
use crate::autotune::{FanTune, FanTuneStage, FanTuneStatus, TuneChannelSpec, TuneInputs};
use crate::config::{
    AppConfig, AppSettings, AppearanceConfig, ColorOrder, ConfigStore, ConfigWriter, CurvePoint,
    DesignId, FanChannelMode, OverviewTileKind, Preset, SavedLook, SceneConfig, TempUnit,
    UpdateChannel, ZoneConfig, ZoneOverride, apply_migrated_data, default_curves, default_data_dir,
    import_preset_json,
};
use crate::cooling::{
    CoolingChannelSample, CoolingCurveMeta, CoolingRecorder, CoolingSampleInput,
    CoolingSessionSummary,
};
use crate::devices::{DiscoveredDevice, HidOutputManager};
use crate::effects::{
    self, EffectId, EffectScratch, Layer, LayerKind, LayerStack, SavedStudioEffect, SceneParams,
};
use crate::fans::{self, FanHysteresis};
use crate::geometry::{CANVAS_H, CANVAS_W, ZoneGeometry, ZoneLayout};
use crate::inputs::{AUDIO_BANDS, AudioAnalyzer, AudioFrame, InputContext, ScreenSampler};
use crate::ipc::{
    self, IpcCommandReply, IpcLightingMode, IpcPaletteOverride, IpcServerHandle,
};
use crate::lhm_control::{DEFAULT_DROP_FAILSAFE_DUTY, LhmFanController};
use crate::migrate;
use crate::openrgb::{OpenRgbClient, OpenRgbStatus};
use crate::sensors::{SensorPoller, SensorSnapshot};
use crate::system::{self, ConflictingApp};
use crate::updates::{self, UpdateStatus};

const ACTIVE_TICK_MS: u64 = 33; // ~30 FPS
const IDLE_TICK_MS: u64 = 250; // ~4 FPS when static
const HISTORY_LEN: usize = 300; // 10 minutes at 2s sensor poll cadence
const ACTIVITY_LOG_LEN: usize = 30;
const CROSSFADE_DURATION: Duration = Duration::from_millis(350);
const SLEEP_FADE_SECS: f32 = 120.0;
const HW_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// The sensor worker reports every 0.8-2 s. Past this with no report it is dead or stuck, and its
/// last temperatures must not keep driving the fans.
const SENSOR_STALE_AFTER: Duration = Duration::from_secs(8);
const HW_RESCAN_HEALTHY_INTERVAL: Duration = Duration::from_secs(60);
const HW_RESCAN_RETRY_INTERVAL: Duration = Duration::from_secs(10);
const HW_FAN_RPM_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Auto-tune channel id standing for every NZXT hub fan (they share one duty).
const TUNE_HUB_ID: &str = "hub";
/// Name of the fan curve the auto-tune proposes.
pub const TUNED_CURVE: &str = "tuned";
const CONFLICT_SCAN_INTERVAL_OPEN: Duration = Duration::from_secs(30);
const CONFLICT_SCAN_INTERVAL_HIDDEN: Duration = Duration::from_secs(60);
const IDENTIFY_SECS: f32 = 6.0;

/// `AIRGLOW_NO_HARDWARE=1` turns off every hardware write (HID LEDs, HID fan duty, OpenRGB,
/// LibreHardwareMonitor fan targets) and also disables the localhost IPC HTTP server
/// (`127.0.0.1:17421`) while keeping read-only telemetry. Used for UI previews and screenshots
/// alongside a running Airglow without device or port contention.
pub fn hardware_output_disabled() -> bool {
    std::env::var_os("AIRGLOW_NO_HARDWARE").is_some_and(|v| !v.is_empty() && v != "0")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub time_hm: String,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct ZoneFrame {
    pub zone_id: String,
    pub zone_name: String,
    pub enabled: bool,
    pub layout: ZoneLayout,
    pub canvas_pos: Arc<Vec<[f32; 2]>>,
    pub fan_rings: Arc<Vec<([f32; 2], f32)>>,
    pub colors: Vec<[u8; 3]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialInfo {
    pub preset_id: String,
    pub preset_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LhmChannelStatus {
    pub id: String,
    pub name: String,
    pub hardware: String,
    pub rpm: Option<u16>,
    pub duty: Option<f32>,
    pub is_pump: bool,
    pub mode: FanChannelMode,
    pub target_duty: Option<u8>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub config: Arc<AppConfig>,
    pub effective_scene: Arc<SceneConfig>,
    pub effective_curve: String,
    pub trial: Option<TrialInfo>,
    pub automation_status: AutomationStatus,
    pub identify_zone: Option<String>,
    pub frames: Arc<Vec<ZoneFrame>>,
    pub studio_preview_frames: Arc<Vec<ZoneFrame>>,
    pub average_rgb: [u8; 3],
    pub sensors: Arc<SensorSnapshot>,
    pub cpu_temp_history: Arc<Vec<f32>>,
    pub gpu_temp_history: Arc<Vec<f32>>,
    pub ssd_temp_history: Arc<Vec<f32>>,
    pub net_down_history: Arc<Vec<f32>>,
    pub cpu_power_history: Arc<Vec<f32>>,
    pub gpu_power_history: Arc<Vec<f32>>,
    /// CPU and GPU load (%) over the same window as the other histories.
    pub cpu_load_history: Arc<Vec<f32>>,
    pub gpu_load_history: Arc<Vec<f32>>,
    pub gpu_hotspot_history: Arc<Vec<f32>>,
    pub cost_history: Arc<Vec<f32>>,
    pub fan_temp: Option<f32>,
    pub fan_target: f32,
    pub fan_duty: u8,
    pub fan_rpms: Vec<(String, u16)>,
    pub lhm_channels: Arc<Vec<LhmChannelStatus>>,
    /// Fan auto-tune progress and result (stage `Idle` when no run exists).
    pub fan_tune: Arc<FanTuneStatus>,
    pub lhm_auth_configured: bool,
    pub conflicts: Arc<Vec<ConflictingApp>>,
    pub idle_secs: u64,
    pub workstation_locked: bool,
    pub studio_test_beat: bool,
    pub studio_paused: bool,
    pub studio_speed_mult: f32,
    pub audio_frame: AudioFrame,
    pub audio_bands: [f32; AUDIO_BANDS],
    pub audio_bass: f32,
    pub cpu_temp_peak: f32,
    pub gpu_temp_peak: f32,
    pub power_peak_w: f32,
    pub sleep_timer_remaining_s: Option<u32>,
    pub activity_log: Arc<Vec<ActivityEvent>>,
    pub cooling_recording: bool,
    pub cooling_sample_count: usize,
    pub cooling_session_count: usize,
    pub cooling_sessions: Arc<Vec<CoolingSessionSummary>>,
    pub last_notice: Option<String>,
    pub loaded_from_corrupt_config: bool,
    pub update_status: UpdateStatus,
    pub hid_devices: Arc<Vec<DiscoveredDevice>>,
    pub openrgb: OpenRgbStatus,
    pub ipc_mode: IpcLightingMode,
    pub fps: f32,
    pub tick_count: u64,
    pub effect_elapsed: f32,
    pub zone_effect_elapsed: Arc<HashMap<String, f32>>,
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    SetPower(bool),
    SetBrightness(u8),
    SetEffect(EffectId),
    SeekEffect(f32),
    SeekZoneEffect {
        zone_id: String,
        elapsed_s: f32,
    },
    SetParams(SceneParams),
    ApplyHarmony(usize),
    SetZoneOverride {
        zone_id: String,
        override_cfg: ZoneOverride,
    },
    ClearZoneOverride(String),
    ClearAllZoneOverrides,
    SetStudioStack(LayerStack),
    AddStudioLayer(LayerKind),
    RemoveStudioLayer(u64),
    MoveStudioLayer { id: u64, up: bool },
    UpdateStudioLayer(Layer),
    StudioSurpriseMe,
    SaveStudioEffect(String),
    ApplyStudioEffect(String),
    DuplicateStudioEffect(String),
    DeleteStudioEffect(String),
    SetStudioTestBeat(bool),
    SetStudioPaused(bool),
    SetStudioSpeedMult(f32),
    SetStudioPreviewActive(bool),
    SetUiLivePreview(bool),
    ApplyPreset(String),
    TryPreset(String),
    KeepTrial,
    RevertTrial,
    SaveCurrentPreset(String),
    DeletePreset(String),
    ImportPresetJson(String),
    SelectFanCurve(String),
    UpdateFanCurve { name: String, points: Vec<CurvePoint> },
    ResetFanCurve(String),
    SetFanChannelMode {
        channel_id: String,
        mode: FanChannelMode,
    },
    SetFanHysteresis(f32),
    StartSleepTimer(u16),
    CancelSleepTimer,
    StartCoolingRecording,
    StopCoolingRecording,
    ExportCoolingCsv,
    /// Starts a fan auto-tune run (RPM sweep, then thermal steps under the user's load).
    StartFanTune,
    CancelFanTune,
    /// Skips load detection and starts the thermal stage now.
    FanTuneStartLoadNow,
    /// Saves the tune result as the "tuned" curve and makes it active.
    ApplyFanTune,
    /// Clears a finished or stopped run from the Fans page.
    DismissFanTune,
    UpdateSettings(AppSettings),
    UpdateAppearance(AppearanceConfig),
    UpdateWindowState(crate::config::WindowState),
    SaveLook(String),
    ApplyLook(String),
    DeleteLook(String),
    SetDesign(DesignId),
    SetTempUnit(TempUnit),
    SetStartWithWindows(bool),
    ToggleZone(String),
    IdentifyZone(String),
    UpdateZone(ZoneConfig),
    UpdateZoneLayout { zone_id: String, x: f32, y: f32 },
    CycleZoneColorOrder(String),
    AddAutomation(AutomationRule),
    UpdateAutomation(AutomationRule),
    ToggleAutomation(String),
    DeleteAutomation(String),
    MoveAutomation { id: String, up: bool },
    SetAutomationsPaused(bool),
    CloseConflictingApp(String),
    ImportPythonSettings,
    ExportDiagnostics,
    ExportRigBundle,
    ImportRigBundle(String),
    OpenUrl(String),
    OpenConfigFolder,
    CheckForUpdates,
    DownloadAndStageUpdate,
    ApplyStagedUpdateAndRestart,
    SetUpdateChannel(UpdateChannel),
    SetAutoCheckUpdates(bool),
    SetFullscreenFillWidth(bool),
    SetUiScalePct(u16),
    AddOverviewTile(OverviewTileKind),
    RemoveOverviewTile(String),
    MoveOverviewTile { id: String, delta: isize },
    ReorderOverviewTile { id: String, to_index: usize },
    ResizeOverviewTile { id: String, span: u8, rows: u8 },
    CycleOverviewTileSpan(String),
    ToggleOverviewTileTall(String),
    CycleOverviewTileStyle(String),
    ResetActiveWorkspace,
    SwitchWorkspace(String),
    CreateWorkspace { name: String, template_id: Option<String> },
    RenameWorkspace { id: String, name: String },
    DeleteWorkspace(String),
    ClearNotice,
    RescanHardware,
    SetIpcEnabled(bool),
    IpcApplyPreset {
        name: String,
        reply: mpsc::Sender<IpcCommandReply>,
    },
    IpcApplyPalette {
        palette: IpcPaletteOverride,
        reply: mpsc::Sender<IpcCommandReply>,
    },
    IpcSetMode {
        mode: IpcLightingMode,
        reply: mpsc::Sender<IpcCommandReply>,
    },
    Shutdown,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct IpcRuntimeState {
    mode: IpcLightingMode,
    palette_override: Option<IpcPaletteOverride>,
}

impl IpcRuntimeState {
    fn clear_overrides(&mut self) {
        self.mode = IpcLightingMode::Normal;
        self.palette_override = None;
    }
}

struct TrialState {
    info: TrialInfo,
    before_scene: SceneConfig,
    before_curve: String,
    before_preset: Option<String>,
}

/// Smooth per-LED cubic-smoothstep RGB crossfader (350ms default) for seamless visual
/// and hardware transitions whenever the active scene, effect, harmony, or power state changes.
pub struct RgbCrossfader {
    prev_colors: Vec<Vec<[u8; 3]>>,
    from_colors: Vec<Vec<[u8; 3]>>,
    started_at: Option<Instant>,
    duration: Duration,
}

impl RgbCrossfader {
    pub fn new(duration: Duration) -> Self {
        Self {
            prev_colors: Vec::new(),
            from_colors: Vec::new(),
            started_at: None,
            duration,
        }
    }

    pub fn trigger(&mut self, now: Instant) {
        if !self.prev_colors.is_empty() {
            copy_zone_colors_into(&self.prev_colors, &mut self.from_colors);
            self.started_at = Some(now);
        }
    }

    /// Snapshots `frames` directly as the crossfade origin without needing per-tick `prev_colors`
    /// copies during steady-state rendering.
    fn trigger_from_frames(&mut self, frames: &[ZoneFrame], now: Instant) {
        if !frames.is_empty() {
            copy_frame_colors_into(frames, &mut self.from_colors);
            self.started_at = Some(now);
        }
    }

    pub fn is_active(&self, now: Instant) -> bool {
        self.started_at
            .is_some_and(|start| now.saturating_duration_since(start) < self.duration)
    }

    fn has_pending(&self) -> bool {
        self.started_at.is_some()
    }

    /// Blends `frames` in place when a crossfade is active, without copying into `prev_colors`.
    /// Used by `run_engine` where `FramePool::active_slice()` already holds the latest output frame.
    fn apply_in_place(&mut self, frames: &mut [ZoneFrame], now: Instant) -> bool {
        let Some(start) = self.started_at else {
            return false;
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        let total = self.duration.as_secs_f32().max(1e-4);
        let u = (elapsed / total).clamp(0.0, 1.0);
        if u < 1.0 {
            // Cubic smoothstep for an organic ease-in-out glide, using 16-bit fixed-point lerp
            // to avoid per-channel float roundf libcalls.
            let k = u * u * (3.0 - 2.0 * u);
            let w = (k * 65536.0 + 0.5) as u32;
            let inv_w = 65536u32.saturating_sub(w);
            for (zi, frame) in frames.iter_mut().enumerate() {
                if let Some(from_zone) = self.from_colors.get(zi)
                    && from_zone.len() == frame.colors.len()
                {
                    for (dst, &src) in frame.colors.iter_mut().zip(from_zone.iter()) {
                        dst[0] = ((src[0] as u32 * inv_w + dst[0] as u32 * w + 32768) >> 16) as u8;
                        dst[1] = ((src[1] as u32 * inv_w + dst[1] as u32 * w + 32768) >> 16) as u8;
                        dst[2] = ((src[2] as u32 * inv_w + dst[2] as u32 * w + 32768) >> 16) as u8;
                    }
                }
            }
            true
        } else {
            self.started_at = None;
            false
        }
    }

    /// Blends `frames` in place if a crossfade is running, records the blended output as the
    /// latest frame, and returns `true` while the crossfade is still in progress.
    pub fn apply(&mut self, frames: &mut [ZoneFrame], now: Instant) -> bool {
        let active = self.apply_in_place(frames, now);
        copy_frame_colors_into(frames, &mut self.prev_colors);
        active
    }
}

/// Sunset / Sleep timer that dims lights smoothly over the final 2 minutes before powering off.
#[derive(Debug, Clone, Copy)]
pub struct SleepTimer {
    ends_at: Instant,
    fade_secs: f32,
}

impl SleepTimer {
    pub fn start(now: Instant, minutes: u16) -> Self {
        let total_secs = (minutes.max(1) as u64) * 60;
        let fade_secs = (total_secs as f32).min(SLEEP_FADE_SECS);
        Self {
            ends_at: now + Duration::from_secs(total_secs),
            fade_secs,
        }
    }

    pub fn remaining_secs(&self, now: Instant) -> u32 {
        if now >= self.ends_at {
            0
        } else {
            let rem = self.ends_at.saturating_duration_since(now).as_secs_f32();
            rem.ceil().max(0.0) as u32
        }
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now >= self.ends_at
    }

    /// Returns a brightness multiplier in `0.0..=1.0`, staying at `1.0` until the final
    /// `fade_secs` (up to 120s), then smoothly dimming to `0.0`.
    pub fn brightness_scale(&self, now: Instant) -> f32 {
        if now >= self.ends_at {
            return 0.0;
        }
        let rem = self.ends_at.saturating_duration_since(now).as_secs_f32();
        if rem >= self.fade_secs || self.fade_secs <= 0.0 {
            1.0
        } else {
            let u = (rem / self.fade_secs).clamp(0.0, 1.0);
            // Smoothstep sunset ramp
            u * u * (3.0 - 2.0 * u)
        }
    }
}

struct TrackedActivityLog {
    buf: VecDeque<ActivityEvent>,
    arc: Arc<Vec<ActivityEvent>>,
    dirty: bool,
}

impl TrackedActivityLog {
    fn new() -> Self {
        Self {
            buf: VecDeque::with_capacity(ACTIVITY_LOG_LEN),
            arc: Arc::new(Vec::new()),
            dirty: false,
        }
    }

    fn push(&mut self, kind: &str, text: impl Into<String>) {
        let (h, m, _) = automations::local_time_hm_wday();
        push_activity_at(&mut self.buf, format!("{h:02}:{m:02}"), kind, text);
        self.dirty = true;
    }

    fn snapshot_arc(&mut self) -> &Arc<Vec<ActivityEvent>> {
        if self.dirty {
            self.arc = Arc::new(self.buf.iter().cloned().collect());
            self.dirty = false;
        }
        &self.arc
    }
}

fn push_activity(log: &mut TrackedActivityLog, kind: &str, text: impl Into<String>) {
    log.push(kind, text);
}

fn push_activity_at(
    log: &mut VecDeque<ActivityEvent>,
    time_hm: String,
    kind: &str,
    text: impl Into<String>,
) {
    if log.len() >= ACTIVITY_LOG_LEN {
        log.pop_front();
    }
    log.push_back(ActivityEvent {
        time_hm,
        kind: kind.to_string(),
        text: text.into(),
    });
}

fn frames_colors_equal(prev: &[Vec<[u8; 3]>], frames: &[ZoneFrame]) -> bool {
    prev.len() == frames.len()
        && prev
            .iter()
            .zip(frames.iter())
            .all(|(p, f)| p.as_slice() == f.colors.as_slice())
}

#[cfg(test)]
fn zone_colors_equal(a: &[Vec<[u8; 3]>], b: &[Vec<[u8; 3]>]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.as_slice() == y.as_slice())
}

fn copy_frame_colors_into(frames: &[ZoneFrame], dst: &mut Vec<Vec<[u8; 3]>>) {
    if dst.len() != frames.len() {
        dst.resize_with(frames.len(), Vec::new);
    }
    for (slot, frame) in dst.iter_mut().zip(frames.iter()) {
        slot.clear();
        slot.extend_from_slice(&frame.colors);
    }
}

fn copy_zone_colors_into(src: &[Vec<[u8; 3]>], dst: &mut Vec<Vec<[u8; 3]>>) {
    if dst.len() != src.len() {
        dst.resize_with(src.len(), Vec::new);
    }
    for (slot, colors) in dst.iter_mut().zip(src.iter()) {
        slot.clear();
        slot.extend_from_slice(colors);
    }
}

fn conflict_scan_interval(ui_active: bool) -> Duration {
    if ui_active {
        CONFLICT_SCAN_INTERVAL_OPEN
    } else {
        CONFLICT_SCAN_INTERVAL_HIDDEN
    }
}

fn hw_rescan_interval(
    hid_needs_fast_rescan: bool,
    openrgb_enabled: bool,
    openrgb_connected: bool,
) -> Duration {
    if !hid_needs_fast_rescan && (!openrgb_enabled || openrgb_connected) {
        HW_RESCAN_HEALTHY_INTERVAL
    } else {
        HW_RESCAN_RETRY_INTERVAL
    }
}

/// Caps early command wake-ups so rapid slider drags cannot exceed `ACTIVE_TICK_MS` (30 FPS),
/// while waking immediately whenever at least one active frame interval has elapsed (e.g. idle).
fn capped_command_deadline(next_tick_deadline: Instant, last_frame_time: Instant) -> Instant {
    next_tick_deadline.min(last_frame_time + Duration::from_millis(ACTIVE_TICK_MS))
}

struct SensorWorkerReport {
    sensors: Arc<SensorSnapshot>,
    exes: Option<HashSet<String>>,
    conflicts: Option<Vec<ConflictingApp>>,
    lhm_errors: HashMap<String, String>,
}

#[derive(Clone)]
struct WorkerSharedConfig {
    lhm_url: String,
    demo_mode: bool,
    lhm_auth: Option<String>,
    lhm_targets: BTreeMap<String, u8>,
    fan_failsafe_duty: u8,
    watched_exes_lower: Vec<String>,
    ui_active: bool,
    force_conflict_scan_gen: u64,
    lhm_reset_gen: u64,
    stop: bool,
}

struct HwDesiredState {
    frames: Option<Arc<Vec<ZoneFrame>>>,
    zone_orders: Vec<ColorOrder>,
    zone_ids: Vec<String>,
    zone_meta_gen: u64,
    frame_gen: u64,
    fan_duty: Option<u8>,
    openrgb_enabled: bool,
    openrgb_host: String,
    openrgb_port: u16,
    openrgb_cfg_gen: u64,
    rescan_gen: u64,
    shutdown: bool,
}

/// Tells the hardware worker to shut down (blackout + fan handover) when the engine thread
/// exits for any reason, including a panic, so hub fans are never left on a frozen duty.
struct HwShutdownGuard(Arc<(Mutex<HwDesiredState>, Condvar)>);

impl Drop for HwShutdownGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.shutdown = true;
        cvar.notify_all();
    }
}

struct HwStatusReport {
    hid_devices: Vec<DiscoveredDevice>,
    openrgb: OpenRgbStatus,
    fan_rpms: Vec<(String, u16)>,
    scan_gen: u64,
    rpm_gen: u64,
}

struct EngineAliveGuard(Arc<AtomicBool>);

impl Drop for EngineAliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct EngineHandle {
    tx: mpsc::Sender<EngineCommand>,
    pub rx: watch::Receiver<EngineSnapshot>,
    alive: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl EngineHandle {
    pub fn start() -> Self {
        let store = ConfigStore::new(default_data_dir());
        let (outcome, _auto_migrated) = store.load_or_migrate_with_report();
        let config = outcome.config;
        let loaded_from_corrupt = outcome.loaded_from_corrupt;
        let initial_notice = outcome.notice;
        let initial_geoms: Vec<ZoneGeometry> =
            config.zones.iter().map(ZoneGeometry::from_layout).collect();
        let initial = build_initial_snapshot_with_geoms(
            &config,
            &initial_geoms,
            false,
            initial_notice.clone(),
            loaded_from_corrupt,
        );

        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let ipc_ctx = Some((cmd_tx.clone(), watch_rx.clone()));

        let join = thread::Builder::new()
            .name("airglow-engine".to_string())
            .spawn(move || {
                run_engine_inner(
                    store,
                    config,
                    None,
                    initial_notice,
                    loaded_from_corrupt,
                    cmd_rx,
                    watch_tx,
                    alive_for_thread,
                    ipc_ctx,
                    Some(initial_geoms),
                    true,
                )
            })
            .expect("spawn engine thread");

        Self {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(join),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<EngineSnapshot> {
        self.rx.clone()
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn send(&self, cmd: EngineCommand) -> Result<(), String> {
        if !self.is_alive() {
            return Err("Airglow engine thread is no longer running".to_string());
        }
        self.tx
            .send(cmd)
            .map_err(|_| "Airglow engine thread disconnected".to_string())
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(EngineCommand::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
        self.alive.store(false, Ordering::SeqCst);
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
fn build_initial_snapshot(
    config: &AppConfig,
    lhm_auth_configured: bool,
    last_notice: Option<String>,
    loaded_from_corrupt_config: bool,
) -> EngineSnapshot {
    let geoms: Vec<ZoneGeometry> = config.zones.iter().map(ZoneGeometry::from_layout).collect();
    build_initial_snapshot_with_geoms(
        config,
        &geoms,
        lhm_auth_configured,
        last_notice,
        loaded_from_corrupt_config,
    )
}

fn build_initial_snapshot_with_geoms(
    config: &AppConfig,
    geoms: &[ZoneGeometry],
    lhm_auth_configured: bool,
    last_notice: Option<String>,
    loaded_from_corrupt_config: bool,
) -> EngineSnapshot {
    let empty_sensors = SensorSnapshot::default();
    let frames = render_all_frames_cached(
        &config.zones,
        geoms,
        &config.scene,
        0.0,
        &empty_sensors,
        &InputContext::empty(),
        None,
    );
    let average_rgb = avg_rgb(&frames);
    EngineSnapshot {
        config: Arc::new(config.clone()),
        effective_scene: Arc::new(config.scene.clone()),
        effective_curve: config.active_curve.clone(),
        trial: None,
        automation_status: AutomationStatus {
            paused: config.automations_paused,
            ..AutomationStatus::default()
        },
        identify_zone: None,
        average_rgb,
        frames: Arc::new(frames),
        studio_preview_frames: Arc::new(Vec::new()),
        sensors: Arc::new(empty_sensors),
        cpu_temp_history: Arc::new(Vec::new()),
        gpu_temp_history: Arc::new(Vec::new()),
        ssd_temp_history: Arc::new(Vec::new()),
        net_down_history: Arc::new(Vec::new()),
        cpu_power_history: Arc::new(Vec::new()),
        gpu_power_history: Arc::new(Vec::new()),
        cpu_load_history: Arc::new(Vec::new()),
        gpu_load_history: Arc::new(Vec::new()),
        gpu_hotspot_history: Arc::new(Vec::new()),
        cost_history: Arc::new(Vec::new()),
        fan_temp: None,
        fan_target: config.settings.fan_failsafe_duty as f32,
        fan_duty: config.settings.fan_failsafe_duty,
        fan_rpms: Vec::new(),
        lhm_channels: Arc::new(Vec::new()),
        fan_tune: Arc::new(FanTuneStatus::default()),
        lhm_auth_configured,
        conflicts: Arc::new(Vec::new()),
        idle_secs: 0,
        workstation_locked: false,
        studio_test_beat: false,
        studio_paused: false,
        studio_speed_mult: 1.0,
        audio_frame: AudioFrame::default(),
        audio_bands: [0.0; AUDIO_BANDS],
        audio_bass: 0.0,
        cpu_temp_peak: 0.0,
        gpu_temp_peak: 0.0,
        power_peak_w: 0.0,
        sleep_timer_remaining_s: None,
        activity_log: Arc::new(Vec::new()),
        cooling_recording: false,
        cooling_sample_count: 0,
        cooling_session_count: 0,
        cooling_sessions: Arc::new(Vec::new()),
        last_notice,
        loaded_from_corrupt_config,
        update_status: UpdateStatus::Idle,
        hid_devices: Arc::new(Vec::new()),
        openrgb: OpenRgbStatus {
            connected: false,
            controller_count: 0,
            message: "Scanning…".to_string(),
            controllers: Vec::new(),
        },
        ipc_mode: IpcLightingMode::Normal,
        fps: 0.0,
        tick_count: 0,
        effect_elapsed: 0.0,
        zone_effect_elapsed: Arc::new(HashMap::new()),
    }
}

#[cfg(test)]
pub(crate) fn build_initial_snapshot_for_test(config: &AppConfig) -> EngineSnapshot {
    build_initial_snapshot(config, false, None, false)
}

fn scene_needs_inputs(zones: &[ZoneConfig], scene: &SceneConfig) -> (bool, u8, bool) {
    if !scene.on || scene.brightness == 0 {
        return (false, 1, false);
    }
    let any_default_zone = zones
        .iter()
        .any(|z| z.enabled && !scene.zone_overrides.contains_key(&z.id));
    let mut need_screen = any_default_zone && scene.effect.needs_screen();
    let mut display = scene.params.display;
    let mut need_audio = any_default_zone
        && (scene.effect.needs_audio()
            || (scene.effect == EffectId::Studio && scene.studio_stack.uses_audio()));

    for (zid, ov) in &scene.zone_overrides {
        if !zones.iter().any(|z| z.enabled && z.id == *zid) {
            continue;
        }
        if ov.effect.needs_screen() {
            need_screen = true;
            display = ov.params.display;
        }
        if ov.effect.needs_audio() {
            need_audio = true;
        }
        if ov.effect == EffectId::Studio {
            let stack = ov.studio_stack.as_ref().unwrap_or(&scene.studio_stack);
            if stack.uses_audio() {
                need_audio = true;
            }
        }
    }
    (need_screen, display, need_audio)
}

#[allow(dead_code)]
fn scene_is_animated(scene: &SceneConfig) -> bool {
    if !scene.on || scene.brightness == 0 {
        return false;
    }
    if scene.effect.is_animated() {
        return true;
    }
    scene
        .zone_overrides
        .values()
        .any(|ov| ov.effect.is_animated())
}

fn effect_needs_fast_tick(effect: EffectId, params: &SceneParams, sensors: &SensorSnapshot) -> bool {
    match effect {
        EffectId::Solid | EffectId::Off => false,
        // Temperature is static between 2s sensor ticks unless it is above hot_temp and pulsing.
        EffectId::Temperature => {
            let lo = params.cool_temp as f32;
            let hi = (params.hot_temp as f32).max(lo + 1.0);
            fans::source_temp(sensors, params.temp_source).is_some_and(|v| v >= hi)
        }
        _ => effect.is_animated(),
    }
}

fn scene_needs_fast_tick(zones: &[ZoneConfig], scene: &SceneConfig, sensors: &SensorSnapshot) -> bool {
    if !scene.on || scene.brightness == 0 {
        return false;
    }
    let any_default_zone = zones
        .iter()
        .any(|z| z.enabled && !scene.zone_overrides.contains_key(&z.id));
    if any_default_zone && effect_needs_fast_tick(scene.effect, &scene.params, sensors) {
        return true;
    }
    for (zid, ov) in &scene.zone_overrides {
        if zones.iter().any(|z| z.enabled && z.id == *zid)
            && effect_needs_fast_tick(ov.effect, &ov.params, sensors)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
fn render_all_frames(
    zones: &[ZoneConfig],
    scene: &SceneConfig,
    t: f32,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    identify_zone: Option<&str>,
) -> Vec<ZoneFrame> {
    let geoms: Vec<ZoneGeometry> = zones.iter().map(ZoneGeometry::from_layout).collect();
    render_all_frames_cached(zones, &geoms, scene, t, sensors, inputs, identify_zone)
}

#[allow(clippy::too_many_arguments)]
fn render_zone_frame_colors_into(
    z: &ZoneConfig,
    geom: &ZoneGeometry,
    scene: &SceneConfig,
    render_t: f64,
    uptime_t: f64,
    anim_time: f64,
    zone_effect_elapsed: &HashMap<String, f64>,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    identify_zone: Option<&str>,
    scratch: &mut EffectScratch,
    out: &mut Vec<[u8; 3]>,
) {
    if identify_zone == Some(z.id.as_str()) {
        // Pure red, green, blue, then white, ~0.7 s each: a zone whose real colours don't
        // follow this sequence has the wrong colour order (or is mapped to the wrong header).
        let step = (uptime_t * 1.4).floor().rem_euclid(4.0) as usize;
        let colour = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]][step];
        out.clear();
        out.resize(geom.len(), colour);
    } else if z.enabled {
        if let Some(ov) = scene.zone_overrides.get(&z.id) {
            let stack = ov.studio_stack.as_ref().unwrap_or(&scene.studio_stack);
            let zone_t = if ov.effect == EffectId::Studio {
                anim_time
            } else if ov.effect.is_journey() {
                zone_effect_elapsed.get(&z.id).copied().unwrap_or(0.0)
            } else {
                uptime_t
            };
            effects::render_effect_into(
                ov.effect,
                &ov.params,
                stack,
                geom,
                zone_t,
                scene.brightness,
                scene.on,
                sensors,
                inputs,
                scratch,
                out,
            );
        } else {
            effects::render_effect_into(
                scene.effect,
                &scene.params,
                &scene.studio_stack,
                geom,
                render_t,
                scene.brightness,
                scene.on,
                sensors,
                inputs,
                scratch,
                out,
            );
        }
    } else {
        out.clear();
        out.resize(geom.len(), [0, 0, 0]);
    }
}

fn rebuild_zone_frame_shells(zones: &[ZoneConfig], geoms: &[ZoneGeometry]) -> Vec<ZoneFrame> {
    zones
        .iter()
        .zip(geoms.iter())
        .map(|(z, geom)| ZoneFrame {
            zone_id: geom.zone_id.clone(),
            zone_name: geom.zone_name.clone(),
            enabled: z.enabled,
            layout: z.layout.clone(),
            canvas_pos: Arc::clone(&geom.canvas_pos),
            fan_rings: Arc::clone(&geom.fan_rings),
            colors: Vec::with_capacity(geom.len()),
        })
        .collect()
}

/// Renders updated LED RGB colors directly into persistent `ZoneFrame` shells and their existing
/// `colors` buffers without cloning `zone_id`, `zone_name`, `ZoneLayout`, or per-zone `Vec`s at 30 FPS.
#[allow(clippy::too_many_arguments)]
fn render_all_frames_into_with_clocks(
    zones: &[ZoneConfig],
    geoms: &[ZoneGeometry],
    scene: &SceneConfig,
    render_t: f64,
    uptime_t: f64,
    anim_time: f64,
    zone_effect_elapsed: &HashMap<String, f64>,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    identify_zone: Option<&str>,
    scratch: &mut EffectScratch,
    out: &mut Vec<ZoneFrame>,
) {
    if out.len() != zones.len() {
        *out = rebuild_zone_frame_shells(zones, geoms);
    }
    for ((z, geom), frame) in zones.iter().zip(geoms.iter()).zip(out.iter_mut()) {
        frame.enabled = z.enabled;
        if !Arc::ptr_eq(&frame.canvas_pos, &geom.canvas_pos) {
            frame.layout = z.layout.clone();
            frame.canvas_pos = Arc::clone(&geom.canvas_pos);
            frame.fan_rings = Arc::clone(&geom.fan_rings);
        }
        render_zone_frame_colors_into(
            z,
            geom,
            scene,
            render_t,
            uptime_t,
            anim_time,
            zone_effect_elapsed,
            sensors,
            inputs,
            identify_zone,
            scratch,
            &mut frame.colors,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_all_frames_into(
    zones: &[ZoneConfig],
    geoms: &[ZoneGeometry],
    scene: &SceneConfig,
    t: f32,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    identify_zone: Option<&str>,
    out: &mut Vec<ZoneFrame>,
) {
    let mut scratch = EffectScratch::new();
    let empty_zone_clocks = HashMap::new();
    let tf = t as f64;
    render_all_frames_into_with_clocks(
        zones,
        geoms,
        scene,
        tf,
        tf,
        tf,
        &empty_zone_clocks,
        sensors,
        inputs,
        identify_zone,
        &mut scratch,
        out,
    );
}

fn render_all_frames_cached(
    zones: &[ZoneConfig],
    geoms: &[ZoneGeometry],
    scene: &SceneConfig,
    t: f32,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    identify_zone: Option<&str>,
) -> Vec<ZoneFrame> {
    let mut frames = rebuild_zone_frame_shells(zones, geoms);
    render_all_frames_into(
        zones,
        geoms,
        scene,
        t,
        sensors,
        inputs,
        identify_zone,
        &mut frames,
    );
    frames
}

/// Evaluates the Studio `LayerStack` across all configured rig zones into pre-allocated
/// `ZoneFrame` shells without reallocating per-zone color or scratch buffers.
#[allow(clippy::too_many_arguments)]
fn render_studio_preview_frames_into(
    zones: &[ZoneConfig],
    geoms: &[ZoneGeometry],
    stack: &LayerStack,
    t: f64,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    scratch: &mut EffectScratch,
    out: &mut Vec<ZoneFrame>,
) {
    if out.len() != zones.len() {
        *out = rebuild_zone_frame_shells(zones, geoms);
    }
    let default_params = SceneParams::default();
    for ((z, geom), frame) in zones.iter().zip(geoms.iter()).zip(out.iter_mut()) {
        frame.enabled = z.enabled;
        if !Arc::ptr_eq(&frame.canvas_pos, &geom.canvas_pos) {
            frame.layout = z.layout.clone();
            frame.canvas_pos = Arc::clone(&geom.canvas_pos);
            frame.fan_rings = Arc::clone(&geom.fan_rings);
        }
        if z.enabled {
            effects::render_effect_into(
                EffectId::Studio,
                &default_params,
                stack,
                geom,
                t,
                100,
                true,
                sensors,
                inputs,
                scratch,
                &mut frame.colors,
            );
        } else {
            frame.colors.clear();
            frame.colors.resize(geom.len(), [0, 0, 0]);
        }
    }
}

/// Evaluates the Studio `LayerStack` across all configured rig zones at full brightness for
/// real-rig live preview on the Studio tab (without altering live hardware lighting output).
pub fn render_studio_preview_frames(
    zones: &[ZoneConfig],
    geoms: &[ZoneGeometry],
    stack: &LayerStack,
    t: f32,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
) -> Vec<ZoneFrame> {
    let mut frames = rebuild_zone_frame_shells(zones, geoms);
    let mut scratch = EffectScratch::new();
    render_studio_preview_frames_into(
        zones,
        geoms,
        stack,
        t as f64,
        sensors,
        inputs,
        &mut scratch,
        &mut frames,
    );
    frames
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

fn push_ring(buf: &mut VecDeque<f32>, val: f32) {
    if buf.len() >= HISTORY_LEN {
        buf.pop_front();
    }
    buf.push_back(val);
}

/// Splits zone ids shaped `openrgb:<controller-slug>:<location>/z<N>` into
/// `(controller slug, zone number, zone index)`, ordered so a controller's zones come out in
/// the order OpenRGB lists them.
fn openrgb_zone_routes(zone_ids: &[String]) -> Vec<(String, u32, usize)> {
    let mut out: Vec<(String, u32, usize)> = zone_ids
        .iter()
        .enumerate()
        .filter_map(|(zi, id)| {
            let rest = id.strip_prefix("openrgb:")?;
            let slug = rest.split(':').next().filter(|s| !s.is_empty())?;
            let n = id.rsplit_once("/z")?.1.parse::<u32>().ok()?;
            Some((slug.to_string(), n, zi))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    out
}

fn build_openrgb_controller_routes(
    zone_ids: &[String],
    controller_slugs: &[String],
) -> (bool, Vec<(usize, Vec<usize>)>) {
    let has_openrgb = zone_ids.iter().any(|id| id.starts_with("openrgb:"));
    if !has_openrgb || controller_slugs.is_empty() {
        return (has_openrgb, Vec::new());
    }
    let parsed = openrgb_zone_routes(zone_ids);
    let mut routes = Vec::new();
    for (ctrl_slot, slug) in controller_slugs.iter().enumerate() {
        let mut zones = Vec::new();
        for (route_slug, _n, zi) in &parsed {
            if route_slug == slug {
                zones.push(*zi);
            }
        }
        if !zones.is_empty() {
            routes.push((ctrl_slot, zones));
        }
    }
    (true, routes)
}

fn cycle_order(cur: ColorOrder) -> ColorOrder {
    match cur {
        ColorOrder::Rgb => ColorOrder::Rbg,
        ColorOrder::Rbg => ColorOrder::Grb,
        ColorOrder::Grb => ColorOrder::Gbr,
        ColorOrder::Gbr => ColorOrder::Bgr,
        ColorOrder::Bgr => ColorOrder::Brg,
        ColorOrder::Brg => ColorOrder::Rgb,
    }
}

fn slugify(name: &str, fallback: &str) -> String {
    let s: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

fn blend_mid_rgb(a: [u8; 3], b: [u8; 3]) -> [u8; 3] {
    [
        ((a[0] as u16 + b[0] as u16) / 2) as u8,
        ((a[1] as u16 + b[1] as u16) / 2) as u8,
        ((a[2] as u16 + b[2] as u16) / 2) as u8,
    ]
}

fn compute_effective(
    config: &AppConfig,
    status: &AutomationStatus,
    locked: bool,
    ipc_state: &IpcRuntimeState,
) -> (SceneConfig, String) {
    let mut scene = config.scene.clone();
    let mut curve = config.active_curve.clone();

    if let Some(winner_id) = &status.light_winner
        && let Some(rule) = config.automations.iter().find(|r| &r.id == winner_id)
    {
        match &rule.action {
            Action::LightsOff => {
                scene.on = false;
            }
            Action::Dim { brightness } => {
                scene.brightness = scene.brightness.min(*brightness);
            }
            Action::ApplyPreset { preset } => {
                if let Some(p) = config.presets.iter().find(|p| &p.id == preset) {
                    apply_preset_to_scene(&mut scene, p);
                }
            }
            Action::FanCurve { .. } => {}
        }
    }

    if let Some(winner_id) = &status.fan_winner
        && let Some(rule) = config.automations.iter().find(|r| &r.id == winner_id)
    {
        match &rule.action {
            Action::FanCurve { curve: c } if config.fan_curves.contains_key(c) => {
                curve = c.clone();
            }
            Action::ApplyPreset { preset } => {
                if let Some(p) = config.presets.iter().find(|p| &p.id == preset)
                    && config.fan_curves.contains_key(&p.fan_curve)
                {
                    curve = p.fan_curve.clone();
                }
            }
            _ => {}
        }
    }

    match ipc_state.mode {
        IpcLightingMode::Normal => {}
        IpcLightingMode::Gaming => {
            // Honor an explicitly enabled Gaming automation preset if configured; otherwise
            // apply a calm, low-glare WOLED-friendly dim static glow (which also drops engine
            // cadence to IDLE_TICK_MS / near-0% CPU while gaming).
            let gaming_auto_preset = config.automations.iter().find_map(|r| {
                if r.enabled
                    && r.id
                        .as_bytes()
                        .windows(6)
                        .any(|w| w.eq_ignore_ascii_case(b"gaming"))
                    && let Action::ApplyPreset { preset } = &r.action
                {
                    return config.presets.iter().find(|p| &p.id == preset);
                }
                None
            });
            if let Some(p) = gaming_auto_preset {
                apply_preset_to_scene(&mut scene, p);
                if config.fan_curves.contains_key(&p.fan_curve) {
                    curve = p.fan_curve.clone();
                }
            } else {
                let calm_tint = if scene.params.color != [0, 0, 0] {
                    scene.params.color
                } else {
                    [224, 122, 71]
                };
                scene.on = true;
                scene.effect = EffectId::Solid;
                scene.brightness = 22;
                scene.params.color = calm_tint;
                scene.zone_overrides.clear();
                scene.active_studio_effect = None;
            }
        }
        IpcLightingMode::Ambient => {
            if let Some(pal) = ipc_state.palette_override {
                scene.on = true;
                if let Some(b) = pal.brightness {
                    scene.brightness = b;
                }
                scene.zone_overrides.clear();
                scene.active_studio_effect = None;
                scene.params.color = pal.primary;
                scene.params.secondary = pal.secondary;
                scene.params.hot_color = pal.primary;
                match scene.effect {
                    EffectId::Gradient | EffectId::Comet | EffectId::Solid => {
                        scene.params.colors = vec![pal.primary, pal.secondary];
                    }
                    EffectId::Aurora | EffectId::FireflySwarm => {
                        scene.params.colors = vec![
                            pal.primary,
                            pal.secondary,
                            blend_mid_rgb(pal.primary, pal.secondary),
                        ];
                    }
                    EffectId::MeteorShower => {
                        scene.params.colors = vec![pal.primary, pal.secondary];
                        scene.params.secondary = [
                            pal.secondary[0] / 4,
                            pal.secondary[1] / 4,
                            pal.secondary[2] / 4,
                        ];
                    }
                    _ => {
                        scene.effect = EffectId::Gradient;
                        scene.params.colors = vec![pal.primary, pal.secondary];
                        scene.params.speed = 18;
                    }
                }
            } else {
                scene.on = true;
                scene.brightness = scene.brightness.min(75);
                if scene.effect == EffectId::Off {
                    scene.effect = EffectId::Gradient;
                    scene.params.speed = 18;
                }
            }
        }
    }

    if locked && config.settings.lights_off_on_lock {
        scene.on = false;
    }

    (scene, curve)
}

fn apply_preset_to_scene(scene: &mut SceneConfig, preset: &Preset) {
    scene.on = true;
    scene.effect = preset.effect;
    scene.params = preset.params.clone();
    scene.brightness = preset.brightness;
    if let Some(stack) = &preset.studio_stack {
        scene.studio_stack = stack.clone();
    }
    scene.zone_overrides = preset.zone_overrides.clone();
    scene.active_studio_effect = None;
}

fn spawn_update_check(channel: UpdateChannel, tx: mpsc::Sender<UpdateStatus>) {
    let _ = thread::Builder::new()
        .name("airglow-updater".to_string())
        .spawn(move || {
            let status = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(updates::check_github_updates_async(channel)),
                Err(e) => UpdateStatus::Error(format!("Update runtime error: {e}")),
            };
            let _ = tx.send(status);
        });
}

fn spawn_update_download(
    exe_url: String,
    sha256_url: Option<String>,
    latest: String,
    tx: mpsc::Sender<UpdateStatus>,
) {
    let _ = thread::Builder::new()
        .name("airglow-updater-dl".to_string())
        .spawn(move || {
            let progress_tx = tx.clone();
            let progress_latest = latest.clone();
            let status = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(updates::download_update_with_progress_async(
                    exe_url,
                    sha256_url,
                    latest,
                    move |pct| {
                        let _ = progress_tx.send(UpdateStatus::Downloading {
                            latest: progress_latest.clone(),
                            progress_pct: pct,
                        });
                    },
                )),
                Err(e) => UpdateStatus::Error(format!("Update runtime error: {e}")),
            };
            let _ = tx.send(status);
        });
}

fn collect_watched_exes_lower(config: &AppConfig) -> Vec<String> {
    if config.automations_paused {
        return Vec::new();
    }
    let mut out = Vec::new();
    for rule in &config.automations {
        if rule.enabled
            && let automations::Trigger::AppRunning { exe } = &rule.trigger
        {
            let trimmed = exe.trim();
            if !trimmed.is_empty() {
                let lower = trimmed.to_ascii_lowercase();
                if !out.contains(&lower) {
                    out.push(lower);
                }
            }
        }
    }
    out.sort();
    out
}

fn has_active_locked_rule(config: &AppConfig) -> bool {
    !config.automations_paused
        && config
            .automations
            .iter()
            .any(|r| r.enabled && matches!(r.trigger, automations::Trigger::Locked))
}

fn has_active_idle_rule(config: &AppConfig) -> bool {
    !config.automations_paused
        && config
            .automations
            .iter()
            .any(|r| r.enabled && matches!(r.trigger, automations::Trigger::Idle { .. }))
}

struct FramePool {
    /// 5 slots keep zero-copy ownership across watch_tx + UI snapshot + StageSmoother +
    /// hw_worker + active engine render buffer without falling back to `Arc::make_mut`.
    slots: [Arc<Vec<ZoneFrame>>; 5],
    active: usize,
}

impl FramePool {
    fn new(zones: &[ZoneConfig], geoms: &[ZoneGeometry]) -> Self {
        Self {
            slots: std::array::from_fn(|_| Arc::new(rebuild_zone_frame_shells(zones, geoms))),
            active: 0,
        }
    }

    fn rebuild(&mut self, zones: &[ZoneConfig], geoms: &[ZoneGeometry]) {
        self.slots = std::array::from_fn(|_| Arc::new(rebuild_zone_frame_shells(zones, geoms)));
        self.active = 0;
    }

    fn acquire_mut(&mut self) -> &mut Vec<ZoneFrame> {
        for offset in 0..self.slots.len() {
            let idx = (self.active + offset) % self.slots.len();
            if Arc::strong_count(&self.slots[idx]) == 1 {
                self.active = idx;
                return Arc::get_mut(&mut self.slots[idx]).expect("strong_count == 1");
            }
        }
        self.active = (self.active + 1) % self.slots.len();
        Arc::make_mut(&mut self.slots[self.active])
    }

    fn active_arc(&self) -> Arc<Vec<ZoneFrame>> {
        Arc::clone(&self.slots[self.active])
    }

    fn active_slice(&self) -> &[ZoneFrame] {
        &self.slots[self.active]
    }
}

fn save_config_with_notice(
    store: &ConfigStore,
    config: &AppConfig,
    last_notice: &mut Option<String>,
    activity_log: &mut TrackedActivityLog,
) -> bool {
    match store.save(config) {
        Ok(()) => true,
        Err(err) => {
            let msg = format!("Could not save settings: {err}");
            *last_notice = Some(msg.clone());
            push_activity(activity_log, "error", msg);
            false
        }
    }
}

fn save_config_sync_with_notice(
    writer: &mut ConfigWriter,
    config: &AppConfig,
    last_notice: &mut Option<String>,
    activity_log: &mut TrackedActivityLog,
) -> bool {
    match writer.save_sync(config) {
        Ok(()) => true,
        Err(err) => {
            let msg = format!("Could not save settings: {err}");
            *last_notice = Some(msg.clone());
            push_activity(activity_log, "error", msg);
            false
        }
    }
}

fn spawn_ipc_if_enabled(
    store: &ConfigStore,
    enabled: bool,
    ipc_ctx: Option<&(mpsc::Sender<EngineCommand>, watch::Receiver<EngineSnapshot>)>,
    last_notice: &mut Option<String>,
    activity_log: &mut TrackedActivityLog,
) -> Option<IpcServerHandle> {
    if !enabled || hardware_output_disabled() {
        return None;
    }
    let (cmd_tx, watch_rx) = ipc_ctx?;
    match ipc::load_or_create_ipc_token(store.dir()) {
        Ok(token) => IpcServerHandle::spawn_with_token(cmd_tx.clone(), watch_rx.clone(), Some(token)),
        Err(err) => {
            let msg = format!("Could not load/create IPC auth token ({err}); IPC server disabled.");
            *last_notice = Some(msg.clone());
            push_activity(activity_log, "ipc", msg);
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn non_frame_state_changed(
    prev: &EngineSnapshot,
    config: &Arc<AppConfig>,
    effective_scene: &Arc<SceneConfig>,
    effective_curve: &str,
    trial: &Option<TrialState>,
    auto_status: &AutomationStatus,
    identify_zone: &Option<String>,
    sensors: &Arc<SensorSnapshot>,
    fan_duty: u8,
    fan_rpms: &[(String, u16)],
    lhm_channels: &Arc<Vec<LhmChannelStatus>>,
    fan_tune: &Arc<FanTuneStatus>,
    lhm_auth_configured: bool,
    conflicts: &Arc<Vec<ConflictingApp>>,
    workstation_locked: bool,
    studio_test_beat: bool,
    studio_paused: bool,
    studio_speed_mult: f32,
    sleep_timer_remaining_s: Option<u32>,
    activity_log: &Arc<Vec<ActivityEvent>>,
    cooling_recording: bool,
    cooling_sample_count: usize,
    cooling_session_count: usize,
    cooling_sessions: &Arc<Vec<CoolingSessionSummary>>,
    last_notice: &Option<String>,
    loaded_from_corrupt_config: bool,
    update_status: &UpdateStatus,
    hid_devices: &Arc<Vec<DiscoveredDevice>>,
    openrgb: &OpenRgbStatus,
    ipc_mode: IpcLightingMode,
) -> bool {
    (!Arc::ptr_eq(config, &prev.config) && **config != *prev.config)
        || !Arc::ptr_eq(sensors, &prev.sensors)
        || (!Arc::ptr_eq(effective_scene, &prev.effective_scene)
            && **effective_scene != *prev.effective_scene)
        || effective_curve != prev.effective_curve
        || !match (trial, &prev.trial) {
            (None, None) => true,
            (Some(a), Some(b)) => a.info == *b,
            _ => false,
        }
        || *auto_status != prev.automation_status
        || *identify_zone != prev.identify_zone
        || fan_duty != prev.fan_duty
        || fan_rpms != prev.fan_rpms.as_slice()
        || !Arc::ptr_eq(lhm_channels, &prev.lhm_channels)
        || !Arc::ptr_eq(fan_tune, &prev.fan_tune)
        || lhm_auth_configured != prev.lhm_auth_configured
        || !Arc::ptr_eq(conflicts, &prev.conflicts)
        || workstation_locked != prev.workstation_locked
        || studio_test_beat != prev.studio_test_beat
        || studio_paused != prev.studio_paused
        || (studio_speed_mult - prev.studio_speed_mult).abs() > f32::EPSILON
        || sleep_timer_remaining_s != prev.sleep_timer_remaining_s
        || !Arc::ptr_eq(activity_log, &prev.activity_log)
        || cooling_recording != prev.cooling_recording
        || cooling_sample_count != prev.cooling_sample_count
        || cooling_session_count != prev.cooling_session_count
        || !Arc::ptr_eq(cooling_sessions, &prev.cooling_sessions)
        || *last_notice != prev.last_notice
        || loaded_from_corrupt_config != prev.loaded_from_corrupt_config
        || *update_status != prev.update_status
        || !Arc::ptr_eq(hid_devices, &prev.hid_devices)
        || *openrgb != prev.openrgb
        || ipc_mode != prev.ipc_mode
}

#[allow(clippy::too_many_arguments)]
fn apply_set_ui_scale_pct(
    config: &mut AppConfig,
    pct: u16,
    store: &ConfigStore,
    in_trial: bool,
    dirty_save: &mut bool,
    last_save: &mut Instant,
    watch_tx: &watch::Sender<EngineSnapshot>,
    last_notice: &mut Option<String>,
    activity_log: &mut TrackedActivityLog,
) {
    config.appearance.ui_scale_pct = pct;
    config.appearance.normalize();
    if !in_trial {
        if save_config_with_notice(store, config, last_notice, activity_log) {
            *dirty_save = false;
            *last_save = Instant::now();
        }
    } else {
        *dirty_save = true;
    }
    watch_tx.send_modify(|snap| {
        Arc::make_mut(&mut snap.config).appearance = config.appearance.clone();
    });
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn run_engine(
    store: ConfigStore,
    config: AppConfig,
    lhm_auth: Option<String>,
    last_notice: Option<String>,
    loaded_from_corrupt: bool,
    cmd_rx: mpsc::Receiver<EngineCommand>,
    watch_tx: watch::Sender<EngineSnapshot>,
    alive: Arc<AtomicBool>,
    ipc_ctx: Option<(mpsc::Sender<EngineCommand>, watch::Receiver<EngineSnapshot>)>,
) {
    run_engine_inner(
        store,
        config,
        lhm_auth,
        last_notice,
        loaded_from_corrupt,
        cmd_rx,
        watch_tx,
        alive,
        ipc_ctx,
        None,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_engine_inner(
    store: ConfigStore,
    mut config: AppConfig,
    mut lhm_auth: Option<String>,
    mut last_notice: Option<String>,
    mut loaded_from_corrupt: bool,
    cmd_rx: mpsc::Receiver<EngineCommand>,
    watch_tx: watch::Sender<EngineSnapshot>,
    alive: Arc<AtomicBool>,
    ipc_ctx: Option<(mpsc::Sender<EngineCommand>, watch::Receiver<EngineSnapshot>)>,
    initial_geoms: Option<Vec<ZoneGeometry>>,
    probe_startup_os: bool,
) {
    let _alive_guard = EngineAliveGuard(alive);
    let started = Instant::now();
    if probe_startup_os {
        config.settings.start_with_windows = system::is_autostart_enabled();
        lhm_auth = migrate::load_lhm_auth_header();
    }
    let mut config_writer = store.into_writer();
    let mut watched_exes_lower = collect_watched_exes_lower(&config);
    let shared_cfg = Arc::new((
        Mutex::new(WorkerSharedConfig {
            lhm_url: config.settings.lhm_url.clone(),
            demo_mode: config.settings.demo_mode,
            lhm_auth: lhm_auth.clone(),
            lhm_targets: BTreeMap::new(),
            fan_failsafe_duty: config.settings.fan_failsafe_duty,
            watched_exes_lower: watched_exes_lower.clone(),
            ui_active: true,
            force_conflict_scan_gen: 0,
            lhm_reset_gen: 0,
            stop: false,
        }),
        Condvar::new(),
    ));
    let (sensor_tx, sensor_rx) = mpsc::channel::<SensorWorkerReport>();

    // Offload LHM HTTP sensor polling, LHM fan POST writes, process scans,
    // and conflict detection onto a dedicated worker so the 30 FPS render loop never stalls.
    let worker_cfg = Arc::clone(&shared_cfg);
    let sensor_worker = thread::Builder::new()
        .name("airglow-sensors".to_string())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let no_hardware = hardware_output_disabled();
                let mut poller = SensorPoller::new();
                let mut lhm_ctrl = LhmFanController::new();
                let mut polls = 0u64;
                let mut last_conflict_scan: Option<Instant> = None;
                let mut last_force_conflict_gen = 0u64;
                let mut last_lhm_reset_gen = 0u64;

                loop {
                    let cfg_snap = {
                        let (lock, _) = &*worker_cfg;
                        let g = lock.lock().unwrap_or_else(|p| p.into_inner());
                        if g.stop {
                            break;
                        }
                        g.clone()
                    };
                    if cfg_snap.lhm_reset_gen != last_lhm_reset_gen {
                        last_lhm_reset_gen = cfg_snap.lhm_reset_gen;
                        poller.reset_lhm_backoff();
                    }
                    lhm_ctrl.set_failsafe_duty(cfg_snap.fan_failsafe_duty);
                    let elapsed = started.elapsed().as_secs_f32();
                    let snap = poller.poll_arc(
                        &cfg_snap.lhm_url,
                        cfg_snap.lhm_auth.as_deref(),
                        cfg_snap.demo_mode,
                        elapsed,
                    );
                    if no_hardware {
                        // Read-only telemetry: never POST fan targets to LibreHardwareMonitor.
                    } else if snap.lhm_connected {
                        lhm_ctrl.apply(
                            &cfg_snap.lhm_url,
                            cfg_snap.lhm_auth.as_deref(),
                            &cfg_snap.lhm_targets,
                        );
                    } else {
                        lhm_ctrl.resend_all();
                    }

                    let conflict_interval = conflict_scan_interval(cfg_snap.ui_active);
                    let forced_conflict =
                        cfg_snap.force_conflict_scan_gen != last_force_conflict_gen;
                    let check_conflicts = forced_conflict
                        || last_conflict_scan
                            .is_none_or(|ts| ts.elapsed() >= conflict_interval);
                    if check_conflicts {
                        last_conflict_scan = Some(Instant::now());
                        last_force_conflict_gen = cfg_snap.force_conflict_scan_gen;
                    }
                    let watched = (!cfg_snap.watched_exes_lower.is_empty())
                        .then_some(cfg_snap.watched_exes_lower.as_slice());
                    let (exes, conflicts) =
                        poller.poll_processes_matching(watched, check_conflicts);

                    let report = SensorWorkerReport {
                        sensors: snap,
                        exes,
                        conflicts,
                        lhm_errors: lhm_ctrl.errors().clone(),
                    };
                    if sensor_tx.send(report).is_err() {
                        break;
                    }
                    polls += 1;
                    let wait = if polls < 3 {
                        Duration::from_millis(800)
                    } else {
                        Duration::from_secs(2)
                    };
                    let deadline = Instant::now() + wait;
                    let (lock, cvar) = &*worker_cfg;
                    let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                    while !guard.stop
                        && guard.force_conflict_scan_gen == last_force_conflict_gen
                        && guard.lhm_reset_gen == last_lhm_reset_gen
                    {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (g, res) = cvar
                            .wait_timeout(guard, rem)
                            .unwrap_or_else(|p| p.into_inner());
                        guard = g;
                        if res.timed_out() {
                            break;
                        }
                    }
                    if guard.stop {
                        break;
                    }
                }
                // Hand every LHM fan channel cleanly back to BIOS/firmware control on shutdown.
                let (lock, _) = &*worker_cfg;
                if let Ok(cfg_snap) = lock.lock() {
                    lhm_ctrl.release_all(&cfg_snap.lhm_url, cfg_snap.lhm_auth.as_deref());
                }
            }));
        })
        .ok();

    let mut sensors = Arc::new(SensorSnapshot::default());
    let mut running_exes: HashSet<String> = HashSet::new();
    let mut conflicts: Vec<ConflictingApp> = Vec::new();
    let mut lhm_errors: HashMap<String, String> = HashMap::new();

    // Offload all blocking USB HID (rescan, direct RGB writes, fan duty/RPM) and OpenRGB SDK
    // TCP (connect_timeout, UpdateLEDs) I/O onto a dedicated worker thread so the render loop
    // maintains a silky-smooth ~30 FPS even with multiple real USB + OpenRGB controllers attached.
    let initial_zone_orders: Vec<ColorOrder> = config.zones.iter().map(|z| z.color_order).collect();
    let initial_zone_ids: Vec<String> = config.zones.iter().map(|z| z.id.clone()).collect();
    let mut zone_meta_gen: u64 = 1;
    let hw_desired = Arc::new((
        Mutex::new(HwDesiredState {
            frames: None,
            zone_orders: initial_zone_orders,
            zone_ids: initial_zone_ids,
            zone_meta_gen,
            frame_gen: 0,
            fan_duty: None,
            openrgb_enabled: config.settings.openrgb_enabled,
            openrgb_host: config.settings.openrgb_host.clone(),
            openrgb_port: config.settings.openrgb_port,
            openrgb_cfg_gen: 1,
            rescan_gen: 1,
            shutdown: false,
        }),
        Condvar::new(),
    ));
    let _hw_shutdown_guard = HwShutdownGuard(Arc::clone(&hw_desired));
    let hw_status = Arc::new(Mutex::new(HwStatusReport {
        hid_devices: Vec::new(),
        openrgb: OpenRgbStatus {
            connected: false,
            controller_count: 0,
            message: "Scanning…".to_string(),
            controllers: Vec::new(),
        },
        fan_rpms: Vec::new(),
        scan_gen: 0,
        rpm_gen: 0,
    }));
    let hw_worker = {
        let desired = Arc::clone(&hw_desired);
        let status = Arc::clone(&hw_status);
        thread::Builder::new()
            .name("airglow-hw".to_string())
            .spawn(move || {
                let no_hardware = hardware_output_disabled();
                let mut hid_mgr = HidOutputManager::new();
                let mut openrgb_client = OpenRgbClient::new();
                let mut openrgb_status = OpenRgbStatus {
                    connected: false,
                    controller_count: 0,
                    message: "Scanning…".to_string(),
                    controllers: Vec::new(),
                };
                let mut hid_devices: Vec<DiscoveredDevice> = Vec::new();
                let mut cur_frames: Option<Arc<Vec<ZoneFrame>>> = None;
                let mut cur_zone_orders: Vec<ColorOrder> = Vec::new();
                let mut cur_zone_ids: Vec<String> = Vec::new();
                let mut cur_orgb_en = false;
                let mut cur_orgb_host = String::new();
                let mut cur_orgb_port: u16 = 6742;
                let mut flat_colors: Vec<[u8; 3]> = Vec::with_capacity(512);
                let mut cached_has_openrgb_zones = false;
                let mut cached_openrgb_routes: Vec<(usize, Vec<usize>)> = Vec::new();
                let mut routes_dirty = true;
                let mut cached_fan_rpms: Vec<(String, u16)> = Vec::new();
                let mut last_frame_gen = 0u64;
                let mut last_zone_meta_gen = 0u64;
                let mut last_openrgb_cfg_gen = 0u64;
                let mut last_rescan_gen = 0u64;
                let mut did_initial_scan = false;
                let mut openrgb_ever_connected = false;
                let mut openrgb_fail_streak: u32 = 0;
                let initial_scan_at = Instant::now() + Duration::from_millis(120);
                let mut next_hid_scan = initial_scan_at;
                let mut next_openrgb_scan = initial_scan_at;
                let mut next_fan_rpm_poll = Instant::now();
                let mut scan_gen = 0u64;
                let mut rpm_gen = 0u64;
                let mut last_requested_duty: Option<u8> = None;

                // A panic in here must not leave the hub fans on whatever duty was last sent
                // with nobody watching temperatures: catch it and fall through to the handover.
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| loop {
                    let (
                        has_frame,
                        frame_gen,
                        fan_duty,
                        rescan_gen,
                        openrgb_cfg_changed,
                        shutdown,
                    ) = {
                        let (lock, cvar) = &*desired;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        if !guard.shutdown
                            && guard.frame_gen == last_frame_gen
                            && guard.rescan_gen == last_rescan_gen
                            && guard.openrgb_cfg_gen == last_openrgb_cfg_gen
                            && guard.fan_duty == last_requested_duty
                        {
                            let mut next_wakeup = next_hid_scan.min(next_openrgb_scan);
                            if hid_mgr.has_fan_ports() {
                                next_wakeup = next_wakeup.min(next_fan_rpm_poll);
                            }
                            let wait = next_wakeup.saturating_duration_since(Instant::now());
                            if !wait.is_zero() {
                                let (g, _) = cvar
                                    .wait_timeout(guard, wait)
                                    .unwrap_or_else(|p| p.into_inner());
                                guard = g;
                            }
                        }
                        let has_frame = guard.frame_gen != last_frame_gen;
                        if has_frame {
                            cur_frames = guard.frames.take();
                        }
                        if guard.zone_meta_gen != last_zone_meta_gen {
                            last_zone_meta_gen = guard.zone_meta_gen;
                            cur_zone_orders.clear();
                            cur_zone_orders.extend_from_slice(&guard.zone_orders);
                            cur_zone_ids.clone_from(&guard.zone_ids);
                            routes_dirty = true;
                        }
                        let openrgb_cfg_changed = guard.openrgb_cfg_gen != last_openrgb_cfg_gen;
                        if openrgb_cfg_changed {
                            last_openrgb_cfg_gen = guard.openrgb_cfg_gen;
                            cur_orgb_en = guard.openrgb_enabled;
                            cur_orgb_host.clone_from(&guard.openrgb_host);
                            cur_orgb_port = guard.openrgb_port;
                        }
                        (
                            has_frame,
                            guard.frame_gen,
                            guard.fan_duty,
                            guard.rescan_gen,
                            openrgb_cfg_changed,
                            guard.shutdown,
                        )
                    };

                    if shutdown {
                        break;
                    }

                    let now = Instant::now();
                    let mut scan_dirty = false;
                    let mut rpm_dirty = false;

                    let force_rescan = rescan_gen != last_rescan_gen;
                    if force_rescan {
                        last_rescan_gen = rescan_gen;
                        openrgb_fail_streak = 0;
                    }
                    let do_hid_scan = force_rescan || now >= next_hid_scan;
                    let do_openrgb_scan =
                        force_rescan || openrgb_cfg_changed || now >= next_openrgb_scan;

                    if do_hid_scan {
                        // Dev/preview runs (`AIRGLOW_NO_HARDWARE=1`) never open HID or OpenRGB, so
                        // they cannot fight a running Airglow for the user's LEDs and fans.
                        let next_hid = if no_hardware {
                            Vec::new()
                        } else {
                            hid_mgr.rescan()
                        };
                        if next_hid != hid_devices || !did_initial_scan {
                            hid_devices = next_hid;
                            scan_dirty = true;
                        }
                        let hid_interval = if no_hardware {
                            HW_RESCAN_HEALTHY_INTERVAL
                        } else {
                            hw_rescan_interval(hid_mgr.needs_fast_rescan(), false, false)
                        };
                        next_hid_scan = Instant::now() + hid_interval;
                    }

                    if do_openrgb_scan {
                        if force_rescan || openrgb_cfg_changed {
                            openrgb_client.disconnect();
                        }
                        let next_orgb = if cur_orgb_en && !no_hardware {
                            openrgb_client.ensure_connected(&cur_orgb_host, cur_orgb_port)
                        } else {
                            openrgb_client.disconnect();
                            OpenRgbStatus {
                                connected: false,
                                controller_count: 0,
                                message: "OpenRGB disabled".to_string(),
                                controllers: Vec::new(),
                            }
                        };
                        if next_orgb.connected {
                            openrgb_ever_connected = true;
                            openrgb_fail_streak = 0;
                        } else if cur_orgb_en && !no_hardware {
                            openrgb_fail_streak = openrgb_fail_streak.saturating_add(1);
                        } else {
                            openrgb_fail_streak = 0;
                        }
                        if next_orgb != openrgb_status || !did_initial_scan {
                            openrgb_status = next_orgb;
                            routes_dirty = true;
                            scan_dirty = true;
                        }
                        let orgb_interval = if no_hardware || !cur_orgb_en || openrgb_status.connected
                        {
                            HW_RESCAN_HEALTHY_INTERVAL
                        } else if openrgb_ever_connected {
                            HW_RESCAN_RETRY_INTERVAL
                        } else {
                            match openrgb_fail_streak {
                                0 | 1 => HW_RESCAN_RETRY_INTERVAL,
                                2 => Duration::from_secs(30),
                                _ => HW_RESCAN_HEALTHY_INTERVAL,
                            }
                        };
                        next_openrgb_scan = Instant::now() + orgb_interval;
                    }

                    if do_hid_scan || do_openrgb_scan {
                        did_initial_scan = true;
                    }
                    if scan_dirty {
                        scan_gen += 1;
                    }

                    if let Some(duty) = fan_duty
                        && (last_requested_duty != Some(duty) || do_hid_scan)
                    {
                        hid_mgr.write_fan_duty(duty);
                        last_requested_duty = Some(duty);
                    }

                    if hid_mgr.has_fan_ports() {
                        if now >= next_fan_rpm_poll {
                            next_fan_rpm_poll = now + HW_FAN_RPM_POLL_INTERVAL;
                            if hid_mgr.poll_fan_rpms_into(&mut cached_fan_rpms) {
                                rpm_gen += 1;
                                rpm_dirty = true;
                            }
                        }
                    } else if !cached_fan_rpms.is_empty() {
                        cached_fan_rpms.clear();
                        rpm_gen += 1;
                        rpm_dirty = true;
                    }

                    if has_frame {
                        last_frame_gen = frame_gen;
                        if let Some(frames) = cur_frames.as_deref()
                            && !no_hardware
                        {
                            hid_mgr.write_zone_frames_with_meta(
                                frames,
                                &cur_zone_orders,
                                &cur_zone_ids,
                            );
                            if cur_orgb_en && openrgb_status.connected {
                                if routes_dirty {
                                    let (has_orgb, routes) = build_openrgb_controller_routes(
                                        &cur_zone_ids,
                                        openrgb_client.controller_slugs(),
                                    );
                                    cached_has_openrgb_zones = has_orgb;
                                    cached_openrgb_routes = routes;
                                    routes_dirty = false;
                                }
                                if cached_has_openrgb_zones {
                                    openrgb_client
                                        .push_routed_frames(&cached_openrgb_routes, frames);
                                } else {
                                    flat_colors.clear();
                                    for frame in frames {
                                        flat_colors.extend_from_slice(&frame.colors);
                                    }
                                    openrgb_client.push_colors(&flat_colors, ColorOrder::Rgb);
                                }
                                if !openrgb_client.is_connected() {
                                    openrgb_status.connected = false;
                                    openrgb_status.message = "OpenRGB disconnected".to_string();
                                    next_openrgb_scan = next_openrgb_scan
                                        .min(Instant::now() + HW_RESCAN_RETRY_INTERVAL);
                                    routes_dirty = true;
                                    scan_gen += 1;
                                    scan_dirty = true;
                                }
                            }
                            if hid_mgr.has_error() {
                                next_hid_scan =
                                    next_hid_scan.min(Instant::now() + HW_RESCAN_RETRY_INTERVAL);
                            }
                        }
                        // Release the pooled FramePool slot immediately once written.
                        cur_frames = None;
                    }

                    if (scan_dirty || rpm_dirty)
                        && let Ok(mut st) = status.lock()
                    {
                        if scan_dirty {
                            st.hid_devices = hid_devices.clone();
                            st.openrgb = openrgb_status.clone();
                            st.scan_gen = scan_gen;
                        }
                        if rpm_dirty || scan_dirty {
                            st.fan_rpms = cached_fan_rpms.clone();
                            st.rpm_gen = rpm_gen;
                        }
                    }
                }));
                if run.is_err() {
                    eprintln!("airglow-hw worker panicked; handing fans over and going dark");
                }
                // Handover: nothing will follow the fan curve once this thread ends, so park
                // the hub fans at a safe floor (never below what they were already doing).
                if let Some(requested) = last_requested_duty {
                    let floor = requested
                        .max(hid_mgr.last_fan_duty().unwrap_or(0))
                        .max(DEFAULT_DROP_FAILSAFE_DUTY);
                    hid_mgr.write_fan_duty(floor);
                }
                hid_mgr.blackout();
                openrgb_client.disconnect();
            })
            .ok()
    };

    let mut hid_devices: Vec<DiscoveredDevice> = Vec::new();
    let mut openrgb_status = OpenRgbStatus {
        connected: false,
        controller_count: 0,
        message: "Scanning…".to_string(),
        controllers: Vec::new(),
    };
    let mut hw_fan_rpms: Vec<(String, u16)> = Vec::new();
    let mut last_seen_scan_gen: u64 = 0;
    let mut last_seen_rpm_gen: u64 = 0;

    let mut screen_sampler = ScreenSampler::new();
    let mut audio_analyzer = AudioAnalyzer::new();
    let mut cooling_recorder = CoolingRecorder::new(config_writer.store().dir());

    let mut cpu_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut ssd_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut net_down_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cpu_power_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_power_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cpu_load_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_load_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_hotspot_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cost_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut seen_lhm_live = false;

    let mut prev_active_rules: HashSet<String> = HashSet::new();
    let mut identify_target: Option<(String, Instant)> = None;
    let mut trial: Option<TrialState> = None;

    let mut studio_test_beat = false;
    let mut studio_paused = false;
    let mut studio_speed_mult: f32 = 1.0;
    let mut studio_preview_active = false;
    let mut ui_live_preview = true;
    let mut sent_first_snapshot = false;
    let mut anim_time: f64 = 0.0;
    let mut effect_elapsed: f64 = 0.0;
    let mut zone_effect_elapsed: HashMap<String, f64> = HashMap::new();
    let mut zone_effect_kinds: HashMap<String, EffectId> = HashMap::new();
    let empty_zone_elapsed_arc: Arc<HashMap<String, f32>> = Arc::new(HashMap::new());
    let mut surprise_counter: u64 = 1;

    let mut idle_secs: u64 = 0;
    let mut workstation_locked = false;
    let mut last_sys_signal = Instant::now() - Duration::from_secs(2);

    let mut fan_duty: Option<u8> = None;
    let mut fan_hysteresis = FanHysteresis::new();
    let mut crossfader = RgbCrossfader::new(CROSSFADE_DURATION);
    let mut sleep_timer: Option<SleepTimer> = None;
    let mut activity_log = TrackedActivityLog::new();
    push_activity(&mut activity_log, "system", "Airglow started");

    // Start localhost IPC server only when enabled in config and hardware output is allowed (H2, L12)
    let mut ipc_handle = spawn_ipc_if_enabled(
        config_writer.store(),
        config.settings.ipc_enabled,
        ipc_ctx.as_ref(),
        &mut last_notice,
        &mut activity_log,
    );

    // Cached Arcs so steady 30 FPS ticks reuse existing allocations with near-zero churn.
    let mut config_arc = Arc::new(config.clone());
    let mut config_gen: u64 = 1;
    let mut sensors_arc = Arc::clone(&sensors);
    let mut cpu_temp_history_arc = Arc::new(Vec::new());
    let mut gpu_temp_history_arc = Arc::new(Vec::new());
    let mut ssd_temp_history_arc = Arc::new(Vec::new());
    let mut net_down_history_arc = Arc::new(Vec::new());
    let mut cpu_power_history_arc = Arc::new(Vec::new());
    let mut gpu_power_history_arc = Arc::new(Vec::new());
    let mut cpu_load_history_arc = Arc::new(Vec::new());
    let mut gpu_load_history_arc = Arc::new(Vec::new());
    let mut gpu_hotspot_history_arc = Arc::new(Vec::new());
    let mut cost_history_arc = Arc::new(Vec::new());
    let mut lhm_channels_arc = Arc::new(Vec::new());
    let mut conflicts_arc = Arc::new(Vec::new());
    let mut cooling_sessions_arc = Arc::new(cooling_recorder.summaries());
    let mut cooling_dirty = false;
    let mut hid_devices_arc = Arc::new(Vec::new());

    // Cached compute_effective outputs (O2): recomputed only when inputs change
    let mut effective_scene_arc = Arc::new(config.scene.clone());
    let mut effective_curve = config.active_curve.clone();
    let mut effective_cache_valid = false;
    let mut cached_eff_config_gen: u64 = 0;
    let mut cached_eff_light_winner: Option<String> = None;
    let mut cached_eff_fan_winner: Option<String> = None;
    let mut cached_eff_locked = false;
    let mut cached_eff_ipc_state = IpcRuntimeState::default();
    let mut cached_eff_sleep_milli: u16 = 1000;

    let mut cpu_temp_peak: f32 = 0.0;
    let mut gpu_temp_peak: f32 = 0.0;
    let mut power_peak_w: f32 = 0.0;

    let mut prev_light_winner: Option<String> = None;
    let mut prev_fan_winner: Option<String> = None;
    let mut prev_thermal_override = false;
    let mut fan_tune: Option<FanTune> = None;
    let mut fan_tune_arc = Arc::new(FanTuneStatus::default());
    // Hub fans that were spinning when the tune started (stall detection uses the slowest).
    let mut fan_tune_hub_names: Vec<String> = Vec::new();
    // Debug builds only, and only without hardware output: preview the Fans page auto-tune card.
    // `AIRGLOW_DEV_FAN_TUNE=done` loads a finished run from the simulated rig; `start` starts a
    // real (read-only, since no fan targets are sent) run once LibreHardwareMonitor connects.
    #[cfg(debug_assertions)]
    let mut dev_tune_start = false;
    #[cfg(debug_assertions)]
    if hardware_output_disabled() {
        match std::env::var("AIRGLOW_DEV_FAN_TUNE").as_deref() {
            Ok("done") => {
                let mut tune = crate::autotune::sim::finished_run(Instant::now());
                if let Some(result) = tune.result() {
                    config
                        .fan_curves
                        .insert(TUNED_CURVE.to_string(), result.curve.clone());
                    config_arc = Arc::new(config.clone());
                    tune.saved_curve = true;
                }
                fan_tune_arc = Arc::new(tune.status());
                fan_tune = Some(tune);
            }
            Ok("start") => dev_tune_start = true,
            _ => {}
        }
    }
    let mut last_sensor_report: Option<Instant> = None;
    let mut prev_sensors_stale = false;
    let mut prev_hid_online: HashSet<String> = HashSet::new();
    let mut prev_openrgb_connected = false;
    let mut prev_scene_sig: Option<(bool, EffectId, Option<String>, usize)> = None;

    let mut cached_geoms: Vec<ZoneGeometry> = initial_geoms
        .unwrap_or_else(|| config.zones.iter().map(ZoneGeometry::from_layout).collect());
    let mut frame_pool = FramePool::new(&config.zones, &cached_geoms);
    let mut studio_preview_pool: Option<FramePool> = None;
    let empty_frames_arc: Arc<Vec<ZoneFrame>> = Arc::new(Vec::new());
    let mut effect_scratch = EffectScratch::new();
    let mut zones_dirty = false;
    let mut zone_layout_moved = false;
    let mut last_hw_colors: Vec<Vec<[u8; 3]>> = Vec::new();
    let mut last_hw_zone_meta_gen: u64 = zone_meta_gen;
    let mut last_hw_push = Instant::now() - HW_KEEPALIVE_INTERVAL;
    let mut last_ui_colors: Vec<Vec<[u8; 3]>> = Vec::new();
    let mut last_ui_audio_frame = AudioFrame::default();
    let mut cached_avg_rgb: [u8; 3] = [0, 0, 0];

    let mut auto_status = AutomationStatus {
        paused: config.automations_paused,
        ..AutomationStatus::default()
    };
    let mut auto_evaluated_once = false;

    let mut lhm_computed_once = false;
    let mut last_lhm_config_gen: u64 = 0;
    let mut last_lhm_curve_stepped: u8 = 0;
    let mut last_lhm_thermal_override = false;
    let mut last_lhm_tune_running = false;

    let mut cached_display_fan_rpms: Vec<(String, u16)> = Vec::new();
    let mut fan_rpms_computed_once = false;
    let mut last_rpm_config_gen: u64 = 0;
    let mut last_rpm_demo_stepped: u8 = 0;

    let mut force_render = true;
    let mut force_ui_publish = true;

    let mut last_frame_time = Instant::now();
    let mut next_tick_deadline = Instant::now();
    let mut smoothed_fps: f32 = 30.0;
    let mut dirty_save = false;
    let mut autosave_suppressed = loaded_from_corrupt;
    let mut last_save = Instant::now();
    let mut last_submitted_save_gen: u64 = 0;
    let mut last_checked_save_gen: u64 = 0;
    let mut tick_count: u64 = 0;

    let (update_tx, update_rx) = mpsc::channel::<UpdateStatus>();
    let mut update_status = UpdateStatus::Idle;
    let mut auto_update_checked = false;
    let mut exit_after_shutdown = false;
    let mut ipc_state = IpcRuntimeState::default();
    let mut pending_ipc_replies: Vec<(mpsc::Sender<IpcCommandReply>, IpcCommandReply)> = Vec::new();
    let mut queued_cmds: VecDeque<EngineCommand> = VecDeque::new();

    loop {
        let mut shutdown = false;
        let mut maybe_config_changed = false;
        let mut pending_crossfade: Option<Instant> = None;
        let cmd_now = Instant::now();
        while let Some(cmd) = queued_cmds.pop_front().or_else(|| cmd_rx.try_recv().ok()) {
            let is_background_cmd = matches!(cmd, EngineCommand::UpdateWindowState(_));
            maybe_config_changed = true;
            match cmd {
                EngineCommand::Shutdown => shutdown = true,
                EngineCommand::SetPower(on) => {
                    if !on {
                        ipc_state.clear_overrides();
                    }
                    if config.scene.on != on {
                        config.scene.on = on;
                        pending_crossfade = Some(cmd_now);
                        if !on {
                            sleep_timer = None;
                        }
                        push_activity(
                            &mut activity_log,
                            "lighting",
                            if on { "Lights turned on" } else { "Lights turned off" },
                        );
                    }
                    dirty_save = trial.is_none();
                }
                EngineCommand::SetBrightness(b) => {
                    config.scene.brightness = b.min(100);
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::SetEffect(eff) => {
                    ipc_state.clear_overrides();
                    if config.scene.effect != eff {
                        pending_crossfade = Some(cmd_now);
                        push_activity(
                            &mut activity_log,
                            "lighting",
                            format!("Effect: {}", eff.label()),
                        );
                    }
                    config.scene.effect = eff;
                    config.scene.active_studio_effect = None;
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::SeekEffect(secs) => {
                    if let Some(meta) = config.scene.effect.journey_meta() {
                        effect_elapsed = (secs as f64).rem_euclid(meta.duration_s as f64);
                    } else {
                        effect_elapsed = (secs as f64).max(0.0);
                    }
                    pending_crossfade = Some(cmd_now);
                    force_render = true;
                    force_ui_publish = true;
                }
                EngineCommand::SeekZoneEffect { zone_id, elapsed_s } => {
                    if let Some(ov) = config.scene.zone_overrides.get(&zone_id) {
                        if let Some(meta) = ov.effect.journey_meta() {
                            let wrapped = (elapsed_s as f64).rem_euclid(meta.duration_s as f64);
                            zone_effect_elapsed.insert(zone_id.clone(), wrapped);
                            zone_effect_kinds.insert(zone_id, ov.effect);
                        } else {
                            zone_effect_elapsed.insert(zone_id, (elapsed_s as f64).max(0.0));
                        }
                    } else if let Some(meta) = config.scene.effect.journey_meta() {
                        effect_elapsed = (elapsed_s as f64).rem_euclid(meta.duration_s as f64);
                    }
                    pending_crossfade = Some(cmd_now);
                    force_render = true;
                    force_ui_publish = true;
                }
                EngineCommand::SetParams(p) => {
                    ipc_state.clear_overrides();
                    config.scene.params = p;
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::ApplyHarmony(idx) => {
                    if let Some(h) = effects::HARMONIES.get(idx) {
                        ipc_state.clear_overrides();
                        pending_crossfade = Some(cmd_now);
                        config.scene.params.colors = h.colors.to_vec();
                        config.scene.params.color = h.colors[0];
                        config.scene.params.secondary = h.colors[1];
                        config.scene.params.hot_color = h.colors[2];
                        if config.scene.effect == EffectId::Studio {
                            for (i, layer) in config
                                .scene
                                .studio_stack
                                .layers
                                .iter_mut()
                                .enumerate()
                            {
                                layer.color = h.colors[i % 3];
                                layer.secondary = h.colors[(i + 1) % 3];
                            }
                        }
                        config.active_preset = None;
                        last_notice = Some(format!("Applied {} palette", h.name));
                        push_activity(
                            &mut activity_log,
                            "lighting",
                            format!("Applied {} palette", h.name),
                        );
                        dirty_save = trial.is_none();
                    }
                }
                EngineCommand::SetZoneOverride {
                    zone_id,
                    override_cfg,
                } => {
                    pending_crossfade = Some(cmd_now);
                    config.scene.zone_overrides.insert(zone_id, override_cfg);
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::ClearZoneOverride(zone_id) => {
                    pending_crossfade = Some(cmd_now);
                    config.scene.zone_overrides.remove(&zone_id);
                    dirty_save = trial.is_none();
                }
                EngineCommand::ClearAllZoneOverrides => {
                    pending_crossfade = Some(cmd_now);
                    config.scene.zone_overrides.clear();
                    dirty_save = trial.is_none();
                }
                EngineCommand::SetStudioStack(stack) => {
                    ipc_state.clear_overrides();
                    if config.scene.effect != EffectId::Studio {
                        pending_crossfade = Some(cmd_now);
                    }
                    config.scene.studio_stack = stack;
                    config.scene.effect = EffectId::Studio;
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::AddStudioLayer(kind) => {
                    let id = config.scene.studio_stack.next_id;
                    config.scene.studio_stack.next_id += 1;
                    config
                        .scene
                        .studio_stack
                        .layers
                        .push(Layer::preset(id, kind));
                    config.scene.effect = EffectId::Studio;
                    dirty_save = trial.is_none();
                }
                EngineCommand::RemoveStudioLayer(id) => {
                    config.scene.studio_stack.layers.retain(|l| l.id != id);
                    dirty_save = trial.is_none();
                }
                EngineCommand::MoveStudioLayer { id, up } => {
                    let layers = &mut config.scene.studio_stack.layers;
                    if let Some(pos) = layers.iter().position(|l| l.id == id) {
                        if up && pos > 0 {
                            layers.swap(pos, pos - 1);
                        } else if !up && pos + 1 < layers.len() {
                            layers.swap(pos, pos + 1);
                        }
                    }
                    dirty_save = trial.is_none();
                }
                EngineCommand::UpdateStudioLayer(updated) => {
                    if let Some(slot) = config
                        .scene
                        .studio_stack
                        .layers
                        .iter_mut()
                        .find(|l| l.id == updated.id)
                    {
                        *slot = updated;
                    }
                    dirty_save = trial.is_none();
                }
                EngineCommand::StudioSurpriseMe => {
                    ipc_state.clear_overrides();
                    pending_crossfade = Some(cmd_now);
                    surprise_counter = surprise_counter.wrapping_add(1);
                    let seed = started.elapsed().as_nanos() as u64 ^ (surprise_counter * 0x9E37);
                    config.scene.studio_stack = effects::surprise_me_stack(seed);
                    config.scene.effect = EffectId::Studio;
                    config.scene.active_studio_effect = None;
                    config.active_preset = None;
                    dirty_save = trial.is_none();
                }
                EngineCommand::SaveStudioEffect(name) => {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        let id = slugify(trimmed, &format!("studio-{tick_count}"));
                        let mut stack = config.scene.studio_stack.clone();
                        stack.name = trimmed.to_string();
                        let saved = SavedStudioEffect {
                            id: id.clone(),
                            name: trimmed.to_string(),
                            stack,
                        };
                        if let Some(slot) = config.studio_effects.iter_mut().find(|e| e.id == id) {
                            *slot = saved;
                        } else if config.studio_effects.len() < 32 {
                            config.studio_effects.push(saved);
                        }
                        config.scene.active_studio_effect = Some(id);
                        last_notice = Some(format!("Saved Studio effect \"{trimmed}\""));
                        dirty_save = true;
                    }
                }
                EngineCommand::ApplyStudioEffect(id) => {
                    if let Some(found) = config.studio_effects.iter().find(|e| e.id == id).cloned()
                    {
                        ipc_state.clear_overrides();
                        pending_crossfade = Some(cmd_now);
                        let ename = found.name.clone();
                        config.scene.studio_stack = found.stack;
                        config.scene.effect = EffectId::Studio;
                        config.scene.on = true;
                        config.scene.active_studio_effect = Some(found.id);
                        config.active_preset = None;
                        push_activity(
                            &mut activity_log,
                            "lighting",
                            format!("Studio effect: {ename}"),
                        );
                        dirty_save = trial.is_none();
                    }
                }
                EngineCommand::DuplicateStudioEffect(id) => {
                    if let Some(found) = config.studio_effects.iter().find(|e| e.id == id).cloned()
                    {
                        let new_name = format!("{} copy", found.name);
                        let new_id = format!("{}-copy-{}", found.id, tick_count % 1000);
                        let mut stack = found.stack;
                        stack.name = new_name.clone();
                        if config.studio_effects.len() < 32 {
                            config.studio_effects.push(SavedStudioEffect {
                                id: new_id,
                                name: new_name,
                                stack,
                            });
                            dirty_save = true;
                        }
                    }
                }
                EngineCommand::DeleteStudioEffect(id) => {
                    config.studio_effects.retain(|e| e.id != id);
                    if config.scene.active_studio_effect.as_deref() == Some(id.as_str()) {
                        config.scene.active_studio_effect = None;
                    }
                    dirty_save = true;
                }
                EngineCommand::SetStudioTestBeat(on) => {
                    studio_test_beat = on;
                    audio_analyzer.set_test_beat(on);
                }
                EngineCommand::SetStudioPaused(paused) => {
                    if studio_paused != paused {
                        studio_paused = paused;
                        force_render = true;
                        force_ui_publish = true;
                    }
                }
                EngineCommand::SetStudioSpeedMult(mult) => {
                    let clamped = mult.clamp(0.1, 4.0);
                    if (studio_speed_mult - clamped).abs() > f32::EPSILON {
                        studio_speed_mult = clamped;
                        force_ui_publish = true;
                    }
                }
                EngineCommand::SetStudioPreviewActive(active) => {
                    if studio_preview_active != active {
                        studio_preview_active = active;
                        force_ui_publish = true;
                    }
                }
                EngineCommand::SetUiLivePreview(live) => {
                    let opened = live && !ui_live_preview;
                    ui_live_preview = live;
                    if opened {
                        force_ui_publish = true;
                    }
                    let (lock, cvar) = &*shared_cfg;
                    if let Ok(mut wcfg) = lock.lock() {
                        wcfg.ui_active = live;
                        if opened {
                            wcfg.force_conflict_scan_gen =
                                wcfg.force_conflict_scan_gen.wrapping_add(1);
                            wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                }
                EngineCommand::ApplyPreset(pid) => {
                    if let Some(preset) = config.presets.iter().find(|p| p.id == pid).cloned() {
                        trial = None;
                        ipc_state.clear_overrides();
                        pending_crossfade = Some(cmd_now);
                        let pname = preset.name.clone();
                        apply_preset_to_scene(&mut config.scene, &preset);
                        if config.fan_curves.contains_key(&preset.fan_curve) {
                            config.active_curve = preset.fan_curve;
                        }
                        config.active_preset = Some(preset.id);
                        push_activity(
                            &mut activity_log,
                            "preset",
                            format!("Applied profile \"{pname}\""),
                        );
                        dirty_save = true;
                    }
                }
                EngineCommand::TryPreset(pid) => {
                    if let Some(preset) = config.presets.iter().find(|p| p.id == pid).cloned() {
                        ipc_state.clear_overrides();
                        pending_crossfade = Some(cmd_now);
                        if trial.is_none() {
                            trial = Some(TrialState {
                                info: TrialInfo {
                                    preset_id: preset.id.clone(),
                                    preset_name: preset.name.clone(),
                                },
                                before_scene: config.scene.clone(),
                                before_curve: config.active_curve.clone(),
                                before_preset: config.active_preset.clone(),
                            });
                        } else if let Some(t_state) = &mut trial {
                            t_state.info = TrialInfo {
                                preset_id: preset.id.clone(),
                                preset_name: preset.name.clone(),
                            };
                        }
                        apply_preset_to_scene(&mut config.scene, &preset);
                        if config.fan_curves.contains_key(&preset.fan_curve) {
                            config.active_curve = preset.fan_curve;
                        }
                        config.active_preset = None;
                    }
                }
                EngineCommand::KeepTrial => {
                    if let Some(t_state) = trial.take() {
                        config.active_preset = Some(t_state.info.preset_id);
                        last_notice = Some(format!("Kept profile \"{}\"", t_state.info.preset_name));
                        push_activity(
                            &mut activity_log,
                            "preset",
                            format!("Kept profile \"{}\"", t_state.info.preset_name),
                        );
                        dirty_save = true;
                    }
                }
                EngineCommand::RevertTrial => {
                    if let Some(t_state) = trial.take() {
                        pending_crossfade = Some(cmd_now);
                        config.scene = t_state.before_scene;
                        config.active_curve = t_state.before_curve;
                        config.active_preset = t_state.before_preset;
                    }
                }
                EngineCommand::SaveCurrentPreset(name) => {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        let id = slugify(trimmed, &format!("preset-{tick_count}"));
                        let preset = Preset {
                            id: id.clone(),
                            name: trimmed.to_string(),
                            description: String::new(),
                            effect: config.scene.effect,
                            params: config.scene.params.clone(),
                            brightness: config.scene.brightness,
                            fan_curve: config.active_curve.clone(),
                            studio_stack: (config.scene.effect == EffectId::Studio)
                                .then(|| config.scene.studio_stack.clone()),
                            zone_overrides: config.scene.zone_overrides.clone(),
                        };
                        if let Some(slot) = config.presets.iter_mut().find(|p| p.id == id) {
                            *slot = preset;
                        } else if config.presets.len() < 24 {
                            config.presets.push(preset);
                        }
                        config.active_preset = Some(id);
                        trial = None;
                        dirty_save = true;
                    }
                }
                EngineCommand::DeletePreset(pid) => {
                    if !matches!(pid.as_str(), "silent" | "balanced" | "gaming" | "night") {
                        config.presets.retain(|p| p.id != pid);
                        if config.active_preset.as_deref() == Some(pid.as_str()) {
                            config.active_preset = None;
                        }
                        dirty_save = true;
                    }
                }
                EngineCommand::ImportPresetJson(raw) => match import_preset_json(&raw) {
                    Ok(mut preset) => {
                        if !config.fan_curves.contains_key(&preset.fan_curve) {
                            preset.fan_curve = "balanced".to_string();
                        }
                        let name = preset.name.clone();
                        if let Some(slot) = config.presets.iter_mut().find(|p| p.id == preset.id) {
                            *slot = preset;
                        } else if config.presets.len() < 24 {
                            config.presets.push(preset);
                        }
                        last_notice = Some(format!("Imported profile \"{name}\""));
                        dirty_save = true;
                    }
                    Err(e) => {
                        last_notice = Some(format!("Profile import failed: {e}"));
                    }
                },
                EngineCommand::SelectFanCurve(name) => {
                    if config.fan_curves.contains_key(&name) {
                        config.active_curve = name;
                        config.active_preset = None;
                        dirty_save = trial.is_none();
                    }
                }
                EngineCommand::UpdateFanCurve { name, mut points } => {
                    for pt in &mut points {
                        pt.duty = pt.duty.clamp(crate::config::MIN_FAN_DUTY, 100);
                    }
                    points.sort_by_key(|p| p.temp);
                    config.fan_curves.insert(name, points);
                    dirty_save = true;
                }
                EngineCommand::ResetFanCurve(name) => {
                    let defaults = default_curves();
                    if let Some(pts) = defaults.get(&name) {
                        config.fan_curves.insert(name, pts.clone());
                        dirty_save = true;
                    }
                }
                EngineCommand::SetFanChannelMode { channel_id, mode } => {
                    if mode == FanChannelMode::Auto {
                        config.fan_channels.remove(&channel_id);
                    } else {
                        config.fan_channels.insert(channel_id, mode);
                    }
                    dirty_save = true;
                }
                EngineCommand::SetFanHysteresis(hyst_c) => {
                    config.settings.fan_hysteresis_c = hyst_c.clamp(0.0, 10.0);
                    dirty_save = true;
                }
                EngineCommand::StartSleepTimer(minutes) => {
                    if minutes == 0 {
                        if sleep_timer.take().is_some() {
                            last_notice = Some("Sleep timer cancelled.".to_string());
                            push_activity(&mut activity_log, "sleep", "Sleep timer cancelled");
                        }
                    } else {
                        let mins = minutes.min(480);
                        sleep_timer = Some(SleepTimer::start(cmd_now, mins));
                        last_notice = Some(format!("Sleep timer: {mins} min"));
                        push_activity(
                            &mut activity_log,
                            "sleep",
                            format!("Sleep timer set for {mins} min"),
                        );
                    }
                }
                EngineCommand::CancelSleepTimer => {
                    if sleep_timer.take().is_some() {
                        last_notice = Some("Sleep timer cancelled.".to_string());
                        push_activity(&mut activity_log, "sleep", "Sleep timer cancelled");
                    }
                }
                EngineCommand::StartCoolingRecording => {
                    let note = format!("Curve: {}", config.active_curve);
                    match cooling_recorder.start(note) {
                        Ok(_) => {
                            cooling_dirty = true;
                            last_notice = Some("Cooling recording started.".to_string());
                        }
                        Err(e) => {
                            last_notice = Some(format!("Could not start recording: {e}"));
                        }
                    }
                }
                EngineCommand::StopCoolingRecording => match cooling_recorder.stop() {
                    Ok(sess) => {
                        cooling_dirty = true;
                        last_notice = Some(format!(
                            "Saved cooling recording ({} samples).",
                            sess.samples.len()
                        ));
                    }
                    Err(e) => {
                        last_notice = Some(format!("Could not stop recording: {e}"));
                    }
                },
                EngineCommand::ExportCoolingCsv => {
                    let target_id = cooling_recorder
                        .active_session()
                        .map(|s| s.id.clone())
                        .or_else(|| cooling_recorder.sessions().last().map(|s| s.id.clone()));
                    match target_id {
                        Some(id) => match cooling_recorder
                            .export_csv_to_file(&id, config_writer.store().dir())
                        {
                            Ok(path) => {
                                last_notice =
                                    Some(format!("Exported cooling CSV to {}", path.display()));
                            }
                            Err(e) => {
                                last_notice = Some(format!("CSV export failed: {e}"));
                            }
                        },
                        None => {
                            last_notice =
                                Some("No cooling recording to export yet.".to_string());
                        }
                    }
                }
                EngineCommand::StartFanTune => {
                    if fan_tune.as_ref().is_some_and(FanTune::is_running) {
                        // Already running.
                    } else if !sensors.lhm_connected {
                        last_notice = Some(
                            "Fan auto-tune needs LibreHardwareMonitor running, so Airglow can read \
                             fan speeds and temperatures."
                                .to_string(),
                        );
                    } else {
                        let mut tested = Vec::new();
                        let mut untested = 0usize;
                        for ch in &sensors.lhm_fan_channels {
                            let mode = config
                                .fan_channels
                                .get(&ch.id)
                                .copied()
                                .unwrap_or(FanChannelMode::Auto);
                            if mode != FanChannelMode::Curve || ch.is_pump {
                                continue;
                            }
                            if ch.rpm.is_some_and(|r| r > 0) {
                                tested.push(TuneChannelSpec {
                                    id: ch.id.clone(),
                                    name: ch.name.clone(),
                                });
                            } else {
                                untested += 1;
                            }
                        }
                        fan_tune_hub_names = hw_fan_rpms
                            .iter()
                            .filter(|(_, rpm)| *rpm > 0)
                            .map(|(name, _)| name.clone())
                            .collect();
                        if !fan_tune_hub_names.is_empty() {
                            tested.push(TuneChannelSpec {
                                id: TUNE_HUB_ID.to_string(),
                                name: "Hub fans".to_string(),
                            });
                        }
                        if tested.is_empty() && untested == 0 {
                            last_notice = Some(
                                "No fans follow the fan curve. Set fan channels to Curve on the \
                                 Fans page first."
                                    .to_string(),
                            );
                        } else {
                            let tune = FanTune::start(tested, untested, cmd_now);
                            fan_tune_arc = Arc::new(tune.status());
                            fan_tune = Some(tune);
                            push_activity(&mut activity_log, "fans", "Fan auto-tune started");
                        }
                    }
                }
                EngineCommand::CancelFanTune => {
                    if let Some(tune) = fan_tune.as_mut()
                        && tune.is_running()
                    {
                        tune.cancel("Cancelled. Fans are back on their normal settings.");
                        fan_tune_arc = Arc::new(tune.status());
                        push_activity(&mut activity_log, "fans", "Fan auto-tune cancelled");
                    }
                }
                EngineCommand::FanTuneStartLoadNow => {
                    if let Some(tune) = fan_tune.as_mut() {
                        tune.start_load_now(cmd_now);
                        fan_tune_arc = Arc::new(tune.status());
                    }
                }
                EngineCommand::ApplyFanTune => {
                    if let Some(tune) = fan_tune.as_mut()
                        && let Some(result) = tune.result()
                    {
                        config
                            .fan_curves
                            .insert(TUNED_CURVE.to_string(), result.curve.clone());
                        config.active_curve = TUNED_CURVE.to_string();
                        config.active_preset = None;
                        dirty_save = trial.is_none();
                        tune.saved_curve = true;
                        fan_tune_arc = Arc::new(tune.status());
                        last_notice = Some("The Tuned fan curve is now active.".to_string());
                        push_activity(&mut activity_log, "fans", "Tuned fan curve applied");
                    }
                }
                EngineCommand::DismissFanTune => {
                    if !fan_tune.as_ref().is_some_and(FanTune::is_running) {
                        fan_tune = None;
                        fan_tune_arc = Arc::new(FanTuneStatus::default());
                    }
                }
                EngineCommand::UpdateSettings(mut settings) => {
                    let rescan = settings.openrgb_enabled != config.settings.openrgb_enabled
                        || settings.openrgb_host != config.settings.openrgb_host
                        || settings.openrgb_port != config.settings.openrgb_port;
                    let ipc_changed = settings.ipc_enabled != config.settings.ipc_enabled;
                    settings.fan_failsafe_duty = settings
                        .fan_failsafe_duty
                        .clamp(crate::config::MIN_FAN_DUTY, 100);
                    settings.fan_hysteresis_c = settings.fan_hysteresis_c.clamp(0.0, 10.0);
                    if settings.start_with_windows != config.settings.start_with_windows
                        && let Err(e) = system::set_autostart(settings.start_with_windows)
                    {
                        last_notice = Some(format!("Autostart update failed: {e}"));
                    }
                    let lhm_changed = settings.lhm_url != config.settings.lhm_url
                        || settings.demo_mode != config.settings.demo_mode;
                    {
                        let (lock, cvar) = &*shared_cfg;
                        if let Ok(mut cfg) = lock.lock() {
                            cfg.lhm_url = settings.lhm_url.clone();
                            cfg.demo_mode = settings.demo_mode;
                            cfg.fan_failsafe_duty = settings.fan_failsafe_duty;
                            if lhm_changed {
                                cfg.lhm_reset_gen = cfg.lhm_reset_gen.wrapping_add(1);
                                cvar.notify_one();
                            }
                        }
                    }
                    config.settings = settings;
                    config.settings.start_with_windows = system::is_autostart_enabled();
                    if ipc_changed {
                        if config.settings.ipc_enabled {
                            if ipc_handle.is_none() {
                                ipc_handle = spawn_ipc_if_enabled(
                                    config_writer.store(),
                                    true,
                                    ipc_ctx.as_ref(),
                                    &mut last_notice,
                                    &mut activity_log,
                                );
                            }
                        } else {
                            if let Some(mut handle) = ipc_handle.take() {
                                handle.shutdown();
                            }
                            ipc_state.clear_overrides();
                        }
                    }
                    if rescan {
                        let (lock, cvar) = &*hw_desired;
                        if let Ok(mut hw) = lock.lock() {
                            hw.openrgb_enabled = config.settings.openrgb_enabled;
                            hw.openrgb_host = config.settings.openrgb_host.clone();
                            hw.openrgb_port = config.settings.openrgb_port;
                            hw.openrgb_cfg_gen = hw.openrgb_cfg_gen.wrapping_add(1);
                            hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                    dirty_save = true;
                }
                EngineCommand::UpdateAppearance(appearance) => {
                    config.appearance = appearance.normalized();
                    dirty_save = true;
                }
                EngineCommand::UpdateWindowState(ws) => {
                    config.window_state = ws.normalized();
                    if !autosave_suppressed {
                        dirty_save = true;
                    }
                }
                EngineCommand::SaveLook(name) => {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        let id = slugify(trimmed, &format!("look-{tick_count}"));
                        let look = SavedLook {
                            id: id.clone(),
                            name: trimmed.to_string(),
                            design: config.settings.design,
                            accent_override: config.appearance.accent_override,
                            rig_style: config.appearance.rig_style,
                            firefly_particles: config.appearance.firefly_particles,
                        };
                        if let Some(slot) = config.saved_looks.iter_mut().find(|l| l.id == id) {
                            *slot = look;
                        } else if config.saved_looks.len() < 24 {
                            config.saved_looks.push(look);
                        }
                        last_notice = Some(format!("Saved look \"{trimmed}\""));
                        push_activity(
                            &mut activity_log,
                            "appearance",
                            format!("Saved look \"{trimmed}\""),
                        );
                        dirty_save = true;
                    }
                }
                EngineCommand::ApplyLook(id) => {
                    if let Some(look) = config.saved_looks.iter().find(|l| l.id == id).cloned() {
                        config.settings.design = look.design;
                        config.appearance.accent_override = look.accent_override;
                        config.appearance.rig_style = look.rig_style;
                        config.appearance.firefly_particles = look.firefly_particles;
                        last_notice = Some(format!("Applied look \"{}\"", look.name));
                        push_activity(
                            &mut activity_log,
                            "appearance",
                            format!("Applied look \"{}\"", look.name),
                        );
                        dirty_save = true;
                    }
                }
                EngineCommand::DeleteLook(id) => {
                    let before = config.saved_looks.len();
                    config.saved_looks.retain(|l| l.id != id);
                    if config.saved_looks.len() != before {
                        last_notice = Some("Deleted saved look.".to_string());
                        dirty_save = true;
                    }
                }
                EngineCommand::SetDesign(design) => {
                    config.settings.design = design;
                    dirty_save = true;
                }
                EngineCommand::SetTempUnit(unit) => {
                    config.settings.temp_unit = unit;
                    dirty_save = true;
                }
                EngineCommand::SetStartWithWindows(enabled) => {
                    match system::set_autostart(enabled) {
                        Ok(()) => {
                            config.settings.start_with_windows = system::is_autostart_enabled();
                            last_notice = Some(if enabled {
                                "Airglow will start with Windows.".to_string()
                            } else {
                                "Removed Airglow from Windows startup.".to_string()
                            });
                            dirty_save = true;
                        }
                        Err(e) => {
                            last_notice = Some(format!("Autostart update failed: {e}"));
                        }
                    }
                }
                EngineCommand::ToggleZone(zid) => {
                    if let Some(z) = config.zones.iter_mut().find(|z| z.id == zid) {
                        z.enabled = !z.enabled;
                        pending_crossfade = Some(cmd_now);
                        dirty_save = true;
                    }
                }
                EngineCommand::IdentifyZone(zid) => {
                    identify_target =
                        Some((zid, Instant::now() + Duration::from_secs_f32(IDENTIFY_SECS)));
                }
                EngineCommand::UpdateZone(updated) => {
                    if let Some(slot) = config.zones.iter_mut().find(|z| z.id == updated.id) {
                        *slot = updated;
                        zones_dirty = true;
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        dirty_save = true;
                    }
                }
                EngineCommand::UpdateZoneLayout { zone_id, x, y } => {
                    if let Some((idx, z)) = config
                        .zones
                        .iter_mut()
                        .enumerate()
                        .find(|(_, z)| z.id == zone_id)
                    {
                        let (ox, oy) = z.layout.center();
                        let cx = x.clamp(0.08, CANVAS_W - 0.08);
                        let cy = y.clamp(0.08, CANVAS_H - 0.08);
                        if (cx - ox).abs() > f32::EPSILON || (cy - oy).abs() > f32::EPSILON {
                            z.layout.set_center(cx, cy);
                            if !zones_dirty && idx < cached_geoms.len() {
                                // Rebuild just this zone so a dragged layout matches a fresh load exactly.
                                cached_geoms[idx] = ZoneGeometry::from_layout(z);
                                zone_layout_moved = true;
                            } else {
                                zones_dirty = true;
                            }
                            dirty_save = true;
                        }
                    }
                }
                EngineCommand::CycleZoneColorOrder(zid) => {
                    if let Some(z) = config.zones.iter_mut().find(|z| z.id == zid) {
                        z.color_order = cycle_order(z.color_order);
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        dirty_save = true;
                    }
                }
                EngineCommand::AddAutomation(rule) => {
                    config.automations.push(rule);
                    dirty_save = true;
                }
                EngineCommand::UpdateAutomation(updated) => {
                    if let Some(slot) = config.automations.iter_mut().find(|r| r.id == updated.id) {
                        *slot = updated;
                        dirty_save = true;
                    }
                }
                EngineCommand::ToggleAutomation(id) => {
                    if let Some(r) = config.automations.iter_mut().find(|r| r.id == id) {
                        r.enabled = !r.enabled;
                        dirty_save = true;
                    }
                }
                EngineCommand::DeleteAutomation(id) => {
                    config.automations.retain(|r| r.id != id);
                    dirty_save = true;
                }
                EngineCommand::MoveAutomation { id, up } => {
                    if let Some(pos) = config.automations.iter().position(|r| r.id == id) {
                        if up && pos > 0 {
                            config.automations.swap(pos, pos - 1);
                        } else if !up && pos + 1 < config.automations.len() {
                            config.automations.swap(pos, pos + 1);
                        }
                        dirty_save = true;
                    }
                }
                EngineCommand::SetAutomationsPaused(paused) => {
                    config.automations_paused = paused;
                    dirty_save = true;
                }
                EngineCommand::CloseConflictingApp(name) => {
                    match system::close_conflicting_process(&name) {
                        Ok(res) => {
                            if !res.closed.is_empty() {
                                last_notice = Some(format!(
                                    "Closed {name} ({}).",
                                    res.closed.join(", ")
                                ));
                                conflicts.retain(|c| !c.name.eq_ignore_ascii_case(&name));
                                if conflicts != *conflicts_arc {
                                    conflicts_arc = Arc::new(conflicts.clone());
                                }
                            } else if !res.services.is_empty() {
                                last_notice = Some(format!(
                                    "{name} runs as a Windows service ({}); stop it in Services.",
                                    res.services.join(", ")
                                ));
                            } else if !res.failed.is_empty() {
                                last_notice = Some(format!(
                                    "Could not close {name} (try running as administrator)."
                                ));
                            } else {
                                last_notice = Some(format!("{name} is no longer running."));
                            }
                        }
                        Err(e) => {
                            last_notice = Some(format!("Could not close {name}: {e}"));
                        }
                    }
                }
                EngineCommand::ImportPythonSettings => {
                    match migrate::default_python_airglow_dir() {
                        Some(dir) if dir.is_dir() => match migrate::import_python_airglow(&dir) {
                            Ok(migrated) => {
                                let zc = migrated.zones.len();
                                let pc = migrated.presets.len();
                                let fc = migrated.fan_channels.len();
                                let prev_openrgb = (
                                    config.settings.openrgb_enabled,
                                    config.settings.openrgb_host.clone(),
                                    config.settings.openrgb_port,
                                );
                                apply_migrated_data(&mut config, &migrated);
                                config.normalize();
                                zones_dirty = true;
                                autosave_suppressed = false;
                                pending_crossfade = Some(cmd_now);
                                lhm_auth = migrate::load_lhm_auth_header();
                                {
                                    let (lock, cvar) = &*shared_cfg;
                                    if let Ok(mut wcfg) = lock.lock() {
                                        wcfg.lhm_url = config.settings.lhm_url.clone();
                                        wcfg.demo_mode = config.settings.demo_mode;
                                        wcfg.lhm_auth = lhm_auth.clone();
                                        wcfg.fan_failsafe_duty = config.settings.fan_failsafe_duty;
                                        wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                                        cvar.notify_one();
                                    }
                                }
                                let openrgb_changed = config.settings.openrgb_enabled
                                    != prev_openrgb.0
                                    || config.settings.openrgb_host != prev_openrgb.1
                                    || config.settings.openrgb_port != prev_openrgb.2;
                                if openrgb_changed {
                                    let (lock, cvar) = &*hw_desired;
                                    if let Ok(mut hw) = lock.lock() {
                                        hw.openrgb_enabled = config.settings.openrgb_enabled;
                                        hw.openrgb_host = config.settings.openrgb_host.clone();
                                        hw.openrgb_port = config.settings.openrgb_port;
                                        hw.openrgb_cfg_gen = hw.openrgb_cfg_gen.wrapping_add(1);
                                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                                        cvar.notify_one();
                                    }
                                }
                                if save_config_sync_with_notice(
                                    &mut config_writer,
                                    &config,
                                    &mut last_notice,
                                    &mut activity_log,
                                ) {
                                    dirty_save = false;
                                    last_save = Instant::now();
                                    let mut msg = format!(
                                        "Imported Python Airglow settings ({zc} zones, {pc} presets, {fc} fan channels)."
                                    );
                                    if !migrated.warnings.is_empty() {
                                        msg.push_str(" Warnings: ");
                                        msg.push_str(&migrated.warnings.join("; "));
                                    }
                                    last_notice = Some(msg);
                                }
                            }
                            Err(e) => {
                                last_notice = Some(format!("Import failed: {e}"));
                            }
                        },
                        _ => {
                            last_notice =
                                Some("No Python Airglow folder found in %APPDATA%\\Airglow.".to_string());
                        }
                    }
                }
                EngineCommand::ExportDiagnostics => {
                    let summary = serde_json::json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "settings": &config.settings,
                        "active_curve": &config.active_curve,
                        "active_preset": &config.active_preset,
                        "zones_count": config.zones.len(),
                        "presets_count": config.presets.len(),
                        "automations_count": config.automations.len(),
                        "lhm_connected": sensors.lhm_connected,
                        "lhm_auth_configured": lhm_auth.is_some(),
                        "lhm_fan_channels": sensors.lhm_fan_channels.len(),
                        "cpu_name": &sensors.cpu_name,
                        "gpu_name": &sensors.gpu_name,
                        "cpu_temp": sensors.cpu_temp,
                        "gpu_temp": sensors.gpu_temp,
                        "openrgb": {
                            "connected": openrgb_status.connected,
                            "controller_count": openrgb_status.controller_count,
                            "message": &openrgb_status.message,
                        },
                        "hid_devices": hid_devices.iter().map(|d| serde_json::json!({
                            "id": d.id, "name": d.name, "online": d.online, "note": d.note
                        })).collect::<Vec<_>>(),
                        "conflicts": &conflicts,
                    });
                    match system::export_diagnostics_report(config_writer.store().dir(), &summary) {
                        Ok(path) => {
                            last_notice = Some(format!(
                                "Saved diagnostics report to {}",
                                path.display()
                            ));
                        }
                        Err(e) => {
                            last_notice = Some(format!("Diagnostics export failed: {e}"));
                        }
                    }
                }
                EngineCommand::ExportRigBundle => match system::export_rig_bundle(&config) {
                    Ok(path) => {
                        last_notice =
                            Some(format!("Exported rig backup to {}", path.display()));
                        push_activity(&mut activity_log, "system", "Exported rig backup");
                    }
                    Err(e) => {
                        last_notice = Some(format!("Rig backup export failed: {e}"));
                    }
                },
                EngineCommand::ImportRigBundle(raw_path) => {
                    let trimmed = raw_path.trim().trim_matches('"').trim();
                    if trimmed.is_empty() {
                        last_notice =
                            Some("Enter a path to an Airglow rig backup JSON file.".to_string());
                    } else {
                        match system::import_rig_bundle(std::path::Path::new(trimmed)) {
                            Ok(mut imported) => {
                                // A backup is only ever a rig layout. It must not redirect where
                                // Airglow sends credentials or LEDs, or switch the IPC server on.
                                imported.settings.lhm_url = config.settings.lhm_url.clone();
                                imported.settings.openrgb_host =
                                    config.settings.openrgb_host.clone();
                                imported.settings.openrgb_port = config.settings.openrgb_port;
                                imported.settings.ipc_enabled = config.settings.ipc_enabled;
                                let rescan = imported.settings.openrgb_enabled
                                    != config.settings.openrgb_enabled
                                    || imported.settings.openrgb_host
                                        != config.settings.openrgb_host
                                    || imported.settings.openrgb_port
                                        != config.settings.openrgb_port;
                                let ipc_changed =
                                    imported.settings.ipc_enabled != config.settings.ipc_enabled;
                                let demo_changed =
                                    imported.settings.demo_mode != config.settings.demo_mode;
                                imported.settings.start_with_windows =
                                    system::is_autostart_enabled();
                                imported.normalize();
                                config = imported;
                                trial = None;
                                zones_dirty = true;
                                autosave_suppressed = false;
                                pending_crossfade = Some(cmd_now);
                                {
                                    let (lock, cvar) = &*shared_cfg;
                                    if let Ok(mut wcfg) = lock.lock() {
                                        wcfg.lhm_url = config.settings.lhm_url.clone();
                                        wcfg.demo_mode = config.settings.demo_mode;
                                        wcfg.fan_failsafe_duty = config.settings.fan_failsafe_duty;
                                        if demo_changed {
                                            wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                                            cvar.notify_one();
                                        }
                                    }
                                }
                                if ipc_changed {
                                    if config.settings.ipc_enabled {
                                        if ipc_handle.is_none() {
                                            ipc_handle = spawn_ipc_if_enabled(
                                                config_writer.store(),
                                                true,
                                                ipc_ctx.as_ref(),
                                                &mut last_notice,
                                                &mut activity_log,
                                            );
                                        }
                                    } else {
                                        if let Some(mut handle) = ipc_handle.take() {
                                            handle.shutdown();
                                        }
                                        ipc_state.clear_overrides();
                                    }
                                }
                                if rescan {
                                    let (lock, cvar) = &*hw_desired;
                                    if let Ok(mut hw) = lock.lock() {
                                        hw.openrgb_enabled = config.settings.openrgb_enabled;
                                        hw.openrgb_host = config.settings.openrgb_host.clone();
                                        hw.openrgb_port = config.settings.openrgb_port;
                                        hw.openrgb_cfg_gen = hw.openrgb_cfg_gen.wrapping_add(1);
                                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                                        cvar.notify_one();
                                    }
                                }
                                if save_config_sync_with_notice(
                                    &mut config_writer,
                                    &config,
                                    &mut last_notice,
                                    &mut activity_log,
                                ) {
                                    dirty_save = false;
                                    last_save = Instant::now();
                                    last_notice =
                                        Some(format!("Restored rig backup from {trimmed}"));
                                    push_activity(
                                        &mut activity_log,
                                        "system",
                                        "Restored rig backup",
                                    );
                                }
                            }
                            Err(e) => {
                                last_notice = Some(format!("Rig backup import failed: {e}"));
                            }
                        }
                    }
                }
                EngineCommand::OpenUrl(url) => {
                    if let Err(e) = system::open_url(&url) {
                        last_notice = Some(format!("Could not open URL: {e}"));
                    }
                }
                EngineCommand::OpenConfigFolder => {
                    if let Err(e) = system::open_config_folder() {
                        last_notice = Some(format!("Could not open config folder: {e}"));
                    }
                }
                EngineCommand::CheckForUpdates => {
                    if !matches!(
                        update_status,
                        UpdateStatus::Checking | UpdateStatus::Downloading { .. }
                    ) {
                        auto_update_checked = true;
                        update_status = UpdateStatus::Checking;
                        spawn_update_check(config.update_channel, update_tx.clone());
                    }
                }
                EngineCommand::DownloadAndStageUpdate => {
                    if let UpdateStatus::Available {
                        latest,
                        exe_url,
                        sha256_url,
                        ..
                    } = update_status.clone()
                    {
                        if let Some(url) = exe_url {
                            update_status = UpdateStatus::Downloading {
                                latest: latest.clone(),
                                progress_pct: 0,
                            };
                            spawn_update_download(url, sha256_url, latest, update_tx.clone());
                        } else {
                            let msg = "This release has no Airglow.exe asset — open GitHub Releases to download manually.".to_string();
                            update_status = UpdateStatus::Error(msg.clone());
                            last_notice = Some(msg);
                        }
                    }
                }
                EngineCommand::ApplyStagedUpdateAndRestart => {
                    if let UpdateStatus::ReadyToRestart { staged_exe, .. } = update_status.clone() {
                        match updates::apply_staged_update_and_restart(&staged_exe) {
                            Ok(()) => {
                                last_notice = Some("Restarting to apply update…".to_string());
                                if !autosave_suppressed {
                                    dirty_save = true;
                                }
                                shutdown = true;
                                exit_after_shutdown = true;
                            }
                            Err(e) => {
                                let msg = format!("Could not launch updater: {e}");
                                update_status = UpdateStatus::Error(msg.clone());
                                last_notice = Some(msg);
                            }
                        }
                    }
                }
                EngineCommand::SetUpdateChannel(channel) => {
                    if config.update_channel != channel {
                        config.update_channel = channel;
                        dirty_save = true;
                    }
                }
                EngineCommand::SetAutoCheckUpdates(enabled) => {
                    if config.auto_check_updates != enabled {
                        config.auto_check_updates = enabled;
                        dirty_save = true;
                    }
                }
                EngineCommand::SetFullscreenFillWidth(fill) => {
                    if config.fullscreen_fill_width != fill {
                        config.fullscreen_fill_width = fill;
                        dirty_save = true;
                    }
                }
                EngineCommand::SetUiScalePct(pct) => {
                    autosave_suppressed = false;
                    if trial.is_none() {
                        let _ = config_writer.flush();
                    }
                    apply_set_ui_scale_pct(
                        &mut config,
                        pct,
                        config_writer.store(),
                        trial.is_some(),
                        &mut dirty_save,
                        &mut last_save,
                        &watch_tx,
                        &mut last_notice,
                        &mut activity_log,
                    );
                }
                EngineCommand::AddOverviewTile(kind) => {
                    let label = kind.label().to_string();
                    config.add_overview_tile(kind);
                    last_notice = Some(format!("Added \"{label}\" tile to Overview."));
                    dirty_save = true;
                }
                EngineCommand::RemoveOverviewTile(id) => {
                    if config.remove_overview_tile(&id) {
                        dirty_save = true;
                    }
                }
                EngineCommand::MoveOverviewTile { id, delta } => {
                    if config.move_overview_tile(&id, delta) {
                        dirty_save = true;
                    }
                }
                EngineCommand::ReorderOverviewTile { id, to_index } => {
                    if config.reorder_overview_tile_to(&id, to_index) {
                        dirty_save = true;
                    }
                }
                EngineCommand::ResizeOverviewTile { id, span, rows } => {
                    if config.resize_overview_tile(&id, span, rows) {
                        dirty_save = true;
                    }
                }
                EngineCommand::CycleOverviewTileSpan(id) => {
                    if config.cycle_overview_tile_span(&id).is_some() {
                        dirty_save = true;
                    }
                }
                EngineCommand::ToggleOverviewTileTall(id) => {
                    if config.toggle_overview_tile_tall(&id).is_some() {
                        dirty_save = true;
                    }
                }
                EngineCommand::CycleOverviewTileStyle(id) => {
                    if config.cycle_overview_tile_style(&id).is_some() {
                        dirty_save = true;
                    }
                }
                EngineCommand::ResetActiveWorkspace => {
                    config.reset_active_workspace();
                    last_notice = Some(format!(
                        "Reset \"{}\" layout to defaults.",
                        config.active_workspace().name
                    ));
                    dirty_save = true;
                }
                EngineCommand::SwitchWorkspace(id) => {
                    if config.switch_workspace(&id) {
                        dirty_save = true;
                    }
                }
                EngineCommand::CreateWorkspace { name, template_id } => {
                    config.create_workspace(&name, template_id.as_deref());
                    last_notice = Some(format!(
                        "Created workspace \"{}\".",
                        config.active_workspace().name
                    ));
                    dirty_save = true;
                }
                EngineCommand::RenameWorkspace { id, name } => {
                    if config.rename_workspace(&id, &name) {
                        dirty_save = true;
                    }
                }
                EngineCommand::DeleteWorkspace(id) => {
                    if config.delete_workspace(&id) {
                        last_notice = Some("Deleted workspace.".to_string());
                        dirty_save = true;
                    }
                }
                EngineCommand::ClearNotice => {
                    last_notice = None;
                    loaded_from_corrupt = false;
                }
                EngineCommand::RescanHardware => {
                    let (lock, cvar) = &*hw_desired;
                    if let Ok(mut hw) = lock.lock() {
                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                        cvar.notify_one();
                    }
                    let (slock, scvar) = &*shared_cfg;
                    if let Ok(mut wcfg) = slock.lock() {
                        wcfg.force_conflict_scan_gen =
                            wcfg.force_conflict_scan_gen.wrapping_add(1);
                        wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                        scvar.notify_one();
                    }
                }
                EngineCommand::SetIpcEnabled(enabled) => {
                    autosave_suppressed = false;
                    config.settings.ipc_enabled = enabled;
                    dirty_save = true;
                    if enabled {
                        if hardware_output_disabled() {
                            last_notice = Some(
                                "Localhost IPC stays disabled while AIRGLOW_NO_HARDWARE is set."
                                    .to_string(),
                            );
                        } else if ipc_handle.is_none() {
                            let prev_notice = last_notice.clone();
                            ipc_handle = spawn_ipc_if_enabled(
                                config_writer.store(),
                                true,
                                ipc_ctx.as_ref(),
                                &mut last_notice,
                                &mut activity_log,
                            );
                            if ipc_handle.is_some() {
                                last_notice = Some(
                                    "Localhost IPC server enabled (127.0.0.1:17421).".to_string(),
                                );
                                push_activity(
                                    &mut activity_log,
                                    "ipc",
                                    "Localhost IPC server enabled",
                                );
                            } else if ipc_ctx.is_some() && last_notice == prev_notice {
                                last_notice = Some(
                                    "Could not bind localhost IPC server (127.0.0.1:17421)."
                                        .to_string(),
                                );
                            }
                        } else {
                            last_notice = Some(
                                "Localhost IPC server enabled (127.0.0.1:17421).".to_string(),
                            );
                        }
                    } else {
                        if let Some(mut handle) = ipc_handle.take() {
                            handle.shutdown();
                        }
                        ipc_state.clear_overrides();
                        last_notice = Some("Localhost IPC server disabled.".to_string());
                        push_activity(
                            &mut activity_log,
                            "ipc",
                            "Localhost IPC server disabled",
                        );
                    }
                }
                EngineCommand::IpcApplyPreset { name, reply } => {
                    if let Some(preset) = ipc::match_preset(&config.presets, &name).cloned() {
                        trial = None;
                        ipc_state.clear_overrides();
                        pending_crossfade = Some(cmd_now);
                        let pname = preset.name.clone();
                        apply_preset_to_scene(&mut config.scene, &preset);
                        if config.fan_curves.contains_key(&preset.fan_curve) {
                            config.active_curve = preset.fan_curve;
                        }
                        config.active_preset = Some(preset.id);
                        push_activity(
                            &mut activity_log,
                            "ipc",
                            format!("IPC applied profile \"{pname}\""),
                        );
                        dirty_save = true;
                        pending_ipc_replies
                            .push((reply, IpcCommandReply::PresetApplied { active_preset: pname }));
                    } else {
                        let presets = config.presets.iter().map(|p| p.name.clone()).collect();
                        pending_ipc_replies.push((
                            reply,
                            IpcCommandReply::PresetNotFound {
                                query: name,
                                presets,
                            },
                        ));
                    }
                }
                EngineCommand::IpcApplyPalette { palette, reply } => {
                    pending_crossfade = Some(cmd_now);
                    ipc_state.mode = IpcLightingMode::Ambient;
                    ipc_state.palette_override = Some(palette);
                    let effective_brightness =
                        palette.brightness.unwrap_or(config.scene.brightness);
                    push_activity(
                        &mut activity_log,
                        "ipc",
                        format!(
                            "IPC ambient palette {} / {}",
                            crate::config::format_hex_rgb(palette.primary),
                            crate::config::format_hex_rgb(palette.secondary)
                        ),
                    );
                    pending_ipc_replies.push((
                        reply,
                        IpcCommandReply::PaletteApplied {
                            mode: ipc_state.mode,
                            primary: palette.primary,
                            secondary: palette.secondary,
                            brightness: effective_brightness,
                        },
                    ));
                }
                EngineCommand::IpcSetMode { mode, reply } => {
                    if ipc_state.mode != mode {
                        pending_crossfade = Some(cmd_now);
                    }
                    ipc_state.mode = mode;
                    if mode == IpcLightingMode::Normal {
                        ipc_state.palette_override = None;
                    }
                    push_activity(
                        &mut activity_log,
                        "ipc",
                        format!("IPC mode: {}", mode.as_str()),
                    );
                    let active_preset = ipc::active_preset_display_name(
                        config.active_preset.as_deref(),
                        &config.presets,
                    );
                    pending_ipc_replies.push((
                        reply,
                        IpcCommandReply::ModeApplied {
                            mode,
                            active_preset,
                        },
                    ));
                }
            }
            if !is_background_cmd && dirty_save {
                autosave_suppressed = false;
            }
        }

        if shutdown {
            if let Some(mut handle) = ipc_handle.take() {
                handle.shutdown();
            }
            {
                let (lock, cvar) = &*shared_cfg;
                if let Ok(mut wcfg) = lock.lock() {
                    wcfg.stop = true;
                    cvar.notify_one();
                }
            }
            audio_analyzer.stop();
            if cooling_recorder.is_recording() {
                let _ = cooling_recorder.stop();
            }
            {
                let (lock, cvar) = &*hw_desired;
                if let Ok(mut hw) = lock.lock() {
                    hw.shutdown = true;
                    cvar.notify_one();
                }
            }
            // Finish any background write first; if it failed, or a change is still unsaved,
            // write the current config synchronously before exiting.
            let background_ok = config_writer.flush().is_ok();
            if (dirty_save || !background_ok) && !autosave_suppressed && trial.is_none() {
                let _ = save_config_sync_with_notice(
                    &mut config_writer,
                    &config,
                    &mut last_notice,
                    &mut activity_log,
                );
            }
            if let Some(worker) = hw_worker {
                let _ = worker.join();
            }
            if let Some(worker) = sensor_worker {
                let _ = worker.join();
            }
            if exit_after_shutdown {
                std::process::exit(0);
            }
            break;
        }

        while let Ok(next_status) = update_rx.try_recv() {
            match &next_status {
                UpdateStatus::Available { latest, .. } => {
                    push_activity(
                        &mut activity_log,
                        "update",
                        format!("Airglow v{latest} available"),
                    );
                }
                UpdateStatus::ReadyToRestart { latest, .. } => {
                    last_notice = Some(format!(
                        "Airglow v{latest} downloaded — restart to apply."
                    ));
                    push_activity(
                        &mut activity_log,
                        "update",
                        format!("Airglow v{latest} staged and ready to restart"),
                    );
                }
                UpdateStatus::Error(msg) => {
                    push_activity(&mut activity_log, "update", format!("Update error: {msg}"));
                }
                _ => {}
            }
            update_status = next_status;
        }

        let now = Instant::now();
        let uptime = now.saturating_duration_since(started);
        if !auto_update_checked
            && config.auto_check_updates
            && uptime >= Duration::from_secs(10)
            && matches!(update_status, UpdateStatus::Idle)
        {
            auto_update_checked = true;
            update_status = UpdateStatus::Checking;
            spawn_update_check(config.update_channel, update_tx.clone());
        }

        let raw_dt = now.duration_since(last_frame_time).as_secs_f64();
        // Clamp animation step to <= 100ms so sleep/hibernate/hitches never teleport clocks (M11)
        let dt = raw_dt.clamp(0.001, 0.1);
        last_frame_time = now;
        let instant_fps = (1.0 / (raw_dt.max(0.001) as f32)).clamp(1.0, 120.0);
        smoothed_fps = smoothed_fps * 0.8 + instant_fps * 0.2;

        let mut got_sensor_tick = false;
        let mut cpu_t_dirty = false;
        let mut gpu_t_dirty = false;
        let mut ssd_t_dirty = false;
        let mut net_dirty = false;
        let mut cpu_p_dirty = false;
        let mut gpu_p_dirty = false;
        let mut load_dirty = false;
        let mut cost_dirty = false;
        while let Ok(report) = sensor_rx.try_recv() {
            last_sensor_report = Some(now);
            sensors = report.sensors;
            if let Some(exes) = report.exes {
                running_exes = exes;
            }
            if let Some(new_conflicts) = report.conflicts
                && new_conflicts != *conflicts_arc
            {
                conflicts = new_conflicts;
                conflicts_arc = Arc::new(conflicts.clone());
            }
            lhm_errors = report.lhm_errors;
            got_sensor_tick = true;

            // The first time real LHM telemetry connects, discard any prior synthetic demo
            // samples so live graphs and peaks never mix fake sine waves with real LHM data.
            if sensors.lhm_connected && !seen_lhm_live {
                seen_lhm_live = true;
                cpu_temp_hist.clear();
                gpu_temp_hist.clear();
                ssd_temp_hist.clear();
                net_down_hist.clear();
                cpu_power_hist.clear();
                gpu_power_hist.clear();
                cpu_load_hist.clear();
                gpu_load_hist.clear();
                gpu_hotspot_hist.clear();
                load_dirty = true;
                cost_hist.clear();
                cpu_t_dirty = true;
                gpu_t_dirty = true;
                ssd_t_dirty = true;
                net_dirty = true;
                cpu_p_dirty = true;
                gpu_p_dirty = true;
                cost_dirty = true;
                cpu_temp_peak = 0.0;
                gpu_temp_peak = 0.0;
                power_peak_w = 0.0;
            }

            // Once real LHM is live, only record genuine LHM samples into telemetry history.
            if !seen_lhm_live || sensors.lhm_connected {
                if let Some(t) = sensors.cpu_temp {
                    cpu_temp_peak = cpu_temp_peak.max(t);
                    push_ring(&mut cpu_temp_hist, t);
                    cpu_t_dirty = true;
                }
                if let Some(t) = sensors.gpu_temp {
                    gpu_temp_peak = gpu_temp_peak.max(t);
                    push_ring(&mut gpu_temp_hist, t);
                    gpu_t_dirty = true;
                }
                if let Some(t) = sensors.ssd_temp {
                    push_ring(&mut ssd_temp_hist, t);
                    ssd_t_dirty = true;
                }
                if let Some(bps) = sensors.net_down_bps {
                    push_ring(&mut net_down_hist, bps);
                    net_dirty = true;
                }
                if let Some(w) = sensors.cpu_power_w {
                    push_ring(&mut cpu_power_hist, w);
                    cpu_p_dirty = true;
                }
                if let Some(w) = sensors.gpu_power_w {
                    push_ring(&mut gpu_power_hist, w);
                    gpu_p_dirty = true;
                }
                push_ring(&mut cpu_load_hist, sensors.cpu_load);
                push_ring(&mut gpu_load_hist, sensors.gpu_load);
                if let Some(t) = sensors.gpu_hotspot {
                    push_ring(&mut gpu_hotspot_hist, t);
                }
                load_dirty = true;
                if let Some(total_w) = sensors.total_power_w {
                    power_peak_w = power_peak_w.max(total_w);
                    let cost = (total_w / 1000.0) * config.settings.energy_price_eur_kwh;
                    push_ring(&mut cost_hist, cost);
                    cost_dirty = true;
                }
            }
        }
        if got_sensor_tick {
            sensors_arc = Arc::clone(&sensors);
            if cpu_t_dirty {
                cpu_temp_history_arc = Arc::new(cpu_temp_hist.iter().copied().collect());
            }
            if gpu_t_dirty {
                gpu_temp_history_arc = Arc::new(gpu_temp_hist.iter().copied().collect());
            }
            if ssd_t_dirty {
                ssd_temp_history_arc = Arc::new(ssd_temp_hist.iter().copied().collect());
            }
            if net_dirty {
                net_down_history_arc = Arc::new(net_down_hist.iter().copied().collect());
            }
            if cpu_p_dirty {
                cpu_power_history_arc = Arc::new(cpu_power_hist.iter().copied().collect());
            }
            if gpu_p_dirty {
                gpu_power_history_arc = Arc::new(gpu_power_hist.iter().copied().collect());
            }
            if load_dirty {
                cpu_load_history_arc = Arc::new(cpu_load_hist.iter().copied().collect());
                gpu_load_history_arc = Arc::new(gpu_load_hist.iter().copied().collect());
                gpu_hotspot_history_arc = Arc::new(gpu_hotspot_hist.iter().copied().collect());
            }
            if cost_dirty {
                cost_history_arc = Arc::new(cost_hist.iter().copied().collect());
            }
        }

        let mut sys_signal_tick = false;
        if now.duration_since(last_sys_signal) >= Duration::from_millis(500) {
            if ui_live_preview || has_active_idle_rule(&config) {
                idle_secs = system::idle_seconds().max(0.0) as u64;
            }
            if config.settings.lights_off_on_lock || has_active_locked_rule(&config) {
                workstation_locked = system::is_workstation_locked();
            } else {
                workstation_locked = false;
            }
            last_sys_signal = now;
            sys_signal_tick = true;
        }

        // Poll latest non-blocking hardware discovery & fan RPM snapshot from airglow-hw worker
        let mut hw_rpms_changed = false;
        if let Ok(st) = hw_status.try_lock() {
            if st.rpm_gen != last_seen_rpm_gen {
                last_seen_rpm_gen = st.rpm_gen;
                hw_fan_rpms = st.fan_rpms.clone();
                hw_rpms_changed = true;
            }
            if st.scan_gen != last_seen_scan_gen {
                last_seen_scan_gen = st.scan_gen;
                hid_devices = st.hid_devices.clone();
                if hid_devices != *hid_devices_arc {
                    hid_devices_arc = Arc::new(hid_devices.clone());
                }
                let cur_hid_online: HashSet<String> = hid_devices
                    .iter()
                    .filter(|d| d.online)
                    .map(|d| d.name.clone())
                    .collect();
                for added in cur_hid_online.difference(&prev_hid_online) {
                    push_activity(&mut activity_log, "hardware", format!("Connected: {added}"));
                }
                for removed in prev_hid_online.difference(&cur_hid_online) {
                    push_activity(
                        &mut activity_log,
                        "hardware",
                        format!("Disconnected: {removed}"),
                    );
                }
                prev_hid_online = cur_hid_online;

                openrgb_status = st.openrgb.clone();
                if openrgb_status.connected != prev_openrgb_connected {
                    if openrgb_status.connected {
                        push_activity(
                            &mut activity_log,
                            "hardware",
                            format!(
                                "OpenRGB connected ({} controllers)",
                                openrgb_status.controller_count
                            ),
                        );
                    } else {
                        push_activity(&mut activity_log, "hardware", "OpenRGB disconnected");
                    }
                    prev_openrgb_connected = openrgb_status.connected;
                }
            }
        }

        if got_sensor_tick || sys_signal_tick || maybe_config_changed || !auto_evaluated_once {
            auto_evaluated_once = true;
            if config.automations_paused || config.automations.is_empty() {
                if !auto_status.active_ids.is_empty()
                    || auto_status.light_winner.is_some()
                    || auto_status.fan_winner.is_some()
                    || auto_status.paused != config.automations_paused
                {
                    auto_status.paused = config.automations_paused;
                    auto_status.active_ids.clear();
                    auto_status.light_winner = None;
                    auto_status.fan_winner = None;
                    prev_active_rules.clear();
                }
            } else {
                let (hour, min, weekday_mon0) = automations::local_time_hm_wday();
                let auto_ctx = AutomationContext {
                    running_exes: &running_exes,
                    local_hm: (hour, min),
                    weekday_mon0,
                    idle_secs,
                    locked: workstation_locked,
                    sensors: &sensors,
                };
                automations::evaluate_rules_into(
                    &config.automations,
                    config.automations_paused,
                    &auto_ctx,
                    &mut prev_active_rules,
                    &config.presets,
                    &mut auto_status,
                );
            }
        }

        if auto_status.light_winner != prev_light_winner {
            match &auto_status.light_winner {
                Some(id) => {
                    let summary = config
                        .automations
                        .iter()
                        .find(|r| &r.id == id)
                        .map(|r| r.action.describe(&config.presets))
                        .unwrap_or_else(|| format!("Rule {id}"));
                    push_activity(
                        &mut activity_log,
                        "automation",
                        format!("Automation active: {summary}"),
                    );
                }
                None => {
                    push_activity(
                        &mut activity_log,
                        "automation",
                        "Lighting automation ended — restored manual scene",
                    );
                }
            }
            prev_light_winner = auto_status.light_winner.clone();
        }
        if auto_status.fan_winner != prev_fan_winner {
            if let Some(id) = &auto_status.fan_winner {
                if auto_status.light_winner.as_ref() != Some(id) {
                    let summary = config
                        .automations
                        .iter()
                        .find(|r| &r.id == id)
                        .map(|r| r.action.describe(&config.presets))
                        .unwrap_or_else(|| id.clone());
                    push_activity(
                        &mut activity_log,
                        "automation",
                        format!("Fan automation active: {summary}"),
                    );
                }
            } else if prev_fan_winner.is_some() {
                push_activity(
                    &mut activity_log,
                    "automation",
                    "Fan automation ended — restored manual curve",
                );
            }
            prev_fan_winner = auto_status.fan_winner.clone();
        }

        // Handle Sleep / Sunset timer expiration and smooth final-2-minute dimming
        let mut sleep_brightness_scale = 1.0f32;
        let mut sleep_timer_remaining_s: Option<u32> = None;
        if let Some(timer) = sleep_timer {
            if timer.is_expired(now) {
                sleep_timer = None;
                if config.scene.on {
                    config.scene.on = false;
                    pending_crossfade = Some(now);
                    if !autosave_suppressed {
                        dirty_save = trial.is_none();
                    }
                    maybe_config_changed = true;
                }
                last_notice = Some("Sleep timer finished — lights turned off.".to_string());
                push_activity(
                    &mut activity_log,
                    "sleep",
                    "Sleep timer finished — lights off",
                );
            } else {
                sleep_timer_remaining_s = Some(timer.remaining_secs(now));
                sleep_brightness_scale = timer.brightness_scale(now);
            }
        }

        if maybe_config_changed && config != *config_arc {
            config_arc = Arc::new(config.clone());
            config_gen = config_gen.wrapping_add(1);
        }

        let sleep_scale_milli = (sleep_brightness_scale.clamp(0.0, 1.0) * 1000.0).round() as u16;
        let effective_dirty = !effective_cache_valid
            || cached_eff_config_gen != config_gen
            || cached_eff_light_winner != auto_status.light_winner
            || cached_eff_fan_winner != auto_status.fan_winner
            || cached_eff_locked != workstation_locked
            || cached_eff_ipc_state != ipc_state
            || cached_eff_sleep_milli != sleep_scale_milli;
        if effective_dirty {
            let (mut next_scene, next_curve) =
                compute_effective(&config, &auto_status, workstation_locked, &ipc_state);
            if sleep_brightness_scale < 1.0 && next_scene.on {
                next_scene.brightness = ((next_scene.brightness as f32) * sleep_brightness_scale)
                    .round()
                    .clamp(0.0, 100.0) as u8;
            }
            effective_scene_arc = Arc::new(next_scene);
            effective_curve = next_curve;
            cached_eff_config_gen = config_gen;
            cached_eff_light_winner = auto_status.light_winner.clone();
            cached_eff_fan_winner = auto_status.fan_winner.clone();
            cached_eff_locked = workstation_locked;
            cached_eff_ipc_state = ipc_state.clone();
            cached_eff_sleep_milli = sleep_scale_milli;
            effective_cache_valid = true;
        }
        let effective_scene = &*effective_scene_arc;

        // Trigger smooth 350ms crossfade whenever automation/lock/command alters the active scene signature
        if effective_dirty || prev_scene_sig.is_none() {
            let cur_scene_sig = (
                effective_scene.on,
                effective_scene.effect,
                effective_scene.active_studio_effect.clone(),
                effective_scene.zone_overrides.len(),
            );
            if let Some(prev_sig) = &prev_scene_sig {
                if prev_sig.1 != cur_scene_sig.1 {
                    effect_elapsed = 0.0;
                }
                if *prev_sig != cur_scene_sig
                    && !crossfader.is_active(now)
                    && pending_crossfade.is_none()
                {
                    pending_crossfade = Some(now);
                }
            }
            prev_scene_sig = Some(cur_scene_sig);
        }

        // Only real LibreHardwareMonitor readings may drive fans. Simulated demo temperatures
        // (shown before LHM first connects) are for the UI and must never set real fan speeds.
        // A dead or stuck sensor worker looks like "no new report": treat its frozen readings
        // as blind so the fans hold (never drop) instead of following stale temperatures.
        if raw_dt > 2.0 && last_sensor_report.is_some() {
            // The whole engine was paused (sleep/hibernate): give the worker a fresh window.
            last_sensor_report = Some(now);
        }
        let sensors_stale =
            last_sensor_report.is_some_and(|at| now.duration_since(at) > SENSOR_STALE_AFTER);
        if sensors_stale != prev_sensors_stale {
            push_activity(
                &mut activity_log,
                "safety",
                if sensors_stale {
                    "Sensor readings stopped updating — fans holding until they return"
                } else {
                    "Sensor readings are updating again"
                },
            );
            prev_sensors_stale = sensors_stale;
        }
        let fan_temp = if sensors.lhm_connected && !sensors_stale {
            fans::source_temp(&sensors, config.settings.temp_source)
        } else {
            None
        };
        let effective_fan_temp =
            fan_hysteresis.update(fan_temp, config.settings.fan_hysteresis_c);
        // A preset or automation may name a curve that no longer exists: fall back to the active
        // curve, then the built-in Balanced one, never to an empty curve (a fixed 50%).
        let fallback_curve;
        let curve_pts = match [effective_curve.as_str(), config.active_curve.as_str()]
            .into_iter()
            .find_map(|name| config.fan_curves.get(name).filter(|pts| !pts.is_empty()))
        {
            Some(pts) => pts.as_slice(),
            None => {
                fallback_curve = crate::config::default_curves()
                    .remove("balanced")
                    .unwrap_or_default();
                fallback_curve.as_slice()
            }
        };
        let fan_target = fans::hold_when_blind(
            fans::target_duty(
                curve_pts,
                effective_fan_temp,
                config.settings.fan_failsafe_duty,
            ),
            effective_fan_temp,
            fan_duty,
        );
        let stepped = fans::step_toward(fan_duty, fan_target, config.settings.fan_max_step);
        fan_duty = Some(stepped);
        // The duty the curve asks for, before any auto-tune override (pumps always keep it).
        let curve_stepped = stepped;
        #[cfg(debug_assertions)]
        if dev_tune_start && sensors.lhm_connected {
            dev_tune_start = false;
            queued_cmds.push_back(EngineCommand::StartFanTune);
        }

        // Fan auto-tune: feed it this tick's readings and let it hold the fans it is testing.
        // A finished proposal is stored after `curve_pts` (which borrows the curves) is done.
        let mut save_tuned_curve: Option<Vec<CurvePoint>> = None;
        if let Some(tune) = fan_tune.as_mut()
            && tune.is_running()
        {
            let mut rpms: Vec<(String, Option<u16>)> = sensors
                .lhm_fan_channels
                .iter()
                .map(|ch| (ch.id.clone(), ch.rpm))
                .collect();
            if !fan_tune_hub_names.is_empty() {
                let hub = hw_fan_rpms
                    .iter()
                    .filter(|(name, _)| fan_tune_hub_names.contains(name))
                    .map(|(_, rpm)| *rpm)
                    .min();
                rpms.push((TUNE_HUB_ID.to_string(), hub));
            }
            let power_w = match (sensors.cpu_power_w, sensors.gpu_power_w) {
                (Some(c), Some(g)) => Some(c + g),
                (c, g) => c.or(g),
            };
            let inputs = TuneInputs {
                fresh: got_sensor_tick,
                sensors_ok: sensors.lhm_connected && !sensors_stale,
                fan_temp,
                hottest: fans::source_temp(&sensors, crate::config::TempSource::Max),
                power_w,
                load_pct: Some(sensors.cpu_load.max(sensors.gpu_load)),
                rpms,
            };
            if tune.tick(&inputs, now) {
                if !tune.is_running() {
                    let done = tune.stage() == FanTuneStage::Done;
                    let has_result = tune.result().is_some();
                    // Keep the proposal as the "tuned" curve, unless that curve is the one
                    // in use: then it waits for Apply, so nothing changes by itself.
                    if has_result && config.active_curve != TUNED_CURVE {
                        save_tuned_curve = tune.result().map(|r| r.curve.clone());
                        tune.saved_curve = true;
                    }
                    let msg = if done {
                        "Fan auto-tune finished — review the Tuned curve on the Fans page"
                            .to_string()
                    } else {
                        format!(
                            "Fan auto-tune stopped: {}",
                            tune.status().error.unwrap_or_default()
                        )
                    };
                    push_activity(&mut activity_log, "fans", msg.clone());
                    last_notice = Some(msg);
                }
                fan_tune_arc = Arc::new(tune.status());
            }
        }
        let active_tune = fan_tune.as_ref().filter(|t| t.is_running());
        let tune_duty_for = |id: &str| -> Option<u8> { active_tune.and_then(|t| t.duty_for(id)) };
        let stepped = match tune_duty_for(TUNE_HUB_ID) {
            Some(d) => {
                fan_duty = Some(d);
                d
            }
            None => stepped,
        };

        // Compute LHM motherboard/AIO channel targets and publish to sensor worker only when inputs change
        let hottest_temp = fans::source_temp(&sensors, crate::config::TempSource::Max);
        let thermal_override = hottest_temp.is_some_and(|t| t >= crate::config::SAFETY_TEMP);
        // The 90 C override covers every fan: the hub's HID fans too, whatever temp source
        // the curve follows (e.g. a coolant-only curve while the GPU is cooking).
        let stepped = if thermal_override {
            fan_duty = Some(100);
            100
        } else {
            stepped
        };
        if thermal_override != prev_thermal_override {
            if thermal_override {
                push_activity(
                    &mut activity_log,
                    "safety",
                    "Thermal safety override (≥ 90°C) — fans at 100%",
                );
            } else {
                push_activity(
                    &mut activity_log,
                    "safety",
                    "Thermal safety cleared — returning to fan curve",
                );
            }
            prev_thermal_override = thermal_override;
        }
        let tune_running = fan_tune.as_ref().is_some_and(FanTune::is_running);
        let lhm_dirty = !lhm_computed_once
            || got_sensor_tick
            || config_gen != last_lhm_config_gen
            || curve_stepped != last_lhm_curve_stepped
            || thermal_override != last_lhm_thermal_override
            || tune_running
            || last_lhm_tune_running;
        if lhm_dirty {
            let mut lhm_targets: BTreeMap<String, u8> = BTreeMap::new();
            let lhm_channels: Vec<LhmChannelStatus> = sensors
                .lhm_fan_channels
                .iter()
                .map(|ch| {
                    let mode = config
                        .fan_channels
                        .get(&ch.id)
                        .copied()
                        .unwrap_or(FanChannelMode::Auto);
                    let target_duty = match mode {
                        FanChannelMode::Auto => None,
                        FanChannelMode::Curve => {
                            let d = if thermal_override {
                                100
                            } else if ch.is_pump {
                                curve_stepped
                            } else {
                                tune_duty_for(&ch.id).unwrap_or(curve_stepped)
                            };
                            lhm_targets.insert(ch.id.clone(), d);
                            Some(d)
                        }
                        FanChannelMode::Steady { duty } => {
                            let d = if thermal_override {
                                100
                            } else {
                                duty.clamp(crate::config::MIN_FAN_DUTY, 100)
                            };
                            lhm_targets.insert(ch.id.clone(), d);
                            Some(d)
                        }
                    };
                    LhmChannelStatus {
                        id: ch.id.clone(),
                        name: ch.name.clone(),
                        hardware: ch.hardware.clone(),
                        rpm: ch.rpm,
                        duty: ch.duty,
                        is_pump: ch.is_pump,
                        mode,
                        target_duty,
                        error: lhm_errors.get(&ch.id).cloned(),
                    }
                })
                .collect();

            {
                let (lock, _) = &*shared_cfg;
                if let Ok(mut wcfg) = lock.lock() {
                    if wcfg.lhm_targets != lhm_targets {
                        wcfg.lhm_targets = lhm_targets;
                    }
                    if config_gen != last_lhm_config_gen {
                        let next_watched = collect_watched_exes_lower(&config);
                        if next_watched != watched_exes_lower {
                            watched_exes_lower = next_watched.clone();
                            wcfg.watched_exes_lower = next_watched;
                        }
                    }
                }
            }
            if lhm_channels != *lhm_channels_arc {
                lhm_channels_arc = Arc::new(lhm_channels);
            }
            lhm_computed_once = true;
            last_lhm_config_gen = config_gen;
            last_lhm_curve_stepped = curve_stepped;
            last_lhm_thermal_override = thermal_override;
            last_lhm_tune_running = tune_running;
        }

        let rpms_dirty = !fan_rpms_computed_once
            || hw_rpms_changed
            || got_sensor_tick
            || config_gen != last_rpm_config_gen
            || (config.settings.demo_mode && stepped != last_rpm_demo_stepped);
        if rpms_dirty {
            cached_display_fan_rpms.clear();
            cached_display_fan_rpms.extend(hw_fan_rpms.iter().cloned());
            if cached_display_fan_rpms.is_empty() && !sensors.lhm_fan_channels.is_empty() {
                for ch in &sensors.lhm_fan_channels {
                    if let Some(rpm) = ch.rpm
                        && rpm > 0
                    {
                        cached_display_fan_rpms.push((ch.name.clone(), rpm));
                    }
                }
            }
            if cached_display_fan_rpms.is_empty() && config.settings.demo_mode {
                let base = 420 + (stepped as u16) * 14;
                cached_display_fan_rpms.push(("Front Intake".to_string(), base));
                cached_display_fan_rpms
                    .push(("Top Radiator".to_string(), base.saturating_sub(45)));
                cached_display_fan_rpms.push(("Rear Exhaust".to_string(), base + 60));
            }
            fan_rpms_computed_once = true;
            last_rpm_config_gen = config_gen;
            last_rpm_demo_stepped = stepped;
        }

        // Record cooling sample when active
        if got_sensor_tick && cooling_recorder.is_recording() {
            let avg_rpm = if cached_display_fan_rpms.is_empty() {
                None
            } else {
                let sum: u32 = cached_display_fan_rpms
                    .iter()
                    .map(|(_, r)| *r as u32)
                    .sum();
                Some(sum as f32 / cached_display_fan_rpms.len() as f32)
            };
            let curve_meta = CoolingCurveMeta {
                name: effective_curve.clone(),
                source: format!("{:?}", config.settings.temp_source).to_ascii_lowercase(),
                failsafe: config.settings.fan_failsafe_duty,
                points: curve_pts.iter().map(|p| [p.temp, p.duty]).collect(),
            };
            let ch_samples = lhm_channels_arc
                .iter()
                .map(|c| CoolingChannelSample {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    mode: match c.mode {
                        FanChannelMode::Auto => None,
                        FanChannelMode::Curve => Some("curve".to_string()),
                        FanChannelMode::Steady { .. } => Some("steady".to_string()),
                    },
                    rpm: c.rpm.map(|r| r as f64),
                    target: c.target_duty.map(|d| d as f64),
                    duty: c.duty.map(|d| d as f64),
                })
                .collect();
            cooling_recorder.record_sample(CoolingSampleInput {
                cpu: sensors.cpu_temp,
                gpu: sensors.gpu_temp,
                liquid: sensors.liquid_temp,
                temp: fan_temp,
                duty: Some(stepped as f32),
                rpm: avg_rpm,
                curve: Some(curve_meta),
                channels: ch_samples,
            });
            cooling_dirty = true;
        }

        if let Some(curve) = save_tuned_curve.take() {
            config.fan_curves.insert(TUNED_CURVE.to_string(), curve);
            config_arc = Arc::new(config.clone());
            config_gen = config_gen.wrapping_add(1);
            dirty_save = true;
        }

        let active_identify = match &identify_target {
            Some((zid, until)) if *until > now => Some(zid.clone()),
            Some(_) => {
                identify_target = None;
                force_render = true;
                None
            }
            None => None,
        };

        if !studio_paused {
            anim_time += dt * (studio_speed_mult as f64);
        }
        if let Some(meta) = effective_scene.effect.journey_meta() {
            let pace = crate::journeys::journey_pace(effective_scene.params.speed) as f64;
            effect_elapsed = (effect_elapsed + dt * pace).rem_euclid(meta.duration_s as f64);
        }
        // Advance independent per-zone clocks for zone overrides running a journey (L1, L5)
        if !zone_effect_elapsed.is_empty() {
            zone_effect_elapsed.retain(|zid, _| {
                effective_scene
                    .zone_overrides
                    .get(zid)
                    .is_some_and(|ov| ov.effect.is_journey())
            });
        }
        if !zone_effect_kinds.is_empty() {
            zone_effect_kinds.retain(|zid, _| {
                effective_scene
                    .zone_overrides
                    .get(zid)
                    .is_some_and(|ov| ov.effect.is_journey())
            });
        }
        for (zid, ov) in &effective_scene.zone_overrides {
            if let Some(meta) = ov.effect.journey_meta() {
                if zone_effect_kinds.get(zid).copied() != Some(ov.effect) {
                    zone_effect_kinds.insert(zid.clone(), ov.effect);
                    zone_effect_elapsed.insert(zid.clone(), 0.0);
                }
                let pace = crate::journeys::journey_pace(ov.params.speed) as f64;
                if let Some(slot) = zone_effect_elapsed.get_mut(zid) {
                    *slot = (*slot + dt * pace).rem_euclid(meta.duration_s as f64);
                } else {
                    zone_effect_elapsed
                        .insert(zid.clone(), (dt * pace).rem_euclid(meta.duration_s as f64));
                }
            }
        }
        let uptime_t = uptime.as_secs_f64();
        let render_t = if effective_scene.effect == EffectId::Studio {
            anim_time
        } else if effective_scene.effect.is_journey() {
            effect_elapsed
        } else {
            uptime_t
        };

        let (need_screen, display, need_audio_scene) =
            scene_needs_inputs(&config.zones, effective_scene);
        let render_studio_preview =
            studio_preview_active && effective_scene.effect != EffectId::Studio;
        let need_audio = need_audio_scene
            || studio_test_beat
            || (render_studio_preview && config.scene.studio_stack.uses_audio());
        let input_ctx = InputContext::capture(
            &mut screen_sampler,
            need_screen,
            display,
            &mut audio_analyzer,
            need_audio,
            if render_studio_preview || effective_scene.effect == EffectId::Studio {
                anim_time as f32
            } else {
                render_t as f32
            },
        );
        let audio_frame = input_ctx.audio_frame();

        if let Some(t_at) = pending_crossfade.take() {
            if sent_first_snapshot {
                crossfader.trigger_from_frames(frame_pool.active_slice(), t_at);
            }
            force_render = true;
        }
        if zones_dirty || cached_geoms.len() != config.zones.len() {
            cached_geoms = config.zones.iter().map(ZoneGeometry::from_layout).collect();
            frame_pool.rebuild(&config.zones, &cached_geoms);
            if let Some(pool) = studio_preview_pool.as_mut() {
                pool.rebuild(&config.zones, &cached_geoms);
            }
            zone_meta_gen = zone_meta_gen.wrapping_add(1);
            zones_dirty = false;
            zone_layout_moved = false;
            force_render = true;
            force_ui_publish = true;
        } else if zone_layout_moved {
            zone_layout_moved = false;
            force_render = true;
            force_ui_publish = true;
        }

        let fast_scene = scene_needs_fast_tick(&config.zones, effective_scene, &sensors)
            && !(effective_scene.effect == EffectId::Studio && studio_paused);
        let need_render = force_render
            || crossfader.has_pending()
            || fast_scene
            || active_identify.is_some()
            || need_screen
            || need_audio
            || effective_dirty
            || got_sensor_tick;
        let crossfade_active = if need_render {
            let frames_mut = frame_pool.acquire_mut();
            render_all_frames_into_with_clocks(
                &config.zones,
                &cached_geoms,
                effective_scene,
                render_t,
                uptime_t,
                anim_time,
                &zone_effect_elapsed,
                &sensors,
                &input_ctx,
                active_identify.as_deref(),
                &mut effect_scratch,
                frames_mut,
            );
            let active = crossfader.apply_in_place(frames_mut, now);
            cached_avg_rgb = avg_rgb(frames_mut);
            force_render = false;
            active
        } else {
            false
        };

        let activity_log_arc = Arc::clone(activity_log.snapshot_arc());
        if cooling_dirty {
            cooling_sessions_arc = Arc::new(cooling_recorder.summaries());
            cooling_dirty = false;
        }

        let active_frames = frame_pool.active_slice();
        let should_publish_ui = if !sent_first_snapshot || force_ui_publish {
            true
        } else {
            let prev = watch_tx.borrow();
            let ui_frames_changed = ui_live_preview
                && (!frames_colors_equal(&last_ui_colors, active_frames)
                    || (need_audio && audio_frame != last_ui_audio_frame)
                    || (render_studio_preview && !studio_paused)
                    || idle_secs != prev.idle_secs);
            ui_frames_changed
                || non_frame_state_changed(
                    &prev,
                    &config_arc,
                    &effective_scene_arc,
                    &effective_curve,
                    &trial,
                    &auto_status,
                    &active_identify,
                    &sensors_arc,
                    stepped,
                    &cached_display_fan_rpms,
                    &lhm_channels_arc,
                    &fan_tune_arc,
                    lhm_auth.is_some(),
                    &conflicts_arc,
                    workstation_locked,
                    studio_test_beat,
                    studio_paused,
                    studio_speed_mult,
                    sleep_timer_remaining_s,
                    &activity_log_arc,
                    cooling_recorder.is_recording(),
                    cooling_recorder.active_sample_count(),
                    cooling_recorder.sessions().len(),
                    &cooling_sessions_arc,
                    &last_notice,
                    loaded_from_corrupt,
                    &update_status,
                    &hid_devices_arc,
                    &openrgb_status,
                    ipc_state.mode,
                )
        };

        let studio_preview_frames = if render_studio_preview && should_publish_ui {
            let pool = studio_preview_pool
                .get_or_insert_with(|| FramePool::new(&config.zones, &cached_geoms));
            let preview_mut = pool.acquire_mut();
            render_studio_preview_frames_into(
                &config.zones,
                &cached_geoms,
                &config.scene.studio_stack,
                anim_time,
                &sensors,
                &input_ctx,
                &mut effect_scratch,
                preview_mut,
            );
            pool.active_arc()
        } else {
            Arc::clone(&empty_frames_arc)
        };

        // Hand off pooled Arc<Vec<ZoneFrame>> + fan duty zero-copy to airglow-hw worker.
        let hw_changed = !frames_colors_equal(&last_hw_colors, active_frames);
        let hw_zone_meta_dirty = last_hw_zone_meta_gen != zone_meta_gen;
        let keepalive_due = now.duration_since(last_hw_push) >= HW_KEEPALIVE_INTERVAL;
        if hw_changed || keepalive_due || hw_zone_meta_dirty {
            let (lock, cvar) = &*hw_desired;
            if let Ok(mut hw) = lock.lock() {
                hw.frames = Some(frame_pool.active_arc());
                if hw.zone_meta_gen != zone_meta_gen {
                    hw.zone_orders.clear();
                    hw.zone_orders
                        .extend(config.zones.iter().map(|z| z.color_order));
                    hw.zone_ids.clear();
                    hw.zone_ids.extend(config.zones.iter().map(|z| z.id.clone()));
                    hw.zone_meta_gen = zone_meta_gen;
                }
                hw.fan_duty = Some(stepped);
                hw.frame_gen = hw.frame_gen.wrapping_add(1);
                cvar.notify_one();
            }
            if hw_changed {
                copy_frame_colors_into(active_frames, &mut last_hw_colors);
            }
            last_hw_zone_meta_gen = zone_meta_gen;
            last_hw_push = now;
        } else {
            let (lock, cvar) = &*hw_desired;
            if let Ok(mut hw) = lock.try_lock()
                && hw.fan_duty != Some(stepped)
            {
                hw.fan_duty = Some(stepped);
                cvar.notify_one();
            }
        }

        let average_rgb = cached_avg_rgb;
        tick_count += 1;

        if last_checked_save_gen < last_submitted_save_gen {
            let (completed, err) = config_writer.status();
            if completed > last_checked_save_gen {
                last_checked_save_gen = completed;
                if let Some(err_msg) = err {
                    // The newest write failed (file locked by AV or a sync client, disk full):
                    // keep the change dirty so the loop retries it, like the old blocking save.
                    dirty_save = true;
                    let msg = format!("Could not save settings: {err_msg}");
                    if last_notice.as_deref() != Some(msg.as_str()) {
                        last_notice = Some(msg.clone());
                        push_activity(&mut activity_log, "error", msg);
                    }
                }
            }
        }
        if dirty_save
            && !autosave_suppressed
            && trial.is_none()
            && now.duration_since(last_save) >= Duration::from_millis(600)
        {
            // Keep fsync/rename off the 30 FPS render loop via the coalescing ConfigWriter.
            // Snapshot `config` itself: `config_arc` only refreshes on some change paths.
            last_submitted_save_gen = config_writer.submit_cloned(&config);
            dirty_save = false;
            last_save = now;
        }

        if should_publish_ui {
            sent_first_snapshot = true;
            force_ui_publish = false;
            copy_frame_colors_into(active_frames, &mut last_ui_colors);
            last_ui_audio_frame = audio_frame;
            let zone_elapsed_arc = if zone_effect_elapsed.is_empty() {
                Arc::clone(&empty_zone_elapsed_arc)
            } else {
                Arc::new(
                    zone_effect_elapsed
                        .iter()
                        .map(|(k, &v)| (k.clone(), v as f32))
                        .collect(),
                )
            };
            let _ = watch_tx.send(EngineSnapshot {
                config: Arc::clone(&config_arc),
                effective_scene: Arc::clone(&effective_scene_arc),
                effective_curve: effective_curve.clone(),
                trial: trial.as_ref().map(|t| t.info.clone()),
                automation_status: auto_status.clone(),
                identify_zone: active_identify.clone(),
                frames: frame_pool.active_arc(),
                studio_preview_frames,
                average_rgb,
                sensors: Arc::clone(&sensors_arc),
                cpu_temp_history: Arc::clone(&cpu_temp_history_arc),
                gpu_temp_history: Arc::clone(&gpu_temp_history_arc),
                ssd_temp_history: Arc::clone(&ssd_temp_history_arc),
                net_down_history: Arc::clone(&net_down_history_arc),
                cpu_power_history: Arc::clone(&cpu_power_history_arc),
                gpu_power_history: Arc::clone(&gpu_power_history_arc),
                cpu_load_history: Arc::clone(&cpu_load_history_arc),
                gpu_load_history: Arc::clone(&gpu_load_history_arc),
                gpu_hotspot_history: Arc::clone(&gpu_hotspot_history_arc),
                cost_history: Arc::clone(&cost_history_arc),
                fan_temp,
                fan_target,
                fan_duty: stepped,
                fan_rpms: cached_display_fan_rpms.clone(),
                lhm_channels: Arc::clone(&lhm_channels_arc),
                fan_tune: Arc::clone(&fan_tune_arc),
                lhm_auth_configured: lhm_auth.is_some(),
                conflicts: Arc::clone(&conflicts_arc),
                idle_secs,
                workstation_locked,
                studio_test_beat,
                studio_paused,
                studio_speed_mult,
                audio_frame,
                audio_bands: audio_frame.bands,
                audio_bass: audio_frame.bass,
                cpu_temp_peak,
                gpu_temp_peak,
                power_peak_w,
                sleep_timer_remaining_s,
                activity_log: activity_log_arc,
                cooling_recording: cooling_recorder.is_recording(),
                cooling_sample_count: cooling_recorder.active_sample_count(),
                cooling_session_count: cooling_recorder.sessions().len(),
                cooling_sessions: Arc::clone(&cooling_sessions_arc),
                last_notice: last_notice.clone(),
                loaded_from_corrupt_config: loaded_from_corrupt,
                update_status: update_status.clone(),
                hid_devices: Arc::clone(&hid_devices_arc),
                openrgb: openrgb_status.clone(),
                ipc_mode: ipc_state.mode,
                fps: smoothed_fps,
                tick_count,
                effect_elapsed: effect_elapsed as f32,
                zone_effect_elapsed: zone_elapsed_arc,
            });
        }

        if !pending_ipc_replies.is_empty() {
            for (tx, rep) in pending_ipc_replies.drain(..) {
                let _ = tx.send(rep);
            }
        }

        let wait_ms = if crossfade_active
            || active_identify.is_some()
            || studio_test_beat
            || (render_studio_preview && !studio_paused)
            || fast_scene
        {
            ACTIVE_TICK_MS
        } else {
            IDLE_TICK_MS
        };
        let period = Duration::from_millis(wait_ms);
        next_tick_deadline += period;
        let after_work = Instant::now();
        if next_tick_deadline < after_work {
            // Fell behind (e.g., sleep/wake or mode switch from idle): snap deadline cleanly
            next_tick_deadline = after_work;
        }
        loop {
            let now_wait = Instant::now();
            let sleep_dur = next_tick_deadline.saturating_duration_since(now_wait);
            if sleep_dur.is_zero() {
                break;
            }
            match cmd_rx.recv_timeout(sleep_dur) {
                Ok(cmd) => {
                    let immediate = matches!(
                        cmd,
                        EngineCommand::Shutdown
                            | EngineCommand::IpcApplyPreset { .. }
                            | EngineCommand::IpcApplyPalette { .. }
                            | EngineCommand::IpcSetMode { .. }
                    );
                    queued_cmds.push_back(cmd);
                    if immediate {
                        next_tick_deadline = Instant::now();
                        break;
                    }
                    next_tick_deadline =
                        capped_command_deadline(next_tick_deadline, last_frame_time);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    thread::sleep(sleep_dur);
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_override_renders_independently_and_clears_on_preset() {
        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Solid;
        cfg.scene.params.color = [0, 0, 255];
        cfg.scene.zone_overrides.insert(
            cfg.zones[0].id.clone(),
            ZoneOverride {
                effect: EffectId::Solid,
                params: SceneParams {
                    color: [255, 0, 0],
                    ..SceneParams::default()
                },
                studio_stack: None,
            },
        );
        let frames = render_all_frames(
            &cfg.zones,
            &cfg.scene,
            0.0,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        assert_eq!(frames[0].colors[0], [255, 0, 0]);
        assert_eq!(frames[1].colors[0], [0, 0, 255]);

        let preset = cfg.presets[0].clone();
        apply_preset_to_scene(&mut cfg.scene, &preset);
        assert!(cfg.scene.zone_overrides.is_empty());
    }

    #[test]
    fn lights_off_on_lock_blacks_out_effective_scene() {
        let mut cfg = AppConfig::default();
        cfg.settings.lights_off_on_lock = true;
        cfg.scene.on = true;
        let ipc_normal = IpcRuntimeState::default();
        let (eff_unlocked, _) =
            compute_effective(&cfg, &AutomationStatus::default(), false, &ipc_normal);
        assert!(eff_unlocked.on);
        let (eff_locked, _) =
            compute_effective(&cfg, &AutomationStatus::default(), true, &ipc_normal);
        assert!(!eff_locked.on);
    }

    #[test]
    fn applies_migrated_python_data_cleanly() {
        let mut cfg = AppConfig::default();
        let migrated = migrate::MigratedData {
            design: Some("firefly".to_string()),
            temp_unit: Some("F".to_string()),
            lights_off_on_lock: Some(true),
            ..migrate::MigratedData::default()
        };
        apply_migrated_data(&mut cfg, &migrated);
        assert_eq!(cfg.settings.design, DesignId::Firefly);
        assert_eq!(cfg.settings.temp_unit, TempUnit::F);
        assert!(cfg.settings.lights_off_on_lock);
    }

    #[test]
    fn rgb_crossfader_interpolates_smoothly_over_350ms() {
        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Solid;
        cfg.scene.params.color = [200, 0, 0];
        let mut frame_red = render_all_frames(
            &cfg.zones,
            &cfg.scene,
            0.0,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );

        let t0 = Instant::now();
        let mut xf = RgbCrossfader::new(CROSSFADE_DURATION);
        // Seed initial frame
        assert!(!xf.apply(&mut frame_red, t0));
        // Trigger transition to blue
        xf.trigger(t0);
        assert!(xf.is_active(t0));

        cfg.scene.params.color = [0, 0, 200];
        let mut mid = render_all_frames(
            &cfg.zones,
            &cfg.scene,
            0.0,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        // Halfway at 175ms: smoothstep(0.5) = 0.5 -> [100, 0, 100]
        assert!(xf.apply(&mut mid, t0 + Duration::from_millis(175)));
        assert_eq!(mid[0].colors[0], [100, 0, 100]);

        // After 350ms: fully settled at [0, 0, 200]
        let mut done = render_all_frames(
            &cfg.zones,
            &cfg.scene,
            0.0,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        assert!(!xf.apply(&mut done, t0 + Duration::from_millis(360)));
        assert_eq!(done[0].colors[0], [0, 0, 200]);
    }

    #[test]
    fn sleep_timer_dims_final_two_minutes_and_expires() {
        let t0 = Instant::now();
        let timer = SleepTimer::start(t0, 15);
        assert!(!timer.is_expired(t0));
        assert_eq!(timer.remaining_secs(t0), 900);
        // Outside final 2 minutes: full brightness
        assert!((timer.brightness_scale(t0 + Duration::from_secs(300)) - 1.0).abs() < 1e-4);
        // Halfway through final 2 minutes (60s left): smoothstep(0.5) = 0.5
        let mid_scale = timer.brightness_scale(t0 + Duration::from_secs(840));
        assert!((mid_scale - 0.5).abs() < 0.02);
        // At 15 min: expired and 0 brightness
        assert!(timer.is_expired(t0 + Duration::from_secs(900)));
        assert_eq!(timer.remaining_secs(t0 + Duration::from_secs(900)), 0);
        assert_eq!(timer.brightness_scale(t0 + Duration::from_secs(900)), 0.0);
    }

    #[test]
    fn activity_log_caps_at_thirty_entries_and_inputs_gate_on_enabled_zones() {
        let mut log = VecDeque::with_capacity(ACTIVITY_LOG_LEN);
        for i in 0..45 {
            push_activity_at(&mut log, format!("12:{:02}", i % 60), "test", format!("evt {i}"));
        }
        assert_eq!(log.len(), 30);
        assert_eq!(log.front().unwrap().text, "evt 15");
        assert_eq!(log.back().unwrap().text, "evt 44");

        // Disabled zones should not spin up screen or audio capture
        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Screen;
        let (need_screen, _, need_audio) = scene_needs_inputs(&cfg.zones, &cfg.scene);
        assert!(need_screen);
        assert!(!need_audio);

        for z in &mut cfg.zones {
            z.enabled = false;
        }
        let (need_screen_off, _, need_audio_off) = scene_needs_inputs(&cfg.zones, &cfg.scene);
        assert!(!need_screen_off);
        assert!(!need_audio_off);
    }

    #[test]
    fn studio_preview_frames_render_all_real_zones_independently_of_active_scene() {
        let mut cfg = AppConfig::default();
        // Active scene is off / solid black, yet Studio preview renders the full stack live
        cfg.scene.on = false;
        cfg.scene.effect = EffectId::Solid;
        let geoms: Vec<ZoneGeometry> = cfg.zones.iter().map(ZoneGeometry::from_layout).collect();
        let preview_a = render_studio_preview_frames(
            &cfg.zones,
            &geoms,
            &cfg.scene.studio_stack,
            0.4,
            &SensorSnapshot::default(),
            &InputContext::empty(),
        );
        let preview_b = render_studio_preview_frames(
            &cfg.zones,
            &geoms,
            &cfg.scene.studio_stack,
            1.9,
            &SensorSnapshot::default(),
            &InputContext::empty(),
        );
        assert_eq!(preview_a.len(), cfg.zones.len());
        for ((frame, zone), geom) in preview_a.iter().zip(cfg.zones.iter()).zip(geoms.iter()) {
            assert_eq!(frame.zone_id, zone.id);
            assert_eq!(frame.colors.len(), geom.len());
            assert!(frame.colors.iter().any(|c| c[0] > 0 || c[1] > 0 || c[2] > 0));
        }
        assert_ne!(preview_a[0].colors, preview_b[0].colors);
    }

    #[test]
    fn set_ui_scale_pct_command_normalizes_persists_and_broadcasts() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_ui_scale_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, mut watch_rx) = watch::channel(initial);
        let mut dirty_save = false;
        let mut last_save = Instant::now();
        let mut last_notice: Option<String> = None;
        let mut activity_log = TrackedActivityLog::new();

        let mut dispatch = |cmd: EngineCommand,
                            cfg: &mut AppConfig,
                            in_trial: bool,
                            dirty_save: &mut bool,
                            last_save: &mut Instant| {
            if let EngineCommand::SetUiScalePct(pct) = cmd {
                apply_set_ui_scale_pct(
                    cfg,
                    pct,
                    &store,
                    in_trial,
                    dirty_save,
                    last_save,
                    &watch_tx,
                    &mut last_notice,
                    &mut activity_log,
                );
            } else {
                panic!("expected SetUiScalePct");
            }
        };

        // Valid preset 125% saves to disk and broadcasts snapshot immediately
        let _ = watch_rx.borrow_and_update();
        dispatch(
            EngineCommand::SetUiScalePct(125),
            &mut cfg,
            false,
            &mut dirty_save,
            &mut last_save,
        );
        assert_eq!(cfg.appearance.ui_scale_pct, 125);
        assert!(!dirty_save);
        assert!(watch_rx.has_changed().expect("watch channel open"));
        assert_eq!(watch_rx.borrow_and_update().config.appearance.ui_scale_pct, 125);
        assert_eq!(store.load_or_default().appearance.ui_scale_pct, 125);

        // Out-of-bounds low (50 -> 85) and high (220 -> 150) clamp on normalize, save, and broadcast
        dispatch(
            EngineCommand::SetUiScalePct(50),
            &mut cfg,
            false,
            &mut dirty_save,
            &mut last_save,
        );
        assert_eq!(cfg.appearance.ui_scale_pct, 85);
        assert!(watch_rx.has_changed().expect("watch channel open"));
        assert_eq!(watch_rx.borrow_and_update().config.appearance.ui_scale_pct, 85);
        assert_eq!(store.load_or_default().appearance.ui_scale_pct, 85);

        dispatch(
            EngineCommand::SetUiScalePct(220),
            &mut cfg,
            false,
            &mut dirty_save,
            &mut last_save,
        );
        assert_eq!(cfg.appearance.ui_scale_pct, 150);
        assert_eq!(watch_rx.borrow_and_update().config.appearance.ui_scale_pct, 150);
        assert_eq!(store.load_or_default().appearance.ui_scale_pct, 150);

        // 0 resets back to Auto
        dispatch(
            EngineCommand::SetUiScalePct(0),
            &mut cfg,
            false,
            &mut dirty_save,
            &mut last_save,
        );
        assert_eq!(cfg.appearance.ui_scale_pct, 0);
        assert_eq!(watch_rx.borrow_and_update().config.appearance.ui_scale_pct, 0);
        assert_eq!(store.load_or_default().appearance.ui_scale_pct, 0);

        // During trial preview, broadcasts snapshot and marks dirty_save without overwriting disk
        dispatch(
            EngineCommand::SetUiScalePct(140),
            &mut cfg,
            true,
            &mut dirty_save,
            &mut last_save,
        );
        assert_eq!(cfg.appearance.ui_scale_pct, 140);
        assert!(dirty_save);
        assert_eq!(watch_rx.borrow_and_update().config.appearance.ui_scale_pct, 140);
        assert_eq!(store.load_or_default().appearance.ui_scale_pct, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zone_frame_shares_arc_geometry_across_renders() {
        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Rainbow;
        let geoms: Vec<ZoneGeometry> = cfg.zones.iter().map(ZoneGeometry::from_layout).collect();
        let frames_a = render_all_frames_cached(
            &cfg.zones,
            &geoms,
            &cfg.scene,
            0.1,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        let frames_b = render_all_frames_cached(
            &cfg.zones,
            &geoms,
            &cfg.scene,
            0.5,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        let studio = render_studio_preview_frames(
            &cfg.zones,
            &geoms,
            &cfg.scene.studio_stack,
            0.2,
            &SensorSnapshot::default(),
            &InputContext::empty(),
        );

        assert_eq!(frames_a.len(), geoms.len());
        for i in 0..geoms.len() {
            assert!(Arc::ptr_eq(&frames_a[i].canvas_pos, &geoms[i].canvas_pos));
            assert!(Arc::ptr_eq(&frames_a[i].fan_rings, &geoms[i].fan_rings));
            assert!(Arc::ptr_eq(&frames_a[i].canvas_pos, &frames_b[i].canvas_pos));
            assert!(Arc::ptr_eq(&frames_a[i].fan_rings, &frames_b[i].fan_rings));
            assert!(Arc::ptr_eq(&studio[i].canvas_pos, &geoms[i].canvas_pos));
            assert!(Arc::ptr_eq(&studio[i].fan_rings, &geoms[i].fan_rings));
        }
    }

    #[test]
    fn set_ui_live_preview_false_suppresses_unchanged_broadcasts_while_keeping_hw_active() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_live_preview_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.scene.on = true;
        cfg.scene.effect = EffectId::Rainbow;
        cfg.automations_paused = true;

        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-test".to_string())
                    .spawn(move || {
                        run_engine(
                            store,
                            cfg,
                            None,
                            None,
                            false,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        let mut sub = handle.subscribe();
        // Verify initial snapshot non_frame_state_changed contract: identical non-frame state
        // with different tick/fps/idle_secs must NOT trigger a broadcast when ui_live_preview=false.
        {
            let snap = sub.borrow();
            assert!(!non_frame_state_changed(
                &snap,
                &snap.config,
                &snap.effective_scene,
                &snap.effective_curve,
                &None,
                &snap.automation_status,
                &snap.identify_zone,
                &snap.sensors,
                snap.fan_duty,
                &snap.fan_rpms,
                &snap.lhm_channels,
                &snap.fan_tune,
                snap.lhm_auth_configured,
                &snap.conflicts,
                snap.workstation_locked,
                snap.studio_test_beat,
                snap.studio_paused,
                snap.studio_speed_mult,
                snap.sleep_timer_remaining_s,
                &snap.activity_log,
                snap.cooling_recording,
                snap.cooling_sample_count,
                snap.cooling_session_count,
                &snap.cooling_sessions,
                &snap.last_notice,
                snap.loaded_from_corrupt_config,
                &snap.update_status,
                &snap.hid_devices,
                &snap.openrgb,
                snap.ipc_mode,
            ));
        }

        // Wait for the engine's first live tick, initial hw scan, and first sensor poll to settle.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if sub.has_changed().unwrap_or(false) {
                let s = sub.borrow_and_update();
                if s.tick_count >= 1
                    && s.openrgb.message == "OpenRGB disabled"
                    && s.sensors.app_mem_mb > 0.0
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }

        // Disable UI live preview; after any in-flight poll settles, 220ms of 30 FPS Rainbow ticks
        // must produce zero frame-only watch broadcasts, while hardware ticks keep advancing.
        // Note: `sensor_worker` polls on an 800ms schedule during startup; if a scheduled sensor
        // tick happens to land during the first 220ms window under parallel test load, verify the
        // broadcast was strictly caused by a new `sensors` Arc and re-verify a full clean 220ms
        // window immediately afterwards (guaranteed ~800ms before the next sensor poll).
        handle
            .send(EngineCommand::SetUiLivePreview(false))
            .expect("send SetUiLivePreview");
        thread::sleep(Duration::from_millis(80));
        let mut settled = sub.borrow_and_update().clone();

        let mut clean_window = false;
        for attempt in 0..2 {
            thread::sleep(Duration::from_millis(220));
            if !sub.has_changed().expect("watch channel open") {
                clean_window = true;
                break;
            }
            let next = sub.borrow_and_update().clone();
            assert!(
                !Arc::ptr_eq(&next.sensors, &settled.sensors) && attempt == 0,
                "expected zero frame-only UI broadcasts while ui_live_preview=false (attempt={attempt})"
            );
            settled = next;
        }
        assert!(
            clean_window,
            "expected a full 220ms broadcast-free window while ui_live_preview=false"
        );
        let tick_before = settled.tick_count;
        let colors_before = settled.frames[0].colors.clone();

        // A non-frame change (brightness) must publish immediately even with ui_live_preview=false.
        handle
            .send(EngineCommand::SetBrightness(55))
            .expect("send SetBrightness");
        let wait_until = Instant::now() + Duration::from_secs(1);
        while !sub.has_changed().unwrap_or(false) && Instant::now() < wait_until {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(sub.has_changed().expect("watch channel open"));
        let after = sub.borrow_and_update().clone();
        assert_eq!(after.config.scene.brightness, 55);
        assert!(
            after.tick_count >= tick_before + 3,
            "expected hardware loop to keep running at ~30 FPS (before={tick_before}, after={})",
            after.tick_count
        );
        assert_ne!(
            after.frames[0].colors, colors_before,
            "expected animated hardware rainbow frames to keep updating"
        );

        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ipc_http_server_end_to_end_status_preset_palette_and_mode_lifecycle() {
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_ipc_e2e_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut kiln = cfg.presets[0].clone();
        kiln.id = "kiln-ember".to_string();
        kiln.name = "Kiln Ember".to_string();
        kiln.effect = EffectId::Gradient;
        kiln.params.color = [0xE0, 0x7A, 0x47];
        kiln.params.secondary = [0x8F, 0xA8, 0x8B];
        kiln.params.colors = vec![[0xE0, 0x7A, 0x47], [0x8F, 0xA8, 0x8B]];
        kiln.brightness = 78;
        cfg.presets.push(kiln);
        let _ = store.save(&cfg);

        let expected_zones = cfg.zones.len();
        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();

        let token = ipc::load_or_create_ipc_token(&dir).expect("create IPC token");
        let mut ipc = IpcServerHandle::spawn_on_with_token(
            "127.0.0.1:0".parse().unwrap(),
            cmd_tx.clone(),
            watch_rx.clone(),
            Some(token.clone()),
        )
        .expect("spawn loopback IPC server");
        let addr = ipc.local_addr();

        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-ipc-test".to_string())
                    .spawn(move || {
                        run_engine(
                            store,
                            cfg,
                            None,
                            None,
                            false,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        // Test while minimized-to-tray (`ui_live_preview = false`) to guarantee snapshots still sync.
        handle
            .send(EngineCommand::SetUiLivePreview(false))
            .expect("send SetUiLivePreview");

        let send_http = |method: &str, path: &str, body: Option<&str>| -> (u16, serde_json::Value) {
            let mut stream =
                TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect IPC");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let payload = body.unwrap_or("");
            let req = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                addr.port(),
                payload.len()
            );
            stream.write_all(req.as_bytes()).expect("write request");
            let mut raw = String::new();
            stream.read_to_string(&mut raw).expect("read response");
            let (head, json_body) = raw.split_once("\r\n\r\n").expect("HTTP response boundary");
            let status: u16 = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            let val: serde_json::Value =
                serde_json::from_str(json_body).expect("valid JSON response");
            (status, val)
        };

        // 1. GET /status
        let (code, st) = send_http("GET", "/status", None);
        assert_eq!(code, 200);
        assert_eq!(st["ok"], true);
        assert_eq!(st["zones"], expected_zones);
        assert_eq!(st["mode"], "normal");
        assert!(
            st["presets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "Kiln Ember")
        );

        // 2. POST /preset (case-insensitive)
        let (code, body) = send_http("POST", "/preset", Some(r#"{"name":"kiln ember"}"#));
        assert_eq!(code, 200);
        assert_eq!(body["ok"], true);
        assert_eq!(body["active_preset"], "Kiln Ember");

        let (code, st2) = send_http("GET", "/status", None);
        assert_eq!(code, 200);
        assert_eq!(st2["active_preset"], "Kiln Ember");
        assert_eq!(st2["mode"], "normal");

        // Wait for the debounced config save to flush Kiln Ember before the palette test.
        // Polls instead of sleeping a fixed time so a slow CI runner can't race it.
        let flush_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < flush_deadline
            && ConfigStore::new(&dir).load_or_default().active_preset.as_deref()
                != Some("kiln-ember")
        {
            thread::sleep(Duration::from_millis(100));
        }
        let disk_before_palette = ConfigStore::new(&dir).load_or_default();
        assert_eq!(
            disk_before_palette.active_preset.as_deref(),
            Some("kiln-ember")
        );

        // 3. POST /preset unknown -> 404 with presets list
        let (code, nf) = send_http("POST", "/preset", Some(r#"{"name":"no such preset"}"#));
        assert_eq!(code, 404);
        assert_eq!(nf["ok"], false);
        assert!(nf["presets"].as_array().is_some_and(|a| !a.is_empty()));

        // 4. POST /palette -> updates effective scene smoothly without overwriting saved preset on disk
        let (code, pal) = send_http(
            "POST",
            "/palette",
            Some(r##"{"primary":"#60A5FA","secondary":"#F59E0B","brightness":0.65}"##),
        );
        assert_eq!(code, 200);
        assert_eq!(pal["ok"], true);
        assert_eq!(pal["mode"], "ambient");
        let snap_pal = handle.rx.borrow().clone();
        assert_eq!(snap_pal.ipc_mode, IpcLightingMode::Ambient);
        assert_eq!(snap_pal.effective_scene.params.color, [0x60, 0xA5, 0xFA]);
        assert_eq!(snap_pal.effective_scene.params.secondary, [0xF5, 0x9E, 0x0B]);
        assert_eq!(snap_pal.effective_scene.brightness, 65);
        assert_eq!(
            snap_pal.config.active_preset.as_deref(),
            Some("kiln-ember"),
            "POST /palette must not clobber saved active_preset"
        );
        assert_eq!(
            snap_pal.config.scene.params.color,
            [0xE0, 0x7A, 0x47],
            "POST /palette must not clobber saved scene color"
        );

        // 5. POST /mode gaming -> enters calm static gaming mode
        let (code, gm) = send_http("POST", "/mode", Some(r#"{"mode":"gaming"}"#));
        assert_eq!(code, 200);
        assert_eq!(gm["ok"], true);
        assert_eq!(gm["mode"], "gaming");
        let snap_gm = handle.rx.borrow().clone();
        assert_eq!(snap_gm.ipc_mode, IpcLightingMode::Gaming);
        assert_eq!(snap_gm.effective_scene.effect, EffectId::Solid);
        assert_eq!(snap_gm.effective_scene.brightness, 22);

        // 6. POST /mode normal -> cleanly restores previous Kiln Ember preset
        let (code, nm) = send_http("POST", "/mode", Some(r#"{"mode":"normal"}"#));
        assert_eq!(code, 200);
        assert_eq!(nm["ok"], true);
        assert_eq!(nm["mode"], "normal");
        assert_eq!(nm["active_preset"], "Kiln Ember");
        let snap_restored = handle.rx.borrow().clone();
        assert_eq!(snap_restored.ipc_mode, IpcLightingMode::Normal);
        assert_eq!(snap_restored.effective_scene.effect, EffectId::Gradient);
        assert_eq!(snap_restored.effective_scene.brightness, 78);
        assert_eq!(snap_restored.effective_scene.params.color, [0xE0, 0x7A, 0x47]);

        // Verify disk config still holds Kiln Ember untouched by palette/gaming modes
        let disk_after = ConfigStore::new(&dir).load_or_default();
        assert_eq!(disk_after.active_preset.as_deref(), Some("kiln-ember"));
        assert_eq!(disk_after.scene.params.color, [0xE0, 0x7A, 0x47]);

        // 7. Error status codes
        let (code, _) = send_http("GET", "/preset", None);
        assert_eq!(code, 405);
        let (code, _) = send_http("POST", "/mode", Some(r#"{"mode":"invalid"}"#));
        assert_eq!(code, 400);
        let (code, _) = send_http("GET", "/unknown", None);
        assert_eq!(code, 404);

        ipc.shutdown();
        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rgb_handoff_buffers_and_frame_shells_reuse_allocations_and_intervals_scale() {
        assert_eq!(conflict_scan_interval(true), Duration::from_secs(30));
        assert_eq!(conflict_scan_interval(false), Duration::from_secs(60));
        // hid_needs_fast_rescan = false (healthy or no HID hardware ever present) -> 60s
        assert_eq!(hw_rescan_interval(false, true, true), Duration::from_secs(60));
        assert_eq!(hw_rescan_interval(false, false, false), Duration::from_secs(60));
        // hid_needs_fast_rescan = true (offline/error/dropped) or OpenRGB disconnected -> 10s
        assert_eq!(hw_rescan_interval(true, true, true), Duration::from_secs(10));
        assert_eq!(hw_rescan_interval(false, true, false), Duration::from_secs(10));

        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Rainbow;
        let geoms: Vec<ZoneGeometry> = cfg.zones.iter().map(ZoneGeometry::from_layout).collect();
        let mut frames = rebuild_zone_frame_shells(&cfg.zones, &geoms);
        let id_ptr_0 = frames[0].zone_id.as_ptr();
        let name_ptr_0 = frames[0].zone_name.as_ptr();
        let colors_ptr_0 = frames[0].colors.as_ptr();

        render_all_frames_into(
            &cfg.zones,
            &geoms,
            &cfg.scene,
            0.25,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
            &mut frames,
        );
        let mut hw_buf: Vec<Vec<[u8; 3]>> = Vec::new();
        let mut worker_buf: Vec<Vec<[u8; 3]>> = Vec::new();
        copy_frame_colors_into(&frames, &mut hw_buf);
        copy_zone_colors_into(&hw_buf, &mut worker_buf);
        assert!(zone_colors_equal(&hw_buf, &worker_buf));

        let hw_ptr_0 = hw_buf[0].as_ptr();
        let worker_ptr_0 = worker_buf[0].as_ptr();

        render_all_frames_into(
            &cfg.zones,
            &geoms,
            &cfg.scene,
            0.75,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
            &mut frames,
        );
        copy_frame_colors_into(&frames, &mut hw_buf);
        copy_zone_colors_into(&hw_buf, &mut worker_buf);

        // ZoneFrame metadata strings, color buffers, and RGB handoff Vec buffers stay at identical allocations
        assert_eq!(frames[0].zone_id.as_ptr(), id_ptr_0);
        assert_eq!(frames[0].zone_name.as_ptr(), name_ptr_0);
        assert_eq!(frames[0].colors.as_ptr(), colors_ptr_0);
        assert_eq!(hw_buf[0].as_ptr(), hw_ptr_0);
        assert_eq!(worker_buf[0].as_ptr(), worker_ptr_0);
        assert!(zone_colors_equal(&hw_buf, &worker_buf));
    }

    #[test]
    fn frame_pool_avoids_cloning_while_watch_and_ui_hold_previous_snapshots() {
        let cfg = AppConfig::default();
        let geoms: Vec<ZoneGeometry> = cfg.zones.iter().map(ZoneGeometry::from_layout).collect();
        let mut pool = FramePool::new(&cfg.zones, &geoms);
        let slot_ptrs: Vec<*const ZoneFrame> = pool.slots.iter().map(|s| s.as_ptr()).collect();

        let mut watch_held: Option<Arc<Vec<ZoneFrame>>> = None;
        let mut ui_held: Option<Arc<Vec<ZoneFrame>>> = None;
        let mut scratch = EffectScratch::new();
        let empty_clocks = HashMap::new();

        for step in 0..10 {
            let t = step as f64 * 0.033;
            let buf = pool.acquire_mut();
            render_all_frames_into_with_clocks(
                &cfg.zones,
                &geoms,
                &cfg.scene,
                t,
                t,
                t,
                &empty_clocks,
                &SensorSnapshot::default(),
                &InputContext::empty(),
                None,
                &mut scratch,
                buf,
            );
            let published = pool.active_arc();
            assert!(
                slot_ptrs.contains(&published.as_ptr()),
                "FramePool should reuse pre-allocated Arc slots instead of cloning"
            );
            // Simulate UI holding the previous snapshot while watch holds the latest published snapshot
            ui_held = watch_held;
            watch_held = Some(published);
        }
        drop(ui_held);
        drop(watch_held);
    }

    #[test]
    fn capped_command_deadline_enforces_30fps_floor_and_wakes_idle_immediately() {
        let t0 = Instant::now();
        // Rapid drag 7ms after last frame during 33ms active tick -> capped at t0 + 33ms (does not drop to now)
        let active_deadline = t0 + Duration::from_millis(ACTIVE_TICK_MS);
        let capped_active = capped_command_deadline(active_deadline, t0);
        assert_eq!(capped_active, t0 + Duration::from_millis(ACTIVE_TICK_MS));

        // Command during 250ms idle tick -> pulls deadline in to t0 + 33ms (immediate if >= 33ms elapsed)
        let idle_deadline = t0 + Duration::from_millis(IDLE_TICK_MS);
        let capped_idle = capped_command_deadline(idle_deadline, t0);
        assert_eq!(capped_idle, t0 + Duration::from_millis(ACTIVE_TICK_MS));
    }

    #[test]
    fn dead_engine_clears_is_alive_and_send_returns_error() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_alive_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-alive-test".to_string())
                    .spawn(move || {
                        run_engine(
                            store,
                            cfg,
                            None,
                            None,
                            false,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        assert!(handle.is_alive());
        assert!(handle.send(EngineCommand::SetBrightness(60)).is_ok());

        handle.shutdown();
        assert!(!handle.is_alive());
        assert!(handle.send(EngineCommand::SetBrightness(70)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_config_suppresses_background_autosave_until_explicit_mutation() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_corrupt_guard_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let initial = build_initial_snapshot(&cfg, false, Some("Corrupt backup".into()), true);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-corrupt-test".to_string())
                    .spawn(move || {
                        run_engine(
                            store,
                            cfg,
                            None,
                            Some("Corrupt backup".into()),
                            true,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        // Background window geometry save must NOT write defaults to disk while corrupt guard is active
        handle
            .send(EngineCommand::UpdateWindowState(
                crate::config::WindowState {
                    width: Some(1280.0),
                    height: Some(800.0),
                    ..Default::default()
                },
            ))
            .expect("send UpdateWindowState");
        thread::sleep(Duration::from_millis(750));
        assert!(
            !ConfigStore::new(&dir).exists(),
            "background window state save must not overwrite disk after corrupt config load"
        );
        assert!(handle.rx.borrow().loaded_from_corrupt_config);

        // Explicit user config edit lifts autosave suppression and persists cleanly
        handle
            .send(EngineCommand::SetBrightness(42))
            .expect("send SetBrightness");
        thread::sleep(Duration::from_millis(750));
        let reloaded = ConfigStore::new(&dir).load_or_default();
        assert_eq!(reloaded.scene.brightness, 42);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zone_override_journey_advances_independently_and_responds_to_seek_zone_effect() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_zone_journey_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.scene.effect = EffectId::Solid;

        let zone_id = cfg.zones[0].id.clone();
        cfg.scene.zone_overrides.insert(
            zone_id.clone(),
            ZoneOverride {
                effect: EffectId::CelestialOdyssey,
                params: SceneParams {
                    speed: 100, // 2.5x pace
                    ..SceneParams::default()
                },
                studio_stack: None,
            },
        );

        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-zone-journey-test".to_string())
                    .spawn(move || {
                        run_engine(
                            store,
                            cfg,
                            None,
                            None,
                            false,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        handle
            .send(EngineCommand::SeekZoneEffect {
                zone_id: zone_id.clone(),
                elapsed_s: 130.0,
            })
            .expect("send SeekZoneEffect");
        thread::sleep(Duration::from_millis(160));
        let snap = handle.rx.borrow().clone();
        let z_elapsed = snap
            .zone_effect_elapsed
            .get(&zone_id)
            .copied()
            .expect("zone journey elapsed published");
        assert!(
            (130.1..135.0).contains(&z_elapsed),
            "expected zone journey clock to seek to 130s and advance at 2.5x pace, got {z_elapsed}"
        );
        assert_eq!(snap.effect_elapsed, 0.0);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
