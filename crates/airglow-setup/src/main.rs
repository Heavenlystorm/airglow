#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// A GUI caller can close a redirected pipe at any point. Console output is
// informational. The result file and the operation's exit code take priority.
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use airglow_setup::args::{Args, Components, Mode};
use airglow_setup::install::{
    InstallOptions, UninstallOptions, backend_status, install_backend, stop_app, uninstall_backend,
};
use airglow_setup::log::Log;
use airglow_setup::paths::{
    current_exe_dir, default_backend_dir, default_log_file, default_log_file_for_sid,
    default_result_file_for_sid, default_user, prepare_dry_run_outputs, user_airglow_dir,
    validate_elevated_output_file,
};
use airglow_setup::result::SetupResult;
use airglow_setup::tasks::{TaskQueryState, task_query_state};
use airglow_setup::win::{
    ElevationError, account_matches_current_user, attach_parent_console,
    current_user_is_standard_non_admin, current_user_sid, harden_dll_search_order, is_elevated,
    reject_reparse_points_for_write, self_elevate_and_wait_status, write_atomic_no_reparse,
};
use airglow_setup::{LHM_TASK_NAME, OPENRGB_TASK_NAME, SETUP_EXE_NAME, VERSION};

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    harden_dll_search_order();
    attach_parent_console();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut args = match Args::parse(raw_args) {
        Ok(args) => args,
        Err(e) => {
            let _ = writeln!(io::stderr(), "AirglowSetup: {e}\n\n{}", Args::help_text());
            return 2;
        }
    };
    match prepare_dry_run_outputs(&mut args) {
        Ok(Some(root)) => {
            let _ = writeln!(io::stdout(), "Dry-run output folder: {}", root.display());
        }
        Ok(None) => {}
        Err(e) => {
            let _ = writeln!(io::stderr(), "AirglowSetup: could not prepare dry run: {e:#}");
            return 1;
        }
    }
    match args.mode {
        Mode::Help => {
            let _ = write!(io::stdout(), "{}", Args::help_text());
            0
        }
        Mode::Version => {
            let _ = writeln!(io::stdout(), "AirglowSetup {VERSION}");
            0
        }
        Mode::Status => run_status(&args),
        Mode::StopApp => run_stop_app(&args),
        Mode::Install => run_install_or_uninstall(&args, false),
        Mode::Uninstall => run_install_or_uninstall(&args, true),
    }
}

fn log_path_for(args: &Args, target_sid: Option<&str>) -> PathBuf {
    args.log_file
        .clone()
        .unwrap_or_else(|| default_log_file_for_sid(target_sid))
}

fn result_path_for(args: &Args, target_sid: Option<&str>) -> PathBuf {
    args.result_file
        .clone()
        .unwrap_or_else(|| default_result_file_for_sid(target_sid))
}

fn log_path(args: &Args) -> PathBuf {
    args.log_file.clone().unwrap_or_else(default_log_file)
}

fn resolve_payload_dir(args: &Args, required: bool) -> Result<PathBuf, String> {
    if let Some(dir) = &args.payload_dir {
        return Ok(dir.clone());
    }
    if let Some(dir) = airglow_setup::paths::env_path("AIRGLOW_HELPER_PAYLOAD_DIR") {
        return Ok(dir);
    }
    if let Some(exe_dir) = current_exe_dir() {
        for candidate in [
            exe_dir.join("backend").join("payload"),
            exe_dir.join("payload"),
            exe_dir.join("..").join("payload"),
        ] {
            if candidate.join(airglow_setup::LHM_ASSET).is_file()
                || candidate.join(airglow_setup::OPENRGB_ASSET).is_file()
                || candidate.join(airglow_setup::PAWNIO_ASSET).is_file()
            {
                return Ok(candidate);
            }
        }
    }
    if required {
        Err(format!(
            "Could not find the bundled setup payloads. Expected a payload folder next to {SETUP_EXE_NAME} (or pass --payload-dir)."
        ))
    } else {
        Ok(PathBuf::new())
    }
}

fn resolve_app_dir(args: &Args) -> Option<PathBuf> {
    args.app_dir.clone().or_else(current_exe_dir)
}

fn components_arg(components: Components) -> String {
    let mut parts = Vec::new();
    if components.lhm {
        parts.push("lhm");
    }
    if components.openrgb {
        parts.push("openrgb");
    }
    if parts.is_empty() {
        "all".to_string()
    } else {
        parts.join(",")
    }
}

struct ChildTarget<'a> {
    backend_dir: &'a Path,
    payload_dir: Option<&'a Path>,
    log_file: &'a Path,
    result_file: &'a Path,
    user: &'a str,
    user_sid: Option<&'a str>,
    app_dir: Option<&'a Path>,
    force_vcredist: bool,
    target_standard_user: bool,
}

fn build_child_args(args: &Args, uninstall: bool, target: &ChildTarget<'_>) -> Vec<String> {
    let mut child = vec![if uninstall {
        "--uninstall".to_string()
    } else {
        "--install".to_string()
    }];
    child.push("--elevated".to_string());
    child.push("--backend-dir".to_string());
    child.push(target.backend_dir.display().to_string());
    if let Some(payload) = target.payload_dir {
        child.push("--payload-dir".to_string());
        child.push(payload.display().to_string());
    }
    child.push("--user".to_string());
    child.push(target.user.to_string());
    if let Some(sid) = target.user_sid {
        child.push("--user-sid".to_string());
        child.push(sid.to_string());
    }
    child.push("--log-file".to_string());
    child.push(target.log_file.display().to_string());
    child.push("--result-file".to_string());
    child.push(target.result_file.display().to_string());
    if let Some(summary) = &args.summary_file {
        child.push("--summary-file".to_string());
        child.push(summary.display().to_string());
    }
    if let Some(dir) = target.app_dir {
        child.push("--app-dir".to_string());
        child.push(dir.display().to_string());
    }
    child.push("--components".to_string());
    child.push(components_arg(args.components));
    if args.no_stop_existing {
        child.push("--no-stop-existing".to_string());
    }
    if args.remove_pawnio {
        child.push("--remove-pawnio".to_string());
    }
    if target.force_vcredist || args.force_vcredist {
        child.push("--force-vcredist".to_string());
    }
    if target.target_standard_user || args.target_standard_user {
        child.push("--target-standard-user".to_string());
    }
    child
}

fn write_result(result: &SetupResult, path: &Path) {
    if let Err(e) = result.save(path) {
        let _ = writeln!(
            io::stderr(),
            "AirglowSetup: could not write result file {}: {e}",
            path.display()
        );
    }
}

fn write_summary(summary_file: Option<&Path>, result: &SetupResult) {
    if let Some(summary) = summary_file
        && let Err(e) = result.save_summary(summary)
    {
        let _ = writeln!(
            io::stderr(),
            "AirglowSetup: could not write summary file {}: {e}",
            summary.display()
        );
    }
}

/// Writes the JSON result and, when asked for, the installer's plain-text summary.
fn write_outputs(summary_file: Option<&Path>, result: &SetupResult, result_file: &Path) {
    write_result(result, result_file);
    write_summary(summary_file, result);
}

fn pre_remove_result_file(path: &Path) -> Result<(), String> {
    reject_reparse_points_for_write(path).map_err(|e| format!("{e:#}"))?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Could not clear previous result file {}: {e}",
            path.display()
        )),
    }
}

fn path_maybe_exists(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

fn uninstall_has_elevated_target(
    backend_dir_present: bool,
    lhm_task_state: TaskQueryState,
    openrgb_task_state: TaskQueryState,
    remove_pawnio: bool,
    pawnio_present: bool,
) -> bool {
    backend_dir_present
        || lhm_task_state != TaskQueryState::Missing
        || openrgb_task_state != TaskQueryState::Missing
        || (remove_pawnio && pawnio_present)
}

fn should_skip_elevated_uninstall(backend_dir: &Path, remove_pawnio: bool) -> bool {
    !uninstall_has_elevated_target(
        path_maybe_exists(backend_dir),
        task_query_state(LHM_TASK_NAME),
        task_query_state(OPENRGB_TASK_NAME),
        remove_pawnio,
        remove_pawnio && airglow_setup::pawnio::detect().is_some(),
    )
}

fn run_install_or_uninstall(args: &Args, uninstall: bool) -> i32 {
    let user = args.user.clone().unwrap_or_else(default_user);
    let target_is_current_user = args
        .user
        .as_deref()
        .is_none_or(account_matches_current_user);
    let user_sid = args
        .user_sid
        .clone()
        .or_else(|| target_is_current_user.then(current_user_sid).flatten());
    let log_file = log_path_for(args, user_sid.as_deref());
    let result_file = result_path_for(args, user_sid.as_deref());
    let mut summary_file = args.summary_file.clone();
    let backend_dir = args.backend_dir.clone().unwrap_or_else(default_backend_dir);
    let app_dir = resolve_app_dir(args);

    // Reject system/Program Files/ProgramData/root/reparse-point output paths before touching
    // disk when elevated. Validate `--summary-file` first so an early error on `--log-file` or
    // `--result-file` can still write a valid summary file for the installer's finish page.
    if !args.dry_run && (args.elevated || is_elevated()) {
        if let Some(summary) = summary_file.as_deref()
            && let Err(e) = validate_elevated_output_file(summary)
        {
            let _ = writeln!(io::stderr(), "AirglowSetup: skipping unsafe summary file path: {e}");
            summary_file = None;
        }
        if let Err(e) = validate_elevated_output_file(&log_file) {
            let message = format!("{e}");
            let _ = writeln!(io::stderr(), "AirglowSetup: {message}");
            let result = SetupResult::error(message, 1).with_backend_dir(&backend_dir);
            if validate_elevated_output_file(&result_file).is_ok() {
                write_result(&result, &result_file);
            }
            write_summary(summary_file.as_deref(), &result);
            return 1;
        }
        if let Err(e) = validate_elevated_output_file(&result_file) {
            let message = format!("{e}");
            let log = Log::new(log_file.clone());
            log.error(&message);
            let _ = writeln!(io::stderr(), "AirglowSetup: {message}");
            let result = SetupResult::error(message, 1)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            write_summary(summary_file.as_deref(), &result);
            return 1;
        }
    }

    let current_is_standard_user = target_is_current_user && current_user_is_standard_non_admin();
    if !uninstall && !args.dry_run && args.components.lhm && (args.target_standard_user || current_is_standard_user) {
        let message = format!(
            "The Windows account \"{user}\" is a standard (non-administrator) account, so sign-in tasks cannot automatically elevate LibreHardwareMonitor at login. Sign in with an administrator account (or grant administrator rights) to install automatic sensors and fan control."
        );
        let log = Log::new(log_file.clone());
        log.error(&message);
        let result = SetupResult::error(message, 1)
            .with_backend_dir(&backend_dir)
            .with_log_file(&log_file);
        write_outputs(summary_file.as_deref(), &result, &result_file);
        let _ = writeln!(io::stderr(), "AirglowSetup: {}", result.message);
        return 1;
    }

    let payload_dir = match resolve_payload_dir(args, !uninstall) {
        Ok(dir) => (!dir.as_os_str().is_empty()).then_some(dir),
        Err(e) => {
            let log = Log::new(log_file.clone());
            log.error(&e);
            let result = SetupResult::error(e, 1)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            write_outputs(summary_file.as_deref(), &result, &result_file);
            return 1;
        }
    };

    // Self-elevate through UAC for real installs/uninstalls. Dry runs and tests stay
    // in the current token.
    let needs_elevation = !args.elevated && !args.dry_run && !args.no_elevate && !is_elevated();
    if needs_elevation {
        // Avoid demanding UAC on uninstall when no elevated backend, sign-in tasks, or
        // requested PawnIO driver exist (e.g. /NOBACKEND or declined-UAC installs).
        if uninstall && should_skip_elevated_uninstall(&backend_dir, args.remove_pawnio) {
            let message = "No managed Airglow backend, sign-in tasks, or driver requiring removal were found.".to_string();
            let log = Log::new(log_file.clone());
            log.info(&message);
            let result = SetupResult::ok(message, 0)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            if args.result_file.is_some() {
                write_result(&result, &result_file);
            }
            write_summary(summary_file.as_deref(), &result);
            let _ = writeln!(io::stdout(), "{}", result.message);
            return 0;
        }
        // Clear any stale result from an earlier run before spawning the elevated child.
        if let Err(message) = pre_remove_result_file(&result_file) {
            let log = Log::new(log_file.clone());
            log.error(&message);
            let result = SetupResult::error(message.clone(), 1)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            write_summary(summary_file.as_deref(), &result);
            let _ = writeln!(io::stderr(), "AirglowSetup: {message}");
            return 1;
        }
        let target = ChildTarget {
            backend_dir: &backend_dir,
            payload_dir: payload_dir.as_deref(),
            log_file: &log_file,
            result_file: &result_file,
            user: &user,
            user_sid: user_sid.as_deref(),
            app_dir: app_dir.as_deref(),
            force_vcredist: args.force_vcredist || airglow_setup::vcredist::forced(),
            target_standard_user: args.target_standard_user || current_is_standard_user,
        };
        let child_args = build_child_args(args, uninstall, &target);
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => {
                let log = Log::new(log_file.clone());
                let message = format!("Could not locate the setup helper executable: {e}");
                log.error(&message);
                let result = SetupResult::error(message, 1)
                    .with_backend_dir(&backend_dir)
                    .with_log_file(&log_file);
                write_outputs(summary_file.as_deref(), &result, &result_file);
                return 1;
            }
        };
        let log = Log::new(log_file.clone());
        log.info("Requesting administrator permission via UAC...");
        match self_elevate_and_wait_status(&exe, &child_args) {
            Ok(code) => {
                if code != 0 && code != 3010 && SetupResult::load(&result_file).is_none() {
                    let message = format!(
                        "Elevated setup helper exited with code {code} without writing a result file. Check {} for details.",
                        log_file.display()
                    );
                    log.error(&message);
                    let result = SetupResult::error(message, code)
                        .with_backend_dir(&backend_dir)
                        .with_log_file(&log_file);
                    write_outputs(summary_file.as_deref(), &result, &result_file);
                }
                return code;
            }
            Err(err) => {
                let (exit_code, message) = match err {
                    ElevationError::Cancelled(msg) => (5, msg),
                    ElevationError::Failed(msg) => (1, msg),
                };
                log.error(&message);
                let result = SetupResult::error(message, exit_code)
                    .with_backend_dir(&backend_dir)
                    .with_log_file(&log_file);
                write_outputs(summary_file.as_deref(), &result, &result_file);
                return exit_code;
            }
        }
    }

    if args.elevated && !args.dry_run && !args.no_elevate && !is_elevated() {
        let log = Log::new(log_file.clone());
        let message = "Administrator permission is required for the full install, but the helper is not elevated.".to_string();
        log.error(&message);
        let result = SetupResult::error(message, 5)
            .with_backend_dir(&backend_dir)
            .with_log_file(&log_file);
        write_outputs(summary_file.as_deref(), &result, &result_file);
        return 5;
    }

    let log = Log::new(log_file.clone());
    log.info(format!(
        "AirglowSetup {VERSION} starting {} (elevated={}, dry_run={}, backend={})",
        if uninstall { "uninstall" } else { "install" },
        is_elevated(),
        args.dry_run,
        backend_dir.display()
    ));
    if let Some(payload) = &payload_dir {
        log.info(format!("Payload folder: {}", payload.display()));
    }
    log.info(format!("Target account for sign-in tasks: {user}"));
    if let Some(sid) = &user_sid {
        log.info(format!("Pre-elevation target SID: {sid}"));
    }
    if let Some(dir) = &app_dir {
        log.info(format!("Airglow program folder: {}", dir.display()));
    }

    let outcome: Result<SetupResult, String> = if uninstall {
        let opts = UninstallOptions {
            backend_dir: backend_dir.clone(),
            payload_dir: payload_dir.clone(),
            remove_pawnio: args.remove_pawnio,
        };
        uninstall_backend(&opts, &log).map_err(|e| format!("{e:#}"))
    } else {
        let Some(payload_dir) = payload_dir.clone() else {
            let message = "Missing payload folder for install.".to_string();
            log.error(&message);
            let result = SetupResult::error(message, 1)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            write_outputs(summary_file.as_deref(), &result, &result_file);
            return 1;
        };
        let opts = InstallOptions {
            backend_dir: backend_dir.clone(),
            payload_dir,
            app_dir: app_dir.clone(),
            user: user.clone(),
            user_sid: user_sid.clone(),
            components: args.components,
            dry_run: args.dry_run,
            no_stop_existing: args.no_stop_existing,
            force_vcredist: args.force_vcredist || airglow_setup::vcredist::forced(),
            target_standard_user: args.target_standard_user || current_is_standard_user,
        };
        install_backend(&opts, &log)
            .map(|outcome| outcome.result)
            .map_err(|e| format!("{e:#}"))
    };

    match outcome {
        Ok(mut result) => {
            result.backend_dir = Some(backend_dir.display().to_string());
            result.log_file = Some(log_file.display().to_string());
            if result.ok {
                log.info(&result.message);
            } else {
                log.error(&result.message);
            }
            for warning in &result.warnings {
                log.warn(warning);
            }
            write_outputs(summary_file.as_deref(), &result, &result_file);
            let _ = writeln!(io::stdout(), "{}", result.message);
            result.exit_code
        }
        Err(message) => {
            log.error(&message);
            let result = SetupResult::error(message, 1)
                .with_backend_dir(&backend_dir)
                .with_log_file(&log_file);
            write_outputs(summary_file.as_deref(), &result, &result_file);
            let _ = writeln!(
                io::stderr(),
                "AirglowSetup: {result_message}",
                result_message = result.message
            );
            1
        }
    }
}

fn run_stop_app(args: &Args) -> i32 {
    let log = Log::new(log_path(args));
    let app_dir = args.app_dir.clone().or_else(current_exe_dir);
    let Some(app_dir) = app_dir else {
        let _ = writeln!(io::stderr(), "AirglowSetup: could not determine the Airglow program folder.");
        return 1;
    };
    let result = stop_app(&app_dir, &log);
    if let Some(path) = &args.result_file {
        write_result(&result, path);
    }
    let _ = writeln!(io::stdout(), "{}", result.message);
    result.exit_code
}

fn run_status(args: &Args) -> i32 {
    let backend_dir = args.backend_dir.clone().unwrap_or_else(default_backend_dir);
    let log = Log::new(log_path(args));
    let status = backend_status(&backend_dir, &log);
    let json = match serde_json::to_string_pretty(&status) {
        Ok(json) => format!("{json}\n"),
        Err(e) => {
            let _ = writeln!(io::stderr(), "AirglowSetup: could not serialize status: {e}");
            return 1;
        }
    };
    let status_path = args
        .result_file
        .clone()
        .unwrap_or_else(|| user_airglow_dir().join("status.json"));
    if let Err(e) = write_atomic_no_reparse(&status_path, json.as_bytes()) {
        let _ = writeln!(
            io::stderr(),
            "AirglowSetup: could not write status file {}: {e}",
            status_path.display()
        );
    }
    let _ = write!(io::stdout(), "{json}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_skips_uac_only_when_no_elevated_target_exists() {
        use TaskQueryState::{Missing, Present, Unknown};
        assert!(!uninstall_has_elevated_target(false, Missing, Missing, false, false));
        assert!(!uninstall_has_elevated_target(false, Missing, Missing, false, true));
        assert!(uninstall_has_elevated_target(true, Missing, Missing, false, false));
        assert!(uninstall_has_elevated_target(false, Present, Missing, false, false));
        assert!(uninstall_has_elevated_target(false, Missing, Present, false, false));
        assert!(uninstall_has_elevated_target(false, Unknown, Missing, false, false));
        assert!(uninstall_has_elevated_target(false, Missing, Unknown, false, false));
        assert!(uninstall_has_elevated_target(false, Missing, Missing, true, true));
        assert!(!uninstall_has_elevated_target(false, Missing, Missing, true, false));
    }

    #[test]
    fn pre_remove_result_file_handles_missing_existing_and_non_file() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_pre_remove_{}_{}",
            std::process::id(),
            airglow_setup::win::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("missing.json");
        assert!(pre_remove_result_file(&missing).is_ok());

        let existing = dir.join("existing.json");
        std::fs::write(&existing, b"{\"ok\":true}").unwrap();
        assert!(pre_remove_result_file(&existing).is_ok());
        assert!(!existing.exists());

        // Removing a directory fails with a non-NotFound error and aborts elevation.
        let blocker = dir.join("blocker");
        std::fs::create_dir_all(&blocker).unwrap();
        assert!(pre_remove_result_file(&blocker).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_child_args_forwards_force_vcredist_user_sid_and_standard_user() {
        let args = Args::parse([
            "--install",
            "--no-stop-existing",
            "--summary-file",
            r"C:\Temp\summary.txt",
        ])
        .unwrap();
        let target = ChildTarget {
            backend_dir: Path::new(r"C:\Program Files\Airglow\Backend"),
            payload_dir: Some(Path::new(r"C:\App\backend\payload")),
            log_file: Path::new(r"C:\Users\Alex\AppData\Local\Airglow\setup.log"),
            result_file: Path::new(r"C:\Users\Alex\AppData\Local\Airglow\setup-result.json"),
            user: r"AzureAD\Alex",
            user_sid: Some("S-1-12-1-10-20-30-40"),
            app_dir: Some(Path::new(r"C:\App")),
            force_vcredist: true,
            target_standard_user: true,
        };
        let child = build_child_args(&args, false, &target);
        assert!(child.contains(&"--force-vcredist".to_string()), "{child:?}");
        assert!(
            child.contains(&"--target-standard-user".to_string()),
            "{child:?}"
        );
        assert!(
            child.windows(2).any(|w| w == ["--user-sid", "S-1-12-1-10-20-30-40"]),
            "{child:?}"
        );
    }

    #[test]
    fn early_errors_write_both_result_and_summary_files() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_early_summary_{}_{}",
            std::process::id(),
            airglow_setup::win::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log_file = dir.join("setup.log");
        let result_file = dir.join("setup-result.json");
        let summary_file = dir.join("summary.txt");

        let args = Args::parse([
            "--install",
            "--no-elevate",
            "--target-standard-user",
            "--user",
            r"AzureAD\StandardUser",
            "--log-file",
            &log_file.to_string_lossy(),
            "--result-file",
            &result_file.to_string_lossy(),
            "--summary-file",
            &summary_file.to_string_lossy(),
        ])
        .unwrap();
        let code = run_install_or_uninstall(&args, false);
        assert_eq!(code, 1);
        let res = SetupResult::load(&result_file).expect("result_file written");
        assert!(!res.ok);
        assert!(res.message.contains("standard (non-administrator)"));
        let summary = std::fs::read_to_string(&summary_file).expect("summary_file written");
        assert!(summary.contains("failed"), "{summary}");
        assert!(summary.contains("standard (non-administrator)"), "{summary}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
