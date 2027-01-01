//! ASUS Aura motherboard LEDs share a Direct-mode device with fixed RGB
//! headers. Only the leading onboard positions belong to the motherboard.

use super::{ASUS_AURA_19AF_PID, ASUS_AURA_MAX_LEDS, ReportDevice};
use std::time::{Duration, Instant};

pub(super) const HEADERS: u8 = 3;
pub(super) const BOARD_SLOT: usize = HEADERS as usize;
const BOARD_DIRECT: u8 = 0x04;
const CONFIG_TIMEOUT: Duration = Duration::from_millis(40);

/// Airglow caches the fixed device in slot 3. Direct device numbers
/// are independent of the EC 35 effect channels used during init.
pub(super) fn outputs(onboard: u8) -> impl Iterator<Item = (usize, u8, usize)> {
    (0..HEADERS)
        .map(|ch| (usize::from(ch), ch, ASUS_AURA_MAX_LEDS))
        .chain((onboard > 0).then_some((BOARD_SLOT, BOARD_DIRECT, usize::from(onboard))))
}

pub(super) fn motherboard_pid(pid: u16) -> bool {
    matches!(pid, 0x18F3 | 0x1939 | ASUS_AURA_19AF_PID | 0x1AA6 | 0x1BED)
}

fn board_product() -> Option<String> {
    #[cfg(windows)]
    {
        use airglow_setup::win::{RegRoot, reg_read_string};
        reg_read_string(
            RegRoot::LocalMachine,
            r"HARDWARE\DESCRIPTION\System\BIOS",
            "BaseBoardProduct",
        )
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/sys/class/dmi/id/board_name").ok()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// EC 30 carries a 60-byte configuration table starting at byte 4. Only
/// trust a complete table and a fixed bank that fits one Direct report.
/// See docs/HARDWARE_CATALOG.md for the protocol and board references.
fn onboard_count(report: &[u8], product: Option<&str>) -> Option<u8> {
    if !(64..=65).contains(&report.len()) || !report.starts_with(&[0xEC, 0x30]) {
        return None;
    }
    let table = &report[4..64];
    let argb = table[0x02];
    let fixed = table[0x1B];
    let rgb_headers = table[0x1D];
    if argb > HEADERS || fixed > 20 || rgb_headers > fixed {
        return None;
    }
    // The TUF profile describes a single rear accent and no 12V headers.
    // Trust that map only on an exact match and a nonempty fixed bank.
    if fixed > 0
        && argb == HEADERS
        && product.is_some_and(|s| s.trim().eq_ignore_ascii_case("TUF GAMING Z890-PLUS WIFI"))
    {
        return Some(1);
    }
    Some(fixed - rgb_headers)
}

/// Only used during active discovery. Keep the optional read bounded
/// and independent of header initialization and frame updates.
pub(super) fn query(dev: &ReportDevice, single_board: bool) -> Option<u8> {
    let mut report = [0; 65];
    // A previous mode command can leave a reply queued on this handle.
    let mut drained = 0;
    while dev.read_now(&mut report).ok()? > 0 {
        drained += 1;
        if drained == 8 {
            return None;
        }
    }
    let mut request = [0; 65];
    request[..2].copy_from_slice(&[0xEC, 0xB0]);
    dev.write_complete(&request).ok()?;
    let until = Instant::now() + CONFIG_TIMEOUT;
    for _ in 0..8 {
        let ms = until.saturating_duration_since(Instant::now()).as_millis() as i32;
        if ms == 0 {
            break;
        }
        let n = dev.read_timeout(&mut report, ms).ok()?;
        if n == 0 {
            break;
        }
        if report[..n].starts_with(&[0xEC, 0x30]) {
            let product = if single_board { board_product() } else { None };
            return onboard_count(&report[..n], product.as_deref());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_excludes_external_rgb_and_rejects_malformed_reports() {
        let mut reply = [0; 65];
        reply[..2].copy_from_slice(&[0xEC, 0x30]);
        reply[6] = 3;
        assert_eq!(onboard_count(&reply, None), Some(0));
        reply[31] = 5;
        reply[33] = 2;
        assert_eq!(onboard_count(&reply, None), Some(3));
        assert_eq!(onboard_count(&reply[..64], None), Some(3));
        for n in 0..64 {
            assert_eq!(onboard_count(&reply[..n], None), None);
        }
        for (index, bad) in [(0, 0), (1, 0xB0), (6, 255), (31, 21), (33, 6)] {
            let mut malformed = reply;
            malformed[index] = bad;
            assert_eq!(onboard_count(&malformed, None), None);
        }
    }

    #[test]
    fn tuf_z890_requires_an_exact_board_and_a_positive_fixed_bank() {
        let mut reply = [0; 65];
        reply[..2].copy_from_slice(&[0xEC, 0x30]);
        reply[6] = 3;
        let product = Some(" Tuf Gaming Z890-Plus Wifi\n");
        assert_eq!(onboard_count(&reply, product), Some(0));
        reply[31] = 3;
        reply[33] = 3;
        assert_eq!(onboard_count(&reply, product), Some(1));
        assert_eq!(onboard_count(&reply, None), Some(0));
        assert_eq!(
            onboard_count(&reply, Some("TUF GAMING Z890-PLUS WIFI II")),
            Some(0)
        );
        reply[6] = 2;
        assert_eq!(onboard_count(&reply, product), Some(0));
    }
}
