//! Hand-rolled command-line parser for the setup helper.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
    Status,
    StopApp,
    Help,
    Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Components {
    pub lhm: bool,
    pub openrgb: bool,
}

impl Default for Components {
    fn default() -> Self {
        Self {
            lhm: true,
            openrgb: true,
        }
    }
}

impl Components {
    pub fn any(self) -> bool {
        self.lhm || self.openrgb
    }
}

#[derive(Debug, Clone)]
pub struct Args {
    pub mode: Mode,
    pub backend_dir: Option<PathBuf>,
    pub payload_dir: Option<PathBuf>,
    pub app_dir: Option<PathBuf>,
    pub user: Option<String>,
    pub user_sid: Option<String>,
    pub result_file: Option<PathBuf>,
    pub log_file: Option<PathBuf>,
    /// Plain-text summary for the installer's finish page.
    pub summary_file: Option<PathBuf>,
    pub components: Components,
    pub dry_run: bool,
    pub elevated: bool,
    pub no_elevate: bool,
    pub no_stop_existing: bool,
    pub remove_pawnio: bool,
    pub force_vcredist: bool,
    pub target_standard_user: bool,
    pub json: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            mode: Mode::Help,
            backend_dir: None,
            payload_dir: None,
            app_dir: None,
            user: None,
            user_sid: None,
            result_file: None,
            log_file: None,
            summary_file: None,
            components: Components::default(),
            dry_run: false,
            elevated: false,
            no_elevate: false,
            no_stop_existing: false,
            remove_pawnio: false,
            force_vcredist: false,
            target_standard_user: false,
            json: false,
        }
    }
}

impl Args {
    pub fn parse<I, S>(iter: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut args = Args::default();
        let mut saw_mode = false;
        let mut components_set = false;
        let mut iter = iter.into_iter().map(Into::into).peekable();

        while let Some(raw) = iter.next() {
            let arg = raw.as_str();
            let mut take_value = |flag: &str| -> Result<String, String> {
                iter.next()
                    // A missing value must never turn --dry-run into a path or username.
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| format!("Missing value for {flag}"))
            };
            match arg {
                "--install" => {
                    args.mode = Mode::Install;
                    saw_mode = true;
                }
                "--uninstall" => {
                    args.mode = Mode::Uninstall;
                    saw_mode = true;
                }
                "--status" => {
                    args.mode = Mode::Status;
                    saw_mode = true;
                }
                "--stop-app" => {
                    args.mode = Mode::StopApp;
                    saw_mode = true;
                }
                "--help" | "-h" | "/?" => {
                    args.mode = Mode::Help;
                    saw_mode = true;
                }
                "--version" | "-V" => {
                    args.mode = Mode::Version;
                    saw_mode = true;
                }
                "--backend-dir" => args.backend_dir = Some(PathBuf::from(take_value(arg)?)),
                "--payload-dir" => args.payload_dir = Some(PathBuf::from(take_value(arg)?)),
                "--app-dir" => args.app_dir = Some(PathBuf::from(take_value(arg)?)),
                "--user" => args.user = Some(take_value(arg)?),
                "--user-sid" => args.user_sid = Some(take_value(arg)?),
                "--result-file" => args.result_file = Some(PathBuf::from(take_value(arg)?)),
                "--log-file" => args.log_file = Some(PathBuf::from(take_value(arg)?)),
                "--summary-file" => args.summary_file = Some(PathBuf::from(take_value(arg)?)),
                "--components" => {
                    let value = take_value(arg)?;
                    args.components = parse_components(&value)?;
                    components_set = true;
                }
                "--dry-run" => args.dry_run = true,
                "--elevated" => args.elevated = true,
                "--no-elevate" => args.no_elevate = true,
                "--no-stop-existing" => args.no_stop_existing = true,
                "--remove-pawnio" => args.remove_pawnio = true,
                "--force-vcredist" => args.force_vcredist = true,
                "--target-standard-user" => args.target_standard_user = true,
                "--json" => args.json = true,
                "--skip-lhm" => {
                    args.components.lhm = false;
                    components_set = true;
                }
                "--skip-openrgb" => {
                    args.components.openrgb = false;
                    components_set = true;
                }
                other if other.starts_with("--") => {
                    return Err(format!("Unknown option: {other}"));
                }
                other => {
                    return Err(format!("Unexpected argument: {other}"));
                }
            }
        }

        if !saw_mode {
            args.mode = Mode::Help;
        }
        if args.dry_run && args.mode != Mode::Install {
            return Err("--dry-run is only supported with --install.".to_string());
        }
        if !components_set {
            args.components = Components::default();
        }
        if args.mode == Mode::Install && !args.components.any() {
            return Err("No components selected (use --components lhm,openrgb)".to_string());
        }
        Ok(args)
    }

    pub fn help_text() -> &'static str {
        "AirglowSetup - Airglow full-install helper\n\
\n\
Usage:\n\
  AirglowSetup.exe --install [options]\n\
  AirglowSetup.exe --uninstall [options]\n\
  AirglowSetup.exe --status [--json] [options]\n\
  AirglowSetup.exe --stop-app [--app-dir DIR]\n\
\n\
Options:\n\
  --backend-dir DIR     Managed backend folder (default: %ProgramFiles%\\Airglow\\Backend)\n\
  --payload-dir DIR     Folder containing LibreHardwareMonitor.zip, OpenRGB.zip, PawnIO_setup.exe and vc_redist.x64.exe\n\
  --app-dir DIR         Airglow program folder (recorded in the manifest)\n\
  --user DOMAIN\\User    Account that runs the sign-in tasks (default: current account)\n\
  --user-sid SID        Optional SID (S-1-5-21-...) of the sign-in task account (reliable for Entra ID / Microsoft Accounts)\n\
  --result-file FILE    Write the JSON setup result here (default: %LOCALAPPDATA%\\Airglow\\setup-result.json)\n\
  --log-file FILE       Write the setup log here (default: %LOCALAPPDATA%\\Airglow\\setup.log)\n\
  --summary-file FILE   Also write a short plain-text summary here (used by the installer)\n\
  --components LIST     Comma-separated components to install: lhm,openrgb (default: both)\n\
  --dry-run             With --install only. Verify and extract payloads without changing drivers, tasks or processes.\n\
                        Unspecified outputs go into one fresh temporary folder. Choose paths outside Program Files\\Airglow.\n\
  --no-elevate          Do not relaunch elevated (used by dry runs and tests)\n\
  --no-stop-existing    Do not stop already-running LibreHardwareMonitor/OpenRGB processes\n\
  --remove-pawnio       With --uninstall, also uninstall the PawnIO driver\n\
  --force-vcredist      Run the bundled Visual C++ runtime installer even when already present\n\
  --json                Print machine-readable output where supported\n\
  -h, --help            Show this help\n\
  -V, --version         Show the helper version\n"
    }
}

fn parse_components(raw: &str) -> Result<Components, String> {
    let mut out = Components {
        lhm: false,
        openrgb: false,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") || trimmed == "*" {
        return Ok(Components::default());
    }
    for item in trimmed.split(',') {
        match item.trim().to_ascii_lowercase().as_str() {
            "" => {}
            "all" | "*" => return Ok(Components::default()),
            "lhm" | "sensors" | "sensor" | "fan" | "fans" | "librehardwaremonitor" => {
                out.lhm = true;
            }
            "openrgb" | "rgb" | "lighting" => out.openrgb = true,
            other => return Err(format!("Unknown component: {other}")),
        }
    }
    if !out.lhm && !out.openrgb {
        return Err("No components selected".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_install_and_defaults() {
        let a = Args::parse(["--install", "--payload-dir", "C:\\p", "--dry-run"]).unwrap();
        assert_eq!(a.mode, Mode::Install);
        assert_eq!(
            a.payload_dir.as_deref(),
            Some(std::path::Path::new("C:\\p"))
        );
        assert!(a.dry_run);
        assert_eq!(a.summary_file, None);
        let a = Args::parse(["--install", "--summary-file", "C:\\t\\s.txt"]).unwrap();
        assert_eq!(
            a.summary_file.as_deref(),
            Some(std::path::Path::new("C:\\t\\s.txt"))
        );
        assert_eq!(
            a.components,
            Components {
                lhm: true,
                openrgb: true
            }
        );
    }

    #[test]
    fn dry_run_is_only_valid_for_install() {
        assert!(Args::parse(["--dry-run"]).is_err());
        for mode in [
            "--uninstall",
            "--stop-app",
            "--status",
            "--help",
            "--version",
        ] {
            for command in [[mode, "--dry-run"], ["--dry-run", mode]] {
                let error = Args::parse(command).unwrap_err();
                assert!(error.contains("--install"), "{command:?}: {error}");
            }
        }
        let args = Args::parse([
            "--dry-run",
            "--install",
            "--no-elevate",
            "--backend-dir",
            r"C:\test\backend",
        ])
        .unwrap();
        assert_eq!(args.mode, Mode::Install);
        assert!(args.dry_run && args.no_elevate);
    }

    #[test]
    fn missing_option_values_cannot_swallow_dry_run() {
        for mode in ["--uninstall", "--stop-app", "--install"] {
            let error = Args::parse([mode, "--app-dir", "--dry-run"]).unwrap_err();
            assert!(error.contains("--app-dir"));
        }
    }

    #[test]
    fn parses_component_lists() {
        let a = Args::parse(["--install", "--components", "lhm"]).unwrap();
        assert_eq!(
            a.components,
            Components {
                lhm: true,
                openrgb: false
            }
        );
        let a = Args::parse(["--install", "--skip-openrgb"]).unwrap();
        assert_eq!(
            a.components,
            Components {
                lhm: true,
                openrgb: false
            }
        );
        let a = Args::parse(["--install", "--components", "all"]).unwrap();
        assert_eq!(
            a.components,
            Components {
                lhm: true,
                openrgb: true
            }
        );
    }

    #[test]
    fn rejects_unknown_options_and_missing_values() {
        assert!(Args::parse(["--install", "--bogus"]).is_err());
        assert!(Args::parse(["--install", "--payload-dir"]).is_err());
        assert!(Args::parse(["--install", "--components", "nope"]).is_err());
        assert!(Args::parse(["--install", "--components", "lhm", "--skip-lhm"]).is_err());
    }

    #[test]
    fn no_args_shows_help() {
        assert_eq!(Args::parse(Vec::<String>::new()).unwrap().mode, Mode::Help);
    }

    #[test]
    fn parses_user_sid_and_rejects_missing_value() {
        let a = Args::parse(["--install", "--user-sid", "S-1-5-21-100-200-300-1001"]).unwrap();
        assert_eq!(a.user_sid.as_deref(), Some("S-1-5-21-100-200-300-1001"));
        assert!(Args::parse(["--install", "--user-sid"]).is_err());
    }

    #[test]
    fn parses_force_vcredist_and_target_standard_user_flags() {
        let a = Args::parse([
            "--install",
            "--force-vcredist",
            "--target-standard-user",
        ])
        .unwrap();
        assert!(a.force_vcredist);
        assert!(a.target_standard_user);
    }
}
