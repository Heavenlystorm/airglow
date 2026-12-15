//! Sign-in Task Scheduler entries for the managed sensor and OpenRGB backends.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::win::{is_elevated, quote_arg, random_hex, run_hidden, schtasks_exe, windows_directory};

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
    <Priority>7</Priority>\n\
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

/// Chooses the directory for temporary task XML files: prefers an explicit admin-only
/// staging dir, then `%SystemRoot%\Temp` (via `GetSystemDirectoryW`) when elevated, and
/// only falls back to the user temp dir when non-elevated (tests / dry-run).
fn xml_staging_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if is_elevated() {
        return windows_directory().join("Temp");
    }
    std::env::temp_dir()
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
    let dir = xml_staging_dir(staging_dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join(format!(
        "airglow-task-{}-{}-{safe_name}.xml",
        std::process::id(),
        random_hex(16)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("create task XML {}", path.display()))?;
    let write_res = file
        .write_all(&encode_utf16le_with_bom(&xml))
        .and_then(|()| file.flush())
        .with_context(|| format!("write task XML {}", path.display()));
    drop(file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&path);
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

/// Returns true when a task with this exact name is registered.
pub fn task_exists(name: &str) -> bool {
    run_hidden(schtasks_exe(), ["/Query", "/TN", name])
        .map(|o| o.status.success())
        .unwrap_or(false)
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

/// Deletes a task. Missing tasks are ignored.
pub fn delete_task(name: &str) -> Result<()> {
    if !task_exists(name) {
        return Ok(());
    }
    let schtasks = schtasks_exe();
    let output = run_hidden(&schtasks, ["/Delete", "/TN", name, "/F"])
        .with_context(|| format!("run {} /Delete", schtasks.display()))?;
    if output.status.success() {
        return Ok(());
    }
    // Another thread/process may have removed it between the query and delete.
    if !task_exists(name) {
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
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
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
}
