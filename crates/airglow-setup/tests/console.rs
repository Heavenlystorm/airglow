//! A graphical caller can close a redirected pipe while the setup helper is
//! still running. Its exit status must describe setup, never a lost console.
use std::io::pipe;
use std::process::{Command, Stdio};

fn closed_console(arg: &str) -> i32 {
    let (reader, writer) = pipe().unwrap();
    drop(reader);
    let mut helper = Command::new(env!("CARGO_BIN_EXE_airglow-setup"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        helper.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    helper
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .status()
        .unwrap()
        .code()
        .expect("helper terminated abnormally")
}

#[test]
fn closed_stdout_keeps_success() {
    assert_eq!(closed_console("--version"), 0);
    assert_eq!(closed_console("--help"), 0);
}

#[test]
fn closed_stderr_keeps_argument_error() {
    assert_eq!(closed_console("--unknown-mode"), 2);
}
