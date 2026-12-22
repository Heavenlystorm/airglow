//! Sign-in Task Scheduler entries for the managed sensor and OpenRGB backends.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::win::{
    create_admin_only_temp_dir, is_elevated, quote_arg, random_hex, run_hidden, schtasks_exe,
    system_directory,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSpec {
    pub name: String,
    pub command: PathBuf,
    pub arguments: String,
    pub working_dir: PathBuf,
    pub user: String,
    pub delay_secs: u64,
    pub description: String,
}

impl TaskSpec {
    pub fn display_command(&self) -> String {
        if self.arguments.trim().is_empty() {
            self.command.display().to_string()
        } else {
            format!("{} {}", self.command.display(), self.arguments)
        }
    }
}

/// Builds a Task Scheduler 1.2 XML document that runs at sign-in with the highest
/// available privileges for `spec.user`, using an interactive token so the backend
/// runs in the user's desktop session.
pub fn build_task_xml(spec: &TaskSpec) -> Result<String> {
    if spec.name.trim().is_empty() {
        bail!("Task name cannot be empty");
    }
    if spec.name.contains(['\\', '/']) {
        bail!("Task name cannot contain path separators: {}", spec.name);
    }
    if spec.user.trim().is_empty() {
        bail!("Task user cannot be empty");
    }
    if spec.command.as_os_str().is_empty() {
        bail!("Task command cannot be empty");
    }
    let user = xml_escape(spec.user.trim());
    let name = xml_escape(spec.name.trim());
    let description = xml_escape(&spec.description);
    let command = xml_escape(&spec.command.display().to_string());
    let arguments = xml_escape(spec.arguments.trim());
    let working_dir = xml_escape(&spec.working_dir.display().to_string());
    let delay = format!("PT{}S", spec.delay_secs.max(1));

    let mut args_xml = String::new();
    if !arguments.is_empty() {
        args_xml.push_str(&format!("      <Arguments>{arguments}</Arguments>\n"));
    }

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
  <RegistrationInfo>\n\
    <Author>Airglow</Author>\n\
    <Description>{description}</Description>\n\
    <URI>\\{name}</URI>\n\
  </RegistrationInfo>\n\
  <Triggers>\n\
    <LogonTrigger>\n\
      <Enabled>true</Enabled>\n\
      <UserId>{user}</UserId>\n\
      <Delay>{delay}</Delay>\n\
    </LogonTrigger>\n\
  </Triggers>\n\
  <Principals>\n\
    <Principal id=\"Author\">\n\
      <UserId>{user}</UserId>\n\
      <LogonType>InteractiveToken</LogonType>\n\
      <RunLevel>HighestAvailable</RunLevel>\n\
    </Principal>\n\
  </Principals>\n\
  <Settings>\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
    <AllowHardTerminate>true</AllowHardTerminate>\n\
    <StartWhenAvailable>true</StartWhenAvailable>\n\
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\n\
    <IdleSettings>\n\
      <StopOnIdleEnd>true</StopOnIdleEnd>\n\
      <RestartOnIdle>false</RestartOnIdle>\n\
    </IdleSettings>\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\n\
    <Enabled>true</Enabled>\n\
    <Hidden>false</Hidden>\n\
    <RunOnlyIfIdle>false</RunOnlyIfIdle>\n\
    <WakeToRun>false</WakeToRun>\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
    <Priority>5</Priority>\n\
    <RestartOnFailure>\n\
      <Interval>PT1M</Interval>\n\
      <Count>3</Count>\n\
    </RestartOnFailure>\n\
  </Settings>\n\
  <Actions Context=\"Author\">\n\
    <Exec>\n\
      <Command>{command}</Command>\n\
{args_xml}      <WorkingDirectory>{working_dir}</WorkingDirectory>\n\
    </Exec>\n\
  </Actions>\n\
</Task>\n"
    ))
}

fn xml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn encode_utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Registers (or replaces) one task using an admin-protected staging directory for the
/// temporary XML file so a non-admin process cannot race or tamper with the task definition.
pub fn install_task_in_dir(spec: &TaskSpec, staging_dir: Option<&Path>) -> Result<()> {
    let xml = build_task_xml(spec)?;
    let safe_name = spec
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>();
    let owned_admin_dir = if staging_dir.is_none() && is_elevated() {
        Some(create_admin_only_temp_dir("airglow-task")?)
    } else {
        None
    };
    let dir = match (staging_dir, owned_admin_dir.as_deref()) {
        (Some(d), _) => d.to_path_buf(),
        (None, Some(d)) => d.to_path_buf(),
        (None, None) => std::env::temp_dir(),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join(format!(
        "airglow-task-{}-{}-{safe_name}.xml",
        std::process::id(),
        random_hex(16)
    ));
    let file_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("create task XML {}", path.display()));
    let mut file = match file_res {
        Ok(f) => f,
        Err(e) => {
            if let Some(d) = &owned_admin_dir {
                let _ = crate::zip_extract::remove_dir_all_retry(d, 2);
            }
            return Err(e);
        }
    };
    let write_res = file
        .write_all(&encode_utf16le_with_bom(&xml))
        .and_then(|()| file.flush())
        .with_context(|| format!("write task XML {}", path.display()));
    drop(file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&path);
        if let Some(d) = &owned_admin_dir {
            let _ = crate::zip_extract::remove_dir_all_retry(d, 2);
        }
        return Err(e);
    }

    let path_string = path.to_string_lossy().into_owned();
    let schtasks = schtasks_exe();
    let result = run_hidden(
        &schtasks,
        [
            "/Create",
            "/TN",
            spec.name.as_str(),
            "/XML",
            path_string.as_str(),
            "/F",
        ],
    );
    let _ = std::fs::remove_file(&path);
    if let Some(d) = &owned_admin_dir {
        let _ = crate::zip_extract::remove_dir_all_retry(d, 2);
    }
    let output = result.with_context(|| format!("run {}", schtasks.display()))?;
    if output.status.success() {
        return Ok(());
    }
    bail!(
        "Could not register scheduled task \"{}\": {}",
        spec.name,
        command_error(&output)
    );
}

/// Registers (or replaces) one task. Requires administrator rights.
pub fn install_task(spec: &TaskSpec) -> Result<()> {
    install_task_in_dir(spec, None)
}

/// Result of querying Task Scheduler for a task by name. Distinguishes a confirmed
/// missing task from access-denied or unexpected query failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskQueryState {
    Present,
    Missing,
    Unknown,
}

#[cfg(windows)]
fn system_error_message(code: u32) -> Option<String> {
    const FORMAT_MESSAGE_FROM_SYSTEM: u32 = 0x0000_1000;
    const FORMAT_MESSAGE_IGNORE_INSERTS: u32 = 0x0000_0200;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FormatMessageW(
            dw_flags: u32,
            lp_source: *const std::ffi::c_void,
            dw_message_id: u32,
            dw_language_id: u32,
            lp_buffer: *mut u16,
            n_size: u32,
            arguments: *const std::ffi::c_void,
        ) -> u32;
    }
    let mut buf = [0u16; 512];
    // SAFETY: `buf` is valid for `buf.len()` UTF-16 units and `dw_flags` does not allocate.
    let len = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            std::ptr::null(),
            code,
            0,
            buf.as_mut_ptr(),
            buf.len() as u32,
            std::ptr::null(),
        )
    } as usize;
    if len == 0 || len > buf.len() {
        return None;
    }
    let msg = String::from_utf16_lossy(&buf[..len])
        .trim()
        .trim_end_matches('.')
        .to_lowercase();
    (!msg.is_empty()).then_some(msg)
}

#[cfg(not(windows))]
fn system_error_message(_code: u32) -> Option<String> {
    None
}

#[cfg(windows)]
fn decode_codepage_bytes(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let src_len = i32::try_from(bytes.len()).ok()?;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }
    // SAFETY: Query call writes nothing; `bytes` is valid for `src_len` bytes.
    let needed = unsafe {
        MultiByteToWideChar(codepage, 0, bytes.as_ptr(), src_len, std::ptr::null_mut(), 0)
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `bytes` is valid for `src_len` bytes and `wide` holds `needed` UTF-16 units.
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            src_len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 || written > needed {
        return None;
    }
    Some(String::from_utf16_lossy(&wide[..written as usize]))
}

#[cfg(windows)]
pub fn decode_oem_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetOEMCP() -> u32;
    }
    // SAFETY: `GetOEMCP` takes no arguments and has no preconditions.
    let cp = unsafe { GetOEMCP() };
    if cp != 0
        && let Some(decoded) = decode_codepage_bytes(cp, bytes)
    {
        return decoded;
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(not(windows))]
pub fn decode_oem_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn classify_task_query(
    exit_success: bool,
    stdout: &str,
    stderr: &str,
    task_file_present: Option<bool>,
    missing_hints: &[&str],
    denied_hints: &[&str],
) -> TaskQueryState {
    if exit_success || task_file_present == Some(true) {
        return TaskQueryState::Present;
    }
    if task_file_present.is_none() {
        return TaskQueryState::Unknown;
    }
    let combined = format!("{stdout}\n{stderr}").to_lowercase();
    if denied_hints
        .iter()
        .any(|hint| !hint.is_empty() && combined.contains(hint))
    {
        return TaskQueryState::Unknown;
    }
    if missing_hints
        .iter()
        .any(|hint| !hint.is_empty() && combined.contains(hint))
    {
        return TaskQueryState::Missing;
    }
    TaskQueryState::Unknown
}

/// Queries Task Scheduler for an exact task name, returning `Missing` only when the task
/// is confirmed absent and `Unknown` on access-denied or unexpected errors.
pub fn task_query_state(name: &str) -> TaskQueryState {
    let Ok(output) = run_hidden(schtasks_exe(), ["/Query", "/TN", name]) else {
        return TaskQueryState::Unknown;
    };
    if output.status.success() {
        return TaskQueryState::Present;
    }
    let task_file = system_directory().join("Tasks").join(name);
    let task_file_present = match std::fs::symlink_metadata(&task_file) {
        Ok(_) => Some(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    };
    let stdout = decode_oem_bytes(&output.stdout);
    let stderr = decode_oem_bytes(&output.stderr);
    let localized_missing_file = system_error_message(2);
    let localized_missing_path = system_error_message(3);
    let localized_denied = system_error_message(5);
    let mut missing_hints = vec![
        "cannot find the file specified",
        "cannot find the path specified",
    ];
    if let Some(msg) = localized_missing_file.as_deref() {
        missing_hints.push(msg);
    }
    if let Some(msg) = localized_missing_path.as_deref() {
        missing_hints.push(msg);
    }
    let mut denied_hints = vec!["access is denied"];
    if let Some(msg) = localized_denied.as_deref() {
        denied_hints.push(msg);
    }
    classify_task_query(
        false,
        &stdout,
        &stderr,
        task_file_present,
        &missing_hints,
        &denied_hints,
    )
}

/// Returns true when a task with this exact name is registered.
pub fn task_exists(name: &str) -> bool {
    task_query_state(name) == TaskQueryState::Present
}

/// Requests an immediate run of a registered task.
pub fn run_task(name: &str) -> Result<()> {
    let schtasks = schtasks_exe();
    let output = run_hidden(&schtasks, ["/Run", "/TN", name])
        .with_context(|| format!("run {} /Run", schtasks.display()))?;
    if output.status.success() {
        return Ok(());
    }
    bail!(
        "Could not start scheduled task \"{name}\": {}",
        command_error(&output)
    );
}

/// Stops a running task if it is registered. Missing tasks are ignored.
pub fn stop_task(name: &str) {
    let _ = run_hidden(schtasks_exe(), ["/End", "/TN", name]);
}

/// Deletes a task. Missing tasks are ignored; access-denied or unknown query failures
/// are NOT treated as missing so uninstall never silently leaves elevated tasks behind.
pub fn delete_task(name: &str) -> Result<()> {
    if task_query_state(name) == TaskQueryState::Missing {
        return Ok(());
    }
    let schtasks = schtasks_exe();
    let output = run_hidden(&schtasks, ["/Delete", "/TN", name, "/F"])
        .with_context(|| format!("run {} /Delete", schtasks.display()))?;
    if output.status.success() {
        return Ok(());
    }
    // Another thread/process may have removed it between the query and delete.
    if task_query_state(name) == TaskQueryState::Missing {
        return Ok(());
    }
    bail!(
        "Could not remove scheduled task \"{name}\": {}",
        command_error(&output)
    );
}

/// Waits briefly for a process to disappear (used after stopping tasks/processes).
pub fn settle(duration: Duration) {
    std::thread::sleep(duration);
}

fn command_error(output: &std::process::Output) -> String {
    let stdout = decode_oem_bytes(&output.stdout);
    let stderr = decode_oem_bytes(&output.stderr);
    let text = format!("{stdout} {stderr}");
    let last = text
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("no output");
    format!("{} ({last})", output.status)
}

/// Helper used when a task command is quoted elsewhere (kept for tests/documentation).
pub fn quoted_display(spec: &TaskSpec) -> String {
    let mut out = quote_arg(&spec.command.to_string_lossy());
    if !spec.arguments.trim().is_empty() {
        out.push(' ');
        out.push_str(spec.arguments.trim());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TaskSpec {
        TaskSpec {
            name: "Airglow Sensors".to_string(),
            command: PathBuf::from(
                r"C:\Program Files\Airglow\Backend\LibreHardwareMonitor\LibreHardwareMonitor.exe",
            ),
            arguments: String::new(),
            working_dir: PathBuf::from(r"C:\Program Files\Airglow\Backend\LibreHardwareMonitor"),
            user: r"DESKTOP-1\Alex".to_string(),
            delay_secs: 5,
            description: "Starts LibreHardwareMonitor for Airglow.".to_string(),
        }
    }

    #[test]
    fn builds_logon_highest_task() {
        let xml = build_task_xml(&sample()).unwrap();
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<UserId>DESKTOP-1\\Alex</UserId>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Delay>PT5S</Delay>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Priority>5</Priority>"));
        assert!(!xml.contains("<Priority>7</Priority>"));
        assert!(xml.contains("<Command>C:\\Program Files\\Airglow\\Backend\\LibreHardwareMonitor\\LibreHardwareMonitor.exe</Command>"));
        assert!(!xml.contains("<Arguments>"));
    }

    #[test]
    fn includes_openrgb_arguments_and_escapes_xml() {
        let mut spec = sample();
        spec.name = "Airglow OpenRGB".to_string();
        spec.command = PathBuf::from(r"C:\Program Files\Airglow\Backend\OpenRGB\OpenRGB.exe");
        spec.arguments =
            "--server --server-host 127.0.0.1 --server-port 6742 --noautoconnect".to_string();
        spec.working_dir = PathBuf::from(r"C:\Program Files\Airglow\Backend\OpenRGB");
        spec.description = "A & B <test>".to_string();
        let xml = build_task_xml(&spec).unwrap();
        assert!(xml.contains("<Arguments>--server --server-host 127.0.0.1 --server-port 6742 --noautoconnect</Arguments>"));
        assert!(xml.contains("A &amp; B &lt;test&gt;"));
        assert!(xml.contains("<URI>\\Airglow OpenRGB</URI>"));
    }

    #[test]
    fn rejects_bad_task_input() {
        let mut spec = sample();
        spec.name = "bad\\name".to_string();
        assert!(build_task_xml(&spec).is_err());
        let mut spec = sample();
        spec.user = "  ".to_string();
        assert!(build_task_xml(&spec).is_err());
    }

    #[test]
    fn utf16le_encoding_starts_with_bom() {
        let bytes = encode_utf16le_with_bom("abc");
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        assert_eq!(bytes.len(), 8);
    }

    #[test]
    fn quotes_commands_for_display() {
        let spec = sample();
        assert!(quoted_display(&spec).starts_with("\"C:\\Program Files"));
    }

    #[test]
    fn classify_task_query_treats_errors_as_unknown() {
        let missing = ["cannot find the file specified", "cannot find the path specified"];
        let denied = ["access is denied"];
        assert_eq!(
            classify_task_query(true, "", "", Some(false), &missing, &denied),
            TaskQueryState::Present
        );
        assert_eq!(
            classify_task_query(false, "", "", Some(true), &missing, &denied),
            TaskQueryState::Present
        );
        assert_eq!(
            classify_task_query(
                false,
                "",
                "ERROR: The system cannot find the file specified.",
                Some(false),
                &missing,
                &denied
            ),
            TaskQueryState::Missing
        );
        assert_eq!(
            classify_task_query(
                false,
                "",
                "ERROR: Access is denied.",
                Some(false),
                &missing,
                &denied
            ),
            TaskQueryState::Unknown
        );
        assert_eq!(
            classify_task_query(
                false,
                "",
                "ERROR: The system cannot find the file specified.",
                None,
                &missing,
                &denied
            ),
            TaskQueryState::Unknown
        );
        assert_eq!(
            classify_task_query(false, "", "unexpected failure", Some(false), &missing, &denied),
            TaskQueryState::Unknown
        );
    }

    #[test]
    fn decode_oem_bytes_handles_empty_and_ascii() {
        assert_eq!(decode_oem_bytes(b""), "");
        assert_eq!(
            decode_oem_bytes(b"ERROR: Access is denied."),
            "ERROR: Access is denied."
        );
    }

    #[cfg(windows)]
    #[test]
    fn decode_codepage_bytes_decodes_non_ascii_and_rejects_invalid_cp() {
        assert_eq!(
            decode_codepage_bytes(850, b"introuv\x82"),
            Some("introuvé".to_string())
        );
        assert_eq!(
            decode_codepage_bytes(1252, b"acc\xe8s refus\xe9"),
            Some("accès refusé".to_string())
        );
        assert_eq!(decode_codepage_bytes(u32::MAX, b"abc"), None);
    }
}
