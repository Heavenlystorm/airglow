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
        Some("--print-usb-review") => println!("{}", airglow_core::lighting_usb::review_json()),
        Some("--usb-setup") => {
            let mut values = std::env::args_os().skip(2);
            let value = values.next();
            let help = value.as_deref().and_then(|v| v.to_str())
                .filter(|_| values.next().is_none())
                .and_then(airglow_core::lighting_usb::setup_help);
            match help {
                Some(steps) => println!("{steps}"),
                None => {
                    eprintln!("Use airglow --usb-setup VID:PID with one listed OpenRGB product.");
                    std::process::exit(2);
                }
            }
        }
        Some("--print-hidraw-ids") => {
            for (vid, pid) in airglow_core::lighting_usb::hidraw_products() {
                println!("{vid:04x}:{pid:04x}");
            }
        }
        Some("--print-native-usb-ids") => {
            for (vid, pid) in airglow_core::devices::native_usb_products() {
                println!("{vid:04x}:{pid:04x}");
            }
        }
        _ => return airglow_ui::run(),
    }
    Ok(())
}
