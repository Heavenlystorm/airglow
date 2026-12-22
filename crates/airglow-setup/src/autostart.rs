//! Finds other copies of LibreHardwareMonitor and OpenRGB that start with Windows and
//! turns them off the way Task Manager does, so they don't fight the managed backend for
//! ports 8085/6742 and the same hardware after a restart.
//!
//! Three kinds of entries are covered: Task Scheduler tasks (LibreHardwareMonitor's own
//! "Run on Windows startup" and Airglow 1.x's `Airglow - OpenRGB`), `Run` registry values,
//! and Startup folder shortcuts (OpenRGB's own "Start at login"). Tasks are disabled with
//! `schtasks /Change /DISABLE`; Run values and shortcuts get a `StartupApproved` value, which
//! is what Task Manager's Startup apps page writes. Nothing is deleted, every change is
//! recorded in the backend manifest, and the uninstaller turns each entry back on.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::log::Log;
use crate::manifest::{AutostartKind, DisabledAutostart};
use crate::tasks::decode_oem_bytes;
use crate::win::{
    RegRoot, expand_env_vars, filetime_now, path_matches, reg_delete_value, reg_read_binary,
    reg_read_string, reg_string_values, reg_write_binary, run_hidden, schtasks_exe,
    system_directory,
};
use crate::{LHM_EXE, LHM_TASK_NAME, OPENRGB_EXE, OPENRGB_TASK_NAME};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32_SUBKEY: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_BASE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const SHELL_FOLDERS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders";
const USER_SHELL_FOLDERS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";
const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
const DEFAULT_USER_STARTUP: &str =
    r"%USERPROFILE%\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup";

/// Which programs to look for, from the components being installed.
pub fn programs_for(lhm: bool, openrgb: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if lhm {
        out.push(LHM_EXE);
    }
    if openrgb {
        out.push(OPENRGB_EXE);
    }
    out
}

/// Display name for an executable name: `LibreHardwareMonitor` or `OpenRGB`.
pub fn program_label(exe_name: &str) -> String {
    exe_name
        .strip_suffix(".exe")
        .unwrap_or(exe_name)
        .to_string()
}

/// Returns the executable part of a command line: the quoted first token, or everything
/// up to the first `.exe` for an unquoted path with spaces, or the first word.
pub fn executable_of(command_line: &str) -> String {
    let text = command_line.trim();
    if let Some(rest) = text.strip_prefix('"') {
        return rest.split('"').next().unwrap_or_default().trim().to_string();
    }
    let lower = text.to_ascii_lowercase();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(".exe") {
        let end = start + rel + 4;
        if lower
            .as_bytes()
            .get(end)
            .is_none_or(|b| b.is_ascii_whitespace())
        {
            return text[..end].trim().to_string();
        }
        start = end;
    }
    text.split_whitespace().next().unwrap_or_default().to_string()
}

/// Matches an executable path against the programs, by file name (case-insensitive).
pub fn match_program(executable: &str, programs: &[&'static str]) -> Option<&'static str> {
    let name = executable
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(executable)
        .trim();
    programs
        .iter()
        .copied()
        .find(|p| name.eq_ignore_ascii_case(p))
}

fn is_managed(path: &str, backend_dir: &Path) -> bool {
    path_matches(Some(path), Some(backend_dir))
}

/// Decodes a task definition file (UTF-16 with or without BOM, or UTF-8).
pub fn decode_task_xml(bytes: &[u8]) -> String {
    let utf16 = |data: &[u8]| {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.len() >= 2 && bytes[0] == b'<' && bytes[1] == 0 {
        return utf16(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn xml_unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn element_texts<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        out.push(&after[..end]);
        rest = &after[end + close.len()..];
    }
    out
}

/// Commands of every `<Exec>` action in a task definition, unescaped and env-expanded.
pub fn task_commands(xml: &str) -> Vec<String> {
    element_texts(xml, "Exec")
        .into_iter()
        .flat_map(|exec| element_texts(exec, "Command"))
        .map(|cmd| expand_env_vars(xml_unescape(cmd).trim()))
        .filter(|cmd| !cmd.is_empty())
        .collect()
}

/// Whether the task itself is enabled (`<Settings><Enabled>`; absent means enabled).
pub fn task_enabled(xml: &str) -> bool {
    element_texts(xml, "Settings")
        .first()
        .and_then(|settings| {
            // Only the Settings block's own <Enabled>, not one inside a nested element
            // such as <IdleSettings>.
            element_texts(settings, "Enabled").into_iter().next()
        })
        .is_none_or(|value| !value.trim().eq_ignore_ascii_case("false"))
}

/// True when a `StartupApproved` value marks the entry as turned off (odd first byte).
pub fn approved_is_disabled(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|b| b & 1 == 1)
}

/// The 12-byte `StartupApproved` value Task Manager writes when turning an entry off.
pub fn disabled_approved_bytes(filetime: u64) -> Vec<u8> {
    let mut out = vec![0x03, 0x00, 0x00, 0x00];
    out.extend_from_slice(&filetime.to_le_bytes());
    out
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Finds a program's full path inside a shortcut's raw bytes (target and relative paths
/// are stored as ANSI and/or UTF-16 strings), so no COM shell link parsing is needed.
pub fn shortcut_target(bytes: &[u8], programs: &[&'static str]) -> Option<(&'static str, String)> {
    let latin1: String = bytes.iter().map(|&b| b as char).collect();
    let utf16 = |offset: usize| -> String {
        let units: Vec<u16> = bytes
            .get(offset..)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    };
    for text in [utf16(0), utf16(1), latin1] {
        // ASCII-only lowering keeps byte offsets identical between `text` and `lower`.
        let lower = text.to_ascii_lowercase();
        for program in programs {
            let needle = program.to_ascii_lowercase();
            let mut from = 0;
            while let Some(found) = lower[from..].find(&needle) {
                let pos = from + found;
                from = pos + needle.len();
                let before = lower[..pos].chars().next_back();
                if before.is_some_and(|c| c != '\\' && c != '/') {
                    continue;
                }
                // Walk back over path characters to the start of the path, then trim any
                // non-path prefix characters (such as a UTF-16 StringData length word that
                // happens to decode as a printable character right before `C:\...`).
                let raw_head: String = text[..pos]
                    .chars()
                    .rev()
                    .take_while(|c| !c.is_control() && *c != '"' && *c != '\u{fffd}')
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let head = trim_to_windows_path_prefix(&raw_head);
                let path = format!("{head}{}", &text[pos..pos + needle.len()]);
                return Some((program, path));
            }
        }
    }
    None
}

/// Trims leading garbage characters before a recognizable Windows drive (`C:\`), UNC (`\\`),
/// or relative (`.\`, `..\`) path prefix when present in a scraped `.lnk` string.
fn trim_to_windows_path_prefix(head: &str) -> &str {
    let bytes = head.as_bytes();
    for (i, ch) in head.char_indices() {
        if ch.is_ascii_alphabetic()
            && bytes.get(i + 1) == Some(&b':')
            && matches!(bytes.get(i + 2), Some(b'\\' | b'/'))
        {
            return &head[i..];
        }
    }
    if let Some(i) = head.find(r"\\") {
        return &head[i..];
    }
    if let Some(i) = head.find(r"..\") {
        return &head[i..];
    }
    if let Some(i) = head.find(r".\") {
        return &head[i..];
    }
    head
}

/// The `StartupApproved` key for an entry: `(root, subkey)`.
fn approved_location(user_sid: Option<&str>, approved_key: &str) -> (RegRoot, String) {
    match user_sid {
        Some(sid) => (RegRoot::Users, format!(r"{sid}\{APPROVED_BASE}\{approved_key}")),
        None => (RegRoot::LocalMachine, format!(r"{APPROVED_BASE}\{approved_key}")),
    }
}

fn approved_state(user_sid: Option<&str>, approved_key: &str, name: &str) -> Option<Vec<u8>> {
    let (root, subkey) = approved_location(user_sid, approved_key);
    reg_read_binary(root, &subkey, name)
}

/// `(task path, definition file)` for every task outside `\Microsoft`. Walks the task
/// store when readable (elevated); otherwise asks `schtasks` for the names and reads the
/// definitions this account may open.
fn task_files(log: &Log) -> Vec<(String, PathBuf)> {
    let root = system_directory().join("Tasks");
    let mut out = Vec::new();
    if std::fs::read_dir(&root).is_ok() {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(rel) = path.strip_prefix(&root) else {
                    continue;
                };
                let rel = rel.to_string_lossy().replace('/', "\\");
                if rel.eq_ignore_ascii_case("Microsoft")
                    || rel.to_ascii_lowercase().starts_with("microsoft\\")
                {
                    continue;
                }
                match entry.file_type() {
                    Ok(t) if t.is_dir() => stack.push(path),
                    Ok(t) if t.is_file() => out.push((format!("\\{rel}"), path)),
                    _ => {}
                }
            }
        }
        return out;
    }
    log.info("The task store is not readable without administrator rights; listing tasks with schtasks instead.");
    let Ok(output) = run_hidden(schtasks_exe(), ["/Query", "/FO", "CSV", "/NH"]) else {
        return out;
    };
    let stdout = decode_oem_bytes(&output.stdout);
    for line in stdout.lines() {
        let Some(name) = csv_first_field(line) else {
            continue;
        };
        if !name.starts_with('\\') || name.to_ascii_lowercase().starts_with("\\microsoft\\") {
            continue;
        }
        if out.iter().any(|(n, _)| n == &name) {
            continue;
        }
        let file = root.join(name.trim_start_matches('\\'));
        out.push((name, file));
    }
    out
}

fn csv_first_field(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if chars.peek() == Some(&'"') {
                out.push('"');
                chars.next();
            } else {
                return Some(out);
            }
        } else {
            out.push(c);
        }
    }
    None
}

fn scan_tasks(programs: &[&'static str], backend_dir: &Path, log: &Log) -> Vec<DisabledAutostart> {
    let ours = [format!("\\{LHM_TASK_NAME}"), format!("\\{OPENRGB_TASK_NAME}")];
    let mut out = Vec::new();
    for (name, file) in task_files(log) {
        if ours.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let xml = decode_task_xml(&bytes);
        if !task_enabled(&xml) {
            continue;
        }
        for command in task_commands(&xml) {
            let exe = executable_of(&command);
            let Some(program) = match_program(&exe, programs) else {
                continue;
            };
            if is_managed(&exe, backend_dir) {
                continue;
            }
            out.push(DisabledAutostart {
                kind: AutostartKind::Task,
                name: name.clone(),
                program: program_label(program),
                command: exe,
                user_sid: None,
                approved_key: None,
                previous_approved: None,
                written_approved: None,
            });
            break;
        }
    }
    out
}

fn scan_run_values(
    programs: &[&'static str],
    backend_dir: &Path,
    user_sid: Option<&str>,
) -> Vec<DisabledAutostart> {
    let mut scopes: Vec<(RegRoot, String, Option<String>, &str)> = vec![
        (RegRoot::LocalMachine, RUN_SUBKEY.to_string(), None, "Run"),
        (RegRoot::LocalMachine, RUN32_SUBKEY.to_string(), None, "Run32"),
    ];
    if let Some(sid) = user_sid {
        scopes.insert(
            0,
            (RegRoot::Users, format!(r"{sid}\{RUN_SUBKEY}"), Some(sid.to_string()), "Run"),
        );
    }
    let mut out = Vec::new();
    for (root, subkey, sid, approved_key) in scopes {
        for (name, data) in reg_string_values(root, &subkey) {
            let exe = expand_env_vars(&executable_of(&data));
            let Some(program) = match_program(&exe, programs) else {
                continue;
            };
            if is_managed(&exe, backend_dir) {
                continue;
            }
            let previous = approved_state(sid.as_deref(), approved_key, &name);
            if previous.as_deref().is_some_and(approved_is_disabled) {
                continue;
            }
            out.push(DisabledAutostart {
                kind: AutostartKind::RunValue,
                name,
                program: program_label(program),
                command: data.trim().to_string(),
                user_sid: sid.clone(),
                approved_key: Some(approved_key.to_string()),
                previous_approved: previous.map(|b| to_hex(&b)),
                written_approved: None,
            });
        }
    }
    out
}

fn user_startup_dir(sid: &str) -> Option<PathBuf> {
    if let Some(dir) = reg_read_string(RegRoot::Users, &format!(r"{sid}\{SHELL_FOLDERS}"), "Startup")
        .filter(|d| !d.trim().is_empty())
    {
        return Some(PathBuf::from(dir.trim()));
    }
    // A profile that never had Explorer's folders written (a fresh or service-style
    // account) has no Shell Folders value; fall back to the Windows default location.
    let raw = reg_read_string(RegRoot::Users, &format!(r"{sid}\{USER_SHELL_FOLDERS}"), "Startup")
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_USER_STARTUP.to_string());
    let profile = reg_read_string(
        RegRoot::LocalMachine,
        &format!(r"{PROFILE_LIST}\{sid}"),
        "ProfileImagePath",
    )?;
    let with_profile = replace_user_profile(raw.trim(), &expand_env_vars(profile.trim()));
    Some(PathBuf::from(expand_env_vars(&with_profile)))
}

/// Replaces `%USERPROFILE%` (any case) with the target account's profile folder, so an
/// elevated process running as another account still finds the right Startup folder.
fn replace_user_profile(raw: &str, profile: &str) -> String {
    const TOKEN: &str = "%userprofile%";
    match raw.to_ascii_lowercase().find(TOKEN) {
        Some(pos) => format!("{}{profile}{}", &raw[..pos], &raw[pos + TOKEN.len()..]),
        None => raw.to_string(),
    }
}

fn common_startup_dir() -> Option<PathBuf> {
    reg_read_string(RegRoot::LocalMachine, SHELL_FOLDERS, "Common Startup")
        .filter(|d| !d.trim().is_empty())
        .map(|d| PathBuf::from(d.trim()))
        .or_else(|| {
            std::env::var_os("ProgramData").map(|p| {
                PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\StartUp")
            })
        })
}

const MAX_SHORTCUT_BYTES: usize = 256 * 1024;

fn read_shortcut_bounded(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path).ok()?;
    let open_meta = file.metadata().ok()?;
    if !open_meta.file_type().is_file() || open_meta.file_type().is_symlink() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_SHORTCUT_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn scan_startup_shortcuts(
    programs: &[&'static str],
    backend_dir: &Path,
    user_sid: Option<&str>,
) -> Vec<DisabledAutostart> {
    let mut folders: Vec<(PathBuf, Option<String>)> = Vec::new();
    if let Some(sid) = user_sid
        && let Some(dir) = user_startup_dir(sid)
    {
        folders.push((dir, Some(sid.to_string())));
    }
    if let Some(dir) = common_startup_dir() {
        folders.push((dir, None));
    }
    let mut out = Vec::new();
    for (folder, sid) in folders {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_lnk = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            if !is_lnk {
                continue;
            }
            let Some(bytes) = read_shortcut_bounded(&path) else {
                continue;
            };
            let Some((program, target)) = shortcut_target(&bytes, programs) else {
                continue;
            };
            if is_managed(&target, backend_dir) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let previous = approved_state(sid.as_deref(), "StartupFolder", &name);
            if previous.as_deref().is_some_and(approved_is_disabled) {
                continue;
            }
            out.push(DisabledAutostart {
                kind: AutostartKind::StartupShortcut,
                name,
                program: program_label(program),
                command: target,
                user_sid: sid.clone(),
                approved_key: Some("StartupFolder".to_string()),
                previous_approved: previous.map(|b| to_hex(&b)),
                written_approved: None,
            });
        }
    }
    out
}

/// Lists enabled start-with-Windows entries that run one of `programs` from outside
/// `backend_dir`. Reads only.
pub fn scan(
    programs: &[&'static str],
    backend_dir: &Path,
    user_sid: Option<&str>,
    log: &Log,
) -> Vec<DisabledAutostart> {
    if programs.is_empty() {
        return Vec::new();
    }
    let mut found = scan_tasks(programs, backend_dir, log);
    found.extend(scan_run_values(programs, backend_dir, user_sid));
    found.extend(scan_startup_shortcuts(programs, backend_dir, user_sid));
    found
}

/// One line for the user about an entry that was turned off.
pub fn describe_disabled(entry: &DisabledAutostart) -> String {
    let what = match entry.kind {
        AutostartKind::Task => format!("the sign-in task \"{}\"", entry.name.trim_start_matches('\\')),
        AutostartKind::RunValue => format!("the start-with-Windows entry \"{}\"", entry.name),
        AutostartKind::StartupShortcut => {
            format!("the Startup folder shortcut \"{}\"", entry.name)
        }
    };
    format!(
        "Turned off {what}, which started another copy of {}, so it doesn't run twice. Uninstalling Airglow turns it back on.",
        entry.program
    )
}

/// Turns one entry off and returns the record to keep in the manifest.
pub fn disable(entry: &DisabledAutostart) -> Result<DisabledAutostart> {
    let mut done = entry.clone();
    match entry.kind {
        AutostartKind::Task => {
            let output = run_hidden(
                schtasks_exe(),
                ["/Change", "/TN", entry.name.as_str(), "/DISABLE"],
            )?;
            if !output.status.success() {
                bail!(
                    "schtasks could not disable \"{}\": {}",
                    entry.name,
                    decode_oem_bytes(&output.stderr).trim()
                );
            }
        }
        AutostartKind::RunValue | AutostartKind::StartupShortcut => {
            let key = entry
                .approved_key
                .as_deref()
                .unwrap_or(if entry.kind == AutostartKind::RunValue {
                    "Run"
                } else {
                    "StartupFolder"
                });
            let (root, subkey) = approved_location(entry.user_sid.as_deref(), key);
            let bytes = disabled_approved_bytes(filetime_now());
            reg_write_binary(root, &subkey, &entry.name, &bytes)?;
            done.approved_key = Some(key.to_string());
            done.written_approved = Some(to_hex(&bytes));
        }
    }
    Ok(done)
}

/// Turns a recorded entry back on. An entry that no longer exists, or that the user has
/// changed since, is left alone. Returns whether the entry was turned back on.
pub fn restore(entry: &DisabledAutostart, log: &Log) -> Result<bool> {
    match entry.kind {
        AutostartKind::Task => {
            let exists = run_hidden(schtasks_exe(), ["/Query", "/TN", entry.name.as_str()])
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !exists {
                log.info(format!(
                    "Task \"{}\" no longer exists; nothing to turn back on.",
                    entry.name
                ));
                return Ok(false);
            }
            let output = run_hidden(
                schtasks_exe(),
                ["/Change", "/TN", entry.name.as_str(), "/ENABLE"],
            )?;
            if !output.status.success() {
                bail!(
                    "schtasks could not enable \"{}\": {}",
                    entry.name,
                    decode_oem_bytes(&output.stderr).trim()
                );
            }
        }
        AutostartKind::RunValue | AutostartKind::StartupShortcut => {
            let Some(key) = entry.approved_key.as_deref() else {
                return Ok(false);
            };
            let (root, subkey) = approved_location(entry.user_sid.as_deref(), key);
            let current = reg_read_binary(root, &subkey, &entry.name).map(|b| to_hex(&b));
            if current.is_none() || current != entry.written_approved {
                log.info(format!(
                    "\"{}\" was changed after setup turned it off; leaving it as it is.",
                    entry.name
                ));
                return Ok(false);
            }
            match entry.previous_approved.as_deref().and_then(from_hex) {
                Some(previous) => reg_write_binary(root, &subkey, &entry.name, &previous)?,
                None => reg_delete_value(root, &subkey, &entry.name)?,
            }
        }
    }
    log.info(format!(
        "Turned \"{}\" ({}) back on.",
        entry.name, entry.program
    ));
    Ok(true)
}

/// Adds newly turned-off entries to an earlier list, keeping one record per entry.
pub fn merge(existing: &[DisabledAutostart], new: Vec<DisabledAutostart>) -> Vec<DisabledAutostart> {
    let mut out = existing.to_vec();
    for entry in new {
        if let Some(old) = out.iter_mut().find(|e| e.same_entry(&entry)) {
            *old = entry;
        } else {
            out.push(entry);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: &[&str] = &[LHM_EXE, OPENRGB_EXE];

    fn utf16_bom(text: &str) -> Vec<u8> {
        let mut out = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    const LHM_TASK: &str = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
  <Settings>
    <IdleSettings><StopOnIdleEnd>true</StopOnIdleEnd></IdleSettings>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\LHM\LibreHardwareMonitor.exe"</Command>
    </Exec>
  </Actions>
</Task>"#;

    #[test]
    fn reads_task_command_from_utf16_file() {
        let xml = decode_task_xml(&utf16_bom(LHM_TASK));
        let commands = task_commands(&xml);
        assert_eq!(commands.len(), 1);
        let exe = executable_of(&commands[0]);
        assert!(exe.ends_with(r"LHM\LibreHardwareMonitor.exe"), "{exe}");
        assert_eq!(match_program(&exe, BOTH), Some(LHM_EXE));
        assert!(task_enabled(&xml));
    }

    #[test]
    fn disabled_task_is_detected_even_with_enabled_trigger() {
        let xml = LHM_TASK.replace(
            "    <Enabled>true</Enabled>\n  </Settings>",
            "    <Enabled>false</Enabled>\n  </Settings>",
        );
        assert!(!task_enabled(&xml));
        let no_flag = LHM_TASK.replace("    <Enabled>true</Enabled>\n  </Settings>", "  </Settings>");
        assert!(task_enabled(&no_flag));
    }

    #[test]
    fn unescapes_and_expands_task_commands() {
        let xml = "<Task><Actions><Exec><Command>%ProgramFiles%\\Airglow Tools\\OpenRGB\\OpenRGB.exe</Command>\
                   <Arguments>--server &amp; more</Arguments></Exec></Actions></Task>";
        let commands = task_commands(xml);
        assert_eq!(commands.len(), 1);
        if let Ok(program_files) = std::env::var("ProgramFiles") {
            assert!(commands[0].starts_with(&program_files), "{}", commands[0]);
        }
        assert_eq!(match_program(&executable_of(&commands[0]), BOTH), Some(OPENRGB_EXE));
        assert_eq!(xml_unescape("a &amp;&quot;b&quot; &lt;c&gt;"), "a &\"b\" <c>");
    }

    #[test]
    fn finds_executable_in_command_lines() {
        assert_eq!(
            executable_of(r#""C:\Program Files\OpenRGB\OpenRGB.exe" --startminimized --server"#),
            r"C:\Program Files\OpenRGB\OpenRGB.exe"
        );
        assert_eq!(
            executable_of(r"C:\Program Files\OpenRGB\OpenRGB.exe --startminimized"),
            r"C:\Program Files\OpenRGB\OpenRGB.exe"
        );
        assert_eq!(
            executable_of(r"C:\Tools.exe\OpenRGB\OpenRGB.exe --startminimized"),
            r"C:\Tools.exe\OpenRGB\OpenRGB.exe"
        );
        assert_eq!(
            executable_of(r"C:\Tools.exe.bak\OpenRGB.exe"),
            r"C:\Tools.exe.bak\OpenRGB.exe"
        );
        assert_eq!(
            executable_of(r"C:\My Tools.exe_dir\LibreHardwareMonitor.exe --hidden"),
            r"C:\My Tools.exe_dir\LibreHardwareMonitor.exe"
        );
        assert_eq!(executable_of("notepad"), "notepad");
        assert_eq!(match_program(r"C:\x\MyOpenRGB.exe", BOTH), None);
        assert_eq!(match_program(r"C:\x\openrgb.EXE", BOTH), Some(OPENRGB_EXE));
        assert_eq!(match_program(r"C:\x\OpenRGB.exe", &[LHM_EXE]), None);
    }

    #[test]
    fn skips_the_managed_backend() {
        let backend = Path::new(r"C:\Program Files\Airglow\Backend");
        assert!(is_managed(
            r"C:\Program Files\Airglow\Backend\OpenRGB\OpenRGB.exe",
            backend
        ));
        assert!(!is_managed(r"C:\Program Files\Airglow Tools\OpenRGB\OpenRGB.exe", backend));
    }

    #[test]
    fn startup_approved_layout_matches_task_manager() {
        let bytes = disabled_approved_bytes(0x0102_0304_0506_0708);
        assert_eq!(bytes.len(), 12);
        assert_eq!(&bytes[..4], &[3, 0, 0, 0]);
        assert_eq!(&bytes[4..], &[8, 7, 6, 5, 4, 3, 2, 1]);
        assert!(approved_is_disabled(&bytes));
        assert!(!approved_is_disabled(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(approved_is_disabled(&[7, 0, 0, 0]));
        assert!(!approved_is_disabled(&[]));
    }

    #[test]
    fn hex_round_trip() {
        let bytes = vec![0x00, 0x03, 0xab, 0xff];
        assert_eq!(to_hex(&bytes), "0003abff");
        assert_eq!(from_hex("0003abff"), Some(bytes));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn finds_shortcut_targets_in_ansi_and_utf16() {
        let mut lnk = vec![0x4c, 0, 0, 0, 1, 2, 3];
        lnk.extend_from_slice(br"C:\Program Files\OpenRGB\OpenRGB.exe");
        lnk.push(0);
        let (program, path) = shortcut_target(&lnk, BOTH).unwrap();
        assert_eq!(program, OPENRGB_EXE);
        assert_eq!(path, r"C:\Program Files\OpenRGB\OpenRGB.exe");

        let mut wide = vec![0x4c, 0, 0, 0, 9];
        for unit in r"D:\Tools\LHM\LibreHardwareMonitor.exe".encode_utf16() {
            wide.extend_from_slice(&unit.to_le_bytes());
        }
        wide.extend_from_slice(&[0, 0]);
        let (program, path) = shortcut_target(&wide, BOTH).unwrap();
        assert_eq!(program, LHM_EXE);
        assert!(path.ends_with(r"D:\Tools\LHM\LibreHardwareMonitor.exe"), "{path}");

        assert!(shortcut_target(b"no target here", BOTH).is_none());
        assert!(shortcut_target(br"C:\x\NotOpenRGB.exe", BOTH).is_none());

        // UTF-16 length-prefixed .lnk string (0x0024 == '$', printable ASCII) immediately
        // preceding the drive letter must be trimmed so `is_managed` matches cleanly.
        let mut prefixed = vec![0x4c, 0, 0, 0];
        let target_str = r"C:\Program Files\OpenRGB\OpenRGB.exe";
        let len_u16 = target_str.encode_utf16().count() as u16;
        prefixed.extend_from_slice(&len_u16.to_le_bytes());
        for unit in target_str.encode_utf16() {
            prefixed.extend_from_slice(&unit.to_le_bytes());
        }
        prefixed.extend_from_slice(&[0, 0]);
        let (program, path) = shortcut_target(&prefixed, BOTH).unwrap();
        assert_eq!(program, OPENRGB_EXE);
        assert_eq!(path, target_str);
    }

    #[test]
    fn replaces_user_profile_in_any_case() {
        assert_eq!(
            replace_user_profile(DEFAULT_USER_STARTUP, r"C:\Users\me"),
            r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup"
        );
        assert_eq!(
            replace_user_profile(r"%UserProfile%\Startup", r"D:\P"),
            r"D:\P\Startup"
        );
        assert_eq!(replace_user_profile(r"E:\Startup", r"D:\P"), r"E:\Startup");
    }

    #[test]
    fn parses_schtasks_csv_names() {
        assert_eq!(
            csv_first_field(r#""\Airglow - OpenRGB","N/A","Running""#).as_deref(),
            Some(r"\Airglow - OpenRGB")
        );
        assert_eq!(
            csv_first_field(r#""\a ""quoted"" name","x""#).as_deref(),
            Some(r#"\a "quoted" name"#)
        );
        assert_eq!(csv_first_field("not csv"), None);
    }

    fn sample(kind: AutostartKind, name: &str) -> DisabledAutostart {
        DisabledAutostart {
            kind,
            name: name.to_string(),
            program: "OpenRGB".to_string(),
            command: String::new(),
            user_sid: None,
            approved_key: None,
            previous_approved: None,
            written_approved: None,
        }
    }

    #[test]
    fn merge_keeps_one_record_per_entry() {
        let old = vec![sample(AutostartKind::Task, r"\LibreHardwareMonitor")];
        let merged = merge(
            &old,
            vec![
                sample(AutostartKind::Task, r"\librehardwaremonitor"),
                sample(AutostartKind::Task, r"\Airglow - OpenRGB"),
            ],
        );
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn describes_entries_for_the_user() {
        let text = describe_disabled(&sample(AutostartKind::Task, r"\Airglow - OpenRGB"));
        assert!(text.contains("sign-in task \"Airglow - OpenRGB\""), "{text}");
        assert!(text.contains("another copy of OpenRGB"));
        assert!(text.contains("Uninstalling Airglow turns it back on"));
    }

    #[test]
    fn read_shortcut_bounded_caps_size_and_rejects_directories() {
        let root = std::env::temp_dir().join(format!(
            "airglow_lnk_bound_{}_{}",
            std::process::id(),
            crate::win::random_hex(6)
        ));
        std::fs::create_dir_all(&root).unwrap();

        let big = root.join("huge.lnk");
        std::fs::write(&big, vec![0x41u8; MAX_SHORTCUT_BYTES + 64 * 1024]).unwrap();
        let bytes = read_shortcut_bounded(&big).unwrap();
        assert_eq!(bytes.len(), MAX_SHORTCUT_BYTES);

        let subdir = root.join("folder.lnk");
        std::fs::create_dir_all(&subdir).unwrap();
        assert!(read_shortcut_bounded(&subdir).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
