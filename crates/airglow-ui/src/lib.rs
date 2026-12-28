//! Airglow 2.0 (Iced 0.14 + pure-Rust hardware core + Tauri tray-icon).

pub mod aurora_sky;
pub mod bento_grid;
pub mod brand;
pub mod canvas_ambient;
pub mod canvas_colorwheel;
pub mod canvas_curves;
pub mod canvas_stage;
pub mod canvas_widgets;
mod dev_snapshot;
#[cfg(test)]
mod chapter_proof;
mod chapters;
mod guide;
mod review;
mod sensor_browser;
pub use guide::SetupGoal;
pub mod live_accent;
pub mod motion;
pub mod platform;
pub mod setup_ui;
pub mod shell;
pub mod stage_smooth;
pub mod theme;
#[cfg_attr(target_os = "linux", path = "tray_linux.rs")]
pub mod tray;
#[cfg(target_os = "linux")]
mod platform_linux;
#[cfg(target_os = "linux")]
mod linux_monitors;
mod tray_types;
pub mod views;
pub mod views_lighting;
pub mod views_palette;
pub mod views_system;
pub mod channel_ui;
pub mod report_ui;
pub mod usb_ui;

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use airglow_core::automations::{ALL_DAYS_MASK, Action, AutomationRule, Trigger};
use airglow_core::config::{
    ACCENT_SWATCHES, CurvePoint, DesignId, FanChannelMode, MIN_FAN_DUTY, OverviewTileKind,
    RigStyle, TempSource, TempUnit, UpdateChannel, WindowState, ZoneConfig, ZoneOverride,
    format_hex_rgb, parse_hex_rgb,
};
use airglow_core::effects::{
    BlendMode, EffectId, HARMONIES, Layer, LayerKind, LayerStack, SceneParams,
};
use airglow_core::engine::{EngineCommand, EngineHandle, EngineSnapshot};
use airglow_core::sensors;
use airglow_core::setup;
use airglow_core::updates::UpdateStatus;
use iced::futures::SinkExt;
use iced::widget::{
    Space, button, column, container, image, operation, row, stack, text,
};
use iced::{
    Alignment, Element, Event, Length, Point, Size, Subscription, Task, Theme, keyboard, window,
};

use crate::canvas_ambient::{BackdropMotesCanvas, build_backdrop_handle};
use crate::canvas_stage::StageMessage;
use crate::platform::{
    GlobalHotkeyAction, GlobalHotkeyManager, PowerSessionEvent, PowerSessionMonitor,
    SingleInstanceGuard, SingleInstanceResult,
};
use crate::theme::DesignTokens;
use crate::tray::{RawTrayEvents, TrayAction, TrayController, TrayMenuState};
use crate::views_palette::{
    PALETTE_INPUT_ID, PALETTE_SCROLL_ID, filtered_palette_items, palette_scroll_into_view,
};

static SINGLE_INSTANCE: Mutex<Option<SingleInstanceGuard>> = Mutex::new(None);
static LAUNCH_FLAGS: OnceLock<LaunchFlags> = OnceLock::new();

fn launch_flags() -> &'static LaunchFlags {
    LAUNCH_FLAGS.get_or_init(parse_launch_flags)
}

#[derive(Debug, Clone, Copy)]
pub enum SceneParamPatch {
    Primary([u8; 3]),
    Secondary([u8; 3]),
    HotColor([u8; 3]),
    Speed(u8),
    Angle(u16),
    Size(u8),
    Saturation(u8),
    Tail(u8),
    Reverse(bool),
    CoolTemp(u8),
    HotTemp(u8),
    Mirror(bool),
    Display(u8),
    Sensitivity(u8),
    HueShift(u16),
    Floor(u8),
    TempSource(TempSource),
}

#[derive(Debug, Clone, Copy)]
pub enum LayerPatch {
    Enabled(bool),
    Blend(BlendMode),
    Opacity(u8),
    Color([u8; 3]),
    Secondary([u8; 3]),
    Speed(u8),
    Angle(u16),
    Scale(u8),
    Reverse(bool),
    React(u8),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct HistSummary {
    pub min: f32,
    pub max: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct HistSummarySlot {
    ptr: usize,
    len: usize,
    max_samples: usize,
    summary: Option<HistSummary>,
}

const MAX_UNDO_DEPTH: usize = 30;
const STUDIO_UNDO_COALESCE_WINDOW: Duration = Duration::from_millis(300);
const TOAST_DURATION_SECS: f32 = 3.5;
/// Self-heal timeout in case Iced/winit ever drops an in-flight `window::open` task
/// without delivering `Message::WindowOpened`.
const PENDING_WINDOW_TIMEOUT: Duration = Duration::from_secs(5);
const FIREFLY_MOTH_PNG: &[u8] = include_bytes!("../assets/firefly.png");
const FIREFLY_DUSK_PNG: &[u8] = include_bytes!("../assets/firefly-dusk.png");

fn crash_log_path() -> std::path::PathBuf {
    airglow_core::engine::active_profile_dir().join("airglow-crash.log")
}

fn log_app_event(level: &str, message: &str) {
    use std::io::Write as _;
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "[unix={ts}] [{level}] {message}");
    }
}

fn install_panic_hook() {
    static PANIC_DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Release motherboard Super I/O fan headers to BIOS and park NZXT USB fans at safe duty
        // BEFORE capturing symbols or blocking on a modal Win32 crash dialog.
        airglow_core::engine::emergency_fan_handover();
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let bt = std::backtrace::Backtrace::force_capture();
        log_app_event("PANIC", &format!("panic at {location}: {payload}\n{bt}"));
        if !PANIC_DIALOG_SHOWN.swap(true, Ordering::Relaxed) {
            platform::show_fatal_error_dialog(
                "Airglow crashed",
                &format!(
                    "Airglow encountered an unexpected error and had to close.\n\n{payload}\n\nCrash details were saved to:\n{}",
                    crash_log_path().display()
                ),
            );
        }
        prev(info);
    }));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StudioUndoKind {
    Discrete,
    LayerEdit(u64),
    ColorPick(u64),
    MasterSpeed,
}

#[derive(Debug, Default)]
struct StudioUndoCoalescer {
    last: Option<(StudioUndoKind, Instant)>,
}

impl StudioUndoCoalescer {
    fn should_push(&mut self, kind: StudioUndoKind, now: Instant) -> bool {
        if kind == StudioUndoKind::Discrete {
            self.last = None;
            return true;
        }
        let coalesce = self.last.is_some_and(|(prev_kind, prev_at)| {
            prev_kind == kind
                && now.saturating_duration_since(prev_at) <= STUDIO_UNDO_COALESCE_WINDOW
        });
        self.last = Some((kind, now));
        !coalesce
    }

    fn reset(&mut self) {
        self.last = None;
    }
}

fn allow_studio_undo_shortcut(
    tab: Tab,
    palette_open: bool,
    compact_window: bool,
    show_shortcuts: bool,
    text_input_focused: bool,
) -> bool {
    tab == Tab::Studio
        && !palette_open
        && !compact_window
        && !show_shortcuts
        && !text_input_focused
}

fn allow_tab_shortcut(
    palette_open: bool,
    compact_window: bool,
    show_shortcuts: bool,
    text_input_focused: bool,
) -> bool {
    !palette_open && !compact_window && !show_shortcuts && !text_input_focused
}

/// Tracks whether a dispatched UI message indicates active text entry (`Some(true)`)
/// or unmounts/leaves text inputs via submit, overlay close, or mode switch (`Some(false)`).
fn text_input_focus_transition(message: &Message) -> Option<bool> {
    if matches!(
        message,
        Message::SensorSearchChanged(_)
            | Message::WorkspaceNameDraftChanged(_)
            | Message::WorkspaceRenameDraftChanged(_)
            | Message::PaletteQueryChanged(_)
            | Message::AccentHexDraftChanged(_)
            | Message::LookNameDraftChanged(_)
            | Message::LightingHexDraftChanged(_)
            | Message::PresetNameDraftChanged(_)
            | Message::StudioHexDraftChanged(_)
            | Message::StudioSaveNameChanged(_)
            | Message::SetAutoStartDraft(_)
            | Message::SetAutoEndDraft(_)
            | Message::SetAutoExeDraft(_)
            | Message::SetAutoIdleDraft(_)
            | Message::SetAutoTempDraft(_)
            | Message::ImportBackupPathChanged(_)
            | Message::SetLhmUrl(_)
            | Message::SetTariffDraft(_)
            | Message::SetOpenRgbHost(_)
            | Message::SetOpenRgbPort(_)
    ) {
        Some(true)
    } else if matches!(
        message,
        Message::SelectTab(_)
            | Message::SelectSettingsSection(_)
            | Message::JumpSettingsSection(_)
            | Message::EscapePressed
            | Message::WindowFocusChanged(false)
            | Message::WindowClosed(_)
            | Message::ToggleCommandPalette
            | Message::CloseCommandPalette
            | Message::PaletteExecuteSelected
            | Message::PaletteExecuteIndex(_)
            | Message::ToggleShortcuts
            | Message::ToggleCompactMode
            | Message::ToggleTheaterRig
            | Message::ToggleEditTilesMode
            | Message::ToggleAddTileCatalog
            | Message::OpenAddTileFromPalette
            | Message::SetAddTileTab(_)
            | Message::ToggleWorkspacesBar
            | Message::ToggleWorkspaceCreate
            | Message::ToggleWorkspaceRename
            | Message::CreateWorkspace
            | Message::ConfirmWorkspaceRename
            | Message::DeleteWorkspace(_)
            | Message::ToggleCustomizeDrawer
            | Message::OpenCustomizeFromPalette
            | Message::SetStudioLeftTab(_)
            | Message::SetAutoTriggerDraft(_)
            | Message::SaveStudioEffect(_)
    ) {
        Some(false)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Lighting,
    Studio,
    Fans,
    Automations,
    Devices,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::Overview,
        Tab::Lighting,
        Tab::Studio,
        Tab::Fans,
        Tab::Automations,
        Tab::Devices,
        Tab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Lighting => "Lighting",
            Self::Studio => "Studio",
            Self::Fans => "Fans",
            Self::Automations => "Automations",
            Self::Devices => "Devices",
            Self::Settings => "Settings",
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Lighting => "lighting",
            Self::Studio => "studio",
            Self::Fans => "fans",
            Self::Automations => "automations",
            Self::Devices => "devices",
            Self::Settings => "settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PulseSpan {
    OneMin,
    FiveMin,
    TenMin,
}

impl PulseSpan {
    pub const ALL: [PulseSpan; 3] = [PulseSpan::OneMin, PulseSpan::FiveMin, PulseSpan::TenMin];

    pub fn from_mins(mins: u8) -> Self {
        match mins {
            1 => Self::OneMin,
            10 => Self::TenMin,
            _ => Self::FiveMin,
        }
    }

    pub fn mins(self) -> u8 {
        match self {
            Self::OneMin => 1,
            Self::FiveMin => 5,
            Self::TenMin => 10,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OneMin => "1 min",
            Self::FiveMin => "5 min",
            Self::TenMin => "10 min",
        }
    }

    /// The sensor worker normally polls every two seconds. Use a borrowed
    /// suffix so a shorter Overview window never copies history each frame.
    pub(crate) fn recent(self, history: &[f32]) -> &[f32] {
        &history[history.len().saturating_sub(self.max_samples())..]
    }

    pub fn max_samples(self) -> usize {
        match self {
            Self::OneMin => 30,
            Self::FiveMin => 150,
            Self::TenMin => 300,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoTriggerDraft {
    TimeWindow,
    AppRunning,
    Idle,
    Locked,
    TempAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoActionDraft {
    ApplyPreset,
    LightsOff,
    Dim,
    FanCurve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarterIdea {
    SunsetDim,
    GamingBoost,
    QuietWhenIdle,
    ThermalBoost,
}

impl StarterIdea {
    fn action(self) -> Action {
        match self {
            Self::SunsetDim => Action::Dim { brightness: 20 },
            Self::GamingBoost => Action::ApplyPreset {
                preset: "gaming".into(),
            },
            Self::QuietWhenIdle => Action::FanCurve {
                curve: "silent".into(),
            },
            Self::ThermalBoost => Action::FanCurve {
                curve: "performance".into(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Updates,
    General,
    LightingCooling,
    SensorsDevices,
    BackupDiagnostics,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 6] = [
        Self::Appearance,
        Self::Updates,
        Self::General,
        Self::LightingCooling,
        Self::SensorsDevices,
        Self::BackupDiagnostics,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Updates => "Updates and about",
            Self::General => "General",
            Self::LightingCooling => "Lighting and cooling",
            Self::SensorsDevices => "Sensors and devices",
            Self::BackupDiagnostics => "Backup and diagnostics",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "✦",
            Self::Updates => "↻",
            Self::General => "⚙",
            Self::LightingCooling => "☼",
            Self::SensorsDevices => "◈",
            Self::BackupDiagnostics => "⛁",
        }
    }

    /// Compact label for the sidebar's nested section list.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Updates => "Updates and about",
            Self::General => "General",
            Self::LightingCooling => "Lighting and cooling",
            Self::SensorsDevices => "Sensors and devices",
            Self::BackupDiagnostics => "Backup and diagnostics",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Design, accent colour, looks and interface size",
            Self::Updates => "Version, updates and keyboard shortcuts",
            Self::General => "Units, energy price, startup and history",
            Self::LightingCooling => "Sleep and lock behaviour, fan safety",
            Self::SensorsDevices => "Full install, sensors, OpenRGB and conflicts",
            Self::BackupDiagnostics => "Back up your rig, open the data folder, reset",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddTileTab {
    Controls,
    Sensors,
    LiveLhm,
}

#[derive(Debug, Clone)]
pub struct PollBackgroundData {
    show_requested: bool,
    #[cfg(target_os = "linux")]
    activation: Option<platform_linux::Activation>,
    hk_actions: Vec<GlobalHotkeyAction>,
    tray_events: RawTrayEvents,
    power_events: Vec<PowerSessionEvent>,
}

/// The button that opens a confirmation never performs its destructive action.
/// The confirmation must still match both the target and the current snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceAction {
    RemoveZone(String),
    ForceClose(String),
}

impl DeviceAction {
    fn available(&self, snapshot: &EngineSnapshot) -> bool {
        match self {
            Self::RemoveZone(id) => snapshot.config.zones.iter().any(|z| z.id == *id),
            Self::ForceClose(name) => {
                !snapshot.config.is_conflict_warning_hidden(name)
                    && snapshot
                        .conflicts
                        .iter()
                        .any(|c| c.name == *name && !c.is_service)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    ShowChannelSetup,
    ChannelSetup(channel_ui::Action),
    HardwareReport(report_ui::Action),
    Usb(usb_ui::Action),
    Noop,
    CancelReview,
    ConfirmReview,
    EngineUpdated,
    EngineDisconnected,
    DismissCorruptConfigBanner,
    DismissUpdateError,
    DismissUpdateBanner,
    /// Hide (`true`) or show again (`false`) the "other RGB software" warning for one app.
    SetConflictWarningHidden(String, bool),
    QuitApp,
    PollBackground(PollBackgroundData),
    AnimTick,
    HousekeepingTick,
    InitTray,
    WindowOpened(window::Id),
    ToggleSidebar,
    ToggleProfileMenu,
    CloseProfileMenu,
    AccentTick,
    MotionTick,
    WindowFocusChanged(bool),
    FocusTab(bool),
    TextInputClicked,
    TextInputKeyboardFocused,
    TextInputFocusRecheck,
    TextInputFocusSynced(bool),
    WindowPointerPressed,
    SetMotion(airglow_core::config::MotionPref),
    DevSnapshotDue(window::Id),
    DevSnapshotTaken(window::Screenshot),
    WindowClosed(window::Id),
    WindowResized(window::Id, Size),
    WindowRescaled(window::Id, f32),
    WindowMoved(window::Id),
    CloseRequested(window::Id),
    SelectTab(Tab),
    OpenSetupGuide(SetupGoal),
    ChooseSetupGoal(SetupGoal),
    CycleSetupGoal(bool),
    SetPulseSpan(PulseSpan),
    ClearNotice,
    DismissToast,
    ReviewDeviceAction(Option<DeviceAction>),
    ConfirmDeviceAction(DeviceAction),

    // Fullscreen, Viewport, UI Scale & Theater Rig
    ToggleFullscreen,
    ToggleTheaterRig,
    SetFullscreenFillWidth(bool),
    SetUiScalePct(u16),
    CycleUiScale,
    StepUiScale(i8),

    // Overview Tile Workshop & Workspaces
    ToggleEditTilesMode,
    ToggleAddTileCatalog,
    OpenAddTileFromPalette,
    SetAddTileTab(AddTileTab),
    SensorSearchChanged(String),
    SensorPage(usize),
    AddOverviewTile(OverviewTileKind),
    RemoveOverviewTile(String),
    MoveOverviewTile(String, isize),
    ReorderOverviewTile(String, usize),
    ResizeOverviewTile(String, u8, u8),
    CycleOverviewTileSpan(String),
    ToggleOverviewTileTall(String),
    CycleOverviewTileStyle(String),
    ResetActiveWorkspace,
    ToggleWorkspacesBar,
    SwitchWorkspace(String),
    ToggleWorkspaceCreate,
    WorkspaceNameDraftChanged(String),
    WorkspaceTemplateSelected(Option<String>),
    CreateWorkspace,
    ToggleWorkspaceRename,
    WorkspaceRenameDraftChanged(String),
    ConfirmWorkspaceRename,
    DeleteWorkspace(String),

    // Desk Display Focus Timer
    ToggleFocusTimer,
    ResetFocusTimer,
    SetFocusTimerMins(u16),

    // Command Palette & Global Overlays
    ToggleCommandPalette,
    CloseCommandPalette,
    ToggleShortcuts,
    ShortcutQuestionKey,
    EscapePressed,
    DigitTabShortcut(Tab),
    CtrlTabShortcut(Tab),
    ToggleCompactMode,
    PaletteQueryChanged(String),
    PaletteMoveSelection(i32),
    PaletteExecuteSelected,
    PaletteExecuteIfOpen,
    PaletteExecuteIndex(usize),
    ToggleCustomizeDrawer,
    OpenCustomizeFromPalette,
    ToggleActivityStrip,

    // Sleep Timer
    CycleSleepTimer,
    StartSleepTimer(u16),
    CancelSleepTimer,

    // Appearance & Customisation
    SetAccentOverride(Option<[u8; 3]>),
    AccentHexDraftChanged(String),
    ApplyAccentHex,
    SetRigStyle(RigStyle),
    SetUiFpsCap(u8),
    ToggleAirflowLines,
    ToggleSpinningFans,
    ToggleAmbientBloom,
    ToggleFireflyParticles,
    ToggleOverviewStageAnimation,
    ToggleChaptersDark,
    ToggleCompactDensity,
    ToggleOverviewTile(String),
    ToggleHeaderPin(String),
    LookNameDraftChanged(String),
    SaveLook,
    ApplyLook(String),
    DeleteLook(String),

    // Lighting & per-zone overrides
    TogglePower,
    SetBrightness(u8),
    SelectEffect(EffectId),
    SeekEffect(f32),
    SetLightingGalleryTab(u8),
    ApplyHarmony(usize),
    ApplyStudioEffect(String),
    UpdateSceneParams(SceneParams),
    PatchSceneParams(SceneParamPatch),
    LightingColorPicked([u8; 3]),
    LightingHexDraftChanged(String),
    SubmitLightingHex,
    SwapLightingColors,
    ClearZoneOverride(String),
    ConfirmZoneReset(bool),
    ClearAllZoneOverrides,
    SelectWholeRig,
    OpenPcLayout,
    ToggleArrange,
    Stage(StageMessage),
    IdentifyZone(String),
    EditZoneLighting(String),

    // Profiles & trial mode
    ApplyPreset(String),
    TryPreset(String),
    KeepTrial,
    RevertTrial,
    ConfirmDeletePreset(Option<String>),
    DeletePreset(String),
    PresetNameDraftChanged(String),
    SaveCurrentPreset,
    ReplaceCurrentPreset(String),

    // Studio workbench
    SetStudioLeftTab(u8),
    AddLayer(LayerKind),
    RemoveLayer(u64),
    MoveLayer(u64, bool),
    SelectLayer(u64),
    UpdateSelectedLayer(Layer),
    PatchStudioLayer(LayerPatch),
    ToggleLayerEnabled(u64),
    StudioColorPicked([u8; 3]),
    StudioHexDraftChanged(String),
    SetStudioMasterSpeed(u16),
    StudioSurpriseMe,
    StudioUndo,
    StudioRedo,
    ShortcutStudioUndo,
    ShortcutStudioRedo,
    StudioSaveNameChanged(String),
    SaveStudioEffect(Option<String>),
    LoadStudioEffect(String),
    DuplicateStudioEffect(String),
    DeleteStudioEffect(String),
    ToggleStudioTestBeat(bool),
    ToggleStudioPaused,
    SetStudioSpeedMult(f32),

    // Fans, LHM channels & cooling recorder
    SelectFanCurve(String),
    SelectFanCurveStatic(&'static str),
    TestFanTemperature(Option<u8>),
    OpenFanChannel(usize),
    StartFanTune,
    CancelFanTune,
    FanTuneStartLoadNow,
    ApplyFanTune,
    DismissFanTune,
    CurveEdited(Vec<CurvePoint>),
    ResetFanCurve(String),
    SelectTempSource(TempSource),
    SetFanHysteresis(f32),
    SetFanMinDuty(u8),
    SetFanChannelMode(String, FanChannelMode),
    ToggleCoolingRecording,
    ExportCoolingCsv,
    DeleteCoolingSession(String),

    // Automations
    SetAutoTriggerDraft(AutoTriggerDraft),
    SetAutoActionDraft(AutoActionDraft),
    SetAutoStartDraft(String),
    SetAutoEndDraft(String),
    ToggleAutoDay(u8),
    SetAutoDaysMask(u8),
    SetAutoExeDraft(String),
    SetAutoIdleDraft(String),
    SetAutoTempSource(TempSource),
    SetAutoTempDraft(String),
    SetAutoPresetDraft(String),
    SetAutoDimDraft(u8),
    SetAutoCurveDraft(String),
    AddAutomation,
    AddStarterAutomation(StarterIdea),
    ToggleAutomation(String),
    DeleteAutomation(String),
    MoveAutomation(String, bool),
    SetAutomationsPaused(bool),

    // Devices & zone setup editor
    ToggleZone(String),
    CycleZoneColorOrder(String),
    ToggleExpandZone(String),
    PinLhmSensor(String),
    UpdateZone(ZoneConfig),
    RescanHardware,
    RediscoverZones,

    // Full install (one-click sensors, fan control and OpenRGB backend)
    RunFullSetup,
    ToggleSetupDetails,
    RequestBackendRemoval,
    CancelBackendRemoval,
    UninstallBackend,
    RefreshSetupState,
    SetupStateLoaded(Option<Box<setup::BackendState>>),
    SetupFinished(crate::setup_ui::SetupOutcome),

    // Settings
    SelectSettingsSection(SettingsSection),
    JumpSettingsSection(SettingsSection),
    CheckForUpdates,
    DownloadAndStageUpdate,
    ApplyStagedUpdateAndRestart,
    SetUpdateChannel(UpdateChannel),
    ToggleAutoCheckUpdates(bool),
    OpenUrl(String),
    OpenConfigFolder,
    ExportRigBundle,
    ImportBackupPathChanged(String),
    SelectRecoveryBackup,
    ImportRigBundle,
    BrowseBackupFile,
    BackupFilePicked(Option<String>),
    ToggleMinimizeToTray(bool),
    ToggleGlobalHotkeys(bool),
    ToggleLhmFanControl(bool),
    SetDesign(DesignId),
    SetTempUnit(TempUnit),
    ToggleStartWithWindows(bool),
    ToggleLightsOffSleep(bool),
    ToggleLightsOffLock(bool),
    ToggleDemoMode(bool),
    SetLhmUrl(String),
    SetTariffDraft(String),
    ToggleOpenRgb(bool),
    SetOpenRgbHost(String),
    SetOpenRgbPort(String),
    ApplyEndpoint(setup_ui::Endpoint),
    RevertEndpoint(setup_ui::Endpoint),
    UseLocalEndpoint(setup_ui::Endpoint),
    ToggleIpcServer(bool),
    ImportPythonSettings,
    ExportDiagnostics,
}

struct BackgroundHandles {
    single_instance: Mutex<Option<SingleInstanceGuard>>,
    hotkeys: Mutex<Option<GlobalHotkeyManager>>,
    power_session: Mutex<Option<PowerSessionMonitor>>,
    wakeup: Arc<tokio::sync::Notify>,
}

/// Engine snapshot watcher. The second field is the minimum gap in ms between deliveries, so
/// engine updates never redraw faster than the UI fps cap.
struct EngineWatchSub(tokio::sync::watch::Receiver<EngineSnapshot>, u64);

impl Hash for EngineWatchSub {
    fn hash<H: Hasher>(&self, state: &mut H) {
        0u8.hash(state);
        self.1.hash(state);
    }
}

struct BackgroundPollSub(Arc<BackgroundHandles>);

impl Hash for BackgroundPollSub {
    fn hash<H: Hasher>(&self, state: &mut H) {
        1u8.hash(state);
    }
}

#[derive(Hash)]
struct AnimTickSub(u64);

#[derive(Hash)]
struct HousekeepingSub;

fn anim_tick_stream(sub: &AnimTickSub) -> iced::futures::stream::BoxStream<'static, Message> {
    let period = Duration::from_millis(sub.0.max(1));
    Box::pin(iced::stream::channel(2, async move |mut tx| {
        let mut interval = tokio::time::interval(period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            if tx.send(Message::AnimTick).await.is_err() {
                break;
            }
        }
    }))
}

fn housekeeping_stream(
    _: &HousekeepingSub,
) -> iced::futures::stream::BoxStream<'static, Message> {
    Box::pin(iced::stream::channel(2, async move |mut tx| {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            if tx.send(Message::HousekeepingTick).await.is_err() {
                break;
            }
        }
    }))
}

fn engine_watch_stream(
    sub: &EngineWatchSub,
) -> iced::futures::stream::BoxStream<'static, Message> {
    let mut rx = sub.0.clone();
    let min_gap = Duration::from_millis(sub.1);
    Box::pin(iced::stream::channel(4, async move |mut tx| {
        loop {
            match rx.changed().await {
                Ok(()) => {
                    if tx.send(Message::EngineUpdated).await.is_err() {
                        break;
                    }
                    // Updates that arrive meanwhile coalesce in the watch channel.
                    tokio::time::sleep(min_gap).await;
                }
                Err(_) => {
                    let _ = tx.send(Message::EngineDisconnected).await;
                    break;
                }
            }
        }
    }))
}

fn background_poll_stream(
    sub: &BackgroundPollSub,
) -> iced::futures::stream::BoxStream<'static, Message> {
    let handles = Arc::clone(&sub.0);
    Box::pin(iced::stream::channel(4, async move |mut tx| {
        loop {
            let notified = handles.wakeup.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            #[cfg(target_os = "linux")]
            let activation = handles
                .single_instance
                .lock()
                .ok()
                .and_then(|g| g.as_ref()?.poll_activation());
            #[cfg(target_os = "linux")]
            let show_requested = activation.is_some();
            #[cfg(not(target_os = "linux"))]
            let show_requested = handles
                .single_instance
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|guard| guard.poll_show_requested()))
                .unwrap_or(false);
            let hk_actions = handles
                .hotkeys
                .lock()
                .ok()
                .map(|h| h.as_ref().map(|mgr| mgr.poll_actions()).unwrap_or_default())
                .unwrap_or_default();
            let tray_events = tray::drain_pending_events();
            let power_events = handles
                .power_session
                .lock()
                .ok()
                .map(|p| p.as_ref().map(|mon| mon.poll_events()).unwrap_or_default())
                .unwrap_or_default();
            if show_requested
                || !hk_actions.is_empty()
                || !tray_events.is_empty()
                || !power_events.is_empty()
            {
                if tx
                    .send(Message::PollBackground(PollBackgroundData {
                        show_requested,
                        #[cfg(target_os = "linux")]
                        activation,
                        hk_actions,
                        tray_events,
                        power_events,
                    }))
                    .await
                    .is_err()
                {
                    break;
                }
                continue;
            }
            notified.await;
        }
    }))
}

struct CompactTokioExecutor(tokio::runtime::Runtime);

impl iced::Executor for CompactTokioExecutor {
    fn new() -> Result<Self, std::io::Error> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_name("airglow-async")
            .enable_all()
            .build()?;
        Ok(Self(rt))
    }

    #[allow(clippy::let_underscore_future)]
    fn spawn(&self, future: impl std::future::Future<Output = ()> + Send + 'static) {
        let _ = self.0.spawn(future);
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.0.enter();
        f()
    }

    fn block_on<T>(&self, future: impl std::future::Future<Output = T>) -> T {
        self.0.block_on(future)
    }
}

pub struct AirglowApp {
    pub engine: EngineHandle,
    pub snapshot: EngineSnapshot,
    pub engine_dead: bool,
    shutting_down: bool,
    pub engine_error: Option<String>,
    pub corrupt_config_banner_dismissed: bool,
    pub dismissed_update_banner_key: Option<String>,
    pub tray: Option<TrayController>,
    bg_handles: Arc<BackgroundHandles>,
    pub main_window: Option<window::Id>,
    /// Window currently being created asynchronously via `window::open`. Tracks the ID
    /// synchronously so rapid open requests (e.g. tray double-click while DX12 initializes)
    /// never spawn duplicate Airglow windows.
    pending_window: Option<(window::Id, Instant)>,
    window_focused: bool,
    window_minimized: bool,
    is_maximized: bool,
    text_input_focused: bool,
    text_input_click_guard: bool,
    pub tab: Tab,
    /// A temporary Overview page. Never persists over a user's saved workspace.
    pub setup_guide: Option<SetupGoal>,
    pub(crate) channel_setup: Option<channel_ui::State>,
    pub(crate) report: Option<report_ui::State>,
    pub(crate) usb_draft: Option<usb_ui::Draft>,
    pub pulse_span: PulseSpan,

    // Navigation shell (sidebar / rail, profile switcher) and Nightlight's live accent
    pub profile_menu_open: bool,
    pub sidebar_peek: bool,
    pub live_accent: live_accent::LiveAccent,
    live_accent_last_step: Instant,
    /// Interpolated copy of the engine's LED frames for the lighting canvas.
    stage_smooth: stage_smooth::StageSmoother,
    /// Shared animation clock (page/overlay entrances, tweens, reveals, flare, sky).
    pub motion: motion::Motion,

    // Live Viewport, Fullscreen, Auto-HiDPI Scale & Theater Rig
    pub window_size: Size,
    window_pos: Option<Point>,
    saved_window_size_phys: Option<(f32, f32)>,
    window_state_dirty_at: Option<Instant>,
    pub approx_physical_width: f32,
    pub os_scale_factor: f32,
    pub auto_scale: f32,
    pub applied_scale: f32,
    pub is_fullscreen: bool,
    pub theater_rig: bool,
    tray_retry_at: Option<Instant>,
    browsing_backup_file: bool,
    start_fullscreen: bool,
    start_maximized: bool,
    start_minimized: bool,
    ui_live_preview_sent: bool,

    // Adaptive GPU animation clock, cached backdrop & lazy Firefly artworks
    pub boot_instant: Instant,
    pub anim_t: f32,
    cooling: chapters::Cooling,
    pub backdrop_art: image::Handle,
    backdrop_key: (DesignId, Option<[u8; 3]>),
    pub moth_art: Option<image::Handle>,
    pub dusk_art: Option<image::Handle>,
    pub clock_hhmm: String,
    pub clock_date: String,
    pub focus_timer_secs: u32,
    pub focus_timer_running: bool,
    focus_timer_last_tick: Instant,

    // Overview Tile Workshop & Workspaces
    pub edit_tiles_mode: bool,
    pub workspaces_bar_open: bool,
    pub add_tile_open: bool,
    pub add_tile_tab: AddTileTab,
    pub sensor_search_query: String,
    pub sensor_page: usize,
    pub workspace_create_open: bool,
    pub workspace_name_draft: String,
    pub workspace_template_draft: Option<String>,
    pub workspace_rename_open: bool,
    pub workspace_rename_draft: String,

    // 2-Pane Settings Navigation & Backup
    pub settings_section: SettingsSection,
    pub import_backup_path_draft: String,

    // Command Palette, Shortcuts Modal, Customize Drawer, Compact Mini-Mode, Activity Strip & Toast
    pub compact_window: bool,
    pub titlebar_applied: bool,
    pub show_shortcuts: bool,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    palette_scroll_y: f32,
    pub customize_open: bool,
    pub activity_open: bool,
    pub toast: Option<(String, u32, Instant)>,

    // Lighting & Devices selection
    pub selected_zone: Option<String>,
    pub arrange_mode: bool,
    layout_start: Option<(airglow_core::geometry::LayoutSnapshot, Option<String>)>,
    pub preset_name_draft: String,
    pub pending_profile_delete: Option<String>,
    pub confirm_zone_reset: bool,
    pub lighting_hex_draft: String,
    pub expanded_zone: Option<String>,
    pub pending_device_action: Option<DeviceAction>,
    review: Option<Box<review::Review>>,
    pub lighting_gallery_tab: u8,

    // Studio state
    pub selected_layer: Option<u64>,
    pub studio_undo: Vec<LayerStack>,
    pub studio_redo: Vec<LayerStack>,
    studio_undo_coalescer: StudioUndoCoalescer,
    pub studio_save_name: String,
    pub studio_hex_draft: String,
    pub studio_left_tab: u8,

    // Automations builder drafts
    pub auto_trigger: AutoTriggerDraft,
    pub auto_action: AutoActionDraft,
    pub auto_start_draft: String,
    pub auto_end_draft: String,
    pub auto_days_mask: u8,
    pub auto_exe_draft: String,
    pub auto_idle_draft: String,
    pub auto_temp_source: TempSource,
    pub auto_temp_draft: String,
    pub auto_preset_draft: String,
    pub auto_dim_draft: u8,
    pub auto_curve_draft: String,

    // Settings & Appearance text drafts
    pub look_name_draft: String,
    pub accent_hex_draft: String,
    pub endpoint_drafts: setup_ui::EndpointDrafts,
    pub tariff_draft: String,
    sync_drafts_pending: bool,

    // One-click full install (managed sensors, fan control and OpenRGB backend)
    pub setup: setup_ui::SetupUiState,

    // Internal UI performance caches (private)
    backdrop_ready: bool,
    clock_key: (u16, u16, u16, u16),
    cached_title: (DesignId, String),
    cached_tokens_key: (DesignId, Option<[u8; 3]>, bool),
    cached_tokens: DesignTokens,
    last_persisted_window_state: WindowState,
    last_frame_now: Instant,
    hist_stats_cache: [HistSummarySlot; 4],
}

/// Synthesizes raw 320×180 RGBA backdrop pixels for benchmarking without altering
/// `canvas_ambient`'s internal module visibility.
pub fn build_backdrop_rgba(design: DesignId, accent_override: Option<[u8; 3]>) -> Vec<u8> {
    canvas_ambient::build_backdrop_rgba(design, accent_override)
}

pub fn run() -> iced::Result {
    // Keep saved configuration, diagnostics and the private bridge profile user-only.
    #[cfg(target_os = "linux")]
    // SAFETY: set once at process startup, before any worker threads exist.
    unsafe {
        libc::umask(0o077);
    }
    install_panic_hook();

    // Acquire the single-instance guard BEFORE probing DXGI/D3D12 so a second launch wakes the
    // existing instance and exits in <5ms without loading GPU DLLs.
    let launch = launch_flags();
    if launch.preview {
        // SAFETY: process entry, before single-instance IPC, the engine and Iced
        // have started any workers. Never set these variables in an existing app.
        unsafe {
            std::env::set_var("AIRGLOW_PREVIEW", "1");
            std::env::set_var("AIRGLOW_INSTANCE_TAG", "interactive-preview");
        }
    }
    #[cfg(target_os = "linux")]
    let instance = SingleInstanceGuard::acquire_for_launch(launch);
    #[cfg(not(target_os = "linux"))]
    let instance = SingleInstanceGuard::acquire(!launch.background);
    match instance {
        SingleInstanceResult::Primary(guard) => {
            if let Ok(mut slot) = SINGLE_INSTANCE.lock() {
                *slot = Some(guard);
            }
        }
        SingleInstanceResult::AlreadyRunning => {
            return Ok(());
        }
    }

    // Probe graphics capabilities before iced initializes:
    // - Hardware DX12 GPU -> prefer DX12 (avoids broken third-party Vulkan overlays and dGPU wake
    //   on hybrid laptops) with DXGI-derived `WGPU_POWER_PREF`.
    // - Hardware GPU without DX12 -> leave `WGPU_BACKEND` unset so wgpu tries Vulkan/GL or falls
    //   back cleanly instead of failing on a hard-coded `dx12` backend.
    // - No hardware GPU (VM, RDP, Microsoft Basic Display Adapter / WARP) -> select `tiny-skia`
    //   software rendering immediately for reliable startup on any clean Windows install.
    #[cfg(windows)]
    {
        if std::env::var_os("ICED_BACKEND").is_none()
            && std::env::var_os("WGPU_BACKEND").is_none()
        {
            match platform::probe_graphics_startup() {
                platform::GraphicsStartupChoice::Dx12Hardware { power_pref } => {
                    // SAFETY: Called at process entry before any worker threads or GPU runtime initialize.
                    unsafe {
                        std::env::set_var("WGPU_BACKEND", "dx12");
                        if std::env::var_os("WGPU_POWER_PREF").is_none() {
                            std::env::set_var("WGPU_POWER_PREF", power_pref);
                        }
                    }
                }
                platform::GraphicsStartupChoice::AutoHardware => {}
                platform::GraphicsStartupChoice::SoftwareTinySkia => {
                    // SAFETY: Called at process entry before any worker threads or GPU runtime initialize.
                    unsafe {
                        std::env::set_var("ICED_BACKEND", "tiny-skia");
                    }
                }
            }
        } else if std::env::var_os("WGPU_POWER_PREF").is_none() {
            let power_pref = platform::default_wgpu_power_pref();
            // SAFETY: Called at process entry before any worker threads or GPU runtime initialize.
            unsafe {
                std::env::set_var("WGPU_POWER_PREF", power_pref);
            }
        }
    }

    let res = iced::daemon(AirglowApp::boot, AirglowApp::update, AirglowApp::view)
        .executor::<CompactTokioExecutor>()
        .font(include_bytes!("../assets/fonts/Geist-Light.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Geist-Regular.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Geist-Medium.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Geist-SemiBold.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Geist-Bold.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/GeistMono-Regular.ttf").as_slice())
        .default_font(theme::ui_font(DesignId::default()))
        .antialiasing(true)
        .title(AirglowApp::title)
        .theme(AirglowApp::theme)
        .scale_factor(AirglowApp::scale_factor)
        .subscription(AirglowApp::subscription)
        .run();
    if let Err(ref err) = res {
        log_app_event("FATAL", &format!("iced daemon exited with error: {err}"));
        platform::show_fatal_error_dialog(
            "Airglow failed to start",
            &format!(
                "Airglow could not initialize its graphics window.\n\n{err}\n\nIf you are on an older GPU, VM, or remote desktop, try updating your graphics drivers or launching with ICED_BACKEND=tiny-skia (software renderer) or WGPU_BACKEND=gl.\n\nDetails were saved to:\n{}",
                crash_log_path().display()
            ),
        );
    }
    res
}

/// Resolves responsive Auto UI scale factor from `approx_physical_width` with a 120px hysteresis
/// band around each tier threshold so `window::resize_events` never oscillate.
/// Uses clean Windows quarter-step ratios (`1.0`, `1.25`, `1.50`) so native 1080p/ultrawide
/// viewports stay razor-sharp at 1:1 without fractional `1.10x` blurring.
pub fn resolve_auto_scale_with_hysteresis(approx_phys_w: f32, current_auto_scale: f32) -> f32 {
    const BAND: f32 = 120.0;
    if (current_auto_scale - 1.50).abs() < 0.02 && approx_phys_w >= 3250.0 - BAND {
        return 1.50;
    }
    if (current_auto_scale - 1.25).abs() < 0.02
        && (2200.0 - BAND..3250.0).contains(&approx_phys_w)
    {
        return 1.25;
    }
    airglow_core::config::AppearanceConfig {
        ui_scale_pct: 0,
        ..Default::default()
    }
    .resolve_scale_factor(approx_phys_w)
}

/// DPI-aware variant of [`resolve_auto_scale_with_hysteresis`]: when Windows DPI scaling is
/// already active (`os_dpi > 1.05`), keeps Airglow's extra Auto scale at `1.0` so the UI is
/// never double-scaled (e.g. 150% OS DPI × 125% app scale = 187.5%).
pub fn resolve_auto_scale_with_hysteresis_for_dpi(
    os_logical_w: f32,
    current_auto_scale: f32,
    os_dpi: f32,
) -> f32 {
    if os_dpi.is_finite() && os_dpi > 1.05 {
        1.0
    } else {
        resolve_auto_scale_with_hysteresis(os_logical_w, current_auto_scale)
    }
}

/// Converts a `window::Event::Moved` point (which iced divides by `window_os_dpi * app_scale`)
/// into primary-monitor OS-logical coordinates (`phys / primary_dpi`) so `Position::Specific`
/// (which winit multiplies by `primary_dpi` on window creation) restores the exact physical
/// position across mixed-DPI multi-monitor layouts without jumping monitors or drifting.
/// Rejects Windows' `-32000` minimized sentinel.
fn unscale_moved_window_pos(
    pos: Point,
    applied_scale: f32,
    window_os_dpi: f32,
    primary_dpi: f32,
) -> Option<Point> {
    let scale = applied_scale.max(0.5);
    let win_dpi = if window_os_dpi.is_finite() && window_os_dpi >= 0.5 {
        window_os_dpi.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let pri_dpi = if primary_dpi.is_finite() && primary_dpi >= 0.5 {
        primary_dpi.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let factor = scale * (win_dpi / pri_dpi);
    let norm = Point::new(pos.x * factor, pos.y * factor);
    let phys_x = norm.x * pri_dpi;
    let phys_y = norm.y * pri_dpi;
    // Allow 3× 4K left-of-primary displays (-11520..-23040 px) while filtering Windows' -32000 minimized sentinel.
    if norm.x.is_finite() && norm.y.is_finite() && phys_x > -25000.0 && phys_y > -25000.0 {
        Some(norm)
    } else {
        None
    }
}

/// Resolves `selected_layer` (preserving the current selection when it still exists in
/// `target_stack`, otherwise falling back to the first layer) and formats its `#RRGGBB` draft.
fn resolve_studio_selection_and_hex(
    current_selected: Option<u64>,
    target_stack: &LayerStack,
) -> (Option<u64>, Option<String>) {
    let sel = current_selected
        .filter(|&id| target_stack.layers.iter().any(|l| l.id == id))
        .or_else(|| target_stack.layers.first().map(|l| l.id));
    let hex = sel
        .and_then(|id| target_stack.layers.iter().find(|l| l.id == id))
        .map(|l| format_hex_rgb(l.color));
    (sel, hex)
}

fn probe_setup_backend(settings: &airglow_core::config::AppSettings) -> Task<Message> {
    if !cfg!(windows) {
        return Task::none();
    }
    let check_service = !cfg!(test) && setup_ui::check_local_openrgb(settings);
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                if check_service {
                    setup::backend_state_with_openrgb()
                } else {
                    setup::backend_state()
                }
            })
            .await
            .ok()
            .map(Box::new)
        },
        Message::SetupStateLoaded,
    )
}

fn should_restore_default_endpoints_after_setup(ok: bool, op: setup_ui::SetupOp) -> bool {
    ok && op == setup_ui::SetupOp::Install
}

fn setup_finished_toast(
    outcome: &setup_ui::SetupOutcome,
    op: setup_ui::SetupOp,
    ok_col: u32,
    warm_col: u32,
) -> (&'static str, u32, bool) {
    if op == setup_ui::SetupOp::Uninstall {
        match outcome {
            Ok(result) if result.ok && result.reboot_required => (
                "Managed backend removed — restart Windows to finish",
                warm_col,
                true,
            ),
            Ok(result) if result.ok => ("Managed backend removed", ok_col, true),
            Ok(_) | Err(_) => (
                "Backend removal failed — see Sensors and devices",
                warm_col,
                false,
            ),
        }
    } else {
        match outcome {
            Ok(result) if result.ok && result.resume_after_restart => (
                "Restart Windows, then choose Finish setup in Airglow",
                warm_col,
                false,
            ),
            Ok(result) if result.ok && result.reboot_required => (
                "Restart Windows to activate hardware support",
                warm_col,
                true,
            ),
            Ok(result) if result.ok => ("Full install finished", ok_col, true),
            Ok(_) => (
                "Full install needs attention — see Sensors and devices",
                warm_col,
                false,
            ),
            Err(_) => (
                "Full install failed — see Sensors and devices",
                warm_col,
                false,
            ),
        }
    }
}

/// Clears optimistic UI update error state without clobbering `Available` or `ReadyToRestart`.
fn clear_update_error_state(status: &mut UpdateStatus, last_error: &mut Option<String>) {
    *last_error = None;
    if matches!(status, UpdateStatus::Error(_)) {
        *status = UpdateStatus::Idle;
    }
}

fn reset_closed_window_flags(
    window_focused: &mut bool,
    window_minimized: &mut bool,
    motion_focused: &mut bool,
    is_fullscreen: &mut bool,
) {
    *window_focused = false;
    *window_minimized = false;
    *motion_focused = false;
    *is_fullscreen = false;
}

/// Returns `Some(should_restore_maximize)` when exiting `compact_window` into the full window.
fn plan_exit_compact_to_full(
    compact_window: bool,
    entering_fullscreen: bool,
    is_maximized: bool,
) -> Option<bool> {
    compact_window.then_some(!entering_fullscreen && is_maximized)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CompactTogglePlan {
    next_compact: bool,
    next_fullscreen: bool,
    exit_fullscreen_mode: bool,
    unmaximize: bool,
    restore_maximize: bool,
}

fn plan_compact_mode_toggle(
    compact_window: bool,
    is_fullscreen: bool,
    is_maximized: bool,
) -> CompactTogglePlan {
    let next_compact = !compact_window;
    if next_compact {
        CompactTogglePlan {
            next_compact: true,
            next_fullscreen: false,
            exit_fullscreen_mode: is_fullscreen,
            unmaximize: true,
            restore_maximize: false,
        }
    } else {
        CompactTogglePlan {
            next_compact: false,
            next_fullscreen: is_fullscreen,
            exit_fullscreen_mode: false,
            unmaximize: false,
            restore_maximize: !is_fullscreen && is_maximized,
        }
    }
}

/// Windows can queue several resizes under the old Iced scale while a maximized
/// window opens. Recover the OS-logical size from the current client area so
/// processing another queued event cannot apply the new scale a second time.
/// Fall back to the event while the native window is unavailable.
fn compute_resized_window_state(
    size: Size,
    prev_scale: f32,
    current_auto_scale: f32,
    os_dpi: f32,
    ui_scale_pct: u16,
    client_pixels: Option<(u32, u32)>,
) -> (f32, f32, f32, Size, (f32, f32)) {
    let (width, height) = match client_pixels {
        Some((w, h)) if w > 0 && h > 0 && os_dpi.is_finite() && os_dpi >= 0.5 => {
            (w as f32 / os_dpi, h as f32 / os_dpi)
        }
        _ => {
            let prev = prev_scale.max(0.5);
            (size.width * prev, size.height * prev)
        }
    };
    let os_logical_w = width.max(platform::MIN_WINDOW_LOGICAL_W);
    let next_auto =
        resolve_auto_scale_with_hysteresis_for_dpi(os_logical_w, current_auto_scale, os_dpi);
    let next_applied = if ui_scale_pct > 0 {
        (ui_scale_pct as f32 / 100.0).clamp(0.85, 1.50)
    } else {
        next_auto
    };
    let next_size = Size::new(width / next_applied, height / next_applied);
    (
        os_logical_w,
        next_auto,
        next_applied,
        next_size,
        (os_logical_w, height),
    )
}

/// Pure scale update for `Message::WindowRescaled` when OS DPI changes.
fn compute_rescaled_window_state(
    window_size: Size,
    os_logical_w: f32,
    prev_scale: f32,
    current_auto_scale: f32,
    os_dpi: f32,
    ui_scale_pct: u16,
) -> (f32, f32, Size) {
    let prev = prev_scale.max(0.5);
    let next_auto =
        resolve_auto_scale_with_hysteresis_for_dpi(os_logical_w, current_auto_scale, os_dpi);
    let next_applied = if ui_scale_pct > 0 {
        (ui_scale_pct as f32 / 100.0).clamp(0.85, 1.50)
    } else {
        next_auto
    };
    let next_size = if (prev - next_applied).abs() > 0.001 {
        Size::new(
            window_size.width * prev / next_applied,
            window_size.height * prev / next_applied,
        )
    } else {
        window_size
    };
    (next_auto, next_applied, next_size)
}

impl AirglowApp {
    fn boot() -> (Self, Task<Message>) {
        let wakeup = Arc::new(tokio::sync::Notify::new());
        let make_wakeup_cb = |n: &Arc<tokio::sync::Notify>| -> Arc<dyn Fn() + Send + Sync> {
            let n = Arc::clone(n);
            Arc::new(move || n.notify_one())
        };
        tray::install_event_handlers(make_wakeup_cb(&wakeup));

        let mut single_instance = SINGLE_INSTANCE.lock().ok().and_then(|mut s| s.take());
        if let Some(guard) = single_instance.as_mut() {
            guard.start_show_watcher(make_wakeup_cb(&wakeup));
        }
        // Check before the engine can save a default layout. A migration or recovery
        // notice below takes precedence over first-run help.
        let fresh =
            !airglow_core::config::ConfigStore::new(airglow_core::engine::active_profile_dir())
                .exists();
        // On Linux the engine can start driving fans while background launch
        // is still waiting for the tray. Arm termination handling first.
        #[cfg(target_os = "linux")]
        let power_session = Some(PowerSessionMonitor::start_with_wakeup(make_wakeup_cb(
            &wakeup,
        )));
        let engine = EngineHandle::start();
        let snapshot = engine.rx.borrow().clone();
        let launch = launch_flags();
        let setup_guide = launch
            .show_guide(
                fresh && snapshot.last_notice.is_none() && !snapshot.loaded_from_corrupt_config,
            )
            .then_some(SetupGoal::Lighting);

        // In `--background` mode we must create the tray icon immediately to confirm a tray
        // exists before suppressing the main window. On interactive launches, defer
        // `Shell_NotifyIconW` / `muda::Menu` construction until after `open_main_window` so
        // window + GPU init begin without blocking on explorer.exe RPC.
        let (tray, tray_retry_at) = if launch.background && !launch.preview {
            let presets: Vec<(String, String)> = snapshot
                .config
                .presets
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            let tray_state = TrayMenuState {
                lights_on: snapshot.effective_scene.on,
                brightness: snapshot.config.scene.brightness,
                active_preset: snapshot.config.active_preset.as_deref(),
                active_effect: snapshot.effective_scene.effect,
                active_curve: snapshot.effective_curve.as_str(),
                has_tuned_curve: snapshot
                    .config
                    .fan_curves
                    .contains_key(airglow_core::engine::TUNED_CURVE),
                overview_stage_animated: snapshot.config.appearance.overview_stage_animated,
            };
            let mut tray = TrayController::new(&presets, &tray_state);
            if !tray.as_ref().is_some_and(TrayController::is_verified_in_shell) {
                #[cfg(windows)]
                for _ in 0..4 {
                    drop(tray.take());
                    std::thread::sleep(Duration::from_millis(25));
                    tray = TrayController::new(&presets, &tray_state);
                    if tray.as_ref().is_some_and(TrayController::is_verified_in_shell) {
                        break;
                    }
                }
                if !tray.as_ref().is_some_and(TrayController::is_verified_in_shell) {
                    log_app_event(
                        "WARN",
                        "System tray icon was not visible in shell during --background startup; opening window instead",
                    );
                    tray = None;
                }
            }
            let retry = if tray.is_some() || !cfg!(windows) {
                None
            } else {
                Some(Instant::now())
            };
            (tray, retry)
        } else {
            (None, None)
        };
        let hotkeys = if cfg!(windows) && snapshot.config.settings.global_hotkeys_enabled {
            Some(GlobalHotkeyManager::start_with_wakeup(make_wakeup_cb(
                &wakeup,
            )))
        } else {
            None
        };
        #[cfg(not(target_os = "linux"))]
        let power_session = Some(PowerSessionMonitor::start_with_wakeup(make_wakeup_cb(
            &wakeup,
        )));
        let selected_layer = snapshot
            .config
            .scene
            .studio_stack
            .layers
            .first()
            .map(|l| l.id);
        let pulse_span = PulseSpan::from_mins(snapshot.config.appearance.pulse_window_mins);
        let endpoint_drafts = setup_ui::EndpointDrafts::from_settings(&snapshot.config.settings);
        let tariff_draft = format!("{:.4}", snapshot.config.settings.energy_price_eur_kwh);
        let auto_temp_draft = if snapshot.config.settings.temp_unit == TempUnit::F {
            "176".to_string()
        } else {
            "80".to_string()
        };
        let studio_save_name = loaded_studio_name(&snapshot);
        let default_preset = snapshot
            .config
            .presets
            .iter()
            .find(|p| p.id == "gaming")
            .or_else(|| snapshot.config.presets.first())
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "gaming".to_string());

        let initial_tab = if setup_guide.is_some() {
            Tab::Overview
        } else if launch.tab_explicit {
            launch.tab
        } else {
            snapshot
                .config
                .window_state
                .last_tab
                .as_deref()
                .and_then(parse_tab_name)
                .unwrap_or(launch.tab)
        };
        let mut engine_dead = !engine.is_alive();
        let mut engine_error = if engine_dead {
            Some("Hardware engine failed to start".to_string())
        } else {
            None
        };
        if initial_tab == Tab::Studio
            && let Err(err) = engine.send(EngineCommand::SetStudioPreviewActive(true))
        {
            engine_dead = true;
            engine_error = Some(err);
        }
        if launch.check_updates
            && let Err(err) = engine.send(EngineCommand::CheckForUpdates)
        {
            engine_dead = true;
            engine_error = Some(err);
        }
        let scene = &snapshot.config.scene;
        let lighting_hex_draft =
            format_hex_rgb(views_lighting::primary_colour(scene.effect, &scene.params));
        let studio_hex_draft = snapshot
            .config
            .scene
            .studio_stack
            .layers
            .first()
            .map(|l| format_hex_rgb(l.color))
            .unwrap_or_else(|| "#F48FB1".to_string());
        let accent_hex_draft = format_hex_rgb(
            snapshot
                .config
                .appearance
                .accent_override
                .unwrap_or_else(|| theme::hex_to_rgb_arr(snapshot_design_palette_brass(&snapshot))),
        );
        let compact_window = launch.compact_window;
        let (clock_key, clock_hhmm, clock_date) = local_clock_strings_with_key();

        let ws = snapshot.config.window_state.clone().normalized();
        let desired_size_logical = match (ws.width, ws.height) {
            (Some(w), Some(h)) => (w, h),
            _ => (1440.0, 900.0),
        };
        let saved_pos_logical = match (ws.x, ws.y) {
            (Some(x), Some(y)) => Some((x as f32, y as f32)),
            _ => None,
        };
        let monitors = platform::query_monitors();
        let ((clamped_w, clamped_h), resolved_pos, os_scale_factor) =
            platform::resolve_window_rect(saved_pos_logical, desired_size_logical, &monitors);
        let saved_window_size_phys = match (ws.width, ws.height) {
            (Some(_), Some(_)) => Some((clamped_w, clamped_h)),
            _ => None,
        };
        let window_pos = resolved_pos.map(|(x, y)| Point::new(x, y));
        let approx_physical_width = clamped_w;
        let auto_scale = resolve_auto_scale_with_hysteresis_for_dpi(
            approx_physical_width,
            1.0,
            os_scale_factor,
        );
        let applied_scale = if compact_window {
            1.0
        } else {
            snapshot
                .config
                .appearance
                .resolve_scale_factor_for_os_dpi(approx_physical_width, os_scale_factor)
        };
        let initial_window_size = if compact_window {
            Size::new(430.0, 404.0)
        } else {
            Size::new(clamped_w / applied_scale, clamped_h / applied_scale)
        };
        let initial_position = if compact_window {
            window::Position::Default
        } else if let Some(pt) = window_pos {
            window::Position::Specific(pt)
        } else {
            window::Position::Default
        };

        let bg_handles = Arc::new(BackgroundHandles {
            single_instance: Mutex::new(single_instance),
            hotkeys: Mutex::new(hotkeys),
            power_session: Mutex::new(power_session),
            wakeup,
        });
        let design = snapshot.config.settings.design;
        let brass = snapshot_design_palette_brass(&snapshot);
        let mut live_accent = live_accent::LiveAccent::new(brass);
        if follows_live_accent(design) && snapshot.config.appearance.accent_override.is_none() {
            live_accent.retarget(snapshot.effective_scene.as_ref(), brass, true);
        }
        let effective_accent = if snapshot.config.appearance.accent_override.is_some() {
            snapshot.config.appearance.accent_override
        } else if follows_live_accent(design) {
            live_accent.current()
        } else {
            None
        };
        let initial_backdrop_accent = if design == DesignId::Aurora {
            effective_accent.map(|c| c.map(|v| (v / 12) * 12))
        } else {
            snapshot.config.appearance.accent_override
        };
        let backdrop_key = (design, initial_backdrop_accent);
        let start_in_background = launch.background && tray.is_some();
        let (backdrop_art, backdrop_ready) = if start_in_background {
            // Defer 320×180 CPU backdrop synthesis until a window is actually opened.
            (image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]), false)
        } else {
            (build_backdrop_handle(backdrop_key.0, backdrop_key.1), true)
        };
        let need_firefly = design == DesignId::Firefly;
        let moth_art = need_firefly.then(|| image::Handle::from_bytes(FIREFLY_MOTH_PNG));
        let dusk_art = need_firefly.then(|| image::Handle::from_bytes(FIREFLY_DUSK_PNG));
        let boot_now = Instant::now();
        let mut motion = motion::Motion::new(snapshot.config.appearance.motion);
        motion.stamp(boot_now);
        let cached_tokens_key = (
            design,
            effective_accent,
            snapshot.config.appearance.compact_density,
        );
        let cached_tokens = DesignTokens::for_appearance(
            cached_tokens_key.0,
            cached_tokens_key.1,
            cached_tokens_key.2,
        );
        let cached_title = (design, format!("Airglow — {}", design.label()));
        let last_persisted_window_state = snapshot.config.window_state.clone();

        let mut app = Self {
            engine,
            snapshot,
            engine_dead,
            shutting_down: false,
            engine_error,
            corrupt_config_banner_dismissed: false,
            dismissed_update_banner_key: None,
            tray,
            bg_handles,
            main_window: None,
            pending_window: None,
            window_focused: false,
            window_minimized: false,
            is_maximized: ws.maximized,
            text_input_focused: false,
            text_input_click_guard: false,
            tab: initial_tab,
            setup_guide,
            channel_setup: None,
            usb_draft: None,
            report: None,
            pulse_span,
            profile_menu_open: launch.profile_menu,
            sidebar_peek: launch.sidebar_peek,
            live_accent,
            live_accent_last_step: Instant::now(),
            stage_smooth: stage_smooth::StageSmoother::default(),
            motion,
            window_size: initial_window_size,
            window_pos,
            saved_window_size_phys,
            window_state_dirty_at: None,
            approx_physical_width,
            os_scale_factor,
            auto_scale,
            applied_scale,
            is_fullscreen: initial_fullscreen(launch.fullscreen, compact_window),
            theater_rig: launch.theater_rig,
            tray_retry_at,
            browsing_backup_file: false,
            start_fullscreen: initial_fullscreen(launch.fullscreen, compact_window),
            start_maximized: launch.maximized || ws.maximized,
            start_minimized: launch.minimized && !start_in_background,
            ui_live_preview_sent: true,
            boot_instant: Instant::now(),
            anim_t: 0.0,
            cooling: chapters::Cooling::default(),
            backdrop_art,
            backdrop_key,
            moth_art,
            dusk_art,
            clock_hhmm,
            clock_date,
            focus_timer_secs: 25 * 60,
            focus_timer_running: false,
            focus_timer_last_tick: Instant::now(),
            edit_tiles_mode: launch.edit_tiles,
            workspaces_bar_open: false,
            add_tile_open: launch.add_tile,
            add_tile_tab: AddTileTab::Controls,
            sensor_search_query: String::new(),
            sensor_page: 0,
            workspace_create_open: false,
            workspace_name_draft: String::new(),
            workspace_template_draft: None,
            workspace_rename_open: false,
            workspace_rename_draft: String::new(),
            settings_section: launch.settings_section,
            import_backup_path_draft: String::new(),
            compact_window,
            titlebar_applied: false,
            show_shortcuts: launch.show_shortcuts,
            palette_open: launch.palette_open,
            palette_query: launch.palette_query.clone(),
            palette_selected: 0,
            palette_scroll_y: 0.0,
            customize_open: launch.customize_open,
            activity_open: false,
            toast: None,
            selected_zone: None,
            arrange_mode: false,
            layout_start: None,
            preset_name_draft: String::new(),
            pending_profile_delete: None,
            confirm_zone_reset: false,
            lighting_hex_draft,
            expanded_zone: None,
            pending_device_action: None,
            review: None,
            lighting_gallery_tab: 0,
            selected_layer,
            studio_undo: Vec::new(),
            studio_redo: Vec::new(),
            studio_undo_coalescer: StudioUndoCoalescer::default(),
            studio_save_name,
            studio_hex_draft,
            studio_left_tab: 0,
            auto_trigger: AutoTriggerDraft::AppRunning,
            auto_action: AutoActionDraft::ApplyPreset,
            auto_start_draft: "23:00".to_string(),
            auto_end_draft: "07:00".to_string(),
            auto_days_mask: ALL_DAYS_MASK,
            auto_exe_draft: airglow_core::automations::EXAMPLE_GAME.to_string(),
            auto_idle_draft: "10".to_string(),
            auto_temp_source: TempSource::Max,
            auto_temp_draft,
            auto_preset_draft: default_preset,
            auto_dim_draft: 15,
            auto_curve_draft: "performance".to_string(),
            look_name_draft: String::new(),
            accent_hex_draft,
            endpoint_drafts,
            tariff_draft,
            sync_drafts_pending: false,
            setup: setup_ui::SetupUiState::default(),
            backdrop_ready,
            clock_key,
            cached_title,
            cached_tokens_key,
            cached_tokens,
            last_persisted_window_state,
            last_frame_now: boot_now,
            hist_stats_cache: [HistSummarySlot::default(); 4],
        };

        // Load managed-backend state asynchronously off the UI boot thread so cold startup never
        // blocks on registry/SCM/filesystem probes.
        let mut load_setup_task = probe_setup_backend(&app.snapshot.config.settings);
        if launch.arrange && app.tab == Tab::Lighting {
            load_setup_task = Task::batch([load_setup_task, app.update(Message::ToggleArrange)]);
        }
        // Development captures may open a subview but may never submit a
        // change, bypass Preview or interact with a running controller.
        if app.tab == Tab::Devices
            && dev_snapshot::requested_path().is_some()
            && airglow_core::engine::hardware_output_disabled()
        {
            let open = match std::env::var("AIRGLOW_DEV_PANEL").as_deref() {
                Ok("report") => Some(Message::HardwareReport(report_ui::Action::Open)),
                Ok("channels") => Some(Message::ChannelSetup(channel_ui::Action::Open)),
                _ => None,
            };
            if let Some(message) = open {
                load_setup_task = Task::batch([load_setup_task, app.update(message)]);
            } else if let Ok(name) = std::env::var("AIRGLOW_DEV_PANEL")
                && matches!(name.as_str(), "report-draft" | "report-review")
            {
                let draft = report_ui::dev_draft(&mut app, name == "report-review");
                load_setup_task = Task::batch([load_setup_task, draft]);
            }
        }
        let startup_task = if start_in_background {
            app.sync_ui_live_preview();
            load_setup_task
        } else {
            Task::batch([
                app.spawn_main_window(compact_window, initial_window_size, initial_position),
                load_setup_task,
            ])
        };
        (app, startup_task)
    }

    /// Headless constructor for benchmarks and integration tests.
    /// Skips single-instance guard, system tray icon, and global Win32 hotkeys while keeping
    /// the rest of `AirglowApp`'s state identical to `boot()`.
    pub fn new_headless(engine: EngineHandle) -> Self {
        let wakeup = Arc::new(tokio::sync::Notify::new());
        let snapshot = engine.rx.borrow().clone();
        let selected_layer = snapshot
            .config
            .scene
            .studio_stack
            .layers
            .first()
            .map(|l| l.id);
        let pulse_span = PulseSpan::from_mins(snapshot.config.appearance.pulse_window_mins);
        let endpoint_drafts = setup_ui::EndpointDrafts::from_settings(&snapshot.config.settings);
        let tariff_draft = format!("{:.4}", snapshot.config.settings.energy_price_eur_kwh);
        let auto_temp_draft = if snapshot.config.settings.temp_unit == TempUnit::F {
            "176".to_string()
        } else {
            "80".to_string()
        };
        let studio_save_name = loaded_studio_name(&snapshot);
        let default_preset = snapshot
            .config
            .presets
            .iter()
            .find(|p| p.id == "gaming")
            .or_else(|| snapshot.config.presets.first())
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "gaming".to_string());
        let engine_dead = !engine.is_alive();
        let engine_error = if engine_dead {
            Some("Hardware engine failed to start".to_string())
        } else {
            None
        };
        let scene = &snapshot.config.scene;
        let lighting_hex_draft =
            format_hex_rgb(views_lighting::primary_colour(scene.effect, &scene.params));
        let studio_hex_draft = snapshot
            .config
            .scene
            .studio_stack
            .layers
            .first()
            .map(|l| format_hex_rgb(l.color))
            .unwrap_or_else(|| "#F48FB1".to_string());
        let accent_hex_draft = format_hex_rgb(
            snapshot
                .config
                .appearance
                .accent_override
                .unwrap_or_else(|| {
                    theme::hex_to_rgb_arr(snapshot_design_palette_brass(&snapshot))
                }),
        );
        let (clock_key, clock_hhmm, clock_date) = local_clock_strings_with_key();
        let bg_handles = Arc::new(BackgroundHandles {
            single_instance: Mutex::new(None),
            hotkeys: Mutex::new(None),
            power_session: Mutex::new(None),
            wakeup,
        });
        let design = snapshot.config.settings.design;
        let mut live_accent =
            live_accent::LiveAccent::new(snapshot_design_palette_brass(&snapshot));
        if follows_live_accent(design) && snapshot.config.appearance.accent_override.is_none() {
            live_accent.retarget(
                snapshot.effective_scene.as_ref(),
                snapshot_design_palette_brass(&snapshot),
                true,
            );
        }
        let effective_accent = if snapshot.config.appearance.accent_override.is_some() {
            snapshot.config.appearance.accent_override
        } else if follows_live_accent(design) {
            live_accent.current()
        } else {
            None
        };
        let initial_backdrop_accent = if design == DesignId::Aurora {
            effective_accent.map(|c| c.map(|v| (v / 12) * 12))
        } else {
            snapshot.config.appearance.accent_override
        };
        let backdrop_key = (design, initial_backdrop_accent);
        let backdrop_art = build_backdrop_handle(backdrop_key.0, backdrop_key.1);
        let need_firefly = design == DesignId::Firefly;
        let moth_art = need_firefly.then(|| image::Handle::from_bytes(FIREFLY_MOTH_PNG));
        let dusk_art = need_firefly.then(|| image::Handle::from_bytes(FIREFLY_DUSK_PNG));
        let motion = motion::Motion::new(snapshot.config.appearance.motion);
        let cached_tokens_key = (
            design,
            effective_accent,
            snapshot.config.appearance.compact_density,
        );
        let cached_tokens = DesignTokens::for_appearance(
            cached_tokens_key.0,
            cached_tokens_key.1,
            cached_tokens_key.2,
        );
        let cached_title = (design, format!("Airglow — {}", design.label()));
        let last_persisted_window_state = snapshot.config.window_state.clone();

        let headless_win = window::Id::unique();
        set_tracked_main_window(Some(headless_win));

        Self {
            engine,
            snapshot,
            engine_dead,
            shutting_down: false,
            engine_error,
            corrupt_config_banner_dismissed: false,
            dismissed_update_banner_key: None,
            tray: None,
            bg_handles,
            main_window: Some(headless_win),
            pending_window: None,
            window_focused: true,
            window_minimized: false,
            is_maximized: false,
            text_input_focused: false,
            text_input_click_guard: false,
            tab: Tab::Overview,
            setup_guide: None,
            channel_setup: None,
            usb_draft: None,
            report: None,
            pulse_span,
            profile_menu_open: false,
            sidebar_peek: false,
            live_accent,
            live_accent_last_step: Instant::now(),
            stage_smooth: stage_smooth::StageSmoother::default(),
            motion,
            window_size: Size::new(1440.0, 900.0),
            window_pos: None,
            saved_window_size_phys: Some((1440.0, 900.0)),
            window_state_dirty_at: None,
            approx_physical_width: 1440.0,
            os_scale_factor: 1.0,
            auto_scale: 1.0,
            applied_scale: 1.0,
            is_fullscreen: false,
            theater_rig: false,
            tray_retry_at: None,
            browsing_backup_file: false,
            start_fullscreen: false,
            start_maximized: false,
            start_minimized: false,
            ui_live_preview_sent: true,
            boot_instant: Instant::now(),
            anim_t: 0.0,
            cooling: chapters::Cooling::default(),
            backdrop_art,
            backdrop_key,
            moth_art,
            dusk_art,
            clock_hhmm,
            clock_date,
            focus_timer_secs: 25 * 60,
            focus_timer_running: false,
            focus_timer_last_tick: Instant::now(),
            edit_tiles_mode: false,
            workspaces_bar_open: false,
            add_tile_open: false,
            add_tile_tab: AddTileTab::Controls,
            sensor_search_query: String::new(),
            sensor_page: 0,
            workspace_create_open: false,
            workspace_name_draft: String::new(),
            workspace_template_draft: None,
            workspace_rename_open: false,
            workspace_rename_draft: String::new(),
            settings_section: SettingsSection::General,
            import_backup_path_draft: String::new(),
            compact_window: false,
            titlebar_applied: true,
            show_shortcuts: false,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            palette_scroll_y: 0.0,
            customize_open: false,
            activity_open: false,
            toast: None,
            selected_zone: None,
            arrange_mode: false,
            layout_start: None,
            preset_name_draft: String::new(),
            pending_profile_delete: None,
            confirm_zone_reset: false,
            lighting_hex_draft,
            expanded_zone: None,
            pending_device_action: None,
            review: None,
            lighting_gallery_tab: 0,
            selected_layer,
            studio_undo: Vec::new(),
            studio_redo: Vec::new(),
            studio_undo_coalescer: StudioUndoCoalescer::default(),
            studio_save_name,
            studio_hex_draft,
            studio_left_tab: 0,
            auto_trigger: AutoTriggerDraft::AppRunning,
            auto_action: AutoActionDraft::ApplyPreset,
            auto_start_draft: "23:00".to_string(),
            auto_end_draft: "07:00".to_string(),
            auto_days_mask: ALL_DAYS_MASK,
            auto_exe_draft: airglow_core::automations::EXAMPLE_GAME.to_string(),
            auto_idle_draft: "10".to_string(),
            auto_temp_source: TempSource::Max,
            auto_temp_draft,
            auto_preset_draft: default_preset,
            auto_dim_draft: 15,
            auto_curve_draft: "performance".to_string(),
            look_name_draft: String::new(),
            accent_hex_draft,
            endpoint_drafts,
            tariff_draft,
            sync_drafts_pending: false,
            setup: setup_ui::SetupUiState::load(),
            backdrop_ready: true,
            clock_key,
            cached_title,
            cached_tokens_key,
            cached_tokens,
            last_persisted_window_state,
            last_frame_now: Instant::now(),
            hist_stats_cache: [HistSummarySlot::default(); 4],
        }
    }

    /// Updates focus/minimized window flags for headless benchmark scenarios without Win32 FFI.
    pub fn set_window_state_for_bench(&mut self, focused: bool, minimized: bool) {
        self.window_focused = focused;
        self.window_minimized = minimized;
        self.motion.focused = focused && !minimized;
    }

    /// Builds the widget tree headlessly using a synthetic `window::Id`.
    pub fn view_headless(&self) -> Element<'_, Message> {
        self.view(self.main_window.unwrap_or_else(window::Id::unique))
    }

    pub fn reviewing_change(&self) -> bool {
        self.review.is_some() && !self.compact_window && !self.theater_rig
    }

    // Compact and theater replace the entire dashboard. The tray can open
    // compact mode directly, without passing through Message::ToggleCompactMode.
    fn cancel_dashboard_confirmations(&mut self) {
        self.review = None;
        self.pending_profile_delete = None;
        self.confirm_zone_reset = false;
        self.pending_device_action = None;
        self.setup.cancel_removal();
    }

    pub fn effective_scale_factor(&self) -> f32 {
        if self.compact_window {
            return 1.0;
        }
        let pct = self.snapshot.config.appearance.ui_scale_pct;
        if pct > 0 {
            (pct as f32 / 100.0).clamp(0.85, 1.50)
        } else {
            self.auto_scale
        }
    }

    pub fn scale_factor(&self, _window: window::Id) -> f32 {
        self.effective_scale_factor()
    }

    pub fn title(&self, _window: window::Id) -> String {
        if launch_flags().preview {
            return "Airglow Preview".into();
        }
        let design = self.snapshot.config.settings.design;
        if self.cached_title.0 == design {
            self.cached_title.1.clone()
        } else {
            format!("Airglow — {}", design.label())
        }
    }

    pub fn theme(&self, _window: window::Id) -> Option<Theme> {
        Some(theme::iced_theme_for(self.tokens()))
    }

    fn has_fans_tile(&self) -> bool {
        self.snapshot
            .config
            .active_workspace()
            .tiles
            .iter()
            .any(|t| matches!(t.kind, OverviewTileKind::Fans))
    }

    fn has_desk_display_tile(&self) -> bool {
        self.tab == Tab::Overview
            && !self.theater_rig
            && !self.compact_window
            && self
                .snapshot
                .config
                .active_workspace()
                .tiles
                .iter()
                .any(|t| matches!(t.kind, OverviewTileKind::DeskDisplay))
    }

    fn window_active_for_animation(&self) -> bool {
        self.main_window.is_some() && self.window_focused && !self.window_minimized
    }

    fn mark_engine_dead(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        if !self.engine_dead {
            log_app_event("ERROR", &format!("Hardware engine disconnected: {reason}"));
            self.engine_dead = true;
            self.engine_error = Some(reason);
            self.show_toast(
                "Hardware engine stopped — restart Airglow",
                self.tokens().p.hot,
            );
        } else if self.engine_error.is_none() {
            self.engine_error = Some(reason);
        }
    }

    fn draft_automation_action(&self) -> Action {
        match self.auto_action {
            AutoActionDraft::ApplyPreset => Action::ApplyPreset {
                preset: self.auto_preset_draft.clone(),
            },
            AutoActionDraft::LightsOff => Action::LightsOff,
            AutoActionDraft::Dim => Action::Dim {
                brightness: self.auto_dim_draft,
            },
            AutoActionDraft::FanCurve => Action::FanCurve {
                curve: self.auto_curve_draft.clone(),
            },
        }
    }

    fn submit_automation(&mut self, rule: AutomationRule) {
        if let Err(reason) = self.snapshot.config.can_add_automation(&rule.action) {
            self.show_toast(reason, self.tokens().p.warm);
        } else {
            self.send_engine(EngineCommand::AddAutomation(rule));
        }
    }

    fn send_engine(&mut self, cmd: EngineCommand) -> bool {
        match self.engine.send(cmd) {
            Ok(()) => true,
            Err(err) => {
                self.mark_engine_dead(err);
                false
            }
        }
    }

    fn sync_ui_live_preview(&mut self) {
        let live = self.is_live_preview_active();
        if live != self.ui_live_preview_sent {
            self.ui_live_preview_sent = live;
            self.send_engine(EngineCommand::SetUiLivePreview(live));
        }
    }

    fn uses_live_accent(&self) -> bool {
        follows_live_accent(self.snapshot.config.settings.design)
            && self.snapshot.config.appearance.accent_override.is_none()
    }

    fn active_guide_goal(&self) -> Option<SetupGoal> {
        self.setup_guide.filter(|_| {
            self.tab == Tab::Overview
                && !self.show_shortcuts
                && !self.profile_menu_open
                && !self.palette_open
                && !self.theater_rig
                && !self.compact_window
                && !self.sidebar_peek
                && !self.text_input_focused
        })
    }

    fn stage_motion(&self) -> bool {
        self.snapshot.config.settings.design != DesignId::Chapters || self.motion.ambient()
    }

    fn appearance_preview_visible(&self) -> bool {
        self.snapshot.config.settings.design == DesignId::Chapters
            && self.tab == Tab::Settings
            && self.settings_section == SettingsSection::Appearance
            && self.window_size.width >= 1010.0
    }

    fn is_live_preview_active(&self) -> bool {
        self.window_active_for_animation()
            && (self.theater_rig
                || self.compact_window
                || matches!(self.tab, Tab::Lighting | Tab::Studio)
                || (self.appearance_preview_visible() && self.stage_motion())
                || (self.tab == Tab::Overview
                    && self.snapshot.config.appearance.overview_stage_animated
                    && (self.setup_guide.is_some()
                        || self
                            .snapshot
                            .config
                            .active_workspace()
                            .tiles
                            .iter()
                            .any(|t| matches!(t.kind, OverviewTileKind::Lighting)))))
    }

    fn sync_backdrop(&mut self) {
        // Defer backdrop synthesis while running tray-only with no open or opening window.
        if self.main_window.is_none() && self.pending_window.is_none() && !self.backdrop_ready {
            return;
        }
        let design = self.snapshot.config.settings.design;
        // Aurora's sky glows in the live accent; quantize in steps of 12 so a crossfade
        // rebuilds the small texture a handful of times. One step size throughout: a coarser
        // step while animating made the whole sky jump when the crossfade settled.
        let accent = if design == DesignId::Aurora {
            self.effective_accent().map(|c| c.map(|v| (v / 12) * 12))
        } else {
            self.snapshot.config.appearance.accent_override
        };
        let key = (design, accent);
        if !self.backdrop_ready || key != self.backdrop_key {
            self.backdrop_key = key;
            self.backdrop_art = build_backdrop_handle(key.0, key.1);
            self.backdrop_ready = true;
        }
    }

    fn sync_firefly_assets(&mut self) {
        let need = self.snapshot.config.settings.design == DesignId::Firefly;
        if need {
            if self.moth_art.is_none() {
                self.moth_art = Some(image::Handle::from_bytes(FIREFLY_MOTH_PNG));
            }
            if self.dusk_art.is_none() {
                self.dusk_art = Some(image::Handle::from_bytes(FIREFLY_DUSK_PNG));
            }
        } else {
            self.moth_art = None;
            self.dusk_art = None;
        }
    }

    fn sync_cached_ui_state(&mut self) {
        let design = self.snapshot.config.settings.design;
        if self.cached_title.0 != design {
            self.cached_title = (design, format!("Airglow — {}", design.label()));
        }
        let tok_key = (
            design,
            self.effective_accent(),
            self.snapshot.config.appearance.compact_density,
        );
        if tok_key != self.cached_tokens_key {
            self.cached_tokens_key = tok_key;
            self.cached_tokens = DesignTokens::for_appearance(tok_key.0, tok_key.1, tok_key.2);
        }
        self.sync_hist_stats();
    }

    fn sync_hist_stats(&mut self) {
        let max_samples = self.pulse_span.max_samples();
        let histories = [
            &self.snapshot.cpu_temp_history,
            &self.snapshot.gpu_temp_history,
            &self.snapshot.ssd_temp_history,
            &self.snapshot.net_down_history,
        ];
        for (slot, hist) in self.hist_stats_cache.iter_mut().zip(histories) {
            let ptr = Arc::as_ptr(hist) as usize;
            let len = hist.len();
            if slot.ptr != ptr || slot.len != len || slot.max_samples != max_samples {
                slot.ptr = ptr;
                slot.len = len;
                slot.max_samples = max_samples;
                slot.summary = compute_hist_summary(hist, max_samples);
            }
        }
    }

    pub(crate) fn cached_hist_summary(
        &self,
        slot_idx: usize,
        hist: &Arc<Vec<f32>>,
        max_samples: usize,
    ) -> Option<HistSummary> {
        let ptr = Arc::as_ptr(hist) as usize;
        let len = hist.len();
        if let Some(slot) = self.hist_stats_cache.get(slot_idx)
            && slot.ptr == ptr
            && slot.len == len
            && slot.max_samples == max_samples
        {
            return slot.summary;
        }
        compute_hist_summary(hist, max_samples)
    }

    fn refresh_clock_if_needed(&mut self) {
        if !self.has_desk_display_tile() {
            return;
        }
        let key = local_clock_key();
        if key != self.clock_key {
            let (new_key, hhmm, date) = local_clock_strings_with_key();
            self.clock_key = new_key;
            self.clock_hhmm = hhmm;
            self.clock_date = date;
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let appr = &self.snapshot.config.appearance;
        let design = self.snapshot.config.settings.design;
        let window_active = self.window_active_for_animation();
        let cap_ms: u64 = match appr.ui_fps_cap {
            1..=15 => 66,
            16..=30 => 33,
            _ => 16,
        };

        let primary_ms = if !window_active {
            None
        } else if self.is_live_preview_active() {
            Some(cap_ms)
        } else if self.tab == Tab::Overview {
            (self.stage_motion() && appr.spinning_fans
                && self.snapshot.fan_duty > 0
                && self.has_fans_tile()
                && views::case_fan_summary(&self.snapshot.fan_rpms, &self.snapshot.lhm_channels)
                    .spinning())
            .then_some(200)
        } else if self.tab == Tab::Fans && design != DesignId::Chapters {
            (self.stage_motion() && appr.spinning_fans).then_some(cap_ms.max(42))
        } else if self.tab == Tab::Settings && self.settings_section == SettingsSection::Appearance
        {
            (design == DesignId::Firefly && appr.firefly_particles).then_some(cap_ms)
        } else {
            None
        };

        let accent_ms = if window_active && self.uses_live_accent() && self.live_accent.animating()
        {
            Some(cap_ms.max(33))
        } else {
            None
        };

        let motion_ms = if window_active && !self.theater_rig {
            let tracks_visible = self.tab == Tab::Overview
                || (!shell::rail_mode(self) && !self.compact_window);
            let has_charts = self.tab == Tab::Overview
                && !self.compact_window
                && appr.overview_stage_animated
                && self
                    .snapshot
                    .config
                    .active_workspace()
                    .tiles
                    .iter()
                    .any(|tile| tile.kind.is_sensor());
            let aurora_sky_live = design == DesignId::Aurora && !self.compact_window;
            self.motion.recommended_tick_ms(
                tracks_visible,
                has_charts,
                aurora_sky_live,
                appr.ui_fps_cap as u32,
            )
        } else {
            None
        };

        // Unify all animation/motion/accent timers into a single frame-paced ticker.
        let frame_ms = [primary_ms, accent_ms, motion_ms]
            .into_iter()
            .flatten()
            .min();

        let housekeeping_active = self.focus_timer_running
            || self.toast.is_some()
            || self.window_state_dirty_at.is_some()
            || self.tray_retry_at.is_some()
            || self.setup.busy
            || (window_active && self.has_desk_display_tile());

        let engine_opt = frame_ms.is_none_or(|ms| ms > cap_ms).then(|| {
            let gap_ms = if self.main_window.is_some() { cap_ms } else { 100 };
            Subscription::run_with(
                EngineWatchSub(self.engine.subscribe(), gap_ms),
                engine_watch_stream,
            )
        });
        let bg_sub = Subscription::run_with(
            BackgroundPollSub(Arc::clone(&self.bg_handles)),
            background_poll_stream,
        );
        // Single unified event listener replaces separate close_requests / close_events / resize_events.
        let events_sub = iced::event::listen_with(if self.reviewing_change() {
            review::events
        } else {
            handle_iced_event
        });
        let tick_opt = frame_ms.map(|ms| Subscription::run_with(AnimTickSub(ms), anim_tick_stream));
        let hk_opt = housekeeping_active
            .then(|| Subscription::run_with(HousekeepingSub, housekeeping_stream));

        match (engine_opt, tick_opt, hk_opt) {
            (None, None, None) => Subscription::batch([bg_sub, events_sub]),
            (Some(a), None, None) | (None, Some(a), None) | (None, None, Some(a)) => {
                Subscription::batch([a, bg_sub, events_sub])
            }
            (Some(a), Some(b), None) | (Some(a), None, Some(b)) | (None, Some(a), Some(b)) => {
                Subscription::batch([a, b, bg_sub, events_sub])
            }
            (Some(a), Some(b), Some(c)) => Subscription::batch([a, b, c, bg_sub, events_sub]),
        }
    }

    /// Accent handed to the theme: the user's manual override wins; Nightlight otherwise
    /// follows the live lighting; every other design keeps its own accent.
    pub fn effective_accent(&self) -> Option<[u8; 3]> {
        let appr = &self.snapshot.config.appearance;
        if appr.accent_override.is_some() {
            return appr.accent_override;
        }
        if follows_live_accent(self.snapshot.config.settings.design) {
            return self.live_accent.current();
        }
        None
    }

    pub fn tokens(&self) -> DesignTokens {
        let key = (
            self.snapshot.config.settings.design,
            self.effective_accent(),
            self.snapshot.config.appearance.compact_density,
        );
        if key.0 == DesignId::Chapters {
            let page = if self.theater_rig || self.compact_window { Tab::Lighting } else { self.tab };
            chapters::tokens(page, key.1, key.2, self.snapshot.config.appearance.chapters_dark)
        } else if key == self.cached_tokens_key {
            self.cached_tokens
        } else {
            DesignTokens::for_appearance(key.0, key.1, key.2)
        }
    }

    fn current_accent_hex(&self) -> u32 {
        self.tokens().p.brass_hi
    }

    fn show_toast(&mut self, msg: impl Into<String>, accent: u32) {
        let now = self.last_frame_now;
        self.motion.toast_opened(now);
        self.toast = Some((msg.into(), accent, now));
    }

    fn sync_window_titlebar(&mut self) {
        let t = if self.snapshot.config.settings.design == DesignId::Chapters {
            self.tokens()
        } else {
            DesignTokens::for_appearance(
                self.snapshot.config.settings.design,
                self.snapshot.config.appearance.accent_override,
                self.snapshot.config.appearance.compact_density,
            )
        };
        let caption = if t.is_firefly() {
            [0x1f, 0x19, 0x2c]
        } else {
            theme::hex_to_rgb_arr(t.appbar_mid)
        };
        let ink = theme::hex_to_rgb_arr(t.p.ink);
        let border = if t.is_firefly() {
            [0x2d, 0x25, 0x3f]
        } else {
            theme::hex_to_rgb_arr(t.appbar_border)
        };
        self.titlebar_applied =
            airglow_core::system::apply_window_titlebar_theme(caption, ink, border, !t.p.is_light);
    }

    fn clear_closed_main_window_state(&mut self, id: window::Id) -> bool {
        if self.pending_window.is_some_and(|(pid, _)| pid == id) {
            self.pending_window = None;
            if self.main_window.is_none() {
                set_tracked_main_window(None);
            }
        }
        if self.main_window == Some(id) {
            platform::invalidate_cached_main_window();
            // Closing already flushed; drop anything left so the next window starts clean.
            take_pending_window_pos();
            self.main_window = None;
            set_tracked_main_window(self.pending_window.map(|(pid, _)| pid));
            reset_closed_window_flags(
                &mut self.window_focused,
                &mut self.window_minimized,
                &mut self.motion.focused,
                &mut self.is_fullscreen,
            );
            true
        } else {
            false
        }
    }

    fn apply_compact_mode_toggle(&mut self, id: Option<window::Id>, focus: bool) -> Task<Message> {
        self.cancel_dashboard_confirmations();
        let plan =
            plan_compact_mode_toggle(self.compact_window, self.is_fullscreen, self.is_maximized);
        self.compact_window = plan.next_compact;
        self.is_fullscreen = plan.next_fullscreen;
        self.palette_open = false;
        self.show_shortcuts = false;
        self.applied_scale = self.effective_scale_factor();
        let target = if plan.next_compact {
            Size::new(430.0, 404.0)
        } else {
            self.current_restore_size()
        };
        self.window_size = target;
        self.titlebar_applied = false;
        self.sync_window_titlebar();

        let Some(id) = id else {
            return Task::none();
        };
        let mut tasks = Vec::with_capacity(5);
        if plan.exit_fullscreen_mode {
            tasks.push(window::set_mode(id, window::Mode::Windowed));
        }
        if plan.unmaximize {
            tasks.push(window::maximize(id, false));
        }
        tasks.push(window::resize(id, target));
        if plan.restore_maximize {
            tasks.push(window::maximize(id, true));
        }
        if focus {
            tasks.push(window::gain_focus(id));
        }
        Task::batch(tasks)
    }

    fn exit_compact_to_full_window(
        &mut self,
        id: Option<window::Id>,
        entering_fullscreen: bool,
    ) -> Vec<Task<Message>> {
        let Some(restore_maximize) =
            plan_exit_compact_to_full(self.compact_window, entering_fullscreen, self.is_maximized)
        else {
            return Vec::new();
        };
        self.compact_window = false;
        self.applied_scale = self.effective_scale_factor();
        let target = self.current_restore_size();
        self.window_size = target;
        self.titlebar_applied = false;
        self.sync_window_titlebar();

        let Some(id) = id else {
            return Vec::new();
        };
        let mut tasks = vec![window::resize(id, target)];
        if restore_maximize {
            tasks.push(window::maximize(id, true));
        }
        tasks
    }

    /// Exits compact mini-window and fullscreen Theater Rig overlay when navigating to a full
    /// dashboard tab, settings section, or overview editor (e.g. via Command Palette).
    fn exit_overlay_modes_for_nav(&mut self) -> Task<Message> {
        if self.tab != Tab::Devices {
            self.usb_draft = None;
            self.report = None;
            channel_ui::close(self);
        }
        if self.arrange_mode && self.tab != Tab::Lighting {
            self.finish_arranging(false);
        }
        self.theater_rig = false;
        let tasks = self.exit_compact_to_full_window(self.main_window, self.is_fullscreen);
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    fn push_studio_undo(&mut self, kind: StudioUndoKind) {
        if !self.studio_undo_coalescer.should_push(kind, Instant::now()) {
            return;
        }
        let cur = self.snapshot.config.scene.studio_stack.clone();
        if self.studio_undo.last() != Some(&cur) {
            self.studio_undo.push(cur);
            if self.studio_undo.len() > MAX_UNDO_DEPTH {
                self.studio_undo.remove(0);
            }
        }
        self.studio_redo.clear();
    }

    fn finish_arranging(&mut self, cancel: bool) {
        self.arrange_mode = false;
        if let Some((start, previous_selection)) = self.layout_start.take() {
            if cancel {
                self.send_engine(EngineCommand::EditLayout(
                    airglow_core::geometry::LayoutEdit::Restore(start),
                ));
            }
            self.selected_zone = previous_selection.filter(|id| {
                self.snapshot.config.zones.iter().any(|z| &z.id == id && z.enabled)
            });
            self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
        }
    }

    pub fn selected_zone_cfg(&self) -> Option<&ZoneConfig> {
        let zid = self.selected_zone.as_deref()?;
        self.snapshot.config.zones.iter().find(|z| z.id == zid)
    }

    pub fn active_lighting_target(&self) -> (EffectId, &SceneParams) {
        if self.tab == Tab::Lighting
            && let Some(zid) = self.selected_zone.as_deref()
            && let Some(ov) = self.snapshot.config.scene.zone_overrides.get(zid)
        {
            return (ov.effect, &ov.params);
        }
        (
            self.snapshot.config.scene.effect,
            &self.snapshot.config.scene.params,
        )
    }

    fn lighting_primary(&self) -> [u8; 3] {
        let (effect, params) = self.active_lighting_target();
        views_lighting::primary_colour(effect, params)
    }

    fn send_appearance(&mut self, appr: airglow_core::config::AppearanceConfig) -> bool {
        let appr = appr.normalized();
        Arc::make_mut(&mut self.snapshot.config).appearance = appr.clone();
        self.send_engine(EngineCommand::UpdateAppearance(appr))
    }

    fn ensure_tray(&mut self) {
        if self.tray.is_some() || launch_flags().preview {
            self.tray_retry_at = None;
            return;
        }
        let presets: Vec<(String, String)> = self
            .snapshot
            .config
            .presets
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let tray_state = TrayMenuState {
            lights_on: self.snapshot.effective_scene.on,
            brightness: self.snapshot.config.scene.brightness,
            active_preset: self.snapshot.config.active_preset.as_deref(),
            active_effect: self.snapshot.effective_scene.effect,
            active_curve: self.snapshot.effective_curve.as_str(),
            has_tuned_curve: self
                .snapshot
                .config
                .fan_curves
                .contains_key(airglow_core::engine::TUNED_CURVE),
            overview_stage_animated: self.snapshot.config.appearance.overview_stage_animated,
        };
        if let Some(tray) = TrayController::new(&presets, &tray_state)
            && tray.is_verified_in_shell()
        {
            self.tray = Some(tray);
            self.tray_retry_at = None;
            self.sync_tray_from_snapshot();
        } else {
            self.tray_retry_at = cfg!(windows).then(Instant::now);
        }
    }

    fn resolve_open_geometry(&mut self) -> (Size, window::Position) {
        if self.compact_window {
            return (Size::new(430.0, 404.0), window::Position::Default);
        }
        let desired = self.saved_window_size_phys.unwrap_or((1440.0, 900.0));
        let saved_pos = self.window_pos.map(|p| (p.x, p.y));
        let monitors = platform::query_monitors();
        let ((clamped_w, clamped_h), resolved_pos, target_dpi) =
            platform::resolve_window_rect(saved_pos, desired, &monitors);
        self.os_scale_factor = target_dpi;
        self.approx_physical_width = clamped_w;
        self.auto_scale = resolve_auto_scale_with_hysteresis_for_dpi(
            clamped_w,
            self.auto_scale,
            self.os_scale_factor,
        );
        let next_scale = self.effective_scale_factor();
        self.applied_scale = next_scale;
        if self.saved_window_size_phys.is_some() {
            self.saved_window_size_phys = Some((clamped_w, clamped_h));
        }
        self.window_pos = resolved_pos.map(|(x, y)| Point::new(x, y));
        let size = Size::new(clamped_w / next_scale, clamped_h / next_scale);
        let pos = self
            .window_pos
            .map(window::Position::Specific)
            .unwrap_or(window::Position::Default);
        (size, pos)
    }

    fn current_restore_size(&self) -> Size {
        if self.compact_window {
            Size::new(430.0, 404.0)
        } else {
            let desired = self.saved_window_size_phys.unwrap_or((1440.0, 900.0));
            let monitors = platform::query_monitors();
            let pos = self.window_pos.map(|pt| (pt.x, pt.y));
            let monitor = platform::monitor_for_window_pos(pos, desired, &monitors);
            let (clamped_w, clamped_h) =
                platform::clamp_window_size_to_work_area(desired, monitor);
            let s = self.effective_scale_factor();
            Size::new(clamped_w / s, clamped_h / s)
        }
    }

    fn spawn_main_window(
        &mut self,
        compact: bool,
        size: Size,
        position: window::Position,
    ) -> Task<Message> {
        match decide_main_window_open(
            self.main_window,
            &mut self.pending_window,
            self.last_frame_now,
        ) {
            WindowOpenDecision::RestoreExisting(id) => {
                Task::batch([window::minimize(id, false), window::gain_focus(id)])
            }
            WindowOpenDecision::WaitForPending => Task::none(),
            WindowOpenDecision::OpenNew => {
                let maximized = self.start_maximized && !compact && !self.start_fullscreen;
                if maximized {
                    // The first resize reports the maximized size; don't save it as the restore size.
                    self.is_maximized = true;
                }
                let (id, task) = open_main_window(maximized, size, position);
                self.pending_window = Some((id, self.last_frame_now));
                set_tracked_main_window(Some(id));
                task
            }
        }
    }

    fn open_or_restore_main_window(&mut self) -> Task<Message> {
        match decide_main_window_open(
            self.main_window,
            &mut self.pending_window,
            self.last_frame_now,
        ) {
            WindowOpenDecision::RestoreExisting(id) => {
                Task::batch([window::minimize(id, false), window::gain_focus(id)])
            }
            WindowOpenDecision::WaitForPending => Task::none(),
            WindowOpenDecision::OpenNew => {
                let (sz, pos) = self.resolve_open_geometry();
                self.spawn_main_window(self.compact_window, sz, pos)
            }
        }
    }

    fn flush_window_state(&mut self) {
        self.window_state_dirty_at = None;
        if self.main_window.is_some()
            && !self.compact_window
            && !self.is_fullscreen
            && let Some(st) = platform::query_main_window_state()
            && !st.minimized
        {
            self.is_maximized = st.maximized;
        }
        if let Some((moved_win, pos)) = take_pending_window_pos()
            && self.main_window == Some(moved_win)
            && !self.compact_window
            && !self.is_fullscreen
            && !self.is_maximized
            && !self.window_minimized
        {
            let win_dpi = platform::query_main_window_dpi_scale().unwrap_or(self.os_scale_factor);
            let primary_dpi = platform::primary_monitor_dpi_scale();
            if let Some(unscaled) =
                unscale_moved_window_pos(pos, self.applied_scale, win_dpi, primary_dpi)
            {
                self.window_pos = Some(unscaled);
            }
        }
        let next = WindowState {
            width: self.saved_window_size_phys.map(|(w, _)| w),
            height: self.saved_window_size_phys.map(|(_, h)| h),
            x: self.window_pos.map(|pt| pt.x.round() as i32),
            y: self.window_pos.map(|pt| pt.y.round() as i32),
            maximized: self.is_maximized,
            last_tab: Some(self.tab.as_key().to_string()),
        }
        .normalized();
        if next != self.last_persisted_window_state {
            self.last_persisted_window_state = next.clone();
            self.send_engine(EngineCommand::UpdateWindowState(next));
        }
    }

    fn shutdown_and_exit(&mut self) -> Task<Message> {
        self.shutting_down = true;
        self.flush_window_state();
        self.tray = None;
        if let Ok(mut hk) = self.bg_handles.hotkeys.lock() {
            *hk = None;
        }
        // A fast relaunch must wait for the last config write and device
        // handover. Keep both the instance guard and sleep inhibitor until then.
        self.engine.shutdown();
        if let Ok(mut ps) = self.bg_handles.power_session.lock() {
            *ps = None;
        }
        if let Ok(mut si) = self.bg_handles.single_instance.lock() {
            *si = None;
        }
        iced::exit()
    }

    fn cycle_profile(&mut self) {
        let presets = &self.snapshot.config.presets;
        if presets.is_empty() {
            return;
        }
        let next_idx = self
            .snapshot
            .config
            .active_preset
            .as_deref()
            .and_then(|cur| presets.iter().position(|p| p.id == cur))
            .map(|i| (i + 1) % presets.len())
            .unwrap_or(0);
        let pid = presets[next_idx].id.clone();
        let pname = presets[next_idx].name.clone();
        Arc::make_mut(&mut self.snapshot.config).active_preset = Some(pid.clone());
        if self.send_engine(EngineCommand::ApplyPreset(pid)) {
            self.show_toast(format!("Profile: \"{pname}\""), self.current_accent_hex());
        }
    }

    fn sync_tray_from_snapshot(&mut self) {
        if let Some(tray) = self.tray.as_mut() {
            let tray_state = TrayMenuState {
                lights_on: self.snapshot.effective_scene.on,
                brightness: self.snapshot.config.scene.brightness,
                active_preset: self.snapshot.config.active_preset.as_deref(),
                active_effect: self.snapshot.effective_scene.effect,
                active_curve: self.snapshot.effective_curve.as_str(),
                has_tuned_curve: self
                    .snapshot
                    .config
                    .fan_curves
                    .contains_key(airglow_core::engine::TUNED_CURVE),
                overview_stage_animated: self.snapshot.config.appearance.overview_stage_animated,
            };
            tray.sync_state_borrowed(
                self.snapshot
                    .config
                    .presets
                    .iter()
                    .map(|p| (p.id.as_str(), p.name.as_str())),
                &tray_state,
            );

            let unit = self.snapshot.config.settings.temp_unit;
            let unit_id = u8::from(unit.suffix() == "°F");
            let cpu_temp = self.snapshot.sensors.cpu_temp;
            let gpu_temp = self.snapshot.sensors.gpu_temp;
            let fan_duty = self.snapshot.fan_duty;
            tray.update_status_telemetry(
                Instant::now(),
                self.snapshot.average_rgb,
                self.snapshot.effective_scene.on,
                cpu_temp,
                gpu_temp,
                fan_duty,
                unit_id,
                move || {
                    let cpu = sensors::format_temp(cpu_temp, unit);
                    let gpu = sensors::format_temp(gpu_temp, unit);
                    format!("Airglow · CPU {cpu} · GPU {gpu} · Fans {fan_duty}%")
                },
            );
        }
    }

    /// LED frames for the lighting canvas: interpolated between engine frames while the canvas
    /// animates, otherwise the engine's own.
    pub fn stage_frames(&self) -> &[airglow_core::engine::ZoneFrame] {
        self.stage_smooth
            .frames(self.snapshot.frames.as_slice(), self.last_frame_now)
    }

    fn apply_engine_snapshot(&mut self) {
        let previous_channel = self.snapshot.config.update_channel;
        let prev_design = self.snapshot.config.settings.design;
        let prev_accent = self.snapshot.config.appearance.accent_override;
        let prev_dark = self.snapshot.config.appearance.chapters_dark;
        let prev_lighting_color = self.lighting_primary();
        let prev_studio_color = self.selected_layer.and_then(|lid| {
            self.snapshot
                .config
                .scene
                .studio_stack
                .layers
                .iter()
                .find(|l| l.id == lid)
                .map(|l| l.color)
        });
        let prev_scene_key = (
            self.snapshot.effective_scene.on,
            self.snapshot.effective_scene.effect,
            self.snapshot.effective_scene.params.color,
        );
        let prev_cpu_hist = Arc::clone(&self.snapshot.cpu_temp_history);
        let prev_motion_pref = self.snapshot.config.appearance.motion;
        let prev_scale = self.applied_scale.max(0.5);
        self.snapshot = self.engine.rx.borrow_and_update().clone();
        usb_ui::refresh(self);
        self.cooling.project(&mut self.snapshot);
        if let Some(state) = self.channel_setup.as_mut() {
            state.refresh(&self.snapshot);
        }
        if self.snapshot.config.update_channel != previous_channel {
            self.show_toast(
                format!(
                    "Update channel: {}",
                    self.snapshot.config.update_channel.label()
                ),
                self.current_accent_hex(),
            );
        }
        if self
            .review
            .as_ref()
            .is_some_and(|pending| !pending.still_current(self))
        {
            self.review = None;
            self.show_toast(
                "The selection changed. Nothing was replaced.",
                self.tokens().p.warm,
            );
        }
        // Frame-paced rendering and window focus can refresh the snapshot
        // without an EngineUpdated message. Never carry a confirmation across
        // the disappearance and possible later reuse of a name or zone ID.
        if self
            .pending_device_action
            .as_ref()
            .is_some_and(|action| !action.available(&self.snapshot))
        {
            self.pending_device_action = None;
        }
        let now = self.last_frame_now;
        if self.is_live_preview_active() {
            self.stage_smooth.retarget(&self.snapshot.frames, now);
        }
        let next_scale = self.effective_scale_factor();
        if (prev_scale - next_scale).abs() > 0.001 && !self.compact_window {
            self.applied_scale = next_scale;
            self.window_size = Size::new(
                self.window_size.width * prev_scale / next_scale,
                self.window_size.height * prev_scale / next_scale,
            );
        }
        if self.snapshot.config.settings.design != prev_design
            || self.snapshot.config.appearance.accent_override != prev_accent
            || self.snapshot.config.appearance.chapters_dark != prev_dark
        {
            self.sync_window_titlebar();
        }
        let scene_key = (
            self.snapshot.effective_scene.on,
            self.snapshot.effective_scene.effect,
            self.snapshot.effective_scene.params.color,
        );
        if scene_key != prev_scene_key {
            self.motion.flare(now);
        }
        if !Arc::ptr_eq(&prev_cpu_hist, &self.snapshot.cpu_temp_history) {
            self.motion.sample_arrived(now);
        }
        // Every readout always gets the latest value. Only readouts on screen in a focused
        // window glide (with display-precision deadbands); the rest snap, so the rail, the
        // compact companion and an unfocused window never show stale numbers.
        {
            let active = self.window_active_for_animation();
            let track_overview = self.tab == Tab::Overview || self.theater_rig;
            let track_sidebar = !shell::rail_mode(self) && !self.compact_window && !self.theater_rig;
            let glide = active && (track_overview || track_sidebar);
            let glide_overview = active && track_overview;
            let s = Arc::clone(&self.snapshot.sensors);
            let m = &mut self.motion;
            if let Some(v) = s.cpu_temp {
                m.feed("cpu_temp", v, 0.4, glide, now);
            }
            if let Some(v) = s.gpu_temp {
                m.feed("gpu_temp", v, 0.4, glide, now);
            }
            m.feed("cpu_load", s.cpu_load, 0.5, glide, now);
            if let Some(load) = views::gpu_load_reading(&s) {
                m.feed("gpu_load", load, 0.5, glide, now);
            }
            m.feed("ram_load", s.ram_load, 0.5, glide, now);
            if let Some(v) = s.total_power_w {
                m.feed("total_power", v, 0.5, glide, now);
            }
            m.feed("fan_duty", self.snapshot.fan_duty as f32, 0.5, glide, now);
            if let Some(v) = s.ssd_temp {
                m.feed("ssd_temp", v, 0.4, glide_overview, now);
            }
            if let Some(v) = s.cpu_power_w {
                m.feed("cpu_power", v, 0.5, glide_overview, now);
            }
            if let Some(v) = s.gpu_power_w {
                m.feed("gpu_power", v, 0.5, glide_overview, now);
            }
            if let Some(v) = s.net_down_bps {
                let eps = (v.abs() * 0.02).max(131_072.0);
                m.feed("net_down", v, eps, glide_overview, now);
            }
        }
        if self.snapshot.config.appearance.motion != prev_motion_pref {
            self.motion.set_pref(self.snapshot.config.appearance.motion);
        }
        if self.uses_live_accent() {
            let was_animating = self.live_accent.animating();
            self.live_accent.retarget(
                self.snapshot.effective_scene.as_ref(),
                snapshot_design_palette_brass(&self.snapshot),
                self.snapshot.config.settings.design != prev_design,
            );
            if self.live_accent.animating() && !was_animating {
                self.live_accent_last_step = now;
            }
        }
        self.pulse_span = PulseSpan::from_mins(self.snapshot.config.appearance.pulse_window_mins);
        if self.sync_drafts_pending {
            self.endpoint_drafts =
                setup_ui::EndpointDrafts::from_settings(&self.snapshot.config.settings);
            self.tariff_draft =
                format!("{:.4}", self.snapshot.config.settings.energy_price_eur_kwh);
            self.sync_drafts_pending = false;
        }
        if let Some(sel) = self.selected_layer
            && !self
                .snapshot
                .config
                .scene
                .studio_stack
                .layers
                .iter()
                .any(|l| l.id == sel)
        {
            self.selected_layer = self
                .snapshot
                .config
                .scene
                .studio_stack
                .layers
                .first()
                .map(|l| l.id);
        }
        if let Some(zid) = self.selected_zone.as_deref()
            && !self
                .snapshot
                .config
                .zones
                .iter()
                .any(|z| z.id == zid && (z.enabled || self.arrange_mode))
        {
            self.selected_zone = None;
        }
        if let Some(zid) = self.expanded_zone.as_deref()
            && !self.snapshot.config.zones.iter().any(|z| z.id == zid)
        {
            self.expanded_zone = None;
        }
        if !self.text_input_focused {
            let cur_lighting_color = self.lighting_primary();
            if cur_lighting_color != prev_lighting_color {
                self.lighting_hex_draft = format_hex_rgb(cur_lighting_color);
            }
            let cur_studio_color = self.selected_layer.and_then(|lid| {
                self.snapshot
                    .config
                    .scene
                    .studio_stack
                    .layers
                    .iter()
                    .find(|l| l.id == lid)
                    .map(|l| l.color)
            });
            if let Some(col) = cur_studio_color
                && Some(col) != prev_studio_color
            {
                self.studio_hex_draft = format_hex_rgb(col);
            }
            if self.snapshot.config.settings.design != prev_design
                || self.snapshot.config.appearance.accent_override != prev_accent
                || self.snapshot.config.appearance.chapters_dark != prev_dark
            {
                self.accent_hex_draft = format_hex_rgb(
                    self.snapshot
                        .config
                        .appearance
                        .accent_override
                        .unwrap_or_else(|| {
                            theme::hex_to_rgb_arr(
                                snapshot_design_palette_brass(&self.snapshot),
                            )
                        }),
                );
            }
        }
        self.sync_tray_from_snapshot();
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        // The engine closes its snapshot sender on an orderly shutdown too.
        // Queued ticks must not turn a normal exit into a crash report.
        if self.shutting_down {
            return Task::none();
        }
        if matches!(self.snapshot.update_status, UpdateStatus::Restarting)
            && matches!(message, Message::RunFullSetup | Message::RequestBackendRemoval | Message::UninstallBackend)
        {
            return Task::none();
        }
        if !cfg!(windows)
            && matches!(message, Message::RunFullSetup | Message::RequestBackendRemoval
                | Message::UninstallBackend | Message::ImportPythonSettings
                | Message::ToggleGlobalHotkeys(_) | Message::DownloadAndStageUpdate
                | Message::ApplyStagedUpdateAndRestart)
        {
            return Task::none();
        }
        let now = Instant::now();
        self.last_frame_now = now;
        self.motion.stamp(now);
        // Ignore queued dashboard clicks or Ctrl+Enter from before a mode switch.
        if (self.compact_window || self.theater_rig)
            && matches!(
                message,
                Message::ConfirmReview
                    | Message::ReviewDeviceAction(_)
                    | Message::ConfirmDeviceAction(_)
                    | Message::ConfirmDeletePreset(_)
                    | Message::DeletePreset(_)
                    | Message::ConfirmZoneReset(_)
                    | Message::ClearAllZoneOverrides
                    | Message::RequestBackendRemoval
                    | Message::UninstallBackend
            )
        {
            self.cancel_dashboard_confirmations();
            return Task::none();
        }
        if self.review.is_some() {
            match message {
                Message::EscapePressed | Message::CancelReview => {
                    self.review = None;
                    return Task::none();
                }
                Message::CloseRequested(_)
                | Message::WindowClosed(_)
                | Message::EngineDisconnected
                | Message::SelectTab(_)
                | Message::SelectSettingsSection(_)
                | Message::JumpSettingsSection(_)
                | Message::SwitchWorkspace(_) => {
                    self.review = None;
                }
                _ => {}
            }
        }
        if !launch_flags().preview || !preview_blocks(&message) {
            match review::Review::prepare(self, &message) {
                Ok(Some(_)) if self.compact_window || self.theater_rig => return Task::none(),
                Ok(Some(pending)) => {
                    self.review = Some(Box::new(pending));
                    self.motion.overlay_opened(now);
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    return unfocus_all_widgets_task();
                }
                Err(reason) => {
                    self.show_toast(reason, self.tokens().p.warm);
                    return Task::none();
                }
                Ok(None) => {}
            }
        }
        match &message {
            Message::SelectTab(tab) if *tab != self.tab => {
                let slot = |t: Tab| Tab::ALL.iter().position(|x| *x == t).unwrap_or(0) as u16;
                self.motion.navigated(slot(self.tab), slot(*tab), now)
            }
            Message::SelectSettingsSection(sec) if *sec != self.settings_section => {
                let slot = |s: SettingsSection| {
                    100 + SettingsSection::ALL.iter().position(|x| *x == s).unwrap_or(0) as u16
                };
                self.motion.navigated(slot(self.settings_section), slot(*sec), now)
            }
            Message::ToggleTheaterRig | Message::ToggleCompactMode => self.motion.page_changed(now),
            Message::ToggleCommandPalette if !self.palette_open => self.motion.overlay_opened(now),
            Message::ToggleProfileMenu if !self.profile_menu_open => self.motion.overlay_opened(now),
            Message::ToggleShortcuts if !self.show_shortcuts => self.motion.overlay_opened(now),
            Message::ToggleSidebar if shell::is_narrow(self) && !self.sidebar_peek => {
                self.motion.overlay_opened(now)
            }
            _ => {}
        }
        if matches!(
            message,
            Message::SelectTab(_)
                | Message::ApplyPreset(_)
                | Message::SelectSettingsSection(_)
                | Message::ToggleCommandPalette
        ) {
            self.profile_menu_open = false;
            self.sidebar_peek = false;
            self.pending_profile_delete = None;
            self.confirm_zone_reset = false;
            self.pending_device_action = None;
        }
        if matches!(
            message,
            Message::RescanHardware
                | Message::RediscoverZones
                | Message::SetConflictWarningHidden(..)
                | Message::ToggleExpandZone(_)
                | Message::CloseRequested(_)
                | Message::WindowClosed(_)
        ) {
            self.pending_device_action = None;
        }
        if self.setup.confirming_removal()
            && matches!(
                message,
                Message::EscapePressed
                    | Message::SelectTab(_)
                    | Message::SelectSettingsSection(_)
                    | Message::JumpSettingsSection(_)
                    | Message::ToggleCommandPalette
                    | Message::CloseRequested(_)
                    | Message::WindowClosed(_)
            )
        {
            self.setup.cancel_removal();
        }
        let leaving_guide = self.setup_guide.is_some()
            && matches!(
                message,
                Message::SelectTab(_)
                    | Message::JumpSettingsSection(_)
                    | Message::OpenAddTileFromPalette
                    | Message::OpenCustomizeFromPalette
                    | Message::ToggleEditTilesMode
                    | Message::ToggleAddTileCatalog
                    | Message::ToggleCustomizeDrawer
            );
        if leaving_guide {
            self.setup_guide = None;
            self.motion.page_changed(now);
        }
        let prev_text_input_focused = self.text_input_focused;
        if let Some(focused) = text_input_focus_transition(&message) {
            self.text_input_focused = focused;
            if !focused {
                self.text_input_click_guard = false;
            }
        }
        let previous_view = (self.tab, self.compact_window, self.theater_rig);
        let task = self.update_inner(message, prev_text_input_focused);
        if self.snapshot.config.settings.design == DesignId::Chapters
            && previous_view != (self.tab, self.compact_window, self.theater_rig)
        {
            self.sync_window_titlebar();
        }
        if self.cooling.testing() && (self.tab != Tab::Fans || self.compact_window || self.theater_rig) {
            self.cooling.test_at(&mut self.snapshot, None);
        }
        self.sync_ui_live_preview();
        self.sync_backdrop();
        self.sync_firefly_assets();
        self.sync_cached_ui_state();
        if leaving_guide && self.tab == Tab::Overview {
            Task::batch([task, scroll_to_top("overview-content")])
        } else {
            task
        }
    }

    fn update_inner(&mut self, message: Message, prev_text_input_focused: bool) -> Task<Message> {
        if launch_flags().preview && preview_blocks(&message) {
            self.show_toast(
                "Open Airglow without --preview to use this action.",
                self.tokens().p.warm,
            );
            return Task::none();
        }
        match message {
            Message::Noop | Message::CancelReview => Task::none(),
            Message::ConfirmReview => {
                let Some(pending) = self.review.take() else {
                    return Task::none();
                };
                if !pending.still_current(self) {
                    self.show_toast(
                        "The selection changed. Nothing was replaced.",
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                // Only this one-shot path bypasses the initial request in update().
                self.update_inner(pending.into_request(), false)
            }
            Message::EngineDisconnected => {
                self.mark_engine_dead("Background hardware engine stopped unexpectedly");
                Task::none()
            }
            Message::DismissCorruptConfigBanner => {
                self.corrupt_config_banner_dismissed = true;
                self.send_engine(EngineCommand::ClearNotice);
                Task::none()
            }
            Message::DismissUpdateError => {
                clear_update_error_state(
                    &mut self.snapshot.update_status,
                    &mut self.snapshot.update_last_error,
                );
                self.send_engine(EngineCommand::DismissUpdateError);
                Task::none()
            }
            Message::DismissUpdateBanner => {
                self.dismissed_update_banner_key =
                    views::update_banner_key(&self.snapshot.update_status);
                Task::none()
            }
            Message::SetConflictWarningHidden(name, hidden) => {
                Arc::make_mut(&mut self.snapshot.config).set_conflict_warning_hidden(&name, hidden);
                if self.send_engine(EngineCommand::SetConflictWarningHidden {
                    name: name.clone(),
                    hidden,
                }) {
                    let msg = if hidden {
                        format!("{name} warning hidden. Settings > General can bring it back.")
                    } else {
                        format!("{name} warning will show again.")
                    };
                    self.show_toast(msg, self.current_accent_hex());
                }
                Task::none()
            }
            Message::QuitApp => self.shutdown_and_exit(),
            Message::AnimTick => {
                let now = self.last_frame_now;
                self.anim_t = now.saturating_duration_since(self.boot_instant).as_secs_f32();
                if self.engine.rx.has_changed().unwrap_or(false) {
                    self.apply_engine_snapshot();
                    if matches!(self.snapshot.update_status, UpdateStatus::Restarting) {
                        return self.shutdown_and_exit();
                    }
                } else if !self.engine_dead && !self.engine.is_alive() {
                    self.mark_engine_dead("Background hardware engine stopped unexpectedly");
                }
                if self.uses_live_accent() && self.live_accent.animating() {
                    let dt = now
                        .saturating_duration_since(self.live_accent_last_step)
                        .as_secs_f32();
                    self.live_accent_last_step = now;
                    self.live_accent.step(dt);
                }
                if self.is_live_preview_active() {
                    let smooth = self.motion.level != motion::MotionLevel::Off;
                    self.stage_smooth.step(now, smooth);
                }
                if !self.titlebar_applied && self.main_window.is_some() {
                    self.sync_window_titlebar();
                }
                Task::none()
            }
            Message::HousekeepingTick => {
                if !self.titlebar_applied && self.main_window.is_some() {
                    self.sync_window_titlebar();
                }
                if self.setup.busy {
                    self.setup.sync_phase();
                }
                if !self.engine_dead && !self.engine.is_alive() {
                    self.mark_engine_dead("Background hardware engine stopped unexpectedly");
                }
                let now = self.last_frame_now;
                if now.saturating_duration_since(self.focus_timer_last_tick) >= Duration::from_secs(1)
                {
                    let secs_elapsed = now
                        .saturating_duration_since(self.focus_timer_last_tick)
                        .as_secs() as u32;
                    self.focus_timer_last_tick = now;
                    self.refresh_clock_if_needed();
                    if self.focus_timer_running {
                        if self.focus_timer_secs <= secs_elapsed {
                            self.focus_timer_secs = 0;
                            self.focus_timer_running = false;
                            self.show_toast("Focus session complete", self.current_accent_hex());
                        } else {
                            self.focus_timer_secs -= secs_elapsed;
                        }
                    }
                }
                if let Some((_, _, at)) = self.toast
                    && now.saturating_duration_since(at).as_secs_f32() >= TOAST_DURATION_SECS
                {
                    self.toast = None;
                }
                if self
                    .window_state_dirty_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(800))
                {
                    self.flush_window_state();
                }
                if self.tray.is_none()
                    && self
                        .tray_retry_at
                        .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(2))
                {
                    self.ensure_tray();
                }
                Task::none()
            }
            Message::EngineUpdated => {
                if !self.titlebar_applied && self.main_window.is_some() {
                    self.sync_window_titlebar();
                }
                self.refresh_clock_if_needed();
                if self.engine.rx.has_changed().unwrap_or(false) {
                    self.apply_engine_snapshot();
                    if matches!(self.snapshot.update_status, UpdateStatus::Restarting) {
                        return self.shutdown_and_exit();
                    }
                } else if !self.engine_dead && !self.engine.is_alive() {
                    self.mark_engine_dead("Background hardware engine stopped unexpectedly");
                }
                Task::none()
            }
            Message::PollBackground(bg) => {
                let mut tasks: Vec<Task<Message>> = Vec::new();
                let mut open_requested = bg.show_requested;
                let mut compact_opened_window = false;

                for ev in bg.power_events {
                    match ev {
                        PowerSessionEvent::Suspend => {
                            let handled = self.engine.suspend_sync(Duration::from_millis(250));
                            // If a sensor request is still in flight, let the
                            // bounded logind delay expire on its own thread.
                            if (handled || !cfg!(target_os = "linux"))
                                && let Ok(ps) = self.bg_handles.power_session.lock()
                                && let Some(mon) = ps.as_ref()
                            {
                                mon.notify_handled();
                            }
                        }
                        PowerSessionEvent::Resume => {
                            self.send_engine(EngineCommand::SystemResume);
                        }
                        PowerSessionEvent::Shutdown => {
                            self.shutting_down = true;
                            self.flush_window_state();
                            let _ = self.engine.send(EngineCommand::SystemShutdown);
                            self.tray = None;
                            if let Ok(mut hk) = self.bg_handles.hotkeys.lock() {
                                *hk = None;
                            }
                            self.engine.shutdown();
                            if let Ok(mut si) = self.bg_handles.single_instance.lock() {
                                *si = None;
                            }
                            if let Ok(ps) = self.bg_handles.power_session.lock()
                                && let Some(mon) = ps.as_ref()
                            {
                                mon.notify_handled();
                            }
                            return iced::exit();
                        }
                    }
                }

                for act in bg.hk_actions {
                    match act {
                        GlobalHotkeyAction::ToggleLights => {
                            let next = !self.snapshot.effective_scene.on;
                            Arc::make_mut(&mut self.snapshot.config).scene.on = next;
                            self.send_engine(EngineCommand::SetPower(next));
                        }
                        GlobalHotkeyAction::CycleProfile => {
                            self.cycle_profile();
                        }
                        GlobalHotkeyAction::OpenWindow => {
                            open_requested = true;
                        }
                    }
                }
                let tray_actions = if !bg.tray_events.is_empty() {
                    self.tray
                        .as_ref()
                        .map(|tray| tray.translate_events(bg.tray_events))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                for action in tray_actions {
                    match action {
                        TrayAction::OpenWindow => {
                            open_requested = true;
                        }
                        TrayAction::ToggleCompactMode => {
                            self.text_input_focused = false;
                            self.text_input_click_guard = false;
                            match decide_main_window_open(
                                self.main_window,
                                &mut self.pending_window,
                                self.last_frame_now,
                            ) {
                                WindowOpenDecision::RestoreExisting(id) => {
                                    tasks.push(self.apply_compact_mode_toggle(Some(id), true));
                                }
                                WindowOpenDecision::WaitForPending => {
                                    // A window is already opening; avoid spawning a second window.
                                    compact_opened_window = true;
                                    open_requested = false;
                                }
                                WindowOpenDecision::OpenNew if !compact_opened_window => {
                                    self.cancel_dashboard_confirmations();
                                    self.compact_window = true;
                                    self.is_fullscreen = false;
                                    self.applied_scale = 1.0;
                                    self.window_size = Size::new(430.0, 404.0);
                                    compact_opened_window = true;
                                    open_requested = false;
                                    tasks.push(self.spawn_main_window(
                                        true,
                                        Size::new(430.0, 404.0),
                                        window::Position::Default,
                                    ));
                                }
                                WindowOpenDecision::OpenNew => {}
                            }
                        }
                        TrayAction::ToggleLights => {
                            let next = !self.snapshot.effective_scene.on;
                            Arc::make_mut(&mut self.snapshot.config).scene.on = next;
                            self.send_engine(EngineCommand::SetPower(next));
                        }
                        TrayAction::ToggleOverviewStageAnimation => {
                            let mut appr = self.snapshot.config.appearance.clone();
                            appr.overview_stage_animated = !appr.overview_stage_animated;
                            self.send_appearance(appr);
                        }
                        TrayAction::SetBrightness(val) => {
                            self.send_engine(EngineCommand::SetBrightness(val));
                        }
                        TrayAction::ApplyPreset(pid) => {
                            self.send_engine(EngineCommand::ApplyPreset(pid));
                        }
                        TrayAction::SelectEffect(eff) => {
                            self.send_engine(EngineCommand::SetEffect(eff));
                        }
                        TrayAction::SelectFanCurve(cid) => {
                            self.send_engine(EngineCommand::SelectFanCurve(cid));
                        }
                        TrayAction::Quit => {
                            return self.shutdown_and_exit();
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                if let Some(nav) = bg.activation.and_then(platform_linux::Activation::navigation) {
                    self.palette_open = false;
                    self.show_shortcuts = false;
                    self.customize_open = false;
                    tasks.push(self.update(nav));
                }
                if open_requested && !compact_opened_window {
                    tasks.push(self.open_or_restore_main_window());
                }
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::InitTray => {
                if self.tray.is_none() && dev_snapshot::requested_path().is_none() {
                    self.ensure_tray();
                }
                Task::none()
            }
            Message::WindowOpened(id) => {
                match decide_window_opened(self.main_window, &mut self.pending_window, id) {
                    WindowOpenedDecision::Accept => {}
                    WindowOpenedDecision::CloseDuplicateAndFocus(existing) => {
                        return Task::batch([
                            window::close(id),
                            window::minimize(existing, false),
                            window::gain_focus(existing),
                        ]);
                    }
                    WindowOpenedDecision::CloseStale => {
                        return window::close(id);
                    }
                }
                self.main_window = Some(id);
                set_tracked_main_window(Some(id));
                let start_min = std::mem::take(&mut self.start_minimized);
                self.window_focused = !start_min;
                self.window_minimized = start_min;
                self.motion.focused = !start_min;
                // Launch reveal: the first page enters like any page change.
                self.motion.window_opened(self.last_frame_now);
                self.titlebar_applied = false;
                self.sync_window_titlebar();
                if let Some(os_dpi) = platform::query_main_window_dpi_scale() {
                    self.os_scale_factor = os_dpi;
                    if !self.compact_window {
                        let prev_scale = self.applied_scale.max(0.5);
                        self.auto_scale = resolve_auto_scale_with_hysteresis_for_dpi(
                            self.approx_physical_width,
                            self.auto_scale,
                            self.os_scale_factor,
                        );
                        let next_scale = self.effective_scale_factor();
                        if (prev_scale - next_scale).abs() > 0.001 {
                            self.applied_scale = next_scale;
                            self.window_size = Size::new(
                                self.window_size.width * prev_scale / next_scale,
                                self.window_size.height * prev_scale / next_scale,
                            );
                        }
                    }
                }
                let is_dev_snapshot = dev_snapshot::requested_path().is_some();
                let init_tray = if self.tray.is_none() && !is_dev_snapshot && !launch_flags().preview {
                    Task::perform(
                        tokio::time::sleep(Duration::from_millis(250)),
                        |_| Message::InitTray,
                    )
                } else {
                    Task::none()
                };
                let dev_snapshot = if is_dev_snapshot {
                    let wait = dev_snapshot::delay();
                    Task::perform(tokio::time::sleep(wait), move |_| Message::DevSnapshotDue(id))
                } else {
                    Task::none()
                };
                let opened = if start_min {
                    if self.start_fullscreen && !self.compact_window {
                        self.start_fullscreen = false;
                        self.is_fullscreen = true;
                        Task::batch([
                            window::set_mode(id, window::Mode::Fullscreen),
                            window::minimize(id, true),
                        ])
                    } else if self.start_maximized && !self.compact_window {
                        self.start_maximized = false;
                        self.is_maximized = true;
                        window::minimize(id, true)
                    } else {
                        if !self.compact_window {
                            self.is_maximized = false;
                        }
                        window::minimize(id, true)
                    }
                } else if self.start_fullscreen && !self.compact_window {
                    self.start_fullscreen = false;
                    self.is_fullscreen = true;
                    Task::batch([
                        window::set_mode(id, window::Mode::Fullscreen),
                        window::gain_focus(id),
                    ])
                } else if self.start_maximized && !self.compact_window {
                    self.start_maximized = false;
                    self.is_maximized = true;
                    Task::batch([window::maximize(id, true), window::gain_focus(id)])
                } else {
                    if !self.compact_window {
                        self.is_maximized = false;
                    }
                    window::gain_focus(id)
                };
                Task::batch([opened, init_tray, dev_snapshot])
            }
            Message::ToggleSidebar => {
                self.profile_menu_open = false;
                if shell::is_narrow(self) {
                    self.sidebar_peek = !self.sidebar_peek;
                } else {
                    self.sidebar_peek = false;
                    let mut appr = self.snapshot.config.appearance.clone();
                    appr.sidebar_collapsed = !appr.sidebar_collapsed;
                    self.send_appearance(appr);
                }
                Task::none()
            }
            Message::ToggleProfileMenu => {
                self.profile_menu_open = !self.profile_menu_open;
                Task::none()
            }
            Message::CloseProfileMenu => {
                self.profile_menu_open = false;
                Task::none()
            }
            Message::MotionTick => Task::none(),
            Message::WindowFocusChanged(focused) => {
                self.window_focused = focused;
                if let Some(st) = platform::query_main_window_state() {
                    self.window_minimized = st.minimized;
                    if !self.compact_window
                        && !self.is_fullscreen
                        && !st.minimized
                        && self.is_maximized != st.maximized
                    {
                        self.is_maximized = st.maximized;
                        self.window_state_dirty_at = Some(Instant::now());
                    }
                } else if focused {
                    self.window_minimized = false;
                }
                self.motion.focused = focused && !self.window_minimized;
                if self.motion.focused {
                    self.anim_t = self.boot_instant.elapsed().as_secs_f32();
                    self.live_accent_last_step = Instant::now();
                    if self.engine.rx.has_changed().unwrap_or(false) {
                        self.apply_engine_snapshot();
                    }
                }
                Task::none()
            }
            Message::FocusTab(shift) => {
                let step = if shift {
                    operation::focus_previous()
                } else {
                    operation::focus_next()
                };
                step.chain(check_any_text_input_focused_task())
            }
            Message::TextInputClicked => {
                self.text_input_focused = true;
                self.text_input_click_guard = true;
                Task::none()
            }
            Message::TextInputKeyboardFocused => {
                self.text_input_focused = true;
                Task::none()
            }
            Message::TextInputFocusRecheck => check_any_text_input_focused_task(),
            Message::TextInputFocusSynced(focused) => {
                self.text_input_focused = focused;
                if !focused {
                    self.text_input_click_guard = false;
                }
                Task::none()
            }
            Message::WindowPointerPressed => {
                if self.text_input_click_guard {
                    self.text_input_click_guard = false;
                } else {
                    self.text_input_focused = false;
                }
                Task::none()
            }
            Message::SetMotion(pref) => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.motion = pref;
                self.motion.set_pref(pref);
                self.send_appearance(appr);
                Task::none()
            }
            Message::AccentTick => {
                let now = self.last_frame_now;
                let dt = now.duration_since(self.live_accent_last_step).as_secs_f32();
                self.live_accent_last_step = now;
                self.live_accent.step(dt);
                Task::none()
            }
            Message::DevSnapshotDue(id) => window::screenshot(id).map(Message::DevSnapshotTaken),
            Message::DevSnapshotTaken(shot) => {
                if let Some(path) = dev_snapshot::requested_path()
                    && let Err(e) = dev_snapshot::write_bmp(&path, &shot)
                {
                    eprintln!("dev snapshot failed: {e}");
                }
                self.tray = None;
                iced::exit()
            }
            Message::WindowClosed(id) => {
                if self.clear_closed_main_window_state(id) {
                    self.report = None;
                    channel_ui::close(self);
                    self.start_maximized = self.is_maximized;
                }
                Task::none()
            }
            Message::WindowResized(id, size) => {
                if self.main_window == Some(id)
                    || self.pending_window.is_some_and(|(pid, _)| pid == id)
                    || (self.main_window.is_none() && self.pending_window.is_none())
                {
                    let win_state = platform::query_main_window_state();
                    if let Some(st) = win_state {
                        self.window_minimized = st.minimized;
                        self.motion.focused = self.window_focused && !self.window_minimized;
                        if !self.compact_window
                            && !self.is_fullscreen
                            && !st.minimized
                            && self.is_maximized != st.maximized
                        {
                            self.is_maximized = st.maximized;
                            self.window_state_dirty_at = Some(Instant::now());
                        }
                    }
                    if self.window_minimized || size.width < 200.0 || size.height < 150.0 {
                        return Task::none();
                    }
                    if self.compact_window {
                        self.window_size = size;
                        self.applied_scale = 1.0;
                    } else {
                        let (os_logical_w, next_auto, next_applied, next_size, saved_size) =
                            compute_resized_window_state(
                                size,
                                self.applied_scale,
                                self.auto_scale,
                                self.os_scale_factor,
                                self.snapshot.config.appearance.ui_scale_pct,
                                platform::query_main_window_client_pixels(),
                            );
                        self.approx_physical_width = os_logical_w;
                        self.auto_scale = next_auto;
                        self.applied_scale = next_applied;
                        self.window_size = next_size;
                        if !self.is_fullscreen && !self.is_maximized {
                            self.saved_window_size_phys = Some(saved_size);
                            self.window_state_dirty_at = Some(Instant::now());
                        }
                    }
                }
                Task::none()
            }
            Message::WindowRescaled(id, os_dpi) => {
                if (self.main_window == Some(id)
                    || self.pending_window.is_some_and(|(pid, _)| pid == id)
                    || (self.main_window.is_none() && self.pending_window.is_none()))
                    && os_dpi.is_finite()
                    && os_dpi >= 0.5
                {
                    self.os_scale_factor = os_dpi.clamp(0.5, 4.0);
                    if !self.compact_window {
                        let (next_auto, next_applied, next_size) = compute_rescaled_window_state(
                            self.window_size,
                            self.approx_physical_width,
                            self.applied_scale,
                            self.auto_scale,
                            self.os_scale_factor,
                            self.snapshot.config.appearance.ui_scale_pct,
                        );
                        self.auto_scale = next_auto;
                        self.applied_scale = next_applied;
                        self.window_size = next_size;
                    }
                }
                Task::none()
            }
            Message::WindowMoved(id) => {
                if self.main_window != Some(id)
                    && !self.pending_window.is_some_and(|(pid, _)| pid == id)
                {
                    return Task::none();
                }
                if let Some(st) = platform::query_main_window_state() {
                    self.window_minimized = st.minimized;
                    self.motion.focused = self.window_focused && !self.window_minimized;
                    if !self.compact_window
                        && !self.is_fullscreen
                        && !st.minimized
                        && self.is_maximized != st.maximized
                    {
                        self.is_maximized = st.maximized;
                    }
                }
                // The position itself waits in PENDING_WINDOW_POS until the debounced flush, which
                // also re-opens the gate so the next move sends one more message.
                self.window_state_dirty_at = Some(Instant::now());
                Task::none()
            }
            Message::CloseRequested(id) => {
                let is_tracked_main = self.main_window == Some(id)
                    || self.pending_window.is_some_and(|(pid, _)| pid == id);
                if !is_tracked_main
                    && (self.main_window.is_some() || self.pending_window.is_some())
                {
                    return window::close(id);
                }
                self.report = None;
                channel_ui::close(self);
                self.flush_window_state();
                self.start_maximized = self.is_maximized;
                if self.snapshot.config.settings.minimize_to_tray_on_close && !launch_flags().preview {
                    if !self
                        .tray
                        .as_ref()
                        .is_some_and(|t| t.is_verified_in_shell())
                    {
                        self.tray = None;
                        self.ensure_tray();
                    }
                    if self
                        .tray
                        .as_ref()
                        .is_some_and(|t| t.is_verified_in_shell())
                    {
                        let _ = self.clear_closed_main_window_state(id);
                        return window::close(id);
                    }
                }
                let _ = self.clear_closed_main_window_state(id);
                self.shutdown_and_exit()
            }
            Message::ToggleFullscreen => {
                let next_fullscreen = !self.is_fullscreen;
                let mut tasks =
                    self.exit_compact_to_full_window(self.main_window, next_fullscreen);
                self.is_fullscreen = next_fullscreen;
                self.show_toast(
                    if self.is_fullscreen {
                        "Fullscreen mode (F11 to exit)"
                    } else {
                        "Windowed mode"
                    },
                    self.current_accent_hex(),
                );
                if let Some(id) = self.main_window {
                    let mode = if self.is_fullscreen {
                        window::Mode::Fullscreen
                    } else {
                        window::Mode::Windowed
                    };
                    tasks.push(window::set_mode(id, mode));
                }
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::ToggleTheaterRig => {
                self.cancel_dashboard_confirmations();
                let tasks =
                    self.exit_compact_to_full_window(self.main_window, self.is_fullscreen);
                self.theater_rig = !self.theater_rig;
                self.palette_open = false;
                self.show_toast(
                    if self.theater_rig {
                        "Theater Rig Mode (Shift+F11 or Esc to exit)"
                    } else {
                        "Returned to Dashboard"
                    },
                    self.current_accent_hex(),
                );
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::SetFullscreenFillWidth(fill) => {
                Arc::make_mut(&mut self.snapshot.config).fullscreen_fill_width = fill;
                if self.send_engine(EngineCommand::SetFullscreenFillWidth(fill)) {
                    self.show_toast(
                        if fill {
                            "Fullscreen edge-to-edge layout enabled"
                        } else {
                            "Centered 2400px max-width layout enabled"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::SetUiScalePct(pct) => {
                let prev_scale = self.applied_scale.max(0.5);
                let normalized_pct = if pct == 0 { 0 } else { pct.clamp(85, 150) };
                Arc::make_mut(&mut self.snapshot.config)
                    .appearance
                    .ui_scale_pct = normalized_pct;
                let sent = self.send_engine(EngineCommand::SetUiScalePct(normalized_pct));
                if normalized_pct == 0 {
                    self.auto_scale = resolve_auto_scale_with_hysteresis_for_dpi(
                        self.approx_physical_width,
                        self.auto_scale,
                        self.os_scale_factor,
                    );
                }
                let next_scale = self.effective_scale_factor();
                self.applied_scale = next_scale;
                if !self.compact_window && (prev_scale - next_scale).abs() > 0.001 {
                    self.window_size = Size::new(
                        self.window_size.width * prev_scale / next_scale,
                        self.window_size.height * prev_scale / next_scale,
                    );
                }
                if sent {
                    let toast_lbl = if normalized_pct == 0 {
                        format!("UI Scale: Auto ({:.0}%)", next_scale * 100.0)
                    } else {
                        format!("UI Scale: {normalized_pct}%")
                    };
                    self.show_toast(toast_lbl, self.current_accent_hex());
                }
                Task::none()
            }
            Message::CycleUiScale => {
                let next = match self.snapshot.config.appearance.ui_scale_pct {
                    0 => 100,
                    100 => 125,
                    _ => 0,
                };
                self.update(Message::SetUiScalePct(next))
            }
            Message::StepUiScale(dir) => {
                if dir == 0 {
                    return self.update(Message::SetUiScalePct(0));
                }
                let cur_pct = if self.snapshot.config.appearance.ui_scale_pct == 0 {
                    (self.effective_scale_factor() * 100.0).round() as u16
                } else {
                    self.snapshot.config.appearance.ui_scale_pct
                };
                const STEPS: &[u16] = &[85, 90, 100, 110, 115, 125, 140, 150];
                let next_pct = if dir > 0 {
                    STEPS.iter().copied().find(|&s| s > cur_pct).unwrap_or(150)
                } else {
                    STEPS.iter().copied().rev().find(|&s| s < cur_pct).unwrap_or(85)
                };
                self.update(Message::SetUiScalePct(next_pct))
            }

            // Overview Tile Workshop & Workspaces
            Message::ToggleEditTilesMode => {
                self.tab = Tab::Overview;
                let nav_task = self.exit_overlay_modes_for_nav();
                self.edit_tiles_mode = !self.edit_tiles_mode;
                if !self.edit_tiles_mode {
                    self.add_tile_open = false;
                    self.workspace_create_open = false;
                    self.workspace_rename_open = false;
                }
                nav_task
            }
            Message::ToggleAddTileCatalog => {
                self.add_tile_open = !self.add_tile_open;
                if self.add_tile_open {
                    self.tab = Tab::Overview;
                    return self.exit_overlay_modes_for_nav();
                }
                Task::none()
            }
            Message::OpenAddTileFromPalette => {
                self.tab = Tab::Overview;
                let nav_task = self.exit_overlay_modes_for_nav();
                self.send_engine(EngineCommand::SetStudioPreviewActive(false));
                self.edit_tiles_mode = true;
                self.add_tile_open = true;
                nav_task
            }
            Message::SetAddTileTab(tab) => {
                self.add_tile_tab = tab;
                Task::none()
            }
            Message::SensorSearchChanged(q) => {
                self.sensor_search_query = q;
                self.sensor_page = 0;
                scroll_to_top(sensor_browser::LIST_ID)
            }
            Message::SensorPage(page) => {
                self.sensor_page = page;
                scroll_to_top(sensor_browser::LIST_ID)
            }
            Message::AddOverviewTile(kind) => {
                if self.tab == Tab::Devices
                    && self.snapshot.config.active_workspace().shows(&kind)
                {
                    self.show_toast(
                        "Already pinned to this workspace",
                        self.current_accent_hex(),
                    );
                    return Task::none();
                }
                if !self.snapshot.config.active_workspace().can_add_tile() {
                    self.show_toast(
                        airglow_core::config::OverviewWorkspace::tile_limit_message(),
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                let label = kind.label().to_string();
                if self.send_engine(EngineCommand::AddOverviewTile(kind.clone())) {
                    Arc::make_mut(&mut self.snapshot.config).add_overview_tile(kind);
                    self.show_toast(format!("Pinned \"{label}\" tile"), self.current_accent_hex());
                }
                Task::none()
            }
            Message::RemoveOverviewTile(id) => {
                Arc::make_mut(&mut self.snapshot.config).remove_overview_tile(&id);
                if self.send_engine(EngineCommand::RemoveOverviewTile(id)) {
                    self.show_toast("Removed tile from workspace", self.current_accent_hex());
                }
                Task::none()
            }
            Message::MoveOverviewTile(id, delta) => {
                Arc::make_mut(&mut self.snapshot.config).move_overview_tile(&id, delta);
                self.send_engine(EngineCommand::MoveOverviewTile { id, delta });
                Task::none()
            }
            Message::ReorderOverviewTile(id, to_index) => {
                if Arc::make_mut(&mut self.snapshot.config).reorder_overview_tile_to(&id, to_index)
                {
                    self.send_engine(EngineCommand::ReorderOverviewTile { id, to_index });
                }
                Task::none()
            }
            Message::ResizeOverviewTile(id, span, rows) => {
                if Arc::make_mut(&mut self.snapshot.config).resize_overview_tile(&id, span, rows) {
                    self.send_engine(EngineCommand::ResizeOverviewTile { id, span, rows });
                }
                Task::none()
            }
            Message::CycleOverviewTileSpan(id) => {
                let span = Arc::make_mut(&mut self.snapshot.config).cycle_overview_tile_span(&id);
                if self.send_engine(EngineCommand::CycleOverviewTileSpan(id))
                    && let Some(span) = span
                {
                    self.show_toast(format!("Tile width: {span}×"), self.current_accent_hex());
                }
                Task::none()
            }
            Message::ToggleOverviewTileTall(id) => {
                let tall = Arc::make_mut(&mut self.snapshot.config).toggle_overview_tile_tall(&id);
                if self.send_engine(EngineCommand::ToggleOverviewTileTall(id))
                    && let Some(tall) = tall
                {
                    self.show_toast(
                        if tall {
                            "Tile height: Tall"
                        } else {
                            "Tile height: Standard"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::CycleOverviewTileStyle(id) => {
                let style =
                    Arc::make_mut(&mut self.snapshot.config).cycle_overview_tile_style(&id);
                if self.send_engine(EngineCommand::CycleOverviewTileStyle(id))
                    && let Some(style) = style
                {
                    self.show_toast(
                        format!("Tile style: {}", style.label()),
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::ResetActiveWorkspace => {
                Arc::make_mut(&mut self.snapshot.config).reset_active_workspace();
                if self.send_engine(EngineCommand::ResetActiveWorkspace) {
                    self.show_toast("Workspace layout reset to default", self.current_accent_hex());
                }
                Task::none()
            }
            Message::ToggleWorkspacesBar => {
                self.workspaces_bar_open = !self.workspaces_bar_open;
                if !self.workspaces_bar_open {
                    self.workspace_create_open = false;
                    self.workspace_rename_open = false;
                }
                Task::none()
            }
            Message::SwitchWorkspace(id) => {
                Arc::make_mut(&mut self.snapshot.config).switch_workspace(&id);
                self.workspace_rename_open = false;
                self.send_engine(EngineCommand::SwitchWorkspace(id));
                Task::none()
            }
            Message::ToggleWorkspaceCreate => {
                if !self.workspace_create_open && !self.snapshot.config.can_create_workspace() {
                    self.show_toast(
                        airglow_core::config::AppConfig::workspace_limit_message(),
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                self.workspace_create_open = !self.workspace_create_open;
                if self.workspace_create_open {
                    self.workspace_rename_open = false;
                    self.workspace_name_draft.clear();
                    self.workspace_template_draft = None;
                }
                Task::none()
            }
            Message::WorkspaceNameDraftChanged(s) => {
                self.workspace_name_draft = s;
                Task::none()
            }
            Message::WorkspaceTemplateSelected(tpl) => {
                self.workspace_template_draft = tpl;
                Task::none()
            }
            Message::CreateWorkspace => {
                if !self.snapshot.config.can_create_workspace() {
                    self.show_toast(
                        airglow_core::config::AppConfig::workspace_limit_message(),
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                let raw = self.workspace_name_draft.trim();
                let name = if raw.is_empty() {
                    match self.workspace_template_draft.as_deref() {
                        Some("gaming") => "Gaming".to_string(),
                        Some("quiet-studio") => "Quiet Studio".to_string(),
                        Some("thermal-lab") => "Thermal Lab".to_string(),
                        Some("chapters-cooling") => "Cooling".to_string(),
                        _ => format!(
                            "Workspace {}",
                            self.snapshot.config.overview_workspaces.len() + 1
                        ),
                    }
                } else {
                    raw.to_string()
                };
                let tpl = self.workspace_template_draft.clone();
                if self.send_engine(EngineCommand::CreateWorkspace {
                    name: name.clone(),
                    template_id: tpl.clone(),
                }) {
                    Arc::make_mut(&mut self.snapshot.config)
                        .create_workspace(&name, tpl.as_deref());
                    self.workspace_create_open = false;
                    self.workspace_name_draft.clear();
                    self.show_toast(format!("Created workspace \"{name}\""), self.current_accent_hex());
                }
                Task::none()
            }
            Message::ToggleWorkspaceRename => {
                self.workspace_rename_open = !self.workspace_rename_open;
                if self.workspace_rename_open {
                    self.workspace_create_open = false;
                    self.workspace_rename_draft =
                        self.snapshot.config.active_workspace().name.clone();
                }
                Task::none()
            }
            Message::WorkspaceRenameDraftChanged(s) => {
                self.workspace_rename_draft = s;
                Task::none()
            }
            Message::ConfirmWorkspaceRename => {
                let name = self.workspace_rename_draft.trim().to_string();
                let id = self.snapshot.config.active_workspace_id.clone();
                if !name.is_empty() {
                    Arc::make_mut(&mut self.snapshot.config).rename_workspace(&id, &name);
                    if self.send_engine(EngineCommand::RenameWorkspace {
                        id,
                        name: name.clone(),
                    }) {
                        self.show_toast(
                            format!("Renamed workspace to \"{name}\""),
                            self.current_accent_hex(),
                        );
                    }
                }
                self.workspace_rename_open = false;
                Task::none()
            }
            Message::DeleteWorkspace(id) => {
                self.workspace_rename_open = false;
                self.workspace_create_open = false;
                self.workspace_rename_draft.clear();
                self.text_input_focused = false;
                self.text_input_click_guard = false;
                if self.snapshot.config.overview_workspaces.len() > 1 {
                    Arc::make_mut(&mut self.snapshot.config).delete_workspace(&id);
                    if self.send_engine(EngineCommand::DeleteWorkspace(id)) {
                        self.show_toast("Workspace deleted", self.current_accent_hex());
                    }
                }
                Task::none()
            }

            // Desk Display Focus Timer
            Message::ToggleFocusTimer => {
                self.focus_timer_running = !self.focus_timer_running;
                if self.focus_timer_running && self.focus_timer_secs == 0 {
                    self.focus_timer_secs = 25 * 60;
                }
                self.focus_timer_last_tick = Instant::now();
                Task::none()
            }
            Message::ResetFocusTimer => {
                self.focus_timer_running = false;
                self.focus_timer_secs = 25 * 60;
                self.focus_timer_last_tick = Instant::now();
                Task::none()
            }
            Message::SetFocusTimerMins(mins) => {
                self.focus_timer_secs = (mins as u32) * 60;
                self.focus_timer_running = true;
                self.focus_timer_last_tick = Instant::now();
                Task::none()
            }
            Message::OpenSetupGuide(goal) => {
                let nav = self.update(Message::SelectTab(Tab::Overview));
                self.edit_tiles_mode = false;
                self.add_tile_open = false;
                self.workspace_create_open = false;
                self.workspace_rename_open = false;
                self.workspaces_bar_open = false;
                self.customize_open = false;
                self.setup_guide = Some(goal);
                self.motion.page_changed(self.last_frame_now);
                Task::batch([nav, scroll_to_top("overview-content")])
            }
            Message::ChooseSetupGoal(goal) => {
                if self.tab == Tab::Overview && self.setup_guide.is_some() {
                    self.setup_guide = Some(goal);
                }
                Task::none()
            }
            Message::CycleSetupGoal(forward) => {
                if let Some(goal) = self.active_guide_goal() {
                    self.setup_guide = Some(goal.cycle(forward));
                }
                Task::none()
            }
            Message::OpenFanChannel(index) => {
                let nav = self.update(Message::SelectTab(Tab::Fans));
                if self.tab != Tab::Fans || !self.tokens().chapters()
                    || index >= self.snapshot.fan_rpms.len().min(3)
                {
                    return nav;
                }
                self.cooling.channel = Some(index);
                let reveal = iced::advanced::widget::operate(chapters::channel::Reveal::default());
                Task::batch([nav, reveal.discard()])
            }
            Message::SelectTab(tab) => {
                self.cooling.channel = None;
                self.tab = tab;
                if tab == Tab::Lighting {
                    self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
                }
                let nav_task = self.exit_overlay_modes_for_nav();
                self.send_engine(EngineCommand::SetStudioPreviewActive(tab == Tab::Studio));
                // Debounce window_state persistence (flushed on HousekeepingTick / close) instead
                // of querying Win32 monitor/window geometry synchronously on every tab switch.
                self.window_state_dirty_at = Some(self.last_frame_now);
                nav_task
            }
            Message::SetPulseSpan(span) => {
                self.pulse_span = span;
                let mut appr = self.snapshot.config.appearance.clone();
                appr.pulse_window_mins = span.mins();
                self.send_appearance(appr);
                Task::none()
            }
            Message::ClearNotice => {
                self.send_engine(EngineCommand::ClearNotice);
                Task::none()
            }
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }
            Message::ReviewDeviceAction(action) => {
                self.pending_device_action = action.filter(|a| a.available(&self.snapshot));
                Task::none()
            }

            // Command Palette & Overlays
            Message::ToggleCommandPalette => {
                self.palette_open = !self.palette_open;
                if self.palette_open {
                    self.show_shortcuts = false;
                }
                self.palette_query.clear();
                self.palette_selected = 0;
                self.palette_scroll_y = 0.0;
                if self.palette_open {
                    operation::focus(iced::widget::Id::new(PALETTE_INPUT_ID))
                } else {
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    Task::none()
                }
            }
            Message::CloseCommandPalette => {
                self.palette_open = false;
                self.palette_query.clear();
                self.palette_selected = 0;
                self.palette_scroll_y = 0.0;
                Task::none()
            }
            Message::ToggleShortcuts => {
                self.show_shortcuts = !self.show_shortcuts;
                if self.show_shortcuts {
                    self.palette_open = false;
                }
                Task::none()
            }
            Message::ShortcutQuestionKey => {
                if !self.palette_open && !self.text_input_focused {
                    self.show_shortcuts = !self.show_shortcuts;
                }
                Task::none()
            }
            Message::EscapePressed => {
                if self.profile_menu_open {
                    self.profile_menu_open = false;
                } else if self.sidebar_peek {
                    self.sidebar_peek = false;
                } else if self.palette_open {
                    self.palette_open = false;
                    self.palette_query.clear();
                    self.palette_selected = 0;
                    self.palette_scroll_y = 0.0;
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                } else if self.show_shortcuts {
                    self.show_shortcuts = false;
                } else if self.theater_rig {
                    self.theater_rig = false;
                } else if self.add_tile_open {
                    self.add_tile_open = false;
                } else if self.workspace_create_open || self.workspace_rename_open {
                    self.workspace_create_open = false;
                    self.workspace_rename_open = false;
                } else if self.customize_open {
                    self.customize_open = false;
                } else if self.edit_tiles_mode {
                    self.edit_tiles_mode = false;
                } else if self.workspaces_bar_open {
                    self.workspaces_bar_open = false;
                } else if self.pending_device_action.is_some() {
                    self.pending_device_action = None;
                } else if self.pending_profile_delete.is_some() {
                    self.pending_profile_delete = None;
                } else if self.confirm_zone_reset {
                    self.confirm_zone_reset = false;
                } else if self.tab == Tab::Devices && self.usb_draft.is_some() {
                    self.usb_draft = None;
                } else if self.tab == Tab::Devices && self.channel_setup.is_some() {
                    return channel_ui::update(self, channel_ui::Action::Back);
                } else if self.tab == Tab::Devices && self.report.is_some() {
                    return report_ui::update(self, report_ui::Action::Back);
                } else if self.setup_guide.is_some() {
                    return self.update(Message::SelectTab(Tab::Overview));
                } else if prev_text_input_focused {
                    return unfocus_all_widgets_task();
                }
                Task::none()
            }
            Message::DigitTabShortcut(tab) | Message::CtrlTabShortcut(tab) => {
                if allow_tab_shortcut(
                    self.palette_open,
                    self.compact_window,
                    self.show_shortcuts,
                    self.text_input_focused,
                ) {
                    return self.update(Message::SelectTab(tab));
                }
                Task::none()
            }
            Message::ToggleCompactMode => {
                let task = self.apply_compact_mode_toggle(self.main_window, false);
                self.show_toast(
                    if self.compact_window {
                        "Compact Mini-Mode (Ctrl+M to expand)"
                    } else {
                        "Expanded full window"
                    },
                    self.current_accent_hex(),
                );
                task
            }
            Message::PaletteQueryChanged(q) => {
                self.palette_query = q;
                self.palette_selected = 0;
                self.palette_scroll_y = 0.0;
                operation::scroll_to(
                    iced::widget::Id::new(PALETTE_SCROLL_ID),
                    operation::AbsoluteOffset {
                        x: 0.0,
                        y: 0.0,
                    },
                )
            }
            Message::PaletteMoveSelection(delta) => {
                if !self.palette_open {
                    return Task::none();
                }
                let len = filtered_palette_items(self).len();
                if len > 0 {
                    let cur = self.palette_selected.min(len - 1) as i32;
                    self.palette_selected = (cur + delta).rem_euclid(len as i32) as usize;
                    let next_y = palette_scroll_into_view(
                        self.palette_scroll_y,
                        self.palette_selected,
                        len,
                        self.window_size.height,
                        self.compact_window,
                    );
                    self.palette_scroll_y = next_y;
                    return operation::scroll_to(
                        iced::widget::Id::new(PALETTE_SCROLL_ID),
                        operation::AbsoluteOffset {
                            x: 0.0,
                            y: next_y,
                        },
                    );
                }
                Task::none()
            }
            Message::PaletteExecuteIfOpen => {
                if self.palette_open {
                    self.update(Message::PaletteExecuteSelected)
                } else if let Some(goal) = self.active_guide_goal() {
                    self.update(guide::primary_action(self, goal))
                } else {
                    Task::none()
                }
            }
            Message::PaletteExecuteSelected => {
                let items = filtered_palette_items(self);
                if let Some(item) = items.get(self.palette_selected).or_else(|| items.first()) {
                    let msg = item.message.clone();
                    self.palette_open = false;
                    self.palette_query.clear();
                    self.palette_selected = 0;
                    return self.update(msg);
                }
                self.palette_open = false;
                Task::none()
            }
            Message::PaletteExecuteIndex(idx) => {
                let items = filtered_palette_items(self);
                if let Some(item) = items.get(idx) {
                    let msg = item.message.clone();
                    self.palette_open = false;
                    self.palette_query.clear();
                    self.palette_selected = 0;
                    return self.update(msg);
                }
                self.palette_open = false;
                Task::none()
            }
            Message::ToggleCustomizeDrawer => {
                self.customize_open = !self.customize_open;
                Task::none()
            }
            Message::OpenCustomizeFromPalette => {
                self.tab = Tab::Overview;
                let nav_task = self.exit_overlay_modes_for_nav();
                self.send_engine(EngineCommand::SetStudioPreviewActive(false));
                self.customize_open = !self.customize_open;
                nav_task
            }
            Message::ToggleActivityStrip => {
                self.activity_open = !self.activity_open;
                Task::none()
            }

            // Sleep Timer
            Message::CycleSleepTimer => {
                let next = match self.snapshot.sleep_timer_remaining_s {
                    None => Some(15u16),
                    Some(rem) if rem <= 20 * 60 => Some(30),
                    Some(rem) if rem <= 45 * 60 => Some(60),
                    Some(_) => None,
                };
                match next {
                    Some(mins) => self.update(Message::StartSleepTimer(mins)),
                    None => self.update(Message::CancelSleepTimer),
                }
            }
            Message::StartSleepTimer(mins) => {
                if self.send_engine(EngineCommand::StartSleepTimer(mins)) {
                    self.show_toast(format!("Sleep timer: {mins} min"), 0xd1b9f0);
                }
                Task::none()
            }
            Message::CancelSleepTimer => {
                if self.send_engine(EngineCommand::CancelSleepTimer) {
                    self.show_toast("Sleep timer cancelled", self.current_accent_hex());
                }
                Task::none()
            }

            // Appearance & Customisation
            Message::SetAccentOverride(opt) => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.accent_override = opt;
                let sent = self.send_appearance(appr);
                self.accent_hex_draft = format_hex_rgb(opt.unwrap_or_else(|| {
                    theme::hex_to_rgb_arr(snapshot_design_palette_brass(&self.snapshot))
                }));
                if sent {
                    let label = match opt {
                        Some(rgb) => ACCENT_SWATCHES
                            .iter()
                            .find(|(_, c)| *c == rgb)
                            .map(|(n, _)| format!("Accent: {n}"))
                            .unwrap_or_else(|| format!("Custom accent {}", format_hex_rgb(rgb))),
                        None => "Accent reset to theme default".to_string(),
                    };
                    let toast_accent = opt
                        .map(theme::rgb_arr_to_hex)
                        .unwrap_or_else(|| self.current_accent_hex());
                    self.show_toast(label, toast_accent);
                }
                self.sync_window_titlebar();
                Task::none()
            }
            Message::AccentHexDraftChanged(s) => {
                self.accent_hex_draft = s.clone();
                let trimmed = s.trim().trim_start_matches('#');
                if trimmed.len() == 6
                    && let Some(rgb) = parse_hex_rgb(&s)
                {
                    let mut appr = self.snapshot.config.appearance.clone();
                    appr.accent_override = Some(rgb);
                    self.send_appearance(appr);
                    self.sync_window_titlebar();
                }
                Task::none()
            }
            Message::ApplyAccentHex => {
                if let Some(rgb) = parse_hex_rgb(&self.accent_hex_draft) {
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    return self.update(Message::SetAccentOverride(Some(rgb)));
                }
                self.show_toast("Enter a valid #RRGGBB hex colour", 0xf2b94b);
                Task::none()
            }
            Message::SetRigStyle(style) => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.rig_style = style;
                if self.send_appearance(appr) {
                    self.show_toast(
                        format!("Rig style: {}", style.label()),
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::SetUiFpsCap(fps) => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.ui_fps_cap = fps;
                if self.send_appearance(appr) {
                    let mode = match fps {
                        15 => "Eco (15 FPS)",
                        60 => "Smooth (60 FPS)",
                        _ => "Balanced (30 FPS)",
                    };
                    self.show_toast(format!("GPU Power Mode: {mode}"), 0xa5dece);
                }
                Task::none()
            }
            Message::ToggleAirflowLines => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.airflow_lines = !appr.airflow_lines;
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleSpinningFans => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.spinning_fans = !appr.spinning_fans;
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleAmbientBloom => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.ambient_bloom = !appr.ambient_bloom;
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleFireflyParticles => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.firefly_particles = !appr.firefly_particles;
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleOverviewStageAnimation => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.overview_stage_animated = !appr.overview_stage_animated;
                let on = appr.overview_stage_animated;
                if self.send_appearance(appr) {
                    self.show_toast(
                        if on {
                            "Lighting canvas animation: On"
                        } else {
                            "Lighting canvas animation: Off"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::ToggleChaptersDark => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.chapters_dark = !appr.chapters_dark;
                let old_default = snapshot_design_palette_brass(&self.snapshot);
                self.send_appearance(appr);
                if parse_hex_rgb(&self.accent_hex_draft) == Some(theme::hex_to_rgb_arr(old_default))
                    && self.snapshot.config.appearance.accent_override.is_none()
                {
                    self.accent_hex_draft = format_hex_rgb(theme::hex_to_rgb_arr(
                        snapshot_design_palette_brass(&self.snapshot),
                    ));
                }
                self.sync_window_titlebar();
                Task::none()
            }
            Message::ToggleCompactDensity => {
                let mut appr = self.snapshot.config.appearance.clone();
                appr.compact_density = !appr.compact_density;
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleOverviewTile(key) => {
                let mut appr = self.snapshot.config.appearance.clone();
                if let Some(pos) = appr.hidden_overview_tiles.iter().position(|k| k == &key) {
                    appr.hidden_overview_tiles.remove(pos);
                } else {
                    appr.hidden_overview_tiles.push(key);
                }
                self.send_appearance(appr);
                Task::none()
            }
            Message::ToggleHeaderPin(key) => {
                let mut appr = self.snapshot.config.appearance.clone();
                if let Some(pos) = appr.header_pins.iter().position(|k| k == &key) {
                    if appr.header_pins.len() > 1 {
                        appr.header_pins.remove(pos);
                    }
                } else {
                    appr.header_pins.push(key);
                }
                self.send_appearance(appr);
                Task::none()
            }
            Message::LookNameDraftChanged(s) => {
                self.look_name_draft = s;
                Task::none()
            }
            Message::SaveLook => {
                let name = self.look_name_draft.trim().to_string();
                if !name.is_empty() {
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    if self.send_engine(EngineCommand::SaveLook(name.clone())) {
                        self.look_name_draft.clear();
                        self.show_toast(format!("Saved look \"{name}\""), self.current_accent_hex());
                    }
                }
                Task::none()
            }
            Message::ApplyLook(id) => {
                let look = self
                    .snapshot
                    .config
                    .saved_looks
                    .iter()
                    .find(|l| l.id == id)
                    .cloned();
                if self.send_engine(EngineCommand::ApplyLook(id))
                    && let Some(look) = look
                {
                    let cfg = Arc::make_mut(&mut self.snapshot.config);
                    let palette = look.design.palette_for(look.chapters_dark);
                    cfg.settings.design = look.design;
                    cfg.appearance.accent_override = look.accent_override;
                    cfg.appearance.rig_style = look.rig_style;
                    if look.design == DesignId::Chapters {
                        cfg.appearance.chapters_dark = look.chapters_dark;
                    }
                    self.accent_hex_draft = format_hex_rgb(
                        look.accent_override
                            .unwrap_or_else(|| theme::hex_to_rgb_arr(palette.brass)),
                    );
                    if self.uses_live_accent() {
                        self.live_accent.retarget(
                            self.snapshot.effective_scene.as_ref(),
                            palette.brass,
                            true,
                        );
                    }
                    self.sync_window_titlebar();
                    let accent = look
                        .accent_override
                        .map(theme::rgb_arr_to_hex)
                        .unwrap_or_else(|| palette.brass_hi);
                    self.show_toast(format!("Applied look \"{}\"", look.name), accent);
                }
                Task::none()
            }
            Message::DeleteLook(id) => {
                if self.send_engine(EngineCommand::DeleteLook(id)) {
                    self.show_toast("Removed saved look", self.current_accent_hex());
                }
                Task::none()
            }

            // Lighting & per-zone overrides
            Message::TogglePower => {
                let next = !self.snapshot.effective_scene.on;
                if self.send_engine(EngineCommand::SetPower(next)) {
                    self.show_toast(
                        if next { "Lights turned on" } else { "Lights turned off" },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::SetBrightness(val) => {
                self.send_engine(EngineCommand::SetBrightness(val));
                Task::none()
            }
            Message::SelectEffect(eff) => {
                let sent = if self.tab == Tab::Lighting
                    && let Some(zid) = self.selected_zone.clone()
                {
                    let existing = self.snapshot.config.scene.zone_overrides.get(&zid);
                    let params = existing
                        .map(|o| o.params.clone())
                        .unwrap_or_else(|| self.snapshot.config.scene.params.clone());
                    let studio_stack = if eff == EffectId::Studio {
                        existing
                            .and_then(|o| o.studio_stack.clone())
                            .or_else(|| Some(self.snapshot.config.scene.studio_stack.clone()))
                    } else {
                        None
                    };
                    self.send_engine(EngineCommand::SetZoneOverride {
                        zone_id: zid,
                        override_cfg: ZoneOverride {
                            effect: eff,
                            params,
                            studio_stack,
                        },
                    })
                } else {
                    self.send_engine(EngineCommand::SetEffect(eff))
                };
                if sent {
                    self.show_toast(format!("Effect: {}", eff.label()), self.current_accent_hex());
                }
                Task::none()
            }
            Message::SeekEffect(secs) => {
                if self.tab == Tab::Lighting
                    && let Some(zid) = self.selected_zone.clone()
                    && self
                        .snapshot
                        .effective_scene
                        .zone_overrides
                        .contains_key(&zid)
                {
                    self.send_engine(EngineCommand::SeekZoneEffect {
                        zone_id: zid,
                        elapsed_s: secs,
                    });
                } else {
                    self.send_engine(EngineCommand::SeekEffect(secs));
                }
                Task::none()
            }
            Message::SetLightingGalleryTab(tab) => {
                self.lighting_gallery_tab = tab.min(2);
                Task::none()
            }
            Message::ApplyHarmony(idx) => {
                if let Some(h) = HARMONIES.get(idx) {
                    let sent = if self.tab == Tab::Studio
                        && !self.snapshot.config.scene.studio_stack.layers.is_empty()
                    {
                        self.push_studio_undo(StudioUndoKind::Discrete);
                        let mut stack = self.snapshot.config.scene.studio_stack.clone();
                        let n = h.colors.len();
                        for (i, layer) in stack.layers.iter_mut().enumerate() {
                            layer.color = h.colors[i % n];
                            layer.secondary = h.colors[(i + 1) % n];
                        }
                        if let Some(sel) = self.selected_layer
                            && let Some(layer) = stack.layers.iter().find(|l| l.id == sel)
                        {
                            self.studio_hex_draft = format_hex_rgb(layer.color);
                        }
                        Arc::make_mut(&mut self.snapshot.config).scene.studio_stack = stack.clone();
                        self.send_engine(EngineCommand::SetStudioStack(stack))
                    } else {
                        self.lighting_hex_draft = format_hex_rgb(h.colors[0]);
                        let zone = if self.tab == Tab::Lighting {
                            self.selected_zone.as_deref()
                        } else {
                            None
                        };
                        self.send_engine(views_lighting::harmony_command(
                            &self.snapshot.config.scene,
                            zone,
                            idx,
                            h,
                        ))
                    };
                    if sent {
                        self.show_toast(
                            format!("Applied {} palette", h.name),
                            theme::rgb_arr_to_hex(h.colors[0]),
                        );
                    }
                }
                Task::none()
            }
            Message::ApplyStudioEffect(id) => {
                if self.tab == Tab::Lighting
                    && let Some(zid) = self.selected_zone.clone()
                {
                    if let Some(saved) = self
                        .snapshot
                        .config
                        .studio_effects
                        .iter()
                        .find(|e| e.id == id)
                        .cloned()
                    {
                        self.send_engine(EngineCommand::SetZoneOverride {
                            zone_id: zid,
                            override_cfg: ZoneOverride {
                                effect: EffectId::Studio,
                                params: self.snapshot.config.scene.params.clone(),
                                studio_stack: Some(saved.stack),
                            },
                        });
                    }
                } else {
                    self.send_engine(EngineCommand::ApplyStudioEffect(id));
                }
                Task::none()
            }
            Message::UpdateSceneParams(params) => {
                let effect = self.active_lighting_target().0;
                self.lighting_hex_draft =
                    format_hex_rgb(views_lighting::primary_colour(effect, &params));
                if self.tab == Tab::Lighting
                    && let Some(zid) = self.selected_zone.clone()
                {
                    let (effect, studio_stack) = self
                        .snapshot
                        .config
                        .scene
                        .zone_overrides
                        .get(&zid)
                        .map(|o| (o.effect, o.studio_stack.clone()))
                        .unwrap_or_else(|| {
                            let eff = self.snapshot.config.scene.effect;
                            let stack = (eff == EffectId::Studio)
                                .then(|| self.snapshot.config.scene.studio_stack.clone());
                            (eff, stack)
                        });
                    self.send_engine(EngineCommand::SetZoneOverride {
                        zone_id: zid,
                        override_cfg: ZoneOverride {
                            effect,
                            params,
                            studio_stack,
                        },
                    });
                } else {
                    self.send_engine(EngineCommand::SetParams(params));
                }
                Task::none()
            }
            Message::PatchSceneParams(patch) => {
                let (effect, params) = self.active_lighting_target();
                let mut next = params.clone();
                match patch {
                    SceneParamPatch::Primary(col) => {
                        views_lighting::set_primary_colour(effect, &mut next, col)
                    }
                    SceneParamPatch::Secondary(col) => {
                        views_lighting::set_secondary_colour(effect, &mut next, col)
                    }
                    SceneParamPatch::HotColor(col) => next.hot_color = col,
                    SceneParamPatch::Speed(v) => next.speed = v,
                    SceneParamPatch::Angle(v) => next.angle = v,
                    SceneParamPatch::Size(v) => next.size = v,
                    SceneParamPatch::Saturation(v) => next.saturation = v,
                    SceneParamPatch::Tail(v) => next.tail = v,
                    SceneParamPatch::Reverse(v) => next.reverse = v,
                    SceneParamPatch::CoolTemp(v) => {
                        let (cool, hot) = apply_cool_temp_threshold(v, next.hot_temp);
                        next.cool_temp = cool;
                        next.hot_temp = hot;
                    }
                    SceneParamPatch::HotTemp(v) => {
                        let (cool, hot) = apply_hot_temp_threshold(next.cool_temp, v);
                        next.cool_temp = cool;
                        next.hot_temp = hot;
                    }
                    SceneParamPatch::Mirror(v) => next.mirror = v,
                    SceneParamPatch::Display(v) => next.display = v,
                    SceneParamPatch::Sensitivity(v) => next.sensitivity = v,
                    SceneParamPatch::HueShift(v) => next.hue_shift = v,
                    SceneParamPatch::Floor(v) => next.floor = v,
                    SceneParamPatch::TempSource(v) => next.temp_source = v,
                }
                self.update(Message::UpdateSceneParams(next))
            }
            Message::LightingColorPicked(rgb) => {
                self.update(Message::PatchSceneParams(SceneParamPatch::Primary(rgb)))
            }
            Message::LightingHexDraftChanged(s) => {
                let trimmed = s.trim().trim_start_matches('#');
                if trimmed.len() == 6
                    && let Some(rgb) = parse_hex_rgb(&s)
                {
                    return self.update(Message::LightingColorPicked(rgb));
                }
                self.lighting_hex_draft = s;
                Task::none()
            }
            Message::SubmitLightingHex => {
                if let Some(rgb) = parse_hex_rgb(&self.lighting_hex_draft) {
                    return self.update(Message::LightingColorPicked(rgb));
                }
                self.show_toast("Enter a colour like #F48FB1 or #F8B", self.tokens().p.warm);
                Task::none()
            }
            Message::SwapLightingColors => {
                let (effect, params) = self.active_lighting_target();
                let mut next = params.clone();
                views_lighting::swap_colours(effect, &mut next);
                self.show_toast("Colours swapped", theme::rgb_arr_to_hex(next.color));
                self.update(Message::UpdateSceneParams(next))
            }
            Message::ClearZoneOverride(zid) => {
                if self.send_engine(EngineCommand::ClearZoneOverride(zid)) {
                    self.show_toast("Cleared zone override", self.current_accent_hex());
                }
                Task::none()
            }
            Message::ConfirmZoneReset(confirm) => {
                self.confirm_zone_reset = confirm;
                if confirm {
                    self.pending_profile_delete = None;
                }
                Task::none()
            }
            Message::ClearAllZoneOverrides => {
                if std::mem::take(&mut self.confirm_zone_reset)
                    && self.send_engine(EngineCommand::ClearAllZoneOverrides)
                {
                    self.show_toast("Cleared all zone overrides", self.current_accent_hex());
                }
                Task::none()
            }
            Message::SelectWholeRig => {
                self.selected_zone = None;
                self.confirm_zone_reset = false;
                self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
                Task::none()
            }
            Message::OpenPcLayout => {
                let nav = self.update(Message::SelectTab(Tab::Lighting));
                if self.arrange_mode {
                    nav
                } else {
                    Task::batch([nav, self.update(Message::ToggleArrange)])
                }
            }
            Message::ToggleArrange => {
                if self.arrange_mode {
                    self.finish_arranging(false);
                } else {
                    self.arrange_mode = true;
                    self.layout_start = Some((
                        self.snapshot.config.layout_snapshot(),
                        self.selected_zone.clone(),
                    ));
                    if self.selected_zone.is_none() {
                        self.selected_zone = self.snapshot.config.zones.iter()
                            .find(|z| z.enabled)
                            .or_else(|| self.snapshot.config.zones.first())
                            .map(|z| z.id.clone());
                    }
                }
                self.confirm_zone_reset = false;
                self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
                Task::none()
            }
            Message::Stage(msg) => {
                match msg {
                    StageMessage::SelectZone(z) => {
                        if self.tab != Tab::Studio {
                            self.selected_zone = z;
                            self.confirm_zone_reset = false;
                            self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
                        }
                    }
                    StageMessage::MoveZone { zone_id, x, y } => {
                        if self.arrange_mode {
                            self.send_engine(EngineCommand::UpdateZoneLayout { zone_id, x, y });
                        }
                    }
                    StageMessage::EditLayout(edit) => {
                        if self.arrange_mode {
                            self.send_engine(EngineCommand::EditLayout(edit));
                        }
                    }
                    StageMessage::CancelLayout => {
                        self.finish_arranging(true);
                    }
                }
                Task::none()
            }
            Message::EditZoneLighting(id) => {
                if self.snapshot.config.zones.iter().any(|z| z.id == id) {
                    self.selected_zone = Some(id);
                    self.confirm_zone_reset = false;
                    return self.update(Message::SelectTab(Tab::Lighting));
                }
                Task::none()
            }
            Message::IdentifyZone(zid) => {
                self.send_engine(EngineCommand::IdentifyZone(zid));
                Task::none()
            }

            // Profiles & Trial
            Message::ApplyPreset(pid) => {
                let preset_name = self
                    .snapshot
                    .config
                    .presets
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|pr| pr.name.clone());
                if self.send_engine(EngineCommand::ApplyPreset(pid))
                    && let Some(name) = preset_name
                {
                    self.show_toast(format!("Applied profile \"{name}\""), self.current_accent_hex());
                }
                Task::none()
            }
            Message::TryPreset(pid) => {
                self.send_engine(EngineCommand::TryPreset(pid));
                Task::none()
            }
            Message::KeepTrial => {
                if self.send_engine(EngineCommand::KeepTrial) {
                    self.show_toast("Profile kept", self.current_accent_hex());
                }
                Task::none()
            }
            Message::RevertTrial => {
                if self.send_engine(EngineCommand::RevertTrial) {
                    self.show_toast("Reverted preview", self.current_accent_hex());
                }
                Task::none()
            }
            Message::ConfirmDeletePreset(id) => {
                self.pending_profile_delete = id;
                self.confirm_zone_reset = false;
                Task::none()
            }
            Message::DeletePreset(pid) => {
                if self.pending_profile_delete.take().as_ref() == Some(&pid)
                    && !airglow_core::config::is_builtin_preset(&pid)
                    && self.send_engine(EngineCommand::DeletePreset(pid))
                {
                    self.show_toast("Profile deleted", self.current_accent_hex());
                }
                Task::none()
            }
            Message::PresetNameDraftChanged(s) => {
                self.preset_name_draft = s;
                Task::none()
            }
            Message::SaveCurrentPreset | Message::ReplaceCurrentPreset(_) => {
                let name = self.preset_name_draft.trim().to_string();
                let Ok(target) =
                    airglow_core::config::preset_save_target(&self.snapshot.config.presets, &name)
                else {
                    return Task::none();
                };
                let replace = match message {
                    Message::ReplaceCurrentPreset(id) => Some(id),
                    _ => None,
                };
                if replace.as_deref() != target {
                    return Task::none();
                }
                if self.send_engine(EngineCommand::SaveCurrentPreset {
                    name: name.clone(),
                    replace,
                }) {
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    self.preset_name_draft.clear();
                    self.show_toast(
                        format!("Saving profile “{}”", views::truncate_str(&name, 44)),
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }

            // Studio workbench
            Message::SetStudioLeftTab(tab) => {
                self.studio_left_tab = tab.min(1);
                Task::none()
            }
            Message::AddLayer(kind) => {
                if self.snapshot.config.scene.studio_stack.layers.len()
                    >= airglow_core::config::MAX_PRESET_STUDIO_LAYERS
                {
                    self.show_toast(
                        "Remove a layer before adding another.",
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                if !self.send_engine(EngineCommand::AddStudioLayer(kind)) {
                    return Task::none();
                }
                self.push_studio_undo(StudioUndoKind::Discrete);
                if let Ok(layer) = Arc::make_mut(&mut self.snapshot.config).add_studio_layer(kind) {
                    self.studio_hex_draft = format_hex_rgb(layer.color);
                    self.selected_layer = Some(layer.id);
                }
                Task::none()
            }
            Message::RemoveLayer(id) => {
                self.push_studio_undo(StudioUndoKind::Discrete);
                {
                    let stack = &mut Arc::make_mut(&mut self.snapshot.config).scene.studio_stack;
                    stack.layers.retain(|l| l.id != id);
                }
                if self.selected_layer == Some(id) {
                    let first = self
                        .snapshot
                        .config
                        .scene
                        .studio_stack
                        .layers
                        .first()
                        .map(|l| (l.id, l.color));
                    self.selected_layer = first.map(|(fid, _)| fid);
                    if let Some((_, col)) = first {
                        self.studio_hex_draft = format_hex_rgb(col);
                    }
                }
                self.send_engine(EngineCommand::RemoveStudioLayer(id));
                Task::none()
            }
            Message::MoveLayer(id, up) => {
                self.push_studio_undo(StudioUndoKind::Discrete);
                {
                    let layers =
                        &mut Arc::make_mut(&mut self.snapshot.config).scene.studio_stack.layers;
                    if let Some(idx) = layers.iter().position(|l| l.id == id) {
                        if up && idx > 0 {
                            layers.swap(idx, idx - 1);
                        } else if !up && idx + 1 < layers.len() {
                            layers.swap(idx, idx + 1);
                        }
                    }
                }
                self.send_engine(EngineCommand::MoveStudioLayer { id, up });
                Task::none()
            }
            Message::SelectLayer(id) => {
                self.selected_layer = Some(id);
                if let Some(l) = self
                    .snapshot
                    .config
                    .scene
                    .studio_stack
                    .layers
                    .iter()
                    .find(|l| l.id == id)
                {
                    self.studio_hex_draft = format_hex_rgb(l.color);
                }
                Task::none()
            }
            Message::UpdateSelectedLayer(layer) => {
                self.studio_hex_draft = format_hex_rgb(layer.color);
                self.push_studio_undo(StudioUndoKind::LayerEdit(layer.id));
                if let Some(slot) = Arc::make_mut(&mut self.snapshot.config)
                    .scene
                    .studio_stack
                    .layers
                    .iter_mut()
                    .find(|l| l.id == layer.id)
                {
                    *slot = layer.clone();
                }
                self.send_engine(EngineCommand::UpdateStudioLayer(layer));
                Task::none()
            }
            Message::PatchStudioLayer(patch) => {
                if let Some(mut layer) = self
                    .selected_layer
                    .and_then(|id| {
                        self.snapshot
                            .config
                            .scene
                            .studio_stack
                            .layers
                            .iter()
                            .find(|l| l.id == id)
                    })
                    .or_else(|| self.snapshot.config.scene.studio_stack.layers.first())
                    .cloned()
                {
                    self.push_studio_undo(StudioUndoKind::LayerEdit(layer.id));
                    match patch {
                        LayerPatch::Enabled(v) => layer.enabled = v,
                        LayerPatch::Blend(v) => layer.blend = v,
                        LayerPatch::Opacity(v) => layer.opacity = v,
                        LayerPatch::Color(col) => {
                            layer.color = col;
                            self.studio_hex_draft = format_hex_rgb(col);
                        }
                        LayerPatch::Secondary(col) => layer.secondary = col,
                        LayerPatch::Speed(v) => layer.speed = v,
                        LayerPatch::Angle(v) => layer.angle = v,
                        LayerPatch::Scale(v) => layer.scale = v,
                        LayerPatch::Reverse(v) => layer.reverse = v,
                        LayerPatch::React(v) => layer.react = v,
                    }
                    if let Some(slot) = Arc::make_mut(&mut self.snapshot.config)
                        .scene
                        .studio_stack
                        .layers
                        .iter_mut()
                        .find(|l| l.id == layer.id)
                    {
                        *slot = layer.clone();
                    }
                    self.send_engine(EngineCommand::UpdateStudioLayer(layer));
                }
                Task::none()
            }
            Message::ToggleLayerEnabled(id) => {
                if let Some(mut layer) = self
                    .snapshot
                    .config
                    .scene
                    .studio_stack
                    .layers
                    .iter()
                    .find(|l| l.id == id)
                    .cloned()
                {
                    self.push_studio_undo(StudioUndoKind::Discrete);
                    layer.enabled = !layer.enabled;
                    if let Some(slot) = Arc::make_mut(&mut self.snapshot.config)
                        .scene
                        .studio_stack
                        .layers
                        .iter_mut()
                        .find(|l| l.id == id)
                    {
                        *slot = layer.clone();
                    }
                    self.send_engine(EngineCommand::UpdateStudioLayer(layer));
                }
                Task::none()
            }
            Message::StudioColorPicked(rgb) => {
                self.studio_hex_draft = format_hex_rgb(rgb);
                if let Some(mut layer) = self
                    .selected_layer
                    .and_then(|id| {
                        self.snapshot
                            .config
                            .scene
                            .studio_stack
                            .layers
                            .iter()
                            .find(|l| l.id == id)
                    })
                    .or_else(|| self.snapshot.config.scene.studio_stack.layers.first())
                    .cloned()
                {
                    self.push_studio_undo(StudioUndoKind::ColorPick(layer.id));
                    layer.color = rgb;
                    if let Some(slot) = Arc::make_mut(&mut self.snapshot.config)
                        .scene
                        .studio_stack
                        .layers
                        .iter_mut()
                        .find(|l| l.id == layer.id)
                    {
                        *slot = layer.clone();
                    }
                    self.send_engine(EngineCommand::UpdateStudioLayer(layer));
                }
                Task::none()
            }
            Message::StudioHexDraftChanged(s) => {
                self.studio_hex_draft = s.clone();
                let trimmed = s.trim().trim_start_matches('#');
                if trimmed.len() == 6
                    && let Some(rgb) = parse_hex_rgb(&s)
                {
                    return self.update(Message::StudioColorPicked(rgb));
                }
                Task::none()
            }
            Message::SetStudioMasterSpeed(v) => {
                self.push_studio_undo(StudioUndoKind::MasterSpeed);
                let clamped = v.clamp(10, 200) as u8;
                let stack = {
                    let st = &mut Arc::make_mut(&mut self.snapshot.config).scene.studio_stack;
                    st.master_speed = clamped;
                    st.clone()
                };
                self.send_engine(EngineCommand::SetStudioStack(stack));
                Task::none()
            }
            Message::StudioSurpriseMe => {
                self.push_studio_undo(StudioUndoKind::Discrete);
                self.selected_layer = Some(1);
                {
                    let st = &mut Arc::make_mut(&mut self.snapshot.config).scene.studio_stack;
                    st.next_id = st.next_id.wrapping_add(1);
                }
                if self.send_engine(EngineCommand::StudioSurpriseMe) {
                    self.studio_save_name.clear();
                    self.show_toast("Generated fresh Studio scene", 0xc59bff);
                }
                Task::none()
            }
            Message::ShortcutStudioUndo => {
                if allow_studio_undo_shortcut(
                    self.tab,
                    self.palette_open,
                    self.compact_window,
                    self.show_shortcuts,
                    self.text_input_focused,
                ) {
                    return self.update(Message::StudioUndo);
                }
                Task::none()
            }
            Message::ShortcutStudioRedo => {
                if allow_studio_undo_shortcut(
                    self.tab,
                    self.palette_open,
                    self.compact_window,
                    self.show_shortcuts,
                    self.text_input_focused,
                ) {
                    return self.update(Message::StudioRedo);
                }
                Task::none()
            }
            Message::StudioUndo => {
                self.studio_undo_coalescer.reset();
                if let Some(prev) = self.studio_undo.pop() {
                    let cur = self.snapshot.config.scene.studio_stack.clone();
                    if self.send_engine(EngineCommand::SetStudioStack(prev.clone())) {
                        self.studio_redo.push(cur);
                        let (sel, hex) =
                            resolve_studio_selection_and_hex(self.selected_layer, &prev);
                        self.selected_layer = sel;
                        if let Some(hex) = hex {
                            self.studio_hex_draft = hex;
                        }
                        Arc::make_mut(&mut self.snapshot.config).scene.studio_stack = prev;
                        self.show_toast("Studio undo", self.current_accent_hex());
                    } else {
                        self.studio_undo.push(prev);
                    }
                }
                Task::none()
            }
            Message::StudioRedo => {
                self.studio_undo_coalescer.reset();
                if let Some(next) = self.studio_redo.pop() {
                    let cur = self.snapshot.config.scene.studio_stack.clone();
                    if self.send_engine(EngineCommand::SetStudioStack(next.clone())) {
                        self.studio_undo.push(cur);
                        let (sel, hex) =
                            resolve_studio_selection_and_hex(self.selected_layer, &next);
                        self.selected_layer = sel;
                        if let Some(hex) = hex {
                            self.studio_hex_draft = hex;
                        }
                        Arc::make_mut(&mut self.snapshot.config).scene.studio_stack = next;
                        self.show_toast("Studio redo", self.current_accent_hex());
                    } else {
                        self.studio_redo.push(next);
                    }
                }
                Task::none()
            }
            Message::StudioSaveNameChanged(s) => {
                self.studio_save_name = s;
                Task::none()
            }
            Message::SaveStudioEffect(replace) => {
                let name = self.studio_save_name.trim().to_owned();
                match self.snapshot.config.studio_save_target(&name) {
                    Ok(target) if target == replace.as_deref() => {
                        self.send_engine(EngineCommand::SaveStudioEffect { name, replace });
                    }
                    Ok(_) => self.show_toast(
                        "Review the current effect before saving.",
                        self.tokens().p.warm,
                    ),
                    Err(reason) => self.show_toast(reason, self.tokens().p.warm),
                }
                Task::none()
            }
            Message::LoadStudioEffect(id) => {
                let saved_opt = self
                    .snapshot
                    .config
                    .studio_effects
                    .iter()
                    .find(|e| e.id == id)
                    .cloned();
                self.push_studio_undo(StudioUndoKind::Discrete);
                if let Some(saved) = saved_opt {
                    self.studio_save_name = saved.name.clone();
                    self.selected_layer = saved.stack.layers.first().map(|l| l.id);
                    if let Some(first) = saved.stack.layers.first() {
                        self.studio_hex_draft = format_hex_rgb(first.color);
                    }
                    let cfg = Arc::make_mut(&mut self.snapshot.config);
                    cfg.scene.studio_stack = saved.stack;
                    cfg.scene.active_studio_effect = Some(saved.id);
                }
                self.send_engine(EngineCommand::ApplyStudioEffect(id));
                Task::none()
            }
            Message::DuplicateStudioEffect(id) => {
                if self.snapshot.config.studio_library_full() {
                    self.show_toast(
                        "Library full. Remove an effect before copying.",
                        self.tokens().p.warm,
                    );
                } else {
                    self.send_engine(EngineCommand::DuplicateStudioEffect(id));
                }
                Task::none()
            }
            Message::DeleteStudioEffect(id) => {
                self.send_engine(EngineCommand::DeleteStudioEffect(id));
                Task::none()
            }
            Message::ToggleStudioTestBeat(on) => {
                self.send_engine(EngineCommand::SetStudioTestBeat(on));
                Task::none()
            }
            Message::ToggleStudioPaused => {
                self.send_engine(EngineCommand::SetStudioPaused(!self.snapshot.studio_paused));
                Task::none()
            }
            Message::SetStudioSpeedMult(mult) => {
                self.send_engine(EngineCommand::SetStudioSpeedMult(mult));
                Task::none()
            }

            // Fans, LHM channels & cooling recorder
            Message::StartFanTune => {
                self.send_engine(EngineCommand::StartFanTune);
                Task::none()
            }
            Message::CancelFanTune => {
                self.send_engine(EngineCommand::CancelFanTune);
                Task::none()
            }
            Message::FanTuneStartLoadNow => {
                self.send_engine(EngineCommand::FanTuneStartLoadNow);
                Task::none()
            }
            Message::ApplyFanTune => {
                self.send_engine(EngineCommand::ApplyFanTune);
                Task::none()
            }
            Message::DismissFanTune => {
                self.send_engine(EngineCommand::DismissFanTune);
                Task::none()
            }
            Message::SelectFanCurve(name) => {
                let label = views::cap_first(&name);
                let auto_fan_active = !self.snapshot.config.automations_paused
                    && self.snapshot.automation_status.fan_winner.is_some();
                Arc::make_mut(&mut self.snapshot.config).active_curve = name.clone();
                if !auto_fan_active {
                    self.snapshot.effective_curve = name.clone();
                }
                self.cooling.project(&mut self.snapshot);
                if self.send_engine(EngineCommand::SelectFanCurve(name.clone())) {
                    if auto_fan_active && self.snapshot.effective_curve != name {
                        self.show_toast(
                            format!(
                                "Default fan curve: {label} (automation running {})",
                                views::cap_first(&self.snapshot.effective_curve)
                            ),
                            0xa5dece,
                        );
                    } else {
                        self.show_toast(format!("Fan curve: {label}"), 0xa5dece);
                    }
                }
                Task::none()
            }
            Message::SelectFanCurveStatic(name) => {
                self.update_inner(Message::SelectFanCurve(name.to_string()), prev_text_input_focused)
            }
            Message::TestFanTemperature(value) => {
                if self.tab == Tab::Fans {
                    self.cooling.test_at(&mut self.snapshot, value);
                }
                Task::none()
            }
            Message::CurveEdited(points) => {
                let name = self.snapshot.effective_curve.clone();
                Arc::make_mut(&mut self.snapshot.config)
                    .fan_curves
                    .insert(name.clone(), points.clone());
                self.cooling.project(&mut self.snapshot);
                self.send_engine(EngineCommand::UpdateFanCurve { name, points });
                Task::none()
            }
            Message::ResetFanCurve(name) => {
                if self.send_engine(EngineCommand::ResetFanCurve(name)) {
                    self.show_toast("Fan curve reset to default", 0xa5dece);
                }
                Task::none()
            }
            Message::SelectTempSource(src) => {
                let mut s = self.snapshot.config.settings.clone();
                s.temp_source = src;
                self.send_engine(EngineCommand::UpdateSettings(s));
                Task::none()
            }
            Message::SetFanHysteresis(val) => {
                let clamped = val.clamp(0.0, 8.0);
                Arc::make_mut(&mut self.snapshot.config)
                    .settings
                    .fan_hysteresis_c = clamped;
                self.send_engine(EngineCommand::SetFanHysteresis(clamped));
                Task::none()
            }
            Message::SetFanMinDuty(val) => {
                let clamped = val.min(MIN_FAN_DUTY);
                let cfg = Arc::make_mut(&mut self.snapshot.config);
                cfg.settings.fan_min_duty = clamped;
                for pts in cfg.fan_curves.values_mut() {
                    for pt in pts.iter_mut() {
                        pt.duty = pt.duty.clamp(clamped, 100);
                    }
                }
                for mode in cfg.fan_channels.values_mut() {
                    if let FanChannelMode::Steady { duty } = mode {
                        *duty = (*duty).clamp(clamped, 100);
                    }
                }
                self.send_engine(EngineCommand::SetFanMinDuty(clamped));
                Task::none()
            }
            Message::SetFanChannelMode(channel_id, mode) => {
                self.send_engine(EngineCommand::SetFanChannelMode { channel_id, mode });
                Task::none()
            }
            Message::ToggleCoolingRecording => {
                if self.snapshot.cooling_recording {
                    if self.send_engine(EngineCommand::StopCoolingRecording) {
                        self.show_toast("Cooling session saved", 0xa5dece);
                    }
                } else if self.send_engine(EngineCommand::StartCoolingRecording) {
                    self.show_toast("Cooling recording started", 0xf48fb1);
                }
                Task::none()
            }
            Message::ExportCoolingCsv => {
                if self.send_engine(EngineCommand::ExportCoolingCsv) {
                    self.show_toast("Exported cooling CSV", 0xa5dece);
                }
                Task::none()
            }
            Message::DeleteCoolingSession(id) => {
                if self.send_engine(EngineCommand::DeleteCoolingSession(id)) {
                    self.show_toast("Cooling session deleted", self.current_accent_hex());
                }
                Task::none()
            }

            // Automations
            Message::SetAutoTriggerDraft(t) => {
                self.auto_trigger = t;
                Task::none()
            }
            Message::SetAutoActionDraft(a) => {
                self.auto_action = a;
                Task::none()
            }
            Message::SetAutoStartDraft(s) => {
                self.auto_start_draft = s;
                Task::none()
            }
            Message::SetAutoEndDraft(s) => {
                self.auto_end_draft = s;
                Task::none()
            }
            Message::ToggleAutoDay(day_idx) => {
                let bit = 1u8 << (day_idx % 7);
                let next = self.auto_days_mask ^ bit;
                self.auto_days_mask = if next & ALL_DAYS_MASK == 0 {
                    bit
                } else {
                    next & ALL_DAYS_MASK
                };
                Task::none()
            }
            Message::SetAutoDaysMask(mask) => {
                self.auto_days_mask = mask & ALL_DAYS_MASK;
                Task::none()
            }
            Message::SetAutoExeDraft(s) => {
                self.auto_exe_draft = s;
                Task::none()
            }
            Message::SetAutoIdleDraft(s) => {
                self.auto_idle_draft = s;
                Task::none()
            }
            Message::SetAutoTempSource(src) => {
                self.auto_temp_source = src;
                Task::none()
            }
            Message::SetAutoTempDraft(s) => {
                self.auto_temp_draft = s;
                Task::none()
            }
            Message::SetAutoPresetDraft(pid) => {
                self.auto_preset_draft = pid;
                Task::none()
            }
            Message::SetAutoDimDraft(pct) => {
                self.auto_dim_draft = pct.clamp(5, 95);
                Task::none()
            }
            Message::SetAutoCurveDraft(c) => {
                self.auto_curve_draft = c;
                Task::none()
            }
            Message::AddAutomation => {
                let warm = self.tokens().p.warm;
                let trigger = match self.auto_trigger {
                    AutoTriggerDraft::TimeWindow => {
                        let Some((sh, sm)) = parse_hhmm(&self.auto_start_draft) else {
                            self.show_toast("Enter a valid start time (HH:MM, e.g. 23:00)", warm);
                            return Task::none();
                        };
                        let Some((eh, em)) = parse_hhmm(&self.auto_end_draft) else {
                            self.show_toast("Enter a valid end time (HH:MM, e.g. 07:00)", warm);
                            return Task::none();
                        };
                        Trigger::TimeWindow {
                            start_hour: sh,
                            start_min: sm,
                            end_hour: eh,
                            end_min: em,
                            days_mask: self.auto_days_mask,
                        }
                    }
                    AutoTriggerDraft::AppRunning => {
                        let exe = self.auto_exe_draft.trim();
                        if exe.is_empty() {
                            self.show_toast(
                                "Enter the process name for the app you want to detect.",
                                warm,
                            );
                            return Task::none();
                        }
                        Trigger::AppRunning {
                            exe: exe.to_string(),
                        }
                    }
                    AutoTriggerDraft::Idle => {
                        let Ok(minutes) = self.auto_idle_draft.trim().parse::<u16>() else {
                            self.show_toast("Enter idle minutes between 1 and 240", warm);
                            return Task::none();
                        };
                        if !(1..=240).contains(&minutes) {
                            self.show_toast("Enter idle minutes between 1 and 240", warm);
                            return Task::none();
                        }
                        Trigger::Idle { minutes }
                    }
                    AutoTriggerDraft::Locked => Trigger::Locked,
                    AutoTriggerDraft::TempAbove => {
                        let unit = self.snapshot.config.settings.temp_unit;
                        let Ok(raw_temp) = self.auto_temp_draft.trim().parse::<f32>() else {
                            self.show_toast(
                                if unit == TempUnit::F {
                                    "Enter a temperature between 86°F and 212°F"
                                } else {
                                    "Enter a temperature between 30°C and 100°C"
                                },
                                warm,
                            );
                            return Task::none();
                        };
                        let temp_c_f = if unit == TempUnit::F {
                            (raw_temp - 32.0) * (5.0 / 9.0)
                        } else {
                            raw_temp
                        };
                        if !temp_c_f.is_finite() || !(30.0..=100.0).contains(&temp_c_f) {
                            self.show_toast(
                                if unit == TempUnit::F {
                                    "Enter a temperature between 86°F and 212°F"
                                } else {
                                    "Enter a temperature between 30°C and 100°C"
                                },
                                warm,
                            );
                            return Task::none();
                        }
                        Trigger::TempAbove {
                            source: self.auto_temp_source,
                            temp_c: temp_c_f.round().clamp(30.0, 100.0) as u8,
                        }
                    }
                };
                self.submit_automation(AutomationRule {
                    id: next_automation_id("rule", self.snapshot.tick_count),
                    enabled: true,
                    trigger,
                    action: self.draft_automation_action(),
                });
                Task::none()
            }
            Message::AddStarterAutomation(idea) => {
                let (prefix, trigger) = match idea {
                    StarterIdea::SunsetDim => (
                        "sunset-dim",
                        Trigger::TimeWindow {
                            start_hour: 23,
                            start_min: 0,
                            end_hour: 7,
                            end_min: 0,
                            days_mask: ALL_DAYS_MASK,
                        },
                    ),
                    StarterIdea::GamingBoost => (
                        "gaming-boost",
                        Trigger::AppRunning {
                            exe: airglow_core::automations::EXAMPLE_GAME.to_owned(),
                        },
                    ),
                    StarterIdea::QuietWhenIdle => ("idle-quiet", Trigger::Idle { minutes: 15 }),
                    StarterIdea::ThermalBoost => (
                        "thermal-boost",
                        Trigger::TempAbove {
                            source: TempSource::Max,
                            temp_c: 75,
                        },
                    ),
                };
                self.submit_automation(AutomationRule {
                    id: next_automation_id(prefix, self.snapshot.tick_count),
                    enabled: true,
                    trigger,
                    action: idea.action(),
                });
                Task::none()
            }
            Message::ToggleAutomation(id) => {
                self.send_engine(EngineCommand::ToggleAutomation(id));
                Task::none()
            }
            Message::DeleteAutomation(id) => {
                self.send_engine(EngineCommand::DeleteAutomation(id));
                Task::none()
            }
            Message::MoveAutomation(id, up) => {
                self.send_engine(EngineCommand::MoveAutomation { id, up });
                Task::none()
            }
            Message::SetAutomationsPaused(paused) => {
                if self.send_engine(EngineCommand::SetAutomationsPaused(paused)) {
                    self.show_toast(
                        if paused {
                            "Automations paused"
                        } else {
                            "Automations resumed"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }

            // Devices & zone setup editor
            Message::ToggleZone(zid) => {
                self.send_engine(EngineCommand::ToggleZone(zid));
                Task::none()
            }
            Message::CycleZoneColorOrder(zid) => {
                self.send_engine(EngineCommand::CycleZoneColorOrder(zid));
                Task::none()
            }
            Message::ToggleExpandZone(zid) => {
                if self.expanded_zone.as_deref() == Some(zid.as_str()) {
                    self.expanded_zone = None;
                } else {
                    self.expanded_zone = Some(zid);
                }
                Task::none()
            }
            Message::PinLhmSensor(sensor_id) => {
                if sensor_browser::has_sensor(self.snapshot.config.active_workspace(), &sensor_id) {
                    self.show_toast(
                        "Already pinned to this workspace",
                        self.current_accent_hex(),
                    );
                    return Task::none();
                }
                if let Some(r) = self
                    .snapshot
                    .sensors
                    .readings
                    .iter()
                    .find(|r| r.id == sensor_id)
                {
                    let kind = OverviewTileKind::CustomSensor {
                        sensor_id: r.id.clone(),
                        label: r.name.clone(),
                        unit: r.unit.to_string(),
                    };
                    return self.update(Message::AddOverviewTile(kind));
                }
                self.show_toast("This reading is no longer available.", self.tokens().p.warm);
                Task::none()
            }
            Message::UpdateZone(cfg) => {
                self.send_engine(EngineCommand::UpdateZone(cfg));
                Task::none()
            }
            Message::ShowChannelSetup => {
                let nav = self.update(Message::SelectTab(Tab::Devices));
                self.report = None;
                Task::batch([nav, channel_ui::update(self, channel_ui::Action::Open)])
            }
            Message::Usb(action) => usb_ui::update(self, action),
            Message::ChannelSetup(action) => {
                self.usb_draft = None;
                channel_ui::update(self, action)
            }
            Message::HardwareReport(action) => {
                self.usb_draft = None;
                report_ui::update(self, action)
            }
            Message::RescanHardware => {
                self.usb_draft = None;
                if self.send_engine(EngineCommand::RescanHardware) {
                    self.show_toast("Rescanning hardware & sensors…", 0xa5dece);
                }
                Task::none()
            }
            Message::RediscoverZones => {
                self.usb_draft = None;
                if self.send_engine(EngineCommand::RediscoverZones) {
                    self.show_toast("Rediscovering hardware zones…", 0xa5dece);
                }
                Task::none()
            }
            Message::ConfirmDeviceAction(action) => {
                if self.pending_device_action.take().as_ref() != Some(&action)
                    || !action.available(&self.snapshot)
                {
                    return Task::none();
                }
                match action {
                    DeviceAction::RemoveZone(id) => {
                        if self.send_engine(EngineCommand::RemoveZone(id.clone())) {
                            if self.selected_zone.as_deref() == Some(id.as_str()) {
                                self.selected_zone = None;
                                self.lighting_hex_draft = format_hex_rgb(self.lighting_primary());
                            }
                            if self.expanded_zone.as_deref() == Some(id.as_str()) {
                                self.expanded_zone = None;
                            }
                            self.show_toast("Zone removed", self.current_accent_hex());
                        }
                    }
                    DeviceAction::ForceClose(name) => {
                        if self.send_engine(EngineCommand::CloseConflictingApp(name.clone())) {
                            self.show_toast(format!("Closing {name}…"), 0xf2b94b);
                        }
                    }
                }
                Task::none()
            }

            // Full install (sensors, fan control and OpenRGB backend)
            Message::RunFullSetup => {
                if !self.setup.can_install() {
                    return Task::none();
                }
                let resume = self.setup.continuation() == setup::SetupContinuation::Ready;
                let prepare_setup = self.engine.prepare_backend_setup();
                let backend_dir = self
                    .setup
                    .backend
                    .as_ref()
                    .map(|backend| backend.backend_dir.clone())
                    .unwrap_or_else(setup::install_dir);
                let user = setup::current_user();
                let app_dir = std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
                self.setup.begin_run("Preparing the full install…");
                let phase = Arc::clone(&self.setup.phase);
                let run = Task::perform(
                    async move {
                        // `ensure_helper_available_for_mode`'s streaming SHA-256 hasher holds raw
                        // CNG handles, so that future is not `Send` and cannot sit inside
                        // `Task::perform`. Drive it (and the blocking helper) on a
                        // dedicated thread and await only a `Send` oneshot here.
                        let runtime = tokio::runtime::Handle::current();
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        std::thread::Builder::new()
                            .name("airglow-full-install".to_string())
                            .spawn(move || {
                                let outcome = runtime.block_on(async move {
                                    let progress_phase = Arc::clone(&phase);
                                    let helper = if resume {
                                        setup::bundled_resume_helper()?
                                    } else {
                                        setup::ensure_helper_available_for_mode(
                                            true,
                                            move |text, pct| {
                                                if let Ok(mut shared) = progress_phase.lock() {
                                                    *shared = setup_ui::format_phase(text, pct);
                                                }
                                            },
                                        )
                                        .await?
                                    };
                                    if let Ok(mut shared) = phase.lock() {
                                        *shared = "Installing the backend…".to_string();
                                    }
                                    let worker_phase = Arc::clone(&phase);
                                    tokio::task::spawn_blocking(move || {
                                        let fan_guard = prepare_setup()?;
                                        let outcome = setup::run_helper_install(
                                            &helper,
                                            &backend_dir,
                                            &user,
                                            app_dir.as_deref(),
                                            &fan_guard.lhm_url,
                                        );
                                        if let Ok(mut shared) = worker_phase.lock() {
                                            *shared = if matches!(&outcome, Ok(result) if result.ok) {
                                                "Finishing up…".to_string()
                                            } else {
                                                "Setup needs attention.".to_string()
                                            };
                                        }
                                        outcome
                                    })
                                    .await
                                    .map_err(|error| {
                                        format!(
                                            "The setup worker stopped unexpectedly: {error}"
                                        )
                                    })?
                                });
                                let _ = tx.send(outcome);
                            })
                            .map_err(|error| {
                                format!("Could not start the setup worker: {error}")
                            })?;
                        rx.await
                            .map_err(|_| "The setup worker stopped unexpectedly.".to_string())?
                    },
                    Message::SetupFinished,
                );
                if resume {
                    Task::batch([
                        self.update(Message::JumpSettingsSection(SettingsSection::SensorsDevices)),
                        run,
                    ])
                } else {
                    run
                }
            }
            Message::ToggleSetupDetails => {
                self.setup.toggle_details();
                Task::none()
            }
            Message::RequestBackendRemoval => {
                if self.tab == Tab::Settings
                    && self.settings_section == SettingsSection::SensorsDevices
                {
                    self.setup.request_removal();
                }
                Task::none()
            }
            Message::CancelBackendRemoval => {
                self.setup.cancel_removal();
                Task::none()
            }
            Message::UninstallBackend => {
                if self.tab != Tab::Settings
                    || self.settings_section != SettingsSection::SensorsDevices
                    || !self.setup.confirming_removal()
                {
                    return Task::none();
                }
                let backend_dir = self
                    .setup
                    .backend
                    .as_ref()
                    .map(|backend| backend.backend_dir.clone())
                    .unwrap_or_else(setup::install_dir);
                let existing_helper = self
                    .setup
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.helper.clone())
                    .or_else(setup::helper_location);
                self.setup.begin_uninstall("Removing managed backend…");
                let prepare_setup = self.engine.prepare_backend_setup();
                let phase = Arc::clone(&self.setup.phase);
                Task::perform(
                    async move {
                        let runtime = tokio::runtime::Handle::current();
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        std::thread::Builder::new()
                            .name("airglow-backend-remove".to_string())
                            .spawn(move || {
                                let outcome = runtime.block_on(async move {
                                    let helper = match existing_helper {
                                        Some(h) => h,
                                        None => {
                                            let progress_phase = Arc::clone(&phase);
                                            setup::ensure_helper_available(move |text, pct| {
                                                if let Ok(mut shared) = progress_phase.lock() {
                                                    *shared = setup_ui::format_phase(text, pct);
                                                }
                                            })
                                            .await?
                                        }
                                    };
                                    if let Ok(mut shared) = phase.lock() {
                                        *shared = "Removing managed backend…".to_string();
                                    }
                                    tokio::task::spawn_blocking(move || {
                                        let _fan_guard = prepare_setup()?;
                                        setup::run_helper_uninstall(&helper, &backend_dir)
                                    })
                                    .await
                                    .map_err(|error| {
                                        format!("The setup worker stopped unexpectedly: {error}")
                                    })?
                                });
                                let _ = tx.send(outcome);
                            })
                            .map_err(|error| {
                                format!("Could not start the setup worker: {error}")
                            })?;
                        rx.await
                            .map_err(|_| "The setup worker stopped unexpectedly.".to_string())?
                    },
                    Message::SetupFinished,
                )
            }
            Message::SetupStateLoaded(backend) => {
                let manual = self.setup.refresh_pending();
                if let Some(backend) = backend {
                    self.setup.apply_loaded_backend(*backend);
                    if manual {
                        self.show_toast("Setup status refreshed", self.current_accent_hex());
                    }
                } else {
                    self.setup.fail_check();
                    if manual {
                        self.show_toast("Couldn’t check setup. Try again.", self.tokens().p.warm);
                    }
                }
                Task::none()
            }
            Message::RefreshSetupState => {
                if !cfg!(windows) {
                    return self.update(Message::RescanHardware);
                }
                if !self.setup.begin_refresh() {
                    return Task::none();
                }
                let _ = self.send_engine(EngineCommand::RescanHardware);
                probe_setup_backend(&self.snapshot.config.settings)
            }
            Message::SetupFinished(outcome) => {
                let palette = self.tokens().p;
                let op = self.setup.op;
                let (toast, color, ok) =
                    setup_finished_toast(&outcome, op, palette.ok, palette.warm);
                self.setup.finish(outcome);
                self.show_toast(toast, color);
                if ok {
                    if should_restore_default_endpoints_after_setup(ok, op) {
                        let mut settings = self.snapshot.config.settings.clone();
                        let mut restored_endpoints = false;
                        if settings.lhm_url.trim().is_empty() {
                            settings.lhm_url = "http://127.0.0.1:8085".to_string();
                            self.endpoint_drafts.lhm_url = settings.lhm_url.clone();
                            restored_endpoints = true;
                        }
                        if settings.openrgb_host.trim().is_empty() {
                            settings.openrgb_host = "127.0.0.1".to_string();
                            self.endpoint_drafts.openrgb_host = settings.openrgb_host.clone();
                            restored_endpoints = true;
                        }
                        if settings.openrgb_port == 0 {
                            settings.openrgb_port = 6742;
                            self.endpoint_drafts.openrgb_port = settings.openrgb_port.to_string();
                            restored_endpoints = true;
                        }
                        if restored_endpoints {
                            Arc::make_mut(&mut self.snapshot.config).settings = settings.clone();
                            let _ = self.send_engine(EngineCommand::UpdateSettings(settings));
                        }
                    }
                    // The engine's LHM/OpenRGB workers reconnect on their own, but rescanning
                    // picks up the fresh endpoints / removal state immediately.
                    let _ = self.send_engine(EngineCommand::RescanHardware);
                }
                probe_setup_backend(&self.snapshot.config.settings)
            }

            // Settings
            Message::SelectSettingsSection(sec) => {
                self.settings_section = sec;
                scroll_to_top("settings-content")
            }
            Message::JumpSettingsSection(sec) => {
                self.settings_section = sec;
                Task::batch([
                    self.update(Message::SelectTab(Tab::Settings)),
                    scroll_to_top("settings-content"),
                ])
            }
            Message::CheckForUpdates => {
                if self.snapshot.config.settings.demo_mode || airglow_core::engine::hardware_output_disabled() {
                    self.show_toast("Turn off demo mode to check for updates.", self.tokens().p.warm);
                    return Task::none();
                }
                if !self.snapshot.update_status.can_check_or_change_channel() {
                    // A command-palette request can still show progress or the restart action.
                    return self.update(Message::JumpSettingsSection(SettingsSection::Updates));
                }
                self.dismissed_update_banner_key = None;
                self.snapshot.update_last_error = None;
                if self.send_engine(EngineCommand::CheckForUpdates) {
                    self.snapshot.update_status = UpdateStatus::Checking;
                    self.show_toast("Checking GitHub for Airglow updates…", 0x6bcbf7);
                }
                Task::none()
            }
            Message::DownloadAndStageUpdate => {
                self.dismissed_update_banner_key = None;
                if self.send_engine(EngineCommand::DownloadAndStageUpdate) {
                    self.show_toast("Downloading Airglow update…", 0x6bcbf7);
                }
                Task::none()
            }
            Message::ApplyStagedUpdateAndRestart => {
                if self.setup.busy {
                    self.show_toast("Wait for hardware setup to finish before restarting.", 0xf2b94b);
                    return Task::none();
                }
                self.flush_window_state();
                if self.send_engine(EngineCommand::ApplyStagedUpdateAndRestart) {
                    self.show_toast(
                        "Applying update & restarting Airglow…",
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::SetUpdateChannel(ch) => {
                // Wait for the engine to publish a matching channel and result.
                // It may already be checking on the previous channel.
                if self.snapshot.update_status.can_check_or_change_channel()
                    && ch != self.snapshot.config.update_channel
                {
                    self.send_engine(EngineCommand::SetUpdateChannel(ch));
                }
                Task::none()
            }
            Message::ToggleAutoCheckUpdates(enabled) => {
                Arc::make_mut(&mut self.snapshot.config).auto_check_updates = enabled;
                self.send_engine(EngineCommand::SetAutoCheckUpdates(enabled));
                Task::none()
            }
            Message::OpenUrl(url) => {
                self.send_engine(EngineCommand::OpenUrl(url));
                Task::none()
            }
            Message::OpenConfigFolder => {
                if self.send_engine(EngineCommand::OpenConfigFolder) {
                    self.show_toast("Opened Airglow config folder", self.current_accent_hex());
                }
                Task::none()
            }
            Message::ExportRigBundle => {
                if self.send_engine(EngineCommand::ExportRigBundle) {
                    let message = if launch_flags().preview {
                        "Saving a rig backup in your preview profile…"
                    } else {
                        "Saving Airglow rig backup…"
                    };
                    self.show_toast(message, 0xa5dece);
                }
                Task::none()
            }
            Message::ImportBackupPathChanged(path) => {
                self.import_backup_path_draft = path;
                Task::none()
            }
            Message::SelectRecoveryBackup => {
                let path = airglow_core::engine::active_profile_dir()
                    .join(airglow_core::system::RIG_RECOVERY_FILE);
                if path.is_file() {
                    self.import_backup_path_draft = path.to_string_lossy().into_owned();
                    self.update(Message::ImportRigBundle)
                } else {
                    self.show_toast(
                        "No recovery copy yet. Airglow creates one before your first import.",
                        self.tokens().p.warm,
                    );
                    Task::none()
                }
            }
            Message::ImportRigBundle => {
                let path = self
                    .import_backup_path_draft
                    .trim()
                    .trim_matches('"')
                    .to_string();
                if path.is_empty() {
                    self.show_toast("Enter a path to an airglow-rig-backup.json file", 0xf2b94b);
                } else {
                    self.text_input_focused = false;
                    self.text_input_click_guard = false;
                    self.sync_drafts_pending = true;
                    if self.send_engine(EngineCommand::ImportRigBundle(path)) {
                        self.show_toast("Importing Airglow rig backup…", 0xa5dece);
                    }
                }
                Task::none()
            }
            Message::BrowseBackupFile => {
                if self.browsing_backup_file {
                    return Task::none();
                }
                self.browsing_backup_file = true;
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(platform::pick_json_backup_file)
                            .await
                            .ok()
                            .flatten()
                    },
                    Message::BackupFilePicked,
                )
            }
            Message::BackupFilePicked(opt) => {
                self.browsing_backup_file = false;
                if let Some(path) = opt {
                    self.import_backup_path_draft = path;
                    self.show_toast(
                        "Backup selected. Choose Restore to review the change.",
                        0xa5dece,
                    );
                }
                Task::none()
            }
            Message::ToggleMinimizeToTray(enabled) => {
                Arc::make_mut(&mut self.snapshot.config)
                    .settings
                    .minimize_to_tray_on_close = enabled;
                let settings = self.snapshot.config.settings.clone();
                if self.send_engine(EngineCommand::UpdateSettings(settings)) {
                    self.show_toast(
                        if enabled {
                            "Closing window minimizes Airglow to tray"
                        } else {
                            "Closing window exits Airglow"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::ToggleGlobalHotkeys(enabled) => {
                Arc::make_mut(&mut self.snapshot.config)
                    .settings
                    .global_hotkeys_enabled = enabled;
                let settings = self.snapshot.config.settings.clone();
                let sent = self.send_engine(EngineCommand::UpdateSettings(settings));
                if let Ok(mut hk) = self.bg_handles.hotkeys.lock() {
                    let wakeup = Arc::clone(&self.bg_handles.wakeup);
                    *hk = if enabled {
                        Some(GlobalHotkeyManager::start_with_wakeup(Arc::new(move || {
                            wakeup.notify_one();
                        })))
                    } else {
                        None
                    };
                }
                if sent {
                    self.show_toast(
                        if enabled {
                            "Global hotkeys enabled (Ctrl+Alt+Shift+L / P / A)"
                        } else {
                            "Global hotkeys disabled"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::ToggleLhmFanControl(enable_curve) => {
                let mode = if enable_curve {
                    FanChannelMode::Curve
                } else {
                    FanChannelMode::Auto
                };
                // Ambiguous headers require an individual choice. They can
                // still be handed back to Auto if assigned previously.
                let ids: Vec<String> = self
                    .snapshot
                    .lhm_channels
                    .iter()
                    .filter(|ch| if enable_curve {
                        airglow_core::lhm_control::can_auto_enroll(&ch.name, ch.is_pump)
                    } else {
                        !ch.is_pump && ch.mode != FanChannelMode::Auto
                    })
                    .map(|ch| ch.id.clone())
                    .collect();
                if ids.is_empty() {
                    self.show_toast("No eligible fan headers to change.", self.tokens().p.warm);
                    return Task::none();
                }
                let mut all_ok = true;
                for channel_id in ids {
                    if !self.send_engine(EngineCommand::SetFanChannelMode { channel_id, mode }) {
                        all_ok = false;
                        break;
                    }
                }
                if all_ok {
                    self.show_toast(
                        if enable_curve {
                            "Recognized fan headers switched to the Airglow curve"
                        } else {
                            "Motherboard fan headers returned to BIOS Auto"
                        },
                        0xa5dece,
                    );
                }
                Task::none()
            }
            Message::SetDesign(design) => {
                Arc::make_mut(&mut self.snapshot.config).settings.design = design;
                self.accent_hex_draft = format_hex_rgb(
                    self.snapshot
                        .config
                        .appearance
                        .accent_override
                        .unwrap_or_else(|| theme::hex_to_rgb_arr(snapshot_design_palette_brass(&self.snapshot))),
                );
                if self.uses_live_accent() {
                    self.live_accent.retarget(
                        self.snapshot.effective_scene.as_ref(),
                        design.palette().brass,
                        true,
                    );
                }
                self.sync_window_titlebar();
                if self.send_engine(EngineCommand::SetDesign(design)) {
                    self.show_toast(
                        format!("Theme: {}", design.label()),
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::SetTempUnit(unit) => {
                let prev = self.snapshot.config.settings.temp_unit;
                if prev != unit
                    && let Ok(val) = self.auto_temp_draft.trim().parse::<f32>()
                    && val.is_finite()
                {
                    let converted = match (prev, unit) {
                        (TempUnit::C, TempUnit::F) => (val * 9.0 / 5.0 + 32.0).round(),
                        (TempUnit::F, TempUnit::C) => ((val - 32.0) * 5.0 / 9.0).round(),
                        _ => val,
                    };
                    self.auto_temp_draft = format!("{}", converted as i32);
                }
                Arc::make_mut(&mut self.snapshot.config).settings.temp_unit = unit;
                self.send_engine(EngineCommand::SetTempUnit(unit));
                Task::none()
            }
            Message::ToggleStartWithWindows(enabled) => {
                self.send_engine(EngineCommand::SetStartWithWindows(enabled));
                Task::none()
            }
            Message::ToggleLightsOffSleep(enabled) => {
                let mut s = self.snapshot.config.settings.clone();
                s.lights_off_on_sleep = enabled;
                self.send_engine(EngineCommand::UpdateSettings(s));
                Task::none()
            }
            Message::ToggleLightsOffLock(enabled) => {
                let mut s = self.snapshot.config.settings.clone();
                s.lights_off_on_lock = enabled;
                self.send_engine(EngineCommand::UpdateSettings(s));
                Task::none()
            }
            Message::ToggleDemoMode(demo) => {
                let mut s = self.snapshot.config.settings.clone();
                s.demo_mode = demo;
                self.send_engine(EngineCommand::UpdateSettings(s));
                Task::none()
            }
            Message::SetLhmUrl(url) => {
                self.endpoint_drafts.lhm_url = url;
                Task::none()
            }
            Message::SetTariffDraft(raw) => {
                self.tariff_draft = raw.clone();
                if let Ok(val) = raw.trim().replace(',', ".").parse::<f32>()
                    && val.is_finite()
                    && (0.0..=10.0).contains(&val)
                {
                    let mut s = self.snapshot.config.settings.clone();
                    s.energy_price_eur_kwh = val;
                    self.send_engine(EngineCommand::UpdateSettings(s));
                }
                Task::none()
            }
            Message::ToggleOpenRgb(enabled) => {
                let mut s = self.snapshot.config.settings.clone();
                if enabled
                    && self
                        .endpoint_drafts
                        .changed(setup_ui::Endpoint::OpenRgb, &s)
                {
                    self.show_toast(
                        "Apply or revert the OpenRGB address first.",
                        self.tokens().p.warm,
                    );
                    return Task::none();
                }
                if enabled
                    && let Err(reason) = self
                        .endpoint_drafts
                        .validate(setup_ui::Endpoint::OpenRgb, false)
                {
                    self.show_toast(reason, self.tokens().p.warm);
                    return Task::none();
                }
                s.openrgb_enabled = enabled;
                if self.send_engine(EngineCommand::UpdateSettings(s.clone())) {
                    Arc::make_mut(&mut self.snapshot.config).settings = s;
                }
                Task::none()
            }
            Message::SetOpenRgbHost(host) => {
                self.endpoint_drafts.openrgb_host = host;
                Task::none()
            }
            Message::SetOpenRgbPort(raw) => {
                self.endpoint_drafts.openrgb_port = raw;
                Task::none()
            }
            Message::RevertEndpoint(endpoint) => {
                self.endpoint_drafts
                    .reset(endpoint, &self.snapshot.config.settings);
                Task::none()
            }
            Message::UseLocalEndpoint(endpoint) => {
                self.endpoint_drafts.reset(endpoint, &Default::default());
                Task::none()
            }
            Message::ApplyEndpoint(endpoint) => {
                if self.setup.busy && endpoint == setup_ui::Endpoint::Sensors {
                    self.show_toast("Wait for setup to finish before changing the sensor address.", self.tokens().p.warm);
                    return Task::none();
                }
                let mut settings = self.snapshot.config.settings.clone();
                if let Err(reason) = self.endpoint_drafts.apply_to(
                    endpoint,
                    &mut settings,
                    self.snapshot.fan_tune.stage.is_running(),
                ) {
                    self.show_toast(reason, self.tokens().p.warm);
                    return Task::none();
                }
                if settings != self.snapshot.config.settings {
                    if !self.send_engine(EngineCommand::UpdateSettings(settings.clone())) {
                        return Task::none();
                    }
                    Arc::make_mut(&mut self.snapshot.config).settings = settings;
                    self.show_toast("Address applied", self.current_accent_hex());
                }
                self.endpoint_drafts
                    .reset(endpoint, &self.snapshot.config.settings);
                Task::none()
            }
            Message::ToggleIpcServer(enabled) => {
                Arc::make_mut(&mut self.snapshot.config)
                    .settings
                    .ipc_enabled = enabled;
                if self.send_engine(EngineCommand::SetIpcEnabled(enabled)) {
                    self.show_toast(
                        if enabled {
                            "Local HTTP IPC enabled on 127.0.0.1:17421"
                        } else {
                            "Local HTTP IPC disabled"
                        },
                        self.current_accent_hex(),
                    );
                }
                Task::none()
            }
            Message::ImportPythonSettings => {
                self.sync_drafts_pending = true;
                if self.send_engine(EngineCommand::ImportPythonSettings) {
                    self.show_toast("Importing Python Airglow config…", self.current_accent_hex());
                }
                Task::none()
            }
            Message::ExportDiagnostics => {
                if self.send_engine(EngineCommand::ExportDiagnostics) {
                    self.show_toast("Diagnostics report saved", 0xa5dece);
                }
                Task::none()
            }
        }
    }

    pub fn view(&self, _window: window::Id) -> Element<'_, Message> {
        self.motion.stamp_ref(Instant::now());
        let design = self.snapshot.config.settings.design;
        let appr = &self.snapshot.config.appearance;
        theme::set_active_design(design);
        let t = self.tokens();
        theme::set_active_tokens(t);
        let p = t.p;
        let font = theme::ui_font(design);

        let backdrop: Element<'_, Message> = if t.chapters() {
            container(iced::widget::Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(iced::Background::Color(theme::rgb(p.ground))),
                    ..Default::default()
                }).into()
        } else if design == DesignId::Aurora {
            iced::widget::canvas(aurora_sky::AuroraSky {
                handle: self.backdrop_art.clone(),
                t: self.motion.seconds(),
                live: self.motion.ambient() && !self.compact_window,
                flare: self.motion.flare_level(),
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            image(&self.backdrop_art)
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Fill)
                .into()
        };
        let motes_animated = self.window_active_for_animation()
            && (self.is_live_preview_active()
                || (self.tab == Tab::Fans && appr.spinning_fans)
                || (self.tab == Tab::Settings
                    && self.settings_section == SettingsSection::Appearance));
        let motes_overlay: Option<Element<'_, Message>> =
            if appr.firefly_particles
                && !p.is_light
                && !t.chapters()
                && design != DesignId::Contrast
                && design != DesignId::Aurora
            {
                Some(
                    iced::widget::canvas(BackdropMotesCanvas {
                        design,
                        accent_override: appr.accent_override,
                        phase: self.anim_t,
                        show_grid: design != DesignId::Firefly,
                        animated: motes_animated,
                    })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into(),
                )
            } else {
                None
            };

        if self.compact_window {
            let mini = views::view_compact_companion(self, t, font);
            let mut layers: Vec<Element<'_, Message>> = Vec::with_capacity(4);
        layers.push(backdrop);
            if let Some(motes) = motes_overlay {
                layers.push(motes);
            }
            layers.push(mini);
            if let Some((msg, accent, _)) = &self.toast {
                layers.push(views_palette::view_toast_overlay(msg, *accent, t, font));
            }
            if self.palette_open {
                layers.push(views_palette::view_command_palette(self, t, font));
            }
            if self.show_shortcuts {
                layers.push(views_palette::view_shortcuts_sheet(self, t, font));
            }
            return stack(layers).width(Length::Fill).height(Length::Fill).into();
        }

        if self.theater_rig {
            let theater = views::view_theater_rig(self, t, font);
            let mut layers: Vec<Element<'_, Message>> = Vec::with_capacity(4);
        layers.push(backdrop);
            if let Some(motes) = motes_overlay {
                layers.push(motes);
            }
            layers.push(theater);
            if let Some((msg, accent, _)) = &self.toast {
                layers.push(views_palette::view_toast_overlay(msg, *accent, t, font));
            }
            if self.palette_open {
                layers.push(views_palette::view_command_palette(self, t, font));
            }
            if self.show_shortcuts {
                layers.push(views_palette::view_shortcuts_sheet(self, t, font));
            }
            return stack(layers).width(Length::Fill).height(Length::Fill).into();
        }

        let body: Element<'_, Message> = match self.tab {
            Tab::Overview => match self.setup_guide {
                Some(goal) => guide::view(self, t, font, goal),
                None => views::view_overview(self, t, font),
            },
            Tab::Lighting => views_lighting::view_lighting(self, t, font),
            Tab::Studio => views::view_studio(self, t, font),
            Tab::Fans => views_system::view_fans(self, t, font),
            Tab::Automations => views_system::view_automations(self, t, font),
            Tab::Devices if self.report.is_some() => report_ui::view(self, t, font),
            Tab::Devices if self.channel_setup.is_some() => channel_ui::view(self, t, font),
            Tab::Devices => views_system::view_devices(self, t, font),
            Tab::Settings => views_system::view_settings(self, t, font),
        };

        let mut banner_col = column![].spacing(t.sp(8));
        let mut has_banners = false;

        if launch_flags().preview && t.chapters() {
            has_banners = true;
            banner_col = banner_col.push(chapters::preview_line(self, t));
        } else if launch_flags().preview {
            has_banners = true;
            banner_col = banner_col.push(
                container(
                    row![
                        text("Preview").size(12.5).font(theme::ui_semibold(design)),
                        text(if self.snapshot.config.settings.demo_mode {
                            "Sample temperatures. Hardware output is off. Changes stay in your preview profile."
                        } else {
                            "Hardware output is off. Changes stay in your preview profile."
                        })
                            .size(12).font(font).width(Length::Fill),
                        button(text("Exit preview").size(11.5).font(font))
                            .padding([4, 10]).class(theme::btn_secondary_cls(false))
                            .on_press(Message::QuitApp),
                    ].spacing(10).align_y(Alignment::Center)
                ).padding([6, 12]).style(theme::banner_style(t, t.data_primary))
            );
        }

        // Hardware engine failure banner (highest priority)
        if let Some(dead_banner) = views::view_engine_dead_banner(self, t, font) {
            has_banners = true;
            banner_col = banner_col.push(dead_banner);
        }

        // Corrupt config recovery warning banner
        if let Some(corrupt_banner) = views::view_corrupt_config_banner(self, t, font) {
            has_banners = true;
            banner_col = banner_col.push(corrupt_banner);
        }

        // Thermal safety override banner
        if let Some(safety_banner) = views::view_safety_override_banner(self, t, font) {
            has_banners = true;
            banner_col = banner_col.push(safety_banner);
        }

        // Never elevate automatically at sign-in. This one action is only
        // offered after a reboot in the account that started hardware setup.
        if cfg!(windows)
            && !launch_flags().preview
            && !self.snapshot.config.settings.demo_mode
            && !airglow_core::engine::hardware_output_disabled()
            && !(self.tab == Tab::Settings
                && self.settings_section == SettingsSection::SensorsDevices)
            && self.setup.continuation() == setup::SetupContinuation::Ready
            && self.setup.can_install()
        {
            has_banners = true;
            banner_col = banner_col.push(
                container(
                    row![
                        text("Finish hardware setup with the included files. Windows will ask for administrator approval.")
                            .size(13)
                            .font(font)
                            .width(Length::Fill),
                        button(text("Finish setup").size(12).font(theme::ui_semibold(design)))
                            .padding([7, 14])
                            .style(theme::btn_primary(t))
                            .on_press(Message::RunFullSetup),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([10, 14])
                .style(theme::banner_style(t, t.data_primary)),
            );
        }

        // Update check / download error banner
        if let Some(update_err_banner) = views::view_update_error_banner(self, t, font) {
            has_banners = true;
            banner_col = banner_col.push(update_err_banner);
        }

        // Update available / ready-to-restart banner (user-initiated, dismissible per version)
        if let Some(update_banner) = views::view_update_available_banner(self, t, font) {
            has_banners = true;
            banner_col = banner_col.push(update_banner);
        }

        // Trial profile Keep / Revert banner
        if let Some(trial) = &self.snapshot.trial {
            has_banners = true;
            banner_col = banner_col.push(
                container(
                    row![
                        text(format!("Trying profile \"{}\"", trial.preset_name))
                            .size(13)
                            .font(theme::ui_semibold(design))
                            .color(theme::rgb(p.brass_hi)),
                        text("— previewing without overwriting your saved settings.")
                            .size(12)
                            .font(font)
                            .color(theme::rgb(p.ink_2)),
                        Space::new().width(Length::Fill),
                        button(text("Keep").size(12).font(theme::ui_semibold(design)))
                            .padding([6, 14])
                            .style(theme::btn_primary(t))
                            .on_press(Message::KeepTrial),
                        button(text("Revert").size(12).font(font))
                            .padding([6, 14])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::RevertTrial),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([10, 14])
                .style(theme::banner_style(t, p.brass)),
            );
        }

        // Global status notice banner
        if let Some(notice) = &self.snapshot.last_notice {
            has_banners = true;
            banner_col = banner_col.push(
                container(
                    row![
                        text(notice)
                            .size(12)
                            .font(font)
                            .color(theme::rgb(p.ink))
                            .width(Length::Fill),
                        button(text("Dismiss").size(11).font(font))
                            .padding([4, 10])
                            .class(theme::btn_secondary_cls(false))
                            .on_press(Message::ClearNotice),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(theme::banner_style(t, p.ok)),
            );
        }

        let main_stage: Element<'_, Message> = if self.tab == Tab::Overview {
            let mut content_col = column![].spacing(t.sp(12));
            if has_banners {
                content_col = content_col.push(banner_col);
            }
            content_col = content_col.push(body);

            let side_pad: u16 = if self.window_size.width < 720.0 {
                14
            } else {
                28
            };
            let vert_pad: u16 = 10;
            let responsive_inner: Element<'_, Message> = if self.snapshot.config.fullscreen_fill_width {
                container(content_col)
                    .padding([vert_pad, side_pad])
                    .width(Length::Fill)
                    .into()
            } else {
                container(
                    container(content_col)
                        .max_width(2400.0)
                        .width(Length::Fill),
                )
                .padding([vert_pad, side_pad])
                .center_x(Length::Fill)
                .width(Length::Fill)
                .into()
            };

            theme::styled_scrollable(responsive_inner, t)
                .id(iced::widget::Id::new("overview-content"))
                .height(Length::Fill)
                .into()
        } else {
            let mut stage_col = column![].spacing(0).width(Length::Fill).height(Length::Fill);
            if has_banners {
                stage_col = stage_col.push(
                    container(banner_col)
                        .padding([10, 26])
                        .width(Length::Fill),
                );
            }
            stage_col = stage_col.push(body);
            stage_col.into()
        };

        let page_p = self.motion.page();
        let (lift, veil_color) = if t.chapters() {
            (0.0, None)
        } else if page_p < 0.999 {
            let ground = theme::rgb(p.ground);
            (
                (1.0 - page_p) * 18.0,
                Some(iced::Color {
                    a: (1.0 - page_p) * 0.6,
                    ..ground
                }),
            )
        } else {
            (0.0, None)
        };
        // Keep a single stable wrapper type across transition boundaries so Iced never
        // discards the tab's widget Tree, scroll offsets, or canvas caches when page_p lands.
        let main_stage: Element<'_, Message> = Element::new(PageTransition {
            child: main_stage,
            lift,
            veil_color,
        });
        let main_stage = if t.chapters() {
            chapters::page(self, t, main_stage)
        } else {
            main_stage
        };

        let rail = shell::rail_mode(self);
        let nav: Element<'_, Message> = if rail {
            shell::view_rail(self, t, font)
        } else {
            shell::view_sidebar(self, t, font)
        };
        let nav_edge_col = if t.glass {
            theme::glass_fill(0.07)
        } else if t.design == DesignId::Contrast {
            theme::rgb(p.line)
        } else {
            theme::rgb(t.appbar_border)
        };
        let nav_edge = views::rule_line(nav_edge_col, false);
        let base: Element<'_, Message> = container(
            row![nav, nav_edge, main_stage]
                .spacing(0)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::window_ground_style(t))
        .into();

        let mut layers: Vec<Element<'_, Message>> = Vec::with_capacity(4);
        layers.push(backdrop);
        if let Some(motes) = motes_overlay {
            layers.push(motes);
        }
        layers.push(base);

        let ov = self.motion.overlay();
        let rise = |el, dy, dx| motion_rise(el, ov, dy, dx);
        let peeking = rail && self.sidebar_peek;
        if peeking {
            layers.push(rise(shell::view_peek(self, t, font), 0.0, -28.0));
        }
        if self.profile_menu_open {
            let (left, top) = if rail && !peeking {
                (shell::RAIL_W + 8.0, 52.0)
            } else {
                (10.0, 104.0)
            };
            layers.push(rise(shell::view_profile_menu(self, t, font, left, top), -8.0, 0.0));
        }

        if let Some((msg, accent, _)) = &self.toast {
            layers.push(motion_rise(
                views_palette::view_toast(self, msg, *accent, t, font),
                self.motion.toast(),
                26.0,
                0.0,
            ));
        }

        if self.palette_open {
            layers.push(rise(views_palette::view_command_palette(self, t, font), 14.0, 0.0));
        }

        if self.show_shortcuts {
            layers.push(rise(views_palette::view_shortcuts_sheet(self, t, font), 14.0, 0.0));
        }

        if let Some(pending) = &self.review {
            layers.push(pending.view(self, t, font));
        }

        stack(layers).width(Length::Fill).height(Length::Fill).into()
    }
}

/// Slides a floating layer in from `(dx, dy)` while `progress` runs 0 → 1 without ever
/// changing the wrapper widget type (preserving child widget Trees and text_input focus).
fn motion_rise<'a>(el: Element<'a, Message>, progress: f32, dy: f32, dx: f32) -> Element<'a, Message> {
    let offset = if progress >= 0.999 {
        iced::Vector::ZERO
    } else {
        iced::Vector::new((1.0 - progress) * dx, (1.0 - progress) * dy)
    };
    Element::new(MotionSlide { child: el, offset })
}

struct PageTransition<'a, Message> {
    child: Element<'a, Message>,
    lift: f32,
    veil_color: Option<iced::Color>,
}

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer>
    for PageTransition<'_, Message>
{
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        if self.lift > 0.01 {
            let max = limits.max();
            let node = self
                .child
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
                .move_to(Point::new(0.0, self.lift));
            iced::advanced::layout::Node::with_children(max, vec![node])
        } else {
            let node = self
                .child
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits);
            let size = node.size();
            iced::advanced::layout::Node::with_children(size, vec![node])
        }
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        if let Some(child_layout) = layout.children().next() {
            self.child.as_widget_mut().operate(
                &mut tree.children[0],
                child_layout,
                renderer,
                operation,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        if let Some(child_layout) = layout.children().next() {
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        layout
            .children()
            .next()
            .map(|child_layout| {
                self.child.as_widget().mouse_interaction(
                    &tree.children[0],
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        if let Some(child_layout) = layout.children().next() {
            self.child.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
        }
        if let Some(veil) = self.veil_color {
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds: layout.bounds(),
                    border: iced::Border::default(),
                    shadow: iced::Shadow::default(),
                    snap: false,
                },
                iced::Background::Color(veil),
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let child_layout = layout.children().next()?;
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }
}

struct MotionSlide<'a, Message> {
    child: Element<'a, Message>,
    offset: iced::Vector,
}

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer> for MotionSlide<'_, Message> {
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        let shifted_cursor = if self.offset == iced::Vector::ZERO {
            cursor
        } else {
            cursor.position().map_or(cursor, |p| {
                iced::mouse::Cursor::Available(Point::new(
                    p.x - self.offset.x,
                    p.y - self.offset.y,
                ))
            })
        };
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            shifted_cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        let shifted_cursor = if self.offset == iced::Vector::ZERO {
            cursor
        } else {
            cursor.position().map_or(cursor, |p| {
                iced::mouse::Cursor::Available(Point::new(
                    p.x - self.offset.x,
                    p.y - self.offset.y,
                ))
            })
        };
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            shifted_cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        if self.offset == iced::Vector::ZERO {
            self.child.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        } else {
            let local_vp = iced::Rectangle {
                x: viewport.x - self.offset.x,
                y: viewport.y - self.offset.y,
                width: viewport.width,
                height: viewport.height,
            };
            let shifted_cursor = cursor.position().map_or(cursor, |p| {
                iced::mouse::Cursor::Available(Point::new(
                    p.x - self.offset.x,
                    p.y - self.offset.y,
                ))
            });
            renderer.with_translation(self.offset, |r| {
                self.child.as_widget().draw(
                    &tree.children[0],
                    r,
                    theme,
                    style,
                    layout,
                    shifted_cursor,
                    &local_vp,
                );
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation + self.offset,
        )
    }
}

#[derive(Default)]
struct UnfocusAllOp;

impl iced::advanced::widget::Operation for UnfocusAllOp {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation),
    ) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        _bounds: iced::Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if state.is_focused() {
            state.unfocus();
        }
    }
}

fn unfocus_all_widgets_task() -> Task<Message> {
    iced::advanced::widget::operate(UnfocusAllOp).discard()
}

#[derive(Default)]
struct CheckAnyTextInputFocusedOp {
    focused: bool,
}

impl iced::advanced::widget::Operation<bool> for CheckAnyTextInputFocusedOp {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<bool>),
    ) {
        operate(self);
    }

    fn focusable(
        &mut self,
        id: Option<&iced::advanced::widget::Id>,
        _bounds: iced::Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if state.is_focused() && id != Some(views::pill_toggle_focus_id())
            && !id.is_some_and(chapters::channel::is_row)
        {
            self.focused = true;
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<bool> {
        iced::advanced::widget::operation::Outcome::Some(self.focused)
    }
}

fn check_any_text_input_focused_task() -> Task<Message> {
    iced::advanced::widget::operate(CheckAnyTextInputFocusedOp::default())
        .map(Message::TextInputFocusSynced)
}

/// Latest main-window position from `window::Event::Moved` that the app has not read yet.
///
/// Windows sends a move event for every mouse step while the title bar is dragged. Each message
/// makes iced rebuild and present a frame, and the drag loop runs on the same thread, so it
/// waited for every present and the window trailed the cursor. Moves are parked here instead:
/// only the first one after a flush becomes a message (to start the save debounce), and
/// `flush_window_state` takes the newest position.
static PENDING_WINDOW_POS: Mutex<Option<(window::Id, Point)>> = Mutex::new(None);
static TRACKED_MAIN_WINDOW: Mutex<Option<window::Id>> = Mutex::new(None);

fn set_tracked_main_window(id: Option<window::Id>) {
    *TRACKED_MAIN_WINDOW
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = id;
}

/// Parks a move for the tracked main window and says whether it is the first since the last flush.
fn park_window_pos(win: window::Id, pos: Point) -> bool {
    let tracked = *TRACKED_MAIN_WINDOW
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if tracked.is_some_and(|main_id| main_id != win) {
        return false;
    }
    let mut pending = PENDING_WINDOW_POS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    pending.replace((win, pos)).is_none()
}

fn take_pending_window_pos() -> Option<(window::Id, Point)> {
    PENDING_WINDOW_POS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

fn scroll_to_top(id: &'static str) -> Task<Message> {
    operation::scroll_to(iced::widget::Id::new(id), operation::AbsoluteOffset { x: 0.0, y: 0.0 })
}

fn handle_iced_event(
    ev: Event,
    status: iced::event::Status,
    win: window::Id,
) -> Option<Message> {
    match ev {
        Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested(win)),
        Event::Window(window::Event::Closed) => Some(Message::WindowClosed(win)),
        Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(win, size)),
        Event::Window(window::Event::Rescaled(scale)) => Some(Message::WindowRescaled(win, scale)),
        Event::Window(window::Event::Moved(pos)) => {
            park_window_pos(win, pos).then_some(Message::WindowMoved(win))
        }
        Event::Window(window::Event::Focused) => Some(Message::WindowFocusChanged(true)),
        Event::Window(window::Event::Unfocused) => Some(Message::WindowFocusChanged(false)),
        Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))
        | Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
            Some(Message::WindowPointerPressed)
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
            keyboard::Key::Named(keyboard::key::Named::Tab)
                if status == iced::event::Status::Ignored
                    && !modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo() =>
            {
                Some(Message::FocusTab(modifiers.shift()))
            }
            keyboard::Key::Named(keyboard::key::Named::F11) => {
                if modifiers.shift() {
                    Some(Message::ToggleTheaterRig)
                } else {
                    Some(Message::ToggleFullscreen)
                }
            }
            keyboard::Key::Character(ref ch)
                if modifiers.command() && status == iced::event::Status::Ignored =>
            {
                match ch.to_ascii_lowercase().as_str() {
                    "k" => Some(Message::ToggleCommandPalette),
                    "b" => Some(Message::ToggleSidebar),
                    "m" => Some(Message::ToggleCompactMode),
                    "/" => Some(Message::ToggleShortcuts),
                    "+" | "=" => Some(Message::StepUiScale(1)),
                    "-" | "_" => Some(Message::StepUiScale(-1)),
                    "0" => Some(Message::StepUiScale(0)),
                    "z" if modifiers.shift() => Some(Message::ShortcutStudioRedo),
                    "z" => Some(Message::ShortcutStudioUndo),
                    "y" => Some(Message::ShortcutStudioRedo),
                    "1" => Some(Message::CtrlTabShortcut(Tab::Overview)),
                    "2" => Some(Message::CtrlTabShortcut(Tab::Lighting)),
                    "3" => Some(Message::CtrlTabShortcut(Tab::Studio)),
                    "4" => Some(Message::CtrlTabShortcut(Tab::Fans)),
                    "5" => Some(Message::CtrlTabShortcut(Tab::Automations)),
                    "6" => Some(Message::CtrlTabShortcut(Tab::Devices)),
                    "7" => Some(Message::CtrlTabShortcut(Tab::Settings)),
                    _ => None,
                }
            }
            keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::EscapePressed),
            keyboard::Key::Named(
                dir @ (keyboard::key::Named::ArrowLeft | keyboard::key::Named::ArrowRight),
            ) if status == iced::event::Status::Ignored && modifiers.is_empty() => Some(
                Message::CycleSetupGoal(dir == keyboard::key::Named::ArrowRight),
            ),
            keyboard::Key::Named(keyboard::key::Named::ArrowDown)
                if status == iced::event::Status::Ignored =>
            {
                Some(Message::PaletteMoveSelection(1))
            }
            keyboard::Key::Named(keyboard::key::Named::ArrowUp)
                if status == iced::event::Status::Ignored =>
            {
                Some(Message::PaletteMoveSelection(-1))
            }
            keyboard::Key::Named(keyboard::key::Named::Enter)
                if status == iced::event::Status::Ignored =>
            {
                Some(Message::PaletteExecuteIfOpen)
            }
            keyboard::Key::Character(ref ch)
                if status == iced::event::Status::Ignored
                    && !modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo() =>
            {
                match ch.as_str() {
                    "?" => Some(Message::ShortcutQuestionKey),
                    "1" => Some(Message::DigitTabShortcut(Tab::Overview)),
                    "2" => Some(Message::DigitTabShortcut(Tab::Lighting)),
                    "3" => Some(Message::DigitTabShortcut(Tab::Studio)),
                    "4" => Some(Message::DigitTabShortcut(Tab::Fans)),
                    "5" => Some(Message::DigitTabShortcut(Tab::Automations)),
                    "6" => Some(Message::DigitTabShortcut(Tab::Devices)),
                    "7" => Some(Message::DigitTabShortcut(Tab::Settings)),
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn compute_hist_summary(history: &[f32], max_samples: usize) -> Option<HistSummary> {
    if history.is_empty() {
        return None;
    }
    let slice = if history.len() > max_samples {
        &history[history.len() - max_samples..]
    } else {
        history
    };
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut any = false;
    for &v in slice {
        if v.is_finite() {
            if v < min {
                min = v;
            }
            if v > max {
                max = v;
            }
            any = true;
        }
    }
    if !any {
        return None;
    }
    Some(HistSummary { min, max })
}

/// Designs whose accent follows the colour the rig is showing.
pub fn follows_live_accent(design: DesignId) -> bool {
    matches!(design, DesignId::Aurora | DesignId::Nightlight)
}

fn snapshot_design_palette_brass(snapshot: &EngineSnapshot) -> u32 {
    snapshot.config.settings.design.palette_for(snapshot.config.appearance.chapters_dark).brass
}

fn parse_tab_name(raw: &str) -> Option<Tab> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "overview" | "home" => Some(Tab::Overview),
        "lighting" | "lights" => Some(Tab::Lighting),
        "studio" => Some(Tab::Studio),
        "fans" | "cooling" => Some(Tab::Fans),
        "automations" | "rules" => Some(Tab::Automations),
        "devices" | "hardware" => Some(Tab::Devices),
        "settings" | "appearance" => Some(Tab::Settings),
        _ => None,
    }
}

fn parse_settings_section(raw: &str) -> Option<SettingsSection> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "appearance" | "design" | "theme" => Some(SettingsSection::Appearance),
        "updates" | "about" | "update" => Some(SettingsSection::Updates),
        "general" | "telemetry" => Some(SettingsSection::General),
        "lighting" | "cooling" | "lighting-cooling" => Some(SettingsSection::LightingCooling),
        "sensors" | "devices" | "sensors-devices" => Some(SettingsSection::SensorsDevices),
        "backup" | "diagnostics" | "tools" => Some(SettingsSection::BackupDiagnostics),
        _ => None,
    }
}

/// Preview permits editing a sample rig. Keep machine-wide actions and new
/// connections unavailable, including those invoked through the command palette.
fn preview_blocks(message: &Message) -> bool {
    matches!(
        message,
        Message::RunFullSetup
            | Message::RequestBackendRemoval
            | Message::UninstallBackend
            | Message::ToggleStartWithWindows(_)
            | Message::ToggleGlobalHotkeys(_)
            | Message::ToggleMinimizeToTray(_)
            | Message::ToggleIpcServer(_)
            | Message::ToggleOpenRgb(_)
            | Message::RescanHardware
            | Message::Usb(_)
            | Message::IdentifyZone(_)
            | Message::RediscoverZones
            | Message::ApplyEndpoint(_)
            | Message::StartFanTune
            | Message::CheckForUpdates
            | Message::DownloadAndStageUpdate
            | Message::ApplyStagedUpdateAndRestart
            | Message::SetUpdateChannel(_)
            | Message::ToggleAutoCheckUpdates(_)
            | Message::ImportPythonSettings
            | Message::SelectRecoveryBackup
            | Message::ImportRigBundle
            | Message::OpenConfigFolder
            | Message::ReviewDeviceAction(Some(DeviceAction::ForceClose(_)))
            | Message::ConfirmDeviceAction(DeviceAction::ForceClose(_))
    )
}

struct LaunchFlags {
    tab: Tab,
    tab_explicit: bool,
    arrange: bool,
    setup_guide: bool,
    preview: bool,
    palette_open: bool,
    palette_query: String,
    customize_open: bool,
    compact_window: bool,
    show_shortcuts: bool,
    fullscreen: bool,
    maximized: bool,
    minimized: bool,
    theater_rig: bool,
    edit_tiles: bool,
    add_tile: bool,
    settings_section: SettingsSection,
    check_updates: bool,
    background: bool,
    profile_menu: bool,
    sidebar_peek: bool,
}

impl LaunchFlags {
    fn show_guide(&self, fresh: bool) -> bool {
        (self.setup_guide || (fresh && !self.preview))
            && !self.tab_explicit
            && !self.background
            && !self.minimized
            && !self.compact_window
            && !self.theater_rig
            && !self.customize_open
            && !self.edit_tiles
            && !self.profile_menu
            && !self.palette_open
            && !self.show_shortcuts
            && !self.sidebar_peek
    }
}

fn parse_launch_flags_from<I: IntoIterator<Item = String>>(iter: I) -> LaunchFlags {
    let mut flags = LaunchFlags {
        arrange: false,
        tab: Tab::Overview,
        tab_explicit: false,
        setup_guide: false,
        preview: false,
        palette_open: false,
        palette_query: String::new(),
        customize_open: false,
        compact_window: false,
        show_shortcuts: false,
        fullscreen: false,
        maximized: false,
        minimized: false,
        theater_rig: false,
        edit_tiles: false,
        add_tile: false,
        settings_section: SettingsSection::Appearance,
        check_updates: false,
        background: false,
        profile_menu: false,
        sidebar_peek: false,
    };
    // Keep --preview effective even when a preceding option is missing a value.
    let mut preview = false;
    let mut args = iter
        .into_iter()
        .inspect(|arg| preview |= arg == "--preview");
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--tab=")
            && let Some(tab) = parse_tab_name(val)
        {
            flags.tab = tab;
            flags.tab_explicit = true;
        } else if arg == "--tab"
            && let Some(val) = args.next()
            && let Some(tab) = parse_tab_name(&val)
        {
            flags.tab = tab;
            flags.tab_explicit = true;
        } else if let Some(val) = arg.strip_prefix("--settings-section=")
            && let Some(sec) = parse_settings_section(val)
        {
            flags.tab = Tab::Settings;
            flags.tab_explicit = true;
            flags.settings_section = sec;
        } else if arg == "--settings-section"
            && let Some(val) = args.next()
            && let Some(sec) = parse_settings_section(&val)
        {
            flags.tab = Tab::Settings;
            flags.tab_explicit = true;
            flags.settings_section = sec;
        } else if arg == "--arrange" {
            flags.arrange = true;
            flags.tab = Tab::Lighting;
            flags.tab_explicit = true;
        } else if arg == "--setup-guide" {
            flags.setup_guide = true;
        } else if arg == "--palette" {
            flags.palette_open = true;
        } else if let Some(val) = arg.strip_prefix("--palette-query=") {
            flags.palette_open = true;
            flags.palette_query = val.to_string();
        } else if arg == "--palette-query"
            && let Some(val) = args.next()
        {
            flags.palette_open = true;
            flags.palette_query = val;
        } else if arg == "--customize" {
            flags.customize_open = true;
        } else if arg == "--compact" {
            flags.compact_window = true;
        } else if arg == "--shortcuts" {
            flags.show_shortcuts = true;
        } else if arg == "--fullscreen" {
            flags.fullscreen = true;
        } else if arg == "--maximized" {
            flags.maximized = true;
        } else if arg == "--minimized" || arg == "-minimized" {
            flags.minimized = true;
        } else if arg == "--theater" {
            flags.theater_rig = true;
        } else if arg == "--edit-tiles" {
            flags.edit_tiles = true;
        } else if arg == "--add-tile" {
            flags.edit_tiles = true;
            flags.add_tile = true;
        } else if arg == "--check-updates" {
            flags.check_updates = true;
        } else if arg == "--background" {
            flags.background = true;
        } else if arg == "--profile-menu" {
            flags.profile_menu = true;
        } else if arg == "--sidebar-peek" {
            flags.sidebar_peek = true;
        }
    }
    flags.preview = preview;
    flags
}

fn parse_launch_flags() -> LaunchFlags {
    let mut flags = parse_launch_flags_from(std::env::args().skip(1));
    if flags.tab == Tab::Overview
        && let Ok(env_tab) = std::env::var("AIRGLOW_TAB")
        && let Some(tab) = parse_tab_name(&env_tab)
    {
        flags.tab = tab;
        flags.tab_explicit = true;
    }
    if let Ok(env_sec) = std::env::var("AIRGLOW_SETTINGS_SECTION")
        && let Some(sec) = parse_settings_section(&env_sec)
    {
        flags.tab = Tab::Settings;
        flags.tab_explicit = true;
        flags.settings_section = sec;
    }
    if !flags.palette_open
        && std::env::var("AIRGLOW_PALETTE")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.palette_open = true;
    }
    if flags.palette_query.is_empty()
        && let Ok(q) = std::env::var("AIRGLOW_PALETTE_QUERY")
        && !q.is_empty()
    {
        flags.palette_open = true;
        flags.palette_query = q;
    }
    if !flags.customize_open
        && std::env::var("AIRGLOW_CUSTOMIZE")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.customize_open = true;
    }
    if !flags.compact_window
        && std::env::var("AIRGLOW_COMPACT")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.compact_window = true;
    }
    if !flags.fullscreen
        && std::env::var("AIRGLOW_FULLSCREEN")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.fullscreen = true;
    }
    if !flags.maximized
        && std::env::var("AIRGLOW_MAXIMIZED")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.maximized = true;
    }
    if !flags.theater_rig
        && std::env::var("AIRGLOW_THEATER")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.theater_rig = true;
    }
    if !flags.edit_tiles
        && std::env::var("AIRGLOW_EDIT_TILES")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.edit_tiles = true;
    }
    if !flags.add_tile
        && std::env::var("AIRGLOW_ADD_TILE")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.edit_tiles = true;
        flags.add_tile = true;
    }
    if !flags.check_updates
        && std::env::var("AIRGLOW_CHECK_UPDATES")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.check_updates = true;
    }
    if !flags.background
        && std::env::var("AIRGLOW_BACKGROUND")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.background = true;
    }
    if !flags.minimized
        && std::env::var("AIRGLOW_MINIMIZED")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        flags.minimized = true;
    }
    if flags.preview || airglow_core::engine::preview_mode() {
        flags.preview = true;
        flags.check_updates = false;
        flags.background = false;
        flags.minimized = false;
    }
    flags
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct SystemTimeWin {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[cfg(windows)]
fn read_local_system_time() -> SystemTimeWin {
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin::default();
    unsafe { GetLocalTime(&mut st) };
    st
}

#[cfg(target_os = "linux")]
fn read_local_system_time() -> airglow_core::automations::LocalTime {
    airglow_core::automations::local_time().unwrap_or_default()
}

#[cfg(any(windows, target_os = "linux"))]
fn local_clock_key() -> (u16, u16, u16, u16) {
    let st = read_local_system_time();
    (st.year, st.month, st.day, st.hour * 60 + st.minute)
}

#[cfg(any(windows, target_os = "linux"))]
fn local_clock_strings_with_key() -> ((u16, u16, u16, u16), String, String) {
    let st = read_local_system_time();
    let dow = match st.day_of_week {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    };
    let mon = match st.month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    (
        (st.year, st.month, st.day, st.hour * 60 + st.minute),
        format!("{:02}:{:02}", st.hour, st.minute),
        format!("{dow}, {mon} {:02}", st.day),
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
fn local_clock_key() -> (u16, u16, u16, u16) {
    let mins = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 60)
        .unwrap_or(0);
    let day = (mins / 1440) as u16;
    let m = (mins % 1440) as u16;
    (0, 0, day, m)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn local_clock_strings_with_key() -> ((u16, u16, u16, u16), String, String) {
    let key = local_clock_key();
    let h = key.3 / 60;
    let m = key.3 % 60;
    (key, format!("{h:02}:{m:02}"), "Local time".to_string())
}

fn parse_hhmm(raw: &str) -> Option<(u8, u8)> {
    let (h, m) = raw.trim().split_once(':')?;
    let hh = h.trim().parse::<u8>().ok()?;
    let mm = m.trim().parse::<u8>().ok()?;
    if hh < 24 && mm < 60 {
        Some((hh, mm))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowOpenDecision {
    RestoreExisting(window::Id),
    WaitForPending,
    OpenNew,
}

fn decide_main_window_open(
    main_window: Option<window::Id>,
    pending_window: &mut Option<(window::Id, Instant)>,
    now: Instant,
) -> WindowOpenDecision {
    if let Some(id) = main_window {
        *pending_window = None;
        return WindowOpenDecision::RestoreExisting(id);
    }
    if let Some((_, started_at)) = *pending_window {
        if now.saturating_duration_since(started_at) < PENDING_WINDOW_TIMEOUT {
            return WindowOpenDecision::WaitForPending;
        }
        *pending_window = None;
    }
    WindowOpenDecision::OpenNew
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowOpenedDecision {
    Accept,
    CloseDuplicateAndFocus(window::Id),
    CloseStale,
}

fn decide_window_opened(
    main_window: Option<window::Id>,
    pending_window: &mut Option<(window::Id, Instant)>,
    opened_id: window::Id,
) -> WindowOpenedDecision {
    if let Some(existing) = main_window
        && existing != opened_id
    {
        if pending_window.is_some_and(|(pid, _)| pid == opened_id) {
            *pending_window = None;
        }
        return WindowOpenedDecision::CloseDuplicateAndFocus(existing);
    }
    if let Some((expected, _)) = *pending_window {
        if expected == opened_id {
            *pending_window = None;
        } else {
            return WindowOpenedDecision::CloseStale;
        }
    }
    WindowOpenedDecision::Accept
}

/// `maximized` creates the window already maximized. Maximizing after it opens showed the
/// restored window for a moment first, which looked like a second window flashing up.
fn open_main_window(
    maximized: bool,
    size: Size,
    position: window::Position,
) -> (window::Id, Task<Message>) {
    let icon = brand::cached_app_window_icon();
    let (id, task) = window::open(window::Settings {
        size,
        maximized,
        position,
        min_size: Some(Size::new(390.0, 370.0)),
        icon,
        exit_on_close_request: false,
        ..window::Settings::default()
    });
    (id, task.map(Message::WindowOpened))
}

fn initial_fullscreen(launch_fullscreen: bool, compact_window: bool) -> bool {
    launch_fullscreen && !compact_window
}

static NEXT_AUTOMATION_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn loaded_studio_name(snapshot: &EngineSnapshot) -> String {
    snapshot
        .config
        .studio_effects
        .iter()
        .find(|effect| snapshot.config.scene.active_studio_effect.as_deref() == Some(&effect.id))
        .map(|effect| effect.name.clone())
        .unwrap_or_default()
}

fn next_automation_id(prefix: &str, tick_count: u64) -> String {
    let seq = NEXT_AUTOMATION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{prefix}-{tick_count}-{seq}")
}

fn apply_cool_temp_threshold(cool_v: u8, current_hot: u8) -> (u8, u8) {
    let cool = cool_v.clamp(20, 75);
    let hot = current_hot.clamp(40, 100).max(cool.saturating_add(1));
    (cool, hot)
}

fn apply_hot_temp_threshold(current_cool: u8, hot_v: u8) -> (u8, u8) {
    let hot = hot_v.clamp(40, 100);
    let cool = current_cool.clamp(20, 75).min(hot.saturating_sub(1));
    (cool, hot)
}

#[cfg(test)]
mod tests {
    use super::{PulseSpan, Tab, parse_hhmm, parse_launch_flags_from, parse_tab_name};

    #[test]
    fn first_run_guide_respects_saved_profiles_and_explicit_routes() {
        let flags = parse_launch_flags_from([]);
        assert!(flags.show_guide(true));
        assert!(!flags.show_guide(false));
        assert!(parse_launch_flags_from(["--setup-guide".into()]).show_guide(false));
        for arg in [
            "--tab=overview",
            "--tab=fans",
            "--settings-section=sensors",
            "--palette",
            "--customize",
            "--add-tile",
            "--compact",
            "--background",
            "--minimized",
            "--shortcuts",
            "--theater",
            "--profile-menu",
            "--sidebar-peek",
        ] {
            let f = parse_launch_flags_from(["--setup-guide".into(), arg.into()]);
            assert!(!f.show_guide(true), "guide took over {arg}");
        }
    }

    #[test]
    fn preview_switch_and_machine_actions_cannot_be_swallowed_by_navigation() {
        use super::{DeviceAction, Message, preview_blocks};
        for prefix in [
            "--tab",
            "--settings-section",
            "--palette-query",
            "--setup-guide",
        ] {
            let flags = parse_launch_flags_from([prefix.into(), "--preview".into()]);
            assert!(flags.preview);
        }
        let preview = parse_launch_flags_from(["--preview".into()]);
        assert!(!preview.show_guide(true));
        assert!(!preview.show_guide(false));
        assert!(parse_launch_flags_from(["--preview".into(), "--setup-guide".into()]).show_guide(true));
        for action in [
            Message::RunFullSetup,
            Message::UninstallBackend,
            Message::StartFanTune,
            Message::ToggleOpenRgb(true),
            Message::ToggleIpcServer(true),
            Message::ToggleGlobalHotkeys(true),
            Message::ToggleStartWithWindows(true),
            Message::SetUpdateChannel(airglow_core::config::UpdateChannel::Beta),
            Message::DownloadAndStageUpdate,
            Message::ConfirmDeviceAction(DeviceAction::ForceClose("test".into())),
        ] {
            assert!(preview_blocks(&action));
        }
        assert!(!preview_blocks(&Message::SelectTab(Tab::Lighting)));
        assert!(!preview_blocks(&Message::OpenPcLayout));
        assert!(!preview_blocks(&Message::SetOpenRgbHost(
            "localhost".into()
        )));
    }

    #[test]
    fn parses_cli_overlay_flags() {
        let f = parse_launch_flags_from(
            [
                "--tab=settings",
                "--palette",
                "--palette-query=aurora",
                "--customize",
                "--compact",
            ]
            .into_iter()
            .map(String::from),
        );
        assert_eq!(f.tab, Tab::Settings);
        assert!(f.palette_open);
        assert_eq!(f.palette_query, "aurora");
        assert!(f.customize_open);
        assert!(f.compact_window);
    }

    #[test]
    fn parses_valid_and_rejects_invalid_hhmm() {
        assert_eq!(parse_hhmm("23:00"), Some((23, 0)));
        assert_eq!(parse_hhmm("07:45"), Some((7, 45)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("invalid"), None);
    }

    #[test]
    fn parses_cli_tab_names() {
        assert_eq!(parse_tab_name("overview"), Some(Tab::Overview));
        assert_eq!(parse_tab_name("Lighting"), Some(Tab::Lighting));
        assert_eq!(parse_tab_name("studio"), Some(Tab::Studio));
        assert_eq!(parse_tab_name("fans"), Some(Tab::Fans));
        assert_eq!(parse_tab_name("automations"), Some(Tab::Automations));
        assert_eq!(parse_tab_name("devices"), Some(Tab::Devices));
        assert_eq!(parse_tab_name("settings"), Some(Tab::Settings));
        assert_eq!(parse_tab_name("unknown"), None);
    }

    #[test]
    fn parses_cli_v21_flags() {
        let f = parse_launch_flags_from(
            [
                "--fullscreen",
                "--edit-tiles",
                "--add-tile",
                "--theater",
                "--settings-section=updates",
                "--check-updates",
            ]
            .into_iter()
            .map(String::from),
        );
        assert!(f.fullscreen);
        assert!(f.edit_tiles);
        assert!(f.add_tile);
        assert!(f.theater_rig);
        assert_eq!(f.tab, Tab::Settings);
        assert!(f.tab_explicit);
        assert_eq!(f.settings_section, super::SettingsSection::Updates);
        assert!(f.check_updates);
        assert!(!f.background);

        let bg = parse_launch_flags_from(["--background"].into_iter().map(String::from));
        assert!(bg.background);
        assert!(!bg.tab_explicit);
    }

    #[test]
    fn pulse_span_maps_minutes_and_sample_counts() {
        assert_eq!(PulseSpan::from_mins(1), PulseSpan::OneMin);
        assert_eq!(PulseSpan::from_mins(5), PulseSpan::FiveMin);
        assert_eq!(PulseSpan::from_mins(10), PulseSpan::TenMin);
        assert_eq!(PulseSpan::OneMin.max_samples(), 30);
        assert_eq!(PulseSpan::FiveMin.max_samples(), 150);
        assert_eq!(PulseSpan::TenMin.max_samples(), 300);
    }

    #[test]
    fn history_window_keeps_the_latest_readings_and_matching_extrema() {
        let data: Vec<f32> = (0..200).map(|i| i as f32).collect();
        for (span, first) in [
            (PulseSpan::OneMin, 170),
            (PulseSpan::FiveMin, 50),
            (PulseSpan::TenMin, 0),
        ] {
            assert_eq!(span.recent(&data), &data[first..]);
            assert!(span.recent(&[]).is_empty());
            let stats = super::compute_hist_summary(&data, span.max_samples()).unwrap();
            assert_eq!(stats.min, first as f32);
            assert_eq!(stats.max, 199.0);
        }
    }

    #[test]
    fn auto_scale_hysteresis_locks_cleanly_across_resolutions() {
        use super::resolve_auto_scale_with_hysteresis;

        // 1440x900 -> 1.0, 2560x1440 -> 1.25, 3840x2160 -> 1.50
        assert!((resolve_auto_scale_with_hysteresis(1440.0, 1.0) - 1.0).abs() < 0.001);
        assert!((resolve_auto_scale_with_hysteresis(2560.0, 1.0) - 1.25).abs() < 0.001);
        assert!((resolve_auto_scale_with_hysteresis(3840.0, 1.25) - 1.50).abs() < 0.001);

        // Hysteresis 120px band prevents oscillation around 2200px & 3250px thresholds
        assert!((resolve_auto_scale_with_hysteresis(2120.0, 1.25) - 1.25).abs() < 0.001);
        assert!((resolve_auto_scale_with_hysteresis(2050.0, 1.25) - 1.00).abs() < 0.001);
        assert!((resolve_auto_scale_with_hysteresis(3180.0, 1.50) - 1.50).abs() < 0.001);
        assert!((resolve_auto_scale_with_hysteresis(3100.0, 1.50) - 1.25).abs() < 0.001);
    }

    #[test]
    fn studio_undo_coalesces_continuous_drag_ticks_within_window() {
        use super::{StudioUndoCoalescer, StudioUndoKind};
        use std::time::{Duration, Instant};

        let mut c = StudioUndoCoalescer::default();
        let t0 = Instant::now();
        // First drag tick records pre-drag snapshot; rapid ticks coalesce into it.
        assert!(c.should_push(StudioUndoKind::LayerEdit(7), t0));
        for i in 1..=50 {
            assert!(!c.should_push(
                StudioUndoKind::LayerEdit(7),
                t0 + Duration::from_millis(i * 16)
            ));
        }
        // Pausing beyond the coalesce window starts a new undo entry.
        assert!(c.should_push(
            StudioUndoKind::LayerEdit(7),
            t0 + Duration::from_millis(50 * 16 + 400)
        ));
        // Switching to a different layer or a discrete action never coalesces.
        assert!(c.should_push(
            StudioUndoKind::LayerEdit(8),
            t0 + Duration::from_millis(50 * 16 + 420)
        ));
        assert!(c.should_push(
            StudioUndoKind::Discrete,
            t0 + Duration::from_millis(50 * 16 + 430)
        ));
        // Resetting (after undo/redo) allows the next drag to push immediately.
        assert!(c.should_push(
            StudioUndoKind::ColorPick(8),
            t0 + Duration::from_millis(50 * 16 + 440)
        ));
        c.reset();
        assert!(c.should_push(
            StudioUndoKind::ColorPick(8),
            t0 + Duration::from_millis(50 * 16 + 450)
        ));
    }

    #[test]
    fn shortcut_guards_block_while_typing_or_outside_studio() {
        use super::{Tab, allow_studio_undo_shortcut, allow_tab_shortcut};

        assert!(allow_studio_undo_shortcut(Tab::Studio, false, false, false, false));
        assert!(!allow_studio_undo_shortcut(Tab::Lighting, false, false, false, false));
        assert!(!allow_studio_undo_shortcut(Tab::Studio, false, false, false, true));
        assert!(!allow_studio_undo_shortcut(Tab::Studio, true, false, false, false));
        assert!(!allow_studio_undo_shortcut(Tab::Studio, false, true, false, false));
        assert!(!allow_studio_undo_shortcut(Tab::Studio, false, false, true, false));

        assert!(allow_tab_shortcut(false, false, false, false));
        assert!(!allow_tab_shortcut(false, false, false, true));
        assert!(!allow_tab_shortcut(true, false, false, false));
        assert!(!allow_tab_shortcut(false, true, false, false));
        assert!(!allow_tab_shortcut(false, false, true, false));
    }

    #[test]
    fn text_input_focus_clears_on_palette_execute_workspace_submit_and_overlay_close() {
        use super::{Message, SettingsSection, Tab, text_input_focus_transition};

        // Typing into palette or workspace inputs marks focus active.
        assert_eq!(
            text_input_focus_transition(&Message::PaletteQueryChanged("aurora".into())),
            Some(true)
        );
        assert_eq!(
            text_input_focus_transition(&Message::WorkspaceNameDraftChanged("Gaming".into())),
            Some(true)
        );
        assert_eq!(
            text_input_focus_transition(&Message::WorkspaceRenameDraftChanged("Work".into())),
            Some(true)
        );

        // Executing palette items, submitting workspace forms, or closing overlays clears focus.
        for msg in [
            Message::PaletteExecuteSelected,
            Message::PaletteExecuteIndex(0),
            Message::CloseCommandPalette,
            Message::ToggleCommandPalette,
            Message::CreateWorkspace,
            Message::ConfirmWorkspaceRename,
            Message::ToggleWorkspaceCreate,
            Message::ToggleWorkspaceRename,
            Message::ToggleWorkspacesBar,
            Message::ToggleEditTilesMode,
            Message::ToggleAddTileCatalog,
            Message::ToggleCustomizeDrawer,
            Message::ToggleCompactMode,
            Message::ToggleTheaterRig,
            Message::ToggleShortcuts,
            Message::SelectSettingsSection(SettingsSection::General),
            Message::SelectTab(Tab::Studio),
            Message::EscapePressed,
        ] {
            assert_eq!(
                text_input_focus_transition(&msg),
                Some(false),
                "expected {msg:?} to clear text_input_focused"
            );
        }

        // Unrelated live actions leave focus state untouched.
        assert_eq!(text_input_focus_transition(&Message::TogglePower), None);
    }

    #[test]
    fn main_window_open_deduplicates_in_flight_and_duplicate_windows() {
        use super::{
            PENDING_WINDOW_TIMEOUT, WindowOpenDecision, WindowOpenedDecision,
            decide_main_window_open, decide_window_opened,
        };
        use iced::window;
        use std::time::{Duration, Instant};

        let t0 = Instant::now();
        let id1 = window::Id::unique();
        let id2 = window::Id::unique();
        let mut pending = None;

        // Closed with nothing in flight -> open one window.
        assert_eq!(
            decide_main_window_open(None, &mut pending, t0),
            WindowOpenDecision::OpenNew
        );
        pending = Some((id1, t0));

        // Second tray click / double-click / menu open while window 1 is still opening -> wait.
        assert_eq!(
            decide_main_window_open(None, &mut pending, t0 + Duration::from_millis(120)),
            WindowOpenDecision::WaitForPending
        );
        assert_eq!(pending, Some((id1, t0)));

        // Normal WindowOpened(id1) completes the pending open.
        assert_eq!(
            decide_window_opened(None, &mut pending, id1),
            WindowOpenedDecision::Accept
        );
        assert_eq!(pending, None);

        // Further open requests restore/focus the existing window instead of opening another.
        assert_eq!(
            decide_main_window_open(Some(id1), &mut pending, t0 + Duration::from_millis(200)),
            WindowOpenDecision::RestoreExisting(id1)
        );

        // If an unexpected second WindowOpened arrives while id1 is open, close it and focus id1.
        assert_eq!(
            decide_window_opened(Some(id1), &mut pending, id2),
            WindowOpenedDecision::CloseDuplicateAndFocus(id1)
        );

        // If a pending open somehow stalls past the timeout, self-heal and allow a fresh open;
        // if the stale first open finishes afterwards, close the stale window.
        let mut stalled = Some((id1, t0));
        assert_eq!(
            decide_main_window_open(None, &mut stalled, t0 + PENDING_WINDOW_TIMEOUT),
            WindowOpenDecision::OpenNew
        );
        assert_eq!(stalled, None);
        stalled = Some((id2, t0 + PENDING_WINDOW_TIMEOUT));
        assert_eq!(
            decide_window_opened(None, &mut stalled, id1),
            WindowOpenedDecision::CloseStale
        );
        assert_eq!(stalled, Some((id2, t0 + PENDING_WINDOW_TIMEOUT)));
    }

    #[test]
    fn auto_scale_for_dpi_suppresses_double_scaling_above_105_percent() {
        use super::resolve_auto_scale_with_hysteresis_for_dpi;

        // 4K @ 150% DPI, 4K @ 125% DPI, 1440p @ 125% DPI -> always 1.0 (no double-scaling)
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(2560.0, 1.25, 1.50) - 1.0).abs() < 1e-4);
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(3840.0, 1.50, 1.25) - 1.0).abs() < 1e-4);
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(2048.0, 1.0, 1.25) - 1.0).abs() < 1e-4);

        // Native 100% OS DPI keeps full quarter-step hysteresis
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(2560.0, 1.0, 1.0) - 1.25).abs() < 1e-4);
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(2120.0, 1.25, 1.0) - 1.25).abs() < 1e-4);
        assert!((resolve_auto_scale_with_hysteresis_for_dpi(3840.0, 1.25, 1.0) - 1.50).abs() < 1e-4);
    }

    #[test]
    fn window_resize_across_scale_tier_does_not_inflate_saved_size() {
        use super::compute_resized_window_state;
        use iced::Size;

        // Resizing past 2200px at 100% OS DPI transitions app scale 1.0 -> 1.25.
        // Saved OS-logical dimensions must stay (2300, 1200) rather than inflating by +25% to (2875, 1500).
        let (os_w, next_auto, next_applied, next_iced, saved) =
            compute_resized_window_state(Size::new(2300.0, 1200.0), 1.0, 1.0, 1.0, 0, None);
        assert!((os_w - 2300.0).abs() < 0.01);
        assert!((next_auto - 1.25).abs() < 0.001);
        assert!((next_applied - 1.25).abs() < 0.001);
        assert!((next_iced.width - 1840.0).abs() < 0.01);
        assert!((next_iced.height - 960.0).abs() < 0.01);
        assert!((saved.0 - 2300.0).abs() < 0.01);
        assert!((saved.1 - 1200.0).abs() < 0.01);
    }

    #[test]
    fn queued_maximize_events_keep_the_overview_in_the_scaled_viewport() {
        use super::{compute_resized_window_state, views::compute_bento_row_height};
        use iced::Size;

        let event = Size::new(2560.0, 1417.0);
        let client = Some((2560, 1417));
        let first = compute_resized_window_state(event, 1.0, 1.0, 1.0, 0, client);
        let repeated = compute_resized_window_state(event, first.2, first.1, 1.0, 0, client);
        assert_eq!(first, repeated);
        let (_, auto, applied, viewport, saved) = repeated;
        assert_eq!((auto, applied), (1.25, 1.25));
        assert_eq!(saved, (2560.0, 1417.0));
        assert_eq!(viewport, Size::new(2048.0, 1133.6));
        let grid = 4.0 * compute_bento_row_height(viewport.height) + 158.0;
        assert!((grid - 1417.0 / applied).abs() < 0.01);
    }

    #[test]
    fn client_pixels_respect_windows_dpi_manual_scale_and_restore() {
        use super::compute_resized_window_state;
        use iced::Size;

        let event = Size::new(2560.0, 1440.0);
        let (_, auto, applied, viewport, saved) =
            compute_resized_window_state(event, 1.0, 1.0, 1.5, 125, Some((3840, 2160)));
        assert_eq!((auto, applied), (1.0, 1.25));
        assert_eq!(saved, (2560.0, 1440.0));
        assert_eq!(viewport, Size::new(2048.0, 1152.0));

        let (_, _, applied, restored, saved) =
            compute_resized_window_state(event, 1.25, 1.25, 1.0, 0, Some((958, 698)));
        assert_eq!(applied, 1.0);
        assert_eq!(restored, Size::new(958.0, 698.0));
        assert_eq!(saved, (958.0, 698.0));

        let without_handle = compute_resized_window_state(event, 1.0, 1.0, 1.0, 0, None);
        let minimized = compute_resized_window_state(event, 1.0, 1.0, 1.0, 0, Some((0, 0)));
        assert_eq!(minimized, without_handle);
    }

    #[test]
    fn window_moved_unscale_handles_mixed_dpi_and_app_scale_and_rejects_minimized() {
        use super::unscale_moved_window_pos;
        use iced::Point;

        // Same-DPI: physical (200, 100) @ 100% OS DPI & 1.25x app scale arrives in iced as (160, 80).
        // Unscaling restores exact (200, 100) so Position::Specific has zero drift across reopens.
        let p = unscale_moved_window_pos(Point::new(160.0, 80.0), 1.25, 1.0, 1.0)
            .expect("valid pos");
        assert!((p.x - 200.0).abs() < 0.01);
        assert!((p.y - 100.0).abs() < 0.01);

        // Mixed-DPI Case A: Primary 4K @ 150% + right 1080p @ 100%.
        // Window at phys (4000, 120) on right monitor arrives as (4000, 120) @ win_dpi=1.0.
        // Normalized to primary_dpi=1.5 -> (2666.67, 80.0); multiplying by primary_dpi restores (4000, 120).
        let mix_a = unscale_moved_window_pos(Point::new(4000.0, 120.0), 1.0, 1.0, 1.5)
            .expect("mixed-dpi right 1080p");
        assert!((mix_a.x * 1.5 - 4000.0).abs() < 0.05);
        assert!((mix_a.y * 1.5 - 120.0).abs() < 0.05);

        // Mixed-DPI Case B: Primary 1080p @ 100% + right 4K @ 150%.
        // Window at phys (2400, 150) on right monitor arrives as (1600, 100) @ win_dpi=1.5.
        // Normalized to primary_dpi=1.0 -> (2400, 150).
        let mix_b = unscale_moved_window_pos(Point::new(1600.0, 100.0), 1.0, 1.5, 1.0)
            .expect("mixed-dpi right 4K");
        assert!((mix_b.x - 2400.0).abs() < 0.05);
        assert!((mix_b.y - 150.0).abs() < 0.05);

        // Mixed-DPI Case C: Primary 4K @ 150% + left 1080p @ 100% (negative coordinates).
        // Window at phys (-1600, 100) arrives as (-1600, 100) @ win_dpi=1.0.
        // Normalized to primary_dpi=1.5 -> (-1066.67, 66.67); multiplying by primary_dpi restores (-1600, 100).
        let mix_c = unscale_moved_window_pos(Point::new(-1600.0, 100.0), 1.0, 1.0, 1.5)
            .expect("mixed-dpi left 1080p");
        assert!((mix_c.x * 1.5 - -1600.0).abs() < 0.05);
        assert!((mix_c.y * 1.5 - 100.0).abs() < 0.05);

        // Minimized Windows sentinel (-32000 physical) is rejected regardless of DPI/scale
        assert_eq!(
            unscale_moved_window_pos(Point::new(-32000.0, -32000.0), 1.0, 1.0, 1.0),
            None
        );
        assert_eq!(
            unscale_moved_window_pos(Point::new(-25600.0, -25600.0), 1.25, 1.0, 1.0),
            None
        );
        assert_eq!(
            unscale_moved_window_pos(Point::new(-21333.0, -21333.0), 1.0, 1.5, 1.5),
            None
        );
    }

    #[test]
    fn dismiss_update_error_clears_error_status_without_clobbering_available() {
        use super::clear_update_error_state;
        use airglow_core::updates::UpdateStatus;

        let mut st = UpdateStatus::Error("network timeout".to_string());
        let mut last = Some("network timeout".to_string());
        clear_update_error_state(&mut st, &mut last);
        assert_eq!(last, None);
        assert!(matches!(st, UpdateStatus::Idle));

        // Non-error statuses (e.g. ReadyToRestart) remain intact when dismissing a stale error note.
        let mut ready = UpdateStatus::ReadyToRestart {
            latest: "3.0.0".to_string(),
            staged_exe: "C:\\staged\\Airglow.exe".to_string(),
        };
        let mut stale_err = Some("old error".to_string());
        clear_update_error_state(&mut ready, &mut stale_err);
        assert_eq!(stale_err, None);
        assert!(matches!(ready, UpdateStatus::ReadyToRestart { .. }));
    }

    #[test]
    fn window_rescaled_drops_double_scale_when_os_dpi_increases() {
        use super::compute_rescaled_window_state;
        use iced::Size;

        // Moving a 2560px logical window from a 100% DPI display (auto 1.25x) to a 150% DPI
        // display drops Airglow's extra scale back to 1.0x and expands iced viewport proportionally.
        let (next_auto, next_applied, next_size) = compute_rescaled_window_state(
            Size::new(2048.0, 1152.0),
            2560.0,
            1.25,
            1.25,
            1.50,
            0,
        );
        assert!((next_auto - 1.0).abs() < 0.001);
        assert!((next_applied - 1.0).abs() < 0.001);
        assert!((next_size.width - 2560.0).abs() < 0.01);
        assert!((next_size.height - 1440.0).abs() < 0.01);

        // Manual UI scale override stays pinned even when OS DPI changes.
        let (_, manual_applied, _) = compute_rescaled_window_state(
            Size::new(2048.0, 1152.0),
            2560.0,
            1.15,
            1.25,
            1.50,
            115,
        );
        assert!((manual_applied - 1.15).abs() < 0.001);
    }

    #[test]
    fn check_for_updates_guard_skips_active_and_staged_releases() {
        use airglow_core::updates::UpdateStatus;

        for status in [
            UpdateStatus::Checking,
            UpdateStatus::Downloading {
                latest: "3.0.2".into(),
                progress_pct: 42,
            },
            UpdateStatus::ReadyToRestart {
                latest: "3.0.2".into(),
                staged_exe: "Airglow.exe".into(),
            },
            UpdateStatus::Restarting,
        ] {
            assert!(!status.can_check_or_change_channel(), "{status:?}");
        }
        for status in [
            UpdateStatus::Idle,
            UpdateStatus::Error("timeout".into()),
            UpdateStatus::UpToDate {
                current: "3.0.1".into(),
                checked_at: "12:00".into(),
            },
        ] {
            assert!(status.can_check_or_change_channel(), "{status:?}");
        }
    }

    #[test]
    fn compact_and_theater_cancel_dashboard_confirmations() {
        use super::{AirglowApp, DeviceAction, EngineHandle, Message};
        use std::{env, fs, process, sync::Arc};

        // Use a private, hardware-disabled preview. Keep the parent test
        // process's environment and launch flags untouched.
        const CHILD: &str = "AIRGLOW_TEST_DASHBOARD_REVIEW";
        let Some(root) = env::var_os(CHILD) else {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = env::temp_dir().join(format!("airglow_review_{}_{nonce}", process::id()));
            fs::create_dir(&root).unwrap();
            let result = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::compact_and_theater_cancel_dashboard_confirmations",
                ])
                .env(CHILD, &root)
                .env("XDG_CONFIG_HOME", root.join("Config"))
                .env("XDG_CACHE_HOME", root.join("Cache"))
                .env("APPDATA", root.join("Roaming"))
                .env("LOCALAPPDATA", root.join("Local"))
                .env("AIRGLOW_PREVIEW", "1")
                .env("AIRGLOW_NO_HARDWARE", "1")
                .output()
                .unwrap();
            fs::remove_dir_all(&root).unwrap();
            assert!(
                result.status.success(),
                "isolated UI test failed: {result:?}"
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        };
        let root = std::path::PathBuf::from(root);
        assert!(root.starts_with(env::temp_dir()));
        assert!(airglow_core::engine::hardware_output_disabled());
        assert_eq!(
            airglow_core::engine::active_profile_dir(),
            root.join(if cfg!(target_os = "linux") {
                "Config/airglow/Preview"
            } else {
                "Roaming/Airglow-rs/Preview"
            })
        );
        let mut app = AirglowApp::new_headless(EngineHandle::start());
        Arc::make_mut(&mut app.snapshot.config)
            .active_workspace_mut()
            .tiles
            .clear();
        let remove = DeviceAction::RemoveZone(app.snapshot.config.zones[0].id.clone());
        for tray in [true, false] {
            drop(app.update(Message::ReviewDeviceAction(Some(remove.clone()))));
            drop(app.update(Message::ResetActiveWorkspace));
            assert!(app.reviewing_change() && app.pending_device_action.is_some());
            if tray {
                // The tray bypasses Message::ToggleCompactMode.
                drop(app.apply_compact_mode_toggle(None, true));
                assert!(app.compact_window);
            } else {
                drop(app.update(Message::ToggleTheaterRig));
                assert!(app.theater_rig);
            }
            assert!(app.review.is_none() && app.pending_device_action.is_none());
            // Queued messages cannot re-arm or confirm a dialog off screen.
            drop(app.update(Message::ReviewDeviceAction(Some(remove.clone()))));
            drop(app.update(Message::ResetActiveWorkspace));
            assert!(app.review.is_none() && app.pending_device_action.is_none());
            // Even a stale review must not capture keys or commit from a hidden view.
            app.review = super::review::Review::prepare(&app, &Message::ResetActiveWorkspace)
                .unwrap()
                .map(Box::new);
            assert!(app.review.is_some() && !app.reviewing_change());
            drop(app.update(Message::ConfirmReview));
            assert!(app.review.is_none());
            drop(app.update(Message::SelectTab(Tab::Overview)));
            assert!(!app.compact_window && !app.theater_rig);
            drop(app.update(Message::ConfirmReview));
            assert!(app.snapshot.config.active_workspace().tiles.is_empty());
        }
        // The layout editor can be reached from both the first-run guide and
        // the command palette. Hidden editors must not retain a stale session.
        drop(app.update(Message::OpenSetupGuide(super::SetupGoal::Lighting)));
        assert!(app.setup_guide.is_some());
        app.selected_zone = None;
        drop(app.update(Message::OpenPcLayout));
        assert!(app.setup_guide.is_none() && app.arrange_mode);
        assert_eq!(app.tab, Tab::Lighting);
        assert!(app.layout_start.is_some() && app.selected_zone.is_some());
        drop(app.update(Message::OpenPcLayout));
        assert!(app.arrange_mode);
        drop(app.update(Message::Stage(super::StageMessage::CancelLayout)));
        assert!(!app.arrange_mode && app.layout_start.is_none() && app.selected_zone.is_none());
        drop(app.update(Message::ToggleCommandPalette));
        drop(app.update(Message::PaletteQueryChanged("pc layout".into())));
        drop(app.update(Message::PaletteExecuteSelected));
        assert!(app.arrange_mode && !app.palette_open);
        drop(app.update(Message::OpenAddTileFromPalette));
        assert_eq!(app.tab, Tab::Overview);
        assert!(!app.arrange_mode && app.layout_start.is_none() && app.selected_zone.is_none());
        app.engine.shutdown();
    }

    #[test]
    fn compact_mode_toggle_plan_exits_fullscreen_and_restores_maximize() {
        use super::plan_compact_mode_toggle;

        // Entering compact mode while fullscreen clears fullscreen and forces windowed + unmaximize.
        let enter_from_fs = plan_compact_mode_toggle(false, true, true);
        assert!(enter_from_fs.next_compact);
        assert!(!enter_from_fs.next_fullscreen);
        assert!(enter_from_fs.exit_fullscreen_mode);
        assert!(enter_from_fs.unmaximize);
        assert!(!enter_from_fs.restore_maximize);

        // Exiting compact mode restores maximize only when not fullscreen.
        let exit_to_max = plan_compact_mode_toggle(true, false, true);
        assert!(!exit_to_max.next_compact);
        assert!(!exit_to_max.exit_fullscreen_mode);
        assert!(exit_to_max.restore_maximize);

        let exit_to_restored = plan_compact_mode_toggle(true, false, false);
        assert!(!exit_to_restored.restore_maximize);
    }

    #[test]
    fn exit_compact_to_full_and_close_reset_clear_fullscreen_cleanly() {
        use super::{plan_exit_compact_to_full, reset_closed_window_flags};

        assert_eq!(plan_exit_compact_to_full(false, false, true), None);
        assert_eq!(plan_exit_compact_to_full(true, true, true), Some(false));
        assert_eq!(plan_exit_compact_to_full(true, false, true), Some(true));
        assert_eq!(plan_exit_compact_to_full(true, false, false), Some(false));

        let (mut focused, mut minimized, mut motion_focused, mut is_fullscreen) =
            (true, true, true, true);
        reset_closed_window_flags(
            &mut focused,
            &mut minimized,
            &mut motion_focused,
            &mut is_fullscreen,
        );
        assert!(!focused && !minimized && !motion_focused && !is_fullscreen);
    }

    #[test]
    fn initial_fullscreen_clears_when_launching_compact() {
        use super::initial_fullscreen;
        assert!(!initial_fullscreen(true, true));
        assert!(!initial_fullscreen(false, true));
        assert!(initial_fullscreen(true, false));
        assert!(!initial_fullscreen(false, false));
    }

    #[test]
    fn automation_ids_stay_unique_within_same_tick() {
        use super::next_automation_id;
        let a = next_automation_id("rule", 42);
        let b = next_automation_id("rule", 42);
        let c = next_automation_id("sunset-dim", 42);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("rule-42-"));
    }

    #[test]
    fn temp_thresholds_cross_clamp_without_inversion() {
        use super::{apply_cool_temp_threshold, apply_hot_temp_threshold};
        assert_eq!(apply_cool_temp_threshold(70, 50), (70, 71));
        assert_eq!(apply_cool_temp_threshold(75, 40), (75, 76));
        assert_eq!(apply_cool_temp_threshold(10, 60), (20, 60));
        assert_eq!(apply_hot_temp_threshold(65, 45), (44, 45));
        assert_eq!(apply_hot_temp_threshold(75, 40), (39, 40));
        assert_eq!(apply_hot_temp_threshold(35, 120), (35, 100));
    }

    #[test]
    fn launch_flags_parse_minimized_variants() {
        use super::parse_launch_flags_from;

        let def = parse_launch_flags_from(Vec::<String>::new());
        assert!(!def.minimized);

        let double_dash = parse_launch_flags_from(["--minimized".to_string()]);
        assert!(double_dash.minimized);

        let single_dash = parse_launch_flags_from(["-minimized".to_string()]);
        assert!(single_dash.minimized);
    }

    #[test]
    fn moved_window_pos_preserves_triple_4k_left_monitors_and_filters_secondary_windows() {
        use super::{
            Event, Message, handle_iced_event, set_tracked_main_window, take_pending_window_pos,
            unscale_moved_window_pos,
        };
        use iced::{Point, window};

        // 3× 4K left-of-primary (-11520 and -23040 physical px) must be preserved (> -25000.0).
        let triple_4k = unscale_moved_window_pos(Point::new(-23040.0, 120.0), 1.0, 1.0, 1.0)
            .expect("3x 4K left monitor");
        assert!((triple_4k.x - -23040.0).abs() < 0.01);

        // Windows minimized sentinel (-32000 physical) is still rejected.
        assert_eq!(
            unscale_moved_window_pos(Point::new(-32000.0, -32000.0), 1.0, 1.0, 1.0),
            None
        );

        // Moves from non-main windows are ignored and never overwrite PENDING_WINDOW_POS.
        let main_id = window::Id::unique();
        let other_id = window::Id::unique();
        let _ = take_pending_window_pos();
        set_tracked_main_window(Some(main_id));

        assert!(
            handle_iced_event(
                Event::Window(window::Event::Moved(Point::new(500.0, 500.0))),
                iced::event::Status::Ignored,
                other_id,
            )
            .is_none()
        );
        assert!(take_pending_window_pos().is_none());

        let main_ev = handle_iced_event(
            Event::Window(window::Event::Moved(Point::new(320.0, 180.0))),
            iced::event::Status::Ignored,
            main_id,
        );
        assert!(matches!(main_ev, Some(Message::WindowMoved(id)) if id == main_id));
        assert_eq!(
            take_pending_window_pos(),
            Some((main_id, Point::new(320.0, 180.0)))
        );
        set_tracked_main_window(None);
    }

    #[test]
    fn resize_clamps_width_to_platform_min_and_touch_emits_pointer_pressed() {
        use super::{Event, Message, compute_resized_window_state, handle_iced_event, platform};
        use iced::{Point, Size, touch, window};

        let (os_w, _, _, _, saved) =
            compute_resized_window_state(Size::new(300.0, 600.0), 1.0, 1.0, 1.0, 0, None);
        assert!((os_w - platform::MIN_WINDOW_LOGICAL_W).abs() < 0.01);
        assert!((saved.0 - platform::MIN_WINDOW_LOGICAL_W).abs() < 0.01);

        let (exact_min_w, _, _, _, _) =
            compute_resized_window_state(Size::new(395.0, 600.0), 1.0, 1.0, 1.0, 0, None);
        assert!((exact_min_w - 395.0).abs() < 0.01);

        let touch_msg = handle_iced_event(
            Event::Touch(touch::Event::FingerPressed {
                id: touch::Finger(1),
                position: Point::new(100.0, 100.0),
            }),
            iced::event::Status::Ignored,
            window::Id::unique(),
        );
        assert!(matches!(touch_msg, Some(Message::WindowPointerPressed)));
    }

    #[test]
    fn validation_gated_submissions_do_not_unconditionally_clear_focus_transition() {
        use super::{Message, text_input_focus_transition};

        // Submissions that can fail validation keep `text_input_focused` untouched in
        // `text_input_focus_transition` and only clear focus inside their handler on valid input.
        for msg in [
            Message::SaveCurrentPreset,
            Message::SaveLook,
            Message::ApplyAccentHex,
            Message::ImportRigBundle,
        ] {
            assert_eq!(
                text_input_focus_transition(&msg),
                None,
                "{msg:?} must only clear focus after validation succeeds"
            );
        }
        assert_eq!(
            text_input_focus_transition(&Message::DeleteWorkspace("ws-2".into())),
            Some(false)
        );
    }

    #[test]
    fn studio_selection_preserved_across_undo_redo_and_syncs_hex_draft() {
        use super::{Layer, LayerKind, LayerStack, resolve_studio_selection_and_hex};

        let mut l1 = Layer::preset(1, LayerKind::Gradient);
        l1.color = [0x12, 0x34, 0x56];
        let mut l2 = Layer::preset(2, LayerKind::Comet);
        l2.color = [0xAB, 0xCD, 0xEF];
        let stack = LayerStack {
            name: "Test".into(),
            layers: vec![l1, l2],
            master_speed: 100,
            next_id: 3,
        };

        // Layer 2 still exists -> preserved, and hex draft matches layer 2's color!
        let (sel, hex) = resolve_studio_selection_and_hex(Some(2), &stack);
        assert_eq!(sel, Some(2));
        assert_eq!(hex.as_deref(), Some("#ABCDEF"));

        // Removed layer 99 -> falls back to first layer (1) and its color.
        let (sel_fallback, hex_fallback) = resolve_studio_selection_and_hex(Some(99), &stack);
        assert_eq!(sel_fallback, Some(1));
        assert_eq!(hex_fallback.as_deref(), Some("#123456"));
    }

    #[test]
    fn interrupted_hardware_setup_never_announces_success_or_rescans_early() {
        let mut pending = super::setup::BackendSetupResult::ok("Hardware setup paused.", 3010);
        pending.reboot_required = true;
        pending.resume_after_restart = true;
        let (notice, color, ready) = super::setup_finished_toast(
            &Ok(pending), super::setup_ui::SetupOp::Install, 11, 22,
        );
        assert!(notice.contains("Finish setup"));
        assert_eq!(color, 22);
        assert!(!ready);
    }

    #[test]
    fn setup_finished_uninstall_skips_endpoint_restore_and_uses_removal_toasts() {
        use super::{
            setup::BackendSetupResult, setup_finished_toast, setup_ui::SetupOp,
            should_restore_default_endpoints_after_setup,
        };

        assert!(should_restore_default_endpoints_after_setup(
            true,
            SetupOp::Install
        ));
        assert!(!should_restore_default_endpoints_after_setup(
            true,
            SetupOp::Uninstall
        ));
        assert!(!should_restore_default_endpoints_after_setup(
            false,
            SetupOp::Install
        ));

        let ok_res = Ok(BackendSetupResult::ok("done", 0));
        let (t_rem, c_rem, ok_rem) = setup_finished_toast(&ok_res, SetupOp::Uninstall, 11, 22);
        assert_eq!((t_rem, c_rem, ok_rem), ("Managed backend removed", 11, true));

        let mut reboot_res = BackendSetupResult::ok("done", 3010);
        reboot_res.reboot_required = true;
        let (t_reb, c_reb, ok_reb) =
            setup_finished_toast(&Ok(reboot_res), SetupOp::Uninstall, 11, 22);
        assert_eq!(
            (t_reb, c_reb, ok_reb),
            ("Managed backend removed — restart Windows to finish", 22, true)
        );

        let (t_fail, c_fail, ok_fail) =
            setup_finished_toast(&Err("declined".into()), SetupOp::Uninstall, 11, 22);
        assert_eq!(
            (t_fail, c_fail, ok_fail),
            ("Backend removal failed — see Sensors and devices", 22, false)
        );
    }
}
