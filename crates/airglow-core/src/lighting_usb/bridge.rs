//! Offline setup help for opt-in OpenRGB probes. Only the exact catalog
//! selects the path. This code cannot request privileges or install rules.

use super::{Pair, bridge_product};

fn parse(value: &str) -> Option<Pair> {
    let (vid, pid) = value.split_once(':')?;
    let field = |raw: &str| {
        if raw.len() != 4 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u16::from_str_radix(raw, 16).ok()
    };
    Some((field(vid)?, field(pid)?))
}

pub fn setup_help(value: &str) -> Option<String> {
    let pair = parse(value)?;
    let profile = bridge_product(pair)?;
    let warning = if pair.0 == 0x046d {
        "OpenRGB can change idle timers, take over lighting or repaint on wake, even before Airglow sends a colour. Profiles and previous lighting may not be restored on exit."
    } else {
        "OpenRGB may read the keyboard layout and set direct lighting when a scene starts. Standard VIA by itself does not establish support. No firmware changes are required by Airglow."
    };
    let mut help = format!(
        "{} ({:04X}:{:04X})\n{}\n{}\n\n{}",
        profile.model, pair.0, pair.1, profile.detector, profile.requirement, warning
    );
    help.push_str("\nUse one RGB owner. Leave necessary cooling and input software running.\n");
    if pair.0 == 0x046d {
        help.push_str("The rule matches only this USB ID. A wireless receiver has its own ID and may already have access. This does not enable or disable the OpenRGB detector.\n");
    }
    if cfg!(target_os = "linux") {
        let name = format!("70-airglow-{:04x}-{:04x}.rules", pair.0, pair.1);
        let source = format!("/opt/airglow/optional-usb/{name}");
        let rule = format!("/run/udev/rules.d/{name}");
        help.push_str(&format!(
            "\nOptional access for the current boot\n\
             This command only prints instructions. The rule lets applications in the active local seat use non-boot raw HID interfaces for every unit of this product. It never grants the raw USB device. Other installed rules may already permit access.\n\
             Quit Airglow and OpenRGB before you start. With the official Linux package installed, review the rule first.\n\n\
             cat {source}\n\n\
             To opt in until reboot, run these commands yourself.\n\n\
             sudo mkdir -p /run/udev/rules.d\n\
             sudo ln -s {source} {rule}\n\
             sudo udevadm control --reload-rules\n\n\
             Reconnect only this peripheral, then reopen Airglow. A firmware handshake must still succeed.\n\n\
             To undo early, quit Airglow and OpenRGB, remove only the link you created and reconnect the peripheral.\n\n\
             test \"$(readlink {rule})\" = {source} && sudo unlink {rule}\n\
             sudo udevadm control --reload-rules\n"
        ));
    } else {
        help.push_str("\nCheck whether the existing OpenRGB connection lists the device. Airglow adds no separate keyboard or mouse writer here.\n");
    }
    Some(help)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_compiled_product_can_generate_setup_instructions() {
        for raw in [
            "",
            "046D",
            "046d:c09a ",
            "046D:FFFF",
            "3434:0000",
            "1e71:201d",
            "046D:C09A:0000",
            "046d:c09a\nwhoami",
            "046D:*",
            "../x:1234",
            "0000:0000",
        ] {
            assert!(setup_help(raw).is_none());
        }
        let known = setup_help("046D:C09A").unwrap();
        assert_eq!(setup_help("046d:c09a").unwrap(), known);
        assert!(known.contains("idle timers"));
        assert!(known.contains("wireless receiver has its own ID"));
        for profile in crate::catalog::BRIDGE_USB {
            let text = setup_help(&format!("{:04x}:{:04x}", profile.vid, profile.pid)).unwrap();
            assert!(text.contains(profile.model));
            assert_eq!(text.contains("sudo"), cfg!(target_os = "linux"));
            if cfg!(target_os = "linux") {
                assert!(text.contains(&format!(
                    "70-airglow-{:04x}-{:04x}.rules",
                    profile.vid, profile.pid
                )));
                for unsafe_cmd in ["chmod", "--trigger", "ln -sf", "/etc/udev", "/dev/hidraw"] {
                    assert!(!text.contains(unsafe_cmd));
                }
            }
        }
    }
}
