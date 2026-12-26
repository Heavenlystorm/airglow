#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> iced::Result {
    // Packaging can verify the exact binary offline without opening the desktop,
    // acquiring the instance lock or touching hardware.
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|arg| arg.to_str())
    {
        Some("--version") => println!("Airglow {}", env!("CARGO_PKG_VERSION")),
        Some("--print-native-usb-ids") => {
            for (vid, pid) in airglow_core::devices::native_usb_products() {
                println!("{vid:04x}:{pid:04x}");
            }
        }
        _ => return airglow_ui::run(),
    }
    Ok(())
}
