//! In-app one-click full install: UI state and pure presentation helpers.
//!
//! The elevated helper, payload verification and managed-backend manifest live in
//! `airglow_core::setup`. This module keeps the UI's view of that state plus the
//! status, label and copy rules so they can be unit-tested without a window.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use airglow_core::setup::{self, BackendSetupResult as SetupResult, BackendState};

/// Approximate size of the portable helper pack, used in user-facing copy.
pub const HELPER_PACK_SIZE_HINT: &str = "~51 MB";

/// Result delivered by the background full-install task.
pub type SetupOutcome = Result<SetupResult, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupTone {
    Ok,
    Info,
    Warm,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupSummary {
    pub headline: &'static str,
    pub tone: SetupTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupRow {
    pub title: &'static str,
    pub detail: String,
    pub status: &'static str,
    pub tone: SetupTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperSource {
    Bundled,
    Downloaded,
    Cached,
    NeedsDownload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetupOp {
    #[default]
    Install,
    Uninstall,
}

/// UI-side state for the full-install card and one-click entry points.
#[derive(Debug, Clone)]
pub struct SetupUiState {
    pub backend: Option<BackendState>,
    pub busy: bool,
    pub op: SetupOp,
    /// Shared with the background setup task; the task writes phase text here and
    /// `HousekeepingTick` copies it into `phase_line` while busy.
    pub phase: Arc<Mutex<String>>,
    pub phase_line: String,
    pub last_error: Option<String>,
    pub result: Option<SetupResult>,
    /// True when `result` came from a run in this app session (rather than the
    /// persisted `setup-result.json` loaded at boot or on "Check again").
    result_fresh: bool,
    /// True while an async `RefreshSetupState` disk probe is in flight.
    refresh_pending: bool,
}

impl Default for SetupUiState {
    fn default() -> Self {
        Self {
            backend: None,
            busy: false,
            op: SetupOp::Install,
            phase: Arc::new(Mutex::new(String::new())),
            phase_line: String::new(),
            last_error: None,
            result: None,
            result_fresh: false,
            refresh_pending: false,
        }
    }
}

impl SetupUiState {
    /// Loads the current managed-backend state from disk. Never touches the network.
    pub fn load() -> Self {
        let backend = setup::backend_state();
        let result = backend.last_result.clone();
        Self {
            backend: Some(backend),
            result,
            ..Self::default()
        }
    }

    /// Hydrates initial or post-run backend state loaded asynchronously off the UI thread.
    /// Does not clobber a setup run or result already started in this session, except when a
    /// manual "Check again" refresh (`begin_refresh`) requested `apply_refreshed_backend`.
    pub fn apply_loaded_backend(&mut self, backend: BackendState) {
        if self.refresh_pending {
            self.refresh_pending = false;
            if !self.busy {
                self.apply_refreshed_backend(backend);
                return;
            }
        }
        if self.busy || self.result_fresh {
            self.backend = Some(backend);
            return;
        }
        if self.result.is_none() {
            self.result = backend.last_result.clone();
        }
        self.backend = Some(backend);
    }

    /// Marks an async "Check again" refresh as pending for the next `SetupStateLoaded`.
    pub fn begin_refresh(&mut self) {
        self.refresh_pending = true;
    }

    /// Marks a full-install run as started and clears any previous task error.
    pub fn begin_run(&mut self, initial_phase: impl Into<String>) {
        self.op = SetupOp::Install;
        self.busy = true;
        self.refresh_pending = false;
        self.last_error = None;
        self.result_fresh = false;
        self.set_phase(initial_phase.into());
    }

    /// Marks a managed-backend removal run as started and clears any previous task error.
    pub fn begin_uninstall(&mut self, initial_phase: impl Into<String>) {
        self.op = SetupOp::Uninstall;
        self.busy = true;
        self.refresh_pending = false;
        self.last_error = None;
        self.result_fresh = false;
        self.set_phase(initial_phase.into());
    }

    /// Writes the phase text to both the displayed line and the shared slot the
    /// background task updates.
    pub fn set_phase(&mut self, phase: String) {
        self.phase_line = phase.clone();
        if let Ok(mut shared) = self.phase.lock() {
            *shared = phase;
        }
    }

    /// Copies the latest phase written by the background task into the displayed line.
    pub fn sync_phase(&mut self) {
        let next = self
            .phase
            .lock()
            .map(|shared| shared.clone())
            .unwrap_or_default();
        if next != self.phase_line {
            self.phase_line = next;
        }
    }

    /// Phase text shown while busy; falls back to a sensible starting line.
    pub fn phase_text(&self) -> &str {
        if self.phase_line.trim().is_empty() {
            match self.op {
                SetupOp::Install => "Preparing the full install…",
                SetupOp::Uninstall => "Removing managed backend…",
            }
        } else {
            self.phase_line.as_str()
        }
    }

    /// Applies the finished setup outcome. The caller refreshes backend state
    /// afterwards (`reload_backend`) so the rows reflect what the helper installed.
    pub fn finish(&mut self, outcome: SetupOutcome) {
        self.busy = false;
        self.set_phase(String::new());
        match outcome {
            Ok(result) => {
                self.last_error = None;
                self.result = Some(result);
                self.result_fresh = true;
            }
            Err(error) => {
                self.last_error = Some(error);
                self.result_fresh = false;
            }
        }
    }

    /// Reloads managed-backend state from disk without network access.
    pub fn reload_backend(&mut self) {
        self.backend = Some(setup::backend_state());
    }

    /// "Check again": reloads state from disk, clears any stale task-level error, and
    /// adopts the current persisted result (clearing `result` if removed on disk).
    pub fn refresh_from_disk(&mut self) {
        let backend = setup::backend_state();
        self.apply_refreshed_backend(backend);
    }

    /// Pure state transition for `refresh_from_disk`, separated so unit tests do not
    /// depend on `%LOCALAPPDATA%`.
    pub fn apply_refreshed_backend(&mut self, backend: BackendState) {
        self.refresh_pending = false;
        self.last_error = None;
        let prev_fresh_ts = self
            .result_fresh
            .then(|| self.result.as_ref().map(|r| r.finished_at_unix))
            .flatten();
        match backend.last_result.clone() {
            Some(result) => {
                self.result_fresh =
                    prev_fresh_ts.is_some_and(|ts| ts > 0 && ts == result.finished_at_unix);
                self.result = Some(result);
            }
            None => {
                self.result = None;
                self.result_fresh = false;
            }
        }
        if !self.result_fresh {
            self.op = SetupOp::Install;
        }
        self.backend = Some(backend);
    }

    /// The error to show on the card: a task-level failure first, then a failed
    /// helper result (which stays visible until the next run).
    pub fn error_message(&self) -> Option<&str> {
        if let Some(error) = self.last_error.as_deref() {
            let trimmed = error.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
        self.result
            .as_ref()
            .filter(|result| !result.ok)
            .map(|result| result.message.trim())
            .filter(|message| !message.is_empty())
    }

    pub fn success_result(&self) -> Option<&SetupResult> {
        self.result.as_ref().filter(|result| result.ok)
    }

    /// Success copy for the card, with the helper's reboot sentence removed because
    /// the card shows a dedicated "Restart Windows to finish" note instead.
    pub fn success_notice_message(&self) -> String {
        let default_copy = match self.op {
            SetupOp::Install => "Airglow full install finished.",
            SetupOp::Uninstall => "Managed backend removed.",
        };
        let raw = self
            .success_result()
            .map(|result| result.message.trim())
            .filter(|message| !message.is_empty())
            .unwrap_or(default_copy);
        let without_pawnio_remove = strip_pawnio_remove_restart_sentence(raw);
        let cleaned = without_pawnio_remove
            .replace(" Restart Windows to finish activating PawnIO.", "")
            .replace("Restart Windows to finish activating PawnIO.", "")
            .replace(
                " Restart Windows to finish installing the Visual C++ runtime.",
                "",
            )
            .replace(
                "Restart Windows to finish installing the Visual C++ runtime.",
                "",
            )
            .trim()
            .to_string();
        if cleaned.is_empty() {
            default_copy.to_string()
        } else {
            cleaned
        }
    }

    /// Warnings to show with the notice currently on the card. A task-level error
    /// may sit beside a stale prior result, so its warnings are hidden.
    pub fn displayed_warnings(&self) -> &[String] {
        if self.last_error.is_some() {
            return &[];
        }
        self.result
            .as_ref()
            .map(|result| result.warnings.as_slice())
            .unwrap_or(&[])
    }

    pub fn result_title(&self) -> &'static str {
        if self.last_error.is_some() {
            return match self.op {
                SetupOp::Install => "Setup didn't finish",
                SetupOp::Uninstall => "Backend removal failed",
            };
        }
        match self.result.as_ref() {
            Some(result) if result.ok => {
                if self.result_fresh {
                    match self.op {
                        SetupOp::Install => "Setup complete",
                        SetupOp::Uninstall => "Backend removed",
                    }
                } else {
                    "Last setup result"
                }
            }
            Some(_) => {
                if self.result_fresh {
                    match self.op {
                        SetupOp::Install => "Setup needs attention",
                        SetupOp::Uninstall => "Backend removal failed",
                    }
                } else {
                    "Last setup error"
                }
            }
            None => "",
        }
    }

    /// True when the active error came from a helper run (which writes `setup.log`),
    /// rather than a pre-helper task error such as an offline helper-pack download.
    pub fn has_helper_error_log(&self) -> bool {
        self.last_error.is_none() && self.result.as_ref().is_some_and(|result| !result.ok)
    }

    /// Shows the green/warm success banner for runs finished in this session, or when a
    /// persisted result still carries a visible reboot note or warnings. Hides old clean
    /// persisted results so healthy launches stay compact.
    pub fn show_success_banner(&self, reboot_note: bool) -> bool {
        self.error_message().is_none()
            && self.success_result().is_some()
            && (self.result_fresh || reboot_note || !self.displayed_warnings().is_empty())
    }

    /// Log file to point at from the error notice.
    pub fn log_path(&self) -> PathBuf {
        if self.last_error.is_none()
            && let Some(result) = self.result.as_ref()
            && let Some(path) = result
                .log_file
                .as_deref()
                .filter(|path| !path.trim().is_empty())
        {
            return PathBuf::from(path);
        }
        setup::log_file()
    }

    pub fn reboot_pending(&self) -> bool {
        if self
            .result
            .as_ref()
            .is_some_and(|result| result.reboot_required)
        {
            return true;
        }
        self.backend
            .as_ref()
            .and_then(|backend| backend.manifest.as_ref())
            .and_then(|manifest| manifest.components.pawnio.as_ref())
            .is_some_and(|pawnio| pawnio.reboot_required)
    }

    /// Reboot note handling: a fresh run always shows the note, while a persisted
    /// note from a previous session is hidden once LibreHardwareMonitor is online
    /// again (so rebooting does not leave a permanent "restart" instruction).
    pub fn reboot_note_visible(&self, lhm_connected: bool) -> bool {
        self.reboot_pending() && (self.result_fresh || !lhm_connected)
    }

    pub fn pawnio_reboot_pending(&self) -> bool {
        if self
            .backend
            .as_ref()
            .and_then(|backend| backend.manifest.as_ref())
            .and_then(|manifest| manifest.components.pawnio.as_ref())
            .is_some_and(|pawnio| pawnio.reboot_required)
        {
            return true;
        }
        self.result
            .as_ref()
            .is_some_and(|result| result.reboot_required && result.message.contains("PawnIO"))
    }

    pub fn vcredist_reboot_pending(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|result| result.reboot_required && result.message.contains("Visual C++"))
    }

    pub fn reboot_note_visible_for(
        &self,
        lhm_connected: bool,
        openrgb_connected: bool,
        openrgb_enabled: bool,
    ) -> bool {
        if !self.reboot_pending() {
            return false;
        }
        if self.result_fresh {
            return true;
        }
        if self.pawnio_reboot_pending() {
            !lhm_connected
        } else if self.vcredist_reboot_pending() {
            openrgb_enabled && !openrgb_connected
        } else {
            !lhm_connected
        }
    }

    pub fn reboot_detail_text(&self) -> &'static str {
        if self.result.as_ref().is_some_and(|result| {
            result.reboot_required && result.message.contains("removing the previous PawnIO")
        }) {
            "Click Repair full install after the restart to finish installing PawnIO."
        } else if self.pawnio_reboot_pending() {
            "PawnIO finishes activating after the restart."
        } else if self.vcredist_reboot_pending() {
            "The Visual C++ runtime finishes installing after the restart (OpenRGB starts afterwards)."
        } else {
            "Windows needs a restart to finish activating sensors, fan control and lighting."
        }
    }
}

// ===========================================================================
// Pure status, label and copy helpers
// ===========================================================================

fn helper_version(state: &BackendState) -> Option<&str> {
    state
        .helper
        .as_ref()
        .and_then(|helper| helper.version.as_deref())
        .map(str::trim)
        .filter(|version| !version.is_empty())
}

/// True when a located helper is older than the running Airglow build (or its version
/// could not be verified), matching `airglow_core::setup`'s `helper_current` flag.
pub fn helper_needs_refresh(state: &BackendState) -> bool {
    state.helper.is_some() && !state.helper_current
}

fn helper_source_from(helper_present: bool, bundled: bool, zip_cached: bool) -> HelperSource {
    if helper_present {
        if bundled {
            HelperSource::Bundled
        } else {
            HelperSource::Downloaded
        }
    } else if zip_cached {
        HelperSource::Cached
    } else {
        HelperSource::NeedsDownload
    }
}

pub fn helper_source(state: &BackendState) -> HelperSource {
    helper_source_from(
        state.helper.is_some(),
        state.bundled_helper || state.helper.as_ref().is_some_and(|helper| helper.bundled),
        state.helper_pack_zip_cached,
    )
}

fn strip_pawnio_remove_restart_sentence(raw: &str) -> String {
    const MARKER: &str = "Restart Windows to finish removing the previous PawnIO driver";
    let mut out = raw.to_string();
    while let Some(pos) = out.find(MARKER) {
        let start = if pos > 0 && out.as_bytes()[pos - 1] == b' ' {
            pos - 1
        } else {
            pos
        };
        let tail = &out[pos..];
        let end = match tail.find(". ") {
            Some(rel) => pos + rel + 1,
            None => tail.rfind('.').map_or(out.len(), |rel| pos + rel + 1),
        };
        out.replace_range(start..end, "");
    }
    out
}

/// Primary button copy. The busy state always wins so the action is visibly disabled.
pub fn primary_label(state: Option<&BackendState>, busy: bool, op: SetupOp) -> &'static str {
    if busy {
        return match op {
            SetupOp::Install => "Installing…",
            SetupOp::Uninstall => "Removing…",
        };
    }
    match state {
        Some(state) if state.installed && state.needs_update => "Update backend",
        Some(state) if state.installed => "Repair full install",
        _ => "Install everything",
    }
}

/// Emphasizes the primary card button unless the managed backend is already healthy.
pub fn primary_is_emphasized(summary: SetupSummary) -> bool {
    summary.tone != SetupTone::Ok
}

/// One-click action on the Fans page; adapts when the backend is already installed,
/// outdated, or waiting for a Windows restart.
pub fn fans_setup_label(
    state: Option<&BackendState>,
    busy: bool,
    op: SetupOp,
    reboot_pending: bool,
) -> &'static str {
    if busy {
        return match op {
            SetupOp::Install => "Installing…",
            SetupOp::Uninstall => "Removing…",
        };
    }
    if reboot_pending {
        return "Run setup again";
    }
    match state {
        Some(state) if state.installed && state.needs_update => "Update backend",
        Some(state) if state.installed => "Repair full install",
        _ => "Set up automatically",
    }
}

/// Headline status next to the card title.
pub fn summarize(
    state: Option<&BackendState>,
    busy: bool,
    op: SetupOp,
    lhm_connected: bool,
    openrgb_connected: bool,
    openrgb_enabled: bool,
    reboot_pending: bool,
) -> SetupSummary {
    if busy {
        return SetupSummary {
            headline: match op {
                SetupOp::Install => "Installing…",
                SetupOp::Uninstall => "Removing managed backend…",
            },
            tone: SetupTone::Info,
        };
    }
    let Some(state) = state else {
        return SetupSummary {
            headline: "Not set up yet",
            tone: SetupTone::Neutral,
        };
    };
    if !state.installed {
        return SetupSummary {
            headline: "Not set up yet",
            tone: SetupTone::Neutral,
        };
    }
    if state.needs_update {
        return SetupSummary {
            headline: "Backend update available",
            tone: SetupTone::Info,
        };
    }
    let complete = state.lhm_installed
        && state.openrgb_installed
        && state.pawnio_installed
        && state.tasks_installed;
    if !complete {
        return SetupSummary {
            headline: "Partially set up",
            tone: SetupTone::Warm,
        };
    }
    if reboot_pending {
        return SetupSummary {
            headline: "Restart Windows to finish",
            tone: SetupTone::Warm,
        };
    }
    if !lhm_connected {
        return SetupSummary {
            headline: "Installed — sensors offline",
            tone: SetupTone::Warm,
        };
    }
    if openrgb_enabled && !openrgb_connected {
        return SetupSummary {
            headline: "Installed — OpenRGB offline",
            tone: SetupTone::Warm,
        };
    }
    SetupSummary {
        headline: "Full install ready",
        tone: SetupTone::Ok,
    }
}

fn card_intro_from(
    source: HelperSource,
    helper_stale: bool,
    installed: bool,
    needs_update: bool,
) -> String {
    let mut text = String::from("Windows asks for administrator permission once. ");
    match source {
        HelperSource::NeedsDownload => text.push_str(&format!(
            "Airglow downloads a {HELPER_PACK_SIZE_HINT} helper pack and verifies its SHA-256 first. "
        )),
        HelperSource::Cached => {
            text.push_str("Airglow unpacks the cached helper pack first. ");
        }
        HelperSource::Bundled | HelperSource::Downloaded if helper_stale => {
            text.push_str("Airglow looks for the matching helper pack first. ");
        }
        HelperSource::Bundled | HelperSource::Downloaded => {}
    }
    text.push_str("The helper ");
    if needs_update {
        text.push_str(
            "updates the bundled LibreHardwareMonitor, PawnIO, OpenRGB and the Visual C++ runtime in Program Files and restarts the sign-in tasks.",
        );
    } else if installed {
        text.push_str(
            "reinstalls the bundled LibreHardwareMonitor, PawnIO, OpenRGB and the Visual C++ runtime into Program Files and restarts the sign-in tasks.",
        );
    } else {
        text.push_str(
            "installs the bundled LibreHardwareMonitor, PawnIO, OpenRGB and the Visual C++ runtime into Program Files and starts them at sign-in.",
        );
    }
    text
}

/// Plain-language explanation above the row list. Installer copies keep the helper
/// bundled; portable copies mention the ~51 MB helper-pack download.
pub fn card_intro(state: Option<&BackendState>) -> String {
    match state {
        Some(state) => card_intro_from(
            helper_source(state),
            helper_needs_refresh(state),
            state.installed,
            state.needs_update,
        ),
        None => card_intro_from(HelperSource::Bundled, false, false, false),
    }
}

// ===========================================================================
// Row builders
// ===========================================================================

#[derive(Debug, Clone, Copy, Default)]
pub struct SensorsFacts<'a> {
    pub lhm_installed: bool,
    pub pawnio_installed: bool,
    pub lhm_version: Option<&'a str>,
    pub pawnio_version: Option<&'a str>,
    pub reboot_pending: bool,
    pub lhm_connected: bool,
}

pub fn sensors_row_from(facts: SensorsFacts<'_>) -> SetupRow {
    let lhm_version = facts
        .lhm_version
        .map(str::trim)
        .filter(|version| !version.is_empty());
    let pawnio_version = facts
        .pawnio_version
        .map(str::trim)
        .filter(|version| !version.is_empty());

    let detail = if facts.lhm_installed {
        let mut detail = match lhm_version {
            Some(version) => format!("LibreHardwareMonitor {version}"),
            None => "LibreHardwareMonitor".to_string(),
        };
        if facts.pawnio_installed {
            match pawnio_version {
                Some(version) => detail.push_str(&format!(" + PawnIO {version}")),
                None => detail.push_str(" + PawnIO"),
            }
            if facts.reboot_pending {
                detail.push_str(" · restart pending");
            }
        } else {
            detail.push_str(" · PawnIO not detected");
        }
        detail
    } else if facts.lhm_connected {
        "LibreHardwareMonitor detected outside the managed backend".to_string()
    } else if facts.pawnio_installed {
        match pawnio_version {
            Some(version) => {
                format!("PawnIO {version} ready · LibreHardwareMonitor not installed")
            }
            None => "PawnIO driver ready · LibreHardwareMonitor not installed".to_string(),
        }
    } else {
        "LibreHardwareMonitor + PawnIO driver".to_string()
    };

    let (status, tone) = if facts.lhm_installed && facts.reboot_pending {
        ("Restart pending", SetupTone::Warm)
    } else if facts.lhm_connected {
        ("Online", SetupTone::Ok)
    } else if facts.lhm_installed {
        ("Installed", SetupTone::Warm)
    } else {
        ("Not installed", SetupTone::Neutral)
    };

    SetupRow {
        title: "Sensors & fan control",
        detail,
        status,
        tone,
    }
}

pub fn sensors_row(state: &BackendState, lhm_connected: bool, reboot_pending: bool) -> SetupRow {
    sensors_row_from(SensorsFacts {
        lhm_installed: state.lhm_installed,
        pawnio_installed: state.pawnio_installed,
        lhm_version: state
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.components.lhm.as_ref())
            .map(|component| component.version.as_str()),
        pawnio_version: state
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.components.pawnio.as_ref())
            .map(|pawnio| pawnio.version.as_str()),
        reboot_pending,
        lhm_connected,
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OpenRgbFacts<'a> {
    pub installed: bool,
    pub version: Option<&'a str>,
    pub connected: bool,
    pub enabled: bool,
}

pub fn openrgb_row_from(facts: OpenRgbFacts<'_>) -> SetupRow {
    let version = facts
        .version
        .map(str::trim)
        .filter(|version| !version.is_empty());
    let installed_label = match version {
        Some(version) => format!("OpenRGB {version}"),
        None => "OpenRGB".to_string(),
    };
    let detail = if facts.installed {
        if facts.connected {
            format!("{installed_label} · SDK bridge on 127.0.0.1:6742")
        } else if !facts.enabled {
            format!("{installed_label} · SDK bridge disabled in settings")
        } else {
            format!("{installed_label} · waiting for 127.0.0.1:6742")
        }
    } else if facts.connected {
        "OpenRGB detected outside the managed backend".to_string()
    } else {
        "OpenRGB SDK bridge · 127.0.0.1:6742".to_string()
    };

    let (status, tone) = if facts.connected {
        ("Online", SetupTone::Ok)
    } else if facts.installed {
        if facts.enabled {
            ("Installed", SetupTone::Warm)
        } else {
            ("Disabled", SetupTone::Neutral)
        }
    } else {
        ("Not installed", SetupTone::Neutral)
    };

    SetupRow {
        title: "OpenRGB bridge",
        detail,
        status,
        tone,
    }
}

pub fn openrgb_row(state: &BackendState, connected: bool, enabled: bool) -> SetupRow {
    openrgb_row_from(OpenRgbFacts {
        installed: state.openrgb_installed,
        version: state
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.components.openrgb.as_ref())
            .map(|component| component.version.as_str()),
        connected,
        enabled,
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TasksFacts<'a> {
    pub sensors_task: Option<&'a str>,
    pub openrgb_task: Option<&'a str>,
}

pub fn tasks_row_from(facts: TasksFacts<'_>) -> SetupRow {
    let sensors = facts
        .sensors_task
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let openrgb = facts
        .openrgb_task
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let detail = match (sensors, openrgb) {
        (Some(sensors), Some(openrgb)) => format!("{sensors} and {openrgb} start at sign-in"),
        (Some(sensors), None) => format!("{sensors} starts at sign-in · OpenRGB task missing"),
        (None, Some(openrgb)) => format!("{openrgb} starts at sign-in · sensors task missing"),
        (None, None) => "Airglow Sensors and Airglow OpenRGB start at sign-in".to_string(),
    };
    let (status, tone) = match (sensors.is_some(), openrgb.is_some()) {
        (true, true) => ("Installed", SetupTone::Ok),
        (true, false) | (false, true) => ("Partial", SetupTone::Warm),
        (false, false) => ("Not installed", SetupTone::Neutral),
    };
    SetupRow {
        title: "Sign-in tasks",
        detail,
        status,
        tone,
    }
}

pub fn tasks_row(state: &BackendState) -> SetupRow {
    tasks_row_from(TasksFacts {
        sensors_task: state
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.tasks.sensors.as_deref()),
        openrgb_task: state
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.tasks.openrgb.as_deref()),
    })
}

pub fn helper_row_from(
    source: HelperSource,
    helper_version: Option<&str>,
    helper_stale: bool,
) -> SetupRow {
    let version = helper_version
        .map(str::trim)
        .filter(|version| !version.is_empty());
    let app_version = env!("CARGO_PKG_VERSION");
    let (status, tone) = match source {
        HelperSource::Bundled | HelperSource::Downloaded if helper_stale => {
            ("Update helper", SetupTone::Info)
        }
        HelperSource::Bundled => ("Bundled", SetupTone::Ok),
        HelperSource::Downloaded => ("Downloaded", SetupTone::Ok),
        HelperSource::Cached => ("Cached", SetupTone::Info),
        HelperSource::NeedsDownload => ("Needs download", SetupTone::Info),
    };
    let detail = match source {
        HelperSource::Bundled if helper_stale => match version {
            Some(version) => format!(
                "Bundled with Airglow — helper {version} is older than Airglow {app_version}; the matching helper pack downloads on the next run when online."
            ),
            None => format!(
                "Bundled with Airglow — helper version could not be verified for Airglow {app_version}; the matching helper pack downloads on the next run when online."
            ),
        },
        HelperSource::Bundled => match version {
            Some(version) => {
                format!("Bundled with Airglow — helper {version} ships with the installer.")
            }
            None => "Bundled with Airglow — ships with the installer.".to_string(),
        },
        HelperSource::Downloaded if helper_stale => match version {
            Some(version) => format!(
                "Downloaded helper pack — helper {version} is older than Airglow {app_version}; the matching pack downloads on the next run when online."
            ),
            None => format!(
                "Downloaded helper pack — helper version could not be verified for Airglow {app_version}; the matching pack downloads on the next run when online."
            ),
        },
        HelperSource::Downloaded => match version {
            Some(version) => {
                format!("Downloaded helper pack — helper {version} is cached and ready.")
            }
            None => "Downloaded helper pack — cached and ready.".to_string(),
        },
        HelperSource::Cached => format!(
            "Helper pack cached — the {HELPER_PACK_SIZE_HINT} zip is already downloaded; Airglow unpacks it first."
        ),
        HelperSource::NeedsDownload => format!(
            "Needs download — a {HELPER_PACK_SIZE_HINT} helper pack, verified with SHA-256."
        ),
    };
    SetupRow {
        title: "Setup helper",
        detail,
        status,
        tone,
    }
}

pub fn helper_row(state: &BackendState) -> SetupRow {
    helper_row_from(
        helper_source(state),
        helper_version(state),
        helper_needs_refresh(state),
    )
}

/// True when `url` points at Airglow's default local managed LibreHardwareMonitor endpoint.
pub fn is_default_lhm_url(url: &str) -> bool {
    let trimmed = url.trim().trim_end_matches('/');
    let Some(rest) = trimmed
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("http://"))
        .map(|_| &trimmed[7..])
    else {
        return false;
    };
    let rest = match rest.rsplit_once('/') {
        Some((prefix, tail)) if tail.eq_ignore_ascii_case("data.json") => prefix,
        _ => rest,
    }
    .trim_end_matches('/');
    rest.eq_ignore_ascii_case("127.0.0.1:8085") || rest.eq_ignore_ascii_case("localhost:8085")
}

/// True when `host` and `port` point at Airglow's default local managed OpenRGB SDK bridge.
pub fn is_default_openrgb_endpoint(host: &str, port: u16) -> bool {
    let host = host.trim();
    port == 6742
        && (host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost"))
}

/// Optional notice shown on the Full install card when the managed backend is installed
/// but Airglow's endpoint settings point somewhere else.
pub fn custom_endpoint_note(
    installed: bool,
    lhm_url: &str,
    openrgb_enabled: bool,
    openrgb_host: &str,
    openrgb_port: u16,
) -> Option<String> {
    if !installed {
        return None;
    }
    let lhm_trimmed = lhm_url.trim();
    let custom_lhm = !is_default_lhm_url(lhm_trimmed);
    let orgb_host_trimmed = openrgb_host.trim();
    let custom_orgb =
        openrgb_enabled && !is_default_openrgb_endpoint(orgb_host_trimmed, openrgb_port);
    let lhm_label = if lhm_trimmed.is_empty() {
        "(empty)"
    } else {
        lhm_trimmed
    };
    let orgb_label = if orgb_host_trimmed.is_empty() || openrgb_port == 0 {
        "(unconfigured)".to_string()
    } else {
        format!("{orgb_host_trimmed}:{openrgb_port}")
    };
    match (custom_lhm, custom_orgb) {
        (true, true) => Some(format!(
            "Endpoints point outside the managed backend (LHM: {lhm_label}, OpenRGB: {orgb_label}) instead of 127.0.0.1:8085 and 127.0.0.1:6742."
        )),
        (true, false) => Some(format!(
            "LibreHardwareMonitor endpoint is set to {lhm_label} instead of the managed http://127.0.0.1:8085 backend."
        )),
        (false, true) => Some(format!(
            "OpenRGB bridge is set to {orgb_label} instead of the managed 127.0.0.1:6742 backend."
        )),
        (false, false) => None,
    }
}

/// Formats a helper progress update. Percentages are only appended while a download
/// is in progress; "ready" states stay clean.
pub fn format_phase(phase: &str, pct: Option<u8>) -> String {
    let phase = phase.trim();
    if phase.is_empty() {
        return pct.map(|pct| format!("{pct}%")).unwrap_or_default();
    }
    match pct {
        Some(pct) if pct < 100 && !phase.ends_with('%') => format!("{phase} {pct}%"),
        _ => phase.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airglow_core::setup::HelperLocation;

    fn base_state() -> BackendState {
        BackendState {
            backend_dir: PathBuf::from(r"C:\Program Files\Airglow\Backend"),
            manifest: None,
            helper: None,
            helper_pack_zip: PathBuf::from(
                r"C:\Users\test\AppData\Local\Airglow\setup-cache\Airglow-Helper-windows-x64.zip",
            ),
            helper_pack_zip_cached: false,
            helper_current: false,
            last_result: None,
            installed: false,
            lhm_installed: false,
            openrgb_installed: false,
            pawnio_installed: false,
            tasks_installed: false,
            needs_update: false,
            bundled_helper: false,
        }
    }

    fn helper_location(version: Option<&str>, bundled: bool) -> HelperLocation {
        HelperLocation {
            helper_exe: PathBuf::from(if bundled {
                r"C:\Program Files\Airglow\AirglowSetup.exe"
            } else {
                r"C:\Users\test\AppData\Local\Airglow\helper-pack\extracted\AirglowSetup.exe"
            }),
            payload_dir: PathBuf::from(r"C:\Program Files\Airglow\payload"),
            version: version.map(str::to_string),
            bundled,
        }
    }

    fn installed_state() -> BackendState {
        BackendState {
            installed: true,
            lhm_installed: true,
            openrgb_installed: true,
            pawnio_installed: true,
            tasks_installed: true,
            ..base_state()
        }
    }

    #[test]
    fn primary_labels_follow_install_state() {
        let mut state = base_state();
        assert_eq!(primary_label(None, false, SetupOp::Install), "Install everything");
        assert_eq!(primary_label(Some(&state), false, SetupOp::Install), "Install everything");

        state.installed = true;
        assert_eq!(primary_label(Some(&state), false, SetupOp::Install), "Repair full install");
        assert_eq!(primary_label(Some(&state), true, SetupOp::Install), "Installing…");
        assert_eq!(primary_label(Some(&state), true, SetupOp::Uninstall), "Removing…");

        state.needs_update = true;
        assert_eq!(primary_label(Some(&state), false, SetupOp::Install), "Update backend");
        assert_eq!(primary_label(Some(&state), true, SetupOp::Install), "Installing…");

        // A needs_update flag without an installed backend still offers a fresh install.
        let odd = BackendState {
            needs_update: true,
            ..base_state()
        };
        assert_eq!(primary_label(Some(&odd), false, SetupOp::Install), "Install everything");
    }

    #[test]
    fn fans_action_labels() {
        let mut state = base_state();
        assert_eq!(fans_setup_label(None, false, SetupOp::Install, false), "Set up automatically");
        assert_eq!(
            fans_setup_label(Some(&state), false, SetupOp::Install, false),
            "Set up automatically"
        );
        assert_eq!(fans_setup_label(Some(&state), true, SetupOp::Install, false), "Installing…");
        assert_eq!(fans_setup_label(Some(&state), true, SetupOp::Uninstall, false), "Removing…");

        state.installed = true;
        assert_eq!(
            fans_setup_label(Some(&state), false, SetupOp::Install, false),
            "Repair full install"
        );
        assert_eq!(
            fans_setup_label(Some(&state), false, SetupOp::Install, true),
            "Run setup again"
        );

        state.needs_update = true;
        assert_eq!(
            fans_setup_label(Some(&state), false, SetupOp::Install, false),
            "Update backend"
        );
        assert_eq!(fans_setup_label(Some(&state), true, SetupOp::Install, true), "Installing…");
    }

    #[test]
    fn summary_covers_install_states() {
        let not_set_up = SetupSummary {
            headline: "Not set up yet",
            tone: SetupTone::Neutral,
        };
        assert_eq!(
            summarize(None, false, SetupOp::Install, false, false, true, false),
            not_set_up
        );
        assert_eq!(
            summarize(Some(&base_state()), false, SetupOp::Install, false, false, true, false),
            not_set_up
        );

        let installed = installed_state();
        assert_eq!(
            summarize(Some(&installed), false, SetupOp::Install, true, true, true, false),
            SetupSummary {
                headline: "Full install ready",
                tone: SetupTone::Ok,
            }
        );
        assert_eq!(
            summarize(Some(&installed), false, SetupOp::Install, false, true, true, false),
            SetupSummary {
                headline: "Installed — sensors offline",
                tone: SetupTone::Warm,
            }
        );
        assert_eq!(
            summarize(Some(&installed), false, SetupOp::Install, true, false, true, false),
            SetupSummary {
                headline: "Installed — OpenRGB offline",
                tone: SetupTone::Warm,
            }
        );
        // A bridge disabled in Settings is expected to be offline, so the install is ready.
        assert_eq!(
            summarize(Some(&installed), false, SetupOp::Install, true, false, false, false),
            SetupSummary {
                headline: "Full install ready",
                tone: SetupTone::Ok,
            }
        );
        assert_eq!(
            summarize(Some(&installed), false, SetupOp::Install, true, true, true, true),
            SetupSummary {
                headline: "Restart Windows to finish",
                tone: SetupTone::Warm,
            }
        );
        assert_eq!(
            summarize(Some(&installed), true, SetupOp::Install, true, true, true, false),
            SetupSummary {
                headline: "Installing…",
                tone: SetupTone::Info,
            }
        );
        assert_eq!(
            summarize(Some(&installed), true, SetupOp::Uninstall, true, true, true, false),
            SetupSummary {
                headline: "Removing managed backend…",
                tone: SetupTone::Info,
            }
        );

        let partial = BackendState {
            openrgb_installed: false,
            ..installed.clone()
        };
        assert_eq!(
            summarize(Some(&partial), false, SetupOp::Install, true, true, true, false),
            SetupSummary {
                headline: "Partially set up",
                tone: SetupTone::Warm,
            }
        );

        let missing_pawnio = BackendState {
            pawnio_installed: false,
            ..installed.clone()
        };
        assert_eq!(
            summarize(Some(&missing_pawnio), false, SetupOp::Install, true, true, true, false),
            SetupSummary {
                headline: "Partially set up",
                tone: SetupTone::Warm,
            }
        );

        let update = BackendState {
            needs_update: true,
            ..installed
        };
        assert_eq!(
            summarize(Some(&update), false, SetupOp::Install, true, true, true, false),
            SetupSummary {
                headline: "Backend update available",
                tone: SetupTone::Info,
            }
        );
    }

    #[test]
    fn format_phase_appends_percent_only_while_downloading() {
        assert_eq!(
            format_phase("Downloading the full-install helper pack…", Some(0)),
            "Downloading the full-install helper pack… 0%"
        );
        assert_eq!(
            format_phase("Downloading the full-install helper pack…", Some(42)),
            "Downloading the full-install helper pack… 42%"
        );
        assert_eq!(
            format_phase("Setup helper is ready.", Some(100)),
            "Setup helper is ready."
        );
        assert_eq!(
            format_phase("Unpacking the setup helper…", None),
            "Unpacking the setup helper…"
        );
        assert_eq!(
            format_phase("Downloading… 50%", Some(50)),
            "Downloading… 50%"
        );
        assert_eq!(format_phase("  ", Some(50)), "50%");
        assert_eq!(format_phase("  ", None), "");
    }

    #[test]
    fn sensors_row_reports_versions_and_live_state() {
        let installed_facts = SensorsFacts {
            lhm_installed: true,
            pawnio_installed: true,
            lhm_version: Some("0.9.6"),
            pawnio_version: Some("2.2.0"),
            reboot_pending: false,
            lhm_connected: false,
        };
        let online = sensors_row_from(SensorsFacts {
            lhm_connected: true,
            ..installed_facts
        });
        assert_eq!(online.title, "Sensors & fan control");
        assert_eq!(online.detail, "LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0");
        assert_eq!(online.status, "Online");
        assert_eq!(online.tone, SetupTone::Ok);

        let reboot = sensors_row_from(SensorsFacts {
            reboot_pending: true,
            ..installed_facts
        });
        assert_eq!(
            reboot.detail,
            "LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0 · restart pending"
        );
        assert_eq!(reboot.status, "Restart pending");
        assert_eq!(reboot.tone, SetupTone::Warm);

        let reboot_while_online = sensors_row_from(SensorsFacts {
            reboot_pending: true,
            lhm_connected: true,
            ..installed_facts
        });
        assert_eq!(
            reboot_while_online.detail,
            "LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0 · restart pending"
        );
        assert_eq!(reboot_while_online.status, "Restart pending");
        assert_eq!(reboot_while_online.tone, SetupTone::Warm);

        let missing_pawnio = sensors_row_from(SensorsFacts {
            lhm_installed: true,
            pawnio_installed: false,
            lhm_version: Some("0.9.6"),
            pawnio_version: None,
            reboot_pending: false,
            lhm_connected: false,
        });
        assert_eq!(
            missing_pawnio.detail,
            "LibreHardwareMonitor 0.9.6 · PawnIO not detected"
        );
        assert_eq!(missing_pawnio.status, "Installed");
        assert_eq!(missing_pawnio.tone, SetupTone::Warm);

        let manual = sensors_row_from(SensorsFacts {
            lhm_connected: true,
            ..SensorsFacts::default()
        });
        assert_eq!(
            manual.detail,
            "LibreHardwareMonitor detected outside the managed backend"
        );
        assert_eq!(manual.status, "Online");
        assert_eq!(manual.tone, SetupTone::Ok);

        let none = sensors_row_from(SensorsFacts::default());
        assert_eq!(none.detail, "LibreHardwareMonitor + PawnIO driver");
        assert_eq!(none.status, "Not installed");
        assert_eq!(none.tone, SetupTone::Neutral);
    }

    #[test]
    fn openrgb_row_reports_bridge_state() {
        let online = openrgb_row_from(OpenRgbFacts {
            installed: true,
            version: Some("1.1"),
            connected: true,
            enabled: true,
        });
        assert_eq!(online.title, "OpenRGB bridge");
        assert_eq!(online.detail, "OpenRGB 1.1 · SDK bridge on 127.0.0.1:6742");
        assert_eq!(online.status, "Online");
        assert_eq!(online.tone, SetupTone::Ok);

        let waiting = openrgb_row_from(OpenRgbFacts {
            installed: true,
            version: Some("1.1"),
            connected: false,
            enabled: true,
        });
        assert_eq!(waiting.detail, "OpenRGB 1.1 · waiting for 127.0.0.1:6742");
        assert_eq!(waiting.status, "Installed");
        assert_eq!(waiting.tone, SetupTone::Warm);

        let disabled = openrgb_row_from(OpenRgbFacts {
            installed: true,
            version: Some("1.1"),
            connected: false,
            enabled: false,
        });
        assert_eq!(
            disabled.detail,
            "OpenRGB 1.1 · SDK bridge disabled in settings"
        );
        assert_eq!(disabled.status, "Disabled");
        assert_eq!(disabled.tone, SetupTone::Neutral);

        let external = openrgb_row_from(OpenRgbFacts {
            connected: true,
            enabled: true,
            ..OpenRgbFacts::default()
        });
        assert_eq!(
            external.detail,
            "OpenRGB detected outside the managed backend"
        );
        assert_eq!(external.status, "Online");
        assert_eq!(external.tone, SetupTone::Ok);

        let none = openrgb_row_from(OpenRgbFacts::default());
        assert_eq!(none.detail, "OpenRGB SDK bridge · 127.0.0.1:6742");
        assert_eq!(none.status, "Not installed");
        assert_eq!(none.tone, SetupTone::Neutral);
    }

    #[test]
    fn tasks_row_reports_sign_in_tasks() {
        let both = tasks_row_from(TasksFacts {
            sensors_task: Some("Airglow Sensors"),
            openrgb_task: Some("Airglow OpenRGB"),
        });
        assert_eq!(
            both.detail,
            "Airglow Sensors and Airglow OpenRGB start at sign-in"
        );
        assert_eq!(both.status, "Installed");
        assert_eq!(both.tone, SetupTone::Ok);

        let partial = tasks_row_from(TasksFacts {
            sensors_task: Some("Airglow Sensors"),
            openrgb_task: None,
        });
        assert_eq!(
            partial.detail,
            "Airglow Sensors starts at sign-in · OpenRGB task missing"
        );
        assert_eq!(partial.status, "Partial");
        assert_eq!(partial.tone, SetupTone::Warm);

        let other_partial = tasks_row_from(TasksFacts {
            sensors_task: None,
            openrgb_task: Some("Airglow OpenRGB"),
        });
        assert_eq!(
            other_partial.detail,
            "Airglow OpenRGB starts at sign-in · sensors task missing"
        );
        assert_eq!(other_partial.status, "Partial");

        let none = tasks_row_from(TasksFacts::default());
        assert_eq!(
            none.detail,
            "Airglow Sensors and Airglow OpenRGB start at sign-in"
        );
        assert_eq!(none.status, "Not installed");
        assert_eq!(none.tone, SetupTone::Neutral);
    }

    #[test]
    fn helper_source_prefers_bundled_then_downloaded_then_cache() {
        assert_eq!(helper_source_from(true, true, false), HelperSource::Bundled);
        assert_eq!(
            helper_source_from(true, false, false),
            HelperSource::Downloaded
        );
        assert_eq!(helper_source_from(false, false, true), HelperSource::Cached);
        assert_eq!(
            helper_source_from(false, false, false),
            HelperSource::NeedsDownload
        );
        // A cached zip does not outrank an already-extracted helper.
        assert_eq!(
            helper_source_from(true, false, true),
            HelperSource::Downloaded
        );

        let mut state = base_state();
        assert_eq!(helper_source(&state), HelperSource::NeedsDownload);

        state.helper_pack_zip_cached = true;
        assert_eq!(helper_source(&state), HelperSource::Cached);

        state.helper = Some(helper_location(Some(env!("CARGO_PKG_VERSION")), true));
        state.bundled_helper = true;
        assert_eq!(helper_source(&state), HelperSource::Bundled);

        state.bundled_helper = false;
        state.helper = Some(helper_location(None, false));
        assert_eq!(helper_source(&state), HelperSource::Downloaded);
    }

    #[test]
    fn helper_freshness_matches_core_helper_current_flag() {
        let app = env!("CARGO_PKG_VERSION");
        let mut state = base_state();
        assert!(!helper_needs_refresh(&state));

        state.helper = Some(helper_location(Some(app), true));
        state.helper_current = true;
        assert!(!helper_needs_refresh(&state));

        state.helper = Some(helper_location(Some("2.10.0"), true));
        state.helper_current = false;
        assert!(helper_needs_refresh(&state));

        // Unreadable PE version metadata (`version: None`) has `helper_current = false`,
        // matching `airglow_core::setup::is_current_helper`.
        state.helper = Some(helper_location(None, true));
        state.helper_current = false;
        assert!(helper_needs_refresh(&state));
    }

    #[test]
    fn helper_row_explains_source_and_download_size() {
        let app = env!("CARGO_PKG_VERSION");
        let bundled = helper_row_from(HelperSource::Bundled, Some(app), false);
        assert_eq!(bundled.title, "Setup helper");
        assert_eq!(bundled.status, "Bundled");
        assert_eq!(bundled.tone, SetupTone::Ok);
        assert_eq!(
            bundled.detail,
            format!("Bundled with Airglow — helper {app} ships with the installer.")
        );

        let stale = helper_row_from(HelperSource::Bundled, Some("2.10.0"), true);
        assert_eq!(stale.status, "Update helper");
        assert_eq!(stale.tone, SetupTone::Info);
        assert!(
            stale
                .detail
                .starts_with("Bundled with Airglow — helper 2.10.0 is older than Airglow")
        );
        assert!(stale.detail.contains("matching helper pack"));

        let downloaded = helper_row_from(HelperSource::Downloaded, Some(app), false);
        assert_eq!(downloaded.status, "Downloaded");
        assert_eq!(
            downloaded.detail,
            format!("Downloaded helper pack — helper {app} is cached and ready.")
        );

        let cached = helper_row_from(HelperSource::Cached, None, false);
        assert_eq!(cached.status, "Cached");
        assert!(cached.detail.starts_with("Helper pack cached"));
        assert!(cached.detail.contains("~51 MB"));

        let download = helper_row_from(HelperSource::NeedsDownload, None, false);
        assert_eq!(download.status, "Needs download");
        assert!(download.detail.starts_with("Needs download"));
        assert!(download.detail.contains("~51 MB"));
        assert!(download.detail.contains("SHA-256"));

        let mut state = base_state();
        state.helper = Some(helper_location(Some(app), true));
        state.helper_current = true;
        state.bundled_helper = true;
        let row = helper_row(&state);
        assert_eq!(row.status, "Bundled");
    }

    #[test]
    fn card_intro_adapts_to_bundled_portable_and_repair() {
        let base = card_intro_from(HelperSource::Bundled, false, false, false);
        assert_eq!(
            base,
            "Windows asks for administrator permission once. The helper installs the bundled LibreHardwareMonitor, PawnIO, OpenRGB and the Visual C++ runtime into Program Files and starts them at sign-in."
        );
        assert_eq!(card_intro(None), base);

        let portable = card_intro_from(HelperSource::NeedsDownload, false, false, false);
        assert!(portable.contains("~51 MB"));
        assert!(portable.contains("SHA-256"));
        assert!(portable.ends_with("and starts them at sign-in."));

        let cached = card_intro_from(HelperSource::Cached, false, false, false);
        assert!(cached.contains("unpacks the cached helper pack"));
        assert!(!cached.contains("~51 MB"));

        let repair = card_intro_from(HelperSource::Bundled, false, true, false);
        assert!(repair.contains("reinstalls the bundled"));
        assert!(repair.contains("restarts the sign-in tasks"));
        assert!(!repair.contains("~51 MB"));

        let update = card_intro_from(HelperSource::Bundled, false, true, true);
        assert!(update.contains("updates the bundled"));
        assert!(update.contains("restarts the sign-in tasks"));

        let stale = card_intro_from(HelperSource::Bundled, true, true, false);
        assert!(stale.contains("matching helper pack"));
        assert!(stale.contains("reinstalls the bundled"));
    }

    #[test]
    fn post_reboot_sensors_row_drops_stale_restart_pending() {
        let tmp = std::env::temp_dir().join(format!(
            "airglow_setup_ui_manifest_test_{}.json",
            std::process::id()
        ));
        let json = r#"{
            "helper_version": "3.0.0",
            "components": {
                "lhm": { "version": "0.9.6", "path": "C:\\Program Files\\Airglow\\Backend\\LibreHardwareMonitor\\LibreHardwareMonitor.exe" },
                "pawnio": { "version": "2.2.0", "reboot_required": true }
            }
        }"#;
        std::fs::write(&tmp, json).unwrap();
        let manifest = setup::InstalledBackendManifest::load(&tmp)
            .unwrap()
            .unwrap();
        let _ = std::fs::remove_file(&tmp);

        let backend = BackendState {
            manifest: Some(manifest),
            ..installed_state()
        };
        let mut ui = SetupUiState {
            backend: Some(backend),
            result_fresh: false,
            ..SetupUiState::default()
        };
        let state = ui.backend.as_ref().unwrap();

        // Still offline after install -> reboot note and Sensors row both show restart pending.
        let reboot_offline = ui.reboot_note_visible(false);
        assert!(reboot_offline);
        let offline_row = sensors_row(state, false, reboot_offline);
        assert!(offline_row.detail.contains("restart pending"));
        assert_eq!(offline_row.status, "Restart pending");
        assert_eq!(offline_row.tone, SetupTone::Warm);

        // After Windows reboot, LHM is online again -> reboot note clears and Sensors row
        // drops stale "restart pending" even though backend.json still has reboot_required.
        let reboot_after = ui.reboot_note_visible(true);
        assert!(!reboot_after);
        let online_row = sensors_row(state, true, reboot_after);
        assert!(!online_row.detail.contains("restart pending"));
        assert_eq!(online_row.detail, "LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0");
        assert_eq!(online_row.status, "Online");
        assert_eq!(online_row.tone, SetupTone::Ok);

        // Fresh in-session run with reboot required keeps Restart pending even if LHM connects.
        ui.result_fresh = true;
        let reboot_fresh = ui.reboot_note_visible(true);
        assert!(reboot_fresh);
        let fresh_row = sensors_row(ui.backend.as_ref().unwrap(), true, reboot_fresh);
        assert!(fresh_row.detail.contains("restart pending"));
        assert_eq!(fresh_row.status, "Restart pending");
        assert_eq!(fresh_row.tone, SetupTone::Warm);
    }

    #[test]
    fn refresh_clears_last_error_and_stale_result_while_preserving_freshness() {
        let mut ui = SetupUiState {
            last_error: Some("Could not fetch SHA256SUMS.txt".to_string()),
            result: Some(SetupResult::error("old failure", 1)),
            ..SetupUiState::default()
        };

        let mut external_ok = SetupResult::ok("Airglow full install finished.", 0);
        external_ok.finished_at_unix = 1_700_000_100;
        let mut backend_ok = installed_state();
        backend_ok.last_result = Some(external_ok.clone());
        ui.apply_refreshed_backend(backend_ok);
        assert!(ui.last_error.is_none());
        assert!(ui.error_message().is_none());
        assert_eq!(ui.result, Some(external_ok));
        assert!(!ui.result_fresh);

        // Removing setup-result.json on disk clears the old UI result.
        ui.apply_refreshed_backend(base_state());
        assert!(ui.result.is_none());
        assert!(!ui.result_fresh);

        // Refreshing right after an in-session run preserves result_fresh if timestamps match.
        let mut fresh = SetupResult::ok("Airglow full install finished.", 3010);
        fresh.reboot_required = true;
        fresh.finished_at_unix = 1_700_000_200;
        ui.finish(Ok(fresh.clone()));
        assert!(ui.result_fresh);

        let mut same_backend = installed_state();
        same_backend.last_result = Some(fresh);
        ui.apply_refreshed_backend(same_backend);
        assert!(ui.result_fresh);

        let mut newer = SetupResult::ok("External run.", 0);
        newer.finished_at_unix = 1_700_000_300;
        let mut newer_backend = installed_state();
        newer_backend.last_result = Some(newer);
        ui.apply_refreshed_backend(newer_backend);
        assert!(!ui.result_fresh);
    }

    #[test]
    fn banner_log_emphasis_and_custom_endpoint_rules() {
        // Persisted clean success hides the redundant banner on healthy boot.
        let mut ui = SetupUiState {
            result: Some(SetupResult::ok("Airglow full install finished.", 0)),
            result_fresh: false,
            ..SetupUiState::default()
        };
        assert!(!ui.show_success_banner(false));
        assert!(ui.show_success_banner(true));

        ui.result_fresh = true;
        assert!(ui.show_success_banner(false));

        let mut with_warning = SetupResult::ok("Airglow full install finished.", 0);
        with_warning.warnings.push("OpenRGB started directly.".to_string());
        ui.result = Some(with_warning);
        ui.result_fresh = false;
        assert!(ui.show_success_banner(false));

        // Pre-helper task errors do not claim a helper setup.log was written.
        let task_err = SetupUiState {
            last_error: Some("Offline".to_string()),
            result: Some(SetupResult::error("prior helper error", 1)),
            ..SetupUiState::default()
        };
        assert!(!task_err.has_helper_error_log());
        let helper_err = SetupUiState {
            result: Some(SetupResult::error("PawnIO failed", 1)),
            ..SetupUiState::default()
        };
        assert!(helper_err.has_helper_error_log());

        // Primary CTA demotes when healthy.
        assert!(!primary_is_emphasized(SetupSummary {
            headline: "Full install ready",
            tone: SetupTone::Ok,
        }));
        assert!(primary_is_emphasized(SetupSummary {
            headline: "Not set up yet",
            tone: SetupTone::Neutral,
        }));
        assert!(primary_is_emphasized(SetupSummary {
            headline: "Backend update available",
            tone: SetupTone::Info,
        }));

        // Custom endpoint notes.
        assert!(custom_endpoint_note(false, "http://10.0.0.5:8085", true, "10.0.0.5", 7000).is_none());
        assert!(custom_endpoint_note(true, "http://127.0.0.1:8085", true, "127.0.0.1", 6742).is_none());
        assert!(
            custom_endpoint_note(true, "http://localhost:8085/data.json", false, "10.0.0.5", 7000)
                .is_none()
        );
        assert!(
            custom_endpoint_note(true, "http://192.168.1.9:8085", true, "127.0.0.1", 6742)
                .is_some_and(|msg| msg.contains("192.168.1.9:8085"))
        );
        assert!(
            custom_endpoint_note(true, "", true, "127.0.0.1", 6742)
                .is_some_and(|msg| msg.contains("(empty)"))
        );
        assert!(
            custom_endpoint_note(true, "http://127.0.0.1:8085", true, "127.0.0.1", 6743)
                .is_some_and(|msg| msg.contains("127.0.0.1:6743"))
        );
        // UTF-8 safety on arbitrary non-ASCII input.
        assert!(custom_endpoint_note(true, "http://éééééé", true, "127.0.0.1", 6742).is_some());
    }

    #[test]
    fn setup_state_tracks_phase_and_successful_result() {
        let mut state = SetupUiState::default();
        assert!(!state.busy);
        assert_eq!(state.phase_text(), "Preparing the full install…");

        state.begin_run("Preparing the full install…");
        assert!(state.busy);
        assert_eq!(state.phase_text(), "Preparing the full install…");

        // The background task writes only to the shared slot; HousekeepingTick syncs it.
        *state.phase.lock().unwrap() = "Downloading the full-install helper pack… 42%".to_string();
        assert_eq!(state.phase_text(), "Preparing the full install…");
        state.sync_phase();
        assert_eq!(
            state.phase_text(),
            "Downloading the full-install helper pack… 42%"
        );

        let mut result = SetupResult::ok("Airglow full install finished.", 0);
        result
            .warnings
            .push("OpenRGB was started directly.".to_string());
        state.finish(Ok(result));

        assert!(!state.busy);
        assert_eq!(state.phase_text(), "Preparing the full install…");
        assert!(state.error_message().is_none());
        assert_eq!(state.result_title(), "Setup complete");
        assert_eq!(
            state.displayed_warnings(),
            &["OpenRGB was started directly.".to_string()]
        );
        assert_eq!(
            state.success_notice_message(),
            "Airglow full install finished."
        );
        assert!(state.result.as_ref().is_some_and(|result| result.ok));
    }

    #[test]
    fn setup_state_tracks_task_and_helper_errors() {
        let mut state = SetupUiState::default();
        state.begin_run("Preparing the full install…");
        state.finish(Err("Administrator permission was declined.".to_string()));
        assert!(!state.busy);
        assert_eq!(
            state.error_message(),
            Some("Administrator permission was declined.")
        );
        assert_eq!(state.result_title(), "Setup didn't finish");
        assert!(state.success_result().is_none());
        assert!(state.displayed_warnings().is_empty());

        let mut failed = SetupUiState::default();
        failed.finish(Ok(SetupResult::error("PawnIO driver setup failed.", 1)));
        assert_eq!(failed.result_title(), "Setup needs attention");
        assert_eq!(failed.error_message(), Some("PawnIO driver setup failed."));
        assert_eq!(
            failed.success_notice_message(),
            "Airglow full install finished."
        );

        // Persisted failures are labelled as prior results.
        let persisted = SetupUiState {
            result: Some(SetupResult::error("old failure", 1)),
            ..SetupUiState::default()
        };
        assert_eq!(persisted.result_title(), "Last setup error");

        // A task error wins over a stale previous success.
        let stale = SetupUiState {
            result: Some(SetupResult::ok("previous success", 0)),
            last_error: Some("Could not fetch SHA256SUMS.txt".to_string()),
            ..SetupUiState::default()
        };
        assert_eq!(
            stale.error_message(),
            Some("Could not fetch SHA256SUMS.txt")
        );
        assert_eq!(stale.result_title(), "Setup didn't finish");
        assert!(stale.displayed_warnings().is_empty());
    }

    #[test]
    fn reboot_note_is_fresh_aware_and_message_drops_stale_restart_copy() {
        let mut result = SetupResult::ok(
            "Airglow full install finished. Restart Windows to finish activating PawnIO.",
            3010,
        );
        result.reboot_required = true;

        let mut state = SetupUiState {
            result: Some(result),
            result_fresh: true,
            ..SetupUiState::default()
        };
        assert!(state.reboot_pending());
        assert!(state.reboot_note_visible(true));
        assert!(state.reboot_note_visible(false));
        assert_eq!(
            state.success_notice_message(),
            "Airglow full install finished."
        );
        assert_eq!(state.result_title(), "Setup complete");

        // After a reboot the persisted result still says reboot_required; once LHM is
        // online again the note hides and the stale restart sentence stays out of copy.
        state.result_fresh = false;
        assert!(!state.reboot_note_visible(true));
        assert!(state.reboot_note_visible(false));
        assert_eq!(state.result_title(), "Last setup result");
        assert_eq!(
            state.success_notice_message(),
            "Airglow full install finished."
        );
    }

    #[test]
    fn reboot_helpers_distinguish_pawnio_from_vcredist() {
        let mut vc_result = SetupResult::ok(
            "Airglow full install finished. Sensors and fan control are running. OpenRGB starts after Windows restarts. Restart Windows to finish installing the Visual C++ runtime.",
            3010,
        );
        vc_result.reboot_required = true;

        let mut vc_state = SetupUiState {
            result: Some(vc_result),
            result_fresh: true,
            ..SetupUiState::default()
        };
        assert!(!vc_state.pawnio_reboot_pending());
        assert!(vc_state.vcredist_reboot_pending());
        assert_eq!(
            vc_state.reboot_detail_text(),
            "The Visual C++ runtime finishes installing after the restart (OpenRGB starts afterwards)."
        );
        assert_eq!(
            vc_state.success_notice_message(),
            "Airglow full install finished. Sensors and fan control are running. OpenRGB starts after Windows restarts."
        );
        assert!(vc_state.reboot_note_visible_for(true, false, true));

        // After restarting, once OpenRGB connects, the persisted VC++ reboot notice hides.
        vc_state.result_fresh = false;
        assert!(vc_state.reboot_note_visible_for(true, false, true));
        assert!(!vc_state.reboot_note_visible_for(true, true, true));
        assert!(!vc_state.reboot_note_visible_for(true, false, false));

        // PawnIO restart stays keyed on LHM connectivity and keeps PawnIO messaging.
        let mut pawnio_result = SetupResult::ok(
            "Airglow full install finished. Restart Windows to finish activating PawnIO.",
            3010,
        );
        pawnio_result.reboot_required = true;
        let pawnio_state = SetupUiState {
            result: Some(pawnio_result),
            result_fresh: false,
            ..SetupUiState::default()
        };
        assert!(pawnio_state.pawnio_reboot_pending());
        assert!(!pawnio_state.vcredist_reboot_pending());
        assert_eq!(
            pawnio_state.reboot_detail_text(),
            "PawnIO finishes activating after the restart."
        );
        assert!(pawnio_state.reboot_note_visible_for(false, true, true));
        assert!(!pawnio_state.reboot_note_visible_for(true, false, true));

        // PawnIO uninstall reboot instructs the user to click Repair full install after restarting.
        let mut pawnio_uninstall_result = SetupResult::ok(
            "Airglow full install finished. Restart Windows to finish removing the previous PawnIO driver, then run Repair full install to install PawnIO 2.2.0.",
            3010,
        );
        pawnio_uninstall_result.reboot_required = true;
        let pawnio_uninstall_state = SetupUiState {
            result: Some(pawnio_uninstall_result),
            result_fresh: true,
            ..SetupUiState::default()
        };
        assert_eq!(
            pawnio_uninstall_state.reboot_detail_text(),
            "Click Repair full install after the restart to finish installing PawnIO."
        );
        assert_eq!(
            pawnio_uninstall_state.success_notice_message(),
            "Airglow full install finished."
        );
    }

    #[test]
    fn uninstall_op_tracks_removing_copy_and_completion_titles() {
        let mut ui = SetupUiState::default();
        ui.begin_uninstall("");
        assert!(ui.busy);
        assert_eq!(ui.op, SetupOp::Uninstall);
        assert_eq!(ui.phase_text(), "Removing managed backend…");

        ui.finish(Ok(SetupResult::ok("Managed backend removed.", 0)));
        assert!(!ui.busy);
        assert_eq!(ui.result_title(), "Backend removed");
        assert_eq!(ui.success_notice_message(), "Managed backend removed.");

        let mut fail_helper = SetupUiState::default();
        fail_helper.begin_uninstall("Removing managed backend…");
        fail_helper.finish(Ok(SetupResult::error("Service stop timed out.", 1)));
        assert_eq!(fail_helper.result_title(), "Backend removal failed");

        let mut fail_task = SetupUiState::default();
        fail_task.begin_uninstall("Removing managed backend…");
        fail_task.finish(Err("Administrator permission was declined.".into()));
        assert_eq!(fail_task.result_title(), "Backend removal failed");
    }

    #[test]
    fn log_path_prefers_current_result_log_and_falls_back_to_setup_log() {
        let mut state = SetupUiState::default();
        assert_eq!(state.log_path(), setup::log_file());

        let mut result = SetupResult::ok("done", 0);
        result.log_file = Some(r"C:\Custom\setup.log".to_string());
        state.result = Some(result);
        assert_eq!(state.log_path(), PathBuf::from(r"C:\Custom\setup.log"));

        // A task-level failure (e.g. helper download) points at the standard log.
        state.last_error = Some("download failed".to_string());
        assert_eq!(state.log_path(), setup::log_file());
    }

    #[test]
    fn load_reads_backend_state_without_panicking() {
        let state = SetupUiState::load();
        assert!(state.backend.is_some());
        assert!(!state.busy);
        assert!(state.phase_line.is_empty());
    }
}
