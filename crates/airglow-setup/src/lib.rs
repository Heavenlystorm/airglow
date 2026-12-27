//! Airglow full-install helper library.
//!
//! `AirglowSetup.exe` is a small, self-contained Windows helper that gives Airglow a
//! one-click full install: it installs the PawnIO driver, unpacks and configures the
//! bundled LibreHardwareMonitor and OpenRGB backends, registers their sign-in tasks,
//! and verifies that both loopback servers came up.
//!
//! The crate is also the shared source of truth for backend paths, payload pins and
//! the on-disk backend manifest. `airglow-core` depends on this library so the app and
//! the helper always agree about where the managed backend lives.

pub mod args;
pub mod autostart;
pub mod config_xml;
pub mod install;
pub mod log;
pub mod manifest;
#[cfg(windows)]
pub mod managed_socket;
pub mod openrgb;
pub mod paths;
pub mod pawnio;
pub mod payload;
pub mod result;
pub mod tasks;
pub mod vcredist;
pub mod win;
pub mod zip_extract;

pub use manifest::{
    AutostartKind, BackendManifest, DisabledAutostart, InstalledComponent, InstalledComponents,
    InstalledPawnio, InstalledTasks,
};
pub use payload::{ComponentLock, PayloadLock, payload_lock};
pub use result::{SetupResult, SetupStatus};

/// Version of the setup helper and Airglow release it ships with.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Release asset name for the portable helper pack. Deliberately versionless so
/// older Airglow builds can always fetch the newest compatible helper from the
/// latest stable release.
pub const HELPER_PACK_ASSET: &str = "Airglow-Helper-windows-x64.zip";
pub const HELPER_PACK_SHA_ASSET: &str = "SHA256SUMS.txt";

pub const SETUP_EXE_NAME: &str = "AirglowSetup.exe";
pub const BACKEND_MANIFEST_NAME: &str = "backend.json";

pub const LHM_ASSET: &str = "LibreHardwareMonitor.zip";
pub const OPENRGB_ASSET: &str = "OpenRGB.zip";
pub const PAWNIO_ASSET: &str = "PawnIO_setup.exe";
pub const VCREDIST_ASSET: &str = "vc_redist.x64.exe";

/// Oldest Microsoft Visual C++ v14 runtime the bundled OpenRGB can load. OpenRGB 1.1's
/// `OpenRGB.exe` was linked with MSVC 14.44 (checked 2026-12-15), and Microsoft requires
/// the installed runtime to be the same as or newer than the build tools.
pub const VCRUNTIME_MIN: &str = "14.44";

pub const LHM_DIR_NAME: &str = "LibreHardwareMonitor";
pub const LHM_EXE: &str = "LibreHardwareMonitor.exe";
pub use openrgb::server::{OPENRGB_DIR_NAME, OPENRGB_EXE, OPENRGB_SERVER_ARGS};
pub const LHM_CONFIG_FILE: &str = "LibreHardwareMonitor.config";

pub const LHM_TASK_NAME: &str = "Airglow Sensors";
pub const OPENRGB_TASK_NAME: &str = "Airglow OpenRGB";

pub const LHM_URL: &str = "http://127.0.0.1:8085";
pub const LHM_PORT: u16 = 8085;
pub const OPENRGB_HOST: &str = "127.0.0.1";
pub const OPENRGB_PORT: u16 = 6742;
