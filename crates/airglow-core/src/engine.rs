//! Threaded lighting, automation, and fan controller engine communicating with the Iced UI.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Condvar, Mutex, OnceLock, TryLockError, Weak,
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
    DesignId, FanChannelMode, MAX_CONFIG_PRESETS, OverviewTileKind, Preset, SavedLook, SceneConfig,
    TempUnit, UpdateChannel, ZoneConfig, ZoneOverride, apply_migrated_data, default_curves,
    default_data_dir, import_preset_json, is_builtin_preset, preset_id_from_name,
    preset_save_target,
};
use crate::cooling::{
    CoolingChannelSample, CoolingCurveMeta, CoolingRecorder, CoolingSampleInput,
    CoolingSessionSummary,
};
use crate::devices::{DiscoveredDevice, HidControllerSpec, HidOutputManager};
use crate::effects::{self, EffectId, EffectScratch, Layer, LayerKind, LayerStack, SceneParams};
use crate::fans::{self, FanHysteresis, FanRamp};
use crate::geometry::{self, CANVAS_H, CANVAS_W, ZoneGeometry, ZoneLayout};
use crate::inputs::{
    AUDIO_BANDS, AudioAnalyzer, AudioFrame, InputContext, ScreenFrame, ScreenSampler,
};
use crate::ipc::{
    self, IpcCommandReply, IpcLightingMode, IpcPaletteOverride, IpcServerHandle,
};
use crate::lhm_control::{DEFAULT_DROP_FAILSAFE_DUTY, DrivenLhmChannels, LhmFanController};
use crate::migrate;
use crate::openrgb::{OpenRgbClient, OpenRgbControllerMeta, OpenRgbStatus, OpenRgbZoneRoutes};
use crate::lighting_setup::{self, Bridge, Change, Inventory, LightCheck};
use crate::lighting_usb;
mod channel_frame;
mod channel_worker;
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
// Leave firmware in control for at most one background tick while the
// sensor worker starts. A completed poll, even a failed one, ends this wait.
const FIRST_FAN_SAMPLE_WAIT: Duration = Duration::from_millis(250);

/// Auto-tune channel id standing for every NZXT hub fan (they share one duty).
const TUNE_HUB_ID: &str = "hub";
/// Name of the fan curve the auto-tune proposes.
pub const TUNED_CURVE: &str = "tuned";
const CONFLICT_SCAN_INTERVAL_OPEN: Duration = Duration::from_secs(30);
const CONFLICT_SCAN_INTERVAL_HIDDEN: Duration = Duration::from_secs(60);
const AUTO_UPDATE_INITIAL_DELAY: Duration = Duration::from_secs(10);
const AUTO_UPDATE_RECHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const IDENTIFY_SECS: f32 = 6.0;

fn engine_tick_period(animated: bool, waiting_for_first: bool) -> Duration {
    // The sensor channel does not wake the command receiver. A static
    // scene must still consume the first report before the USB timeout.
    Duration::from_millis(if animated || waiting_for_first { ACTIVE_TICK_MS } else { IDLE_TICK_MS })
}

/// `AIRGLOW_NO_HARDWARE=1` turns off every hardware write (HID LEDs, HID fan duty, OpenRGB,
/// LibreHardwareMonitor fan targets) and also disables the localhost IPC HTTP server
/// (`127.0.0.1:17421`) while keeping read-only telemetry. Used for UI previews and screenshots
/// alongside a running Airglow without device or port contention.
pub fn hardware_output_disabled() -> bool {
    std::env::var_os("AIRGLOW_NO_HARDWARE").is_some_and(|v| !v.is_empty() && v != "0")
        || preview_mode()
}

/// The interactive preview is isolated from the installed copy. Unlike the
/// developer screenshot flag, it also has its own profile and sample telemetry.
pub fn preview_mode() -> bool {
    std::env::var_os("AIRGLOW_PREVIEW").is_some_and(|v| v == "1")
}

/// Shared by the engine, startup checks and crash logging. The preview
/// never uses the installed profile or performs its legacy migration.
pub fn active_profile_dir() -> std::path::PathBuf {
    let root = default_data_dir();
    if preview_mode() {
        root.join("Preview")
    } else {
        root
    }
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

/// The compact fan list has a single source. The Fans page also shows every
/// motherboard header independently, including those without an RPM sensor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanRpmSource {
    None,
    Usb,
    Motherboard,
    /// Linux hwmon tachometers are read-only and can include GPU fans.
    Native,
    Demo,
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
    pub total_power_history: Arc<Vec<f32>>,
    /// CPU and GPU load (%) over the same window as the other histories.
    pub cpu_load_history: Arc<Vec<f32>>,
    pub gpu_load_history: Arc<Vec<f32>>,
    pub gpu_hotspot_history: Arc<Vec<f32>>,
    pub cost_history: Arc<Vec<f32>>,
    pub fan_temp: Option<f32>,
    pub fan_target: f32,
    pub fan_duty: u8,
    pub safety_override_reason: Option<String>,
    pub fan_rpms: Vec<(String, u16)>,
    pub fan_rpm_source: FanRpmSource,
    pub lhm_channels: Arc<Vec<LhmChannelStatus>>,
    /// Fan auto-tune progress and result (stage `Idle` when no run exists).
    pub fan_tune: Arc<FanTuneStatus>,
    pub lhm_auth_configured: bool,
    pub lhm_last_error: Option<String>,
    pub conflicts: Arc<Vec<ConflictingApp>>,
    pub idle_secs: u64,
    pub workstation_locked: bool,
    pub studio_test_beat: bool,
    pub studio_paused: bool,
    pub studio_speed_mult: f32,
    pub audio_frame: AudioFrame,
    pub audio_bands: [f32; AUDIO_BANDS],
    pub audio_bass: f32,
    pub screen_last_error: Option<String>,
    pub audio_last_error: Option<String>,
    pub cpu_temp_peak: f32,
    pub gpu_temp_peak: f32,
    pub power_peak_w: f32,
    pub sleep_timer_remaining_s: Option<u32>,
    pub activity_log: Arc<Vec<ActivityEvent>>,
    pub cooling_recording: bool,
    pub cooling_sample_count: usize,
    pub cooling_session_count: usize,
    pub cooling_sessions: Arc<Vec<CoolingSessionSummary>>,
    pub cooling_last_error: Option<String>,
    pub last_notice: Option<String>,
    pub loaded_from_corrupt_config: bool,
    pub update_status: UpdateStatus,
    pub update_last_error: Option<String>,
    pub hid_devices: Arc<Vec<DiscoveredDevice>>,
    pub usb_controllers: Arc<Vec<lighting_usb::Controller>>,
    pub openrgb: OpenRgbStatus,
    /// Discovery details stay in-process. Reports expose only reviewed fields.
    pub openrgb_meta: Arc<Vec<OpenRgbControllerMeta>>,
    pub led_setup: Arc<Inventory>,
    pub checking_leds: Option<String>,
    pub using_sample_zones: bool,
    pub has_real_hardware: bool,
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
    MoveStudioLayer {
        id: u64,
        up: bool,
    },
    UpdateStudioLayer(Layer),
    StudioSurpriseMe,
    SaveStudioEffect {
        name: String,
        replace: Option<String>,
    },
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
    SaveCurrentPreset {
        name: String,
        replace: Option<String>,
    },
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
    SetFanMinDuty(u8),
    StartSleepTimer(u16),
    CancelSleepTimer,
    StartCoolingRecording,
    StopCoolingRecording,
    DeleteCoolingSession(String),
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
    LightingSetup(lighting_setup::Action),
    UsbController(lighting_usb::Action),
    UpdateZone(ZoneConfig),
    UpdateZoneLayout { zone_id: String, x: f32, y: f32 },
    EditLayout(geometry::LayoutEdit),
    CycleZoneColorOrder(String),
    RediscoverZones,
    RemoveZone(String),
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
    DismissUpdateError,
    SetUpdateChannel(UpdateChannel),
    SetAutoCheckUpdates(bool),
    SetFullscreenFillWidth(bool),
    /// Hide (`true`) or show again (`false`) the conflict warning for one app name.
    SetConflictWarningHidden { name: String, hidden: bool },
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
    PrepareBackendSetup {
        lifetime: Weak<()>,
        ready: mpsc::Sender<Result<String, String>>,
    },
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
    SystemSuspend,
    SystemResume,
    SystemShutdown,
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

#[derive(Debug, Clone, PartialEq)]
struct SceneCrossfadeSig {
    on: bool,
    brightness: u8,
    effect: EffectId,
    color: [u8; 3],
    secondary: [u8; 3],
    hot_color: [u8; 3],
    colors: Vec<[u8; 3]>,
    active_studio_effect: Option<String>,
    studio_stack: Option<LayerStack>,
    zone_overrides: BTreeMap<String, ZoneOverride>,
}

impl SceneCrossfadeSig {
    fn from_scene(scene: &SceneConfig) -> Self {
        let uses_base_studio = scene.effect == EffectId::Studio
            || scene
                .zone_overrides
                .values()
                .any(|ov| ov.effect == EffectId::Studio && ov.studio_stack.is_none());
        Self {
            on: scene.on,
            brightness: scene.brightness,
            effect: scene.effect,
            color: scene.params.color,
            secondary: scene.params.secondary,
            hot_color: scene.params.hot_color,
            colors: scene.params.colors.clone(),
            active_studio_effect: scene.active_studio_effect.clone(),
            studio_stack: uses_base_studio.then(|| scene.studio_stack.clone()),
            zone_overrides: scene.zone_overrides.clone(),
        }
    }
}

/// Smooth per-LED cubic-smoothstep RGB crossfader (350ms default) keyed by `zone_id` for seamless
/// visual and hardware transitions whenever the active scene, effect, brightness, colors,
/// overrides, studio stack, or power state changes, supporting glitch-free mid-fade retargeting.
pub struct RgbCrossfader {
    prev_colors: HashMap<String, Vec<[u8; 3]>>,
    from_colors: HashMap<String, Vec<[u8; 3]>>,
    last_target_colors: HashMap<String, Vec<[u8; 3]>>,
    started_at: Option<Instant>,
    duration: Duration,
}

impl RgbCrossfader {
    pub fn new(duration: Duration) -> Self {
        Self {
            prev_colors: HashMap::new(),
            from_colors: HashMap::new(),
            last_target_colors: HashMap::new(),
            started_at: None,
            duration,
        }
    }

    #[inline]
    fn blend_weight(&self, start: Instant, now: Instant) -> Option<u32> {
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        let total = self.duration.as_secs_f32().max(1e-4);
        let u = (elapsed / total).clamp(0.0, 1.0);
        if u < 1.0 {
            let k = u * u * (3.0 - 2.0 * u);
            Some((k * 65536.0 + 0.5) as u32)
        } else {
            None
        }
    }

    /// Advances `from_colors` to the exact blended state at `now` when an active fade is
    /// retargeted mid-flight (so 30 Hz slider drags glide continuously without freezing or jumping).
    fn advance_from_to_current_blend(&mut self, now: Instant) -> bool {
        let Some(start) = self.started_at else {
            return false;
        };
        let Some(w) = self.blend_weight(start, now) else {
            return false;
        };
        if self.from_colors.is_empty() || self.last_target_colors.is_empty() {
            return false;
        }
        let inv_w = 65536u32.saturating_sub(w);
        for (zid, from_zone) in &mut self.from_colors {
            if let Some(target_zone) = self.last_target_colors.get(zid)
                && from_zone.len() == target_zone.len()
            {
                for (src, &dst) in from_zone.iter_mut().zip(target_zone.iter()) {
                    src[0] = ((src[0] as u32 * inv_w + dst[0] as u32 * w + 32768) >> 16) as u8;
                    src[1] = ((src[1] as u32 * inv_w + dst[1] as u32 * w + 32768) >> 16) as u8;
                    src[2] = ((src[2] as u32 * inv_w + dst[2] as u32 * w + 32768) >> 16) as u8;
                }
            }
        }
        true
    }

    pub fn trigger(&mut self, now: Instant) {
        if self.advance_from_to_current_blend(now) {
            for (zid, prev_vec) in &self.prev_colors {
                if !self.from_colors.contains_key(zid) {
                    self.from_colors.insert(zid.clone(), prev_vec.clone());
                }
            }
            self.started_at = Some(now);
        } else if !self.prev_colors.is_empty() {
            copy_color_map_into(&self.prev_colors, &mut self.from_colors);
            self.started_at = Some(now);
        }
    }

    /// Snapshots `frames` (or advances an in-flight fade to `now`) directly as the crossfade origin
    /// without needing per-tick `prev_colors` copies during steady-state rendering.
    fn trigger_from_frames(&mut self, frames: &[ZoneFrame], now: Instant) {
        if frames.is_empty() {
            return;
        }
        if self.advance_from_to_current_blend(now) {
            for frame in frames {
                match self.from_colors.get_mut(&frame.zone_id) {
                    Some(existing) if existing.len() == frame.colors.len() => {}
                    Some(existing) => {
                        existing.clear();
                        existing.extend_from_slice(&frame.colors);
                    }
                    None => {
                        self.from_colors
                            .insert(frame.zone_id.clone(), frame.colors.clone());
                    }
                }
            }
            self.from_colors
                .retain(|zid, _| frames.iter().any(|f| &f.zone_id == zid));
            self.started_at = Some(now);
        } else {
            copy_frame_map_into(frames, &mut self.from_colors);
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
        if let Some(w) = self.blend_weight(start, now) {
            copy_frame_map_into(frames, &mut self.last_target_colors);
            let inv_w = 65536u32.saturating_sub(w);
            for frame in frames.iter_mut() {
                if let Some(from_zone) = self.from_colors.get(&frame.zone_id)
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
            self.last_target_colors.clear();
            false
        }
    }

    /// Blends `frames` in place if a crossfade is running, records the blended output as the
    /// latest frame, and returns `true` while the crossfade is still in progress.
    pub fn apply(&mut self, frames: &mut [ZoneFrame], now: Instant) -> bool {
        let active = self.apply_in_place(frames, now);
        copy_frame_map_into(frames, &mut self.prev_colors);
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

#[cfg(test)]
fn copy_zone_colors_into(src: &[Vec<[u8; 3]>], dst: &mut Vec<Vec<[u8; 3]>>) {
    if dst.len() != src.len() {
        dst.resize_with(src.len(), Vec::new);
    }
    for (slot, colors) in dst.iter_mut().zip(src.iter()) {
        slot.clear();
        slot.extend_from_slice(colors);
    }
}

fn copy_frame_map_into(frames: &[ZoneFrame], dst: &mut HashMap<String, Vec<[u8; 3]>>) {
    dst.retain(|zid, _| frames.iter().any(|f| &f.zone_id == zid));
    for frame in frames {
        if let Some(slot) = dst.get_mut(&frame.zone_id) {
            slot.clear();
            slot.extend_from_slice(&frame.colors);
        } else {
            dst.insert(frame.zone_id.clone(), frame.colors.clone());
        }
    }
}

fn copy_color_map_into(
    src: &HashMap<String, Vec<[u8; 3]>>,
    dst: &mut HashMap<String, Vec<[u8; 3]>>,
) {
    dst.retain(|zid, _| src.contains_key(zid));
    for (zid, colors) in src {
        if let Some(slot) = dst.get_mut(zid) {
            slot.clear();
            slot.extend_from_slice(colors);
        } else {
            dst.insert(zid.clone(), colors.clone());
        }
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

fn sdk_disconnect_delay(retried: &mut bool) -> Duration {
    if std::mem::replace(retried, true) {
        HW_RESCAN_RETRY_INTERVAL
    } else {
        Duration::ZERO
    }
}

/// Startup races only affect the SDK. Keep HID discovery on its own schedule.
/// The five-second keepalive checks for a changed device list on live streams
/// and re-probes an empty server that could still be enumerating hardware.
fn sdk_rescan_interval(status: &OpenRgbStatus) -> Duration {
    if status.starting {
        Duration::from_millis(450)
    } else if status.connected {
        HW_KEEPALIVE_INTERVAL
    } else {
        HW_RESCAN_RETRY_INTERVAL
    }
}

/// Caps early command wake-ups so rapid slider drags cannot exceed `ACTIVE_TICK_MS` (30 FPS),
/// while waking immediately whenever at least one active frame interval has elapsed (e.g. idle).
fn capped_command_deadline(next_tick_deadline: Instant, last_frame_time: Instant) -> Instant {
    next_tick_deadline.min(last_frame_time + Duration::from_millis(ACTIVE_TICK_MS))
}

/// Resolves whether the current hardware scan report should run in explicit-rediscovery
/// mode (ignoring `dismissed_zone_ids`), keeping explicit mode active until both:
/// 1. `airglow-hw` has processed the `RediscoverZones` `rescan_gen`, and
/// 2. any in-flight asynchronous OpenRGB connection probe has settled.
fn advance_explicit_rediscover(
    pending_rescan_gen: &mut Option<u64>,
    rescan_gen_acked: u64,
    openrgb_enabled: bool,
    openrgb_probe_in_flight: bool,
) -> bool {
    let Some(target_gen) = *pending_rescan_gen else {
        return false;
    };
    if rescan_gen_acked < target_gen {
        return true;
    }
    if !(openrgb_enabled && openrgb_probe_in_flight) {
        *pending_rescan_gen = None;
    }
    true
}

/// Clears any persisted post-update failure banner and resets transient `UpdateStatus::Error`
/// back to `UpdateStatus::Idle` without disturbing `Available` / `ReadyToRestart` states.
fn apply_dismiss_update_error(
    update_last_error: &mut Option<String>,
    update_status: &mut UpdateStatus,
) {
    *update_last_error = None;
    if matches!(update_status, UpdateStatus::Error(_)) {
        *update_status = UpdateStatus::Idle;
    }
}

/// An automatic check may have started since the UI read its snapshot.
/// Publish the new channel and clear the previous channel's result together.
fn change_update_channel(
    current: &mut UpdateChannel,
    status: &mut UpdateStatus,
    next: UpdateChannel,
) -> bool {
    if *current == next || !status.can_check_or_change_channel() {
        return false;
    }
    *current = next;
    *status = UpdateStatus::Idle;
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateMode {
    Disabled,
    ReleasePage,
    WindowsInstaller,
}

fn update_mode(demo: bool, isolated: bool) -> UpdateMode {
    if demo || isolated {
        UpdateMode::Disabled
    } else if cfg!(windows) {
        UpdateMode::WindowsInstaller
    } else {
        UpdateMode::ReleasePage
    }
}

/// Returns `true` when the engine should trigger an automatic update check:
/// `auto_check_enabled` is `true`, `status` is `Idle` or `UpToDate`, and either no check has
/// run yet after the initial 10 s launch grace period or 24 hours have elapsed since `last_check`.
fn should_auto_check_updates(
    auto_check_enabled: bool,
    status: &UpdateStatus,
    uptime: Duration,
    last_check: Option<Instant>,
    now: Instant,
) -> bool {
    if !auto_check_enabled
        || !matches!(status, UpdateStatus::Idle | UpdateStatus::UpToDate { .. })
    {
        return false;
    }
    match last_check {
        None => uptime >= AUTO_UPDATE_INITIAL_DELAY,
        Some(prev) => now.saturating_duration_since(prev) >= AUTO_UPDATE_RECHECK_INTERVAL,
    }
}

struct SensorWorkerReport {
    lhm_source_gen: u64,
    resume_gen: u64,
    sampled_at: Instant,
    sensors: Arc<SensorSnapshot>,
    thermal_reason: Option<&'static str>,
    exes: Option<HashSet<String>>,
    conflicts: Option<Vec<ConflictingApp>>,
    lhm_errors: HashMap<String, String>,
    lhm_last_error: Option<String>,
}

fn sensor_report_is_fresh(sampled_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(sampled_at) <= SENSOR_STALE_AFTER
}

fn may_drive_fans_from(sample: &SensorSnapshot, sampled_at: Instant, now: Instant) -> bool {
    sample.has_live_sensors() && sensor_report_is_fresh(sampled_at, now)
}

fn sensor_worker_poller(no_hardware: bool) -> SensorPoller {
    let mut poller = SensorPoller::new();
    if !cfg!(test) && !no_hardware {
        poller.enable_native_sensors();
    }
    poller
}

/// Keep the selected source identifiable but remove all old readings, including
/// RPMs. A new native poll is required to make the source live again.
fn expire_native_readings(sensors: &mut Arc<SensorSnapshot>) -> bool {
    if sensors.native.is_none() || (!sensors.online && sensors.readings.is_empty()) {
        return false;
    }
    *sensors = Arc::new(SensorSnapshot {
        native: sensors.native,
        cpu_name: sensors.cpu_name.clone(),
        gpu_name: sensors.gpu_name.clone(),
        ..SensorSnapshot::default()
    });
    true
}

/// Advance only on polls, never on a repeated queued target or an engine frame.
/// A lost connection cannot establish that a hot component has cooled.
#[derive(Default)]
struct ThermalGuard {
    active: [Option<&'static str>; 4],
}

impl ThermalGuard {
    fn reason(&self) -> Option<&'static str> {
        self.active.iter().flatten().copied().next()
    }

    fn observe(&mut self, sample: &SensorSnapshot) {
        if !fan_sample_live(sample, false) {
            return;
        }
        // A cool CPU cannot clear an alarm for a missing GPU or coolant
        // sensor. Track simultaneous trips until each has a real reading.
        for (active, (name, hot)) in self.active.iter_mut().zip(fans::thermal_checks(sample)) {
            if let Some(hot) = hot {
                *active = hot.then_some(name);
            }
        }
    }
}

/// Generation counters request one-time work such as handing a fan back to
/// firmware. The current power state decides whether output may restart.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum FanPower {
    #[default]
    Running,
    Suspended,
    ShuttingDown,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
struct WorkerSharedConfig {
    fan_power: FanPower,
    lhm_url: String,
    lhm_source_gen: u64,
    demo_mode: bool,
    lhm_auth: Option<String>,
    lhm_targets: BTreeMap<String, u8>,
    lhm_targets_gen: u64,
    lhm_force_resend_gen: u64,
    lhm_release_gen: u64,
    backend_setup: Option<mpsc::Sender<Result<String, String>>>,
    tune_running: bool,
    lhm_test_ids: Vec<String>,
    lhm_curve_ids: HashSet<String>,
    temp_source: crate::config::TempSource,
    fan_min_duty: u8,
    fan_failsafe_duty: u8,
    watched_exes_lower: Vec<String>,
    watched_exes_gen: u64,
    lit_vendors: Vec<String>,
    ui_active: bool,
    force_conflict_scan_gen: u64,
    lhm_reset_gen: u64,
    stop: bool,
}

impl WorkerSharedConfig {
    fn park_fans(&mut self, power: FanPower) {
        if self.fan_power == FanPower::ShuttingDown {
            return;
        }
        if self.fan_power == FanPower::Running {
            self.lhm_release_gen = self.lhm_release_gen.wrapping_add(1);
        }
        self.fan_power = power;
        self.tune_running = false;
        self.lhm_test_ids.clear();
        self.lhm_curve_ids.clear();
        if !self.lhm_targets.is_empty() {
            self.lhm_targets.clear();
            self.lhm_targets_gen = self.lhm_targets_gen.wrapping_add(1);
        }
    }

    fn resume_fans(&mut self) -> u64 {
        if !self.stop && self.fan_power != FanPower::ShuttingDown {
            self.fan_power = FanPower::Running;
            self.lhm_reset_gen = self.lhm_reset_gen.wrapping_add(1);
            self.lhm_force_resend_gen = self.lhm_force_resend_gen.wrapping_add(1);
        }
        self.lhm_force_resend_gen
    }

    /// Rescans keep the current source, including its outage recovery state.
    /// A different server must enumerate its own channels before the first POST.
    fn select_lhm_source(&mut self, url: &str) -> u64 {
        if self.lhm_url != url {
            self.lhm_url = url.to_owned();
            self.lhm_source_gen = self.lhm_source_gen.wrapping_add(1);
            self.lhm_targets.clear();
            self.lhm_targets_gen = self.lhm_targets_gen.wrapping_add(1);
            self.tune_running = false;
            self.lhm_test_ids.clear();
            self.lhm_curve_ids.clear();
        }
        self.lhm_source_gen
    }

    fn supersedes_poll(&self, pending: &Self) -> bool {
        self.stop
            || self.fan_power != FanPower::Running
            || self.lhm_force_resend_gen != pending.lhm_force_resend_gen
            || self.lhm_source_gen != pending.lhm_source_gen
            || self.lhm_release_gen != pending.lhm_release_gen
    }

    fn accept_fan_poll(&mut self, current: &Self) -> bool {
        if current.supersedes_poll(self) {
            return false;
        }
        // A channel may have returned to Auto during GET. Never replay its
        // old manual target, including on a hot recovery.
        if current.lhm_targets_gen != self.lhm_targets_gen {
            self.lhm_targets.clone_from(&current.lhm_targets);
            self.lhm_targets_gen = current.lhm_targets_gen;
        }
        // A test can end at exactly the normal duty. Its ownership and the
        // configured floors can change independently of the numeric targets.
        self.tune_running = current.tune_running;
        self.lhm_test_ids.clone_from(&current.lhm_test_ids);
        self.lhm_curve_ids.clone_from(&current.lhm_curve_ids);
        self.temp_source = current.temp_source;
        self.fan_min_duty = current.fan_min_duty;
        self.fan_failsafe_duty = current.fan_failsafe_duty;
        true
    }

    /// GET can fail while POST still works. Protect only previously driven
    /// channels on the same server, without reducing a higher confirmed duty.
    fn protect_on_sensor_loss(
        &self,
        controller: &mut LhmFanController,
        latest: &Mutex<Self>,
        emergency: &AtomicBool,
    ) {
        let mut driven = controller.driven_channels();
        if driven.url.is_empty() || driven.url != self.lhm_url {
            return;
        }
        let deadline = Instant::now() + crate::sensors::LHM_READ_DEADLINE;
        driven.ids.sort_by_key(|id| (!self.lhm_test_ids.contains(id), !self.lhm_curve_ids.contains(id)));
        let count = driven.ids.len();
        for (index, id) in driven.ids.into_iter().enumerate() {
            // Recheck after the GET and between POSTs. Auto, a new source,
            // cancellation and emergency release take precedence. No I/O under lock.
            let floor = {
                let current = latest.lock().unwrap_or_else(|p| p.into_inner());
                if current.supersedes_poll(self)
                    || emergency.load(Ordering::Acquire)
                    || Instant::now() >= deadline
                {
                    break;
                }
                if !self.lhm_targets.contains_key(&id) && !current.lhm_targets.contains_key(&id) {
                    // Auto was already selected before this failed poll.
                    None
                } else if !current.lhm_targets.contains_key(&id) {
                    continue;
                } else if self.tune_running && self.lhm_test_ids.contains(&id)
                    && current.tune_running && current.lhm_test_ids.contains(&id)
                {
                    Some(100)
                } else if self.lhm_curve_ids.contains(&id) && current.lhm_curve_ids.contains(&id) {
                    Some(current.fan_failsafe_duty.clamp(crate::config::MIN_FAN_DUTY, 100))
                } else {
                    continue;
                }
            };
            if let Some(floor) = floor {
                let now = Instant::now();
                let share = deadline.saturating_duration_since(now) / (count - index) as u32;
                controller.raise_driven_to(&id, floor, now + share);
            } else {
                controller.release(&driven.url, driven.auth.as_deref(), &id);
            }
        }
    }

    fn apply_present_channels(
        &mut self,
        controller: &mut LhmFanController,
        sample: &SensorSnapshot,
        thermal: &ThermalGuard,
    ) {
        // After an outage, saved targets may include controls on a different board.
        // Filter this worker-local snapshot before both immediate and recovery writes.
        let blind = fans::source_temp(sample, self.temp_source).is_none();
        self.lhm_targets.retain(|id, duty| {
            let Some(ch) = sample.lhm_fan_channels.iter().find(|ch| ch.id == *id) else {
                return false;
            };
            // A queued low target may predate this hot poll. Only raise existing
            // controlled fans here. Pump policy stays with the engine.
            if !ch.is_pump && (thermal.reason().is_some()
                || (self.tune_running && self.lhm_test_ids.contains(id) && sample.thermal_incomplete()))
            {
                *duty = 100;
            } else if blind && self.lhm_curve_ids.contains(id) {
                // A server can recover its control and RPM endpoints before
                // restoring temperature. A queued step must not undo the hold.
                *duty = (*duty)
                    .max(controller.confirmed_duty(id).unwrap_or_default())
                    .max(self.fan_failsafe_duty.clamp(crate::config::MIN_FAN_DUTY, 100));
            }
            true
        });
        if self.tune_running {
            controller.apply_unthrottled(
                &self.lhm_url,
                self.lhm_auth.as_deref(),
                &self.lhm_targets,
            );
        } else {
            controller.apply(&self.lhm_url, self.lhm_auth.as_deref(), &self.lhm_targets);
        }
    }
}

/// RPM labels such as "Fan 1" can be reused by an entirely different hub.
/// The hardware worker owns the physical layout. The engine gets only its generation.
#[derive(Default)]
struct HubInterlock {
    ports: Vec<(String, u8)>,
    generation: u64,
    temperature_known: bool,
    // Generation in which the test started, and the normal duty without the test.
    test: Option<(u64, u8)>,
}

fn all_hubs_measured(hubs: &[(String, u8)], rpms: &[(u8, u16)]) -> bool {
    // Both lists come from the same poll in controller/port order. An empty
    // controller, a previously spinning port at zero or a stale list cannot
    // authorize a low step that is broadcast to every connected controller.
    !hubs.is_empty()
        && hubs.iter().all(|&(_, mask)| mask != 0)
        && rpms.iter().all(|&(_, rpm)| rpm > 0)
        && hubs.iter()
            .flat_map(|&(_, mask)| (0..8u8).filter(move |port| mask & (1 << port) != 0))
            .eq(rpms.iter().map(|&(port, _)| port))
}

#[cfg_attr(test, derive(Default))]
struct HwDesiredState {
    frames: Option<Arc<Vec<ZoneFrame>>>,
    frame_check: Option<channel_frame::Request>,
    zone_orders: Vec<ColorOrder>,
    zone_ids: Vec<String>,
    dismissed_zone_ids: Vec<String>,
    zone_meta_gen: u64,
    frame_gen: u64,
    fan_duty: Option<u8>,
    fan_min_duty: u8,
    fan_power: FanPower,
    awaiting_sensor: bool,
    first_sample_deadline: Option<Instant>,
    hubs: HubInterlock,
    openrgb_enabled: bool,
    openrgb_host: String,
    openrgb_port: u16,
    openrgb_cfg_gen: u64,
    resize: Option<channel_worker::Submission>,
    rescan_gen: u64,
    led_paused: bool,
    blackout_gen: u64,
    blackout_ack_gen: u64,
    suspend_fan_gen: u64,
    suspend_ack_gen: u64,
    resume_gen: u64,
    shutdown: bool,
}

impl HwDesiredState {
    fn waiting_for_first_sample(&self, now: Instant) -> bool {
        self.first_sample_deadline.is_some_and(|deadline| now < deadline)
    }

    fn refresh_hubs(&mut self, ports: Vec<(String, u8)>) -> bool {
        if self.hubs.ports == ports {
            return false;
        }
        // A newly attached controller has no previous curve duty to hold
        // while blind. Losing an RPM sample on an existing hub is different.
        if !self.hubs.temperature_known
            && ports.iter().any(|(id, _)| !self.hubs.ports.iter().any(|(known, _)| known == id))
        {
            self.awaiting_sensor = true;
        }
        self.hubs.ports = ports;
        self.hubs.generation = self.hubs.generation.wrapping_add(1);
        true
    }

    fn park_fans(&mut self, power: FanPower, blackout: bool, ack: u64) {
        self.first_sample_deadline = None;
        if self.fan_power != FanPower::ShuttingDown {
            self.fan_power = power;
        }
        self.suspend_fan_gen = self.suspend_fan_gen.wrapping_add(1);
        self.suspend_ack_gen = self.suspend_ack_gen.max(ack);
        if blackout || self.fan_power == FanPower::ShuttingDown {
            self.led_paused = true;
            self.blackout_gen = self.blackout_gen.wrapping_add(1);
            self.blackout_ack_gen = self.blackout_ack_gen.max(ack);
        }
    }

    fn resume_fans(&mut self) {
        if self.shutdown || self.fan_power == FanPower::ShuttingDown {
            return;
        }
        self.first_sample_deadline = None;
        self.led_paused = false;
        self.fan_power = FanPower::Running;
        self.hubs.test = None;
        self.hubs.temperature_known = false;
        self.awaiting_sensor = true;
        self.resume_gen = self.resume_gen.wrapping_add(1);
    }

    /// Keep the curve and the reported target at the real handover floor.
    /// This also lets the ramp ease back down once a live sample arrives.
    fn hold_while_starting(&self, ramp: &mut FanRamp, failsafe: u8) {
        if self.awaiting_sensor {
            let hold = nzxt_handover_duty(self.fan_duty, Some(failsafe), None);
            if ramp.current().is_none_or(|current| current < f32::from(hold)) {
                ramp.set(hold);
            }
        }
    }

    /// Only a usable temperature after startup or resume can lower the handover duty.
    fn request_fan_duty(&mut self, duty: u8, min_duty: u8, temperature_known: bool) -> bool {
        if self.shutdown || self.fan_power != FanPower::Running {
            return false;
        }
        // Release the worker under the same lock as the first target. It
        // must never see the provisional failsafe between those two changes.
        let first = self.first_sample_deadline.take().is_some();
        let was_waiting = self.awaiting_sensor;
        self.hubs.temperature_known = temperature_known;
        self.awaiting_sensor &= !temperature_known;
        let duty = if self.awaiting_sensor {
            nzxt_handover_duty(self.fan_duty, Some(duty), None)
        } else {
            duty
        };
        let changed = first || self.fan_duty != Some(duty)
            || self.fan_min_duty != min_duty
            || was_waiting != self.awaiting_sensor;
        self.fan_duty = Some(duty);
        self.fan_min_duty = min_duty;
        changed
    }

    /// Re-read immediately before writing. A rescan or a bridge reconnect can
    /// take long enough to span an entire suspend/resume sequence.
    fn writable_fan_duty(
        &self,
        handled_suspend: u64,
        handled_resume: u64,
        requested: Option<u8>,
        acknowledged: Option<u8>,
    ) -> Option<(u8, u8)> {
        if self.shutdown
            || self.fan_power != FanPower::Running
            || self.suspend_fan_gen != handled_suspend
            || self.resume_gen != handled_resume
            || self.waiting_for_first_sample(Instant::now())
        {
            return None;
        }
        let mut duty = if self.awaiting_sensor {
            nzxt_handover_duty(requested, self.fan_duty, acknowledged)
        } else {
            self.fan_duty?
        };
        // The hardware worker can discover a new hub before the engine
        // sees the report. Never forward a test to an unmeasured layout.
        if let Some((enrolled, curve)) = self.hubs.test
            && enrolled != self.hubs.generation
        {
            duty = if self.awaiting_sensor { duty.max(curve) } else { curve };
        }
        Some((duty, self.fan_min_duty))
    }
}

#[derive(Default)]
struct SuspendSyncState {
    requested_gen: u64,
    usb_handover_result: Option<(u64, bool)>,
    required_lhm_release: u64,
    lhm_release_result: Option<(u64, bool)>,
}

impl SuspendSyncState {
    fn finish_usb(&mut self, generation: u64, confirmed: bool) {
        // A later blackout or worker cleanup for this same request cannot
        // turn an unconfirmed USB write into a successful handover.
        if self
            .usb_handover_result
            .is_none_or(|(last, _)| generation > last)
        {
            self.usb_handover_result = Some((generation, confirmed));
        }
    }

    /// USB and LHM have separate workers. A blackout alone cannot confirm
    /// that a remote manual duty has been handed back to firmware.
    fn outcome(&self, request: u64) -> Option<bool> {
        let (_, usb_ok) = self
            .usb_handover_result
            .filter(|(generation, _)| *generation >= request)?;
        if self.required_lhm_release == 0 {
            return Some(usb_ok);
        }
        self.lhm_release_result
            .filter(|(generation, _)| *generation >= self.required_lhm_release)
            .map(|(_, released)| usb_ok && released)
    }
}

struct EmergencyHandoverContext {
    tripped: AtomicBool,
    shared_cfg: Arc<(Mutex<WorkerSharedConfig>, Condvar)>,
    hw_desired: Arc<(Mutex<HwDesiredState>, Condvar)>,
    sensor_handover_done: Arc<(Mutex<bool>, Condvar)>,
    hw_handover_done: Arc<(Mutex<bool>, Condvar)>,
    last_driven_lhm: Mutex<DrivenLhmChannels>,
}

impl EmergencyHandoverContext {
    fn remember_driven_channels(&self, controller: &LhmFanController) {
        *self
            .last_driven_lhm
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = controller.driven_channels();
    }
}

fn emergency_handover_registry() -> &'static Mutex<Vec<Weak<EmergencyHandoverContext>>> {
    static REGISTRY: OnceLock<Mutex<Vec<Weak<EmergencyHandoverContext>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

fn register_emergency_handover(ctx: &Arc<EmergencyHandoverContext>) {
    let mut reg = emergency_handover_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    reg.retain(|w| w.strong_count() > 0);
    reg.push(Arc::downgrade(ctx));
}

/// Panic hooks run before unwinding. This very thread may still own any
/// one of these mutexes. Poisoned state is usable, a busy lock must wait
/// for the normal worker cleanup path.
fn emergency_lock<T>(mutex: &Mutex<T>) -> Option<std::sync::MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(err)) => Some(err.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Request fan handover for all running engines from the global panic hook.
pub fn emergency_fan_handover() {
    let Some(reg) = emergency_lock(emergency_handover_registry()) else { return };
    let contexts: Vec<_> = reg.iter().filter_map(Weak::upgrade).collect();
    drop(reg);
    execute_emergency_fan_handover_for(&contexts);
}

fn execute_emergency_fan_handover_for(contexts: &[Arc<EmergencyHandoverContext>]) {
    for ctx in contexts {
        ctx.tripped.store(true, Ordering::SeqCst);
    }
    for ctx in contexts {
        if let Some(mut wcfg) = emergency_lock(&ctx.shared_cfg.0) {
            wcfg.lhm_targets.clear();
            wcfg.tune_running = false;
            wcfg.lhm_release_gen = wcfg.lhm_release_gen.wrapping_add(1);
            wcfg.stop = true;
        }
        ctx.shared_cfg.1.notify_all();
        if let Some(mut hw) = emergency_lock(&ctx.hw_desired.0) {
            hw.shutdown = true;
        }
        ctx.hw_desired.1.notify_all();
    }

    // Condvar::wait_timeout must reacquire its mutex before returning.
    // In a panic even that reacquisition is not guaranteed to complete.
    let done = |flag: &Mutex<bool>| emergency_lock(flag).is_some_and(|guard| *guard);
    let wait_until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < wait_until && contexts.iter().any(|ctx| {
        !done(&ctx.sensor_handover_done.0) || !done(&ctx.hw_handover_done.0)
    }) {
        thread::sleep(Duration::from_millis(5));
    }
    if hardware_output_disabled() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    for ctx in contexts {
        if done(&ctx.sensor_handover_done.0) || Instant::now() >= deadline {
            continue;
        }
        let driven = emergency_lock(&ctx.last_driven_lhm).map(|state| state.clone());
        if let Some(driven) = driven {
            emergency_lhm_handover(&driven, deadline, || done(&ctx.sensor_handover_done.0));
        }
    }
}

fn emergency_lhm_handover(driven: &DrivenLhmChannels, deadline: Instant, finished: impl Fn() -> bool) {
    for id in &driven.ids {
        if Instant::now() >= deadline || finished() {
            break;
        }
        driven.emergency_release(id, deadline);
    }
}

#[cfg(test)]
mod emergency_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn context() -> Arc<EmergencyHandoverContext> {
        Arc::new(EmergencyHandoverContext {
            tripped: AtomicBool::new(false),
            shared_cfg: Arc::default(),
            hw_desired: Arc::default(),
            sensor_handover_done: Arc::new((Mutex::new(true), Condvar::new())),
            hw_handover_done: Arc::new((Mutex::new(true), Condvar::new())),
            last_driven_lhm: Mutex::default(),
        })
    }

    #[test]
    fn panic_handover_trips_every_context_even_when_the_panicking_thread_holds_locks() {
        let busy = context();
        let other = context();
        let locks = (
            busy.shared_cfg.0.lock().unwrap(),
            busy.hw_desired.0.lock().unwrap(),
            busy.sensor_handover_done.0.lock().unwrap(),
            busy.hw_handover_done.0.lock().unwrap(),
            busy.last_driven_lhm.lock().unwrap(),
        );
        let contexts = [Arc::clone(&busy), Arc::clone(&other)];
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            execute_emergency_fan_handover_for(&contexts);
            let _ = tx.send(());
        });
        let returned = rx.recv_timeout(Duration::from_secs(2)).is_ok();
        let tripped = other.tripped.load(Ordering::Acquire);
        drop(locks);
        worker.join().unwrap();
        assert!(returned, "panic handler waited for a lock held by its caller");
        assert!(tripped && busy.tripped.load(Ordering::Acquire));
        assert!(other.shared_cfg.0.lock().unwrap().stop);
        assert!(other.hw_desired.0.lock().unwrap().shutdown);
    }

    #[test]
    fn failed_emergency_auto_preserves_full_speed_only_on_the_unreleased_fan() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/lhm", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut requests = Vec::new();
            while requests.len() < 7 && Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                // Winsock can inherit nonblocking mode from the listener.
                // Keep accept bounded, then wait for the full loopback request.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let reject = requests.len() == 3 && line.contains("control%2F1&value=null");
                requests.push(line);
                let result = if reject { "error" } else { "ok" };
                let body = format!(r#"{{"result":"{result}"}}"#);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        let mut controller = LhmFanController::new();
        let targets = BTreeMap::from([
            ("/board/control/0".to_string(), 40),
            ("/board/control/1".to_string(), 100),
        ]);
        controller.apply(&url, None, &targets);
        let driven = controller.driven_channels();
        emergency_lhm_handover(&driven, Instant::now() + Duration::from_secs(1), || false);
        controller.release_driven_channels();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 7);
        assert!(requests[2].contains("control%2F0&value=null"));
        assert!(requests[3].contains("control%2F1&value=null"));
        assert!(requests[4].contains("control%2F1&value=100"), "{requests:?}");
    }
}

struct WorkerDoneNotifyGuard(Arc<(Mutex<bool>, Condvar)>);

impl Drop for WorkerDoneNotifyGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut done = lock.lock().unwrap_or_else(|p| p.into_inner());
        *done = true;
        cvar.notify_all();
    }
}

/// Tells the sensor worker to stop (releasing driven LHM channels back to BIOS) when the engine
/// thread exits for any reason, including a panic.
struct SensorShutdownGuard(Arc<(Mutex<WorkerSharedConfig>, Condvar)>);

impl Drop for SensorShutdownGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.stop = true;
        cvar.notify_all();
    }
}

/// Tells the hardware worker to shut down (blackout + fan handover) when the engine thread
/// exits for any reason, including a panic, so hub fans are never left on a frozen duty.
struct HwShutdownGuard(Arc<(Mutex<HwDesiredState>, Condvar)>);

impl Drop for HwShutdownGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.shutdown = true;
        cvar.notify_all();
    }
}

struct HwStatusReport {
    hid_devices: Vec<DiscoveredDevice>,
    usb_targets: Arc<Vec<lighting_usb::Target>>,
    usb_peer: Option<crate::owned_bridge::Peer>,
    hid_specs: Vec<HidControllerSpec>,
    hid_fan_port_rpms: Vec<(u8, u16)>,
    hub_generation: u64,
    hubs_measured: bool,
    openrgb: OpenRgbStatus,
    openrgb_meta: Arc<Vec<OpenRgbControllerMeta>>,
    openrgb_probe_in_flight: bool,
    bridge: Bridge,
    led_change: Change,
    led_ticket: u64,
    rescan_gen_acked: u64,
    fan_rpms: Vec<(String, u16)>,
    scan_gen: u64,
    rpm_gen: u64,
    rpm_polled_at: Option<Instant>,
}

/// A blocked worker cannot expire its own USB reports. Check the last
/// completed poll independently of whether the RPM numbers changed.
fn live_rpm_generation(generation: u64, polled_at: Option<Instant>, now: Instant) -> Option<u64> {
    polled_at
        .filter(|&at| now.saturating_duration_since(at) < HW_FAN_RPM_POLL_INTERVAL * 3)
        .map(|_| generation)
}

struct EngineAliveGuard {
    alive: Arc<AtomicBool>,
    suspend_sync: Arc<(Mutex<SuspendSyncState>, Condvar)>,
}

impl Drop for EngineAliveGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        let (lock, cvar) = &*self.suspend_sync;
        let _guard = lock.lock();
        cvar.notify_all();
    }
}

/// Held only while the elevated helper can stop or replace the sensor service.
/// Dropping the guard also resumes control after an error or cancelled prompt.
pub struct BackendSetupGuard {
    _lease: Arc<()>,
    /// The actual address at handover, after any edits queued during download.
    pub lhm_url: String,
}

pub struct EngineHandle {
    tx: mpsc::Sender<EngineCommand>,
    pub rx: watch::Receiver<EngineSnapshot>,
    alive: Arc<AtomicBool>,
    suspend_sync: Arc<(Mutex<SuspendSyncState>, Condvar)>,
    join: Option<thread::JoinHandle<()>>,
}

impl EngineHandle {
    pub fn start() -> Self {
        let preview = preview_mode();
        let store = ConfigStore::new(active_profile_dir());
        let fresh_preview = preview && !store.exists();
        let outcome = if preview {
            store.load_with_report()
        } else {
            store.load_or_migrate_with_report().0
        };
        let mut config = outcome.config;
        if !outcome.loaded_from_corrupt {
            config.introduce_chapters();
        }
        if preview {
            config.auto_check_updates = false;
            config.settings.start_with_windows = false;
            config.settings.global_hotkeys_enabled = false;
            config.settings.minimize_to_tray_on_close = false;
            config.settings.ipc_enabled = false;
            config.settings.lhm_url.clear();
            if fresh_preview {
                config.settings.demo_mode = true;
                config.seed_preview_scene();
            }
        }
        let loaded_from_corrupt = outcome.loaded_from_corrupt;
        let initial_notice = outcome.notice;
        let initial_geoms: Vec<ZoneGeometry> =
            config.zones.iter().map(|z| ZoneGeometry::from_accessory(z, config.accessories.get(&z.id))).collect();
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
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
                    suspend_sync_for_thread,
                    ipc_ctx,
                    Some(initial_geoms),
                    !preview,
                    None,
                )
            })
            .expect("spawn engine thread");

        Self {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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

    /// Create this on the UI thread, then call it on the helper's blocking
    /// thread just before launch. The worker must confirm Auto before setup.
    pub fn prepare_backend_setup(
        &self,
    ) -> impl FnOnce() -> Result<BackendSetupGuard, String> + Send + 'static {
        let tx = self.tx.clone();
        move || {
            let lease = Arc::new(());
            let (ready, result) = mpsc::channel();
            tx.send(EngineCommand::PrepareBackendSetup {
                lifetime: Arc::downgrade(&lease),
                ready,
            }).map_err(|_| "Setup stopped because the cooling engine is offline.".to_string())?;
            let lhm_url = result.recv_timeout(SENSOR_STALE_AFTER).map_err(|_| {
                "Setup stopped because the sensor service did not confirm fan control in time.".to_string()
            })??;
            Ok(BackendSetupGuard { _lease: lease, lhm_url })
        }
    }

    /// Wait up to `timeout` for USB fan handover, optional LED blackout and any
    /// outstanding LHM fan release. Read-only polling need not finish first.
    /// An unconfirmed USB or LHM handover, stopped engine or timeout returns `false`.
    /// A successful handover only confirms cooling. SDK blackout is best-effort
    /// and can be skipped if a channel change cannot release its stream in time.
    pub fn suspend_sync(&self, timeout: Duration) -> bool {
        if !self.is_alive() {
            return false;
        }
        let target_gen = {
            let (lock, _) = &*self.suspend_sync;
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            st.requested_gen = st.requested_gen.wrapping_add(1);
            st.requested_gen
        };
        if self.send(EngineCommand::SystemSuspend).is_err() {
            return false;
        }
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.suspend_sync;
        let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(released) = st.outcome(target_gen) {
                return released;
            }
            if !self.is_alive() {
                return false;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            let (g, _) = cvar
                .wait_timeout(st, rem)
                .unwrap_or_else(|p| p.into_inner());
            st = g;
        }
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
    let geoms: Vec<ZoneGeometry> = config.zones.iter().map(|z| ZoneGeometry::from_accessory(z, config.accessories.get(&z.id))).collect();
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
    let startup_duty = startup_hub_duty(config.settings.fan_failsafe_duty, !hardware_output_disabled());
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
        total_power_history: Arc::new(Vec::new()),
        cpu_load_history: Arc::new(Vec::new()),
        gpu_load_history: Arc::new(Vec::new()),
        gpu_hotspot_history: Arc::new(Vec::new()),
        cost_history: Arc::new(Vec::new()),
        fan_temp: None,
        fan_target: f32::from(startup_duty),
        fan_duty: startup_duty,
        safety_override_reason: None,
        fan_rpms: Vec::new(),
        fan_rpm_source: FanRpmSource::None,
        lhm_channels: Arc::new(Vec::new()),
        fan_tune: Arc::new(FanTuneStatus::default()),
        lhm_auth_configured,
        lhm_last_error: None,
        conflicts: Arc::new(Vec::new()),
        idle_secs: 0,
        workstation_locked: false,
        studio_test_beat: false,
        studio_paused: false,
        studio_speed_mult: 1.0,
        audio_frame: AudioFrame::default(),
        audio_bands: [0.0; AUDIO_BANDS],
        audio_bass: 0.0,
        screen_last_error: None,
        audio_last_error: None,
        cpu_temp_peak: 0.0,
        gpu_temp_peak: 0.0,
        power_peak_w: 0.0,
        sleep_timer_remaining_s: None,
        activity_log: Arc::new(Vec::new()),
        cooling_recording: false,
        cooling_sample_count: 0,
        cooling_session_count: 0,
        cooling_sessions: Arc::new(Vec::new()),
        cooling_last_error: None,
        last_notice,
        loaded_from_corrupt_config,
        update_status: UpdateStatus::Idle,
        update_last_error: None,
        hid_devices: Arc::new(Vec::new()),
        usb_controllers: Arc::default(),
        openrgb: OpenRgbStatus {
            starting: true,
            connected: false,
            controller_count: 0,
            message: "Scanning…".to_string(),
            controllers: Vec::new(),
        },
        openrgb_meta: Arc::default(),
        led_setup: Arc::new(Inventory::build(config, &[], &[], Bridge::Offline, Change::Idle, preview_mode())),
        checking_leds: None,
        using_sample_zones: geometry::is_sample_case_zones(&config.zones),
        has_real_hardware: false,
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

fn collect_needed_screen_displays(zones: &[ZoneConfig], scene: &SceneConfig, out: &mut Vec<u8>) {
    out.clear();
    if !scene.on || scene.brightness == 0 {
        return;
    }
    let any_default_zone = zones
        .iter()
        .any(|z| z.enabled && !scene.zone_overrides.contains_key(&z.id));
    if any_default_zone && scene.effect.needs_screen() {
        out.push(scene.params.display);
    }
    for (zid, ov) in &scene.zone_overrides {
        if !zones.iter().any(|z| z.enabled && z.id == *zid) {
            continue;
        }
        if ov.effect.needs_screen() && !out.contains(&ov.params.display) {
            out.push(ov.params.display);
        }
    }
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
    let mut picked_primary_display = need_screen;
    let mut need_audio = any_default_zone
        && (scene.effect.needs_audio()
            || (scene.effect == EffectId::Studio && scene.studio_stack.uses_audio()));

    for (zid, ov) in &scene.zone_overrides {
        if !zones.iter().any(|z| z.enabled && z.id == *zid) {
            continue;
        }
        if ov.effect.needs_screen() {
            need_screen = true;
            if !picked_primary_display {
                display = ov.params.display;
                picked_primary_display = true;
            }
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
    extra_screens: Option<&HashMap<u8, ScreenFrame>>,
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
            let alt_ctx;
            let eff_inputs = if ov.effect.needs_screen()
                && let Some(extra) = extra_screens.and_then(|m| m.get(&ov.params.display))
            {
                alt_ctx = InputContext::new(Some(extra.clone()), inputs.audio);
                &alt_ctx
            } else {
                inputs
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
                eff_inputs,
                scratch,
                out,
            );
        } else {
            let alt_ctx;
            let eff_inputs = if scene.effect.needs_screen()
                && let Some(extra) = extra_screens.and_then(|m| m.get(&scene.params.display))
            {
                alt_ctx = InputContext::new(Some(extra.clone()), inputs.audio);
                &alt_ctx
            } else {
                inputs
            };
            effects::render_effect_into(
                scene.effect,
                &scene.params,
                &scene.studio_stack,
                geom,
                render_t,
                scene.brightness,
                scene.on,
                sensors,
                eff_inputs,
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
    extra_screens: Option<&HashMap<u8, ScreenFrame>>,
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
            extra_screens,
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
        None,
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

/// Only old, positional profiles use a flat frame. Blank frames at suspend or quit
/// must follow the same ownership rules as the live frame renderer.
fn legacy_openrgb_frame_allowed(zone_ids: &[String], dismissed: &[String]) -> bool {
    !zone_ids.is_empty()
        && !zone_ids
            .iter()
            .any(|id| crate::devices::is_hardware_namespaced_zone_id(id))
        && !dismissed.iter().any(|id| id.starts_with("openrgb:"))
}

/// Filters any OpenRGB route whose controller slot is already driven via native USB HID
/// (`skip_fallback[slot] == true`) so Airglow never double-drives the same device over both
/// native HID and OpenRGB even on legacy/migrated zone configs.
fn filter_openrgb_routes_for_hid(mut routes: OpenRgbZoneRoutes) -> OpenRgbZoneRoutes {
    if !routes.skip_fallback.is_empty() {
        routes
            .routes
            .retain(|(slot, _)| !routes.skip_fallback.get(*slot).copied().unwrap_or(false));
        routes
            .route_zones
            .retain(|(slot, _)| !routes.skip_fallback.get(*slot).copied().unwrap_or(false));
    }
    routes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZoneDiscoveryChange {
    replaced_samples: bool,
    added_count: usize,
    total_count: usize,
}

/// Merge detected hardware while preserving existing physical OpenRGB routes.
/// Background discovery replaces untouched samples or appends new controllers
/// without bringing back omitted channels. Explicit rediscovery can restore
/// missing outputs. Both paths check legacy aliases and identical controllers
/// through [`geometry::merge_hardware_zones`] before changing the layout.
fn apply_discovered_hardware_zones(
    zones: &mut Vec<ZoneConfig>,
    hid_specs: &[HidControllerSpec],
    openrgb_meta: &[OpenRgbControllerMeta],
    dismissed_zone_ids: &[String],
    explicit: bool,
) -> Option<ZoneDiscoveryChange> {
    let was_sample = geometry::is_sample_case_zones(zones);
    let prev_len = zones.len();
    let merged = geometry::merge_hardware_zones(
        zones, hid_specs, openrgb_meta, dismissed_zone_ids, explicit,
    );
    if merged == *zones {
        return None;
    }
    let total_count = merged.len();
    let added_count = if was_sample {
        total_count
    } else {
        total_count.saturating_sub(prev_len)
    };
    *zones = merged;
    Some(ZoneDiscoveryChange {
        replaced_samples: was_sample,
        added_count,
        total_count,
    })
}

fn format_hub_port_rpms(port_rpms: &[(u8, u16)]) -> Vec<(String, u16)> {
    let mut seen = [0u8; 256];
    let mut out = Vec::with_capacity(port_rpms.len());
    for &(port, rpm) in port_rpms {
        let occ = seen[port as usize];
        seen[port as usize] = occ.saturating_add(1);
        let label = if occ == 0 {
            format!("Fan {}", port + 1)
        } else {
            format!("Fan {} #{}", port + 1, occ + 1)
        };
        out.push((label, rpm));
    }
    out
}

/// Populate the tachometer readout. Pure presentation logic shared with the
/// interactive preview. Does not read or write any hardware.
pub fn update_display_fan_rpms(
    out: &mut Vec<(String, u16)>,
    usb: &[(String, u16)],
    sensors: &SensorSnapshot,
    demo_mode: bool,
    duty: u8,
) -> FanRpmSource {
    out.clear();
    if !usb.is_empty() {
        out.extend_from_slice(usb);
        return FanRpmSource::Usb;
    }
    if sensors.native.is_some() {
        if sensors.has_native_sensors() {
            out.extend(
                sensors
                    .readings
                    .iter()
                    .filter(|r| r.sensor_type == "fan" && (0.0..u16::MAX as f32).contains(&r.value))
                    .map(|r| (format!("{} · {}", r.name, r.hardware), r.value as u16)),
            );
        }
        return if out.is_empty() {
            FanRpmSource::None
        } else {
            FanRpmSource::Native
        };
    }
    out.extend(sensors.lhm_fan_channels.iter().filter_map(|ch| {
        ch.rpm
            .filter(|&rpm| rpm > 0)
            .map(|rpm| (ch.name.clone(), rpm))
    }));
    if !out.is_empty() {
        return FanRpmSource::Motherboard;
    }
    if demo_mode && !sensors.lhm_connected {
        let base = 420 + u16::from(duty) * 14;
        for (name, rpm) in [
            ("Front Intake", base),
            ("Top Radiator", base - 45),
            ("Rear Exhaust", base + 60),
        ] {
            out.push((name.to_owned(), if duty == 0 { 0 } else { rpm }));
        }
        return FanRpmSource::Demo;
    }
    FanRpmSource::None
}

/// Only the first run can add a curve automatically. An automation or
/// saved profile can depend on Tuned even when it isn't the default.
fn save_first_tuned_curve(config: &mut AppConfig, tune: &mut FanTune) -> bool {
    let Some(result) = tune.result() else {
        return false;
    };
    if config.fan_curves.contains_key(TUNED_CURVE) || config.active_curve == TUNED_CURVE {
        return false;
    }
    config
        .fan_curves
        .insert(TUNED_CURVE.to_owned(), result.curve.clone());
    tune.saved_curve = true;
    true
}

fn apply_tuned_curve(
    config: &mut AppConfig,
    trial: Option<&mut TrialState>,
    tune: &mut FanTune,
) -> bool {
    let Some(result) = tune.result() else {
        return false;
    };
    config
        .fan_curves
        .insert(TUNED_CURVE.to_owned(), result.curve.clone());
    config.active_curve = TUNED_CURVE.to_owned();
    config.active_preset = None;
    if let Some(trial) = trial {
        trial.before_curve = TUNED_CURVE.to_owned();
    }
    tune.saved_curve = true;
    true
}

fn fan_sample_live(sensors: &SensorSnapshot, unavailable: bool) -> bool {
    sensors.has_live_sensors() && !unavailable
}

/// Keep the acoustic ramp on the user's curve. A sweep changes the output
/// for an enrolled channel only, never the starting point of the next tick.
struct FanOutputs<'a> {
    curve: u8,
    minimum: u8,
    tune: Option<&'a FanTune>,
}

impl<'a> FanOutputs<'a> {
    fn step(
        ramp: &mut FanRamp,
        target: f32,
        dt: f32,
        settings: &AppSettings,
        thermal_override: bool,
        tune: Option<&'a FanTune>,
    ) -> Self {
        let minimum = settings.fan_min_duty.min(crate::config::MIN_FAN_DUTY);
        let curve = ramp.update_with_floor(
            if thermal_override { 100.0 } else { target },
            settings.fan_max_step as f32,
            dt,
            minimum,
        );
        Self {
            curve,
            minimum,
            tune: tune.filter(|run| !thermal_override && run.is_running()),
        }
    }

    fn test_duty(&self, id: &str, is_pump: bool) -> Option<u8> {
        if is_pump {
            return None;
        }
        self.tune
            .and_then(|run| run.duty_for(id))
            .map(|duty| duty.max(self.minimum))
    }

    fn curve_header(&self, id: &str, name: &str, is_pump: bool, test_ids: &mut Vec<String>) -> u8 {
        // The thermal stage supplies a common duty even to unknown IDs.
        // Leave manual-only headers on their usual curve during either stage.
        if self.tune.is_some()
            && crate::lhm_control::can_auto_enroll(name, is_pump)
            && let Some(test) = self.test_duty(id, is_pump)
        {
            test_ids.push(id.to_owned());
            test
        } else {
            self.curve
        }
    }

    fn usb_hub(&self, enrolled: bool, last_test: &mut Option<u8>, blind_floor: Option<u8>) -> u8 {
        // The thermal stage supplies a common duty even for unknown IDs.
        // A motherboard-only run must never override an unmeasured hub.
        if !enrolled {
            *last_test = None;
            return self.curve;
        }
        // Losing temperature must never slow a high step or leave a low one
        // below the configured failsafe. Hold only this hub until live again.
        if let (Some(previous), Some(floor)) = (*last_test, blind_floor) {
            let held = previous.max(self.curve).max(floor.min(100));
            *last_test = Some(held);
            return held;
        }
        *last_test = self.test_duty(TUNE_HUB_ID, false);
        last_test.unwrap_or(self.curve)
    }
}

fn lhm_tune_rpm(
    sensors: &SensorSnapshot,
    channel: &crate::sensors::LhmFanReading,
) -> Option<u16> {
    let rpm = channel.rpm?;
    if rpm == 0 {
        // The channel list also uses zero for LHM's "-" and "N/A".
        // Only a numeric zero from this exact tachometer is a measured stall.
        let id = channel.fan_id.as_deref()?;
        sensors.readings.iter().find(|r| {
            r.id == id && matches!(r.sensor_type.as_ref(), "fan" | "fans") && r.value == 0.0
        })?;
    }
    Some(rpm)
}

fn checked_hub_tune_rpm(
    rpms: &[(String, u16)],
    enrolled: &[String],
    tune: &mut FanTune,
) -> Option<u16> {
    if enrolled.is_empty() {
        return None;
    }
    let rpm = crate::autotune::hub_min_rpm(enrolled, rpms);
    if rpm.is_none() {
        tune.cancel("USB fan readings stopped. Check the controller before tuning again.");
    }
    rpm
}

fn is_tune_header(config: &AppConfig, ch: &crate::sensors::LhmFanReading) -> bool {
    config.fan_channels.get(&ch.id) == Some(&FanChannelMode::Curve)
        && crate::lhm_control::can_auto_enroll(&ch.name, ch.is_pump)
}

// Keep the set of writable headers fixed for the entire sweep and thermal
// stage. A valid RPM alone does not mean the requested duty was accepted.
#[derive(Default, PartialEq, Eq)]
struct TuneEnrollment {
    headers: BTreeMap<String, Option<String>>,
    source: crate::config::TempSource,
    minimum: u8,
}

impl TuneEnrollment {
    fn capture(config: &AppConfig, sensors: &SensorSnapshot) -> Self {
        Self {
            headers: sensors.lhm_fan_channels.iter()
                .filter(|ch| is_tune_header(config, ch))
                .map(|ch| (ch.id.clone(), ch.fan_id.clone()))
                .collect(),
            source: config.settings.temp_source,
            minimum: config.settings.fan_min_duty,
        }
    }

    fn write_failed(&self, errors: &HashMap<String, String>) -> bool {
        errors.keys().any(|id| self.headers.contains_key(id))
    }
}

fn build_fan_tune_plan(
    config: &AppConfig,
    sensors: &SensorSnapshot,
    sensors_stale: bool,
    hw_fan_rpms: &[(String, u16)],
) -> Result<(Vec<TuneChannelSpec>, usize, Vec<String>), String> {
    if !sensors.lhm_connected {
        return Err(if sensors.native.is_some() {
            "Auto-tune is unavailable with Linux sensors. Adjust the curve for supported USB fans.".into()
        } else {
            "Auto-tune needs a live sensor connection to check temperatures and fan speeds.".into()
        });
    }
    if sensors.thermal_incomplete() {
        return Err("A temperature reading stopped updating. Restore it before tuning.".into());
    }
    let fan_temp = if fan_sample_live(sensors, sensors_stale) {
        fans::source_temp(sensors, config.settings.temp_source)
    } else {
        None
    };
    let mut tested = Vec::new();
    let mut untested = 0usize;
    for ch in &sensors.lhm_fan_channels {
        if !is_tune_header(config, ch) {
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
    let hub_names: Vec<String> = hw_fan_rpms
        .iter()
        .filter(|(_, rpm)| *rpm > 0)
        .map(|(name, _)| name.clone())
        .collect();
    if !hub_names.is_empty() {
        tested.push(TuneChannelSpec {
            id: TUNE_HUB_ID.to_string(),
            name: "Hub fans".to_string(),
        });
    }
    crate::autotune::can_start(fan_temp, tested.len(), untested).map_err(str::to_string)?;
    Ok((tested, untested, hub_names))
}

fn collect_active_lit_vendors(
    hid_specs: &[HidControllerSpec],
    openrgb_meta: &[OpenRgbControllerMeta],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_from_text = |text: &str| {
        let lower = text.to_ascii_lowercase();
        for token in [
            "logitech",
            "steelseries",
            "nzxt",
            "corsair",
            "asus",
            "gigabyte",
            "msi",
            "asrock",
            "lian li",
        ] {
            if lower.contains(token) && !out.iter().any(|v: &String| v == token) {
                out.push(token.to_string());
            }
        }
    };
    for spec in hid_specs {
        push_from_text(&spec.name);
        push_from_text(&spec.id);
    }
    for meta in openrgb_meta {
        push_from_text(&meta.vendor);
        push_from_text(&meta.name);
    }
    out.sort();
    out
}

fn compute_has_real_hardware(
    hid_devices: &[DiscoveredDevice],
    openrgb: &OpenRgbStatus,
    sensors: &SensorSnapshot,
) -> bool {
    hid_devices.iter().any(|d| d.online)
        || openrgb.has_controllers()
        || sensors.lhm_connected
        || sensors.has_native_sensors()
}

// Diagnostics are a local export that may later be shared. Only fixed categories and
// counts cross this boundary, never environment values, device paths or user labels.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum PackageFormat {
    Exe,
    Deb,
    Rpm,
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum DisplayKind {
    Windows,
    X11,
    Wayland,
    Unknown,
}

#[derive(Serialize)]
struct DiagnosticPlatform {
    package_format: PackageFormat,
    display_kind: DisplayKind,
    bundled_bridge_installed: Option<bool>,
}

impl DiagnosticPlatform {
    fn current() -> Self {
        #[cfg(target_os = "linux")]
        let (package, bridge) = (
            updates::installed_package_extension(),
            Some(crate::linux_bridge::installed()),
        );
        #[cfg(not(target_os = "linux"))]
        let (package, bridge) = (None, None);
        let set = |key| std::env::var_os(key).is_some_and(|s| !s.is_empty());
        Self::from_hints(
            std::env::consts::OS,
            package,
            bridge,
            &std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
            set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"),
            set("DISPLAY"),
        )
    }

    fn from_hints(
        os: &str,
        package: Option<&str>,
        bridge: Option<bool>,
        session: &str,
        wayland: bool,
        x11: bool,
    ) -> Self {
        Self {
            package_format: match (os, package) {
                ("windows", _) => PackageFormat::Exe,
                ("linux", Some("deb")) => PackageFormat::Deb,
                ("linux", Some("rpm")) => PackageFormat::Rpm,
                _ => PackageFormat::Unknown,
            },
            display_kind: match os {
                "windows" => DisplayKind::Windows,
                "linux" if wayland || session.eq_ignore_ascii_case("wayland") => {
                    DisplayKind::Wayland
                }
                "linux" if x11 || session.eq_ignore_ascii_case("x11") => DisplayKind::X11,
                _ => DisplayKind::Unknown,
            },
            bundled_bridge_installed: bridge,
        }
    }
}

fn diagnostic_layout(config: &AppConfig) -> serde_json::Value {
    let zones = &config.zones[..config.zones.len().min(crate::config::MAX_CONFIG_ZONES)];
    let mut mounts = BTreeMap::<String, usize>::new();
    let (mut fans, mut strips, mut matrices) = (0, 0, 0);
    let (mut native, mut sdk) = (0, 0);
    for zone in zones {
        let mount = config
            .zone_mounts
            .get(&zone.id)
            .copied()
            .unwrap_or_else(|| config.detected_mount(zone));
        // Use the closed ZoneMount enum's stable serialized spelling as the only dynamic key.
        if let serde_json::Value::String(key) = serde_json::json!(mount) {
            *mounts.entry(key).or_default() += 1;
        }
        match zone.layout {
            ZoneLayout::Fans { .. } => fans += 1,
            ZoneLayout::Strip { .. } => strips += 1,
            ZoneLayout::Matrix { .. } => matrices += 1,
        }
        if zone.id.starts_with("openrgb:") {
            sdk += 1;
        } else if crate::devices::is_hardware_namespaced_zone_id(&zone.id) {
            native += 1;
        }
    }
    let automatic = config.fitted_ids(zones).len();
    // A legacy or sample rig without a template has no adjustment history.
    let untemplated = if config.pc_layout.is_none() {
        zones.len()
    } else {
        0
    };
    serde_json::json!({
        "preset": config.pc_layout.map(|plan| plan.preset),
        "enabled_zones": zones.iter().filter(|z| z.enabled).count(),
        "zone_kinds": { "fans": fans, "strip": strips, "matrix": matrices },
        "zone_mounts": mounts,
        "bindings": { "native": native, "sdk": sdk, "other": zones.len() - native - sdk },
        "placements": {
            "automatic": automatic,
            "manual": zones.len() - automatic - untemplated,
            "untemplated": untemplated,
        },
        "truncated": config.zones.len() != zones.len(),
    })
}

// Match the SDK's upper controller bound, including when a malformed snapshot is supplied.
const DIAGNOSTIC_CONTROLLER_LIMIT: usize = 256;

fn diagnostic_hid_device(device: &DiscoveredDevice) -> serde_json::Value {
    // IDs may contain serials, product names are supplied by device firmware, and even an
    // ordinary open error can include the full operating-system device path.
    let name = match (device.rgb_channels > 0, device.fan_ports > 0) {
        (true, true) => "USB lighting and fan controller",
        (true, false) => "USB lighting controller",
        (false, true) => "USB fan controller",
        (false, false) => "USB controller",
    };
    serde_json::json!({
        "id": "<redacted>",
        "name": name,
        "online": device.online,
        "note": if device.online { "online" } else { "offline" },
        "rgb_channels": device.rgb_channels,
        "fan_ports": device.fan_ports,
    })
}

fn diagnostic_settings(s: &AppSettings) -> serde_json::Value {
    // Allowlist settings so adding a string to AppSettings cannot silently expose it.
    let endpoint = |value: &str| match value.trim() {
        "" => "",
        "127.0.0.1"
        | "localhost"
        | "localhost."
        | "::1"
        | "http://127.0.0.1:8085"
        | "http://localhost:8085" => "loopback",
        _ => "custom",
    };
    serde_json::json!({
        "design": s.design,
        "lhm_url": endpoint(&s.lhm_url),
        "openrgb_enabled": s.openrgb_enabled,
        "openrgb_host": endpoint(&s.openrgb_host),
        "openrgb_port": s.openrgb_port,
        "temp_source": s.temp_source,
        "temp_unit": s.temp_unit,
        "fan_failsafe_duty": s.fan_failsafe_duty,
        "fan_max_step": s.fan_max_step,
        "fan_hysteresis_c": s.fan_hysteresis_c,
        "fan_min_duty": s.fan_min_duty,
        "energy_price_eur_kwh": s.energy_price_eur_kwh,
        "demo_mode": s.demo_mode,
        "lights_off_on_sleep": s.lights_off_on_sleep,
        "lights_off_on_lock": s.lights_off_on_lock,
        "start_with_windows": s.start_with_windows,
        "minimize_to_tray_on_close": s.minimize_to_tray_on_close,
        "global_hotkeys_enabled": s.global_hotkeys_enabled,
        "ipc_enabled": s.ipc_enabled,
    })
}

struct DiagnosticSnapshot<'a> {
    config: &'a AppConfig,
    sensors: &'a SensorSnapshot,
    sensor_current: bool,
    hid_devices: &'a [DiscoveredDevice],
    hid_specs: &'a [HidControllerSpec],
    openrgb: &'a OpenRgbStatus,
    sdk: &'a [OpenRgbControllerMeta],
    usb_rpms: &'a [(String, u16)],
}

#[derive(Default)]
struct DiagnosticStatus<'a> {
    // Both come from fixed internal categories (KNOWN_CONFLICTS and thermal_checks).
    conflicts: &'a [ConflictingApp],
    safety_override_reason: Option<&'static str>,
    lhm_auth_configured: bool,
    // Provider errors can contain URLs, usernames, device labels and paths.
    lhm_error: bool,
    screen_error: bool,
    audio_error: bool,
    cooling_error: bool,
    update_error: bool,
}

impl DiagnosticSnapshot<'_> {
    fn summary(
        &self,
        platform: DiagnosticPlatform,
        status: DiagnosticStatus<'_>,
    ) -> serde_json::Value {
        let config = self.config;
        let s = self.sensors;
        let live = fan_sample_live(s, !self.sensor_current);
        let devices = &self.hid_devices[..self.hid_devices.len().min(DIAGNOSTIC_CONTROLLER_LIMIT)];
        let sdk_message = if self.openrgb.connected {
            "connected"
        } else if self.openrgb.starting && config.settings.openrgb_enabled {
            "starting"
        } else if config.settings.openrgb_enabled {
            "unavailable"
        } else {
            "disabled"
        };
        let curve = match config.active_curve.as_str() {
            known @ ("balanced" | "performance" | "silent" | TUNED_CURVE) => known,
            _ => "custom",
        };
        let preset = config
            .active_preset
            .as_deref()
            .map(|p| if is_builtin_preset(p) { p } else { "custom" });
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "settings": diagnostic_settings(&config.settings),
            "active_curve": curve,
            "active_preset": preset,
            "zones_count": config.zones.len(),
            "using_sample_zones": geometry::is_sample_case_zones(&config.zones),
            "has_real_hardware": compute_has_real_hardware(devices, self.openrgb, s),
            "presets_count": config.presets.len(),
            "automations_count": config.automations.len(),
            "lhm_connected": live && s.lhm_connected,
            "native_sensors_live": live && s.has_native_sensors(),
            "native_core_missing": s.native_core_missing(),
            "lhm_auth_configured": status.lhm_auth_configured,
            "lhm_last_error": status.lhm_error.then_some("reported"),
            "lhm_fan_channels": s.lhm_fan_channels.len(),
            "safety_override_reason": status.safety_override_reason,
            "screen_last_error": status.screen_error.then_some("reported"),
            "audio_last_error": status.audio_error.then_some("reported"),
            "cooling_last_error": status.cooling_error.then_some("reported"),
            "update_last_error": status.update_error.then_some("reported"),
            "cpu_name": "<redacted>",
            "gpu_name": "<redacted>",
            "cpu_temp": s.cpu_temp.filter(|_| live),
            "gpu_temp": s.gpu_temp.filter(|_| live),
            "openrgb": {
                "connected": self.openrgb.connected,
                "controller_count": self.openrgb.controller_count,
                "message": sdk_message,
            },
            "hid_devices": devices.iter().map(diagnostic_hid_device).collect::<Vec<_>>(),
            "conflicts": status.conflicts,
            "compatibility": {
                "platform": platform,
                "bridge": { "enabled": config.settings.openrgb_enabled, "connected": self.openrgb.connected },
                "layout": diagnostic_layout(config),
                "outputs": self.outputs(),
                "thermal": self.thermal(),
            },
        })
    }

    fn outputs(&self) -> serde_json::Value {
        let native = self
            .hid_specs
            .iter()
            .take(DIAGNOSTIC_CONTROLLER_LIMIT)
            .filter(|s| s.online);
        let rgb = native.clone().filter(|s| s.rgb_channels > 0);
        let native_ids: Vec<_> = rgb.clone().map(|s| (s.vid, s.pid)).collect();
        let complete = self.openrgb.connected
            && self.openrgb.controller_count as usize == self.sdk.len()
            && self.sdk.len() <= DIAGNOSTIC_CONTROLLER_LIMIT
            && self.hid_specs.len() <= DIAGNOSTIC_CONTROLLER_LIMIT;
        // Count eligible SDK controllers under the same ownership rule as zone discovery.
        // A fan-only USB hub does not consume any SDK lighting channels.
        let sdk = complete.then(|| {
            let (mut overlap, mut direct) = (0, 0);
            for controller in self.sdk {
                if controller.matches_native_hid(&native_ids) {
                    overlap += 1;
                } else if controller.has_direct_mode {
                    direct += 1;
                }
            }
            serde_json::json!({
                "controllers": self.sdk.len() - overlap,
                "direct_mode": direct,
                "native_overlap": overlap,
            })
        });
        let ports = native
            .clone()
            .map(|s| usize::from(s.fan_ports))
            .sum::<usize>();
        let readings = self.usb_rpms.len().min(ports);
        serde_json::json!({
            "native": {
                "online": native.clone().count(),
                "rgb_controllers": native_ids.len(),
                "rgb_channels": rgb.map(|s| usize::from(s.rgb_channels)).sum::<usize>(),
                "fan_controllers": native.filter(|s| s.fan_ports > 0).count(),
                "fan_ports": ports,
            },
            "sdk": sdk,
            "usb_hub_rpm": {
                "available": readings > 0,
                "reporting": readings,
                "zero": self.usb_rpms.iter().take(readings).filter(|(_, rpm)| *rpm == 0).count(),
            },
            "truncated": self.hid_devices.len() > DIAGNOSTIC_CONTROLLER_LIMIT
                || self.hid_specs.len() > DIAGNOSTIC_CONTROLLER_LIMIT
                || self.sdk.len() > DIAGNOSTIC_CONTROLLER_LIMIT,
        })
    }

    fn thermal(&self) -> serde_json::Value {
        let s = self.sensors;
        let live = fan_sample_live(s, !self.sensor_current);
        let source = if !self.sensor_current {
            "unavailable"
        } else if s.is_cached_fallback {
            "cached"
        } else if s.has_native_sensors() {
            "native"
        } else if s.lhm_connected {
            "lhm"
        } else if s.is_simulated() {
            "demo"
        } else {
            "unavailable"
        };
        let available = |temperature: Option<f32>| live && temperature.is_some_and(f32::is_finite);
        let missing = s.native.unwrap_or_default();
        // One valid GPU can remain while a previously observed peer has disappeared.
        // A component never encountered on this computer isn't a disappeared peer.
        serde_json::json!({
            "source": source,
            "available": {
                "cpu": available(s.cpu_temp),
                "gpu": available(s.gpu_temp),
                "hotspot": available(s.gpu_hotspot),
                "liquid": available(s.liquid_temp),
                "ssd": available(s.ssd_temp),
                "fan_source": available(fans::source_temp(s, self.config.settings.temp_source)),
            },
            "native_missing": {
                "cpu": missing.cpu_missing,
                "gpu": missing.gpu_missing,
                "hotspot": missing.hotspot_missing,
                "liquid": missing.liquid_missing,
            },
        })
    }
}

fn sync_watched_exes_and_prune_running(
    config: &AppConfig,
    watched_exes_lower: &mut Vec<String>,
    running_exes: &mut HashSet<String>,
) -> (bool, bool) {
    let next_watched = collect_watched_exes_lower(config);
    if next_watched == *watched_exes_lower {
        if watched_exes_lower.is_empty() && !running_exes.is_empty() {
            running_exes.clear();
        }
        return (false, false);
    }
    let became_non_empty = watched_exes_lower.is_empty() && !next_watched.is_empty();
    *watched_exes_lower = next_watched;
    if watched_exes_lower.is_empty() {
        running_exes.clear();
    } else {
        running_exes.retain(|exe| watched_exes_lower.iter().any(|w| w == exe));
    }
    (true, became_non_empty)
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

fn resolve_rule_valid_fan_curve<'a>(
    rule: &'a AutomationRule,
    config: &'a AppConfig,
) -> Option<&'a str> {
    match &rule.action {
        Action::FanCurve { curve } if config.fan_curves.contains_key(curve) => Some(curve.as_str()),
        Action::ApplyPreset { preset } => config
            .presets
            .iter()
            .find(|p| &p.id == preset)
            .filter(|p| config.fan_curves.contains_key(&p.fan_curve))
            .map(|p| p.fan_curve.as_str()),
        _ => None,
    }
}

fn revert_active_trial_for_exit(config: &mut AppConfig, trial: &mut Option<TrialState>) -> bool {
    if let Some(t) = trial.take() {
        config.scene = t.before_scene;
        config.active_curve = t.before_curve;
        config.active_preset = t.before_preset;
        true
    } else {
        false
    }
}

fn apply_automation_snooze(
    raw: &AutomationStatus,
    snoozed_light_rule: &mut Option<String>,
    snoozed_fan_rule: &mut Option<String>,
    effective_out: &mut AutomationStatus,
) {
    if snoozed_light_rule.as_deref() != raw.light_winner.as_deref() {
        *snoozed_light_rule = None;
    }
    if snoozed_fan_rule.as_deref() != raw.fan_winner.as_deref() {
        *snoozed_fan_rule = None;
    }
    effective_out.clone_from(raw);
    if snoozed_light_rule.is_some()
        && snoozed_light_rule.as_deref() == effective_out.light_winner.as_deref()
    {
        effective_out.light_winner = None;
    }
    if snoozed_fan_rule.is_some()
        && snoozed_fan_rule.as_deref() == effective_out.fan_winner.as_deref()
    {
        effective_out.fan_winner = None;
    }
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

    if let Some(winner_id) = &status.fan_winner {
        let winner_curve = config
            .automations
            .iter()
            .find(|r| &r.id == winner_id)
            .and_then(|r| resolve_rule_valid_fan_curve(r, config));
        if let Some(c) = winner_curve {
            curve = c.to_string();
        } else if let Some(fallback_c) = config
            .automations
            .iter()
            .filter(|r| r.enabled && status.active_ids.iter().any(|aid| aid == &r.id))
            .find_map(|r| resolve_rule_valid_fan_curve(r, config))
        {
            curve = fallback_c.to_string();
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

fn save_profile(
    config: &mut AppConfig,
    name: &str,
    replace: Option<&str>,
) -> Result<(), &'static str> {
    let name = name.trim();
    if preset_save_target(&config.presets, name)? != replace {
        return Err("The profile list changed. Check the name and try again.");
    }
    let id = replace.map_or_else(|| preset_id_from_name(name), str::to_owned);
    let slot = config.presets.iter_mut().find(|p| p.id == id);
    let preset = Preset {
        id: id.clone(),
        name: name.to_string(),
        description: slot
            .as_ref()
            .map(|p| p.description.clone())
            .unwrap_or_default(),
        effect: config.scene.effect,
        params: config.scene.params.clone(),
        brightness: config.scene.brightness,
        fan_curve: config.active_curve.clone(),
        studio_stack: (config.scene.effect == EffectId::Studio)
            .then(|| config.scene.studio_stack.clone()),
        zone_overrides: config.scene.zone_overrides.clone(),
    };
    if let Some(slot) = slot {
        *slot = preset;
    } else {
        config.presets.push(preset);
    }
    config.active_preset = Some(id);
    Ok(())
}

fn delete_profile(config: &mut AppConfig, id: &str) -> Result<(), &'static str> {
    if is_builtin_preset(id) || config.presets.len() <= 1 {
        return Err("Keep the built-in profiles and at least one profile.");
    }
    if config.preset_in_use(id) {
        return Err("Change the profile in Automations before deleting it.");
    }
    let Some(index) = config.presets.iter().position(|p| p.id == id) else {
        return Err("The profile is no longer available.");
    };
    config.presets.remove(index);
    if config.active_preset.as_deref() == Some(id) {
        config.active_preset = None;
    }
    Ok(())
}

fn clear_zone_overrides(config: &mut AppConfig, id: Option<&str>) -> bool {
    let overrides = &mut config.scene.zone_overrides;
    let changed = match id {
        Some(id) => overrides.remove(id).is_some(),
        None if !overrides.is_empty() => {
            overrides.clear();
            true
        }
        None => false,
    };
    if changed {
        // A profile stores its own overrides. An edited scene is no longer that
        // profile, but reapplying the saved profile must still bring them back.
        config.active_preset = None;
    }
    changed
}

fn import_profile(config: &mut AppConfig, mut preset: Preset) -> Result<(), &'static str> {
    if preset.name.trim().is_empty() {
        return Err("The profile needs a name.");
    }
    if is_builtin_preset(&preset.id) {
        return Err("Cannot overwrite a built-in profile.");
    }
    if config
        .presets
        .iter()
        .any(|p| p.id != preset.id && p.name.eq_ignore_ascii_case(&preset.name))
    {
        return Err("A different profile already uses this name.");
    }
    if !config.fan_curves.contains_key(&preset.fan_curve) {
        preset.fan_curve = "balanced".to_string();
    }
    if let Some(slot) = config.presets.iter_mut().find(|p| p.id == preset.id) {
        if !slot.name.eq_ignore_ascii_case(&preset.name) {
            return Err("A different profile already uses this ID.");
        }
        if *slot != preset && config.active_preset.as_deref() == Some(&preset.id) {
            config.active_preset = None;
        }
        *slot = preset;
    } else if config.presets.len() < MAX_CONFIG_PRESETS {
        config.presets.push(preset);
    } else {
        return Err("Profile limit reached. Delete a profile to import another.");
    }
    Ok(())
}

fn apply_preset_to_scene(scene: &mut SceneConfig, preset: &Preset) {
    scene.on = true;
    scene.effect = preset.effect;
    scene.params = preset.params.clone();
    scene.params.speed = scene.params.speed.min(100);
    scene.params.saturation = scene.params.saturation.min(100);
    scene.brightness = preset.brightness.min(100);
    if let Some(stack) = &preset.studio_stack {
        scene.studio_stack = stack.clone();
    }
    scene.zone_overrides = preset.zone_overrides.clone();
    for ov in scene.zone_overrides.values_mut() {
        ov.params.speed = ov.params.speed.min(100);
        ov.params.saturation = ov.params.saturation.min(100);
    }
    scene.active_studio_effect = None;
}

fn startup_hub_duty(failsafe: u8, output_enabled: bool) -> u8 {
    if output_enabled {
        nzxt_handover_duty(None, Some(failsafe), None)
    } else {
        failsafe
    }
}

fn nzxt_handover_duty(
    last_requested_duty: Option<u8>,
    fan_duty: Option<u8>,
    last_ack_duty: Option<u8>,
) -> u8 {
    last_requested_duty
        .unwrap_or(0)
        .max(fan_duty.unwrap_or(0))
        .max(last_ack_duty.unwrap_or(0))
        .max(DEFAULT_DROP_FAILSAFE_DUTY)
}

fn park_nzxt_fans(
    last_requested: &mut Option<u8>,
    desired: Option<u8>,
    last_ack: Option<u8>,
    write: impl FnOnce(u8) -> bool,
) -> bool {
    let floor = nzxt_handover_duty(*last_requested, desired, last_ack);
    if !write(floor) {
        return false;
    }
    *last_requested = Some(floor);
    true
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
            let normalized = automations::normalize_exe_name(exe);
            if !normalized.is_empty() {
                let lower = normalized.to_ascii_lowercase();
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

fn switch_fan_assignments(config: &mut AppConfig, next_url: &str) {
    let previous = crate::sensors::fan_server_key(&config.settings.lhm_url);
    let next = crate::sensors::fan_server_key(next_url);
    if previous == next {
        return;
    }
    let old = std::mem::take(&mut config.fan_channels);
    if let Some(key) = previous {
        if old.is_empty() {
            config.inactive_fan_channels.remove(&key);
        } else {
            config.inactive_fan_channels.insert(key, old);
        }
    }
    if let Some(channels) = next.and_then(|key| config.inactive_fan_channels.remove(&key)) {
        config.fan_channels = channels;
    }
}

enum SettingsImport<'a> {
    Rig(&'a str),
    Python(&'a std::path::Path),
}

fn import_settings(
    source: SettingsImport<'_>,
    writer: &mut ConfigWriter,
    current: &AppConfig,
    trial: Option<&TrialState>,
    manage_startup: bool,
) -> anyhow::Result<(AppConfig, String)> {
    let mut previous = current.clone();
    // A temporary preset audition is not part of the user's saved rig.
    if let Some(trial) = trial {
        previous.scene.clone_from(&trial.before_scene);
        previous.active_curve.clone_from(&trial.before_curve);
        previous.active_preset.clone_from(&trial.before_preset);
    }
    previous.normalize();

    let (mut imported, message) = match source {
        SettingsImport::Rig(raw) => {
            let path = raw.trim().trim_matches('"').trim();
            if path.is_empty() {
                anyhow::bail!("Enter a path to an Airglow rig backup JSON file.");
            }
            // Read the entire source before rotating recovery. It can be the recovery file.
            let mut cfg = system::import_rig_bundle(std::path::Path::new(path))?;
            // Transferring a rig must never redirect credentials or LEDs, expose IPC,
            // or carry a preview session's disabled updates and shortcuts onto a real PC.
            let local = &previous.settings;
            // Header IDs are reused by unrelated boards. Restoring a rig
            // must not enroll a different sensor server or seed future ones.
            if crate::sensors::fan_server_key(&cfg.settings.lhm_url)
                != crate::sensors::fan_server_key(&local.lhm_url)
            {
                cfg.fan_channels.clone_from(&previous.fan_channels);
            }
            cfg.inactive_fan_channels.clone_from(&previous.inactive_fan_channels);
            cfg.settings.lhm_url.clone_from(&local.lhm_url);
            cfg.settings.openrgb_enabled = local.openrgb_enabled;
            cfg.settings.openrgb_host.clone_from(&local.openrgb_host);
            cfg.settings.openrgb_port = local.openrgb_port;
            cfg.settings.ipc_enabled = local.ipc_enabled;
            cfg.settings.demo_mode = local.demo_mode;
            cfg.settings.start_with_windows = if manage_startup {
                system::is_autostart_enabled()
            } else {
                local.start_with_windows
            };
            cfg.settings.minimize_to_tray_on_close = local.minimize_to_tray_on_close;
            cfg.settings.global_hotkeys_enabled = local.global_hotkeys_enabled;
            cfg.update_channel = previous.update_channel;
            cfg.auto_check_updates = previous.auto_check_updates;
            cfg.window_state.clone_from(&previous.window_state);
            cfg.fullscreen_fill_width = previous.fullscreen_fill_width;
            cfg.hidden_conflict_warnings
                .clone_from(&previous.hidden_conflict_warnings);
            (cfg, format!("Restored rig backup from {path}."))
        }
        SettingsImport::Python(dir) => {
            let mut migrated = migrate::import_python_airglow(dir)?;
            // Manual imports run against an already configured PC. Keep the same
            // endpoint policy as a rig restore, including when undoing this import.
            // First-run migration still uses the original connection preferences.
            if !migrated.fan_channels.is_empty()
                && migrated.lhm_url.as_deref().and_then(crate::sensors::fan_server_key)
                    != crate::sensors::fan_server_key(&previous.settings.lhm_url)
            {
                migrated.fan_channels.clear();
                migrated.warnings.push("Fan header assignments stayed local because the sensor server differs.".into());
            }
            migrated.lhm_url = None;
            migrated.lhm_auth_present = false;
            migrated.openrgb_enabled = None;
            migrated.openrgb_host = None;
            migrated.openrgb_port = None;
            if !migrated.has_any_imported_data() {
                anyhow::bail!(
                    "No importable settings found in the Airglow 1.x folder. Server addresses and credentials stay local."
                );
            }
            let mut cfg = previous.clone();
            apply_migrated_data(&mut cfg, &migrated);
            cfg.clear_dismissed_zone_ids();
            let mut message = format!(
                "Imported Python Airglow settings ({} zones, {} presets, {} fan channels).",
                migrated.zones.len(),
                migrated.presets.len(),
                migrated.fan_channels.len(),
            );
            if !migrated.warnings.is_empty() {
                message.push(' ');
                message.push_str(&migrated.warnings.join(" "));
            }
            (cfg, message)
        }
    };
    imported.normalize();
    system::save_import_with_recovery(writer, &previous, &imported)?;
    Ok((imported, message))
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

/// A pending background write can fail after the engine has handed off its
/// dirty snapshot. Keep the current settings eligible for retry in either case.
fn save_before_update_restart(
    writer: &mut ConfigWriter,
    config: &AppConfig,
    dirty: &mut bool,
    autosave_suppressed: bool,
) -> anyhow::Result<()> {
    if autosave_suppressed {
        // Never replace an unreadable profile with recovery defaults.
        return writer.flush();
    }
    let result = if *dirty {
        writer.save_sync(config)
    } else {
        writer.flush()
    };
    *dirty = result.is_err();
    result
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

struct NonFrameState<'a> {
    config: &'a Arc<AppConfig>,
    effective_scene: &'a Arc<SceneConfig>,
    effective_curve: &'a str,
    trial: &'a Option<TrialState>,
    auto_status: &'a AutomationStatus,
    identify_zone: &'a Option<String>,
    sensors: &'a Arc<SensorSnapshot>,
    fan_duty: u8,
    safety_override_reason: &'a Option<String>,
    fan_rpms: &'a [(String, u16)],
    fan_rpm_source: FanRpmSource,
    lhm_channels: &'a Arc<Vec<LhmChannelStatus>>,
    fan_tune: &'a Arc<FanTuneStatus>,
    lhm_auth_configured: bool,
    lhm_last_error: &'a Option<String>,
    conflicts: &'a Arc<Vec<ConflictingApp>>,
    workstation_locked: bool,
    studio_test_beat: bool,
    studio_paused: bool,
    studio_speed_mult: f32,
    screen_last_error: &'a Option<String>,
    audio_last_error: &'a Option<String>,
    sleep_timer_remaining_s: Option<u32>,
    activity_log: &'a Arc<Vec<ActivityEvent>>,
    cooling_recording: bool,
    cooling_sample_count: usize,
    cooling_session_count: usize,
    cooling_sessions: &'a Arc<Vec<CoolingSessionSummary>>,
    cooling_last_error: &'a Option<String>,
    last_notice: &'a Option<String>,
    loaded_from_corrupt_config: bool,
    update_status: &'a UpdateStatus,
    update_last_error: &'a Option<String>,
    hid_devices: &'a Arc<Vec<DiscoveredDevice>>,
    openrgb: &'a OpenRgbStatus,
    using_sample_zones: bool,
    has_real_hardware: bool,
    ipc_mode: IpcLightingMode,
}

fn non_frame_state_changed(prev: &EngineSnapshot, cur: &NonFrameState<'_>) -> bool {
    (!Arc::ptr_eq(cur.config, &prev.config) && **cur.config != *prev.config)
        || !Arc::ptr_eq(cur.sensors, &prev.sensors)
        || (!Arc::ptr_eq(cur.effective_scene, &prev.effective_scene)
            && **cur.effective_scene != *prev.effective_scene)
        || cur.effective_curve != prev.effective_curve
        || !match (cur.trial, &prev.trial) {
            (None, None) => true,
            (Some(a), Some(b)) => a.info == *b,
            _ => false,
        }
        || *cur.auto_status != prev.automation_status
        || *cur.identify_zone != prev.identify_zone
        || cur.fan_duty != prev.fan_duty
        || *cur.safety_override_reason != prev.safety_override_reason
        || cur.fan_rpms != prev.fan_rpms.as_slice()
        || cur.fan_rpm_source != prev.fan_rpm_source
        || !Arc::ptr_eq(cur.lhm_channels, &prev.lhm_channels)
        || !Arc::ptr_eq(cur.fan_tune, &prev.fan_tune)
        || cur.lhm_auth_configured != prev.lhm_auth_configured
        || *cur.lhm_last_error != prev.lhm_last_error
        || !Arc::ptr_eq(cur.conflicts, &prev.conflicts)
        || cur.workstation_locked != prev.workstation_locked
        || cur.studio_test_beat != prev.studio_test_beat
        || cur.studio_paused != prev.studio_paused
        || (cur.studio_speed_mult - prev.studio_speed_mult).abs() > f32::EPSILON
        || *cur.screen_last_error != prev.screen_last_error
        || *cur.audio_last_error != prev.audio_last_error
        || cur.sleep_timer_remaining_s != prev.sleep_timer_remaining_s
        || !Arc::ptr_eq(cur.activity_log, &prev.activity_log)
        || cur.cooling_recording != prev.cooling_recording
        || cur.cooling_sample_count != prev.cooling_sample_count
        || cur.cooling_session_count != prev.cooling_session_count
        || !Arc::ptr_eq(cur.cooling_sessions, &prev.cooling_sessions)
        || *cur.cooling_last_error != prev.cooling_last_error
        || *cur.last_notice != prev.last_notice
        || cur.loaded_from_corrupt_config != prev.loaded_from_corrupt_config
        || *cur.update_status != prev.update_status
        || *cur.update_last_error != prev.update_last_error
        || !Arc::ptr_eq(cur.hid_devices, &prev.hid_devices)
        || *cur.openrgb != prev.openrgb
        || cur.using_sample_zones != prev.using_sample_zones
        || cur.has_real_hardware != prev.has_real_hardware
        || cur.ipc_mode != prev.ipc_mode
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
    suspend_sync: Arc<(Mutex<SuspendSyncState>, Condvar)>,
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
        suspend_sync,
        ipc_ctx,
        None,
        false,
        None,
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
    suspend_sync: Arc<(Mutex<SuspendSyncState>, Condvar)>,
    ipc_ctx: Option<(mpsc::Sender<EngineCommand>, watch::Receiver<EngineSnapshot>)>,
    initial_geoms: Option<Vec<ZoneGeometry>>,
    probe_startup_os: bool,
    initial_update_state: Option<(Option<String>, UpdateStatus)>,
) {
    let _alive_guard = EngineAliveGuard {
        alive,
        suspend_sync: Arc::clone(&suspend_sync),
    };
    let started = Instant::now();
    let mut refreshed_autostart = false;
    let (mut update_last_error, mut update_status) =
        initial_update_state.unwrap_or((None, UpdateStatus::Idle));
    let isolated_updates = cfg!(test) || hardware_output_disabled();
    let mut config_writer = store.into_writer();
    let manage_startup = probe_startup_os && !cfg!(test) && !hardware_output_disabled();
    if manage_startup {
        refreshed_autostart = system::refresh_autostart_if_stale().unwrap_or(false);
        config.settings.start_with_windows = system::is_autostart_enabled();
    }
    if probe_startup_os {
        lhm_auth = migrate::load_lhm_auth_header_from(config_writer.store().dir());
        if update_mode(config.settings.demo_mode, isolated_updates) == UpdateMode::WindowsInstaller
        {
            update_last_error = updates::take_last_update_error();
        }
    }
    let mut watched_exes_lower = collect_watched_exes_lower(&config);
    let shared_cfg = Arc::new((
        Mutex::new(WorkerSharedConfig {
            fan_power: FanPower::Running,
            lhm_url: config.settings.lhm_url.clone(),
            lhm_source_gen: 0,
            demo_mode: config.settings.demo_mode,
            lhm_auth: lhm_auth.clone(),
            lhm_targets: BTreeMap::new(),
            lhm_targets_gen: 0,
            lhm_force_resend_gen: 0,
            lhm_release_gen: 0,
            backend_setup: None,
            tune_running: false,
            lhm_test_ids: Vec::new(),
            lhm_curve_ids: HashSet::new(),
            temp_source: config.settings.temp_source,
            fan_min_duty: config.settings.fan_min_duty,
            fan_failsafe_duty: config.settings.fan_failsafe_duty,
            watched_exes_lower: watched_exes_lower.clone(),
            watched_exes_gen: 0,
            lit_vendors: Vec::new(),
            ui_active: true,
            force_conflict_scan_gen: 0,
            lhm_reset_gen: 0,
            stop: false,
        }),
        Condvar::new(),
    ));
    let _sensor_shutdown_guard = SensorShutdownGuard(Arc::clone(&shared_cfg));

    let initial_zone_orders: Vec<ColorOrder> = config.zones.iter().map(|z| z.color_order).collect();
    let initial_zone_ids: Vec<String> = config.zones.iter().map(|z| z.id.clone()).collect();
    let mut zone_meta_gen: u64 = 1;
    let fan_output_enabled = !hardware_output_disabled();
    let hw_desired = Arc::new((
        Mutex::new(HwDesiredState {
            frames: None,
            frame_check: None,
            zone_orders: initial_zone_orders,
            zone_ids: initial_zone_ids,
            dismissed_zone_ids: config.dismissed_zone_ids.clone(),
            zone_meta_gen,
            frame_gen: 0,
            // Discovery can finish before the first sensor report.
            fan_duty: Some(startup_hub_duty(config.settings.fan_failsafe_duty, fan_output_enabled)),
            fan_min_duty: config.settings.fan_min_duty,
            fan_power: FanPower::Running,
            awaiting_sensor: fan_output_enabled,
            first_sample_deadline: fan_output_enabled.then(|| Instant::now() + FIRST_FAN_SAMPLE_WAIT),
            hubs: HubInterlock::default(),
            openrgb_enabled: config.settings.openrgb_enabled,
            openrgb_host: config.settings.openrgb_host.clone(),
            openrgb_port: config.settings.openrgb_port,
            openrgb_cfg_gen: 1,
            resize: None,
            rescan_gen: 1,
            led_paused: false,
            blackout_gen: 0,
            blackout_ack_gen: 0,
            suspend_fan_gen: 0,
            suspend_ack_gen: 0,
            resume_gen: 0,
            shutdown: false,
        }),
        Condvar::new(),
    ));
    let _hw_shutdown_guard = HwShutdownGuard(Arc::clone(&hw_desired));

    let sensor_handover_done = Arc::new((Mutex::new(false), Condvar::new()));
    let hw_handover_done = Arc::new((Mutex::new(false), Condvar::new()));
    let emergency_ctx = Arc::new(EmergencyHandoverContext {
        tripped: AtomicBool::new(false),
        shared_cfg: Arc::clone(&shared_cfg),
        hw_desired: Arc::clone(&hw_desired),
        sensor_handover_done: Arc::clone(&sensor_handover_done),
        hw_handover_done: Arc::clone(&hw_handover_done),
        last_driven_lhm: Mutex::default(),
    });
    register_emergency_handover(&emergency_ctx);

    let (sensor_tx, sensor_rx) = mpsc::channel::<SensorWorkerReport>();
    let release_warning = Arc::new(AtomicBool::new(false));
    let worker_release_warning = Arc::clone(&release_warning);

    // Offload native sensor reads, LHM HTTP polling and fan POSTs, process scans,
    // and conflict detection onto a dedicated worker so the 30 FPS render loop never stalls.
    let worker_cfg = Arc::clone(&shared_cfg);
    let sensor_emergency = Arc::clone(&emergency_ctx);
    let sensor_done_flag = Arc::clone(&sensor_handover_done);
    let sensor_suspend_sync = Arc::clone(&suspend_sync);
    let sensor_worker = thread::Builder::new()
        .name("airglow-sensors".to_string())
        .spawn(move || {
            let _done_guard = WorkerDoneNotifyGuard(sensor_done_flag);
            let no_hardware = hardware_output_disabled();
            let mut lhm_ctrl = LhmFanController::new();
            let mut shutdown_released = false;
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut poller = sensor_worker_poller(no_hardware);
                let mut polls = 0u64;
                let mut last_conflict_scan: Option<Instant> = None;
                let mut last_force_conflict_gen = 0u64;
                let mut last_lhm_reset_gen = 0u64;
                let mut last_lhm_source_gen = 0u64;
                let mut last_lhm_targets_gen = 0u64;
                let mut last_lhm_force_resend_gen = 0u64;
                let mut last_lhm_release_gen = 0u64;
                let mut last_watched_exes_gen = 0u64;
                let mut last_lhm_live: Option<(Arc<SensorSnapshot>, Instant)> = None;
                let mut last_loss_protection: Option<Instant> = None;
                let mut thermal = ThermalGuard::default();
                let mut next_poll_at = Instant::now();

                loop {
                    if sensor_emergency.tripped.load(Ordering::Acquire) {
                        break;
                    }
                    let mut cfg_snap = {
                        let (lock, _) = &*worker_cfg;
                        let g = lock.lock().unwrap_or_else(|p| p.into_inner());
                        if g.stop {
                            break;
                        }
                        g.clone()
                    };

                    if cfg_snap.lhm_source_gen != last_lhm_source_gen {
                        // Release on the old address, including when LHM was just disabled.
                        if !no_hardware && !lhm_ctrl.switch_source() {
                            worker_release_warning.store(true, Ordering::Release);
                        }
                        sensor_emergency.remember_driven_channels(&lhm_ctrl);
                        poller = sensor_worker_poller(no_hardware);
                        last_lhm_live = None;
                        thermal = ThermalGuard::default();
                        last_lhm_source_gen = cfg_snap.lhm_source_gen;
                        // The handover may have taken long enough for another edit.
                        if worker_cfg
                            .0
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .supersedes_poll(&cfg_snap)
                        {
                            continue;
                        }
                    }
                    let lhm_reset = cfg_snap.lhm_reset_gen != last_lhm_reset_gen;
                    if lhm_reset {
                        last_lhm_reset_gen = cfg_snap.lhm_reset_gen;
                        poller.reset_lhm_backoff();
                        lhm_ctrl.resend_all();
                    }

                    let force_resend = cfg_snap.lhm_force_resend_gen != last_lhm_force_resend_gen;
                    if force_resend {
                        last_lhm_force_resend_gen = cfg_snap.lhm_force_resend_gen;
                        poller.reset_lhm_backoff();
                        lhm_ctrl.resend_all();
                        last_lhm_live = None;
                    }

                    let do_release = cfg_snap.lhm_release_gen != last_lhm_release_gen;
                    if do_release {
                        last_lhm_release_gen = cfg_snap.lhm_release_gen;
                        last_lhm_live = None;
                        let released = no_hardware || if cfg_snap.backend_setup.is_some() {
                            lhm_ctrl.release_for_maintenance()
                        } else {
                            lhm_ctrl.release_driven_channels()
                        };
                        if !released {
                            worker_release_warning.store(true, Ordering::Release);
                        }
                        sensor_emergency.remember_driven_channels(&lhm_ctrl);
                        shutdown_released = released;
                        if let Some(ready) = &cfg_snap.backend_setup {
                            let _ = ready.send(if !released {
                                Err("Setup stopped because automatic fan control was not confirmed. Check the sensor connection and try again.".into())
                            } else if lhm_ctrl.has_unconfirmed_auto() {
                                Err("Setup stopped because a previous sensor server did not confirm automatic fan control. Reconnect that server and return its fans to Auto before retrying.".into())
                            } else {
                                Ok(cfg_snap.lhm_url.clone())
                            });
                        }
                        let (lock, cvar) = &*sensor_suspend_sync;
                        let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
                        st.lhm_release_result = Some((last_lhm_release_gen, released));
                        cvar.notify_all();
                    }
                    // Sleep and wake can both arrive during one blocking GET/sysfs read.
                    // Always perform the outstanding release, but park only if still asleep.
                    // Rescans and target edits cannot restart capture while parked.
                    if cfg_snap.fan_power != FanPower::Running {
                        let (lock, cvar) = &*worker_cfg;
                        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                        let _parked = cvar.wait_while(guard, |g| {
                            !g.stop && g.fan_power != FanPower::Running
                                && g.lhm_release_gen == last_lhm_release_gen
                        }).unwrap_or_else(|p| p.into_inner());
                        continue;
                    }

                    let targets_changed = cfg_snap.lhm_targets_gen != last_lhm_targets_gen;
                    if targets_changed {
                        last_lhm_targets_gen = cfg_snap.lhm_targets_gen;
                    }

                    lhm_ctrl.set_min_duty(cfg_snap.fan_min_duty);
                    lhm_ctrl.set_failsafe_duty(cfg_snap.fan_failsafe_duty);

                    // Apply pending LHM fan target changes immediately — BEFORE polling `/data.json`
                    // — so emergency overrides have zero 2s lag and Auto-Tune never samples stale RPMs.
                    // Gate on `last_lhm_live` so an offline LHM server never incurs a futile
                    // pre-poll POST before `/data.json` fails.
                    let mut applied_before_poll = false;
                    if !no_hardware
                        && !do_release
                        && cfg_snap.backend_setup.is_none()
                        && !sensor_emergency.tripped.load(Ordering::Acquire)
                        && (targets_changed || force_resend)
                        && !cfg_snap.lhm_url.trim().is_empty()
                        && let Some((sample, at)) = last_lhm_live.as_ref()
                        && may_drive_fans_from(sample, *at, Instant::now())
                    {
                        {
                            let latest = worker_cfg.0.lock().unwrap_or_else(|p| p.into_inner());
                            if !cfg_snap.accept_fan_poll(&latest) {
                                continue;
                            }
                        }
                        shutdown_released = false;
                        cfg_snap.apply_present_channels(&mut lhm_ctrl, sample, &thermal);
                        sensor_emergency.remember_driven_channels(&lhm_ctrl);
                        applied_before_poll = true;
                    }

                    let forced_conflict =
                        cfg_snap.force_conflict_scan_gen != last_force_conflict_gen;
                    let watched_changed = cfg_snap.watched_exes_gen != last_watched_exes_gen;
                    if watched_changed {
                        last_watched_exes_gen = cfg_snap.watched_exes_gen;
                    }

                    let do_poll = !sensor_emergency.tripped.load(Ordering::Acquire)
                        && (polls == 0
                            || Instant::now() >= next_poll_at
                            || lhm_reset
                            || force_resend
                            || forced_conflict
                            || watched_changed);

                    if do_poll {
                        let sampled_at = Instant::now();
                        let elapsed = started.elapsed().as_secs_f32();
                        let snap = poller.poll_arc(
                            &cfg_snap.lhm_url,
                            cfg_snap.lhm_auth.as_deref(),
                            cfg_snap.demo_mode,
                            elapsed,
                        );
                        // No mutex is held across HTTP I/O. Ignore an old response when
                        // the user has since changed the address or requested release.
                        {
                            let current = worker_cfg.0.lock().unwrap_or_else(|p| p.into_inner());
                            if !cfg_snap.accept_fan_poll(&current) {
                                continue;
                            }
                        }
                        let live = may_drive_fans_from(&snap, sampled_at, Instant::now());
                        if live {
                            thermal.observe(&snap);
                        }
                        let was_connected = last_lhm_live.is_some();
                        last_lhm_live = (live && snap.lhm_connected)
                            .then(|| (Arc::clone(&snap), sampled_at));
                        if last_lhm_live.is_some() && (!was_connected || snap.recovered_from_miss) {
                            lhm_ctrl.resend_all();
                            last_loss_protection = None;
                        }
                        if no_hardware
                            || do_release
                            || cfg_snap.backend_setup.is_some()
                            || sensor_emergency.tripped.load(Ordering::Acquire)
                        {
                            // Read-only telemetry or explicit/emergency release: never POST fan targets.
                        } else if last_lhm_live.is_some() {
                            if !applied_before_poll
                                || !was_connected
                                || snap.recovered_from_miss
                                || thermal.reason().is_some()
                            {
                                shutdown_released = false;
                                cfg_snap.apply_present_channels(&mut lhm_ctrl, &snap, &thermal);
                                sensor_emergency.remember_driven_channels(&lhm_ctrl);
                            }
                        } else if was_connected || last_loss_protection
                            .is_none_or(|at| at.elapsed() >= SENSOR_STALE_AFTER)
                        {
                            last_loss_protection = Some(Instant::now());
                            cfg_snap.protect_on_sensor_loss(
                                &mut lhm_ctrl,
                                &worker_cfg.0,
                                &sensor_emergency.tripped,
                            );
                            sensor_emergency.remember_driven_channels(&lhm_ctrl);
                        }

                        let conflict_interval = conflict_scan_interval(cfg_snap.ui_active);
                        let check_conflicts = forced_conflict
                            || last_conflict_scan
                                .is_none_or(|ts| ts.elapsed() >= conflict_interval);
                        if check_conflicts {
                            last_conflict_scan = Some(Instant::now());
                            last_force_conflict_gen = cfg_snap.force_conflict_scan_gen;
                        }
                        let watched = (!cfg_snap.watched_exes_lower.is_empty())
                            .then_some(cfg_snap.watched_exes_lower.as_slice());
                        let lit_vendor_refs: Vec<&str> = cfg_snap
                            .lit_vendors
                            .iter()
                            .map(String::as_str)
                            .collect();
                        let (exes, conflicts) = poller.poll_processes_matching_with_vendors(
                            watched,
                            check_conflicts,
                            Some(&lit_vendor_refs),
                        );

                        let lhm_last_error = if cfg_snap.lhm_url.trim().is_empty() {
                            None
                        } else {
                            poller.last_lhm_error().map(str::to_string)
                        };
                        let report = SensorWorkerReport {
                            lhm_source_gen: cfg_snap.lhm_source_gen,
                            resume_gen: cfg_snap.lhm_force_resend_gen,
                            sampled_at,
                            sensors: snap,
                            thermal_reason: thermal.reason(),
                            exes,
                            conflicts,
                            lhm_errors: lhm_ctrl.errors().clone(),
                            lhm_last_error,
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
                        next_poll_at = Instant::now() + wait;
                    }

                    let (lock, cvar) = &*worker_cfg;
                    let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                    while !guard.stop
                        && guard.force_conflict_scan_gen == last_force_conflict_gen
                        && guard.lhm_reset_gen == last_lhm_reset_gen
                        && guard.lhm_targets_gen == last_lhm_targets_gen
                        && guard.lhm_force_resend_gen == last_lhm_force_resend_gen
                        && guard.lhm_release_gen == last_lhm_release_gen
                        && guard.watched_exes_gen == last_watched_exes_gen
                    {
                        let rem = next_poll_at.saturating_duration_since(Instant::now());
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
                    if guard.stop || sensor_emergency.tripped.load(Ordering::Acquire) {
                        break;
                    }
                }
            }));
            if run.is_err() {
                eprintln!("airglow-sensors worker panicked; releasing LHM fan channels to BIOS");
            }
            // Hand every LHM fan channel cleanly back to BIOS/firmware control on shutdown/panic,
            // skipping a duplicate release pass when SystemShutdown/SystemSuspend already released them.
            if !shutdown_released {
                if !no_hardware {
                    lhm_ctrl.release_driven_channels();
                }
                sensor_emergency.remember_driven_channels(&lhm_ctrl);
            }
        })
        .ok();

    let mut sensors = Arc::new(SensorSnapshot::default());
    let mut safety_override_reason_str = None;
    let mut running_exes: HashSet<String> = HashSet::new();
    let mut conflicts: Vec<ConflictingApp> = Vec::new();
    let mut lhm_errors: HashMap<String, String> = HashMap::new();
    let mut lhm_last_error: Option<String> = None;

    let hw_status = Arc::new(Mutex::new(HwStatusReport {
        hid_devices: Vec::new(),
        usb_targets: Arc::default(),
        usb_peer: None,
        hid_specs: Vec::new(),
        hid_fan_port_rpms: Vec::new(),
        hub_generation: 0,
        hubs_measured: false,
        openrgb: OpenRgbStatus {
            starting: true,
            connected: false,
            controller_count: 0,
            message: "Scanning…".to_string(),
            controllers: Vec::new(),
        },
        openrgb_meta: Arc::default(),
        openrgb_probe_in_flight: false,
        bridge: Bridge::Offline,
        led_change: Change::Idle,
        led_ticket: 0,
        rescan_gen_acked: 0,
        fan_rpms: Vec::new(),
        scan_gen: 0,
        rpm_gen: 0,
        rpm_polled_at: None,
    }));
    let hw_worker = {
        let desired = Arc::clone(&hw_desired);
        let status = Arc::clone(&hw_status);
        let hw_suspend_sync = Arc::clone(&suspend_sync);
        let hw_done_flag = Arc::clone(&hw_handover_done);
        let hw_emergency = Arc::clone(&emergency_ctx);
        thread::Builder::new()
            .name("airglow-hw".to_string())
            .spawn(move || {
                let _done_guard = WorkerDoneNotifyGuard(hw_done_flag);
                // Engine unit tests may exercise their loopback LHM fixture, never a
                // developer's USB devices or a running OpenRGB instance.
                let no_hardware = cfg!(test) || hardware_output_disabled();
                let mut hid_mgr = HidOutputManager::new();
                #[cfg(target_os = "linux")]
                let mut bridge = crate::linux_bridge::BundledBridge::default();
                let mut openrgb_client = OpenRgbClient::new();
                let mut channel_worker = channel_worker::Worker::default();
                let mut openrgb_status = OpenRgbStatus {
                    starting: true,
                    connected: false,
                    controller_count: 0,
                    message: "Scanning…".to_string(),
                    controllers: Vec::new(),
                };
                let mut openrgb_meta: Arc<Vec<OpenRgbControllerMeta>> = Arc::default();
                let mut hid_devices: Vec<DiscoveredDevice> = Vec::new();
                let mut usb_targets = Arc::new(Vec::new());
                let mut hid_specs: Vec<HidControllerSpec> = Vec::new();
                let mut cached_hid_vid_pids: Vec<(u16, u16)> = Vec::new();
                let mut cur_frames: Option<Arc<Vec<ZoneFrame>>> = None;
                let mut test_buffer = channel_frame::Buffer::default();
                let mut frame_check = None;
                let mut cur_zone_orders: Vec<ColorOrder> = Vec::new();
                let mut cur_zone_ids: Vec<String> = Vec::new();
                let mut cur_dismissed_zone_ids: Vec<String> = Vec::new();
                let mut cur_orgb_en = false;
                let mut cur_orgb_host = String::new();
                let mut cur_orgb_port: u16 = 6742;
                let mut cur_led_paused = false;
                let mut flat_colors: Vec<[u8; 3]> = Vec::with_capacity(512);
                let mut cached_openrgb_routes = OpenRgbZoneRoutes::default();
                let mut routes_dirty = true;
                let mut cached_fan_rpms: Vec<(String, u16)> = Vec::new();
                let mut cached_fan_port_rpms: Vec<(u8, u16)> = Vec::new();
                let mut hub_generation = 0u64;
                let mut hubs_measured = false;
                let mut last_frame_gen = 0u64;
                let mut last_zone_meta_gen = 0u64;
                let mut last_openrgb_cfg_gen = 0u64;
                let mut last_rescan_gen = 0u64;
                let mut hid_rescan_acked = 0u64;
                let mut resume_scan_pending = false;
                let mut last_blackout_gen = 0u64;
                let mut last_suspend_fan_gen = 0u64;
                let mut last_resume_gen = 0u64;
                let mut last_published_probe_in_flight = false;
                let mut did_initial_scan = false;
                let initial_scan_at = Instant::now() + Duration::from_millis(120);
                let mut next_hid_scan = initial_scan_at;
                let mut next_openrgb_scan = initial_scan_at;
                let mut sdk_retried = false;
                let mut next_fan_rpm_poll = Instant::now();
                let mut scan_gen = 0u64;
                let mut rpm_gen = 0u64;
                let mut last_requested_duty: Option<u8> = None;
                let mut last_seen_fan_duty: Option<u8> = None;
                let mut fan_write_retry_at: Option<Instant> = None;

                let blackout_openrgb = |client: &mut OpenRgbClient,
                                        routes: &mut OpenRgbZoneRoutes,
                                        dirty: &mut bool,
                                        zone_ids: &[String],
                                        dismissed_ids: &[String],
                                        hid_vid_pids: &[(u16, u16)]| {
                    if !client.is_connected() {
                        return;
                    }
                    if *dirty {
                        *routes = filter_openrgb_routes_for_hid(
                            client.build_routes_for_zones_with_dismissed(
                                zone_ids, hid_vid_pids, dismissed_ids,
                            ),
                        );
                        *dirty = false;
                    }
                    if routes.has_openrgb_zones {
                        let black_frames = channel_frame::blackout(client.controller_meta(), routes, zone_ids);
                        client.push_routed_plan_with_orders(routes, &black_frames, &[]);
                    } else if legacy_openrgb_frame_allowed(zone_ids, dismissed_ids) {
                        let skip_mask = client.build_skip_mask_with_dismissed(
                            hid_vid_pids,
                            zone_ids,
                            dismissed_ids,
                        );
                        const BLACK_FRAME: [[u8; 3]; 64] = [[0, 0, 0]; 64];
                        client.push_colors_with_skip(&BLACK_FRAME, ColorOrder::Rgb, &skip_mask);
                    }
                };

                // A panic in here must not leave the hub fans on whatever duty was last sent
                // with nobody watching temperatures: catch it and fall through to the handover.
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| loop {
                    if hw_emergency.tripped.load(Ordering::Acquire) {
                        break;
                    }
                    let (
                        has_frame,
                        frame_gen,
                        fan_duty,
                        fan_power,
                        rescan_gen,
                        openrgb_cfg_changed,
                        mut channel_submission,
                        blackout_gen,
                        blackout_ack_gen,
                        suspend_fan_gen,
                        suspend_ack_gen,
                        resume_gen,
                        shutdown,
                    ) = {
                        let (lock, cvar) = &*desired;
                        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                        // If we cross the deadline while evaluating the guard,
                        // the wait below must be zero, not a whole RPM interval.
                        let before_check = Instant::now();
                        if !guard.shutdown
                            && !hw_emergency.tripped.load(Ordering::Acquire)
                            && guard.frame_gen == last_frame_gen
                            && guard.zone_meta_gen == last_zone_meta_gen
                            && guard.rescan_gen == last_rescan_gen
                            && guard.openrgb_cfg_gen == last_openrgb_cfg_gen
                            && guard.resize.is_none()
                            && guard.blackout_gen == last_blackout_gen
                            && guard.suspend_fan_gen == last_suspend_fan_gen
                            && guard.resume_gen == last_resume_gen
                            && (no_hardware || guard.writable_fan_duty(
                                last_suspend_fan_gen,
                                last_resume_gen,
                                last_requested_duty,
                                hid_mgr.last_fan_duty(),
                            ).is_none_or(|(duty, _)| Some(duty) == last_requested_duty)
                                || fan_write_retry_at.is_some_and(|t| Instant::now() < t))
                        {
                            let mut next_wakeup = next_hid_scan.min(next_openrgb_scan);
                            if let Some(deadline) = guard.first_sample_deadline
                                && deadline > before_check
                            {
                                next_wakeup = next_wakeup.min(deadline);
                            }
                            if let Some(t) = fan_write_retry_at {
                                next_wakeup = next_wakeup.min(t);
                            }
                            if hid_mgr.has_fan_ports() {
                                next_wakeup = next_wakeup.min(next_fan_rpm_poll);
                            }
                            if openrgb_client.is_probe_in_flight() || channel_worker.waiting() {
                                next_wakeup =
                                    next_wakeup.min(Instant::now() + Duration::from_millis(40));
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
                            frame_check = guard.frame_check.take();
                        }
                        if guard.zone_meta_gen != last_zone_meta_gen {
                            last_zone_meta_gen = guard.zone_meta_gen;
                            cur_zone_orders.clear();
                            cur_zone_orders.extend_from_slice(&guard.zone_orders);
                            cur_zone_ids.clone_from(&guard.zone_ids);
                            cur_dismissed_zone_ids.clone_from(&guard.dismissed_zone_ids);
                            routes_dirty = true;
                        }
                        let openrgb_cfg_changed = guard.openrgb_cfg_gen != last_openrgb_cfg_gen;
                        if openrgb_cfg_changed {
                            last_openrgb_cfg_gen = guard.openrgb_cfg_gen;
                            cur_orgb_en = guard.openrgb_enabled;
                            cur_orgb_host.clone_from(&guard.openrgb_host);
                            cur_orgb_port = guard.openrgb_port;
                        }
                        cur_led_paused = guard.led_paused;
                        (
                            has_frame,
                            guard.frame_gen,
                            guard.fan_duty,
                            guard.fan_power,
                            guard.rescan_gen,
                            openrgb_cfg_changed,
                            guard.resize.take(),
                            guard.blackout_gen,
                            guard.blackout_ack_gen,
                            guard.suspend_fan_gen,
                            guard.suspend_ack_gen,
                            guard.resume_gen,
                            guard.shutdown || hw_emergency.tripped.load(Ordering::Acquire),
                        )
                    };

                    if shutdown {
                        last_seen_fan_duty = last_seen_fan_duty.max(fan_duty);
                        break;
                    }

                    last_seen_fan_duty = fan_duty;
                    let now = Instant::now();
                    let mut scan_dirty = false;
                    let mut rpm_dirty = false;
                    let mut rpm_polled_at = None;

                    // Park NZXT hub fans at safe handover duty on SystemSuspend before sleep.
                    let did_suspend_fan = suspend_fan_gen != last_suspend_fan_gen;
                    let mut usb_ok = no_hardware;
                    if did_suspend_fan {
                        last_suspend_fan_gen = suspend_fan_gen;
                        fan_write_retry_at = None;
                        if !no_hardware {
                            usb_ok = park_nzxt_fans(
                                &mut last_requested_duty,
                                last_seen_fan_duty,
                                hid_mgr.last_fan_duty(),
                                |duty| hid_mgr.handover_fans(duty, Duration::from_millis(15)),
                            );
                        }
                    }

                    // Fan handover above takes priority. Cancel active or queued
                    // setup without waiting for a blocked owner check or SDK read.
                    let parked_setup = (fan_power != FanPower::Running || did_suspend_fan)
                        && channel_worker.park(&mut openrgb_client, channel_submission.take());
                    if parked_setup {
                        routes_dirty = true;
                        scan_dirty = true;
                    }
                    // Execute suspend/shutdown LED blackout FIRST so synchronous sleep callers
                    // (`EngineHandle::suspend_sync`) finish in milliseconds without waiting for
                    // periodic HID or OpenRGB scans.
                    let did_blackout = blackout_gen != last_blackout_gen;
                    if did_blackout {
                        last_blackout_gen = blackout_gen;
                        if !no_hardware {
                            hid_mgr.blackout();
                            if cur_orgb_en && (openrgb_status.has_controllers() || parked_setup)
                                && channel_worker.reclaim_blackout(
                                    &mut openrgb_client, &desired, Some((blackout_gen, resume_gen)),
                                )
                            {
                                blackout_openrgb(
                                    &mut openrgb_client,
                                    &mut cached_openrgb_routes,
                                    &mut routes_dirty,
                                    &cur_zone_ids,
                                    &cur_dismissed_zone_ids,
                                    &cached_hid_vid_pids,
                                );
                            } else if cur_orgb_en && parked_setup {
                                // This is a separate outcome from the USB fan handover.
                                eprintln!("airglow-hw: OpenRGB blackout skipped during channel setup. The previous lighting may remain visible.");
                            }
                        }
                    }
                    let ack_gen = blackout_ack_gen.max(suspend_ack_gen);
                    if did_suspend_fan && ack_gen > 0 {
                        let (slock, scvar) = &*hw_suspend_sync;
                        let mut st = slock.lock().unwrap_or_else(|p| p.into_inner());
                        st.finish_usb(ack_gen, usb_ok);
                        scvar.notify_all();
                    }
                    // A fan handover must survive later frame notifications, forced
                    // rescans and queued retries. Leave LEDs as-is if blackout was off.
                    if fan_power != FanPower::Running {
                        if parked_setup {
                            openrgb_client.disconnect();
                            let mut st = status.lock().unwrap_or_else(|p| p.into_inner());
                            scan_gen = scan_gen.wrapping_add(1);
                            st.scan_gen = scan_gen;
                            st.led_change = channel_worker.change.clone();
                            st.led_ticket = channel_worker.ticket;
                            st.bridge = Bridge::Offline;
                            st.openrgb_meta = Arc::default();
                            st.openrgb.connected = false;
                            st.openrgb.controllers.clear();
                            st.openrgb.controller_count = 0;
                            st.openrgb_probe_in_flight = false;
                            st.usb_peer = None;
                        }
                        let (lock, cvar) = &*desired;
                        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                        let _parked = cvar.wait_while(guard, |g| {
                            !g.shutdown && g.fan_power != FanPower::Running
                                && g.suspend_fan_gen == last_suspend_fan_gen
                                && g.blackout_gen == last_blackout_gen
                        }).unwrap_or_else(|p| p.into_inner());
                        continue;
                    }

                    let did_resume = resume_gen != last_resume_gen;
                    if did_resume {
                        last_resume_gen = resume_gen;
                        if !no_hardware {
                            fan_write_retry_at = None;
                            if cur_orgb_en {
                                openrgb_client.disconnect();
                                routes_dirty = true;
                            }
                        }
                    }

                    let force_rescan = rescan_gen != last_rescan_gen;
                    if force_rescan {
                        last_rescan_gen = rescan_gen;
                        scan_dirty = true;
                    }
                    let do_hid_scan =
                        force_rescan || did_resume || (!did_blackout && now >= next_hid_scan);
                    let was_busy = channel_worker.busy();
                    let interrupt_setup = force_rescan || openrgb_cfg_changed || did_resume
                        || did_blackout || did_suspend_fan || cur_led_paused || no_hardware || !cur_orgb_en;
                    if let Some(result) = channel_worker.poll(&mut openrgb_client, interrupt_setup) {
                        openrgb_status = result;
                        openrgb_meta = Arc::new(openrgb_client.controller_meta().to_vec());
                        next_openrgb_scan = Instant::now() + sdk_rescan_interval(&openrgb_status);
                        routes_dirty = true;
                        scan_dirty = true;
                    }
                    if was_busy && !channel_worker.busy() {
                        openrgb_client.set_native_rgb_paths(hid_mgr.active_rgb_paths());
                        openrgb_meta = Arc::new(openrgb_client.controller_meta().to_vec());
                        routes_dirty = true;
                        scan_dirty = true;
                    }
                    if let Some(job) = channel_submission {
                        channel_worker.begin(job, &mut openrgb_client, Arc::clone(&desired), interrupt_setup);
                        scan_dirty = true;
                    }
                    let deferred = channel_worker.take_rescan();
                    let do_openrgb_scan = !channel_worker.busy() && (deferred || force_rescan
                        || openrgb_cfg_changed
                        || did_resume
                        || (!did_blackout && now >= next_openrgb_scan));
                    if channel_worker.busy() {
                        next_openrgb_scan = now + Duration::from_millis(40);
                    }

                    resume_scan_pending |= did_resume;
                    let scan = if !do_hid_scan {
                        None
                    } else if no_hardware {
                        Some(Vec::new())
                    } else {
                        hid_mgr.try_rescan(resume_scan_pending)
                    };
                    if do_hid_scan && scan.is_none() {
                        // A session worker is opening a device. Preserve existing
                        // handles and fan deadlines and retry discovery shortly.
                        next_hid_scan = now + Duration::from_millis(150);
                        if force_rescan || did_resume {
                            usb_targets = Arc::default();
                            scan_dirty = true;
                        }
                    }
                    let do_hid_scan = scan.is_some();
                    if let Some(next_hid) = scan {
                        // Revoke keys even if a rescan sees identical paths.
                        scan_dirty |= hid_rescan_acked != last_rescan_gen || resume_scan_pending;
                        hid_rescan_acked = last_rescan_gen;
                        resume_scan_pending = false;
                        let (next_specs, next_vid_pids) = if no_hardware {
                            (Vec::new(), Vec::new())
                        } else {
                            (hid_mgr.controller_specs().to_vec(), hid_mgr.active_vid_pids())
                        };
                        if !channel_worker.busy() && openrgb_client.set_native_rgb_paths(hid_mgr.active_rgb_paths()) {
                            openrgb_meta = Arc::new(openrgb_client.controller_meta().to_vec());
                            routes_dirty = true;
                            scan_dirty = true;
                        }
                        if next_vid_pids != cached_hid_vid_pids {
                            cached_hid_vid_pids = next_vid_pids;
                            routes_dirty = true;
                        }
                        let candidates = if no_hardware { Vec::new() } else { hid_mgr.usb_candidates() };
                        if candidates != *usb_targets {
                            usb_targets = Arc::new(candidates);
                            scan_dirty = true;
                        }
                        if next_hid != hid_devices || next_specs != hid_specs || !did_initial_scan {
                            hid_devices = next_hid;
                            hid_specs = next_specs;
                            scan_dirty = true;
                        }
                        let hid_interval = if no_hardware {
                            HW_RESCAN_HEALTHY_INTERVAL
                        } else {
                            hw_rescan_interval(hid_mgr.needs_fast_rescan(), false, false)
                        };
                        next_hid_scan = Instant::now() + hid_interval;
                    }

                    // Harvest any finished non-blocking OpenRGB background probe without stalling HID.
                    if cur_orgb_en
                        && !no_hardware
                        && !force_rescan
                        && !channel_worker.busy()
                        && !openrgb_cfg_changed
                        && let Some(probed) = openrgb_client.check_probe_ready()
                    {
                        #[cfg(target_os = "linux")]
                        let probed = bridge.observe(probed, Instant::now());
                        let next_meta = openrgb_client.controller_meta().to_vec();
                        if probed != openrgb_status || next_meta != *openrgb_meta || !did_initial_scan
                        {
                            openrgb_status = probed;
                            openrgb_meta = Arc::new(next_meta);
                            routes_dirty = true;
                            scan_dirty = true;
                        }
                        next_openrgb_scan = Instant::now() + sdk_rescan_interval(&openrgb_status);
                    }

                    if do_openrgb_scan {
                        if force_rescan || openrgb_cfg_changed || did_resume {
                            sdk_retried = false;
                        }
                        if deferred || force_rescan || openrgb_cfg_changed {
                            openrgb_client.disconnect();
                            openrgb_client.set_native_rgb_paths(hid_mgr.active_rgb_paths());
                        }
                        #[cfg(target_os = "linux")]
                        bridge.reconcile(
                            cur_orgb_en && !no_hardware,
                            &cur_orgb_host,
                            cur_orgb_port,
                            openrgb_client.is_connected(),
                            // Startup and endpoint edits also increment rescan_gen.
                            force_rescan && did_initial_scan && !openrgb_cfg_changed && !did_resume,
                        );
                        if cur_orgb_en && !no_hardware {
                            let checking_live_session = openrgb_client.is_connected()
                                && openrgb_status.has_controllers();
                            let polled = openrgb_client.poll_connect_with_hid_exclusions(
                                &cur_orgb_host,
                                cur_orgb_port,
                                &cached_hid_vid_pids,
                            );
                            // A handshake alone does not prove a flaky SDK can
                            // accept frames. Rearm only after a live keepalive.
                            if checking_live_session && polled.has_controllers()
                                && openrgb_client.is_connected()
                            {
                                sdk_retried = false;
                            }
                            let next_status =
                                if !openrgb_client.is_connected() && polled.has_controllers() {
                                    // Stream liveness check detected a dead socket or device list
                                    // change and spawned a fresh background reconnect probe.
                                    OpenRgbStatus {
                                        starting: false,
                                        connected: false,
                                        controller_count: 0,
                                        message: "OpenRGB disconnected".to_string(),
                                        controllers: Vec::new(),
                                    }
                                } else {
                                    polled
                                };
                            #[cfg(target_os = "linux")]
                            let next_status = bridge.observe(next_status, Instant::now());
                            let next_meta = openrgb_client.controller_meta().to_vec();
                            if next_status != openrgb_status
                                || next_meta != *openrgb_meta
                                || !did_initial_scan
                            {
                                openrgb_status = next_status;
                                openrgb_meta = Arc::new(next_meta);
                                routes_dirty = true;
                                scan_dirty = true;
                            }
                            next_openrgb_scan = Instant::now() + sdk_rescan_interval(&openrgb_status);
                        } else {
                            openrgb_client.disconnect();
                            let next_orgb = OpenRgbStatus {
                                starting: false,
                                connected: false,
                                controller_count: 0,
                                message: "OpenRGB disabled".to_string(),
                                controllers: Vec::new(),
                            };
                            if next_orgb != openrgb_status
                                || !openrgb_meta.is_empty()
                                || !did_initial_scan
                            {
                                openrgb_status = next_orgb;
                                openrgb_meta = Arc::default();
                                routes_dirty = true;
                                scan_dirty = true;
                            }
                            next_openrgb_scan = Instant::now() + HW_RESCAN_HEALTHY_INTERVAL;
                        }
                    }

                    #[cfg(target_os = "linux")]
                    let bridge_pid = bridge.owned_pid();
                    #[cfg(not(target_os = "linux"))]
                    let bridge_pid = None;
                    if (scan_dirty || channel_worker.waiting())
                        && channel_worker.check_owner(&openrgb_client, bridge_pid) {
                        scan_dirty = true;
                    }
                    if !channel_worker.busy() && cur_orgb_en && openrgb_status.has_controllers() && routes_dirty {
                        cached_openrgb_routes = filter_openrgb_routes_for_hid(
                            openrgb_client.build_routes_for_zones_with_dismissed(
                                &cur_zone_ids,
                                &cached_hid_vid_pids,
                                &cur_dismissed_zone_ids,
                            ),
                        );
                        routes_dirty = false;
                    }

                    if openrgb_client.is_probe_in_flight() != last_published_probe_in_flight {
                        scan_dirty = true;
                    }

                    if do_hid_scan || do_openrgb_scan {
                        did_initial_scan = true;
                    }
                    if scan_dirty {
                        scan_gen += 1;
                    }

                    if hid_mgr.has_fan_ports() {
                        if do_hid_scan || now >= next_fan_rpm_poll {
                            next_fan_rpm_poll = now + HW_FAN_RPM_POLL_INTERVAL;
                            let display_changed =
                                hid_mgr.poll_fan_rpms_into(&mut cached_fan_rpms);
                            let next_ports = hid_mgr.fan_port_rpms();
                            rpm_polled_at = Some(Instant::now());
                            let ports_changed = next_ports != cached_fan_port_rpms;
                            if ports_changed {
                                cached_fan_port_rpms = next_ports;
                            }
                            if display_changed || ports_changed {
                                rpm_gen += 1;
                                rpm_dirty = true;
                            }
                        }
                    } else if !cached_fan_rpms.is_empty() || !cached_fan_port_rpms.is_empty() {
                        cached_fan_rpms.clear();
                        cached_fan_port_rpms.clear();
                        rpm_gen += 1;
                        rpm_dirty = true;
                    }

                    let next_hubs = (do_hid_scan || rpm_polled_at.is_some())
                        .then(|| hid_mgr.fan_feedback_topology());
                    // Do not hold the state lock during USB I/O. If a transition
                    // arrived during discovery, process it before any routine write.
                    let current_duty = {
                        let mut latest = desired.0.lock().unwrap_or_else(|p| p.into_inner());
                        if let Some(ports) = next_hubs {
                            hubs_measured = all_hubs_measured(&ports, &cached_fan_port_rpms);
                            if latest.refresh_hubs(ports) {
                                hub_generation = latest.hubs.generation;
                                rpm_gen = rpm_gen.wrapping_add(1);
                                rpm_dirty = true;
                            }
                        }
                        latest.writable_fan_duty(
                            last_suspend_fan_gen,
                            last_resume_gen,
                            last_requested_duty,
                            hid_mgr.last_fan_duty(),
                        )
                    };
                    if !no_hardware
                        && !hw_emergency.tripped.load(Ordering::Acquire)
                        && let Some((duty, fan_min_duty)) = current_duty
                        // A poll can finish a startup check or report a firmware
                        // reset. Only hubs needing a refresh will repeat a write.
                        && (last_requested_duty != Some(duty) || do_hid_scan || did_resume
                            || rpm_polled_at.is_some())
                        && fan_write_retry_at.is_none_or(|t| now >= t)
                    {
                        if hid_mgr.write_fan_duty_with_floor(duty, fan_min_duty) {
                            last_requested_duty = Some(duty);
                            fan_write_retry_at = None;
                        } else {
                            last_requested_duty = None;
                            fan_write_retry_at = Some(now + Duration::from_millis(50));
                            // A failed writer may have just invalidated its
                            // feedback. Withdraw the old layout before another
                            // test step can reach the remaining controllers.
                            let ports = hid_mgr.fan_feedback_topology();
                            let mut latest = desired.0.lock().unwrap_or_else(|p| p.into_inner());
                            if latest.refresh_hubs(ports) {
                                hub_generation = latest.hubs.generation;
                                hubs_measured = false;
                                cached_fan_port_rpms.clear();
                                cached_fan_rpms.clear();
                                rpm_polled_at = None;
                                rpm_gen = rpm_gen.wrapping_add(1);
                                rpm_dirty = true;
                                next_fan_rpm_poll = now;
                            }
                        }
                    }

                    if has_frame {
                        last_frame_gen = frame_gen;
                        if let Some(frames) = cur_frames.as_deref()
                            && !no_hardware
                            && !cur_led_paused
                        {
                            let (usb_frames, sdk_frames) = test_buffer.render(
                                frames, frame_check.take(), scan_gen, Instant::now(),
                                &openrgb_meta, &cached_openrgb_routes,
                            );
                            hid_mgr.write_zone_frames_with_meta_and_dismissed(
                                usb_frames,
                                &cur_zone_orders,
                                &cur_zone_ids,
                                &cur_dismissed_zone_ids,
                            );
                            if !channel_worker.busy() && cur_orgb_en && openrgb_status.has_controllers() {
                                if routes_dirty {
                                    cached_openrgb_routes = filter_openrgb_routes_for_hid(
                                        openrgb_client.build_routes_for_zones_with_dismissed(
                                            &cur_zone_ids,
                                            &cached_hid_vid_pids,
                                            &cur_dismissed_zone_ids,
                                        ),
                                    );
                                    routes_dirty = false;
                                }
                                if cached_openrgb_routes.has_openrgb_zones {
                                    openrgb_client.push_routed_plan_with_orders(
                                        &cached_openrgb_routes,
                                        sdk_frames,
                                        &cur_zone_orders,
                                    );
                                } else if legacy_openrgb_frame_allowed(
                                    &cur_zone_ids,
                                    &cur_dismissed_zone_ids,
                                ) {
                                    flat_colors.clear();
                                    for frame in frames {
                                        flat_colors.extend_from_slice(&frame.colors);
                                    }
                                    let skip_mask = openrgb_client.build_skip_mask_with_dismissed(
                                        &cached_hid_vid_pids,
                                        &cur_zone_ids,
                                        &cur_dismissed_zone_ids,
                                    );
                                    openrgb_client.push_colors_with_skip(
                                        &flat_colors,
                                        ColorOrder::Rgb,
                                        &skip_mask,
                                    );
                                }
                                if openrgb_client.is_connected() && openrgb_meta.iter().zip(openrgb_client.controller_meta())
                                    .any(|(old,new)| old.link.mode != new.link.mode) {
                                    openrgb_meta = Arc::new(openrgb_client.controller_meta().to_vec());
                                    scan_gen = scan_gen.wrapping_add(1);
                                    scan_dirty = true;
                                }
                                if !openrgb_client.is_connected() {
                                    channel_worker.check_owner(&openrgb_client, None);
                                    openrgb_status.connected = false;
                                    openrgb_status.controller_count = 0;
                                    openrgb_status.controllers.clear();
                                    openrgb_status.message = "OpenRGB disconnected".to_string();
                                    openrgb_meta = Arc::default();
                                    // The SDK server can invalidate controller indexes at
                                    // any time. Re-probe once now, then use normal backoff.
                                    next_openrgb_scan = Instant::now() + sdk_disconnect_delay(&mut sdk_retried);
                                    routes_dirty = true;
                                    scan_gen += 1;
                                    scan_dirty = true;
                                }
                            }
                        }
                        // Release the pooled FramePool slot immediately once written.
                        cur_frames = None;
                    }
                    if !no_hardware && hid_mgr.has_error() {
                        next_hid_scan =
                            next_hid_scan.min(Instant::now() + HW_RESCAN_RETRY_INTERVAL);
                    }

                    if scan_dirty || rpm_dirty || rpm_polled_at.is_some() {
                        let mut st = status.lock().unwrap_or_else(|p| p.into_inner());
                        if rpm_polled_at.is_some() || rpm_dirty {
                            st.rpm_polled_at = rpm_polled_at;
                            st.hub_generation = hub_generation;
                            st.hubs_measured = hubs_measured;
                        }
                        if scan_dirty {
                            let probe_in_flight = openrgb_client.is_probe_in_flight();
                            st.hid_devices = hid_devices.clone();
                            st.usb_targets = Arc::clone(&usb_targets);
                            st.usb_peer = if cur_orgb_en && openrgb_status.connected && !probe_in_flight {
                                crate::owned_bridge::Peer::from_connection(openrgb_client.endpoints(), bridge_pid)
                            } else {
                                None
                            };
                            st.hid_specs = hid_specs.clone();
                            st.openrgb = openrgb_status.clone();
                            st.openrgb_meta = Arc::clone(&openrgb_meta);
                            st.openrgb_probe_in_flight = probe_in_flight || channel_worker.busy();
                            st.led_change = channel_worker.change.clone();
                            st.led_ticket = channel_worker.ticket;
                            st.bridge = channel_worker.bridge;
                            st.rescan_gen_acked = hid_rescan_acked;
                            st.scan_gen = scan_gen;
                            last_published_probe_in_flight = probe_in_flight;
                        }
                        if rpm_dirty || scan_dirty {
                            st.fan_rpms = cached_fan_rpms.clone();
                            st.hid_fan_port_rpms = cached_fan_port_rpms.clone();
                            st.rpm_gen = rpm_gen;
                        }
                    }
                }));
                if run.is_err() {
                    eprintln!("airglow-hw worker panicked; handing fans over and going dark");
                }
                // Handover: nothing will follow the fan curve once this thread ends, so park
                // the hub fans at a safe floor (never below what they were already doing).
                let mut usb_ok = no_hardware;
                if !no_hardware {
                    usb_ok = park_nzxt_fans(
                        &mut last_requested_duty,
                        last_seen_fan_duty,
                        hid_mgr.last_fan_duty(),
                        |duty| hid_mgr.handover_fans(duty, Duration::from_millis(25)),
                    );
                    hid_mgr.blackout();
                    let parked_setup = channel_worker.park(&mut openrgb_client, None);
                    if parked_setup {
                        routes_dirty = true;
                    }
                    if cur_orgb_en && channel_worker.reclaim_blackout(&mut openrgb_client, &desired, None) {
                        blackout_openrgb(
                            &mut openrgb_client,
                            &mut cached_openrgb_routes,
                            &mut routes_dirty,
                            &cur_zone_ids,
                            &cur_dismissed_zone_ids,
                            &cached_hid_vid_pids,
                        );
                    } else if cur_orgb_en && parked_setup {
                        eprintln!("airglow-hw: OpenRGB unavailable for blackout during shutdown. The previous lighting may remain visible.");
                    }
                }
                openrgb_client.disconnect();
                // Wake any pending synchronous suspend caller after handover blackout completes.
                let pending_ack = {
                    let (lock, _) = &*desired;
                    let g = lock.lock().unwrap_or_else(|p| p.into_inner());
                    g.blackout_ack_gen.max(g.suspend_ack_gen)
                };
                if pending_ack > 0 {
                    let (slock, scvar) = &*hw_suspend_sync;
                    let mut st = slock.lock().unwrap_or_else(|p| p.into_inner());
                    st.finish_usb(pending_ack, usb_ok);
                    scvar.notify_all();
                }
            })
            .ok()
    };

    let mut hid_devices: Vec<DiscoveredDevice> = Vec::new();
    let mut hid_specs: Vec<HidControllerSpec> = Vec::new();
    let mut openrgb_status = OpenRgbStatus {
        starting: true,
        connected: false,
        controller_count: 0,
        message: "Scanning…".to_string(),
        controllers: Vec::new(),
    };
    let mut openrgb_meta: Arc<Vec<OpenRgbControllerMeta>> = Arc::default();
    let mut usb_service = lighting_usb::Service::default();
    let mut usb_sdk_pending = false;
    let mut usb_peer = None;
    let mut led_setup = Arc::new(Inventory::build(&config, &[], &[], Bridge::Offline, Change::Idle, preview_mode()));
    let mut led_ticket = 0u64;
    let mut led_check: Option<Arc<LightCheck>> = None;
    let mut pushed_led_check = false;
    let mut refresh_sdk_frame = false;
    let mut explicit_rediscover_pending: Option<u64> = None;
    let mut hw_fan_rpms: Vec<(String, u16)> = Vec::new();
    let mut hub_generation = 0u64;
    let mut hubs_measured = false;
    let mut last_seen_scan_gen: u64 = 0;
    let mut last_seen_rpm_gen = None;

    let mut screen_sampler = ScreenSampler::new();
    let mut aux_screen_samplers: HashMap<u8, ScreenSampler> = HashMap::new();
    let mut extra_screen_frames: HashMap<u8, ScreenFrame> = HashMap::new();
    let mut needed_displays: Vec<u8> = Vec::with_capacity(4);
    let mut audio_analyzer = AudioAnalyzer::new();
    let mut screen_last_error: Option<String> = None;
    let mut audio_last_error: Option<String> = None;
    let mut cooling_recorder = CoolingRecorder::new(config_writer.store().dir());
    let mut cooling_last_error: Option<String> =
        cooling_recorder.load_error().map(str::to_string);

    let mut cpu_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut ssd_temp_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut net_down_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cpu_power_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_power_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut total_power_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cpu_load_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_load_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut gpu_hotspot_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut cost_hist = VecDeque::with_capacity(HISTORY_LEN);
    let mut seen_lhm_live = false;
    let mut seen_native_live = false;
    let mut selected_lhm_source = 0u64;
    let mut selected_resume_gen = 0u64;
    let mut active_lhm_source = 0u64;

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

    let mut fan_ramp = FanRamp::new();
    let mut fan_hysteresis = FanHysteresis::new();
    let mut system_suspended = false;
    let mut system_suspended_lights_off = false;
    let mut system_shutting_down = false;
    let mut awaiting_post_resume_sensor = false;
    let mut lhm_handover_needed = false;
    let mut backend_setup: Option<Weak<()>> = None;
    let mut sensor_worker_dead_notified = false;
    let mut hw_worker_dead_notified = false;
    let mut crossfader = RgbCrossfader::new(CROSSFADE_DURATION);
    let mut sleep_timer: Option<SleepTimer> = None;
    let mut activity_log = TrackedActivityLog::new();
    push_activity(&mut activity_log, "system", "Airglow started");
    if refreshed_autostart {
        push_activity(&mut activity_log, "system", "Refreshed the sign-in command");
    }
    if let Some(ref err_msg) = update_last_error {
        push_activity(
            &mut activity_log,
            "update",
            format!("Previous update failed: {err_msg}"),
        );
    }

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
    let mut total_power_history_arc = Arc::new(Vec::new());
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
    let mut cached_eff_suspended_lights_off = false;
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
    let mut tune_enrollment = TuneEnrollment::default();
    let mut fan_tune_hub_generation = None;
    let mut last_hub_test_duty = None;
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
                if save_first_tuned_curve(&mut config, &mut tune) {
                    config_arc = Arc::new(config.clone());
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
    let mut prev_hid_online: HashMap<String, String> = HashMap::new();
    let mut prev_openrgb_connected = false;
    let mut prev_scene_sig: Option<SceneCrossfadeSig> = None;

    let mut cached_geoms: Vec<ZoneGeometry> = initial_geoms
        .unwrap_or_else(|| config.zones.iter().map(|z| ZoneGeometry::from_accessory(z, config.accessories.get(&z.id))).collect());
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

    let mut raw_auto_status = AutomationStatus {
        paused: config.automations_paused,
        ..AutomationStatus::default()
    };
    let mut auto_status = raw_auto_status.clone();
    let mut snoozed_light_rule: Option<String> = None;
    let mut snoozed_fan_rule: Option<String> = None;
    let mut auto_evaluated_once = false;

    let mut lhm_computed_once = false;
    let mut last_lhm_config_gen: u64 = 0;
    let mut last_lhm_curve_stepped: u8 = 0;
    let mut last_lhm_thermal_override = false;
    let mut last_lhm_tune_running = false;

    let mut cached_display_fan_rpms: Vec<(String, u16)> = Vec::new();
    let mut fan_rpm_source = FanRpmSource::None;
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
    let mut last_auto_update_check: Option<Instant> = None;
    let mut ipc_state = IpcRuntimeState::default();
    let mut queued_cmds: VecDeque<EngineCommand> = VecDeque::new();

    let publish_ipc_snapshot_now = |config: &AppConfig,
                                    config_arc: &mut Arc<AppConfig>,
                                    config_gen: &mut u64,
                                    raw_auto_status: &AutomationStatus,
                                    snoozed_light_rule: &mut Option<String>,
                                    snoozed_fan_rule: &mut Option<String>,
                                    auto_status: &mut AutomationStatus,
                                    workstation_locked: bool,
                                    system_suspended_lights_off: bool,
                                    ipc_state: &IpcRuntimeState,
                                    trial: &Option<TrialState>,
                                    effective_scene_arc: &mut Arc<SceneConfig>,
                                    effective_curve: &mut String,
                                    effective_cache_valid: &mut bool,
                                    watch_tx: &watch::Sender<EngineSnapshot>| {
        if *config != **config_arc {
            *config_arc = Arc::new(config.clone());
            *config_gen = config_gen.wrapping_add(1);
        }
        apply_automation_snooze(
            raw_auto_status,
            snoozed_light_rule,
            snoozed_fan_rule,
            auto_status,
        );
        let (mut next_scene, next_curve) =
            compute_effective(config, auto_status, workstation_locked, ipc_state);
        if system_suspended_lights_off {
            next_scene.on = false;
        }
        *effective_scene_arc = Arc::new(next_scene);
        *effective_curve = next_curve;
        *effective_cache_valid = false;
        watch_tx.send_modify(|snap| {
            snap.config = Arc::clone(config_arc);
            snap.effective_scene = Arc::clone(effective_scene_arc);
            snap.effective_curve = effective_curve.clone();
            snap.trial = trial.as_ref().map(|t| t.info.clone());
            snap.automation_status = auto_status.clone();
            snap.ipc_mode = ipc_state.mode;
        });
    };

    loop {
        let mut shutdown = false;
        let mut maybe_config_changed = false;
        let mut pending_crossfade: Option<Instant> = None;
        let cmd_now = Instant::now();
        // The helper may finish, fail or get cancelled at a UAC prompt.
        // Continue reading temperatures throughout, but do not resume POSTs
        // until an entirely new sensor poll has completed.
        if backend_setup.as_ref().is_some_and(|lease| lease.upgrade().is_none()) {
            backend_setup = None;
            let (lock, cvar) = &*shared_cfg;
            let mut cfg = lock.lock().unwrap_or_else(|p| p.into_inner());
            cfg.backend_setup = None;
            if !system_suspended && !system_shutting_down {
                selected_resume_gen = cfg.resume_fans();
                awaiting_post_resume_sensor = true;
                lhm_computed_once = false;
            }
            cvar.notify_one();
        }
        while let Some(cmd) = queued_cmds.pop_front().or_else(|| cmd_rx.try_recv().ok()) {
            let is_background_cmd = matches!(
                cmd,
                EngineCommand::UpdateWindowState(_)
                    | EngineCommand::PrepareBackendSetup { .. }
                    | EngineCommand::SystemSuspend
                    | EngineCommand::SystemResume
                    | EngineCommand::SystemShutdown
            );
            let snooze_light = matches!(
                cmd,
                EngineCommand::SetPower(_)
                    | EngineCommand::SetBrightness(_)
                    | EngineCommand::SetEffect(_)
                    | EngineCommand::SeekEffect(_)
                    | EngineCommand::SeekZoneEffect { .. }
                    | EngineCommand::SetParams(_)
                    | EngineCommand::ApplyHarmony(_)
                    | EngineCommand::SetZoneOverride { .. }
                    | EngineCommand::ClearZoneOverride(_)
                    | EngineCommand::ClearAllZoneOverrides
                    | EngineCommand::SetStudioStack(_)
                    | EngineCommand::AddStudioLayer(_)
                    | EngineCommand::RemoveStudioLayer(_)
                    | EngineCommand::MoveStudioLayer { .. }
                    | EngineCommand::UpdateStudioLayer(_)
                    | EngineCommand::StudioSurpriseMe
                    | EngineCommand::ApplyStudioEffect(_)
                    | EngineCommand::ApplyPreset(_)
                    | EngineCommand::TryPreset(_)
                    | EngineCommand::IpcApplyPreset { .. }
                    | EngineCommand::IpcApplyPalette { .. }
                    | EngineCommand::IpcSetMode { .. }
            );
            let snooze_fan_direct = matches!(
                cmd,
                EngineCommand::SelectFanCurve(_)
                    | EngineCommand::UpdateFanCurve { .. }
                    | EngineCommand::ResetFanCurve(_)
                    | EngineCommand::ApplyFanTune
            );
            if snooze_light
                && let Some(ref active_w) = auto_status.light_winner
            {
                snoozed_light_rule = Some(active_w.clone());
            }
            if snooze_fan_direct
                && let Some(ref active_w) = auto_status.fan_winner
            {
                snoozed_fan_rule = Some(active_w.clone());
            }
            maybe_config_changed = true;
            match cmd {
                EngineCommand::Shutdown => {
                    usb_service.clear();
                    shutdown = true;
                    break;
                }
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
                    if clear_zone_overrides(&mut config, Some(&zone_id)) {
                        pending_crossfade = Some(cmd_now);
                        dirty_save = trial.is_none();
                    }
                }
                EngineCommand::ClearAllZoneOverrides => {
                    if clear_zone_overrides(&mut config, None) {
                        pending_crossfade = Some(cmd_now);
                        dirty_save = trial.is_none();
                    }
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
                EngineCommand::AddStudioLayer(kind) => match config.add_studio_layer(kind) {
                    Ok(_) => {
                        config.scene.effect = EffectId::Studio;
                        config.active_preset = None;
                        dirty_save = trial.is_none();
                    }
                    Err(reason) => last_notice = Some(reason.to_owned()),
                },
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
                EngineCommand::SaveStudioEffect { name, replace } => {
                    match config.save_studio_effect(&name, replace.as_deref()) {
                        Ok(()) => {
                            let verb = if replace.is_some() {
                                "Updated"
                            } else {
                                "Saved"
                            };
                            last_notice = Some(format!("{verb} Studio effect “{}”.", name.trim()));
                            dirty_save = true;
                        }
                        Err(reason) => last_notice = Some(format!("Effect not saved. {reason}")),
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
                    match config.duplicate_studio_effect(&id) {
                        Ok(name) => {
                            last_notice = Some(format!("Added “{name}” to your Studio library."));
                            dirty_save = true;
                        }
                        Err(reason) => last_notice = Some(format!("Effect not copied. {reason}")),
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
                    let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                    wcfg.ui_active = live;
                    if opened {
                        wcfg.force_conflict_scan_gen =
                            wcfg.force_conflict_scan_gen.wrapping_add(1);
                        wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                        cvar.notify_one();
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
                            if let Some(ref active_w) = auto_status.fan_winner {
                                snoozed_fan_rule = Some(active_w.clone());
                            }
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
                            if let Some(ref active_w) = auto_status.fan_winner {
                                snoozed_fan_rule = Some(active_w.clone());
                            }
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
                EngineCommand::SaveCurrentPreset { name, replace } => {
                    match save_profile(&mut config, &name, replace.as_deref()) {
                        Ok(()) => {
                            trial = None;
                            dirty_save = true;
                        }
                        Err(reason) => last_notice = Some(format!("Profile not saved. {reason}")),
                    }
                }
                EngineCommand::DeletePreset(pid) => {
                    match delete_profile(&mut config, &pid) {
                        Ok(()) => dirty_save = true,
                        Err(reason) => last_notice = Some(format!("Profile not deleted. {reason}")),
                    }
                }
                EngineCommand::ImportPresetJson(raw) => match import_preset_json(&raw) {
                    Ok(preset) => {
                        let name = preset.name.clone();
                        match import_profile(&mut config, preset) {
                            Ok(()) => {
                                last_notice = Some(format!("Imported profile \"{name}\""));
                                dirty_save = true;
                            }
                            Err(reason) => {
                                last_notice = Some(format!("Profile import failed. {reason}"))
                            }
                        }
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
                    let min_duty = config.settings.fan_min_duty.min(crate::config::MIN_FAN_DUTY);
                    for pt in &mut points {
                        pt.duty = pt.duty.clamp(min_duty, 100);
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
                    if active_lhm_source != selected_lhm_source {
                        continue;
                    }
                    let min_duty = config.settings.fan_min_duty.min(crate::config::MIN_FAN_DUTY);
                    let mode = match mode {
                        FanChannelMode::Steady { duty } => FanChannelMode::Steady {
                            duty: duty.clamp(min_duty, 100),
                        },
                        other => other,
                    };
                    if mode == FanChannelMode::Auto {
                        config.fan_channels.remove(&channel_id);
                    } else {
                        config.fan_channels.insert(channel_id, mode);
                    }
                    dirty_save = true;
                }
                EngineCommand::SetFanHysteresis(hyst_c) => {
                    config.settings.fan_hysteresis_c = if hyst_c.is_finite() {
                        hyst_c.clamp(0.0, 10.0)
                    } else {
                        0.0
                    };
                    dirty_save = true;
                }
                EngineCommand::SetFanMinDuty(min_duty) => {
                    let clamped = min_duty.min(crate::config::MIN_FAN_DUTY);
                    config.settings.fan_min_duty = clamped;
                    for points in config.fan_curves.values_mut() {
                        for pt in points.iter_mut() {
                            pt.duty = pt.duty.clamp(clamped, 100);
                        }
                    }
                    for mode in config.fan_channels.values_mut() {
                        if let FanChannelMode::Steady { duty } = mode {
                            *duty = (*duty).clamp(clamped, 100);
                        }
                    }
                    {
                        let (lock, cvar) = &*shared_cfg;
                        let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                        if wcfg.fan_min_duty != clamped {
                            wcfg.fan_min_duty = clamped;
                            wcfg.lhm_targets_gen = wcfg.lhm_targets_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                    {
                        let (lock, _) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.fan_min_duty = clamped;
                    }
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
                    match cooling_recorder.start_evicting_oldest(note) {
                        Ok((_, evicted)) => {
                            cooling_dirty = true;
                            if evicted.is_some() {
                                last_notice = Some(
                                    "Cooling recording started (replaced oldest saved recording)."
                                        .to_string(),
                                );
                                push_activity(
                                    &mut activity_log,
                                    "fans",
                                    "Started cooling recording (replaced oldest saved recording)",
                                );
                            } else {
                                last_notice = Some("Cooling recording started.".to_string());
                                push_activity(
                                    &mut activity_log,
                                    "fans",
                                    "Started cooling recording",
                                );
                            }
                        }
                        Err(e) => {
                            last_notice = Some(format!("Could not start recording: {e}"));
                        }
                    }
                }
                EngineCommand::StopCoolingRecording => match cooling_recorder.stop() {
                    Ok(sess) => {
                        cooling_dirty = true;
                        if let Some(err) = cooling_recorder.save_error() {
                            cooling_last_error = Some(err.to_string());
                            last_notice = Some(format!(
                                "Cooling recording stopped ({} samples, in memory only — {err}).",
                                sess.samples.len()
                            ));
                        } else {
                            last_notice = Some(format!(
                                "Saved cooling recording ({} samples).",
                                sess.samples.len()
                            ));
                        }
                    }
                    Err(e) => {
                        last_notice = Some(format!("Could not stop recording: {e}"));
                    }
                },
                EngineCommand::DeleteCoolingSession(id) => {
                    match cooling_recorder.delete_session(&id) {
                        Ok(()) => {
                            cooling_dirty = true;
                            last_notice = Some("Deleted cooling recording.".to_string());
                            push_activity(
                                &mut activity_log,
                                "fans",
                                "Deleted cooling recording",
                            );
                        }
                        Err(e) => {
                            last_notice =
                                Some(format!("Could not delete cooling recording: {e}"));
                        }
                    }
                }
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
                    if backend_setup.is_some() {
                        last_notice = Some("Wait for hardware setup to finish before tuning.".into());
                    } else if fan_tune.as_ref().is_some_and(FanTune::is_running) {
                        // Already running.
                    } else if !hubs_measured && hw_fan_rpms.iter().any(|&(_, rpm)| rpm > 0) {
                        let msg = "Check fan speed readings on every connected USB hub before tuning.";
                        last_notice = Some(msg.into());
                        push_activity(&mut activity_log, "fans", msg);
                    } else {
                        let start_sensors_stale = awaiting_post_resume_sensor
                            || last_sensor_report
                                .is_some_and(|at| cmd_now.duration_since(at) > SENSOR_STALE_AFTER);
                        match build_fan_tune_plan(
                            &config,
                            &sensors,
                            start_sensors_stale,
                            &hw_fan_rpms,
                        ) {
                            Ok((tested, untested, hub_names)) => {
                                tune_enrollment = TuneEnrollment::capture(&config, &sensors);
                                if tune_enrollment.write_failed(&lhm_errors) {
                                    let msg = "Check fan control before tuning. A selected header rejected its last command.";
                                    last_notice = Some(msg.into());
                                    push_activity(&mut activity_log, "fans", msg);
                                    force_ui_publish = true;
                                    continue;
                                }
                                fan_tune_hub_generation = (!hub_names.is_empty()).then_some(hub_generation);
                                fan_tune_hub_names = hub_names;
                                let tune = crate::autotune::FanTune::start_with_source_and_floor(
                                    tested,
                                    untested,
                                    config.settings.temp_source,
                                    config.settings.fan_min_duty,
                                    cmd_now,
                                );
                                fan_tune_arc = Arc::new(tune.status());
                                fan_tune = Some(tune);
                                push_activity(&mut activity_log, "fans", "Fan auto-tune started");
                            }
                            Err(msg) => {
                                last_notice = Some(msg.clone());
                                push_activity(&mut activity_log, "fans", msg);
                            }
                        }
                    }
                }
                EngineCommand::CancelFanTune => {
                    if let Some(tune) = fan_tune.as_mut()
                        && tune.is_running()
                    {
                        tune.cancel("Auto-tune cancelled. Test targets cleared.");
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
                        && apply_tuned_curve(&mut config, trial.as_mut(), tune)
                    {
                        dirty_save = true;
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
                    if settings.temp_source != config.settings.temp_source {
                        fan_hysteresis.reset();
                    }
                    settings.fan_min_duty = settings
                        .fan_min_duty
                        .min(crate::config::MIN_FAN_DUTY);
                    settings.fan_failsafe_duty = settings
                        .fan_failsafe_duty
                        .clamp(crate::config::MIN_FAN_DUTY, 100);
                    settings.fan_hysteresis_c = if settings.fan_hysteresis_c.is_finite() {
                        settings.fan_hysteresis_c.clamp(0.0, 10.0)
                    } else {
                        0.0
                    };
                    for points in config.fan_curves.values_mut() {
                        for pt in points.iter_mut() {
                            pt.duty = pt.duty.clamp(settings.fan_min_duty, 100);
                        }
                    }
                    for mode in config.fan_channels.values_mut() {
                        if let FanChannelMode::Steady { duty } = mode {
                            *duty = (*duty).clamp(settings.fan_min_duty, 100);
                        }
                    }
                    if manage_startup
                        && settings.start_with_windows != config.settings.start_with_windows
                        && let Err(e) = system::set_autostart(settings.start_with_windows)
                    {
                        last_notice = Some(format!("Autostart update failed: {e}"));
                    }
                    let lhm_changed = settings.lhm_url != config.settings.lhm_url
                        || settings.demo_mode != config.settings.demo_mode;
                    if settings.lhm_url != config.settings.lhm_url {
                        switch_fan_assignments(&mut config, &settings.lhm_url);
                    }
                    {
                        let (lock, cvar) = &*shared_cfg;
                        let mut cfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                        selected_lhm_source = cfg.select_lhm_source(&settings.lhm_url);
                        cfg.demo_mode = settings.demo_mode;
                        cfg.temp_source = settings.temp_source;
                        let min_changed = cfg.fan_min_duty != settings.fan_min_duty;
                        cfg.fan_min_duty = settings.fan_min_duty;
                        cfg.fan_failsafe_duty = settings.fan_failsafe_duty;
                        if lhm_changed {
                            cfg.lhm_reset_gen = cfg.lhm_reset_gen.wrapping_add(1);
                            cvar.notify_one();
                        } else if min_changed {
                            cfg.lhm_targets_gen = cfg.lhm_targets_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                    {
                        let (lock, _) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.fan_min_duty = settings.fan_min_duty;
                    }
                    config.settings = settings;
                    if manage_startup {
                        config.settings.start_with_windows = system::is_autostart_enabled();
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
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.openrgb_enabled = config.settings.openrgb_enabled;
                        hw.openrgb_host = config.settings.openrgb_host.clone();
                        hw.openrgb_port = config.settings.openrgb_port;
                        hw.openrgb_cfg_gen = hw.openrgb_cfg_gen.wrapping_add(1);
                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                        cvar.notify_one();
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
                            chapters_dark: config.settings.design == DesignId::Chapters
                                && config.appearance.chapters_dark,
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
                        if look.design == DesignId::Chapters {
                            config.appearance.chapters_dark = look.chapters_dark;
                        }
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
                    if !manage_startup {
                        last_notice =
                        Some("Starting at sign-in is unavailable in preview mode.".into());
                        continue;
                    }
                    match system::set_autostart(enabled) {
                        Ok(()) => {
                            config.settings.start_with_windows = system::is_autostart_enabled();
                            last_notice = Some(if enabled {
                                "Airglow will start when you sign in.".to_string()
                            } else {
                                "Airglow will no longer start at sign-in.".to_string()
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
                EngineCommand::UsbController(action) => {
                    if let Some(message) = usb_service.command(action) {
                        last_notice = Some(message.into());
                    }
                    force_ui_publish = true;
                }
                EngineCommand::LightingSetup(action) => {
                    let allowed = !system_suspended && !system_shutting_down && !hw_worker_dead_notified
                        && backend_setup.is_none() && trial.is_none();
                    let outcome = if matches!(action, lighting_setup::Action::StopCheck) {
                        Ok(lighting_setup::Effect::Stop)
                    } else if !allowed {
                        Err("Finish the current trial or hardware operation first.".to_owned())
                    } else {
                        lighting_setup::apply(action, &mut config, &led_setup, &hid_specs, &openrgb_meta, cmd_now)
                    };
                    match outcome {
                        Ok(lighting_setup::Effect::Resize(request)) => {
                            let (lock, cvar) = &*hw_desired;
                            let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                            if hw.resize.is_some() || hw_worker.is_none() || hardware_output_disabled()
                                || hw.shutdown || !hw.openrgb_enabled || hw.led_paused
                            {
                                last_notice = Some("The managed lighting service is unavailable. Rescan first.".into());
                            } else {
                                led_check = None;
                                Arc::make_mut(&mut led_setup).change = Change::Applying {
                                    id: request.controller.zone_id(request.zone_index),
                                    count: request.led_count,
                                };
                                led_ticket = led_ticket.wrapping_add(1);
                                hw.resize = Some(channel_worker::Submission::from_request(led_ticket, *request, &hw));
                                cvar.notify_one();
                            }
                        }
                        Ok(lighting_setup::Effect::Updated(message)) => {
                            // A late probe must not undo the user's newer choice to
                            // leave a channel unused or restore a single sibling.
                            explicit_rediscover_pending = None;
                            led_check = None;
                            identify_target = None;
                            zones_dirty = true;
                            zone_meta_gen = zone_meta_gen.wrapping_add(1);
                            led_setup = Arc::new(Inventory::build(&config, &hid_specs, &openrgb_meta,
                                led_setup.bridge, led_setup.change.clone(), preview_mode()));
                            last_notice = Some(message.into());
                            dirty_save = true;
                            maybe_config_changed = true;
                        }
                        Ok(lighting_setup::Effect::Check(check)) => {
                            if !effective_scene_arc.on || effective_scene_arc.brightness == 0 {
                                last_notice = Some("Turn on lighting before testing a channel.".into());
                            } else {
                                led_check = Some(Arc::new(check));
                                identify_target = None;
                            }
                        }
                        Ok(lighting_setup::Effect::Stop) => led_check = None,
                        Err(message) => last_notice = Some(message),
                    }
                    force_ui_publish = true;
                    force_render = true;
                }
                EngineCommand::IdentifyZone(zid) => {
                    led_check = None;
                    identify_target =
                        Some((zid, Instant::now() + Duration::from_secs_f32(IDENTIFY_SECS)));
                }
                EngineCommand::UpdateZone(mut updated) => {
                    if let Some(slot) = config.zones.iter_mut().find(|z| z.id == updated.id) {
                        updated.layout.normalize();
                        if config.accessories.get(&updated.id).is_some_and(|v| !v.matches(&updated)) {
                            config.accessories.remove(&updated.id);
                        }
                        *slot = updated;
                        zones_dirty = true;
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        dirty_save = true;
                    }
                }
                EngineCommand::EditLayout(edit) => {
                    let single = match &edit {
                        geometry::LayoutEdit::Adjust { zone_id, .. } => {
                            config.zones.iter().position(|z| &z.id == zone_id)
                        }
                        _ => None,
                    };
                    if config.edit_layout(edit) {
                        // Spatial changes never alter device routes or LED counts.
                        // Reuse the frame buffers, just as a drag on the canvas does.
                        if !zones_dirty && cached_geoms.len() == config.zones.len() {
                            if let Some(i) = single {
                                let zone = &config.zones[i];
                                cached_geoms[i] = ZoneGeometry::from_accessory(zone, config.accessories.get(&zone.id));
                            } else {
                                for (geom, z) in cached_geoms.iter_mut().zip(&config.zones) {
                                    *geom = ZoneGeometry::from_accessory(z, config.accessories.get(&z.id));
                                }
                            }
                            zone_layout_moved = true;
                        } else {
                            zones_dirty = true;
                        }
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
                        let cx = if x.is_finite() { x.clamp(0.0, CANVAS_W) } else { ox };
                        let cy = if y.is_finite() { y.clamp(0.0, CANVAS_H) } else { oy };
                        if (cx - ox).abs() > f32::EPSILON || (cy - oy).abs() > f32::EPSILON {
                            z.layout.set_center(cx, cy);
                            if !zones_dirty && idx < cached_geoms.len() {
                                // Rebuild just this zone so a dragged layout matches a fresh load exactly.
                                cached_geoms[idx] = ZoneGeometry::from_accessory(z, config.accessories.get(&z.id));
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
                EngineCommand::RediscoverZones => {
                    if led_setup.change.pending() {
                        last_notice = Some("Wait for OpenRGB to finish the current change.".into());
                        force_ui_publish = true;
                        continue;
                    }
                    usb_service.clear();
                    if config.clear_dismissed_zone_ids() {
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        dirty_save = trial.is_none();
                    }
                    if let Some(change) = apply_discovered_hardware_zones(
                        &mut config.zones,
                        &hid_specs,
                        &openrgb_meta,
                        &config.dismissed_zone_ids,
                        true,
                    ) {
                        config.place_discovered(change.added_count, change.replaced_samples, &openrgb_meta);
                        if change.replaced_samples {
                            config
                                .scene
                                .zone_overrides
                                .retain(|zid, _| config.zones.iter().any(|z| z.id == *zid));
                        }
                        zones_dirty = true;
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        pending_crossfade = Some(cmd_now);
                        dirty_save = trial.is_none();
                        let msg = if change.replaced_samples {
                            format!(
                                "Discovered {} hardware lighting zone(s).",
                                change.total_count
                            )
                        } else {
                            format!(
                                "Added {} newly discovered hardware lighting zone(s).",
                                change.added_count
                            )
                        };
                        last_notice = Some(msg.clone());
                        push_activity(&mut activity_log, "hardware", msg);
                    } else if hid_specs.iter().any(|s| s.online) || !openrgb_meta.is_empty() {
                        last_notice = Some(
                            "All detected hardware zones are already configured.".to_string(),
                        );
                    } else {
                        last_notice =
                            Some("Scanning for connected lighting hardware…".to_string());
                    }
                    let target_rescan_gen = {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                        let g = hw.rescan_gen;
                        cvar.notify_one();
                        Some(g)
                    };
                    explicit_rediscover_pending =
                        target_rescan_gen.filter(|_| hw_worker.is_some());
                }
                EngineCommand::RemoveZone(zid) => {
                    if let Some(pos) = config.zones.iter().position(|z| z.id == zid) {
                        let removed = match lighting_setup::remove_zone(
                            &mut config, pos, &hid_specs, &openrgb_meta, &led_setup.change,
                        ) {
                            Ok(removed) => removed,
                            Err(reason) => {
                                last_notice = Some(reason);
                                force_ui_publish = true;
                                continue;
                            }
                        };
                        led_check = None;
                        explicit_rediscover_pending = None;
                        zone_effect_elapsed.remove(&removed.id);
                        zone_effect_kinds.remove(&removed.id);
                        if identify_target
                            .as_ref()
                            .is_some_and(|(id, _)| id == &removed.id)
                        {
                            identify_target = None;
                        }
                        zones_dirty = true;
                        zone_meta_gen = zone_meta_gen.wrapping_add(1);
                        pending_crossfade = Some(cmd_now);
                        dirty_save = trial.is_none();
                        let msg = format!("Removed zone \"{}\".", removed.name);
                        last_notice = Some(msg.clone());
                        push_activity(&mut activity_log, "hardware", msg);
                    }
                }
                EngineCommand::AddAutomation(rule) => match config.add_automation(rule) {
                    Ok(()) => {
                        snoozed_light_rule = None;
                        snoozed_fan_rule = None;
                        dirty_save = true;
                        last_notice = Some(if config.automations_paused {
                            "Rule added. Resume rules to run it.".to_owned()
                        } else {
                            "Rule added at the end of the priority list.".to_owned()
                        });
                    }
                    Err(reason) => last_notice = Some(format!("Rule not added. {reason}")),
                },
                EngineCommand::UpdateAutomation(mut updated) => {
                    if let automations::Trigger::AppRunning { exe } = &mut updated.trigger {
                        let norm = automations::normalize_exe_name(exe);
                        if !norm.is_empty() {
                            *exe = norm;
                        }
                    }
                    snoozed_light_rule = None;
                    snoozed_fan_rule = None;
                    if let Some(slot) = config.automations.iter_mut().find(|r| r.id == updated.id) {
                        *slot = updated;
                        dirty_save = true;
                    }
                }
                EngineCommand::ToggleAutomation(id) => {
                    snoozed_light_rule = None;
                    snoozed_fan_rule = None;
                    if let Some(r) = config.automations.iter_mut().find(|r| r.id == id) {
                        r.enabled = !r.enabled;
                        dirty_save = true;
                    }
                }
                EngineCommand::DeleteAutomation(id) => {
                    if snoozed_light_rule.as_deref() == Some(id.as_str()) {
                        snoozed_light_rule = None;
                    }
                    if snoozed_fan_rule.as_deref() == Some(id.as_str()) {
                        snoozed_fan_rule = None;
                    }
                    config.automations.retain(|r| r.id != id);
                    dirty_save = true;
                }
                EngineCommand::MoveAutomation { id, up } => {
                    snoozed_light_rule = None;
                    snoozed_fan_rule = None;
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
                    snoozed_light_rule = None;
                    snoozed_fan_rule = None;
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
                EngineCommand::ImportPythonSettings | EngineCommand::ImportRigBundle(_) => {
                    if led_setup.change.pending() {
                        last_notice = Some("Wait for the OpenRGB change to finish before importing settings.".into());
                        force_ui_publish = true;
                        continue;
                    }
                    let legacy_dir;
                    let source = if let EngineCommand::ImportRigBundle(ref path) = cmd {
                        SettingsImport::Rig(path)
                    } else {
                        legacy_dir = migrate::default_python_airglow_dir();
                        let Some(dir) = legacy_dir.as_deref().filter(|dir| dir.is_dir()) else {
                            last_notice = Some(
                                "No Python Airglow folder found in %APPDATA%\\Airglow.".into(),
                            );
                            continue;
                        };
                        SettingsImport::Python(dir)
                    };
                    let legacy = matches!(source, SettingsImport::Python(_));
                    let (imported, message) = match import_settings(
                        source,
                        &mut config_writer,
                        &config,
                        trial.as_ref(),
                        manage_startup,
                    ) {
                        Ok(result) => result,
                        Err(e) => {
                            let label = if legacy { "Airglow 1.x" } else { "Rig backup" };
                            let error = format!("{label} import failed. {e:#}");
                            push_activity(&mut activity_log, "error", error.clone());
                            last_notice = Some(error);
                            continue;
                        }
                    };

                    // The recovery bundle and new config are now durable. Only now let
                    // the engine and its worker threads adopt the imported hardware state.
                    let rescan = imported.settings.openrgb_enabled
                        != config.settings.openrgb_enabled
                        || imported.settings.openrgb_host != config.settings.openrgb_host
                        || imported.settings.openrgb_port != config.settings.openrgb_port;
                    if imported.settings.temp_source != config.settings.temp_source {
                        fan_hysteresis.reset();
                    }
                    config = imported;
                    explicit_rediscover_pending = None;
                    led_check = None;
                    identify_target = None;
                    led_setup = Arc::new(Inventory::build(
                        &config, &hid_specs, &openrgb_meta, led_setup.bridge, Change::Idle, preview_mode(),
                    ));
                    trial = None;
                    snoozed_light_rule = None;
                    snoozed_fan_rule = None;
                    zones_dirty = true;
                    zone_meta_gen = zone_meta_gen.wrapping_add(1);
                    autosave_suppressed = false;
                    loaded_from_corrupt = false;
                    dirty_save = false;
                    last_save = Instant::now();
                    pending_crossfade = Some(cmd_now);
                    if legacy {
                        lhm_auth = migrate::load_lhm_auth_header_from(config_writer.store().dir());
                    }
                    {
                        let (lock, cvar) = &*shared_cfg;
                        let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                        selected_lhm_source = wcfg.select_lhm_source(&config.settings.lhm_url);
                        wcfg.demo_mode = config.settings.demo_mode;
                        wcfg.temp_source = config.settings.temp_source;
                        wcfg.fan_min_duty = config.settings.fan_min_duty;
                        wcfg.fan_failsafe_duty = config.settings.fan_failsafe_duty;
                        if legacy {
                            wcfg.lhm_auth = lhm_auth.clone();
                            wcfg.lhm_reset_gen = wcfg.lhm_reset_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                    {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.fan_min_duty = config.settings.fan_min_duty;
                        if rescan {
                            hw.openrgb_enabled = config.settings.openrgb_enabled;
                            hw.openrgb_host = config.settings.openrgb_host.clone();
                            hw.openrgb_port = config.settings.openrgb_port;
                            hw.openrgb_cfg_gen = hw.openrgb_cfg_gen.wrapping_add(1);
                            hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                            cvar.notify_one();
                        }
                    }
                    last_notice = Some(format!(
                        "{message} Previous rig saved in {}.",
                        system::RIG_RECOVERY_FILE
                    ));
                    push_activity(
                        &mut activity_log,
                        "system",
                        if legacy {
                            "Imported Airglow 1.x settings"
                        } else {
                            "Restored rig backup"
                        },
                    );
                }
                EngineCommand::ExportDiagnostics => {
                    let awake =
                        !system_suspended && !system_shutting_down && !awaiting_post_resume_sensor;
                    let sensor_current = awake
                        && !sensor_worker_dead_notified
                        && active_lhm_source == selected_lhm_source
                        && last_sensor_report.is_some_and(|at| {
                            cmd_now.saturating_duration_since(at) <= SENSOR_STALE_AFTER
                        });
                    // Verify the generation of the cached USB readings without polling the hub.
                    let rpm_current = awake
                        && !hw_worker_dead_notified
                        && last_seen_rpm_gen.is_some()
                        && hw_status.try_lock().is_ok_and(|st| {
                            live_rpm_generation(st.rpm_gen, st.rpm_polled_at, cmd_now)
                                == last_seen_rpm_gen
                        });
                    let summary = DiagnosticSnapshot {
                        config: &config,
                        sensors: &sensors,
                        sensor_current,
                        hid_devices: &hid_devices,
                        hid_specs: &hid_specs,
                        openrgb: &openrgb_status,
                        sdk: &openrgb_meta,
                        usb_rpms: if rpm_current { &hw_fan_rpms } else { &[] },
                    }
                    .summary(
                        DiagnosticPlatform::current(),
                        DiagnosticStatus {
                            conflicts: &conflicts,
                            safety_override_reason: safety_override_reason_str,
                            lhm_auth_configured: lhm_auth.is_some(),
                            lhm_error: lhm_last_error.is_some(),
                            screen_error: screen_last_error.is_some(),
                            audio_error: audio_last_error.is_some(),
                            cooling_error: cooling_last_error.is_some(),
                            update_error: update_last_error.is_some(),
                        },
                    );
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
                EngineCommand::ExportRigBundle => {
                    // Tests and preview sessions write only to their own profile.
                    let result = if cfg!(test) || preview_mode() {
                        system::export_rig_bundle_to_dir(&config, config_writer.store().dir())
                    } else {
                        system::export_rig_bundle(&config)
                    };
                    match result {
                        Ok(path) => {
                            last_notice =
                                Some(format!("Exported rig backup to {}", path.display()));
                            push_activity(&mut activity_log, "system", "Exported rig backup");
                        }
                        Err(e) => {
                            last_notice = Some(format!("Rig backup export failed: {e}"));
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
                EngineCommand::ApplyStagedUpdateAndRestart if backend_setup.is_some() => {
                    last_notice = Some("Wait for hardware setup to finish before restarting Airglow.".into());
                    force_ui_publish = true;
                }
                EngineCommand::CheckForUpdates
                | EngineCommand::DownloadAndStageUpdate
                | EngineCommand::ApplyStagedUpdateAndRestart
                    if update_mode(config.settings.demo_mode, isolated_updates)
                        == UpdateMode::Disabled =>
                {
                    last_notice = Some("Updates are disabled in demo and preview sessions.".into());
                }
                EngineCommand::DownloadAndStageUpdate
                | EngineCommand::ApplyStagedUpdateAndRestart
                    if update_mode(config.settings.demo_mode, isolated_updates)
                        == UpdateMode::ReleasePage =>
                {
                    // Stale UI actions must not stage, save a restart profile
                    // or launch a swapper on a package-managed installation.
                    last_notice =
                        Some("Open GitHub Releases to update your Airglow package.".into());
                }
                EngineCommand::CheckForUpdates => {
                    if update_status.can_check_or_change_channel() {
                        last_auto_update_check = Some(cmd_now);
                        update_last_error = None;
                        update_status = UpdateStatus::Checking;
                        spawn_update_check(config.update_channel, update_tx.clone());
                    }
                }
                EngineCommand::DownloadAndStageUpdate => {
                    update_last_error = None;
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
                    update_last_error = None;
                    if let UpdateStatus::ReadyToRestart { staged_exe, .. } = update_status.clone() {
                        // Restore any unkept trial before saving so restarting never persists a preview.
                        let reverted_trial = revert_active_trial_for_exit(&mut config, &mut trial);
                        if reverted_trial {
                            pending_crossfade = Some(cmd_now);
                        }
                        if let Err(error) = save_before_update_restart(
                            &mut config_writer,
                            &config,
                            &mut dirty_save,
                            autosave_suppressed,
                        ) {
                            let msg = format!(
                                "Restart paused. Airglow couldn't save your settings. Check disk space and folder permissions, then try Restart to update again. {error:#}"
                            );
                            update_last_error = Some(msg.clone());
                            push_activity(&mut activity_log, "error", msg);
                            // Keep ReadyToRestart and the staged file intact for a retry.
                            force_ui_publish = true;
                            continue;
                        }
                        match updates::apply_staged_update_and_restart(&staged_exe) {
                            Ok(()) => {
                                last_notice = Some("Restarting to apply update…".to_string());
                                update_status = UpdateStatus::Restarting;
                                force_ui_publish = true;
                            }
                            Err(e) => {
                                let msg = format!("Could not launch updater: {e}");
                                update_status = UpdateStatus::Error(msg.clone());
                                last_notice = Some(msg);
                            }
                        }
                    }
                }
                EngineCommand::DismissUpdateError => {
                    apply_dismiss_update_error(&mut update_last_error, &mut update_status);
                }
                EngineCommand::SetUpdateChannel(channel) => {
                    if change_update_channel(
                        &mut config.update_channel,
                        &mut update_status,
                        channel,
                    ) {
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
                EngineCommand::SetConflictWarningHidden { name, hidden } => {
                    if config.set_conflict_warning_hidden(&name, hidden) {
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
                    if config.add_overview_tile(kind).is_some() {
                        last_notice = Some(format!("Added \"{label}\" tile to Overview."));
                        dirty_save = true;
                    } else {
                        last_notice = Some(crate::config::OverviewWorkspace::tile_limit_message());
                    }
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
                    if config
                        .create_workspace(&name, template_id.as_deref())
                        .is_some()
                    {
                        last_notice = Some(format!(
                            "Created workspace \"{}\".",
                            config.active_workspace().name
                        ));
                        dirty_save = true;
                    } else {
                        last_notice = Some(AppConfig::workspace_limit_message());
                    }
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
                EngineCommand::PrepareBackendSetup { lifetime, ready } => {
                    if lifetime.upgrade().is_none() {
                        continue;
                    }
                    if matches!(update_status, UpdateStatus::Restarting) {
                        let _ = ready.send(Err("Run hardware setup after Airglow restarts.".into()));
                    } else if led_setup.change.pending() {
                        let _ = ready.send(Err("Wait for the LED count change to finish before running hardware setup.".into()));
                    } else if system_shutting_down || system_suspended || backend_setup.is_some()
                        || sensor_worker.as_ref().is_none_or(|worker| worker.is_finished())
                    {
                        let _ = ready.send(Err("Hardware setup is unavailable while cooling is paused.".into()));
                    } else if fan_tune.as_ref().is_some_and(FanTune::is_running) {
                        let _ = ready.send(Err("Stop fan auto-tune before changing hardware setup.".into()));
                    } else if !usb_service.prepare_setup() {
                        let _ = ready.send(Err("USB controls are stopping. Wait for them to close, then retry hardware setup.".into()));
                    } else {
                        let (lock, cvar) = &*shared_cfg;
                        let mut cfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                        cfg.backend_setup = Some(ready);
                        cfg.lhm_release_gen = cfg.lhm_release_gen.wrapping_add(1);
                        backend_setup = Some(lifetime);
                        cvar.notify_one();
                    }
                }
                EngineCommand::RescanHardware => {
                    usb_service.clear();
                    lhm_auth = migrate::load_lhm_auth_header_from(config_writer.store().dir());
                    {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.rescan_gen = hw.rescan_gen.wrapping_add(1);
                        cvar.notify_one();
                    }
                    {
                        let (slock, scvar) = &*shared_cfg;
                        let mut wcfg = slock.lock().unwrap_or_else(|p| p.into_inner());
                        wcfg.lhm_auth = lhm_auth.clone();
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
                            if let Some(ref active_w) = auto_status.fan_winner {
                                snoozed_fan_rule = Some(active_w.clone());
                            }
                            config.active_curve = preset.fan_curve;
                        }
                        config.active_preset = Some(preset.id);
                        push_activity(
                            &mut activity_log,
                            "ipc",
                            format!("IPC applied profile \"{pname}\""),
                        );
                        dirty_save = true;
                        publish_ipc_snapshot_now(
                            &config,
                            &mut config_arc,
                            &mut config_gen,
                            &raw_auto_status,
                            &mut snoozed_light_rule,
                            &mut snoozed_fan_rule,
                            &mut auto_status,
                            workstation_locked,
                            system_suspended_lights_off,
                            &ipc_state,
                            &trial,
                            &mut effective_scene_arc,
                            &mut effective_curve,
                            &mut effective_cache_valid,
                            &watch_tx,
                        );
                        let _ = reply.send(IpcCommandReply::PresetApplied {
                            active_preset: pname,
                        });
                    } else {
                        let presets = config.presets.iter().map(|p| p.name.clone()).collect();
                        let _ = reply.send(IpcCommandReply::PresetNotFound {
                            query: name,
                            presets,
                        });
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
                    publish_ipc_snapshot_now(
                        &config,
                        &mut config_arc,
                        &mut config_gen,
                        &raw_auto_status,
                        &mut snoozed_light_rule,
                        &mut snoozed_fan_rule,
                        &mut auto_status,
                        workstation_locked,
                        system_suspended_lights_off,
                        &ipc_state,
                        &trial,
                        &mut effective_scene_arc,
                        &mut effective_curve,
                        &mut effective_cache_valid,
                        &watch_tx,
                    );
                    let _ = reply.send(IpcCommandReply::PaletteApplied {
                        mode: ipc_state.mode,
                        primary: palette.primary,
                        secondary: palette.secondary,
                        brightness: effective_brightness,
                    });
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
                    publish_ipc_snapshot_now(
                        &config,
                        &mut config_arc,
                        &mut config_gen,
                        &raw_auto_status,
                        &mut snoozed_light_rule,
                        &mut snoozed_fan_rule,
                        &mut auto_status,
                        workstation_locked,
                        system_suspended_lights_off,
                        &ipc_state,
                        &trial,
                        &mut effective_scene_arc,
                        &mut effective_curve,
                        &mut effective_cache_valid,
                        &watch_tx,
                    );
                    let _ = reply.send(IpcCommandReply::ModeApplied {
                        mode,
                        active_preset,
                    });
                }
                EngineCommand::SystemSuspend => {
                    usb_service.clear();
                    system_suspended = true;
                    if let Some(tune) = fan_tune.as_mut()
                        && tune.is_running()
                    {
                        tune.cancel("System suspended — fan auto-tune cancelled.");
                        fan_tune_arc = Arc::new(tune.status());
                        push_activity(
                            &mut activity_log,
                            "fans",
                            "System suspended — fan auto-tune cancelled",
                        );
                    }
                    let release_gen = {
                        let (slock, scvar) = &*shared_cfg;
                        let mut wcfg = slock.lock().unwrap_or_else(|p| p.into_inner());
                        wcfg.park_fans(FanPower::Suspended);
                        scvar.notify_one();
                        wcfg.lhm_release_gen
                    };
                    // Set this before waking the USB worker. Repeated suspend
                    // requests share the same LHM release, including a refusal.
                    let suspend_ack_gen = {
                        let mut st = suspend_sync.0.lock().unwrap_or_else(|p| p.into_inner());
                        if std::mem::take(&mut lhm_handover_needed) {
                            st.required_lhm_release = release_gen;
                        }
                        st.requested_gen
                    };
                    let lights_off = config.settings.lights_off_on_sleep;
                    if lights_off {
                        system_suspended_lights_off = true;
                        pending_crossfade = None;
                        crossfader.started_at = None;
                        force_render = true;
                    }
                    force_ui_publish = true;
                    let mut delegated_to_hw = false;
                    if hw_worker.is_some() {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.park_fans(FanPower::Suspended, lights_off, suspend_ack_gen);
                        cvar.notify_one();
                        delegated_to_hw = true;
                    }
                    if !delegated_to_hw && suspend_ack_gen > 0 {
                        let (slock, scvar) = &*suspend_sync;
                        let mut st = slock.lock().unwrap_or_else(|p| p.into_inner());
                        // No USB worker was started, so no USB hub was ever driven.
                        st.finish_usb(suspend_ack_gen, true);
                        scvar.notify_all();
                    }
                    push_activity(
                        &mut activity_log,
                        "system",
                        if lights_off {
                            "System suspending — requested fan handover and lights off"
                        } else {
                            "System suspending — requested fan handover"
                        },
                    );
                }
                EngineCommand::SystemResume => {
                    usb_service.clear();
                    // A queued wake must never undo a terminal shutdown handover.
                    if system_shutting_down {
                        continue;
                    }
                    system_suspended = false;
                    system_suspended_lights_off = false;
                    awaiting_post_resume_sensor = true;
                    while sensor_rx.try_recv().is_ok() {}
                    force_render = true;
                    force_ui_publish = true;
                    last_hw_colors.clear();
                    if last_sensor_report.is_some() {
                        last_sensor_report = Some(cmd_now);
                    }
                    {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.resume_fans();
                        cvar.notify_one();
                    }
                    {
                        let (slock, scvar) = &*shared_cfg;
                        let mut wcfg = slock.lock().unwrap_or_else(|p| p.into_inner());
                        selected_resume_gen = wcfg.resume_fans();
                        scvar.notify_one();
                    }
                    push_activity(
                        &mut activity_log,
                        "system",
                        "System resumed — reinitializing hardware",
                    );
                }
                EngineCommand::SystemShutdown => {
                    usb_service.clear();
                    system_shutting_down = true;
                    system_suspended_lights_off = true;
                    pending_crossfade = None;
                    crossfader.started_at = None;
                    force_render = true;
                    force_ui_publish = true;
                    if cooling_recorder.is_recording() {
                        let _ = cooling_recorder.stop();
                        cooling_dirty = true;
                    }
                    {
                        let (slock, scvar) = &*shared_cfg;
                        let mut wcfg = slock.lock().unwrap_or_else(|p| p.into_inner());
                        wcfg.park_fans(FanPower::ShuttingDown);
                        scvar.notify_one();
                    }
                    {
                        let (lock, cvar) = &*hw_desired;
                        let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                        hw.park_fans(FanPower::ShuttingDown, true, 0);
                        cvar.notify_one();
                    }
                    let _ = revert_active_trial_for_exit(&mut config, &mut trial);
                    let background_ok = config_writer.flush().is_ok();
                    if (dirty_save || !background_ok)
                        && !autosave_suppressed
                        && save_config_sync_with_notice(
                            &mut config_writer,
                            &config,
                            &mut last_notice,
                            &mut activity_log,
                        )
                    {
                        dirty_save = false;
                        last_save = cmd_now;
                    }
                    push_activity(
                        &mut activity_log,
                        "system",
                        "System shutting down — requested fan handover and lights off",
                    );
                }
            }
            if !is_background_cmd && dirty_save {
                autosave_suppressed = false;
            }
        }

        if shutdown {
            // Start handover before waiting for IPC, the capture workers or disk.
            {
                let (lock, cvar) = &*shared_cfg;
                let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                wcfg.stop = true;
                cvar.notify_one();
            }
            {
                let (lock, cvar) = &*hw_desired;
                let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                hw.shutdown = true;
                cvar.notify_one();
            }
            // Drain any pending IPC commands that arrived concurrently with Shutdown before
            // tearing down the IPC listener so no IPC worker waits on an unanswered reply channel.
            while let Some(cmd) = queued_cmds.pop_front().or_else(|| cmd_rx.try_recv().ok()) {
                match cmd {
                    EngineCommand::IpcApplyPreset { name, reply } => {
                        if let Some(preset) = ipc::match_preset(&config.presets, &name).cloned() {
                            trial = None;
                            ipc_state.clear_overrides();
                            let pname = preset.name.clone();
                            apply_preset_to_scene(&mut config.scene, &preset);
                            if config.fan_curves.contains_key(&preset.fan_curve) {
                                config.active_curve = preset.fan_curve;
                            }
                            config.active_preset = Some(preset.id);
                            dirty_save = true;
                            let _ = reply.send(IpcCommandReply::PresetApplied {
                                active_preset: pname,
                            });
                        } else {
                            let presets = config.presets.iter().map(|p| p.name.clone()).collect();
                            let _ = reply.send(IpcCommandReply::PresetNotFound {
                                query: name,
                                presets,
                            });
                        }
                    }
                    EngineCommand::IpcApplyPalette { palette, reply } => {
                        ipc_state.mode = IpcLightingMode::Ambient;
                        ipc_state.palette_override = Some(palette);
                        let effective_brightness =
                            palette.brightness.unwrap_or(config.scene.brightness);
                        let _ = reply.send(IpcCommandReply::PaletteApplied {
                            mode: ipc_state.mode,
                            primary: palette.primary,
                            secondary: palette.secondary,
                            brightness: effective_brightness,
                        });
                    }
                    EngineCommand::IpcSetMode { mode, reply } => {
                        ipc_state.mode = mode;
                        if mode == IpcLightingMode::Normal {
                            ipc_state.palette_override = None;
                        }
                        let active_preset = ipc::active_preset_display_name(
                            config.active_preset.as_deref(),
                            &config.presets,
                        );
                        let _ = reply.send(IpcCommandReply::ModeApplied {
                            mode,
                            active_preset,
                        });
                    }
                    _ => {}
                }
            }
            if let Some(mut handle) = ipc_handle.take() {
                handle.shutdown();
            }
            audio_analyzer.stop();
            screen_sampler.set_active(false);
            aux_screen_samplers.clear();
            if cooling_recorder.is_recording() {
                let _ = cooling_recorder.stop();
            }
            let _ = revert_active_trial_for_exit(&mut config, &mut trial);
            // Finish any background write first; if it failed, or a change is still unsaved,
            // write the current config synchronously before exiting.
            let background_ok = config_writer.flush().is_ok();
            if (dirty_save || !background_ok) && !autosave_suppressed {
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
        if should_auto_check_updates(
            config.auto_check_updates
                && update_mode(config.settings.demo_mode, isolated_updates) != UpdateMode::Disabled,
            &update_status,
            uptime,
            last_auto_update_check,
            now,
        ) {
            last_auto_update_check = Some(now);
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
        if release_warning.load(Ordering::Acquire) && release_warning.swap(false, Ordering::AcqRel)
        {
            let warning = "The sensor server did not confirm automatic fan control. Check fan control on that system.";
            last_notice = Some(warning.into());
            push_activity(&mut activity_log, "safety", warning);
            force_ui_publish = true;
        }
        let source_changed = active_lhm_source != selected_lhm_source;
        if source_changed {
            active_lhm_source = selected_lhm_source;
            seen_lhm_live = false;
            seen_native_live = false;
            last_sensor_report = None;
            sensors = Arc::new(SensorSnapshot::default());
            safety_override_reason_str = None;
            lhm_last_error = None;
            lhm_errors.clear();
            fan_hysteresis.reset();
            lhm_computed_once = false;
            fan_rpms_computed_once = false;
            force_ui_publish = true;
            if let Some(tune) = fan_tune.as_mut()
                && tune.is_running()
            {
                tune.cancel("Sensor source changed. Fan auto-tune cancelled.");
                fan_tune_arc = Arc::new(tune.status());
            }
        }
        let mut reports = sensor_rx
            .try_iter()
            .filter(|r| {
                r.lhm_source_gen == selected_lhm_source
                    && r.resume_gen == selected_resume_gen
                    && !system_suspended && !system_shutting_down
                    && sensor_report_is_fresh(r.sampled_at, now)
            });
        loop {
            let report = reports.next();
            let first_live = !seen_lhm_live
                && !seen_native_live
                && report.as_ref().is_some_and(|r| r.sensors.has_live_sensors());
            // Reset immediately, even while the new address is unreachable. The first
            // live sample must also replace any simulated history from this source.
            if (source_changed && !got_sensor_tick) || first_live {
                cpu_temp_hist.clear();
                gpu_temp_hist.clear();
                ssd_temp_hist.clear();
                net_down_hist.clear();
                cpu_power_hist.clear();
                gpu_power_hist.clear();
                total_power_hist.clear();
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
            let Some(report) = report else { break };
            seen_lhm_live |= report.sensors.lhm_connected;
            seen_native_live |= report.sensors.has_native_sensors();
            if !report.sensors.is_cached_fallback {
                // Include time spent sending commands and waiting in the
                // worker queue in the age of both HTTP and native readings.
                last_sensor_report = Some(report.sampled_at);
                awaiting_post_resume_sensor = false;
            }
            safety_override_reason_str = report.thermal_reason;
            sensors = report.sensors;
            if let Some(exes) = report.exes {
                if watched_exes_lower.is_empty() {
                    running_exes.clear();
                } else {
                    running_exes = exes;
                }
            } else if watched_exes_lower.is_empty() && !running_exes.is_empty() {
                running_exes.clear();
            }
            if let Some(new_conflicts) = report.conflicts
                && new_conflicts != *conflicts_arc
            {
                conflicts = new_conflicts;
                conflicts_arc = Arc::new(conflicts.clone());
            }
            lhm_errors = report.lhm_errors;
            lhm_last_error = report.lhm_last_error;
            got_sensor_tick = true;

            // Never mix demo history into a source that has reported real sensors.
            if (!seen_lhm_live && !seen_native_live)
                || sensors.lhm_connected
                || sensors.has_native_sensors()
            {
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
                if let Some(load) = sensors.gpu_load_reading() {
                    push_ring(&mut gpu_load_hist, load);
                }
                if let Some(t) = sensors.gpu_hotspot {
                    push_ring(&mut gpu_hotspot_hist, t);
                }
                load_dirty = true;
                if let Some(total_w) = sensors.total_power_w {
                    power_peak_w = power_peak_w.max(total_w);
                    push_ring(&mut total_power_hist, total_w);
                    let cost = (total_w / 1000.0) * config.settings.energy_price_eur_kwh;
                    push_ring(&mut cost_hist, cost);
                    cost_dirty = true;
                }
            }
        }
        if got_sensor_tick || source_changed {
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
                total_power_history_arc = Arc::new(total_power_hist.iter().copied().collect());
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

        // Detect unexpectedly terminated worker threads so status never masquerades as online.
        if !system_shutting_down
            && sensor_worker.as_ref().is_some_and(|h| h.is_finished())
        {
            if sensors.online || sensors.lhm_connected {
                let mut dead_snap = (*sensors).clone();
                dead_snap.online = false;
                dead_snap.lhm_connected = false;
                dead_snap.is_cached_fallback = false;
                sensors = Arc::new(dead_snap);
                sensors_arc = Arc::clone(&sensors);
                force_ui_publish = true;
            }
            if !sensor_worker_dead_notified {
                sensor_worker_dead_notified = true;
                let msg = "Safety warning: sensor worker stopped unexpectedly — fans holding failsafe speed."
                    .to_string();
                last_notice = Some(msg.clone());
                push_activity(&mut activity_log, "safety", msg);
                force_ui_publish = true;
            }
        }
        if !system_shutting_down
            && hw_worker.as_ref().is_some_and(|h| h.is_finished())
        {
            let mut any_marked_offline = false;
            for dev in &mut hid_devices {
                if dev.online {
                    dev.online = false;
                    dev.note = "Hardware worker stopped".to_string();
                    any_marked_offline = true;
                }
            }
            for spec in &mut hid_specs {
                spec.online = false;
            }
            if any_marked_offline {
                hid_devices_arc = Arc::new(hid_devices.clone());
            }
            if openrgb_status.connected || openrgb_status.starting {
                openrgb_status.connected = false;
                openrgb_status.starting = false;
                openrgb_status.controller_count = 0;
                openrgb_status.controllers.clear();
                openrgb_status.message = "Hardware worker stopped".to_string();
            }
            if !hw_worker_dead_notified {
                hw_worker_dead_notified = true;
                usb_service.clear();
                openrgb_meta = Arc::default();
                led_setup = Arc::default();
                led_check = None;
                fan_rpms_computed_once = false;
                hw_fan_rpms.clear();
                if let Some(run) = fan_tune.as_mut().filter(|run| run.is_running()) {
                    checked_hub_tune_rpm(&hw_fan_rpms, &fan_tune_hub_names, run);
                    fan_tune_arc = Arc::new(run.status());
                }
                let msg = "Hardware worker stopped. Check USB fan speeds and restart Airglow."
                    .to_string();
                last_notice = Some(msg.clone());
                push_activity(&mut activity_log, "safety", msg);
                force_ui_publish = true;
            }
        }

        // Poll latest non-blocking hardware discovery & fan RPM snapshot from airglow-hw worker
        let mut hw_rpms_changed = false;
        let maybe_hw_status = match hw_status.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(st) = maybe_hw_status.filter(|_| !hw_worker_dead_notified) {
            let live_generation = live_rpm_generation(st.rpm_gen, st.rpm_polled_at, now);
            hub_generation = st.hub_generation;
            hubs_measured = st.hubs_measured && live_generation.is_some();
            if live_generation != last_seen_rpm_gen {
                last_seen_rpm_gen = live_generation;
                // Use the same port identities and zero-RPM readings for
                // display, tune eligibility and stall detection.
                hw_fan_rpms = if live_generation.is_none() {
                    Vec::new()
                } else if st.hid_fan_port_rpms.is_empty() {
                    st.fan_rpms.clone()
                } else {
                    format_hub_port_rpms(&st.hid_fan_port_rpms)
                };
                hw_rpms_changed = true;
            }
            if st.scan_gen != last_seen_scan_gen {
                last_seen_scan_gen = st.scan_gen;
                hid_devices = st.hid_devices.clone();
                let usb_targets = Arc::clone(&st.usb_targets);
                hid_specs = st.hid_specs.clone();
                let next_status = st.openrgb.clone();
                let next_meta = Arc::clone(&st.openrgb_meta);
                let bridge = st.bridge;
                let observed = if st.led_ticket == led_ticket {
                    st.led_change.clone()
                } else {
                    // A publication before a queued request reached the worker
                    // cannot erase a pending change or allow a second request.
                    led_setup.change.clone()
                };
                let rescan_gen_acked = st.rescan_gen_acked;
                let probe_in_flight = st.openrgb_probe_in_flight;
                usb_sdk_pending = probe_in_flight;
                usb_peer = st.usb_peer;
                // Route previews, layout merging and user-facing descriptions
                // must never hold the hardware worker's RPM publication lock.
                drop(st);
                if !system_suspended && !system_shutting_down {
                    usb_service.discover(&usb_targets);
                }
                if hid_devices != *hid_devices_arc {
                    hid_devices_arc = Arc::new(hid_devices.clone());
                }
                let cur_hid_online: HashMap<String, String> = hid_devices
                    .iter()
                    .filter(|d| d.online)
                    .map(|d| (d.id.clone(), d.name.clone()))
                    .collect();
                for (id, name) in &cur_hid_online {
                    if !prev_hid_online.contains_key(id) {
                        push_activity(&mut activity_log, "hardware", format!("Connected: {name}"));
                    }
                }
                for (id, name) in &prev_hid_online {
                    if !cur_hid_online.contains_key(id) {
                        push_activity(
                            &mut activity_log,
                            "hardware",
                            format!("Disconnected: {name}"),
                        );
                    }
                }
                prev_hid_online = cur_hid_online;

                // The SDK stream belongs exclusively to a setup job while
                // pending. Redeliver the latest scene once on return or on
                // reconnect, even for static colors and a stopped LED test.
                refresh_sdk_frame |= next_status.connected && (!openrgb_status.connected
                    || next_meta.first().map(|m| m.link.session_id)
                        != openrgb_meta.first().map(|m| m.link.session_id));
                openrgb_status = next_status;
                openrgb_meta = next_meta;
                let inventory = Inventory::build(&config, &hid_specs, &openrgb_meta, bridge, observed, preview_mode());
                if *led_setup != inventory {
                    if led_setup.change != inventory.change {
                        refresh_sdk_frame |= led_setup.change.pending() && !inventory.change.pending();
                        match &inventory.change {
                            Change::Verified { count, .. } => last_notice = Some(format!("OpenRGB reports {count} LEDs. Check the lights before saving the layout.")),
                            Change::Failed { message, .. } => last_notice = Some(message.clone()),
                            _ => {}
                        }
                    }
                    led_setup = Arc::new(inventory);
                }
                force_ui_publish = true;
                {
                    let next_vendors = collect_active_lit_vendors(&hid_specs, &openrgb_meta);
                    let (lock, _) = &*shared_cfg;
                    let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                    if wcfg.lit_vendors != next_vendors {
                        wcfg.lit_vendors = next_vendors;
                    }
                }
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

                let explicit = advance_explicit_rediscover(
                    &mut explicit_rediscover_pending,
                    rescan_gen_acked,
                    config.settings.openrgb_enabled,
                    probe_in_flight,
                );
                if let Some(change) = apply_discovered_hardware_zones(
                    &mut config.zones,
                    &hid_specs,
                    &openrgb_meta,
                    &config.dismissed_zone_ids,
                    explicit,
                ) {
                    config.place_discovered(change.added_count, change.replaced_samples, &openrgb_meta);
                    if change.replaced_samples {
                        config
                            .scene
                            .zone_overrides
                            .retain(|zid, _| config.zones.iter().any(|z| z.id == *zid));
                    }
                    zones_dirty = true;
                    zone_meta_gen = zone_meta_gen.wrapping_add(1);
                    maybe_config_changed = true;
                    if !autosave_suppressed && trial.is_none() {
                        dirty_save = true;
                    }
                    let msg = if change.replaced_samples {
                        format!(
                            "Configured {} hardware lighting zone(s) from detected controllers",
                            change.total_count
                        )
                    } else {
                        format!(
                            "Added {} newly detected hardware lighting zone(s)",
                            change.added_count
                        )
                    };
                    push_activity(&mut activity_log, "hardware", msg);
                }
            }
        }

        if zones_dirty {
            config.accessories.retain(|id, layout| config.zones.iter().any(|z| &z.id == id && layout.matches(z)));
            led_setup = Arc::new(Inventory::build(&config, &hid_specs, &openrgb_meta,
                led_setup.bridge, led_setup.change.clone(), preview_mode()));
        }
        if maybe_config_changed {
            let (watched_changed, became_non_empty) = sync_watched_exes_and_prune_running(
                &config,
                &mut watched_exes_lower,
                &mut running_exes,
            );
            if watched_changed {
                let (lock, cvar) = &*shared_cfg;
                let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                wcfg.watched_exes_lower = watched_exes_lower.clone();
                if became_non_empty {
                    wcfg.watched_exes_gen = wcfg.watched_exes_gen.wrapping_add(1);
                    cvar.notify_one();
                }
            }
        }

        if got_sensor_tick || sys_signal_tick || maybe_config_changed || !auto_evaluated_once {
            auto_evaluated_once = true;
            if config.automations_paused || config.automations.is_empty() {
                if !raw_auto_status.active_ids.is_empty()
                    || raw_auto_status.light_winner.is_some()
                    || raw_auto_status.fan_winner.is_some()
                    || raw_auto_status.paused != config.automations_paused
                {
                    raw_auto_status.paused = config.automations_paused;
                    raw_auto_status.active_ids.clear();
                    raw_auto_status.light_winner = None;
                    raw_auto_status.fan_winner = None;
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
                automations::evaluate_rules_into_with_curves(
                    &config.automations,
                    config.automations_paused,
                    &auto_ctx,
                    &mut prev_active_rules,
                    &config.presets,
                    &config.fan_curves,
                    &mut raw_auto_status,
                );
            }
            apply_automation_snooze(
                &raw_auto_status,
                &mut snoozed_light_rule,
                &mut snoozed_fan_rule,
                &mut auto_status,
            );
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
            || cached_eff_suspended_lights_off != system_suspended_lights_off
            || cached_eff_ipc_state != ipc_state
            || cached_eff_sleep_milli != sleep_scale_milli;
        if effective_dirty {
            let (mut next_scene, next_curve) =
                compute_effective(&config, &auto_status, workstation_locked, &ipc_state);
            if system_suspended_lights_off {
                next_scene.on = false;
            }
            // Snapshot scene crossfade signature BEFORE SleepTimer's continuous 120s ramp so
            // manual/preset/automation brightness, color, override, and Studio edits crossfade
            // smoothly without re-triggering on every SleepTimer dimming step.
            let cur_scene_sig = SceneCrossfadeSig::from_scene(&next_scene);
            if let Some(prev_sig) = &prev_scene_sig {
                if prev_sig.effect != cur_scene_sig.effect {
                    effect_elapsed = 0.0;
                }
                if !system_suspended_lights_off
                    && *prev_sig != cur_scene_sig
                    && pending_crossfade.is_none()
                {
                    pending_crossfade = Some(now);
                }
            }
            prev_scene_sig = Some(cur_scene_sig);

            if !system_suspended_lights_off && sleep_brightness_scale < 1.0 && next_scene.on {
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
            cached_eff_suspended_lights_off = system_suspended_lights_off;
            cached_eff_ipc_state = ipc_state.clone();
            cached_eff_sleep_milli = sleep_scale_milli;
            effective_cache_valid = true;
        } else if prev_scene_sig.is_none() {
            prev_scene_sig = Some(SceneCrossfadeSig::from_scene(&effective_scene_arc));
        }
        let effective_scene = &*effective_scene_arc;

        // Only fresh hardware readings may drive fans. Simulated temperatures
        // are for the UI and must never set real fan speeds.
        // A dead or stuck sensor worker looks like "no new report": treat its frozen readings
        // as blind so the fans hold (never drop) instead of following stale temperatures.
        let sensors_stale =
            last_sensor_report.is_some_and(|at| !sensor_report_is_fresh(at, now));
        if sensors_stale != prev_sensors_stale {
            push_activity(
                &mut activity_log,
                "safety",
                if sensors_stale {
                    "Sensor readings stopped updating. Check the sensor connection and fan speed."
                } else {
                    "Sensor readings are updating again"
                },
            );
            prev_sensors_stale = sensors_stale;
        }
        let unavailable = sensors_stale || awaiting_post_resume_sensor || sensor_worker_dead_notified;
        if unavailable && expire_native_readings(&mut sensors) {
            sensors_arc = Arc::clone(&sensors);
            fan_rpms_computed_once = false;
            force_ui_publish = true;
        }
        let sensors_live = fan_sample_live(&sensors, unavailable);
        let fan_temp = if sensors_live {
            fans::source_temp(&sensors, config.settings.temp_source)
        } else {
            None
        };
        let thermal_override = safety_override_reason_str.is_some();
        let safety_override_reason: Option<String> =
            safety_override_reason_str.map(str::to_string);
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
        let min_fan_duty = config.settings.fan_min_duty.min(crate::config::MIN_FAN_DUTY);
        // The dashboard can display the conservative fallback while the
        // first poll is in flight. Do not feed an unsent duty into the ramp
        // or it would take several seconds to reach the first live target.
        let waiting_for_first = fan_output_enabled && fan_temp.is_none()
            && !got_sensor_tick && !source_changed && !unavailable && !thermal_override
            && hw_desired.0.lock().unwrap_or_else(|p| p.into_inner())
                .waiting_for_first_sample(now);
        let mut provisional_ramp = FanRamp::new();
        let active_ramp = if waiting_for_first { &mut provisional_ramp } else { &mut fan_ramp };
        if fan_output_enabled && fan_temp.is_none() {
            hw_desired.0.lock().unwrap_or_else(|p| p.into_inner())
                .hold_while_starting(active_ramp, config.settings.fan_failsafe_duty);
            // A stopped fan needs the configured floor immediately. The
            // sensor worker may already have applied it during a failed GET.
            let floor = config.settings.fan_failsafe_duty.clamp(crate::config::MIN_FAN_DUTY, 100);
            if active_ramp.current().is_none_or(|duty| duty < f32::from(floor)) {
                active_ramp.set(floor);
            }
        }
        let fan_target = fans::curve_target_for_sample(
            curve_pts,
            sensors_live.then_some(&sensors),
            effective_fan_temp,
            &config.settings,
            thermal_override,
            active_ramp.current_u8_with_floor(min_fan_duty),
        );
        // Use actual elapsed tick dt (unclamped across 33ms active vs 250ms idle ticks, capped at
        // 2s for sleep/resume) so `fan_max_step` is an accurate %/sec acoustic ramp rate.
        let fan_dt = (raw_dt as f32).clamp(0.0, 2.0);
        #[cfg(debug_assertions)]
        if dev_tune_start && sensors.lhm_connected {
            dev_tune_start = false;
            queued_cmds.push_back(EngineCommand::StartFanTune);
        }

        // Fan auto-tune: feed it this tick's readings and let it hold the fans it is testing.
        // A finished proposal is stored after `curve_pts` (which borrows the curves) is done.
        let mut tune_finished = false;
        let mut tune_changed = false;
        let fresh_sensor_tick = got_sensor_tick && !sensors.is_cached_fallback;
        if let Some(tune) = fan_tune.as_mut()
            && tune.is_running()
        {
            // Hub reports arrive independently of LHM. Stop on port loss
            // immediately rather than waiting for another HTTP response.
            if fan_tune_hub_generation.is_some_and(|enrolled| enrolled != hub_generation) {
                tune.cancel("USB fan controllers or ports changed. Check them before tuning again.");
            }
            if tune_enrollment.write_failed(&lhm_errors) {
                tune.cancel("A selected header did not confirm fan control. Check it before tuning again.");
            } else if (fresh_sensor_tick || config_gen != last_lhm_config_gen)
                && TuneEnrollment::capture(&config, &sensors) != tune_enrollment
            {
                tune.cancel("Fan assignments or cooling settings changed. Review them before tuning again.");
            }
            let hub = if fresh_sensor_tick || hw_rpms_changed {
                checked_hub_tune_rpm(&hw_fan_rpms, &fan_tune_hub_names, tune)
            } else {
                None
            };
            let rpms: Vec<(String, Option<u16>)> = if fresh_sensor_tick {
                let mut v: Vec<(String, Option<u16>)> = sensors
                    .lhm_fan_channels
                    .iter()
                    .map(|ch| (ch.id.clone(), lhm_tune_rpm(&sensors, ch)))
                    .collect();
                if hub.is_some() {
                    v.push((TUNE_HUB_ID.to_string(), hub));
                }
                v
            } else {
                Vec::new()
            };
            let power_w = match (sensors.cpu_power_w, sensors.gpu_power_w) {
                (Some(c), Some(g)) => Some(c + g),
                (c, g) => c.or(g),
            };
            let inputs = TuneInputs {
                fresh: fresh_sensor_tick,
                sensors_ok: sensors_live && !sensors.thermal_incomplete(),
                fan_temp,
                hottest: fans::source_temp(&sensors, crate::config::TempSource::Max),
                power_w,
                load_pct: Some(sensors.cpu_load.max(sensors.gpu_load)),
                rpms,
            };
            if !tune.is_running() || tune.tick_with_sensors(&inputs, &sensors, now) {
                tune_changed = true;
                if !tune.is_running() {
                    let done = tune.stage() == FanTuneStage::Done;
                    tune_finished = true;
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
        let outputs = FanOutputs::step(
            active_ramp,
            fan_target,
            fan_dt,
            &config.settings,
            thermal_override,
            fan_tune.as_ref(),
        );
        let curve_stepped = outputs.curve;
        let stepped = outputs.usb_hub(
            !fan_tune_hub_names.is_empty(),
            &mut last_hub_test_duty,
            fan_temp
                .is_none()
                .then_some(config.settings.fan_failsafe_duty),
        );
        if thermal_override != prev_thermal_override {
            if let Some(reason) = safety_override_reason_str {
                push_activity(
                    &mut activity_log,
                    "safety",
                    format!("Thermal safety override ({reason}) — fans at 100%"),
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
            || tune_changed
            || (tune_running != last_lhm_tune_running);
        if lhm_dirty {
            let mut lhm_targets: BTreeMap<String, u8> = BTreeMap::new();
            let mut lhm_test_ids = Vec::new();
            let lhm_channels: Vec<LhmChannelStatus> = sensors
                .lhm_fan_channels
                .iter()
                .map(|ch| {
                    let mode = config
                        .fan_channels
                        .get(&ch.id)
                        .copied()
                        .unwrap_or(FanChannelMode::Auto);
                    let target_duty = if system_shutting_down {
                        None
                    } else {
                        match mode {
                            FanChannelMode::Auto => None,
                            FanChannelMode::Curve => {
                                let d = outputs.curve_header(
                                    &ch.id, &ch.name, ch.is_pump, &mut lhm_test_ids,
                                );
                                lhm_targets.insert(ch.id.clone(), d);
                                Some(d)
                            }
                            FanChannelMode::Steady { duty } => {
                                let d = if thermal_override {
                                    100
                                } else {
                                    duty.clamp(min_fan_duty, 100)
                                };
                                lhm_targets.insert(ch.id.clone(), d);
                                Some(d)
                            }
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

            if !system_suspended && !system_shutting_down && !awaiting_post_resume_sensor {
                let (lock, cvar) = &*shared_cfg;
                let mut wcfg = lock.lock().unwrap_or_else(|p| p.into_inner());
                let next_targets = if seen_lhm_live && !sensors.lhm_connected && !system_shutting_down {
                    // Preserve & refresh configured fan duties while LHM is offline so reconnect
                    // never spuriously POSTs value=null from an empty target map.
                    let mut updated = wcfg.lhm_targets.clone();
                    updated.retain(|id, _| {
                        matches!(
                            config.fan_channels.get(id),
                            Some(FanChannelMode::Curve | FanChannelMode::Steady { .. })
                        )
                    });
                    for (id, mode) in &config.fan_channels {
                        match *mode {
                            FanChannelMode::Auto => {
                                updated.remove(id);
                            }
                            FanChannelMode::Curve => {
                                // No live sensor sample can authorize a tune override.
                                updated.insert(id.clone(), curve_stepped);
                            }
                            FanChannelMode::Steady { duty } => {
                                let d = if thermal_override {
                                    100
                                } else {
                                    duty.clamp(min_fan_duty, 100)
                                };
                                updated.insert(id.clone(), d);
                            }
                        }
                    }
                    updated
                } else {
                    lhm_targets
                };
                wcfg.lhm_test_ids = lhm_test_ids;
                wcfg.lhm_curve_ids = next_targets.keys()
                    .filter(|id| matches!(config.fan_channels.get(*id), Some(FanChannelMode::Curve)))
                    .cloned()
                    .collect();
                if wcfg.lhm_targets != next_targets || wcfg.tune_running != tune_running {
                    let targets_changed = wcfg.lhm_targets != next_targets;
                    // Mark ownership before the worker can POST. An Auto or
                    // endpoint edit can clear the map during an in-flight write.
                    lhm_handover_needed |= !next_targets.is_empty() && !hardware_output_disabled();
                    wcfg.lhm_targets = next_targets;
                    wcfg.tune_running = tune_running;
                    if targets_changed {
                        wcfg.lhm_targets_gen = wcfg.lhm_targets_gen.wrapping_add(1);
                    }
                    cvar.notify_one();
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
            || (config.settings.demo_mode
                && !sensors.lhm_connected
                && sensors.native.is_none()
                && stepped != last_rpm_demo_stepped);
        if rpms_dirty {
            fan_rpm_source = update_display_fan_rpms(
                &mut cached_display_fan_rpms,
                &hw_fan_rpms,
                &sensors,
                config.settings.demo_mode,
                stepped,
            );
            fan_rpms_computed_once = true;
            last_rpm_config_gen = config_gen;
            last_rpm_demo_stepped = stepped;
        }

        // Record cooling sample when active (never log fabricated demo RPMs as real measurements)
        if got_sensor_tick && cooling_recorder.is_recording() {
            let avg_rpm = if cached_display_fan_rpms.is_empty() || fan_rpm_source == FanRpmSource::Demo {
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

        if tune_finished
            && let Some(tune) = fan_tune.as_mut()
            && save_first_tuned_curve(&mut config, tune)
        {
            fan_tune_arc = Arc::new(tune.status());
            config_arc = Arc::new(config.clone());
            config_gen = config_gen.wrapping_add(1);
            dirty_save = true;
        }

        if led_check.as_ref().is_some_and(|check| {
            now.saturating_duration_since(check.start) >= lighting_setup::CHECK_DURATION
                || led_setup.resolve(&check.target).map_or(true, |c| {
                    c.dismissed || c.blocked.is_some() || c.layout_id() != &check.layout_id
                })
                || !config.zones.iter().any(|z| z.id == check.layout_id && z.enabled)
                || zones_dirty || zone_layout_moved || trial.is_some()
                || !effective_scene.on || effective_scene.brightness == 0 || system_suspended
                || system_shutting_down || backend_setup.is_some() || led_setup.change.pending()
        }) {
            led_check = None;
            force_ui_publish = true;
            force_render = true;
        }
        if system_shutting_down || system_suspended || hw_worker_dead_notified || hardware_output_disabled() {
            usb_service.clear();
        } else if config.settings.demo_mode {
            usb_service.pause();
        } else if let Some(message) = usb_service.tick(lighting_usb::Environment {
            lhm_local: crate::sensors::lhm_is_local(&config.settings.lhm_url),
            sensors_fresh: !unavailable,
            blocked: backend_setup.is_some() || led_setup.change.pending() || trial.is_some()
                || led_check.is_some() || explicit_rediscover_pending.is_some() || workstation_locked,
            lights_on: effective_scene.on && effective_scene.brightness > 0,
            peer: usb_peer.filter(|_| config.settings.openrgb_enabled && openrgb_status.connected),
            sdk_pending: config.settings.openrgb_enabled && (usb_sdk_pending || openrgb_status.starting
                || (openrgb_status.connected && openrgb_meta.len() != openrgb_status.controller_count as usize)),
            sdk: &openrgb_meta,
            conflicts: &conflicts_arc,
            sensors: &sensors_arc,
        }, now) {
            last_notice = Some(message.to_owned());
            force_ui_publish = true;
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
        collect_needed_screen_displays(&config.zones, effective_scene, &mut needed_displays);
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
        aux_screen_samplers
            .retain(|disp, _| needed_displays.get(1..).is_some_and(|rest| rest.contains(disp)));
        extra_screen_frames.clear();
        if let Some(aux_list) = needed_displays.get(1..) {
            for &aux_disp in aux_list {
                let sampler = aux_screen_samplers
                    .entry(aux_disp)
                    .or_default();
                sampler.set_display(aux_disp);
                sampler.set_active(true);
                sampler.refresh_if_due();
                if let Some(frame) = sampler.frame() {
                    extra_screen_frames.insert(aux_disp, frame);
                }
            }
        }
        let audio_frame = input_ctx.audio_frame();
        let next_screen_err = if need_screen {
            screen_sampler
                .last_error()
                .map(str::to_string)
                .or_else(|| {
                    aux_screen_samplers
                        .values()
                        .find_map(|s| s.last_error().map(str::to_string))
                })
        } else {
            None
        };
        if screen_last_error != next_screen_err {
            screen_last_error = next_screen_err;
        }
        let next_audio_err = if need_audio && !studio_test_beat {
            audio_analyzer.last_error()
        } else {
            None
        };
        if audio_last_error != next_audio_err {
            audio_last_error = next_audio_err;
        }

        if let Some(t_at) = pending_crossfade.take() {
            if sent_first_snapshot {
                crossfader.trigger_from_frames(frame_pool.active_slice(), t_at);
            }
            force_render = true;
        }
        if zones_dirty || cached_geoms.len() != config.zones.len() {
            cached_geoms = config.zones.iter().map(|z| ZoneGeometry::from_accessory(z, config.accessories.get(&z.id))).collect();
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
            || led_check.is_some()
            || need_screen
            || need_audio
            || effective_dirty
            || got_sensor_tick;
        let crossfade_active = if need_render {
            let extra_screens_opt = (!extra_screen_frames.is_empty()).then_some(&extra_screen_frames);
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
                extra_screens_opt,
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
        let next_cooling_err = cooling_recorder.poll_status();
        if cooling_last_error.as_deref() != next_cooling_err {
            cooling_last_error = next_cooling_err.map(str::to_string);
        }
        let using_sample_zones = geometry::is_sample_case_zones(&config.zones);
        let has_real_hardware = !usb_service.snapshot.is_empty()
            || compute_has_real_hardware(&hid_devices, &openrgb_status, &sensors);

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
                || !Arc::ptr_eq(&prev.usb_controllers, &usb_service.snapshot)
                || non_frame_state_changed(
                    &prev,
                    &NonFrameState {
                        config: &config_arc,
                        effective_scene: &effective_scene_arc,
                        effective_curve: &effective_curve,
                        trial: &trial,
                        auto_status: &auto_status,
                        identify_zone: &active_identify,
                        sensors: &sensors_arc,
                        fan_duty: stepped,
                        safety_override_reason: &safety_override_reason,
                        fan_rpms: &cached_display_fan_rpms,
                        fan_rpm_source,
                        lhm_channels: &lhm_channels_arc,
                        fan_tune: &fan_tune_arc,
                        lhm_auth_configured: lhm_auth.is_some(),
                        lhm_last_error: &lhm_last_error,
                        conflicts: &conflicts_arc,
                        workstation_locked,
                        studio_test_beat,
                        studio_paused,
                        studio_speed_mult,
                        screen_last_error: &screen_last_error,
                        audio_last_error: &audio_last_error,
                        sleep_timer_remaining_s,
                        activity_log: &activity_log_arc,
                        cooling_recording: cooling_recorder.is_recording(),
                        cooling_sample_count: cooling_recorder.active_sample_count(),
                        cooling_session_count: cooling_recorder.sessions().len(),
                        cooling_sessions: &cooling_sessions_arc,
                        cooling_last_error: &cooling_last_error,
                        last_notice: &last_notice,
                        loaded_from_corrupt_config: loaded_from_corrupt,
                        update_status: &update_status,
                        update_last_error: &update_last_error,
                        hid_devices: &hid_devices_arc,
                        openrgb: &openrgb_status,
                        using_sample_zones,
                        has_real_hardware,
                        ipc_mode: ipc_state.mode,
                    },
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
        let request_hub = |hw: &mut HwDesiredState| {
            if waiting_for_first || hw.shutdown || hw.fan_power != FanPower::Running {
                return false;
            }
            let test = fan_tune_hub_generation
                .filter(|_| tune_running && !thermal_override)
                .map(|enrolled| (enrolled, curve_stepped));
            let changed = hw.hubs.test != test;
            hw.hubs.test = test;
            hw.request_fan_duty(stepped, min_fan_duty, fan_temp.is_some()) || changed
        };
        if system_suspended_lights_off {
            if !system_shutting_down && !system_suspended {
                let (lock, cvar) = &*hw_desired;
                let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                if request_hub(&mut hw) {
                    cvar.notify_one();
                }
            }
        } else {
            // The six-second test travels through the same validated routes as
            // the normal frame. Keep the saved scene and its geometry untouched.
            let hw_changed = led_check.is_some() || pushed_led_check
                || !frames_colors_equal(&last_hw_colors, active_frames);
            pushed_led_check = led_check.is_some();
            let hw_zone_meta_dirty = last_hw_zone_meta_gen != zone_meta_gen;
            let keepalive_due = now.duration_since(last_hw_push) >= HW_KEEPALIVE_INTERVAL;
            if hw_changed || keepalive_due || hw_zone_meta_dirty || refresh_sdk_frame {
                refresh_sdk_frame = false;
                {
                    let (lock, cvar) = &*hw_desired;
                    let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                    hw.frames = Some(frame_pool.active_arc());
                    hw.frame_check = led_check.as_ref().map(|check| channel_frame::Request {
                        check: Arc::clone(check),
                        brightness: effective_scene.brightness,
                        scan: last_seen_scan_gen,
                    });
                    if hw.zone_meta_gen != zone_meta_gen {
                        hw.zone_orders.clear();
                        hw.zone_orders
                            .extend(config.zones.iter().map(|z| z.color_order));
                        hw.zone_ids.clear();
                        hw.zone_ids.extend(config.zones.iter().map(|z| z.id.clone()));
                        hw.dismissed_zone_ids.clone_from(&config.dismissed_zone_ids);
                        hw.zone_meta_gen = zone_meta_gen;
                    }
                    request_hub(&mut hw);
                    hw.frame_gen = hw.frame_gen.wrapping_add(1);
                    cvar.notify_one();
                }
                if hw_changed {
                    copy_frame_colors_into(active_frames, &mut last_hw_colors);
                }
                last_hw_zone_meta_gen = zone_meta_gen;
                last_hw_push = now;
            } else if !system_shutting_down && !system_suspended {
                let (lock, cvar) = &*hw_desired;
                let mut hw = lock.lock().unwrap_or_else(|p| p.into_inner());
                if request_hub(&mut hw) {
                    cvar.notify_one();
                }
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
                total_power_history: Arc::clone(&total_power_history_arc),
                cpu_load_history: Arc::clone(&cpu_load_history_arc),
                gpu_load_history: Arc::clone(&gpu_load_history_arc),
                gpu_hotspot_history: Arc::clone(&gpu_hotspot_history_arc),
                cost_history: Arc::clone(&cost_history_arc),
                fan_temp,
                fan_target,
                fan_duty: stepped,
                safety_override_reason: safety_override_reason.clone(),
                fan_rpms: cached_display_fan_rpms.clone(),
                fan_rpm_source,
                lhm_channels: Arc::clone(&lhm_channels_arc),
                fan_tune: Arc::clone(&fan_tune_arc),
                lhm_auth_configured: lhm_auth.is_some(),
                lhm_last_error: lhm_last_error.clone(),
                conflicts: Arc::clone(&conflicts_arc),
                idle_secs,
                workstation_locked,
                studio_test_beat,
                studio_paused,
                studio_speed_mult,
                audio_frame,
                audio_bands: audio_frame.bands,
                audio_bass: audio_frame.bass,
                screen_last_error: screen_last_error.clone(),
                audio_last_error: audio_last_error.clone(),
                cpu_temp_peak,
                gpu_temp_peak,
                power_peak_w,
                sleep_timer_remaining_s,
                activity_log: activity_log_arc,
                cooling_recording: cooling_recorder.is_recording(),
                cooling_sample_count: cooling_recorder.active_sample_count(),
                cooling_session_count: cooling_recorder.sessions().len(),
                cooling_sessions: Arc::clone(&cooling_sessions_arc),
                cooling_last_error: cooling_last_error.clone(),
                last_notice: last_notice.clone(),
                loaded_from_corrupt_config: loaded_from_corrupt,
                update_status: update_status.clone(),
                update_last_error: update_last_error.clone(),
                hid_devices: Arc::clone(&hid_devices_arc),
                usb_controllers: Arc::clone(&usb_service.snapshot),
                openrgb: openrgb_status.clone(),
                openrgb_meta: Arc::clone(&openrgb_meta),
                led_setup: Arc::clone(&led_setup),
                checking_leds: led_check.as_ref().map(|test| test.target.id.clone()),
                using_sample_zones,
                has_real_hardware,
                ipc_mode: ipc_state.mode,
                fps: smoothed_fps,
                tick_count,
                effect_elapsed: effect_elapsed as f32,
                zone_effect_elapsed: zone_elapsed_arc,
            });
        }

        let animated = crossfade_active
            || active_identify.is_some()
            || led_check.is_some()
            || studio_test_beat
            || (render_studio_preview && !studio_paused)
            || fast_scene;
        let period = engine_tick_period(animated, waiting_for_first);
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
                            | EngineCommand::SystemSuspend
                            | EngineCommand::SystemResume
                            | EngineCommand::SystemShutdown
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
    fn diagnostics_summary_excludes_private_data_and_preserves_known_settings() {
        let mut config = AppConfig {
            active_curve: "PRIVATE curve".into(),
            active_preset: Some("PRIVATE preset".into()),
            ..Default::default()
        };
        config.settings.lhm_url = "https://PRIVATE:secret@example.invalid/PRIVATE".into();
        config.settings.openrgb_host = "PRIVATE.example.invalid".into();
        let sensors = SensorSnapshot {
            cpu_name: "PRIVATE processor".into(),
            gpu_name: "PRIVATE GPU".into(),
            readings: vec![crate::sensors::SensorReading {
                id: "PRIVATE id".into(),
                name: "PRIVATE label".into(),
                hardware: "PRIVATE hardware".into(),
                hw_kind: "PRIVATE type".into(),
                sensor_type: "PRIVATE sensor".into(),
                unit: "PRIVATE unit".into(),
                value: 41.0,
            }],
            ..Default::default()
        };
        let openrgb = OpenRgbStatus {
            starting: false,
            connected: false,
            controller_count: 0,
            message: "Failed to connect to PRIVATE.example.invalid".into(),
            controllers: vec![],
        };
        let devices = vec![
            DiscoveredDevice {
                id: "nzxt-PRIVATE-serial".into(),
                name: "PRIVATE product".into(),
                kind: "PRIVATE kind".into(),
                rgb_channels: 0,
                fan_ports: 3,
                online: false,
                note: r"Cannot open C:\Users\PRIVATE\hidraw12".into(),
            };
            DIAGNOSTIC_CONTROLLER_LIMIT + 1
        ];
        let mut snapshot = diagnostic_snapshot(&config, &sensors, &openrgb);
        snapshot.hid_devices = &devices;
        let report = snapshot.summary(
            DiagnosticPlatform::from_hints(
                "linux",
                Some("rpm"),
                Some(true),
                "PRIVATE",
                false,
                false,
            ),
            DiagnosticStatus {
                lhm_error: true,
                screen_error: true,
                lhm_auth_configured: true,
                ..Default::default()
            },
        );
        let text = report.to_string();
        for prohibited in ["PRIVATE", "secret", "example.invalid", "hidraw12", "Users"] {
            assert!(
                !text.contains(prohibited),
                "diagnostics leaked {prohibited}"
            );
        }
        assert_eq!(report["active_curve"], "custom");
        assert_eq!(report["active_preset"], "custom");
        assert_eq!(report["lhm_auth_configured"], true);
        assert_eq!(report["lhm_last_error"], "reported");
        assert!(report["audio_last_error"].is_null());
        assert_eq!(report["settings"]["openrgb_host"], "custom");
        assert_eq!(report["settings"]["lhm_url"], "custom");
        let mut expected = serde_json::json!(&config.settings);
        expected["openrgb_host"] = "custom".into();
        expected["lhm_url"] = "custom".into();
        assert_eq!(report["settings"], expected);
        assert!(report["conflicts"].is_array());
        assert_eq!(
            report["hid_devices"].as_array().unwrap().len(),
            DIAGNOSTIC_CONTROLLER_LIMIT
        );
        assert_eq!(report["hid_devices"][0]["fan_ports"], 3);
        assert_eq!(report["compatibility"]["outputs"]["truncated"], true);
        assert_eq!(
            report["compatibility"]["platform"]["bundled_bridge_installed"],
            true
        );
    }

    #[test]
    fn diagnostics_outputs_skip_only_native_lighting_duplicates_and_keep_zero_rpm() {
        let config = AppConfig::default();
        let sensors = SensorSnapshot::default();
        let mut openrgb = OpenRgbStatus {
            starting: false,
            connected: true,
            controller_count: 3,
            message: "PRIVATE".into(),
            controllers: vec![],
        };
        let spec = |pid, rgb_channels, fan_ports, online| HidControllerSpec {
            path_alias: Some("PRIVATE path alias".into()),
            id: "PRIVATE device".into(),
            name: "PRIVATE name".into(),
            vid: 1,
            pid,
            rgb_channels,
            fan_ports,
            online,
            is_nzxt: true,
            is_asus_aura: false,
            aura_onboard_leds: 0,
        };
        let native = [
            spec(1, 2, 0, true),
            spec(2, 0, 3, true),
            spec(3, 5, 6, false),
        ];
        let sdk = |pid, remote_sdk| OpenRgbControllerMeta {
            link: Default::default(),
            index: 0,
            device_type: 0,
            name: "PRIVATE name".into(),
            slug: "PRIVATE slug".into(),
            vendor: "PRIVATE vendor".into(),
            description: "PRIVATE controller".into(),
            version: String::new(),
            serial: "PRIVATE serial".into(),
            location: "/PRIVATE".into(),
            location_key: "PRIVATE location".into(),
            led_count: 20,
            zones: vec![],
            active_mode: 0,
            direct_mode_index: Some(0),
            has_direct_mode: true,
            usb_vid_pid: Some((1, pid)),
            remote_sdk,
        };
        let controllers = [sdk(1, false), sdk(2, false), sdk(1, true)];
        let readings = [("PRIVATE port".into(), 0), ("PRIVATE port".into(), 570)];
        let mut snapshot = diagnostic_snapshot(&config, &sensors, &openrgb);
        snapshot.hid_specs = &native;
        snapshot.sdk = &controllers;
        snapshot.usb_rpms = &readings;
        let outputs = snapshot.outputs();
        assert!(!outputs.to_string().contains("PRIVATE"));
        assert_eq!(
            outputs["native"],
            serde_json::json!({
                "online": 2, "rgb_controllers": 1, "rgb_channels": 2, "fan_controllers": 1, "fan_ports": 3
            })
        );
        assert_eq!(
            outputs["sdk"],
            serde_json::json!({
                "controllers": 2, "direct_mode": 2, "native_overlap": 1
            })
        );
        assert_eq!(
            outputs["usb_hub_rpm"],
            serde_json::json!({
                "available": true, "reporting": 2, "zero": 1
            })
        );
        snapshot.usb_rpms = &[];
        assert_eq!(snapshot.outputs()["usb_hub_rpm"]["available"], false);
        openrgb.controller_count += 1;
        let mut incomplete = diagnostic_snapshot(&config, &sensors, &openrgb);
        incomplete.sdk = &controllers;
        assert!(incomplete.outputs()["sdk"].is_null());
    }

    #[test]
    fn diagnostics_platform_accepts_only_known_categories_and_prefers_wayland() {
        for (os, marker, session, wayland, display, format, kind) in [
            ("linux", "deb", "x11", false, true, "deb", "x11"),
            ("linux", "rpm", "Wayland", false, true, "rpm", "wayland"),
            ("linux", "deb", "x11", true, true, "deb", "wayland"),
            (
                "linux", "/private", "private", false, false, "unknown", "unknown",
            ),
            ("windows", "rpm", "x11", true, true, "exe", "windows"),
            (
                "private", "deb", "private", true, true, "unknown", "unknown",
            ),
        ] {
            let p =
                DiagnosticPlatform::from_hints(os, Some(marker), None, session, wayland, display);
            assert_eq!(
                serde_json::json!(p),
                serde_json::json!({
                    "package_format": format, "display_kind": kind, "bundled_bridge_installed": null
                })
            );
        }
    }

    #[test]
    fn diagnostics_layout_counts_bindings_mounts_and_adjustments_without_labels() {
        use geometry::{LayoutEdit, PcPreset, PlacementEdit, ZoneMount};
        let mut config = AppConfig {
            zones: geometry::sample_case_zones(),
            pc_layout: None,
            ..AppConfig::default()
        };
        assert_eq!(diagnostic_layout(&config)["placements"]["untemplated"], 4);
        config.zones[0].id = "nzxt-hub/ch1".into();
        config.zones[1].id = "openrgb:PRIVATE/z0".into();
        config.zones[1].name = "PRIVATE".into();
        config.zones[1].enabled = false;
        config.zones[1].layout = ZoneLayout::Matrix {
            rows: 1,
            cols: 2,
            leds: 2,
            x: 0.1,
            y: 0.5,
            angle: 0.0,
            length: 0.2,
            reverse: false,
            map: Vec::new(),
        };
        config
            .zone_mounts
            .insert(config.zones[1].id.clone(), ZoneMount::Keyboard);
        config.edit_layout(LayoutEdit::Apply(PcPreset::MiniItx));
        assert_eq!(diagnostic_layout(&config)["placements"]["automatic"], 4);
        assert!(config.edit_layout(LayoutEdit::Adjust {
            zone_id: config.zones[0].id.clone(),
            edit: PlacementEdit::X(0.012),
        }));
        let layout = diagnostic_layout(&config);
        assert_eq!(layout["preset"], "mini_itx");
        assert_eq!(
            layout["placements"],
            serde_json::json!({
                "automatic": 3, "manual": 1, "untemplated": 0
            })
        );
        assert_eq!(
            layout["bindings"],
            serde_json::json!({"native": 1, "sdk": 1, "other": 2})
        );
        assert_eq!(
            layout["zone_kinds"],
            serde_json::json!({"fans": 2, "matrix": 1, "strip": 1})
        );
        assert_eq!(layout["zone_mounts"]["keyboard"], 1);
        assert_eq!(layout["enabled_zones"], 3);
        assert!(!layout.to_string().contains("PRIVATE"));
    }

    fn diagnostic_snapshot<'a>(
        config: &'a AppConfig,
        sensors: &'a SensorSnapshot,
        openrgb: &'a OpenRgbStatus,
    ) -> DiagnosticSnapshot<'a> {
        DiagnosticSnapshot {
            config,
            sensors,
            sensor_current: true,
            hid_devices: &[],
            hid_specs: &[],
            openrgb,
            sdk: &[],
            usb_rpms: &[],
        }
    }

    #[test]
    fn diagnostics_thermal_distinguishes_partial_samples_and_unavailable_data() {
        let config = AppConfig::default();
        let openrgb = OpenRgbStatus {
            starting: false,
            connected: false,
            controller_count: 0,
            message: String::new(),
            controllers: vec![],
        };
        let mut sensors = SensorSnapshot {
            online: true,
            cpu_temp: Some(51.0),
            gpu_temp: Some(45.0),
            native: Some(crate::sensors::NativeSensorStatus {
                gpu_missing: true,
                hotspot_missing: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut snapshot = diagnostic_snapshot(&config, &sensors, &openrgb);
        let native = snapshot.thermal();
        assert_eq!(native["source"], "native");
        assert_eq!(native["available"]["gpu"], true);
        assert_eq!(native["native_missing"]["gpu"], true);
        assert_eq!(native["available"]["fan_source"], false);
        assert_eq!(native["available"]["liquid"], false);
        assert_eq!(native["native_missing"]["liquid"], false);
        snapshot.sensor_current = false;
        let stale = snapshot.summary(
            DiagnosticPlatform::from_hints("linux", None, None, "", false, false),
            DiagnosticStatus::default(),
        );
        assert_eq!(stale["compatibility"]["thermal"]["source"], "unavailable");
        assert_eq!(stale["compatibility"]["thermal"]["available"]["cpu"], false);
        assert_eq!(stale["native_sensors_live"], false);
        assert!(stale["cpu_temp"].is_null());
        assert!(stale["compatibility"]["outputs"]["sdk"].is_null());
        sensors.native = None;
        for (lhm, cached, source, live) in [
            (false, false, "demo", false),
            (true, true, "cached", false),
            (true, false, "lhm", true),
        ] {
            sensors.lhm_connected = lhm;
            sensors.is_cached_fallback = cached;
            let thermal = diagnostic_snapshot(&config, &sensors, &openrgb).thermal();
            assert_eq!(thermal["source"], source);
            assert_eq!(thermal["available"]["cpu"], live);
            assert_eq!(thermal["available"]["fan_source"], live);
        }
    }

    #[test]
    fn openrgb_shutdown_and_live_frames_share_ownership_rules() {
        assert!(legacy_openrgb_frame_allowed(&["strip-1".into()], &[]));
        assert!(!legacy_openrgb_frame_allowed(&[], &[]));
        for id in ["openrgb:ram/z1", "asus-aura/argb1", "nzxt-hub/ch2"] {
            assert!(!legacy_openrgb_frame_allowed(&["legacy".into(), id.into()], &[]));
        }
        assert!(!legacy_openrgb_frame_allowed(
            &["legacy".into()],
            &["openrgb:keyboard/z0".into()]
        ));
    }

    #[test]
    fn profile_clearing_override_detaches_without_changing_the_saved_version() {
        let mut cfg = AppConfig::default();
        let own = ZoneOverride {
            effect: EffectId::Comet,
            params: SceneParams::default(),
            studio_stack: None,
        };
        cfg.scene.zone_overrides.insert("front".into(), own.clone());
        cfg.scene.zone_overrides.insert("rear".into(), own);
        save_profile(&mut cfg, "Side lights", None).unwrap();
        let saved = cfg.presets.last().unwrap().clone();
        assert!(!clear_zone_overrides(&mut cfg, Some("missing")));
        assert_eq!(cfg.active_preset.as_ref(), Some(&saved.id));
        assert!(clear_zone_overrides(&mut cfg, Some("front")));
        assert!(cfg.active_preset.is_none());
        assert!(cfg.scene.zone_overrides.contains_key("rear"));
        apply_preset_to_scene(&mut cfg.scene, &saved);
        cfg.active_preset = Some(saved.id.clone());
        assert_eq!(cfg.scene.zone_overrides, saved.zone_overrides);
        assert!(clear_zone_overrides(&mut cfg, None));
        assert!(cfg.active_preset.is_none());
        assert!(cfg.scene.zone_overrides.is_empty());
        assert_eq!(cfg.presets.last(), Some(&saved));
        apply_preset_to_scene(&mut cfg.scene, &saved);
        assert_eq!(cfg.scene.zone_overrides, saved.zone_overrides);
    }

    #[test]
    fn profile_delete_protects_defaults_and_automation_references() {
        let mut cfg = AppConfig::default();
        assert!(delete_profile(&mut cfg, "heatmap").is_err());
        save_profile(&mut cfg, "Warm white", None).unwrap();
        let id = cfg.active_preset.clone().unwrap();
        cfg.automations[0].action = Action::ApplyPreset { preset: id.clone() };
        cfg.automations[0].enabled = false;
        assert!(delete_profile(&mut cfg, &id).is_err());
        assert_eq!(cfg.active_preset.as_deref(), Some(id.as_str()));
        cfg.automations.clear();
        let scene = cfg.scene.clone();
        delete_profile(&mut cfg, &id).unwrap();
        assert_eq!(cfg.scene, scene);
        assert!(cfg.active_preset.is_none());
        assert!(delete_profile(&mut cfg, &id).is_err());
    }

    #[test]
    fn profile_save_protects_defaults_and_does_not_lose_non_latin_names() {
        let mut cfg = AppConfig::default();
        let defaults = cfg.presets.clone();
        for name in [
            " ",
            "Silent",
            " Balanced ",
            "GAMING",
            "night",
            "Heat Map",
            "heatmap",
        ] {
            assert!(save_profile(&mut cfg, name, None).is_err(), "{name}");
        }
        assert_eq!(cfg.presets, defaults);

        save_profile(&mut cfg, "夜", None).unwrap();
        let id = cfg.active_preset.clone().unwrap();
        save_profile(&mut cfg, "朝", None).unwrap();
        assert_ne!(cfg.active_preset.as_deref(), Some(id.as_str()));
        cfg.scene.brightness = 32;
        // A stale Save button cannot overwrite a profile created since the last frame.
        assert!(save_profile(&mut cfg, "夜", None).is_err());
        assert!(save_profile(&mut cfg, "夜", Some("wrong-id")).is_err());
        save_profile(&mut cfg, "夜", Some(&id)).unwrap();
        assert_eq!(cfg.presets.len(), defaults.len() + 2);
        assert_eq!(
            cfg.presets.iter().find(|p| p.id == id).unwrap().brightness,
            32
        );
    }

    #[test]
    fn profile_limit_rejects_new_saves_and_imports_but_allows_updates() {
        let mut cfg = AppConfig::default();
        while cfg.presets.len() < crate::config::MAX_CONFIG_PRESETS {
            let name = format!("Profile {}", cfg.presets.len());
            save_profile(&mut cfg, &name, None).unwrap();
        }
        let active = cfg.active_preset.clone();
        let profiles = cfg.presets.clone();
        assert!(save_profile(&mut cfg, "Over the limit", None).is_err());
        let mut imported = profiles[0].clone();
        imported.name = "Another profile".into();
        imported.id = "different".into();
        assert!(import_profile(&mut cfg, imported).is_err());
        assert_eq!(cfg.active_preset, active);
        assert_eq!(cfg.presets, profiles);
        let last = profiles.last().unwrap();
        cfg.scene.brightness = 47;
        save_profile(&mut cfg, &last.name, Some(&last.id)).unwrap();
        assert_eq!(cfg.presets.last().unwrap().brightness, 47);
    }

    #[test]
    fn profile_edits_preserve_imported_ids_and_do_not_overwrite_unrelated_names() {
        let mut cfg = AppConfig::default();
        let mut imported = cfg.presets[0].clone();
        imported.name = "Imported rig".into();
        imported.id = "old-identifier".into();
        imported.description = "My saved setup".into();
        import_profile(&mut cfg, imported.clone()).unwrap();
        assert!(save_profile(&mut cfg, "Old identifier", None).is_err());
        save_profile(&mut cfg, "Imported rig", Some(&imported.id)).unwrap();
        let updated = cfg.presets.last().unwrap();
        assert_eq!(updated.id, imported.id);
        assert_eq!(updated.description, imported.description);
        imported.id = "silent".into();
        assert!(import_profile(&mut cfg, imported).is_err());
    }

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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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
                            suspend_sync_for_thread,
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
                &NonFrameState {
                    config: &snap.config,
                    effective_scene: &snap.effective_scene,
                    effective_curve: &snap.effective_curve,
                    trial: &None,
                    auto_status: &snap.automation_status,
                    identify_zone: &snap.identify_zone,
                    sensors: &snap.sensors,
                    fan_duty: snap.fan_duty,
                    safety_override_reason: &snap.safety_override_reason,
                    fan_rpms: &snap.fan_rpms,
                    fan_rpm_source: snap.fan_rpm_source,
                    lhm_channels: &snap.lhm_channels,
                    fan_tune: &snap.fan_tune,
                    lhm_auth_configured: snap.lhm_auth_configured,
                    lhm_last_error: &snap.lhm_last_error,
                    conflicts: &snap.conflicts,
                    workstation_locked: snap.workstation_locked,
                    studio_test_beat: snap.studio_test_beat,
                    studio_paused: snap.studio_paused,
                    studio_speed_mult: snap.studio_speed_mult,
                    screen_last_error: &snap.screen_last_error,
                    audio_last_error: &snap.audio_last_error,
                    sleep_timer_remaining_s: snap.sleep_timer_remaining_s,
                    activity_log: &snap.activity_log,
                    cooling_recording: snap.cooling_recording,
                    cooling_sample_count: snap.cooling_sample_count,
                    cooling_session_count: snap.cooling_session_count,
                    cooling_sessions: &snap.cooling_sessions,
                    cooling_last_error: &snap.cooling_last_error,
                    last_notice: &snap.last_notice,
                    loaded_from_corrupt_config: snap.loaded_from_corrupt_config,
                    update_status: &snap.update_status,
                    update_last_error: &snap.update_last_error,
                    hid_devices: &snap.hid_devices,
                    openrgb: &snap.openrgb,
                    using_sample_zones: snap.using_sample_zones,
                    has_real_hardware: snap.has_real_hardware,
                    ipc_mode: snap.ipc_mode,
                },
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
        for attempt in 0..3 {
            thread::sleep(Duration::from_millis(220));
            if !sub.has_changed().expect("watch channel open") {
                clean_window = true;
                break;
            }
            let next = sub.borrow_and_update().clone();
            let legitimate_non_frame_update = !Arc::ptr_eq(&next.sensors, &settled.sensors)
                || next.fan_rpms != settled.fan_rpms
                || !Arc::ptr_eq(&next.hid_devices, &settled.hid_devices)
                || !Arc::ptr_eq(&next.config, &settled.config);
            assert!(
                legitimate_non_frame_update && attempt < 2,
                "expected zero frame-only UI broadcasts while ui_live_preview=false (attempt={attempt}, same_sensors={}, same_rpms={}, same_hid={}, same_cfg={})",
                Arc::ptr_eq(&next.sensors, &settled.sensors),
                next.fan_rpms == settled.fan_rpms,
                Arc::ptr_eq(&next.hid_devices, &settled.hid_devices),
                Arc::ptr_eq(&next.config, &settled.config),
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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
                            suspend_sync_for_thread,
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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
                            suspend_sync_for_thread,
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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
                            suspend_sync_for_thread,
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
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
                            suspend_sync_for_thread,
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

    fn spawn_test_engine(dir: &std::path::Path, cfg: AppConfig) -> EngineHandle {
        let store = ConfigStore::new(dir);
        let initial = build_initial_snapshot(&cfg, false, None, false);
        let (watch_tx, watch_rx) = watch::channel(initial);
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_for_thread = Arc::clone(&alive);
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-unit".to_string())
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
                            suspend_sync_for_thread,
                            None,
                        )
                    })
                    .expect("spawn test engine"),
            ),
        }
    }

    fn wait_for_snapshot<F>(handle: &EngineHandle, timeout: Duration, pred: F) -> EngineSnapshot
    where
        F: Fn(&EngineSnapshot) -> bool,
    {
        let deadline = Instant::now() + timeout;
        let mut sub = handle.subscribe();
        loop {
            let snap = sub.borrow_and_update().clone();
            if pred(&snap) {
                return snap;
            }
            if Instant::now() >= deadline {
                return snap;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn rig_bundle_import_preserves_local_settings_and_can_swap_with_recovery() {
        let dir = std::env::temp_dir().join(format!("airglow_rig_recovery_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut writer = ConfigStore::new(&dir).into_writer();
        let mut local = AppConfig {
            update_channel: UpdateChannel::Beta,
            fullscreen_fill_width: true,
            hidden_conflict_warnings: vec!["SignalRGB".into()],
            ..AppConfig::default()
        };
        local.settings.start_with_windows = true;
        local.settings.ipc_enabled = false;
        local.settings.lhm_url = "http://127.0.0.1:8086".into();
        local.settings.openrgb_enabled = false;
        local.settings.openrgb_host = "localhost".into();
        local.settings.openrgb_port = 7412;
        local.window_state.width = Some(1240.0);
        local.window_state.height = Some(820.0);
        local.window_state.x = Some(58);
        local.window_state.last_tab = Some("Fans".into());
        local.scene.brightness = 77;
        local.normalize();
        writer.save_sync(&local).unwrap();

        // A preview transfer brings its rig and workspaces, without its app preferences.
        let mut preview = AppConfig {
            auto_check_updates: false,
            automations_paused: true,
            ..AppConfig::default()
        };
        preview.settings.global_hotkeys_enabled = false;
        preview.settings.minimize_to_tray_on_close = false;
        preview.settings.demo_mode = true;
        preview.settings.lhm_url.clear();
        preview.settings.openrgb_enabled = true;
        preview.settings.fan_failsafe_duty = 74;
        preview.scene.brightness = 18;
        preview.create_workspace("My sample rig", None).unwrap();
        let exported = system::export_rig_bundle_to_dir(&preview, &dir.join("Preview")).unwrap();
        let backup = dir.join(system::RIG_RECOVERY_FILE);
        let quoted = format!("  \"{}\"  ", exported.display());
        let (restored, _) = import_settings(
            SettingsImport::Rig(&quoted),
            &mut writer,
            &local,
            None,
            false,
        )
        .unwrap();
        let mut expected = local.clone();
        expected.scene = preview.scene;
        expected.settings.fan_failsafe_duty = 74;
        expected.automations_paused = true;
        expected.overview_workspaces = preview.overview_workspaces;
        expected.active_workspace_id = preview.active_workspace_id;
        assert_eq!(restored, expected);
        assert_eq!(writer.store().load_or_default(), restored);
        assert_eq!(system::import_rig_bundle(&backup).unwrap(), local);

        let (undo, _) = import_settings(
            SettingsImport::Rig(backup.to_str().unwrap()),
            &mut writer,
            &restored,
            None,
            false,
        )
        .unwrap();
        assert_eq!(undo, local);
        assert_eq!(system::import_rig_bundle(&backup).unwrap(), restored);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rig_bundle_legacy_import_uses_only_active_profile_and_skips_temporary_presets() {
        let root = std::env::temp_dir().join(format!("airglow_rig_legacy_{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let legacy = root.join("legacy");
        let preview = root.join("Preview");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(root.join("config.json"), b"primary settings").unwrap();
        std::fs::write(root.join(system::RIG_RECOVERY_FILE), b"primary recovery").unwrap();
        let mut writer = ConfigStore::new(&preview).into_writer();
        let mut local = AppConfig::default();
        local.settings.fan_max_step = 0;
        local.settings.lhm_url = "http://127.0.0.1:8086".into();
        local.settings.openrgb_host = "127.0.0.1".into();
        local.settings.openrgb_port = 6811;
        local.fan_channels.insert(
            "/local/control/0".into(),
            FanChannelMode::Steady { duty: 62 },
        );
        local.scene.brightness = 27;
        let trial = TrialState {
            info: TrialInfo {
                preset_id: "night".into(),
                preset_name: "Night".into(),
            },
            before_scene: local.scene.clone(),
            before_curve: local.active_curve.clone(),
            before_preset: local.active_preset.clone(),
        };
        let expected = local.clone().normalized();
        local.scene.brightness = 99;
        assert!(
            import_settings(
                SettingsImport::Python(&legacy),
                &mut writer,
                &local,
                Some(&trial),
                false
            )
            .is_err()
        );
        assert!(!preview.exists());
        std::fs::write(
            legacy.join("config.json"),
            br#"{
                "lhm_url":"http://legacy.invalid:8888",
                "openrgb_enabled":false,
                "openrgb_host":"old.invalid",
                "openrgb_port":8123,
                "fan_failsafe_duty":63,
                "fan_channels":{"/legacy/control/1":{"mode":"steady","duty":57}}
            }"#,
        )
        .unwrap();
        let (restored, _) = import_settings(
            SettingsImport::Python(&legacy),
            &mut writer,
            &local,
            Some(&trial),
            false,
        )
        .unwrap();
        assert_eq!(restored.settings.lhm_url, local.settings.lhm_url);
        assert_eq!(
            restored.settings.openrgb_enabled,
            local.settings.openrgb_enabled
        );
        assert_eq!(restored.settings.openrgb_host, local.settings.openrgb_host);
        assert_eq!(restored.settings.openrgb_port, local.settings.openrgb_port);
        assert_eq!(restored.fan_channels, local.fan_channels);
        assert_eq!(restored.settings.fan_failsafe_duty, 63);
        assert_eq!(restored.scene.brightness, 27);
        assert_eq!(writer.store().load_or_default(), restored);
        let backup = preview.join(system::RIG_RECOVERY_FILE);
        assert_eq!(system::import_rig_bundle(&backup).unwrap(), expected);
        let (undo, _) = import_settings(
            SettingsImport::Rig(backup.to_str().unwrap()),
            &mut writer,
            &restored,
            None,
            false,
        )
        .unwrap();
        assert_eq!(undo, expected);
        assert_eq!(writer.store().load_or_default(), expected);
        // A legacy directory containing only addresses has nothing to apply.
        // Refusing it must leave the previous recovery copy intact.
        std::fs::write(
            legacy.join("config.json"),
            br#"{"lhm_url":"http://legacy.invalid:8888","openrgb_port":8123}"#,
        )
        .unwrap();
        assert!(
            import_settings(
                SettingsImport::Python(&legacy),
                &mut writer,
                &undo,
                None,
                false
            )
            .is_err()
        );
        assert_eq!(system::import_rig_bundle(&backup).unwrap(), restored);
        assert_eq!(
            std::fs::read(root.join("config.json")).unwrap(),
            b"primary settings"
        );
        assert_eq!(
            std::fs::read(root.join(system::RIG_RECOVERY_FILE)).unwrap(),
            b"primary recovery"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rig_bundle_invalid_input_and_failed_recovery_do_not_change_settings() {
        let dir = std::env::temp_dir().join(format!("airglow_rig_blocked_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut writer = ConfigStore::new(&dir).into_writer();
        let mut local = AppConfig::default();
        local.scene.brightness = 9;
        writer.save_sync(&local).unwrap();
        let recovery = dir.join(system::RIG_RECOVERY_FILE);
        let source = dir.join("config-to-import.json");
        std::fs::write(&source, b"{").unwrap();
        std::fs::write(&recovery, b"earlier recovery").unwrap();
        let source = source.to_str().unwrap();
        assert!(
            import_settings(
                SettingsImport::Rig(source),
                &mut writer,
                &local,
                None,
                false
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&recovery).unwrap(), b"earlier recovery");
        std::fs::remove_file(&recovery).unwrap();
        std::fs::create_dir(&recovery).unwrap();
        std::fs::write(source, serde_json::to_vec(&AppConfig::default()).unwrap()).unwrap();
        let legacy = dir.join("legacy");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("config.json"), br#"{"fan_failsafe_duty":71}"#).unwrap();
        for request in [SettingsImport::Rig(source), SettingsImport::Python(&legacy)] {
            let err = import_settings(request, &mut writer, &local, None, false).unwrap_err();
            assert!(err.to_string().contains("recovery copy"));
            assert_eq!(writer.store().load_or_default(), local);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rig_bundle_engine_commits_only_after_recovery_and_includes_pending_edits() {
        let dir = std::env::temp_dir().join(format!("airglow_rig_command_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let backup = dir.join(system::RIG_RECOVERY_FILE);
        std::fs::create_dir(&backup).unwrap();
        let mut cfg = AppConfig {
            auto_check_updates: false,
            automations_paused: true,
            ..AppConfig::default()
        };
        cfg.settings.lhm_url.clear();
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.scene.brightness = 71;
        let source = system::export_rig_bundle_to_dir(&cfg, &dir).unwrap();
        let request = || EngineCommand::ImportRigBundle(source.display().to_string());
        let mut handle = spawn_test_engine(&dir, cfg);
        handle.send(EngineCommand::SetBrightness(34)).unwrap();
        handle.send(request()).unwrap();
        let failed = wait_for_snapshot(&handle, Duration::from_secs(3), |snap| {
            snap.last_notice
                .as_deref()
                .is_some_and(|s| s.contains("recovery copy"))
        });
        assert_eq!(failed.config.scene.brightness, 34);
        assert!(
            failed
                .last_notice
                .as_deref()
                .unwrap()
                .contains("recovery copy")
        );

        std::fs::remove_dir(&backup).unwrap();
        handle.send(EngineCommand::SetBrightness(28)).unwrap();
        handle.send(request()).unwrap();
        let saved = wait_for_snapshot(&handle, Duration::from_secs(3), |snap| {
            snap.config.scene.brightness == 71
        });
        handle.shutdown();
        assert_eq!(saved.config.scene.brightness, 71);
        assert_eq!(
            system::import_rig_bundle(&backup).unwrap().scene.brightness,
            28
        );
        assert_eq!(
            ConfigStore::new(&dir).load_or_default().scene.brightness,
            71
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn overview_tile_and_workspace_capacity_failures_report_limits_instead_of_success() {
        let dir =
            std::env::temp_dir().join(format!("airglow_engine_tile_limit_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        for i in 1..12 {
            cfg.create_workspace(&format!("Layout {i}"), None).unwrap();
        }
        for _ in cfg.active_workspace().tiles.len()..36 {
            cfg.add_overview_tile(OverviewTileKind::NetUp).unwrap();
        }
        let full = cfg.active_workspace().clone();
        let mut handle = spawn_test_engine(&dir, cfg);
        handle
            .send(EngineCommand::AddOverviewTile(OverviewTileKind::NetDown))
            .unwrap();
        let expected = crate::config::OverviewWorkspace::tile_limit_message();
        let snapshot = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.last_notice.as_deref() == Some(expected.as_str())
        });
        handle
            .send(EngineCommand::CreateWorkspace {
                name: "Overflow".into(),
                template_id: Some("gaming".into()),
            })
            .unwrap();
        let workspace_limit = AppConfig::workspace_limit_message();
        let after = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.last_notice.as_deref() == Some(workspace_limit.as_str())
        });
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(snapshot.last_notice, Some(expected));
        assert_eq!(snapshot.config.active_workspace(), &full);
        assert_eq!(after.last_notice, Some(workspace_limit));
        assert_eq!(after.config.overview_workspaces.len(), 12);
        assert_eq!(after.config.active_workspace(), &full);
    }

    #[test]
    fn physical_layout_updates_live_frames_and_cancel_restores_only_geometry() {
        use crate::geometry::{LayoutEdit, PcPreset, PlacementEdit};
        let dir = std::env::temp_dir().join(format!("airglow_physical_layout_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut cfg = AppConfig {
            auto_check_updates: false,
            automations_paused: true,
            ..AppConfig::default()
        };
        cfg.settings.lhm_url.clear();
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        let start = cfg.layout_snapshot();
        let original = cfg.zones.clone();
        let mut handle = spawn_test_engine(&dir, cfg);
        let send = |edit| handle.send(EngineCommand::EditLayout(edit)).unwrap();
        send(LayoutEdit::Apply(PcPreset::RightGlass));
        let applied = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.config.pc_layout.is_some());
        send(LayoutEdit::Adjust {
            zone_id: original[0].id.clone(),
            edit: PlacementEdit::X(0.37),
        });
        let moved = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
            s.frames[0].layout.center().0 == 0.37
        });
        handle.send(EngineCommand::SetBrightness(43)).unwrap();
        send(LayoutEdit::Restore(start));
        let restored = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
            s.config.pc_layout.is_none() && s.config.scene.brightness == 43
        });
        handle.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(applied.config.pc_layout.unwrap().preset, PcPreset::RightGlass);
        assert_eq!(moved.frames[0].layout.center().0, 0.37);
        assert_eq!(moved.frames[0].layout, moved.config.zones[0].layout);
        assert_ne!(applied.frames[0].canvas_pos, moved.frames[0].canvas_pos);
        assert!(Arc::ptr_eq(&applied.frames[1].canvas_pos, &moved.frames[1].canvas_pos));
        assert_eq!(restored.config.zones, original);
        assert!(restored.config.pc_layout.is_none());
        assert_eq!(restored.config.scene.brightness, 43);
        for (frame, zone) in restored.frames.iter().zip(&original) {
            assert_eq!(frame.layout, zone.layout);
            assert_eq!(frame.canvas_pos, ZoneGeometry::from_layout(zone).canvas_pos);
        }
    }

    #[test]
    fn auto_zone_discovery_replaces_sample_zones_preserves_custom_and_dedups_hid() {
        use crate::devices::{ASUS_AURA_19AF_PID, ASUS_VID, NZXT_CONTROL_HUB_PID, NZXT_VID};
        use crate::openrgb::{OpenRgbZoneInfo, OpenRgbZoneType};

        let mut cfg = AppConfig::default();
        assert!(geometry::is_sample_case_zones(&cfg.zones));

        let hid_specs = vec![
            HidControllerSpec {
                id: "nzxt-2022".to_string(),
                path_alias: None,
                name: "NZXT Control Hub".to_string(),
                vid: NZXT_VID,
                pid: NZXT_CONTROL_HUB_PID,
                rgb_channels: 3,
                fan_ports: 5,
                online: true,
                is_nzxt: true,
                is_asus_aura: false,
                aura_onboard_leds: 0,
            },
            HidControllerSpec {
                id: "asus-19af".to_string(),
                path_alias: None,
                name: "ASUS Aura USB".to_string(),
                vid: ASUS_VID,
                pid: ASUS_AURA_19AF_PID,
                rgb_channels: 3,
                fan_ports: 0,
                online: true,
                is_nzxt: false,
                is_asus_aura: true,
                aura_onboard_leds: 0,
            },
        ];
        let orgb_meta = vec![
            // Duplicate of active native ASUS Aura HID -> must be deduplicated
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 0,
                device_type: 0,
                name: "ASUS AURA LED Controller".to_string(),
                slug: "asus-aura-led-controller".to_string(),
                vendor: "ASUS".to_string(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: r"HID: \\?\hid#vid_0b05&pid_19af&mi_02#7&1234".to_string(),
                location_key: "loc-1234".to_string(),
                led_count: 40,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "ARGB 1".to_string(),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 40,
                    leds_min: 0,
                    leds_max: 120,
                    start_led: 0,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((ASUS_VID, ASUS_AURA_19AF_PID)),
                remote_sdk: false,
            },
            // Distinct OpenRGB peripheral -> must be synthesized
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 1,
                device_type: 5,
                name: "Keychron K2 HE".to_string(),
                slug: "keychron-k2-he".to_string(),
                vendor: "Keychron".to_string(),
                description: String::new(),
                version: String::new(),
                serial: "KB001".to_string(),
                location: r"HID: \\?\hid#vid_3434&pid_0a21#...".to_string(),
                location_key: "kb001".to_string(),
                led_count: 84,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "Keyboard".to_string(),
                    zone_type: OpenRgbZoneType::Matrix,
                    led_count: 84,
                    leds_min: 84,
                    leds_max: 84,
                    start_led: 0,
                    matrix_rows: 6,
                    matrix_cols: 16,
                    matrix_map: vec![0, 1, 2, 3],
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((0x3434, 0x0A21)),
                remote_sdk: false,
            },
        ];

        // 1. Fresh install with sample zones: replaces sample zones cleanly and dedups Aura
        let change = apply_discovered_hardware_zones(
            &mut cfg.zones,
            &hid_specs,
            &orgb_meta,
            &cfg.dismissed_zone_ids,
            false,
        )
        .expect("expected sample zones to be replaced");
        assert!(change.replaced_samples);
        assert!(!geometry::is_sample_case_zones(&cfg.zones));
        assert!(cfg.zones.iter().any(|z| z.id == "nzxt-hub/ch1"));
        assert!(cfg.zones.iter().any(|z| z.id == "asus-aura/argb1"));
        assert!(
            cfg.zones
                .iter()
                .any(|z| z.id == "openrgb:keychron-k2-he:kb001/z0")
        );
        assert!(
            !cfg.zones
                .iter()
                .any(|z| z.id.starts_with("openrgb:asus-aura")),
            "native HID ASUS Aura must not also be synthesized as OpenRGB zone"
        );

        // 2. User customizes an existing zone and removes one zone; new controller appends without
        // clobbering or respawning the removed zone
        cfg.zones[0].name = "My Custom Front Fans".to_string();
        cfg.zones.retain(|z| z.id != "nzxt-hub/ch3");
        assert!(cfg.dismiss_zone_id("nzxt-hub/ch3"));

        let mut orgb_with_ram = orgb_meta;
        orgb_with_ram.push(OpenRgbControllerMeta {
            link: Default::default(),
            index: 2,
            device_type: 1,
            name: "Corsair Dominator".to_string(),
            slug: "corsair-dominator".to_string(),
            vendor: "Corsair".to_string(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: "I2C: SMBus slot 0".to_string(),
            location_key: "i2c-smbus-slot-0".to_string(),
            led_count: 12,
            zones: vec![OpenRgbZoneInfo {
                setup: Default::default(),
                index: 0,
                name: "RAM".to_string(),
                zone_type: OpenRgbZoneType::Linear,
                led_count: 12,
                leds_min: 12,
                leds_max: 12,
                start_led: 0,
                matrix_rows: 0,
                matrix_cols: 0,
                matrix_map: Vec::new(),
            }],
            active_mode: 0,
            direct_mode_index: Some(0),
            has_direct_mode: true,
            usb_vid_pid: None,
            remote_sdk: false,
        });

        let append = apply_discovered_hardware_zones(
            &mut cfg.zones,
            &hid_specs,
            &orgb_with_ram,
            &cfg.dismissed_zone_ids,
            false,
        )
        .expect("expected new RAM zone to be appended");
        assert!(!append.replaced_samples);
        assert_eq!(append.added_count, 1);
        assert_eq!(cfg.zones[0].name, "My Custom Front Fans");
        assert!(
            !cfg.zones.iter().any(|z| z.id == "nzxt-hub/ch3"),
            "explicitly removed zone must not be re-added automatically"
        );
        assert!(
            cfg.zones
                .iter()
                .any(|z| z.id == "openrgb:corsair-dominator:i2c-smbus-slot-0/z0")
        );

        // 2b. Explicit RediscoverZones clears dismissed_zone_ids and restores omitted/removed zones
        assert!(cfg.clear_dismissed_zone_ids());
        let restored = apply_discovered_hardware_zones(
            &mut cfg.zones,
            &hid_specs,
            &orgb_with_ram,
            &cfg.dismissed_zone_ids,
            true,
        )
        .expect("explicit rediscovery must restore dismissed nzxt-hub/ch3");
        assert_eq!(restored.added_count, 1);
        assert!(cfg.zones.iter().any(|z| z.id == "nzxt-hub/ch3"));

        // 3. HID + OpenRGB route filter removes native-HID slots even on legacy routed configs
        let raw_routes = OpenRgbZoneRoutes {
            session_id: 0,
            has_openrgb_zones: true,
            routes: vec![(0, vec![0]), (1, vec![1])],
            route_zones: vec![(0, vec![(0, 0)]), (1, vec![(0, 1)])],
            skip_fallback: vec![true, false],
        };
        let filtered = filter_openrgb_routes_for_hid(raw_routes);
        assert_eq!(filtered.routes, vec![(1, vec![1])]);
        assert_eq!(filtered.route_zones, vec![(1, vec![(0, 1)])]);
        assert_eq!(filtered.skip_fallback, vec![true, false]);
    }

    #[test]
    fn migrated_config_with_omitted_aura_header_and_rtx5080_is_untouched_by_auto_discovery() {
        use crate::devices::{ASUS_AURA_19AF_PID, ASUS_VID};
        use crate::openrgb::{OpenRgbZoneInfo, OpenRgbZoneType};

        let rtx_loc = "I2C: Nvidia NvAPI I2C on GPU 0, address 0x75";
        let rtx_loc_key = crate::openrgb::slugify(rtx_loc);
        assert_eq!(rtx_loc_key, "i2c-nvidia-nvapi-i2c-on-gpu-0-address-0x75");

        // Migrated user config: ASUS Aura ARGB 1 & 2 (intentionally omitting ARGB 3!)
        // plus custom-named RTX 5080 OpenRGB zones z0..z3.
        let mut migrated_zones = vec![
            ZoneConfig {
                id: "asus-aura/argb1".to_string(),
                name: "Motherboard Strip".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 20,
                    x: 0.50,
                    y: 0.40,
                    angle: 0.0,
                    length: 0.5,
                    reverse: false,
                },
            },
            ZoneConfig {
                id: "asus-aura/argb2".to_string(),
                name: "Case Underglow".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 24,
                    x: 0.60,
                    y: 0.85,
                    angle: 0.0,
                    length: 0.7,
                    reverse: false,
                },
            },
        ];
        for (i, label) in ["Right fan", "Left fan", "Center fan", "Side"]
            .into_iter()
            .enumerate()
        {
            migrated_zones.push(ZoneConfig {
                id: format!("openrgb:gigabyte-geforce-rtx-5080-gaming-oc:{rtx_loc_key}/z{i}"),
                name: label.to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 8,
                    x: 0.65 + i as f32 * 0.1,
                    y: 0.62,
                    angle: 0.0,
                    length: 0.2,
                    reverse: false,
                },
            });
        }
        let snapshot_before = migrated_zones.clone();

        let hid_specs = vec![HidControllerSpec {
            id: "asus-19af".to_string(),
            path_alias: None,
            name: "ASUS Aura USB".to_string(),
            vid: ASUS_VID,
            pid: ASUS_AURA_19AF_PID,
            rgb_channels: 3,
            fan_ports: 0,
            online: true,
            is_nzxt: false,
            is_asus_aura: true,
            aura_onboard_leds: 0,
        }];
        let orgb_meta = vec![OpenRgbControllerMeta {
            link: Default::default(),
            index: 0,
            device_type: 1,
            name: "Gigabyte GeForce RTX 5080 Gaming OC".to_string(),
            slug: "gigabyte-geforce-rtx-5080-gaming-oc".to_string(),
            vendor: "Gigabyte".to_string(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: rtx_loc.to_string(),
            location_key: rtx_loc_key,
            led_count: 32,
            zones: (0..4)
                .map(|idx| OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: idx,
                    name: format!("Zone {idx}"),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 8,
                    leds_min: 8,
                    leds_max: 8,
                    start_led: idx * 8,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                })
                .collect(),
            active_mode: 0,
            direct_mode_index: Some(0),
            has_direct_mode: true,
            usb_vid_pid: None,
            remote_sdk: false,
        }];

        // Automatic background discovery must leave the migrated config 100% untouched
        let auto_change = apply_discovered_hardware_zones(
            &mut migrated_zones,
            &hid_specs,
            &orgb_meta,
            &[],
            false,
        );
        assert!(
            auto_change.is_none(),
            "automatic discovery must not duplicate RTX 5080 zones or respawn omitted asus-aura/argb3"
        );
        assert_eq!(migrated_zones, snapshot_before);

        // Explicit RediscoverZones restores omitted asus-aura/argb3 without duplicating RTX 5080
        let explicit_change = apply_discovered_hardware_zones(
            &mut migrated_zones,
            &hid_specs,
            &orgb_meta,
            &[],
            true,
        )
        .expect("explicit rediscover should restore omitted asus-aura/argb3");
        assert_eq!(explicit_change.added_count, 1);
        assert!(migrated_zones.iter().any(|z| z.id == "asus-aura/argb3"));
        assert_eq!(
            migrated_zones
                .iter()
                .filter(|z| z.id.starts_with("openrgb:gigabyte-geforce-rtx-5080-gaming-oc:"))
                .count(),
            4
        );
    }

    #[test]
    fn remove_zone_persists_dismissed_id_across_reload_and_rediscover_clears_it() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_dismissed_zone_persist_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.zones = vec![
            ZoneConfig {
                id: "nzxt-hub/ch1".to_string(),
                name: "NZXT Ch 1".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 12,
                    x: 0.4,
                    y: 0.4,
                    angle: 0.0,
                    length: 0.4,
                    reverse: false,
                },
            },
            ZoneConfig {
                id: "nzxt-hub/ch2".to_string(),
                name: "NZXT Ch 2".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 12,
                    x: 0.8,
                    y: 0.4,
                    angle: 0.0,
                    length: 0.4,
                    reverse: false,
                },
            },
        ];

        let mut handle = spawn_test_engine(&dir, cfg);
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);

        // Remove nzxt-hub/ch2 -> persisted into config.dismissed_zone_ids on disk
        handle
            .send(EngineCommand::RemoveZone("nzxt-hub/ch2".to_string()))
            .expect("send RemoveZone");
        let s_rm = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.config.zones.len() == 1
                && s.config
                    .dismissed_zone_ids
                    .iter()
                    .any(|id| id == "nzxt-hub/ch2")
        });
        assert_eq!(s_rm.config.zones.len(), 1);
        assert_eq!(
            s_rm.config.dismissed_zone_ids,
            vec!["nzxt-hub/ch2".to_string()]
        );

        // Clean shutdown flushes config to disk; reload simulates an app restart
        handle.shutdown();
        let mut reloaded = ConfigStore::new(&dir).load_or_default();
        assert_eq!(reloaded.zones.len(), 1);
        assert_eq!(reloaded.dismissed_zone_ids, vec!["nzxt-hub/ch2".to_string()]);

        // Automatic background discovery after restart must NOT respawn dismissed nzxt-hub/ch2
        let hid_specs = vec![HidControllerSpec {
            id: "nzxt-2022".to_string(),
            path_alias: None,
            name: "NZXT Control Hub".to_string(),
            vid: crate::devices::NZXT_VID,
            pid: crate::devices::NZXT_CONTROL_HUB_PID,
            rgb_channels: 2,
            fan_ports: 5,
            online: true,
            is_nzxt: true,
            is_asus_aura: false,
            aura_onboard_leds: 0,
        }];
        assert!(
            apply_discovered_hardware_zones(
                &mut reloaded.zones,
                &hid_specs,
                &[],
                &reloaded.dismissed_zone_ids,
                false,
            )
            .is_none(),
            "dismissed zone must never respawn on automatic discovery after restart"
        );

        // Restart engine from disk and send RediscoverZones -> clears persisted dismissed_zone_ids
        let mut handle2 = spawn_test_engine(&dir, reloaded);
        let _ = wait_for_snapshot(&handle2, Duration::from_secs(2), |s| s.tick_count >= 1);
        handle2
            .send(EngineCommand::RediscoverZones)
            .expect("send RediscoverZones");
        let s_redisc = wait_for_snapshot(&handle2, Duration::from_secs(2), |s| {
            s.config.dismissed_zone_ids.is_empty()
        });
        assert!(s_redisc.config.dismissed_zone_ids.is_empty());
        handle2.shutdown();

        let reloaded2 = ConfigStore::new(&dir).load_or_default();
        assert!(reloaded2.dismissed_zone_ids.is_empty());

        // And explicit rediscover restores nzxt-hub/ch2 cleanly
        let mut zones_after = reloaded2.zones.clone();
        let restored = apply_discovered_hardware_zones(
            &mut zones_after,
            &hid_specs,
            &[],
            &reloaded2.dismissed_zone_ids,
            true,
        )
        .expect("explicit rediscover must restore previously dismissed zone");
        assert_eq!(restored.added_count, 1);
        assert!(zones_after.iter().any(|z| z.id == "nzxt-hub/ch2"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_suspend_and_resume_honor_lights_off_on_sleep_and_shutdown_blacks_out() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_power_lifecycle_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.settings.lights_off_on_sleep = true;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.scene.on = true;
        cfg.scene.effect = EffectId::Solid;

        let mut handle = spawn_test_engine(&dir, cfg);
        let s0 = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);
        assert!(s0.effective_scene.on);
        assert!(s0.config.scene.on);

        // lights_off_on_sleep = true -> SystemSuspend turns off effective scene without mutating config.scene.on
        handle
            .send(EngineCommand::SystemSuspend)
            .expect("send SystemSuspend");
        let s_susp = wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.effective_scene.on);
        assert!(!s_susp.effective_scene.on);
        assert!(
            s_susp.config.scene.on,
            "SystemSuspend must preserve user config.scene.on"
        );
        assert!(
            s_susp
                .frames
                .iter()
                .all(|f| f.colors.iter().all(|&c| c == [0, 0, 0])),
            "suspended blackout must render all LEDs dark"
        );

        // SystemResume restores effective scene cleanly
        handle
            .send(EngineCommand::SystemResume)
            .expect("send SystemResume");
        let s_res = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.effective_scene.on);
        assert!(s_res.effective_scene.on);

        // Disable lights_off_on_sleep -> SystemSuspend must leave lights ON
        let mut settings = s_res.config.settings.clone();
        settings.lights_off_on_sleep = false;
        handle
            .send(EngineCommand::UpdateSettings(settings))
            .expect("send UpdateSettings");
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            !s.config.settings.lights_off_on_sleep
        });
        handle
            .send(EngineCommand::SystemSuspend)
            .expect("send SystemSuspend with lights_off_on_sleep=false");
        let s_stay = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.activity_log
                .iter()
                .any(|e| e.text == "System suspending")
        });
        assert!(
            s_stay.effective_scene.on,
            "SystemSuspend must keep lights on when lights_off_on_sleep is false"
        );

        // SystemShutdown blacks out lights even when lights_off_on_sleep is false
        handle
            .send(EngineCommand::SystemShutdown)
            .expect("send SystemShutdown");
        let s_down = wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.effective_scene.on);
        assert!(!s_down.effective_scene.on);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_cooling_session_removes_saved_session_and_surfaces_load_errors() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_cooling_delete_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut handle = spawn_test_engine(&dir, cfg.clone());
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);

        handle
            .send(EngineCommand::StartCoolingRecording)
            .expect("start cooling");
        let s_rec = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.cooling_recording);
        assert!(s_rec.cooling_recording);

        handle
            .send(EngineCommand::StopCoolingRecording)
            .expect("stop cooling");
        let s_saved = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            !s.cooling_recording && s.cooling_session_count == 1
        });
        assert_eq!(s_saved.cooling_session_count, 1);
        assert!(s_saved.cooling_last_error.is_none());
        let sess_id = s_saved.cooling_sessions[0].id.clone();

        handle
            .send(EngineCommand::DeleteCoolingSession(sess_id))
            .expect("delete cooling session");
        let s_del = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.cooling_session_count == 0
        });
        assert_eq!(s_del.cooling_session_count, 0);
        assert!(s_del.cooling_sessions.is_empty());
        assert_eq!(
            s_del.last_notice.as_deref(),
            Some("Deleted cooling recording.")
        );
        handle.shutdown();

        // Corrupt cooling-sessions.json must surface `cooling_last_error` in EngineSnapshot
        std::fs::write(dir.join("cooling-sessions.json"), "{not valid json").unwrap();
        let mut handle2 = spawn_test_engine(&dir, cfg);
        let s_err = wait_for_snapshot(&handle2, Duration::from_secs(2), |s| {
            s.cooling_last_error.is_some()
        });
        assert!(
            s_err
                .cooling_last_error
                .as_deref()
                .is_some_and(|m| m.contains("Cooling history could not be read")),
            "expected cooling load_error to surface in snapshot, got {:?}",
            s_err.cooling_last_error
        );

        handle2.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_linux_readings_never_authorize_an_automatic_fan_sweep() {
        let sample = SensorSnapshot {
            online: true,
            native: Some(crate::sensors::NativeSensorStatus::default()),
            cpu_temp: Some(50.0),
            gpu_temp: Some(45.0),
            ..SensorSnapshot::default()
        };
        let rpms = [("CPU Fan".to_owned(), 1220)];
        let cfg = AppConfig::default();
        assert!(fan_sample_live(&sample, false));
        let Err(message) = build_fan_tune_plan(&cfg, &sample, false, &rpms) else {
            panic!("native sensor data must leave auto-tune disabled");
        };
        assert!(message.contains("Linux sensors"));
        assert!(!message.contains("LibreHardwareMonitor"));
    }

    #[test]
    fn sdk_first_frame_failures_do_not_start_a_tight_reconnect_loop() {
        let mut retried = false;
        assert_eq!(sdk_disconnect_delay(&mut retried), Duration::ZERO);
        for _ in 0..10 {
            assert_eq!(sdk_disconnect_delay(&mut retried), HW_RESCAN_RETRY_INTERVAL);
        }
        retried = false;
        assert_eq!(sdk_disconnect_delay(&mut retried), Duration::ZERO);
    }

    #[test]
    fn sdk_startup_is_fast_but_an_empty_reply_never_counts_as_a_device() {
        let mut status = OpenRgbStatus {
            starting: true,
            connected: false,
            controller_count: 0,
            message: String::new(),
            controllers: Vec::new(),
        };
        assert!(sdk_rescan_interval(&status) < Duration::from_secs(1));
        status.starting = false;
        assert_eq!(sdk_rescan_interval(&status), HW_RESCAN_RETRY_INTERVAL);
        status.connected = true;
        assert_eq!(sdk_rescan_interval(&status), HW_KEEPALIVE_INTERVAL);
        assert!(!status.has_controllers());
        assert!(!compute_has_real_hardware(&[], &status, &SensorSnapshot::default()));
        status.controller_count = 1;
        assert!(status.has_controllers());
        assert!(compute_has_real_hardware(&[], &status, &SensorSnapshot::default()));
    }

    #[test]
    fn fan_tune_sweep_never_changes_the_normal_ramp_or_unswept_outputs() {
        let start = Instant::now();
        let tested = ["fan", TUNE_HUB_ID]
            .into_iter()
            .map(|id| TuneChannelSpec {
                id: id.into(),
                name: id.into(),
            })
            .collect();
        let mut tune = FanTune::start(tested, 1, start);
        let mut input = TuneInputs {
            fresh: true,
            sensors_ok: true,
            fan_temp: Some(45.0),
            hottest: Some(45.0),
            power_w: Some(55.0),
            rpms: vec![("fan".into(), Some(980)), (TUNE_HUB_ID.into(), Some(1050))],
            ..TuneInputs::default()
        };
        let settings = AppSettings::default();
        let mut ramp = FanRamp::new();
        let mut hub_test = None;
        for second in 0..180 {
            let now = start + Duration::from_secs(second);
            tune.tick(&input, now);
            if tune.stage() != FanTuneStage::Sweep {
                continue;
            }
            let duty = tune.duty_for("fan").unwrap();
            for _ in 0..30 {
                let out = FanOutputs::step(&mut ramp, 70.0, 0.033, &settings, false, Some(&tune));
                let mut ids = Vec::new();
                assert_eq!(out.curve_header("fan", "Fan 1", false, &mut ids), duty);
                assert_eq!(out.curve_header("pump", "Fan 2", true, &mut ids), 70);
                assert_eq!(out.curve_header("unswept", "Fan 3", false, &mut ids), 70);
                assert_eq!(ids, ["fan"]);
                assert_eq!(out.usb_hub(true, &mut hub_test, None), duty);
                assert_eq!(out.usb_hub(false, &mut None, None), 70);
                assert_eq!(ramp.current_u8(), Some(70));
            }
            if duty == 20 {
                let mut hot_ramp = ramp.clone();
                let hot =
                    FanOutputs::step(&mut hot_ramp, 70.0, 0.033, &settings, true, Some(&tune));
                assert_eq!(hot.curve_header("fan", "Fan 1", false, &mut Vec::new()), 100);
                assert_eq!(hot.usb_hub(true, &mut None, None), 100);
                let cached = SensorSnapshot {
                    lhm_connected: true,
                    is_cached_fallback: true,
                    cpu_temp: Some(45.0),
                    ..SensorSnapshot::default()
                };
                input.fresh = false;
                input.sensors_ok = fan_sample_live(&cached, false);
                assert!(tune.tick(&input, now + Duration::from_millis(33)));
                assert_eq!(tune.stage(), FanTuneStage::Stopped);
                let out = FanOutputs::step(&mut ramp, 70.0, 0.033, &settings, false, Some(&tune));
                assert_eq!(out.curve_header("fan", "Fan 1", false, &mut Vec::new()), 70);
                assert_eq!(out.usb_hub(true, &mut hub_test, Some(85)), 85);
                let mut high = Some(100);
                assert_eq!(out.usb_hub(true, &mut high, Some(60)), 100);
                assert_eq!(out.usb_hub(true, &mut high, Some(60)), 100);
                assert_eq!(out.usb_hub(false, &mut None, Some(85)), 70);
                assert_eq!(out.usb_hub(true, &mut hub_test, None), 70);
                assert_eq!(hub_test, None);
                return;
            }
        }
        panic!("sweep never reached its lowest duty");
    }

    #[test]
    fn fan_tune_plan_excludes_ambiguous_headers_and_preserves_no_rpm_fan_curves() {
        let mut cfg = AppConfig::default();
        let mut sample = SensorSnapshot {
            lhm_connected: true,
            cpu_temp: Some(45.0),
            ..SensorSnapshot::default()
        };
        for (i, (name, rpm, is_pump)) in [
            ("AIO", Some(2000), false),
            ("Pump Fan", Some(1900), false),
            ("Fan #3", Some(2300), true),
            ("LED", None, false),
            ("Rear", Some(1000), false),
            ("Header 1", None, false),
            ("CPU_FAN", None, false),
            ("AIO Fan", Some(1100), false),
        ].into_iter().enumerate() {
            let id = format!("/lpc/test/control/{i}");
            cfg.fan_channels.insert(id.clone(), FanChannelMode::Curve);
            sample.lhm_fan_channels.push(crate::sensors::LhmFanReading {
                id, name: name.into(), hardware: "Board".into(),
                fan_id: rpm.map(|_| format!("/lpc/test/fan/{i}")),
                rpm, duty: Some(55.0), is_pump,
            });
            if i < 6 {
                assert!(build_fan_tune_plan(&cfg, &sample, false, &[]).is_err(), "{name}");
            } else {
                let (tested, untested, _) = build_fan_tune_plan(&cfg, &sample, false, &[]).unwrap();
                assert_eq!(untested, 1, "the named CPU fan has no tachometer");
                assert_eq!(tested.len(), i - 6);
                if let Some(channel) = tested.first() {
                    assert_eq!(channel.name, "AIO Fan");
                }
            }
        }
    }

    #[test]
    fn tune_enrollment_tracks_only_eligible_headers_and_their_tachometers() {
        let mut cfg = AppConfig::default();
        let mut sample = SensorSnapshot::default();
        for (id, name, mode) in [
            ("fan", "CPU_FAN", FanChannelMode::Curve),
            ("quiet", "Fan 2", FanChannelMode::Curve),
            ("pump", "AIO Pump", FanChannelMode::Curve),
            ("manual", "SYS_FAN", FanChannelMode::Steady { duty: 80 }),
        ] {
            cfg.fan_channels.insert(id.into(), mode);
            sample.lhm_fan_channels.push(crate::sensors::LhmFanReading {
                id: id.into(), name: name.into(), hardware: "Board".into(),
                fan_id: (id == "fan").then(|| "/fan/0".into()),
                rpm: (id == "fan").then_some(1250), duty: Some(55.0), is_pump: false,
            });
        }
        let enrolled = TuneEnrollment::capture(&cfg, &sample);
        for id in ["fan", "quiet", "pump", "manual", "absent"] {
            let errors = HashMap::from([(id.into(), "rejected".into())]);
            assert_eq!(enrolled.write_failed(&errors), matches!(id, "fan" | "quiet"));
        }
        sample.lhm_fan_channels[0].rpm = Some(0);
        assert!(enrolled == TuneEnrollment::capture(&cfg, &sample));
        sample.lhm_fan_channels[0].fan_id = Some("/fan/2".into());
        assert!(enrolled != TuneEnrollment::capture(&cfg, &sample));
        sample.lhm_fan_channels[0].fan_id = Some("/fan/0".into());
        cfg.fan_channels.insert("manual".into(), FanChannelMode::Curve);
        assert!(enrolled != TuneEnrollment::capture(&cfg, &sample));
    }

    #[test]
    fn fan_tune_thermal_stage_leaves_pumps_and_unenrolled_hubs_on_the_normal_curve() {
        let start = Instant::now();
        let now = start + Duration::from_secs(60);
        let mut tune = FanTune::start(Vec::new(), 1, start);
        tune.tick(
            &TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: Some(45.0),
                ..TuneInputs::default()
            },
            now,
        );
        tune.start_load_now(now);
        assert_eq!(tune.stage(), FanTuneStage::Thermal);
        let mut ramp = FanRamp::new();
        let out = FanOutputs::step(
            &mut ramp,
            70.0,
            0.033,
            &AppSettings::default(),
            false,
            Some(&tune),
        );
        let mut ids = Vec::new();
        assert_eq!(out.curve_header("thermal-only", "CPU_FAN", false, &mut ids), 100);
        assert_eq!(out.curve_header("pump", "Fan 2", true, &mut ids), 70);
        for name in ["AIO", "Pumpe", "Header 2", "LED", "PWM 1"] {
            assert_eq!(out.curve_header("manual", name, false, &mut ids), 70, "{name}");
        }
        assert_eq!(ids, ["thermal-only"]);
        assert_eq!(out.usb_hub(false, &mut None, None), 70);
    }

    #[test]
    fn fan_tune_lhm_requires_a_numeric_rpm_from_the_enrolled_header() {
        for (value, expected) in [
            ("1010 RPM", Some(1010)),
            ("0 RPM", Some(0)),
            ("N/A", None),
            ("-", None),
        ] {
            let body = serde_json::json!({
                "Text": "Computer",
                "Children": [{
                    "Text": "SuperIO", "HardwareId": "/lpc/0",
                    "Children": [
                        { "SensorId": "/lpc/0/fan/0", "Text": "Fan 1", "Type": "Fan", "Value": value },
                        { "SensorId": "/lpc/0/fan/1", "Text": "Fan 2", "Type": "Fan", "Value": "0 RPM" },
                        { "SensorId": "/lpc/0/control/0", "Text": "Fan 1", "Type": "Control", "Value": "30 %" }
                    ]
                }]
            });
            let sample = crate::sensors::parse_lhm_bytes(&serde_json::to_vec(&body).unwrap()).unwrap();
            assert_eq!(lhm_tune_rpm(&sample, &sample.lhm_fan_channels[0]), expected);
        }
    }

    #[test]
    fn fan_tune_hub_worker_liveness_is_independent_of_rpm_changes() {
        let start = Instant::now();
        let tick = HW_FAN_RPM_POLL_INTERVAL;
        assert_eq!(live_rpm_generation(7, None, start), None);
        assert_eq!(live_rpm_generation(7, Some(start), start + tick * 2), Some(7));
        assert_eq!(live_rpm_generation(7, Some(start), start + tick * 3), None);
        // The worker can recover with exactly the same observed fan speeds.
        let next_poll = start + tick * 4;
        assert_eq!(live_rpm_generation(7, Some(next_poll), next_poll), Some(7));
    }

    #[test]
    fn fan_tune_hub_failure_stops_only_enrolled_runs_and_accepts_real_zeroes() {
        let cfg = AppConfig::default();
        let sensors = SensorSnapshot {
            lhm_connected: true,
            cpu_temp: Some(45.0),
            ..SensorSnapshot::default()
        };
        let mut rpms = vec![("Fan 1".into(), 1000), ("Fan 2".into(), 880)];
        let (tested, untested, names) = build_fan_tune_plan(&cfg, &sensors, false, &rpms).unwrap();
        let mut tune = FanTune::start(tested, untested, Instant::now());
        assert_eq!(checked_hub_tune_rpm(&rpms, &names, &mut tune), Some(880));
        rpms[1].1 = 0;
        assert_eq!(checked_hub_tune_rpm(&rpms, &names, &mut tune), Some(0));
        assert!(tune.is_running());
        let mut disconnected = tune.clone();
        assert_eq!(checked_hub_tune_rpm(&[], &names, &mut disconnected), None);
        assert_eq!(disconnected.stage(), FanTuneStage::Stopped);
        rpms.remove(0);
        assert_eq!(checked_hub_tune_rpm(&rpms, &names, &mut tune), None);
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert!(tune.status().error.unwrap().contains("USB fan readings stopped"));
        assert!(build_fan_tune_plan(&cfg, &sensors, false, &rpms).is_err());

        let mut board_only = FanTune::start(Vec::new(), 1, Instant::now());
        assert_eq!(checked_hub_tune_rpm(&[], &[], &mut board_only), None);
        assert!(board_only.is_running());
    }

    #[test]
    fn fan_tune_preserves_the_saved_curve_until_explicit_apply() {
        let mut cfg = AppConfig::default();
        let default = cfg.active_curve.clone();
        let mut first = crate::autotune::sim::finished_run(Instant::now());
        assert!(save_first_tuned_curve(&mut cfg, &mut first));
        assert_eq!(cfg.active_curve, default);
        assert_eq!(cfg.fan_curves[TUNED_CURVE], first.result().unwrap().curve);
        assert!(first.status().saved_curve);

        // The user edited the previous proposal, then an automation selected
        // it. Finishing or dismissing another run must preserve those edits.
        let saved = vec![
            CurvePoint { temp: 30, duty: 42 },
            CurvePoint { temp: 80, duty: 95 },
        ];
        cfg.fan_curves.insert(TUNED_CURVE.to_owned(), saved.clone());
        cfg.automations = vec![AutomationRule {
            id: "fan-rule".into(),
            enabled: true,
            trigger: automations::Trigger::Locked,
            action: Action::FanCurve {
                curve: TUNED_CURVE.into(),
            },
        }];
        let status = AutomationStatus {
            active_ids: vec!["fan-rule".into()],
            fan_winner: Some("fan-rule".into()),
            ..AutomationStatus::default()
        };
        let effective =
            |cfg: &AppConfig| compute_effective(cfg, &status, false, &IpcRuntimeState::default()).1;
        assert_eq!(effective(&cfg), TUNED_CURVE);
        let mut next = crate::autotune::sim::finished_run(Instant::now());
        assert!(!save_first_tuned_curve(&mut cfg, &mut next));
        assert!(!next.status().saved_curve);
        assert_eq!(cfg.active_curve, default);
        assert_eq!(cfg.fan_curves[&effective(&cfg)], saved);
        cfg.active_curve = TUNED_CURVE.to_owned();
        assert!(!save_first_tuned_curve(&mut cfg, &mut next));
        assert_eq!(cfg.fan_curves[TUNED_CURVE], saved);

        cfg.active_curve = default;
        assert!(apply_tuned_curve(&mut cfg, None, &mut next));
        assert!(next.status().saved_curve);
        assert_eq!(cfg.active_curve, TUNED_CURVE);
        assert_eq!(cfg.fan_curves[TUNED_CURVE], next.result().unwrap().curve);
        assert_ne!(cfg.fan_curves[TUNED_CURVE], saved);
    }

    #[test]
    fn linux_hwmon_preview_and_test_workers_never_opt_into_local_devices() {
        for disabled in [true, false] {
            let mut worker = sensor_worker_poller(disabled);
            let snapshot = worker.poll_arc("", None, false, 0.0);
            assert!(snapshot.native.is_none());
            assert!(!snapshot.has_live_sensors());
        }
    }

    #[test]
    fn linux_hwmon_rpms_remain_distinct_from_control_channels_and_demo_data() {
        use crate::sensors::{NativeSensorStatus, SensorReading};
        let fan = |id: &str, value| SensorReading {
            id: format!("/linux/hwmon/{id}/fan1_input"),
            hardware: id.into(),
            hw_kind: "board".into(),
            name: "Fan 1".into(),
            sensor_type: "fan".into(),
            value,
            unit: "RPM".into(),
        };
        let mut sensors = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            cpu_temp: Some(53.0),
            readings: vec![fan("hwmon0", 0.0), fan("hwmon1", 875.0), fan("bad", f32::NAN)],
            ..SensorSnapshot::default()
        };
        let mut out = Vec::new();
        assert_eq!(
            update_display_fan_rpms(&mut out, &[], &sensors, true, 55),
            FanRpmSource::Native
        );
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].1, out[1].1), (0, 875));
        assert_ne!(out[0].0, out[1].0);
        let usb = format_hub_port_rpms(&[(0, 1000)]);
        assert_eq!(
            update_display_fan_rpms(&mut out, &usb, &sensors, true, 55),
            FanRpmSource::Usb
        );
        assert_eq!(out, usb);
        assert!(sensors.lhm_fan_channels.is_empty());
        assert!(build_fan_tune_plan(&AppConfig::default(), &sensors, false, &usb).is_err());
        sensors.readings.clear();
        assert_eq!(
            update_display_fan_rpms(&mut out, &[], &sensors, true, 55),
            FanRpmSource::None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn linux_hwmon_stale_or_incomplete_sources_cannot_clear_a_hot_component() {
        use crate::sensors::NativeSensorStatus;
        let mut thermal = ThermalGuard::default();
        let mut sample = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            cpu_temp: Some(fans::SAFETY_CORE_TEMP_C),
            gpu_temp: Some(42.0),
            gpu_hotspot: Some(fans::SAFETY_HOTSPOT_TEMP_C),
            ..SensorSnapshot::default()
        };
        assert!(fan_sample_live(&sample, false));
        assert!(!fan_sample_live(&sample, true));
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("CPU"));
        sample.cpu_temp = Some(43.0);
        sample.gpu_hotspot = Some(50.0);
        sample.native.as_mut().unwrap().cpu_missing = true;
        sample.native.as_mut().unwrap().hotspot_missing = true;
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("CPU"));
        let mut expired = Arc::new(sample.clone());
        assert!(expire_native_readings(&mut expired));
        assert!(!expire_native_readings(&mut expired));
        assert!(!expired.online && !fan_sample_live(&expired, false));
        assert!(expired.cpu_temp.is_none() && expired.gpu_temp.is_none());
        assert!(expired.native.is_some());
        thermal.observe(&expired);
        assert_eq!(thermal.reason(), Some("CPU"));
        sample.native.as_mut().unwrap().cpu_missing = false;
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("GPU hotspot"));
        sample.native.as_mut().unwrap().hotspot_missing = false;
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), None);
        let mut remote = Arc::new(SensorSnapshot {
            online: true,
            lhm_connected: true,
            ..Default::default()
        });
        assert!(!expire_native_readings(&mut remote));
        assert!(remote.lhm_connected);
    }

    #[test]
    fn fan_tune_distinguishes_matching_usb_and_motherboard_rpms_and_demo_data() {
        let mut sensors = SensorSnapshot {
            lhm_connected: true,
            cpu_temp: Some(50.0),
            lhm_fan_channels: vec![crate::sensors::LhmFanReading {
                id: "/lpc/0/control/0".into(),
                name: "Fan 1".into(),
                hardware: "Board".into(),
                fan_id: None,
                rpm: Some(900),
                duty: Some(45.0),
                is_pump: true,
            }],
            ..SensorSnapshot::default()
        };
        let mut out = Vec::new();
        let usb = format_hub_port_rpms(&[(0, 900)]);
        assert_eq!(
            update_display_fan_rpms(&mut out, &[], &sensors, true, 50),
            FanRpmSource::Motherboard
        );
        assert_eq!(out, usb);
        assert_eq!(
            update_display_fan_rpms(&mut out, &usb, &sensors, true, 50),
            FanRpmSource::Usb
        );
        assert_eq!(out, usb);
        let cfg = AppConfig::default();
        assert!(build_fan_tune_plan(&cfg, &sensors, false, &[]).is_err());
        let (tested, untested, _) = build_fan_tune_plan(&cfg, &sensors, false, &usb).unwrap();
        assert_eq!(tested.len(), 1);
        assert_eq!(tested[0].id, TUNE_HUB_ID);
        assert_eq!(untested, 0);

        sensors.lhm_connected = false;
        sensors.lhm_fan_channels.clear();
        let stopped = format_hub_port_rpms(&[(0, 0)]);
        assert_eq!(
            update_display_fan_rpms(&mut out, &stopped, &sensors, true, 50),
            FanRpmSource::Usb
        );
        assert_eq!(out, stopped);
        assert_eq!(
            update_display_fan_rpms(&mut out, &[], &sensors, true, 0),
            FanRpmSource::Demo
        );
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|(_, rpm)| *rpm == 0));
        assert_eq!(
            update_display_fan_rpms(&mut out, &[], &sensors, false, 50),
            FanRpmSource::None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn start_fan_tune_rejects_missing_temp_and_tracks_hub_port_stalls() {
        use crate::config::TempSource;
        use crate::sensors::LhmFanReading;

        let mut cfg = AppConfig::default();
        cfg.settings.temp_source = TempSource::Gpu;
        cfg.fan_channels
            .insert("/lpc/0/control/0".to_string(), FanChannelMode::Curve);

        // 1. LHM connected + curve channel present, but selected GPU temp is None -> rejected
        let sensors_missing_temp = SensorSnapshot {
            lhm_connected: true,
            cpu_temp: Some(52.0),
            gpu_temp: None,
            lhm_fan_channels: vec![LhmFanReading {
                id: "/lpc/0/control/0".to_string(),
                name: "Chassis Fan 1".to_string(),
                hardware: "SuperIO".to_string(),
                fan_id: Some("/lpc/0/fan/0".to_string()),
                rpm: Some(950),
                duty: Some(45.0),
                is_pump: false,
            }],
            ..SensorSnapshot::default()
        };
        let err = build_fan_tune_plan(&cfg, &sensors_missing_temp, false, &[])
            .expect_err("StartFanTune must reject missing fan_temp via autotune::can_start");
        assert!(
            err.to_ascii_lowercase().contains("temperature sensor"),
            "unexpected missing-temp error: {err}"
        );

        // 2. Valid temp + NZXT hub ports -> builds plan & detects 0 RPM stall on a single port
        let mut sensors_ok = sensors_missing_temp;
        sensors_ok.gpu_temp = Some(61.0);
        let initial_ports = format_hub_port_rpms(&[(0, 1200), (1, 1150)]);
        let (tested, untested, hub_names) =
            build_fan_tune_plan(&cfg, &sensors_ok, false, &initial_ports)
                .expect("valid fan tune plan");
        assert_eq!(untested, 0);
        assert!(tested.iter().any(|c| c.id == "/lpc/0/control/0"));
        assert!(tested.iter().any(|c| c.id == TUNE_HUB_ID));
        assert_eq!(hub_names, vec!["Fan 1".to_string(), "Fan 2".to_string()]);

        // Port 1 stalls to 0 RPM while Port 0 keeps spinning -> hub_min_rpm must report Some(0)
        let stalled_ports = format_hub_port_rpms(&[(0u8, 1180u16), (1u8, 0u16)]);
        assert_eq!(
            crate::autotune::hub_min_rpm(&hub_names, &stalled_ports),
            Some(0)
        );

        // Live engine StartFanTune when LHM is offline surfaces an immediate notice and stays Idle
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_tune_reject_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut live_cfg = AppConfig::default();
        live_cfg.settings.lhm_url.clear();
        live_cfg.settings.demo_mode = false;
        live_cfg.settings.openrgb_enabled = false;
        live_cfg.auto_check_updates = false;
        live_cfg.automations_paused = true;
        let mut handle = spawn_test_engine(&dir, live_cfg);
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);
        handle
            .send(EngineCommand::StartFanTune)
            .expect("send StartFanTune");
        let s_err = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.last_notice.is_some()
        });
        assert_eq!(s_err.fan_tune.stage, FanTuneStage::Idle);
        assert!(
            s_err
                .last_notice
                .as_deref()
                .is_some_and(|m| m.contains("live sensor connection")),
            "expected immediate notice on StartFanTune rejection, got {:?}",
            s_err.last_notice
        );
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_running_stale_exes_clear_when_rules_disabled() {
        use crate::automations::{Action, AutomationRule, Trigger};

        let mut cfg = AppConfig {
            automations_paused: false,
            automations: vec![
                AutomationRule {
                    id: "game-a".to_string(),
                    enabled: true,
                    trigger: Trigger::AppRunning {
                        exe: "Cyberpunk2077.exe".to_string(),
                    },
                    action: Action::LightsOff,
                },
                AutomationRule {
                    id: "game-b".to_string(),
                    enabled: true,
                    trigger: Trigger::AppRunning {
                        exe: "Blender.exe".to_string(),
                    },
                    action: Action::Dim { brightness: 40 },
                },
            ],
            ..AppConfig::default()
        };
        let mut watched = collect_watched_exes_lower(&cfg);
        let mut running: HashSet<String> = ["cyberpunk2077.exe", "blender.exe"]
            .into_iter()
            .map(str::to_string)
            .collect();

        // Disabling one AppRunning rule immediately prunes its stale exe while keeping the active one
        cfg.automations[0].enabled = false;
        let (changed, became_non_empty) =
            sync_watched_exes_and_prune_running(&cfg, &mut watched, &mut running);
        assert!(changed);
        assert!(!became_non_empty);
        assert!(!running.contains("cyberpunk2077.exe"));
        assert!(running.contains("blender.exe"));

        // Disabling all AppRunning rules clears running_exes completely
        cfg.automations[1].enabled = false;
        let (changed2, became_non_empty2) =
            sync_watched_exes_and_prune_running(&cfg, &mut watched, &mut running);
        assert!(changed2);
        assert!(!became_non_empty2);
        assert!(watched.is_empty());
        assert!(running.is_empty());

        // Re-enabling an AppRunning rule signals became_non_empty for immediate process scan
        cfg.automations[0].enabled = true;
        let (changed3, became_non_empty3) =
            sync_watched_exes_and_prune_running(&cfg, &mut watched, &mut running);
        assert!(changed3);
        assert!(became_non_empty3);
        assert_eq!(watched, vec!["cyberpunk2077.exe".to_string()]);
    }

    #[test]
    fn remove_zone_and_has_real_hardware_flags_update_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_remove_zone_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let initial_count = cfg.zones.len();
        let target_id = cfg.zones[0].id.clone();

        let mut handle = spawn_test_engine(&dir, cfg);
        let s0 = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);
        assert!(s0.using_sample_zones);

        handle
            .send(EngineCommand::RemoveZone(target_id.clone()))
            .expect("send RemoveZone");
        let s1 = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.config.zones.len() == initial_count - 1
        });
        assert_eq!(s1.config.zones.len(), initial_count - 1);
        assert!(!s1.config.zones.iter().any(|z| z.id == target_id));
        handle.shutdown();

        // Pure `compute_has_real_hardware` checks
        let offline_hid = vec![DiscoveredDevice {
            id: "nzxt-2022".to_string(),
            name: "NZXT".to_string(),
            kind: "USB HID".to_string(),
            rgb_channels: 5,
            fan_ports: 5,
            online: false,
            note: "Busy".to_string(),
        }];
        let orgb_off = OpenRgbStatus {
            starting: false,
            connected: false,
            controller_count: 0,
            message: "Offline".to_string(),
            controllers: Vec::new(),
        };
        let sensors_off = SensorSnapshot::default();
        assert!(!compute_has_real_hardware(
            &offline_hid,
            &orgb_off,
            &sensors_off
        ));

        let mut online_hid = offline_hid;
        online_hid[0].online = true;
        assert!(compute_has_real_hardware(
            &online_hid,
            &orgb_off,
            &sensors_off
        ));

        let orgb_on = OpenRgbStatus {
            starting: false,
            connected: true,
            controller_count: 1,
            message: "Connected".to_string(),
            controllers: Vec::new(),
        };
        assert!(compute_has_real_hardware(&[], &orgb_on, &sensors_off));

        let sensors_on = SensorSnapshot {
            lhm_connected: true,
            ..SensorSnapshot::default()
        };
        assert!(compute_has_real_hardware(&[], &orgb_off, &sensors_on));

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct MockSensorServer {
        url: String,
        events: Arc<Mutex<Vec<(String, Instant)>>>,
        offline: Arc<AtomicBool>,
        hold_get: Arc<AtomicBool>,
        reject_release: Arc<AtomicBool>,
        reject_duty: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        join: Option<thread::JoinHandle<()>>,
    }

    impl MockSensorServer {
        fn wait_for_event(&self, needle: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if self.events.lock().unwrap().iter().any(|(line, _)| line.contains(needle)) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "Missing {needle} in {:?}",
                    self.events.lock().unwrap()
                );
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for MockSensorServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    fn mock_sensor_server(channel: &str, temperature: u8) -> MockSensorServer {
        mock_sensor_with_rpm(channel, temperature, None)
    }

    fn mock_sensor_with_rpm(channel: &str, temperature: u8, rpm: Option<u16>) -> MockSensorServer {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM");
        let addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_srv);
        let offline = Arc::new(AtomicBool::new(false));
        let offline_bg = Arc::clone(&offline);
        let hold_get = Arc::new(AtomicBool::new(false));
        let hold_get_bg = Arc::clone(&hold_get);
        let reject_release = Arc::new(AtomicBool::new(false));
        let reject_release_bg = Arc::clone(&reject_release);
        let reject_duty = Arc::new(AtomicBool::new(false));
        let reject_duty_bg = Arc::clone(&reject_duty);
        let events = Arc::new(Mutex::new(Vec::<(String, Instant)>::new()));
        let events_bg = Arc::clone(&events);

        let mut lhm_json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 9",
                    "HardwareId": "/amdcpu/0",
                    "Children": [{
                        "Text": "Temperatures",
                        "Children": [{
                            "Text": "Core (Tctl/Tdie)",
                            "Type": "Temperature",
                            "SensorId": "/amdcpu/0/temperature/0",
                            "Value": format!("{temperature}.0 °C")
                        }]
                    }]
                },
                {
                    "Text": "Motherboard",
                    "HardwareId": "/lpc/nct6798d",
                    "Children": [{
                        "Text": "Controls",
                        "Children": [{
                            "Text": "Fan #1",
                            "Type": "Control",
                            "SensorId": channel,
                            "Value": "40.0 %"
                        }]
                    }]
                }
            ]
        });
        if let Some(rpm) = rpm {
            lhm_json["Children"][1]["Children"].as_array_mut().unwrap().push(serde_json::json!({
                "Text": "Fan #1", "Type": "Fan", "SensorId": "/lpc/nct6798d/fan/0",
                "Value": format!("{rpm} RPM")
            }));
        }
        let lhm_json = lhm_json.to_string();

        let srv = thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let mut buf = [0u8; 4096];
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let _ = stream.set_nonblocking(false);
                        if let Ok(n) = stream.read(&mut buf)
                            && n > 0
                        {
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let first_line = req.lines().next().unwrap_or("").to_string();
                            let body = if first_line.starts_with("POST ") {
                                let reject = if first_line.contains("value=null") {
                                    reject_release_bg.load(Ordering::Acquire)
                                } else {
                                    reject_duty_bg.load(Ordering::Acquire)
                                };
                                events_bg.lock().unwrap().push((first_line, Instant::now()));
                                if reject {
                                    r#"{"result":"error","message":"locked"}"#.to_string()
                                } else {
                                    r#"{"result":"ok"}"#.to_string()
                                }
                            } else {
                                let held = {
                                    let mut events = events_bg.lock().unwrap();
                                    events.push((first_line, Instant::now()));
                                    hold_get_bg.load(Ordering::Acquire)
                                };
                                while held && hold_get_bg.load(Ordering::Acquire)
                                    && !stop_bg.load(Ordering::Relaxed)
                                {
                                    thread::sleep(Duration::from_millis(2));
                                }
                                if offline_bg.load(Ordering::Acquire) {
                                    let _ = stream.write_all(
                                        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    );
                                    continue;
                                }
                                lhm_json.clone()
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        MockSensorServer {
            url: format!("http://{addr}"),
            events,
            offline,
            hold_get,
            reject_release,
            reject_duty,
            stop: stop_srv,
            join: Some(srv),
        }
    }

    #[test]
    fn tuning_stops_when_a_spinning_fan_rejects_duty_or_returns_to_auto() {
        let channel = "/lpc/nct6798d/control/0";
        for state in ["auto", "locked", "no-rpm"] {
            if state != "auto" && hardware_output_disabled() {
                continue;
            }
            let rpm = (state != "no-rpm").then_some(1250);
            let server = mock_sensor_with_rpm(channel, 44, rpm);
            let dir = std::env::temp_dir().join(format!(
                "airglow-tuning-feedback-{state}-{}", std::process::id()
            ));
            let mut cfg = AppConfig::default();
            cfg.settings.lhm_url = server.url.clone();
            cfg.settings.openrgb_enabled = false;
            cfg.settings.ipc_enabled = false;
            cfg.auto_check_updates = false;
            cfg.automations_paused = true;
            cfg.fan_channels.insert(channel.into(), FanChannelMode::Curve);
            let mut handle = spawn_test_engine(&dir, cfg);
            let wait = Duration::from_secs(4);
            let current = wait_for_snapshot(&handle, wait, |s| !s.lhm_channels.is_empty());
            assert_eq!(current.lhm_channels[0].rpm, rpm);
            handle.send(EngineCommand::StartFanTune).unwrap();
            let started = wait_for_snapshot(&handle, wait, |s| s.fan_tune.stage.is_running());
            assert!(started.fan_tune.stage.is_running(), "{:?}", started.last_notice);
            if state == "auto" {
                handle.send(EngineCommand::SetFanChannelMode {
                    channel_id: channel.into(), mode: FanChannelMode::Auto,
                }).unwrap();
            } else {
                server.reject_duty.store(true, Ordering::Release);
                handle.send(EngineCommand::RescanHardware).unwrap();
            }
            let stopped = wait_for_snapshot(&handle, wait, |s| !s.fan_tune.stage.is_running());
            assert_eq!(stopped.fan_tune.stage, FanTuneStage::Stopped, "{state}");
            assert!(stopped.fan_tune.result.is_none());
            if state != "auto" {
                assert!(stopped.lhm_channels[0].error.is_some());
                handle.send(EngineCommand::DismissFanTune).unwrap();
                handle.send(EngineCommand::StartFanTune).unwrap();
                let retry = wait_for_snapshot(&handle, wait, |s| s.fan_tune.stage != FanTuneStage::Stopped);
                assert_eq!(retry.fan_tune.stage, FanTuneStage::Idle);
                assert!(retry.last_notice.as_deref().is_some_and(|msg| msg.contains("fan control")));
            }
            handle.shutdown();
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn thermal_guard_holds_usb_until_each_hot_sensor_reports_real_cooling() {
        let mut thermal = ThermalGuard::default();
        let mut sample = SensorSnapshot {
            lhm_connected: true,
            gpu_hotspot: Some(fans::SAFETY_HOTSPOT_TEMP_C),
            ..SensorSnapshot::default()
        };
        let mut ramp = FanRamp::new();
        let mut hub_test = Some(20);
        let mut usb = |guard: &ThermalGuard| {
            let out = FanOutputs::step(
                &mut ramp,
                25.0,
                1.0,
                &AppSettings::default(),
                guard.reason().is_some(),
                None,
            );
            out.usb_hub(true, &mut hub_test, Some(30))
        };
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("GPU hotspot"));
        assert_eq!(usb(&thermal), 100);
        sample.gpu_hotspot = Some(65.0);
        sample.is_cached_fallback = true;
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("GPU hotspot"));
        sample.is_cached_fallback = false;
        sample.lhm_connected = false; // simulated cool readings cannot clear it either
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("GPU hotspot"));
        sample.lhm_connected = true;
        sample.gpu_hotspot = Some(f32::NAN);
        thermal.observe(&sample);
        sample.gpu_hotspot = None;
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("GPU hotspot"));
        assert_eq!(usb(&thermal), 100);

        sample.cpu_temp = Some(fans::SAFETY_CORE_TEMP_C);
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("CPU"));
        sample.cpu_temp = Some(55.0);
        thermal.observe(&sample);
        for _ in 0..30 {
            thermal.observe(&sample);
            assert_eq!(thermal.reason(), Some("GPU hotspot"));
            assert_eq!(usb(&thermal), 100);
        }
        assert!(thermal.reason().is_some());
        sample.is_cached_fallback = true;
        thermal.observe(&sample);
        sample.is_cached_fallback = false;
        thermal.observe(&sample);
        assert!(thermal.reason().is_some());
        sample.gpu_hotspot = Some(65.0);
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), None);
        let out = FanOutputs::step(&mut ramp, 25.0, 1.0, &AppSettings::default(), false, None);
        assert!(out.usb_hub(true, &mut hub_test, None) < 100);
    }

    #[test]
    fn thermal_guard_rejects_queued_lows_on_hot_reconnect_and_respects_auto() {
        let fan = "/lpc/nct6798d/control/0";
        let auto = "/lpc/nct6798d/control/1";
        let missing = "/lpc/nct6798d/control/2";
        let pump = "/lpc/nct6798d/control/3";
        let server = mock_sensor_server(fan, 98);
        let mut poller = SensorPoller::new();
        let mut sample = (*poller.poll_arc(&server.url, None, false, 0.0)).clone();
        let mut other = sample.lhm_fan_channels[0].clone();
        other.id = auto.into();
        sample.lhm_fan_channels.push(other.clone());
        other.id = pump.into();
        other.is_pump = true;
        sample.lhm_fan_channels.push(other);
        let mut thermal = ThermalGuard::default();
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), Some("CPU"));
        let mut controller = LhmFanController::new();
        let queued = WorkerSharedConfig {
            lhm_url: server.url.clone(),
            lhm_targets: BTreeMap::from([
                (fan.into(), 20),
                (auto.into(), 50),
                (missing.into(), 40),
            ]),
            ..WorkerSharedConfig::default()
        };
        let mut current = queued.clone();
        current.lhm_targets.remove(auto);
        current.lhm_targets_gen += 1;
        for recovered in [false, true, true] {
            if recovered {
                sample.is_cached_fallback = true;
                thermal.observe(&sample);
                assert_eq!(thermal.reason(), Some("CPU"));
                sample.is_cached_fallback = false;
                sample.recovered_from_miss = true;
                thermal.observe(&sample);
                controller.resend_all();
            }
            let mut pending = queued.clone();
            assert!(pending.accept_fan_poll(&current));
            pending.apply_present_channels(&mut controller, &sample, &thermal);
            assert_eq!(controller.driven_ids(), [fan]);
            assert_eq!(pending.lhm_targets, BTreeMap::from([(fan.into(), 100)]));
        }
        {
            let events = server.events.lock().unwrap();
            let posts: Vec<_> = events
                .iter()
                .filter(|(line, _)| line.starts_with("POST "))
                .collect();
            assert_eq!(posts.len(), 3);
            assert!(
                posts
                    .iter()
                    .all(|(line, _)| line.contains("control%2F0&value=100"))
            );
        }
        sample.cpu_temp = Some(53.0);
        thermal.observe(&sample);
        assert_eq!(thermal.reason(), None);
        current.apply_present_channels(&mut controller, &sample, &thermal);
        assert!(
            server
                .events
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .0
                .contains("control%2F0&value=20")
        );
        assert!(controller.release_driven_channels());
    }

    #[test]
    fn delayed_sensor_reports_cannot_clear_a_guard_or_drive_a_hub() {
        let start = Instant::now();
        let late = start + SENSOR_STALE_AFTER + Duration::from_millis(1);
        let mut sample = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(41.0),
            ..Default::default()
        };
        assert!(may_drive_fans_from(&sample, start, start));
        assert!(!may_drive_fans_from(&sample, start, late));
        sample.lhm_connected = false;
        sample.native = Some(Default::default());
        assert!(!may_drive_fans_from(&sample, start, late));
    }

    #[test]
    fn a_cool_second_gpu_cannot_clear_a_missing_hot_gpu_or_allow_a_fan_test() {
        let mut guard = ThermalGuard::default();
        let mut sample = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(40.0),
            gpu_temp: Some(97.0),
            ..Default::default()
        };
        guard.observe(&sample);
        assert_eq!(guard.reason(), Some("GPU"));
        sample.lhm_thermal.gpu_missing = true;
        sample.gpu_temp = Some(41.0);
        guard.observe(&sample);
        assert_eq!(guard.reason(), Some("GPU"));
        assert_eq!(fans::source_temp(&sample, crate::config::TempSource::Max), None);
        let mut cfg = AppConfig::default();
        cfg.settings.temp_source = crate::config::TempSource::Cpu;
        let hub = [("Fan 1".into(), 900)];
        assert!(build_fan_tune_plan(&cfg, &sample, false, &hub).is_err());
        sample.lhm_thermal.gpu_missing = false;
        guard.observe(&sample);
        assert_eq!(guard.reason(), None);
        assert!(build_fan_tune_plan(&cfg, &sample, false, &hub).is_ok());
    }

    #[test]
    fn reconnect_with_only_rpm_does_not_undo_the_blind_floor() {
        let fan = "/lpc/nct6798d/control/0";
        let server = mock_sensor_server(fan, 45);
        let mut controller = LhmFanController::new();
        controller.set_min_duty(0);
        let mut cfg = WorkerSharedConfig {
            lhm_url: server.url.clone(),
            fan_failsafe_duty: 60,
            lhm_targets: BTreeMap::from([(fan.into(), 0)]),
            lhm_curve_ids: HashSet::from([fan.into()]),
            ..Default::default()
        };
        controller.apply_unthrottled(&server.url, None, &cfg.lhm_targets);
        cfg.protect_on_sensor_loss(&mut controller, &Mutex::new(cfg.clone()), &AtomicBool::new(false));
        server.wait_for_event("value=60");
        server.events.lock().unwrap().clear();
        let mut sample = (*SensorPoller::new().poll_arc(&server.url, None, false, 0.0)).clone();
        assert_eq!(sample.lhm_fan_channels.len(), 1);
        sample.cpu_temp = None;
        cfg.lhm_targets.insert(fan.into(), 10);
        controller.resend_all();
        cfg.apply_present_channels(&mut controller, &sample, &ThermalGuard::default());
        let events = server.events.lock().unwrap().clone();
        assert!(!events.iter().any(|(line, _)| line.contains("value=10")));
        assert!(events.iter().any(|(line, _)| line.contains("value=60")));
        sample.cpu_temp = Some(41.0);
        cfg.lhm_targets.insert(fan.into(), 10);
        cfg.apply_present_channels(&mut controller, &sample, &ThermalGuard::default());
        server.wait_for_event("value=10");
        assert!(controller.release_driven_channels());
    }

    #[test]
    fn failed_get_raises_only_owned_low_curve_channels_without_repeating_the_write() {
        let low = "/lpc/nct6798d/control/0";
        let high = "/lpc/nct6798d/control/1";
        let steady = "/lpc/nct6798d/control/2";
        let unseen = "/lpc/nct6798d/control/3";
        let server = mock_sensor_server(low, 45);
        let mut controller = LhmFanController::new();
        controller.set_min_duty(0);
        let mut cfg = WorkerSharedConfig {
            lhm_url: server.url.clone(),
            fan_failsafe_duty: 45,
            lhm_targets: BTreeMap::from([(low.into(), 0), (high.into(), 94), (steady.into(), 25)]),
            lhm_curve_ids: HashSet::from([low.into(), high.into(), unseen.into()]),
            ..Default::default()
        };
        controller.apply_unthrottled(&server.url, None, &cfg.lhm_targets);
        cfg.lhm_targets.insert(unseen.into(), 5);
        server.events.lock().unwrap().clear();
        server.offline.store(true, Ordering::Release);
        for _ in 0..2 {
            cfg.protect_on_sensor_loss(
                &mut controller, &Mutex::new(cfg.clone()), &AtomicBool::new(false),
            );
        }
        {
            let events = server.events.lock().unwrap();
            assert_eq!(events.len(), 1);
            assert!(events[0].0.contains("value=45"));
            assert!(events[0].0.contains("control%2F0") || events[0].0.contains("control/0"));
        }
        assert_eq!(controller.driven_ids().len(), 3);
        assert!(controller.release_driven_channels());
    }

    #[test]
    fn in_flight_fan_poll_observes_cancellation_even_when_the_duty_did_not_change() {
        let mut pending = WorkerSharedConfig {
            tune_running: true,
            lhm_targets: BTreeMap::from([("fan".into(), 45)]),
            lhm_test_ids: vec!["fan".into()],
            fan_failsafe_duty: 35,
            ..Default::default()
        };
        let mut current = pending.clone();
        current.tune_running = false;
        current.lhm_test_ids.clear();
        current.fan_failsafe_duty = 55;
        assert!(pending.accept_fan_poll(&current));
        assert!(!pending.tune_running);
        assert!(pending.lhm_test_ids.is_empty());
        assert_eq!(pending.fan_failsafe_duty, 55);
    }

    #[test]
    fn fan_tune_failed_get_protects_only_driven_tests_on_the_original_server() {
        let fan = "/lpc/nct6798d/control/0";
        let pump = "/lpc/nct6798d/control/1";
        let unseen = "/lpc/nct6798d/control/2";
        let original = mock_sensor_server(fan, 45);
        let replacement = mock_sensor_server(fan, 42);
        let mut poller = SensorPoller::new();
        let live = poller.poll_arc(&original.url, None, false, 0.0);
        assert!(fan_sample_live(&live, false));
        let mut controller = LhmFanController::new();
        let mut cfg = WorkerSharedConfig {
            lhm_url: original.url.clone(),
            tune_running: true,
            lhm_targets: BTreeMap::from([(fan.into(), 20), (pump.into(), 55)]),
            lhm_test_ids: vec![fan.into(), unseen.into()],
            ..WorkerSharedConfig::default()
        };
        controller.apply_unthrottled(&original.url, None, &cfg.lhm_targets);
        assert_eq!(controller.driven_ids().len(), 2);
        cfg.lhm_targets.insert(unseen.into(), 25);
        original.events.lock().unwrap().clear();
        original.offline.store(true, Ordering::Release);
        let missed = poller.poll_arc(&original.url, None, false, 2.0);
        assert!(missed.is_cached_fallback);
        assert!(!fan_sample_live(&missed, false));
        let emergency = AtomicBool::new(false);
        let protect = |controller: &mut LhmFanController, current| {
            cfg.protect_on_sensor_loss(controller, &Mutex::new(current), &emergency);
        };

        // A mode change, cancellation or handover during the failed GET wins.
        let mut current = cfg.clone();
        current.lhm_targets.remove(fan);
        protect(&mut controller, current);
        let mut current = cfg.clone();
        current.lhm_test_ids.clear();
        protect(&mut controller, current);
        let mut current = cfg.clone();
        current.tune_running = false;
        protect(&mut controller, current);
        let mut current = cfg.clone();
        current.lhm_release_gen += 1;
        protect(&mut controller, current);
        let mut current = cfg.clone();
        current.select_lhm_source(&replacement.url);
        protect(&mut controller, current);
        emergency.store(true, Ordering::Release);
        protect(&mut controller, cfg.clone());
        emergency.store(false, Ordering::Release);
        assert!(replacement.events.lock().unwrap().is_empty());
        assert!(
            original
                .events
                .lock()
                .unwrap()
                .iter()
                .all(|(line, _)| line.starts_with("GET "))
        );

        protect(&mut controller, cfg.clone());
        {
            let events = original.events.lock().unwrap();
            let posts: Vec<_> = events
                .iter()
                .filter(|(line, _)| line.starts_with("POST "))
                .collect();
            assert_eq!(posts.len(), 1);
            assert!(posts[0].0.contains("value=100"));
            assert!(posts[0].0.contains("control%2F0") || posts[0].0.contains("control/0"));
        }
        assert_eq!(controller.driven_ids().len(), 2);
        assert!(controller.release_driven_channels());
        assert_eq!(
            original
                .events
                .lock()
                .unwrap()
                .iter()
                .filter(|(line, _)| line.contains("value=null"))
                .count(),
            2
        );
        assert!(controller.driven_ids().is_empty());
    }

    #[test]
    fn usb_tune_cannot_replay_low_steps_on_a_replacement_with_the_same_fan_label() {
        let mut hw = HwDesiredState::default();
        assert!(hw.refresh_hubs(vec![("a".into(), 1)]));
        let enrolled = hw.hubs.generation;
        hw.hubs.test = Some((enrolled, 72));
        hw.request_fan_duty(12, 0, true);
        assert!(!hw.refresh_hubs(vec![("a".into(), 1)]));
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((12, 0)));
        for ports in [
            vec![("b".into(), 1)],
            vec![("a".into(), 1)],
            vec![("a".into(), 3)],
            vec![("a".into(), 1), ("b".into(), 1)],
        ] {
            assert!(hw.refresh_hubs(ports));
            assert_ne!(hw.hubs.generation, enrolled);
            assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((72, 0)));
        }
    }

    #[test]
    fn newly_attached_blind_hub_uses_handover_floor_but_a_steady_hub_does_not_spike() {
        let mut hw = HwDesiredState::default();
        hw.refresh_hubs(vec![("a".into(), 1)]);
        hw.request_fan_duty(30, 20, true);
        hw.request_fan_duty(30, 20, false);
        hw.refresh_hubs(vec![("a".into(), 0)]);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((30, 20)));
        hw.refresh_hubs(vec![("a".into(), 1), ("b".into(), 0)]);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((60, 20)));
        hw.request_fan_duty(30, 20, false);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((60, 20)));
        hw.request_fan_duty(35, 20, true);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((35, 20)));
    }

    #[test]
    fn a_shared_usb_sweep_needs_feedback_from_every_hub() {
        let mut hubs = vec![("a".into(), 3), ("b".into(), 0)];
        let mut rpms = vec![(0, 800), (1, 960)];
        assert!(!all_hubs_measured(&hubs, &rpms));
        hubs[1].1 = 1;
        assert!(!all_hubs_measured(&hubs, &rpms));
        rpms.push((0, 0));
        assert!(!all_hubs_measured(&hubs, &rpms));
        rpms[2].1 = 700;
        assert!(all_hubs_measured(&hubs, &rpms));
    }

    #[test]
    fn static_lighting_checks_a_prompt_sensor_report_before_the_fan_deadline() {
        let now = Instant::now();
        let hw = HwDesiredState {
            first_sample_deadline: Some(now + FIRST_FAN_SAMPLE_WAIT),
            ..Default::default()
        };
        let period = engine_tick_period(false, hw.waiting_for_first_sample(now));
        // A report available at 50 ms must have a chance to reach a tray
        // launch long before the worker has to take over with the failsafe.
        assert!(!period.is_zero());
        let mut tick = now + period;
        while tick < now + Duration::from_millis(50) { tick += period; }
        assert!(tick < now + FIRST_FAN_SAMPLE_WAIT);
        assert_eq!(engine_tick_period(false, false), Duration::from_millis(IDLE_TICK_MS));
    }

    #[test]
    fn startup_waits_for_the_first_result_without_writing_a_speculative_failsafe() {
        let starting = || HwDesiredState {
            fan_duty: Some(startup_hub_duty(35, true)),
            awaiting_sensor: true,
            first_sample_deadline: Some(Instant::now() + Duration::from_secs(30)),
            ..Default::default()
        };
        let mut hw = starting();
        hw.refresh_hubs(vec![("hub".into(), 0)]);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), None);
        assert!(hw.request_fan_duty(33, 20, true));
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((33, 20)));

        // A failed poll, a partial thermal alarm or a stalled reader must
        // each be able to break the initial wait without a low curve write.
        let mut failed = starting();
        assert!(failed.request_fan_duty(30, 0, false));
        assert_eq!(failed.writable_fan_duty(0, 0, None, None), Some((60, 0)));
        let mut hot = starting();
        hot.request_fan_duty(100, 0, false);
        assert_eq!(hot.writable_fan_duty(0, 0, None, None), Some((100, 0)));
        let mut late = starting();
        late.first_sample_deadline = Some(Instant::now());
        assert_eq!(late.writable_fan_duty(0, 0, None, None), Some((60, 0)));
        let mut waking = starting();
        waking.park_fans(FanPower::Suspended, false, 1);
        waking.resume_fans();
        assert_eq!(waking.writable_fan_duty(1, 1, None, Some(93)), Some((93, 0)));
    }

    #[test]
    fn blind_start_and_wake_hold_the_hub_and_reported_curve_until_fresh() {
        assert_eq!(startup_hub_duty(30, true), DEFAULT_DROP_FAILSAFE_DUTY);
        assert_eq!(startup_hub_duty(90, true), 90);
        assert_eq!(startup_hub_duty(30, false), 30);
        let mut hw = HwDesiredState { awaiting_sensor: true, ..Default::default() };
        let mut ramp = FanRamp::new();
        hw.hold_while_starting(&mut ramp, 30);
        assert_eq!(ramp.current_u8(), Some(DEFAULT_DROP_FAILSAFE_DUTY));
        hw.request_fan_duty(30, 20, false);
        assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((DEFAULT_DROP_FAILSAFE_DUTY, 20)));
        hw.hold_while_starting(&mut ramp, 85);
        assert_eq!(ramp.current_u8(), Some(85));
        hw.request_fan_duty(90, 20, true);
        hw.hold_while_starting(&mut ramp, 100);
        assert_eq!(ramp.current_u8(), Some(85));
        hw.park_fans(FanPower::Suspended, true, 1);
        hw.resume_fans();
        hw.hold_while_starting(&mut ramp, 25);
        assert_eq!(ramp.current_u8(), Some(90));
        hw.request_fan_duty(30, 20, false);
        assert_eq!(hw.writable_fan_duty(1, 1, None, None), Some((90, 20)));
        let next = ramp.update(30.0, 10.0, 1.0);
        hw.request_fan_duty(next, 20, true);
        assert_eq!(hw.writable_fan_duty(1, 1, None, None), Some((80, 20)));
    }

    #[test]
    fn suspend_hub_stays_parked_across_rescan_late_targets_and_shutdown() {
        for blackout in [false, true] {
            let mut hw = HwDesiredState::default();
            hw.request_fan_duty(20, 10, true);
            assert_eq!(hw.writable_fan_duty(0, 0, None, None), Some((20, 10)));
            // A scan started before the sleep event cannot finish with an old write.
            hw.park_fans(FanPower::Suspended, blackout, 1);
            assert_eq!(hw.writable_fan_duty(0, 0, Some(20), Some(20)), None);
            assert_eq!(hw.led_paused, blackout);
            let floor = nzxt_handover_duty(Some(20), hw.fan_duty, Some(20));
            assert_eq!(floor, DEFAULT_DROP_FAILSAFE_DUTY);
            for _ in 0..4 {
                hw.rescan_gen += 1;
                assert!(!hw.request_fan_duty(10, 0, true));
                assert_eq!(
                    hw.writable_fan_duty(hw.suspend_fan_gen, 0, Some(floor), Some(floor)),
                    None
                );
            }
            hw.park_fans(FanPower::Suspended, blackout, 2);
            assert_eq!(hw.suspend_ack_gen, 2);
            hw.resume_fans();
            // Consuming only the suspend event or only the resume event is insufficient.
            assert_eq!(hw.writable_fan_duty(2, 0, Some(floor), None), None);
            assert_eq!(hw.writable_fan_duty(1, 1, Some(floor), None), None);
            hw.request_fan_duty(25, 0, false);
            assert_eq!(hw.writable_fan_duty(2, 1, Some(floor), Some(92)), Some((92, 0)));
            hw.request_fan_duty(100, 0, false);
            assert_eq!(hw.writable_fan_duty(2, 1, Some(floor), None), Some((100, 0)));
            hw.request_fan_duty(25, 0, true);
            assert_eq!(hw.writable_fan_duty(2, 1, Some(floor), None), Some((25, 0)));
            hw.park_fans(FanPower::ShuttingDown, true, 0);
            hw.resume_fans();
            assert_eq!(hw.fan_power, FanPower::ShuttingDown);
            assert!(hw.led_paused);
            assert!(!hw.request_fan_duty(15, 0, true));
            assert_eq!(hw.writable_fan_duty(3, 1, Some(floor), None), None);
        }
    }

    #[test]
    fn suspend_sensor_power_supersedes_stale_polls_and_pending_tune_targets() {
        let mut current = WorkerSharedConfig {
            tune_running: true,
            lhm_targets: BTreeMap::from([("fan".into(), 15)]),
            lhm_test_ids: vec!["fan".into()],
            ..Default::default()
        };
        let mut pending = current.clone();
        current.park_fans(FanPower::Suspended);
        current.park_fans(FanPower::Suspended);
        current.lhm_reset_gen += 1;
        assert_eq!(current.lhm_release_gen, 1);
        assert_eq!(current.fan_power, FanPower::Suspended);
        assert!(!current.tune_running && current.lhm_test_ids.is_empty());
        assert!(current.lhm_targets.is_empty());
        assert!(!pending.accept_fan_poll(&current));
        assert_eq!(current.resume_fans(), 1);
        assert!(!pending.accept_fan_poll(&current));
        let mut fresh = current.clone();
        assert!(fresh.accept_fan_poll(&current));
        current.park_fans(FanPower::ShuttingDown);
        current.resume_fans();
        assert_eq!(current.fan_power, FanPower::ShuttingDown);
        assert!(!fresh.accept_fan_poll(&current));
    }

    #[test]
    fn suspend_and_resume_during_blocked_get_release_then_repoll_before_writing() {
        let channel = "/lpc/nct6798d/control/0";
        let server = mock_sensor_server(channel, 54);
        let dir = std::env::temp_dir().join(format!(
            "airglow-suspend-blocked-get-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.settings.lights_off_on_sleep = true;
        cfg.scene.on = true;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        let wait = Duration::from_secs(5);
        let first = wait_for_snapshot(&handle, wait, |s| s.sensors.lhm_connected);
        assert!(first.sensors.lhm_connected);
        if !hardware_output_disabled() {
            server.wait_for_event("value=85");
        }
        {
            let mut events = server.events.lock().unwrap();
            events.clear();
            server.hold_get.store(true, Ordering::Release);
        }
        handle.send(EngineCommand::RescanHardware).unwrap();
        server.wait_for_event("GET ");
        // The hardware worker can acknowledge its blackout immediately. A blocked
        // sensor worker cannot have released an active channel, even after that ack.
        let finished = handle.suspend_sync(Duration::from_millis(250));
        assert_eq!(finished, hardware_output_disabled());
        assert!(!wait_for_snapshot(&handle, wait, |s| !s.effective_scene.on).effective_scene.on);
        handle.send(EngineCommand::RescanHardware).unwrap();
        handle.send(EngineCommand::SystemResume).unwrap();
        assert!(wait_for_snapshot(&handle, wait, |s| s.effective_scene.on).effective_scene.on);
        server.events.lock().unwrap().clear();
        server.hold_get.store(false, Ordering::Release);
        // The worker observes release + resume in a single snapshot. No further command
        // should be needed to wake it, and every resumed POST requires a new GET.
        server.wait_for_event("GET ");
        if !hardware_output_disabled() {
            server.wait_for_event("value=85");
            let events = server.events.lock().unwrap();
            let index = |needle: &str| events.iter().position(|(line, _)| line.contains(needle)).unwrap();
            assert!(index("value=null") < index("GET "));
            assert!(index("GET ") < index("value=85"));
        }
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_and_restart_cannot_overlap_even_if_the_request_was_queued() {
        let server = mock_sensor_server("/lpc/nct6798d/control/0", 44);
        let dir = std::env::temp_dir().join(format!(
            "airglow-update-during-repair-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.auto_check_updates = false;
        let mut handle = spawn_test_engine(&dir, cfg);
        let guard = handle.prepare_backend_setup()().unwrap();
        assert_eq!(guard.lhm_url, server.url);
        handle.send(EngineCommand::ApplyStagedUpdateAndRestart).unwrap();
        let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.last_notice.is_some());
        assert!(snap.last_notice.as_deref().is_some_and(|msg| msg.contains("hardware setup")),
            "{:?}", snap.last_notice);
        assert!(!matches!(snap.update_status, UpdateStatus::Restarting));
        drop(guard);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn setup_after_failed_server_change_needs_auto_on_the_original_server() {
        if hardware_output_disabled() {
            return;
        }
        let channel = "/lpc/nct6798d/control/0";
        let original = mock_sensor_server(channel, 54);
        let replacement = mock_sensor_server(channel, 42);
        let dir = std::env::temp_dir().join(format!(
            "airglow-handoff-before-setup-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = original.url.clone();
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut settings = cfg.settings.clone();
        let mut handle = spawn_test_engine(&dir, cfg);
        original.wait_for_event("value=85");
        original.reject_release.store(true, Ordering::Release);
        settings.lhm_url = replacement.url.clone();
        handle.send(EngineCommand::UpdateSettings(settings.clone())).unwrap();
        replacement.wait_for_event("GET ");
        handle.send(EngineCommand::SetFanChannelMode {
            channel_id: channel.into(),
            mode: FanChannelMode::Steady { duty: 65 },
        }).unwrap();
        replacement.wait_for_event("value=65");
        assert!(handle.prepare_backend_setup()().is_err(),
            "Auto for a matching ID on a different server cannot authorize repair");
        original.events.lock().unwrap().clear();
        original.reject_release.store(false, Ordering::Release);
        settings.lhm_url = original.url.clone();
        handle.send(EngineCommand::UpdateSettings(settings)).unwrap();
        original.wait_for_event("value=85");
        let guard = handle.prepare_backend_setup()().unwrap();
        original.wait_for_event("value=null");
        drop(guard);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backend_setup_waits_for_auto_and_a_fresh_poll_before_reclaiming_headers() {
        if hardware_output_disabled() {
            return;
        }
        let channel = "/lpc/nct6798d/control/0";
        let server = mock_sensor_server(channel, 54);
        let dir = std::env::temp_dir().join(format!(
            "airglow-service-change-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        server.wait_for_event("value=85");
        server.events.lock().unwrap().clear();
        server.reject_release.store(true, Ordering::Release);
        assert!(handle.prepare_backend_setup()().is_err(), "unconfirmed Auto cannot authorize setup");
        server.reject_release.store(false, Ordering::Release);
        server.wait_for_event("value=85");
        server.events.lock().unwrap().clear();
        let begin = handle.prepare_backend_setup();
        let guard = begin().unwrap();
        let received = server.events.lock().unwrap().clone();
        assert!(received.iter().any(|(line, _)| line.contains("value=null")));
        assert!(handle.prepare_backend_setup()().is_err(), "an overlapping request must fail");
        server.events.lock().unwrap().clear();
        handle.send(EngineCommand::SetFanChannelMode {
            channel_id: channel.into(),
            mode: FanChannelMode::Steady { duty: 65 },
        }).unwrap();
        handle.send(EngineCommand::RescanHardware).unwrap();
        server.wait_for_event("GET ");
        let paused = server.events.lock().unwrap().clone();
        assert!(paused.iter().all(|(line, _)| line.starts_with("GET ")));
        server.events.lock().unwrap().clear();
        drop(guard);
        server.wait_for_event("value=65");
        let resumed = server.events.lock().unwrap().clone();
        assert!(resumed.first().is_some_and(|(line, _)| line.starts_with("GET ")));
        handle.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn suspend_sync_requires_confirmed_lhm_release_even_without_blackout() {
        if hardware_output_disabled() {
            return;
        }
        let channel = "/lpc/nct6798d/control/0";
        let server = mock_sensor_server(channel, 54);
        let dir = std::env::temp_dir().join(format!(
            "airglow-suspend-release-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.settings.lights_off_on_sleep = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        let wait = Duration::from_secs(3);
        server.wait_for_event("value=85");
        server.reject_release.store(true, Ordering::Release);
        assert!(!handle.suspend_sync(wait));
        assert!(server.events.lock().unwrap().iter().any(|(line, _)| line.contains("value=null")));
        assert!(!handle.suspend_sync(wait), "a repeated suspend cannot turn refusal into success");
        let warning = wait_for_snapshot(&handle, wait, |s| {
            s.last_notice.as_deref().is_some_and(|msg| msg.contains("did not confirm"))
        });
        assert!(warning.last_notice.as_deref().unwrap().contains("automatic fan control"));

        server.reject_release.store(false, Ordering::Release);
        server.events.lock().unwrap().clear();
        handle.send(EngineCommand::SystemResume).unwrap();
        server.wait_for_event("value=85");
        assert!(handle.suspend_sync(wait));
        assert!(server.events.lock().unwrap().iter().any(|(line, _)| line.contains("value=null")));
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suspend_rescans_and_late_shutdown_updates_cannot_resume_control() {
        if hardware_output_disabled() {
            return;
        }
        let channel = "/lpc/nct6798d/control/0";
        let server = mock_sensor_server(channel, 54);
        let dir = std::env::temp_dir().join(format!(
            "airglow-suspend-repeat-{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.settings.ipc_enabled = false;
        cfg.settings.lights_off_on_sleep = false;
        cfg.scene.on = true;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        let wait = Duration::from_secs(3);
        let update = |duty| EngineCommand::SetFanChannelMode {
            channel_id: channel.into(),
            mode: FanChannelMode::Steady { duty },
        };
        server.wait_for_event("value=85");
        for duty in [70, 65] {
            server.events.lock().unwrap().clear();
            assert!(handle.suspend_sync(wait));
            server.wait_for_event("value=null");
            handle.send(EngineCommand::RescanHardware).unwrap();
            handle.send(update(duty)).unwrap();
            handle.send(EngineCommand::RescanHardware).unwrap();
            assert!(handle.suspend_sync(wait));
            let parked = wait_for_snapshot(&handle, wait, |s| {
                s.config.fan_channels.get(channel) == Some(&FanChannelMode::Steady { duty })
            });
            assert!(parked.effective_scene.on);
            assert_eq!(parked.config.fan_channels[channel], FanChannelMode::Steady { duty });
            {
                let events = server.events.lock().unwrap();
                let released = events.iter().position(|(line, _)| line.contains("value=null")).unwrap();
                assert_eq!(events.len(), released + 1, "traffic while parked: {events:?}");
            }
            handle.send(EngineCommand::SystemResume).unwrap();
            server.wait_for_event(&format!("value={duty}"));
            let events = server.events.lock().unwrap();
            let released = events.iter().position(|(line, _)| line.contains("value=null")).unwrap();
            assert!(events[released + 1].0.starts_with("GET "));
        }
        server.events.lock().unwrap().clear();
        handle.send(EngineCommand::SystemShutdown).unwrap();
        server.wait_for_event("value=null");
        handle.send(EngineCommand::SystemResume).unwrap();
        handle.send(EngineCommand::RescanHardware).unwrap();
        handle.send(update(55)).unwrap();
        let terminal = wait_for_snapshot(&handle, wait, |s| {
            s.config.fan_channels.get(channel) == Some(&FanChannelMode::Steady { duty: 55 })
        });
        assert_eq!(terminal.config.fan_channels[channel], FanChannelMode::Steady { duty: 55 });
        assert!(!terminal.effective_scene.on);
        handle.shutdown();
        let events = server.events.lock().unwrap();
        let released = events.iter().position(|(line, _)| line.contains("value=null")).unwrap();
        assert_eq!(events.len(), released + 1, "traffic after shutdown: {events:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fan_assignment_history_recognizes_server_aliases_without_storing_urls() {
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = "http://LOCALHOST/Room/data.json".into();
        cfg.fan_channels.insert("fan".into(), FanChannelMode::Curve);
        switch_fan_assignments(&mut cfg, "http://127.0.0.1:8085/Room/");
        assert_eq!(cfg.fan_channels.len(), 1);
        switch_fan_assignments(&mut cfg, "http://127.0.0.1:8085/room");
        assert!(cfg.fan_channels.is_empty());
        assert_eq!(cfg.inactive_fan_channels.len(), 1);
        assert!(!serde_json::to_string(&cfg.inactive_fan_channels).unwrap().contains("Room"));
        cfg.settings.lhm_url = "http://127.0.0.1:8085/room".into();
        switch_fan_assignments(&mut cfg, "http://127.0.0.1:8085/Room/");
        assert_eq!(cfg.fan_channels["fan"], FanChannelMode::Curve);
        assert!(cfg.inactive_fan_channels.is_empty());
    }

    #[test]
    fn changing_servers_never_transfers_fan_modes_to_an_identical_header_id() {
        let channel = "/lpc/nct6798d/control/0";
        let original = mock_sensor_server(channel, 60);
        let replacement = mock_sensor_server(channel, 42);
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_distinct_servers_{}", std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = original.url.clone();
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels.insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        let wait = Duration::from_secs(5);
        let first = wait_for_snapshot(&handle, wait, |s| {
            s.lhm_channels.iter().any(|ch| ch.target_duty == Some(85))
        });
        assert_eq!(first.lhm_channels[0].target_duty, Some(85));
        if !hardware_output_disabled() {
            original.wait_for_event("value=85");
        }
        let mut settings = first.config.settings.clone();
        settings.lhm_url = replacement.url.clone();
        handle.send(EngineCommand::UpdateSettings(settings.clone())).unwrap();
        let next = wait_for_snapshot(&handle, wait, |s| {
            s.sensors.cpu_temp == Some(42.0) && !s.lhm_channels.is_empty()
        });
        assert_eq!(next.lhm_channels[0].id, channel);
        assert_eq!(next.lhm_channels[0].mode, FanChannelMode::Auto);
        assert!(next.lhm_channels[0].target_duty.is_none());
        assert!(replacement.events.lock().unwrap().iter().all(|(line, _)| line.starts_with("GET ")));
        // A restart while viewing the second server must not lose the old assignment.
        handle.shutdown();
        let saved = ConfigStore::new(&dir).load_or_default();
        assert_eq!(saved.settings.lhm_url, replacement.url);
        assert!(saved.fan_channels.is_empty());
        let mut handle = spawn_test_engine(&dir, saved);
        settings.lhm_url = original.url.clone();
        handle.send(EngineCommand::UpdateSettings(settings)).unwrap();
        let back = wait_for_snapshot(&handle, wait, |s| {
            s.sensors.cpu_temp == Some(60.0) && !s.lhm_channels.is_empty()
        });
        assert_eq!(back.lhm_channels[0].target_duty, Some(85));
        handle.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lhm_source_change_releases_original_and_never_replays_unknown_channels() {
        if hardware_output_disabled() {
            return;
        }
        let channel = "/lpc/nct6798d/control/0";
        let original = mock_sensor_server(channel, 60);
        let replacement = mock_sensor_server("/lpc/nct6798d/control/1", 42);
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_lhm_source_test_{}",
            std::process::id()
        ));
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = original.url.clone();
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.fan_channels
            .insert(channel.into(), FanChannelMode::Steady { duty: 85 });
        let mut handle = spawn_test_engine(&dir, cfg);
        let wait = Duration::from_secs(5);
        let first = wait_for_snapshot(&handle, wait, |s| {
            s.sensors.lhm_connected
                && original
                    .events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(line, _)| line.contains("value=85"))
        });
        assert!(first.sensors.lhm_connected);
        assert!(
            original
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|(line, _)| line.contains("value=85"))
        );

        let mut settings = first.config.settings.clone();
        settings.lhm_url = replacement.url.clone();
        handle
            .send(EngineCommand::UpdateSettings(settings))
            .unwrap();
        let second = wait_for_snapshot(&handle, wait, |s| {
            s.lhm_channels
                .iter()
                .any(|ch| ch.id == "/lpc/nct6798d/control/1")
        });
        assert!(second.sensors.lhm_connected && !second.sensors.is_cached_fallback);
        assert_eq!(second.lhm_channels.len(), 1);
        assert_eq!(second.lhm_channels[0].id, "/lpc/nct6798d/control/1");
        assert_eq!(second.lhm_channels[0].target_duty, None);
        assert_eq!(second.cpu_temp_peak, 42.0);
        assert!(second.cpu_temp_history.iter().all(|t| *t == 42.0));
        assert_eq!(
            original
                .events
                .lock()
                .unwrap()
                .iter()
                .filter(|(line, _)| line.contains("value=null"))
                .count(),
            1,
            "the original controller must go back to Auto"
        );

        // A reconnect goes through the outage recovery path which remembers
        // configured duties. An ID that only exists on the old server stays idle.
        replacement.offline.store(true, Ordering::Release);
        let mut current = second.clone();
        for _ in 0..5 {
            handle.send(EngineCommand::RescanHardware).unwrap();
            current = wait_for_snapshot(&handle, wait, |s| {
                !Arc::ptr_eq(&s.sensors, &current.sensors)
            });
            if !current.sensors.lhm_connected {
                break;
            }
        }
        assert!(!current.sensors.lhm_connected);
        replacement.offline.store(false, Ordering::Release);
        handle.send(EngineCommand::RescanHardware).unwrap();
        let recovered = wait_for_snapshot(&handle, wait, |s| {
            s.sensors.lhm_connected && !s.sensors.is_cached_fallback
        });
        assert!(recovered.sensors.lhm_connected && !recovered.sensors.is_cached_fallback);
        assert_eq!(recovered.sensors.cpu_temp, Some(42.0));

        // Turning the endpoint off must also invalidate the last good sample.
        let mut settings = second.config.settings.clone();
        settings.lhm_url.clear();
        handle
            .send(EngineCommand::UpdateSettings(settings))
            .unwrap();
        let offline = wait_for_snapshot(&handle, wait, |s| {
            s.config.settings.lhm_url.is_empty() && s.sensors.net_down_bps.is_some()
        });
        assert!(offline.config.settings.lhm_url.is_empty());
        assert!(offline.sensors.net_down_bps.is_some());
        assert!(offline.cpu_temp_history.is_empty());
        assert_eq!(offline.cpu_temp_peak, 0.0);
        assert!(!offline.sensors.lhm_connected && !offline.sensors.is_cached_fallback);
        assert!(offline.lhm_channels.is_empty());
        assert_eq!(offline.sensors.cpu_temp, None);
        handle.shutdown();
        assert!(
            replacement
                .events
                .lock()
                .unwrap()
                .iter()
                .all(|(line, _)| !line.starts_with("POST "))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lhm_target_change_wakes_sensor_worker_immediately_before_next_poll() {
        if hardware_output_disabled() {
            return;
        }
        let server = mock_sensor_server("/lpc/nct6798d/control/0", 55);
        let events = &server.events;
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_lhm_wake_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = server.url.clone();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut handle = spawn_test_engine(&dir, cfg);
        let s_conn = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
            s.sensors.lhm_connected && !s.lhm_channels.is_empty()
        });
        assert!(s_conn.sensors.lhm_connected);
        assert!(s_conn.has_real_hardware);
        assert!(s_conn.lhm_last_error.is_none());

        // Set a Steady 85% fan target right after a poll: sensor_worker must wake on Condvar
        // and POST `/Sensor?action=Set` well under the 800ms-2s poll cadence.
        let sent_at = Instant::now();
        handle
            .send(EngineCommand::SetFanChannelMode {
                channel_id: "/lpc/nct6798d/control/0".to_string(),
                mode: FanChannelMode::Steady { duty: 85 },
            })
            .expect("send SetFanChannelMode");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut post_at: Option<Instant> = None;
        while Instant::now() < deadline {
            let guard = events.lock().unwrap();
            if let Some((_, ts)) = guard
                .iter()
                .find(|(line, _)| line.starts_with("POST ") && line.contains("value=85"))
            {
                post_at = Some(*ts);
                break;
            }
            drop(guard);
            thread::sleep(Duration::from_millis(10));
        }
        let post_at = post_at.expect("expected POST /Sensor?action=Set&...&value=85");
        let latency = post_at.saturating_duration_since(sent_at);
        assert!(
            latency < Duration::from_millis(600),
            "expected immediate Condvar wake for LHM fan target change, got {latency:?}"
        );

        // SystemShutdown must immediately release LHM fan channels back to BIOS Auto (value=null)
        handle
            .send(EngineCommand::SystemShutdown)
            .expect("send SystemShutdown");
        let rel_deadline = Instant::now() + Duration::from_secs(2);
        let mut released = false;
        while Instant::now() < rel_deadline {
            let guard = events.lock().unwrap();
            if guard
                .iter()
                .any(|(line, _)| line.starts_with("POST ") && line.contains("value=null"))
            {
                released = true;
                break;
            }
            drop(guard);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            released,
            "expected SystemShutdown to release driven LHM fan channels to BIOS Auto (value=null)"
        );

        handle.shutdown();
        let release_posts = events
            .lock()
            .unwrap()
            .iter()
            .filter(|(line, _)| line.starts_with("POST ") && line.contains("value=null"))
            .count();
        assert_eq!(
            release_posts, 1,
            "SystemShutdown + engine shutdown must release driven LHM channels once, not twice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suspend_sync_completes_within_timeout_and_handles_disabled_and_stopped_engine() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_suspend_sync_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.settings.lights_off_on_sleep = true;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;
        cfg.scene.on = true;

        let mut handle = spawn_test_engine(&dir, cfg);
        // Wait for hw_worker to finish its one-time startup HID/OpenRGB scan so this test
        // measures suspend_sync latency rather than parallel test HidApi::new() contention.
        let _ = wait_for_snapshot(&handle, Duration::from_secs(5), |s| {
            s.effective_scene.on && s.openrgb.message != "Scanning…"
        });

        // With lights_off_on_sleep = true, suspend_sync waits for hw_worker blackout ack
        // and turns off effective_scene while preserving user config.scene.on.
        let t0 = Instant::now();
        assert!(
            handle.suspend_sync(Duration::from_secs(2)),
            "suspend_sync must succeed within timeout when lights_off_on_sleep is enabled"
        );
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "suspend_sync should complete promptly, elapsed {:?}",
            t0.elapsed()
        );
        let s_susp = wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.effective_scene.on);
        assert!(s_susp.config.scene.on);

        handle
            .send(EngineCommand::SystemResume)
            .expect("send SystemResume");
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.effective_scene.on);

        // Keeping the lights on skips blackout but still waits for fan handover.
        let mut settings = handle.rx.borrow().config.settings.clone();
        settings.lights_off_on_sleep = false;
        handle
            .send(EngineCommand::UpdateSettings(settings))
            .expect("disable lights_off_on_sleep");
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            !s.config.settings.lights_off_on_sleep
        });
        assert!(
            handle.suspend_sync(Duration::from_secs(2)),
            "suspend_sync must complete when lights_off_on_sleep is disabled"
        );
        let s_kept = handle.rx.borrow().clone();
        assert!(s_kept.effective_scene.on);

        // Once engine is shut down, suspend_sync must return false immediately.
        handle.shutdown();
        let t_stopped = Instant::now();
        assert!(
            !handle.suspend_sync(Duration::from_secs(2)),
            "suspend_sync must return false after shutdown"
        );
        assert!(
            t_stopped.elapsed() < Duration::from_millis(200),
            "suspend_sync on stopped engine must not wait for timeout"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dismiss_update_error_clears_update_status_error_and_preserves_other_states() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_dismiss_update_err_test_{}",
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
        let suspend_sync = Arc::new((Mutex::new(SuspendSyncState::default()), Condvar::new()));
        let suspend_sync_for_thread = Arc::clone(&suspend_sync);
        let mut handle = EngineHandle {
            tx: cmd_tx,
            rx: watch_rx,
            alive,
            suspend_sync,
            join: Some(
                thread::Builder::new()
                    .name("airglow-engine-dismiss-update-err".to_string())
                    .spawn(move || {
                        run_engine_inner(
                            store,
                            cfg,
                            None,
                            None,
                            false,
                            cmd_rx,
                            watch_tx,
                            alive_for_thread,
                            suspend_sync_for_thread,
                            None,
                            None,
                            false,
                            Some((
                                Some("Previous update failed: disk full".to_string()),
                                UpdateStatus::Error("GitHub rate limited".to_string()),
                            )),
                        )
                    })
                    .expect("spawn test engine"),
            ),
        };

        let s_err = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.update_last_error.is_some() && matches!(s.update_status, UpdateStatus::Error(_))
        });
        assert_eq!(
            s_err.update_last_error.as_deref(),
            Some("Previous update failed: disk full")
        );

        handle
            .send(EngineCommand::DismissUpdateError)
            .expect("send DismissUpdateError");
        let s_cleared = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.update_last_error.is_none() && s.update_status == UpdateStatus::Idle
        });
        assert_eq!(s_cleared.update_status, UpdateStatus::Idle);
        assert!(s_cleared.update_last_error.is_none());

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);

        // Non-error statuses must not be clobbered when dismissing update_last_error.
        let mut last_err = Some("Stale error".to_string());
        let mut status = UpdateStatus::Available {
            current: "2.10.0".to_string(),
            latest: "3.0.0".to_string(),
            notes: "Release notes".to_string(),
            html_url: "https://example.invalid/release".to_string(),
            exe_url: Some("https://example.invalid/Airglow.exe".to_string()),
            sha256_url: None,
            is_prerelease: false,
        };
        apply_dismiss_update_error(&mut last_err, &mut status);
        assert!(last_err.is_none());
        assert!(matches!(status, UpdateStatus::Available { .. }));
    }

    #[test]
    fn update_restart_requires_a_durable_profile_and_retries_the_latest_edits() {
        let root = std::env::temp_dir().join(format!(
            "airglow_update_save_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        for background in [false, true] {
            let profile = root.join(if background { "queued" } else { "direct" });
            // A file in place of the profile directory deterministically blocks writes.
            std::fs::write(&profile, b"blocked").unwrap();
            let mut writer = ConfigStore::new(&profile).into_writer();
            let mut cfg = AppConfig::default();
            cfg.scene.brightness = 23;
            let mut dirty = !background;
            if background {
                writer.submit_cloned(&cfg);
            }
            assert!(save_before_update_restart(&mut writer, &cfg, &mut dirty, false).is_err());
            assert!(dirty);
            assert_eq!(std::fs::read(&profile).unwrap(), b"blocked");

            std::fs::remove_file(&profile).unwrap();
            cfg.scene.brightness = 47;
            save_before_update_restart(&mut writer, &cfg, &mut dirty, false).unwrap();
            assert!(!dirty);
            assert_eq!(writer.store().load_or_default().scene.brightness, 47);
        }

        let mut writer = ConfigStore::new(root.join("recovery")).into_writer();
        let mut dirty = true;
        save_before_update_restart(&mut writer, &AppConfig::default(), &mut dirty, true).unwrap();
        assert!(
            !writer.store().exists(),
            "recovery defaults must stay in memory"
        );
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn update_channel_change_never_relabels_a_pending_or_staged_release() {
        let mut channel = UpdateChannel::Beta;
        for previous in [
            UpdateStatus::Checking,
            UpdateStatus::Downloading {
                latest: "3.3.0-beta.1".into(),
                progress_pct: 63,
            },
            UpdateStatus::ReadyToRestart {
                latest: "3.3.0-beta.1".into(),
                staged_exe: "Airglow.exe".into(),
            },
            UpdateStatus::Restarting,
        ] {
            let mut status = previous.clone();
            assert!(!change_update_channel(
                &mut channel,
                &mut status,
                UpdateChannel::Stable
            ));
            assert_eq!(channel, UpdateChannel::Beta);
            assert_eq!(status, previous);
        }

        let mut status = UpdateStatus::Available {
            current: "3.2.1".into(),
            latest: "3.3.0-beta.1".into(),
            notes: String::new(),
            html_url: String::new(),
            exe_url: None,
            sha256_url: None,
            is_prerelease: true,
        };
        assert!(status.can_check_or_change_channel());
        assert!(!change_update_channel(
            &mut channel,
            &mut status,
            UpdateChannel::Beta
        ));
        assert!(matches!(status, UpdateStatus::Available { .. }));
        assert!(change_update_channel(
            &mut channel,
            &mut status,
            UpdateChannel::Stable
        ));
        assert_eq!(channel, UpdateChannel::Stable);
        assert_eq!(status, UpdateStatus::Idle);
    }

    #[test]
    fn start_cooling_recording_auto_evicts_oldest_session_at_capacity() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_cooling_evict_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        // Pre-populate 12 completed sessions (MAX_SESSIONS) on disk before starting engine.
        let mut seed_recorder = CoolingRecorder::new(&dir);
        let mut seeded_ids = Vec::new();
        for idx in 0..12 {
            let id = seed_recorder
                .start(format!("Seed run {idx}"))
                .expect("start seed session");
            seed_recorder.stop().expect("stop seed session");
            seeded_ids.push(id);
        }
        assert_eq!(seed_recorder.summaries().len(), 12);
        let oldest_id = seeded_ids[0].clone();
        let second_id = seeded_ids[1].clone();

        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut handle = spawn_test_engine(&dir, cfg);
        let s0 = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            s.cooling_session_count == 12
        });
        assert!(!s0.cooling_recording);

        // Starting a 13th recording must succeed by evicting the oldest completed session.
        handle
            .send(EngineCommand::StartCoolingRecording)
            .expect("send StartCoolingRecording");
        let s_rec = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.cooling_recording);
        assert_eq!(
            s_rec.cooling_session_count, 11,
            "evicting the oldest completed session should leave 11 completed + 1 active"
        );
        assert!(
            !s_rec.cooling_sessions.iter().any(|s| s.id == oldest_id),
            "oldest session {oldest_id} must be evicted"
        );
        assert!(
            s_rec.cooling_sessions.iter().any(|s| s.id == second_id),
            "second-oldest session {second_id} must be retained"
        );
        assert!(
            s_rec
                .last_notice
                .as_deref()
                .is_some_and(|n| n.contains("replaced oldest")),
            "expected eviction notice, got {:?}",
            s_rec.last_notice
        );

        handle
            .send(EngineCommand::StopCoolingRecording)
            .expect("send StopCoolingRecording");
        let s_done = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            !s.cooling_recording && s.cooling_session_count == 12
        });
        assert_eq!(s_done.cooling_session_count, 12);
        assert!(!s_done.cooling_sessions.iter().any(|s| s.id == oldest_id));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rediscover_zones_retains_explicit_mode_across_in_flight_openrgb_probe() {
        let openrgb_meta = vec![OpenRgbControllerMeta {
            link: Default::default(),
            index: 0,
            device_type: 0,
            name: "ASUS ROG STRIX B650E".to_string(),
            slug: "asus-rog-strix-b650e".to_string(),
            vendor: "ASUS".to_string(),
            description: "Motherboard ARGB".to_string(),
            version: "1.0".to_string(),
            serial: "ORGB-MOBO-1".to_string(),
            location: "HID: \\\\?\\hid#vid_0b05&pid_19af".to_string(),
            location_key: "hid-vid_0b05-pid_19af".to_string(),
            led_count: 20,
            zones: vec![crate::openrgb::OpenRgbZoneInfo {
                setup: Default::default(),
                index: 0,
                name: "Addressable 1".to_string(),
                zone_type: crate::openrgb::OpenRgbZoneType::Linear,
                led_count: 20,
                leds_min: 1,
                leds_max: 120,
                start_led: 0,
                matrix_rows: 0,
                matrix_cols: 0,
                matrix_map: Vec::new(),
            }],
            active_mode: 0,
            direct_mode_index: Some(0),
            has_direct_mode: true,
            usb_vid_pid: Some((0x0B05, 0x19AF)),
            remote_sdk: false,
        }];

        // User starts with discovered OpenRGB zone, then dismisses it via RemoveZone.
        let mut zones = geometry::synthesize_hardware_zones(&[], &openrgb_meta);
        assert_eq!(zones.len(), 1);
        let dismissed_id = zones[0].id.clone();
        zones.clear();
        let dismissed_ids = vec![dismissed_id.clone()];

        // User clicks RediscoverZones -> clears dismissed_zone_ids in config and sets pending target_gen = 2.
        // Even if a dismissed_zone_ids entry were still present, explicit=true ignores dismissals.
        let mut pending: Option<u64> = Some(2);

        // Phase 0: Stale scan report from before hw_worker processed rescan_gen = 2.
        assert!(advance_explicit_rediscover(&mut pending, 1, true, false));
        assert_eq!(
            pending,
            Some(2),
            "stale pre-rescan report must not consume pending explicit rediscovery"
        );

        // Phase 1: Intermediate rescan report where HID finished (rescan_gen_acked = 2)
        // while OpenRGB's async TCP probe is still in flight (openrgb_meta empty).
        let explicit_mid = advance_explicit_rediscover(&mut pending, 2, true, true);
        assert!(explicit_mid);
        assert_eq!(
            pending,
            Some(2),
            "explicit rediscovery must stay active while OpenRGB async probe is in flight"
        );
        assert!(
            apply_discovered_hardware_zones(&mut zones, &[], &[], &dismissed_ids, explicit_mid)
                .is_none()
        );

        // Phase 2: Async OpenRGB probe completes with real controller metadata.
        let explicit_done = advance_explicit_rediscover(&mut pending, 2, true, false);
        assert!(explicit_done);
        assert_eq!(
            pending, None,
            "explicit rediscovery must clear once the OpenRGB probe settles"
        );
        let change = apply_discovered_hardware_zones(
            &mut zones,
            &[],
            &openrgb_meta,
            &dismissed_ids,
            explicit_done,
        )
        .expect("settled OpenRGB probe must restore dismissed OpenRGB zone");
        assert_eq!(change.added_count, 1);
        assert!(zones.iter().any(|z| z.id == dismissed_id));

        // Phase 3: Subsequent periodic scan must not run in explicit mode.
        assert!(!advance_explicit_rediscover(&mut pending, 2, true, false));

        // Phase 4: When OpenRGB is disabled, explicit mode clears as soon as rescan_gen lands.
        let mut pending_disabled = Some(3);
        assert!(advance_explicit_rediscover(
            &mut pending_disabled,
            3,
            false,
            true
        ));
        assert_eq!(pending_disabled, None);
    }

    #[test]
    fn update_modes_keep_demo_and_preview_offline_and_package_installs_manual() {
        assert_eq!(update_mode(true, false), UpdateMode::Disabled);
        assert_eq!(update_mode(false, true), UpdateMode::Disabled);
        assert_eq!(update_mode(true, true), UpdateMode::Disabled);
        #[cfg(windows)]
        assert_eq!(update_mode(false, false), UpdateMode::WindowsInstaller);
        #[cfg(not(windows))]
        assert_eq!(update_mode(false, false), UpdateMode::ReleasePage);
    }

    #[test]
    fn periodic_auto_update_check_honors_initial_delay_and_24h_interval() {
        let t0 = Instant::now();
        let idle = UpdateStatus::Idle;
        let up_to_date = UpdateStatus::UpToDate {
            current: "2.10.0".to_string(),
            checked_at: "12:00".to_string(),
        };

        // Disabled -> never checks.
        assert!(!should_auto_check_updates(
            false,
            &idle,
            Duration::from_secs(60),
            None,
            t0
        ));

        // Initial launch grace period: <10s false, >=10s true.
        assert!(!should_auto_check_updates(
            true,
            &idle,
            Duration::from_secs(9),
            None,
            t0
        ));
        assert!(should_auto_check_updates(
            true,
            &idle,
            Duration::from_secs(10),
            None,
            t0
        ));

        // After first check, waits full 24h before re-checking on UpToDate or Idle.
        let almost_24h = t0 + AUTO_UPDATE_RECHECK_INTERVAL - Duration::from_secs(1);
        let at_24h = t0 + AUTO_UPDATE_RECHECK_INTERVAL;
        assert!(!should_auto_check_updates(
            true,
            &up_to_date,
            Duration::from_secs(24 * 60 * 60),
            Some(t0),
            almost_24h
        ));
        assert!(should_auto_check_updates(
            true,
            &up_to_date,
            Duration::from_secs(24 * 60 * 60),
            Some(t0),
            at_24h
        ));
        assert!(!should_auto_check_updates(
            true,
            &idle,
            Duration::from_secs(3600),
            Some(t0),
            t0 + Duration::from_secs(3600)
        ));
        assert!(should_auto_check_updates(
            true,
            &idle,
            Duration::from_secs(24 * 60 * 60),
            Some(t0),
            at_24h
        ));

        // Never interrupts Checking, Available, Downloading, ReadyToRestart, or Error.
        for blocked in [
            UpdateStatus::Checking,
            UpdateStatus::Available {
                current: "2.10.0".to_string(),
                latest: "3.0.0".to_string(),
                notes: String::new(),
                html_url: String::new(),
                exe_url: None,
                sha256_url: None,
                is_prerelease: false,
            },
            UpdateStatus::Downloading {
                latest: "3.0.0".to_string(),
                progress_pct: 50,
            },
            UpdateStatus::ReadyToRestart {
                latest: "3.0.0".to_string(),
                staged_exe: "Airglow.exe".to_string(),
            },
            UpdateStatus::Error("offline".to_string()),
        ] {
            assert!(
                !should_auto_check_updates(
                    true,
                    &blocked,
                    Duration::from_secs(48 * 60 * 60),
                    Some(t0),
                    t0 + Duration::from_secs(48 * 60 * 60)
                ),
                "auto update check must not fire while status is {blocked:?}"
            );
        }
    }

    #[test]
    fn shutdown_with_dead_lhm_and_multiple_driven_channels_completes_quickly() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        if hardware_output_disabled() {
            return;
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();

        let data_json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 9",
                    "HardwareId": "/amdcpu/0",
                    "Children": [{
                        "Text": "Temperatures",
                        "Children": [{
                            "Text": "Core (Tctl/Tdie)",
                            "Type": "Temperature",
                            "SensorId": "/amdcpu/0/temperature/0",
                            "Value": "52.0 °C"
                        }]
                    }]
                },
                {
                    "Text": "Motherboard",
                    "HardwareId": "/lpc/nct6798d",
                    "Children": [{
                        "Text": "Controls",
                        "Children": [
                            { "Text": "Fan #1", "Type": "Control", "Value": "50.0 %", "SensorId": "/lpc/nct6798d/control/0" },
                            { "Text": "Fan #2", "Type": "Control", "Value": "50.0 %", "SensorId": "/lpc/nct6798d/control/1" },
                            { "Text": "Fan #3", "Type": "Control", "Value": "50.0 %", "SensorId": "/lpc/nct6798d/control/2" }
                        ]
                    }]
                }
            ]
        })
        .to_string();

        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_srv);
        let set_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let set_count_bg = Arc::clone(&set_count);
        let srv = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = [0u8; 4096];
                        if let Ok(n) = stream.read(&mut buf) {
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let first_line = req.lines().next().unwrap_or("");
                            if first_line.starts_with("POST ") && first_line.contains("value=75") {
                                set_count_bg.fetch_add(1, Ordering::SeqCst);
                            }
                            let body = if first_line.starts_with("GET /data.json") {
                                data_json.as_str()
                            } else {
                                "{\"result\":\"ok\"}"
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            // Drop listener explicitly to simulate LHM exiting before Airglow shuts down.
            drop(listener);
        });

        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_fast_shutdown_dead_lhm_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url = format!("http://{addr}");
        cfg.settings.demo_mode = false;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut handle = spawn_test_engine(&dir, cfg);
        let _ = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
            s.sensors.lhm_connected && s.lhm_channels.len() == 3
        });

        for ch in [
            "/lpc/nct6798d/control/0",
            "/lpc/nct6798d/control/1",
            "/lpc/nct6798d/control/2",
        ] {
            handle
                .send(EngineCommand::SetFanChannelMode {
                    channel_id: ch.to_string(),
                    mode: FanChannelMode::Steady { duty: 75 },
                })
                .expect("drive LHM channel");
        }

        let wait_drive = Instant::now() + Duration::from_secs(2);
        while Instant::now() < wait_drive && set_count.load(Ordering::SeqCst) < 3 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(set_count.load(Ordering::SeqCst), 3);

        // Kill mock LHM server BEFORE shutting down Airglow.
        stop_srv.store(true, Ordering::Relaxed);
        let _ = srv.join();

        // SystemShutdown + handle.shutdown() must short-circuit on the first transport error
        // and finish well below the old multi-channel 7.5s-45s timeout hang.
        let t0 = Instant::now();
        handle
            .send(EngineCommand::SystemShutdown)
            .expect("send SystemShutdown");
        handle.shutdown();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_secs(4),
            "shutdown with dead LHM and 3 driven channels must short-circuit quickly, took {elapsed:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nzxt_handover_duty_only_advances_after_a_confirmed_write() {
        assert_eq!(nzxt_handover_duty(None, None, None), DEFAULT_DROP_FAILSAFE_DUTY);
        assert_eq!(nzxt_handover_duty(Some(40), None, None), DEFAULT_DROP_FAILSAFE_DUTY);
        assert_eq!(nzxt_handover_duty(None, Some(75), None), 75);
        assert_eq!(nzxt_handover_duty(None, Some(25), Some(80)), 80);
        assert_eq!(nzxt_handover_duty(Some(40), Some(85), None), 85);

        let mut last_requested = Some(25);
        assert!(!park_nzxt_fans(&mut last_requested, None, Some(80), |duty| {
            assert_eq!(duty, 80);
            false
        }));
        assert_eq!(last_requested, Some(25));
        assert!(park_nzxt_fans(&mut last_requested, Some(20), Some(80), |duty| {
            assert_eq!(duty, 80);
            true
        }));
        assert_eq!(last_requested, Some(80));
    }

    #[test]
    fn suspend_requires_confirmed_usb_handover_with_or_without_lhm() {
        let mut state = SuspendSyncState::default();
        assert_eq!(state.outcome(1), None);
        state.finish_usb(1, false);
        assert_eq!(state.outcome(1), Some(false));
        state.finish_usb(1, true);
        assert_eq!(state.outcome(1), Some(false));
        assert_eq!(state.outcome(2), None);
        state.finish_usb(2, true);
        assert_eq!(state.outcome(2), Some(true));

        state.required_lhm_release = 5;
        state.finish_usb(3, false);
        state.lhm_release_result = Some((4, true));
        assert_eq!(state.outcome(3), None);
        state.lhm_release_result = Some((5, true));
        assert_eq!(state.outcome(3), Some(false));
        state.finish_usb(4, true);
        assert_eq!(state.outcome(4), Some(true));
        state.lhm_release_result = Some((5, false));
        assert_eq!(state.outcome(4), Some(false));
    }

    #[test]
    fn suspend_with_no_open_fans_needs_no_write() {
        let mut manager = HidOutputManager::new();
        let mut last_requested = None;
        let ok = park_nzxt_fans(&mut last_requested, None, None, |duty| {
            manager.handover_fans(duty, Duration::ZERO)
        });
        assert!(ok);
        assert_eq!(manager.last_fan_duty(), None);
    }

    #[test]
    fn apply_preset_to_scene_clamps_out_of_range_values() {
        let mut scene = SceneConfig::default();
        let params = SceneParams {
            speed: 255,
            saturation: 255,
            ..SceneParams::default()
        };
        let ov_params = SceneParams {
            speed: 200,
            saturation: 250,
            ..SceneParams::default()
        };
        let mut zone_overrides = BTreeMap::new();
        zone_overrides.insert(
            "z0".to_string(),
            crate::config::ZoneOverride {
                effect: EffectId::Solid,
                params: ov_params,
                studio_stack: None,
            },
        );
        let preset = Preset {
            id: "test".to_string(),
            name: "Test".to_string(),
            description: String::new(),
            effect: EffectId::Solid,
            params,
            brightness: 255,
            fan_curve: String::new(),
            studio_stack: None,
            zone_overrides,
        };
        apply_preset_to_scene(&mut scene, &preset);
        assert_eq!(scene.brightness, 100);
        assert_eq!(scene.params.speed, 100);
        assert_eq!(scene.params.saturation, 100);
        let ov = scene.zone_overrides.get("z0").unwrap();
        assert_eq!(ov.params.speed, 100);
        assert_eq!(ov.params.saturation, 100);
    }

    #[test]
    fn rgb_crossfader_keys_by_zone_id_on_reorder_and_retargets_mid_fade_smoothly() {
        let mut cfg = AppConfig::default();
        cfg.scene.effect = EffectId::Solid;
        cfg.scene.params.color = [200, 0, 0];
        let mut frames = render_all_frames(
            &cfg.zones,
            &cfg.scene,
            0.0,
            &SensorSnapshot::default(),
            &InputContext::empty(),
            None,
        );
        // Make zone 0 pure red [200,0,0] and zone 1 pure yellow [200,200,0]
        let z0_id = frames[0].zone_id.clone();
        let z1_id = frames[1].zone_id.clone();
        frames[1].colors.fill([200, 200, 0]);

        let t0 = Instant::now();
        let mut xf = RgbCrossfader::new(CROSSFADE_DURATION);
        assert!(!xf.apply(&mut frames, t0));
        xf.trigger_from_frames(&frames, t0);

        // Swap zone order (zone 1 first, zone 0 second) and fade toward blue [0, 0, 200].
        let mut target_blue = vec![frames[1].clone(), frames[0].clone()];
        target_blue[0].colors.fill([0, 0, 200]);
        target_blue[1].colors.fill([0, 0, 200]);

        let t_mid = t0 + Duration::from_millis(175);
        assert!(xf.apply_in_place(&mut target_blue, t_mid));
        // Because from_colors is keyed by zone_id (not slice index zi):
        // target_blue[0] is z1 (was [200, 200, 0]) -> halfway to [0, 0, 200] is [100, 100, 100]!
        // target_blue[1] is z0 (was [200, 0, 0])   -> halfway to [0, 0, 200] is [100, 0, 100]!
        assert_eq!(target_blue[0].zone_id, z1_id);
        assert_eq!(target_blue[0].colors[0], [100, 100, 100]);
        assert_eq!(target_blue[1].zone_id, z0_id);
        assert_eq!(target_blue[1].colors[0], [100, 0, 100]);

        // Mid-fade retarget at t_mid toward green [0, 200, 0] must start from [100, 0, 100] (not snap!).
        xf.trigger_from_frames(&target_blue, t_mid);
        let mut target_green = target_blue.clone();
        target_green[0].colors.fill([0, 200, 0]);
        target_green[1].colors.fill([0, 200, 0]);
        assert!(xf.apply_in_place(&mut target_green, t_mid));
        assert_eq!(target_green[1].colors[0], [100, 0, 100]);

        // Halfway through the retargeted fade (t_mid + 175ms): [100,0,100] -> [0,200,0] = [50,100,50].
        let mut target_green_mid = target_blue.clone();
        target_green_mid[0].colors.fill([0, 200, 0]);
        target_green_mid[1].colors.fill([0, 200, 0]);
        assert!(xf.apply_in_place(&mut target_green_mid, t_mid + Duration::from_millis(175)));
        assert_eq!(target_green_mid[1].colors[0], [50, 100, 50]);
    }

    #[test]
    fn automation_snooze_yields_to_manual_edits_and_falls_back_from_deleted_fan_curve() {
        let mut cfg = AppConfig::default();
        cfg.fan_curves.insert(
            "quiet_custom".to_string(),
            vec![
                CurvePoint { temp: 35, duty: 25 },
                CurvePoint { temp: 75, duty: 70 },
            ],
        );
        cfg.automations = vec![
            AutomationRule {
                id: "rule_broken_fan".to_string(),
                enabled: true,
                trigger: automations::Trigger::Locked,
                action: Action::FanCurve {
                    curve: "deleted_curve".to_string(),
                },
            },
            AutomationRule {
                id: "rule_valid_fan".to_string(),
                enabled: true,
                trigger: automations::Trigger::Locked,
                action: Action::FanCurve {
                    curve: "quiet_custom".to_string(),
                },
            },
            AutomationRule {
                id: "rule_dim".to_string(),
                enabled: true,
                trigger: automations::Trigger::Locked,
                action: Action::Dim { brightness: 20 },
            },
        ];

        let raw = AutomationStatus {
            paused: false,
            active_ids: vec![
                "rule_broken_fan".to_string(),
                "rule_valid_fan".to_string(),
                "rule_dim".to_string(),
            ],
            light_winner: Some("rule_dim".to_string()),
            fan_winner: Some("rule_broken_fan".to_string()),
        };

        // 1) Unsnoozed: broken fan_winner falls back to next active valid curve ("quiet_custom"),
        // and light_winner dims scene brightness to 20.
        let mut snoozed_light = None;
        let mut snoozed_fan = None;
        let mut eff_status = AutomationStatus::default();
        apply_automation_snooze(&raw, &mut snoozed_light, &mut snoozed_fan, &mut eff_status);
        let (scene1, curve1) = compute_effective(&cfg, &eff_status, false, &IpcRuntimeState::default());
        assert_eq!(scene1.brightness, 20);
        assert_eq!(curve1, "quiet_custom");

        // 2) User manually sets brightness to 85 -> snoozes active light_winner ("rule_dim").
        cfg.scene.brightness = 85;
        snoozed_light = eff_status.light_winner.clone();
        apply_automation_snooze(&raw, &mut snoozed_light, &mut snoozed_fan, &mut eff_status);
        assert_eq!(snoozed_light.as_deref(), Some("rule_dim"));
        assert_eq!(eff_status.light_winner, None);
        let (scene2, _) = compute_effective(&cfg, &eff_status, false, &IpcRuntimeState::default());
        assert_eq!(scene2.brightness, 85);

        // 3) When rule deactivates (light_winner becomes None), snooze latch clears so a future
        // re-trigger fires normally.
        let raw_inactive = AutomationStatus::default();
        apply_automation_snooze(
            &raw_inactive,
            &mut snoozed_light,
            &mut snoozed_fan,
            &mut eff_status,
        );
        assert_eq!(snoozed_light, None);
    }

    #[test]
    fn trial_reverts_on_exit_and_multi_display_zones_receive_distinct_screen_frames() {
        // 1) Active trial reverts before exit save; ApplyFanTune updates t.before_curve.
        let mut cfg = AppConfig::default();
        let orig_effect = cfg.scene.effect;
        let mut trial = Some(TrialState {
            info: TrialInfo {
                preset_id: "night".to_string(),
                preset_name: "Night".to_string(),
            },
            before_scene: cfg.scene.clone(),
            before_curve: "balanced".to_string(),
            before_preset: Some("balanced".to_string()),
        });
        cfg.scene.effect = EffectId::Off;
        cfg.active_curve = "silent".to_string();
        // Simulate ApplyFanTune during trial updating before_curve to TUNED_CURVE
        if let Some(ref mut t) = trial {
            t.before_curve = TUNED_CURVE.to_string();
        }
        assert!(revert_active_trial_for_exit(&mut cfg, &mut trial));
        assert!(trial.is_none());
        assert_eq!(cfg.scene.effect, orig_effect);
        assert_eq!(cfg.active_curve, TUNED_CURVE);
        assert_eq!(cfg.active_preset.as_deref(), Some("balanced"));

        // 2) Multi-display screen routing: base scene on display 1 (red), zone 1 override on display 2 (blue).
        let mut mcfg = AppConfig::default();
        assert!(mcfg.zones.len() >= 2);
        mcfg.scene.on = true;
        mcfg.scene.brightness = 100;
        mcfg.scene.effect = EffectId::Screen;
        mcfg.scene.params.display = 1;
        mcfg.scene.params.saturation = 0;
        let z1_id = mcfg.zones[1].id.clone();
        mcfg.scene.zone_overrides.insert(
            z1_id,
            ZoneOverride {
                effect: EffectId::Screen,
                params: SceneParams {
                    display: 2,
                    saturation: 0,
                    ..SceneParams::default()
                },
                studio_stack: None,
            },
        );

        let mut displays = Vec::new();
        collect_needed_screen_displays(&mcfg.zones, &mcfg.scene, &mut displays);
        assert_eq!(displays, vec![1, 2]);

        let red_screen = ScreenFrame::from_grid(2, 2, vec![[1.0, 0.0, 0.0]; 4]);
        let blue_screen = ScreenFrame::from_grid(2, 2, vec![[0.0, 0.0, 1.0]; 4]);
        let primary_ctx = InputContext::new(Some(red_screen), None);
        let mut extra = HashMap::new();
        extra.insert(2u8, blue_screen);

        let geoms: Vec<ZoneGeometry> = mcfg.zones.iter().map(ZoneGeometry::from_layout).collect();
        let mut frames = rebuild_zone_frame_shells(&mcfg.zones, &geoms);
        let mut scratch = EffectScratch::new();
        render_all_frames_into_with_clocks(
            &mcfg.zones,
            &geoms,
            &mcfg.scene,
            0.0,
            0.0,
            0.0,
            &HashMap::new(),
            &SensorSnapshot::default(),
            &primary_ctx,
            Some(&extra),
            None,
            &mut scratch,
            &mut frames,
        );
        // Zone 0 (display 1) renders red; Zone 1 (display 2) renders blue!
        assert!(frames[0].colors[0][0] > 200 && frames[0].colors[0][2] == 0);
        assert!(frames[1].colors[0][2] > 200 && frames[1].colors[0][0] == 0);

        // 3) SceneCrossfadeSig detects brightness, color, and override changes.
        let sig_a = SceneCrossfadeSig::from_scene(&mcfg.scene);
        let mut mod_b = mcfg.scene.clone();
        mod_b.brightness = 50;
        assert_ne!(sig_a, SceneCrossfadeSig::from_scene(&mod_b));
        let mut mod_c = mcfg.scene.clone();
        mod_c.params.color = [12, 34, 56];
        assert_ne!(sig_a, SceneCrossfadeSig::from_scene(&mod_c));

        // 4) Emergency handover context trips workers, clears LHM targets, and signals shutdown
        //    (tested on an isolated context so sibling parallel engine tests are not halted).
        execute_emergency_fan_handover_for(&[]);
        let shared_cfg = Arc::new((
            Mutex::new(WorkerSharedConfig {
                fan_power: FanPower::Running,
                lhm_url: String::new(),
                lhm_source_gen: 0,
                demo_mode: false,
                lhm_auth: None,
                lhm_targets: BTreeMap::from([("/lpc/0/control/0".to_string(), 80)]),
                lhm_targets_gen: 1,
                lhm_force_resend_gen: 0,
                lhm_release_gen: 0,
                backend_setup: None,
                tune_running: true,
                lhm_test_ids: Vec::new(),
                lhm_curve_ids: HashSet::new(),
                temp_source: crate::config::TempSource::Max,
                fan_min_duty: crate::config::MIN_FAN_DUTY,
                fan_failsafe_duty: 70,
                watched_exes_lower: Vec::new(),
                watched_exes_gen: 0,
                lit_vendors: Vec::new(),
                ui_active: false,
                force_conflict_scan_gen: 0,
                lhm_reset_gen: 0,
                stop: false,
            }),
            Condvar::new(),
        ));
        let hw_desired = Arc::new((
            Mutex::new(HwDesiredState {
                frames: None,
                frame_check: None,
                zone_orders: Vec::new(),
                zone_ids: Vec::new(),
                dismissed_zone_ids: Vec::new(),
                zone_meta_gen: 0,
                frame_gen: 0,
                fan_duty: Some(55),
                fan_min_duty: crate::config::MIN_FAN_DUTY,
                fan_power: FanPower::Running,
                awaiting_sensor: false,
                first_sample_deadline: None,
                hubs: HubInterlock::default(),
                openrgb_enabled: false,
                openrgb_host: String::new(),
                openrgb_port: 6742,
                openrgb_cfg_gen: 0,
                resize: None,
                rescan_gen: 0,
                led_paused: false,
                blackout_gen: 0,
                blackout_ack_gen: 0,
                suspend_fan_gen: 0,
                suspend_ack_gen: 0,
                resume_gen: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let isolated_ctx = Arc::new(EmergencyHandoverContext {
            tripped: AtomicBool::new(false),
            shared_cfg: Arc::clone(&shared_cfg),
            hw_desired: Arc::clone(&hw_desired),
            sensor_handover_done: Arc::new((Mutex::new(true), Condvar::new())),
            hw_handover_done: Arc::new((Mutex::new(true), Condvar::new())),
            last_driven_lhm: Mutex::default(),
        });
        execute_emergency_fan_handover_for(&[Arc::clone(&isolated_ctx)]);
        assert!(isolated_ctx.tripped.load(Ordering::SeqCst));
        let wcfg_after = shared_cfg.0.lock().unwrap();
        assert!(wcfg_after.stop);
        assert!(!wcfg_after.tune_running);
        assert!(wcfg_after.lhm_targets.is_empty());
        assert_eq!(wcfg_after.lhm_release_gen, 1);
        assert!(hw_desired.0.lock().unwrap().shutdown);
    }

    #[test]
    fn cooling_save_failure_surfaces_in_memory_warning_and_ipc_commands_reply_immediately() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_engine_cooling_and_ipc_reply_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        let mut cfg = AppConfig::default();
        cfg.settings.lhm_url.clear();
        cfg.settings.demo_mode = true;
        cfg.settings.openrgb_enabled = false;
        cfg.auto_check_updates = false;
        cfg.automations_paused = true;

        let mut handle = spawn_test_engine(&dir, cfg);
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.tick_count >= 1);

        // 1) IPC commands reply immediately upon command processing instead of waiting for tick end.
        let (reply_tx, reply_rx) = mpsc::channel();
        handle
            .send(EngineCommand::IpcSetMode {
                mode: IpcLightingMode::Ambient,
                reply: reply_tx,
            })
            .expect("send IpcSetMode");
        assert!(matches!(
            reply_rx
                .recv_timeout(Duration::from_millis(500))
                .expect("immediate IpcSetMode reply"),
            IpcCommandReply::ModeApplied {
                mode: IpcLightingMode::Ambient,
                ..
            }
        ));

        // 2) Start recording cleanly, then place a blocker directory at `<dir>/cooling-sessions.json.tmp`
        //    so `StopCoolingRecording` keeps the session in memory while surfacing the save-error warning.
        handle
            .send(EngineCommand::StartCoolingRecording)
            .expect("send StartCoolingRecording");
        let _ = wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.cooling_recording);

        let blocker_tmp_dir = dir.join("cooling-sessions.json.tmp");
        std::fs::create_dir_all(&blocker_tmp_dir).expect("create blocker directory at tmp path");

        handle
            .send(EngineCommand::StopCoolingRecording)
            .expect("send StopCoolingRecording");
        let stopped = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
            !s.cooling_recording && s.cooling_session_count >= 1
        });
        assert!(
            stopped
                .last_notice
                .as_deref()
                .is_some_and(|n| n.contains("in memory only") && n.contains("save failed")),
            "expected in-memory save-failure warning notice, got {:?}",
            stopped.last_notice
        );

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
