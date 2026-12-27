//! Windows can arbitrate an actual HID LampArray. Do not initialize the
//! broker on scan or silently change the system's Dynamic Lighting settings.
//! A requested session is foreground-only. No raw HID writes on this path.

use super::{Pair, Result};

pub(super) const BARRACUDA: Pair = (0x1532, 0x0574);
pub(super) const LUMINA: Pair = (0x18b5, 0x0070);

pub(super) const MODELS: &[(Pair, &str)] = &[
    (
        (0x0b05, 0x1a92),
        "ASUS ROG Harpe Ace Aim Lab Edition (wired)",
    ),
    (
        (0x0b05, 0x1a94),
        "ASUS ROG Harpe Ace Aim Lab Edition (2.4 GHz)",
    ),
    ((0x0b05, 0x1b04), "ASUS ROG Falchion RX Low Profile"),
    ((0x0b05, 0x1b3f), "ASUS ROG Azoth Extreme"),
    ((0x0b05, 0x1b7e), "ASUS ROG Falchion Ace HFX"),
    (BARRACUDA, "Razer Barracuda X Chroma"),
    (LUMINA, "Klipsch ProMedia Lumina"),
];

pub(super) fn model(pair: Pair) -> Option<&'static str> {
    MODELS
        .iter()
        .find(|(id, _)| *id == pair)
        .map(|(_, name)| *name)
}

pub(super) fn collection(pair: Pair, page: u16, usage: u16, interface: i32) -> bool {
    model(pair).is_some()
        && (page, usage) == (0x59, 1)
        && match pair {
            LUMINA => interface == 5,
            BARRACUDA => interface == 3,
            _ => true,
        }
}

fn supported_lamps(pair: Pair, total: i32, rgb: usize) -> bool {
    model(pair).is_some()
        && (1..=512).contains(&total)
        && rgb > 0
        && rgb <= total as usize
        && match pair {
            BARRACUDA => total == 6 && rgb == 6,
            LUMINA => total == 1,
            _ => true,
        }
}

const DENIED: &str =
    "Windows has not granted lighting control. Check Dynamic Lighting and keep Airglow in front.";
const CHANGED: &str = "The selected Windows lighting device changed or disconnected.";
#[cfg(windows)]
const UNAVAILABLE: &str =
    "This device needs Windows Dynamic Lighting with foreground control available.";

fn instance(id: &str) -> Option<&str> {
    let (main, class) = id.rsplit_once("#{")?;
    if class.len() != 37
        || !class.ends_with('}')
        || !class.as_bytes()[..36]
            .iter()
            .copied()
            .enumerate()
            .all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    {
        return None;
    }
    let mut fields = main.split('#');
    if !fields.next()?.eq_ignore_ascii_case(r"\\?\hid")
        || fields.next()?.is_empty()
        || fields.next()?.is_empty()
        || fields.next().is_some()
    {
        return None;
    }
    Some(main)
}

fn same_interface(hid: &str, lamp: &str) -> bool {
    instance(hid)
        .zip(instance(lamp))
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

#[derive(Clone, Copy)]
struct State {
    pair: Pair,
    foreground: bool,
    connected: bool,
    available: bool,
    enabled: bool,
}

impl State {
    fn check(&self, pair: Pair) -> Result<()> {
        if self.pair != pair || model(pair).is_none() || !self.connected {
            return Err(CHANGED);
        }
        if !self.foreground || !self.available || !self.enabled {
            return Err(DENIED);
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(super) use windows_session::run;

#[cfg(windows)]
mod windows_session {
    use super::*;
    use crate::lighting_usb::{Light, Status, Target, transport::Permit};
    use std::time::{Duration, Instant};
    use windows::{
        Devices::{
            Enumeration::DeviceInformation,
            Lights::{LampArray, LampArrayKind},
        },
        UI::Color,
        Win32::{
            System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
            UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    };
    use windows_future::{AsyncStatus, IAsyncOperation};

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: constructed once on this dedicated thread after a
            // successful RoInitialize. All broker objects drop first.
            unsafe { RoUninitialize() };
        }
    }

    fn foreground() -> bool {
        let mut pid = 0;
        // SAFETY: this reads the foreground window's process ID into a local
        // u32. A missing or invalid foreground window grants no authority.
        unsafe {
            let hwnd = GetForegroundWindow();
            !hwnd.0.is_null()
                && GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
                && pid == std::process::id()
        }
    }

    fn state(lamp: &LampArray) -> Result<State> {
        Ok(State {
            pair: (
                lamp.HardwareVendorId().map_err(|_| UNAVAILABLE)?,
                lamp.HardwareProductId().map_err(|_| UNAVAILABLE)?,
            ),
            connected: lamp.IsConnected().map_err(|_| UNAVAILABLE)?,
            available: lamp.IsAvailable().map_err(|_| UNAVAILABLE)?,
            enabled: lamp.IsEnabled().map_err(|_| UNAVAILABLE)?,
            foreground: foreground(),
        })
    }

    // Do not block a worker indefinitely on a stalled broker. Abandon both
    // enumeration and acquisition on cancellation or loss of the foreground.
    fn finish<T: windows::core::RuntimeType + 'static>(
        op: IAsyncOperation<T>,
        permit: &Permit,
        deadline: Instant,
    ) -> Result<T> {
        loop {
            if permit.check().is_err() || !foreground() || Instant::now() >= deadline {
                let _ = op.Cancel();
                return Err(DENIED);
            }
            match op.Status().map_err(|_| UNAVAILABLE)? {
                AsyncStatus::Completed => return op.GetResults().map_err(|_| DENIED),
                AsyncStatus::Started => std::thread::park_timeout(Duration::from_millis(25)),
                _ => return Err(UNAVAILABLE),
            }
        }
    }

    fn acquire(path: &str, permit: &Permit) -> Result<LampArray> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let selector = LampArray::GetDeviceSelector().map_err(|_| UNAVAILABLE)?;
        let all = finish(
            DeviceInformation::FindAllAsyncAqsFilter(&selector).map_err(|_| UNAVAILABLE)?,
            permit,
            deadline,
        )?;
        let count = all.Size().map_err(|_| UNAVAILABLE)?;
        if count > 128 {
            return Err(UNAVAILABLE);
        }
        let mut selected = None;
        for i in 0..count {
            let dev = all.GetAt(i).map_err(|_| CHANGED)?;
            let id = dev.Id().map_err(|_| CHANGED)?;
            if same_interface(path, &id.to_string_lossy()) {
                if selected.is_some() || !dev.IsEnabled().map_err(|_| DENIED)? {
                    return Err(DENIED);
                }
                selected = Some(id);
            }
        }
        permit.check()?;
        if !foreground() {
            return Err(DENIED);
        }
        let id = selected.ok_or(UNAVAILABLE)?;
        let lamp = finish(
            LampArray::FromIdAsync(&id).map_err(|_| UNAVAILABLE)?,
            permit,
            deadline,
        )?;
        if !same_interface(
            path,
            &lamp.DeviceId().map_err(|_| CHANGED)?.to_string_lossy(),
        ) {
            return Err(CHANGED);
        }
        Ok(lamp)
    }

    pub(in crate::lighting_usb) fn run(
        target: &Target,
        lights: &[Light],
        permit: &Permit,
        mut verify: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        if cfg!(test) || !foreground() {
            return Err(DENIED);
        }
        let &[
            Light {
                port: 0,
                fans: 1,
                rgb: [r, g, b],
            },
        ] = lights
        else {
            return Err(DENIED);
        };
        let pair = target.product.pair;
        let path = target.path.to_str().map_err(|_| CHANGED)?;
        permit.check()?;
        // SAFETY: this is a fresh, synchronous worker, never the main UI
        // apartment. The RAII guard balances success, including S_FALSE.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNAVAILABLE)?;
        let _apartment = Apartment;
        let lamp = acquire(path, permit)?;
        state(&lamp)?.check(pair)?;
        let kind = match pair {
            LUMINA => LampArrayKind::Speaker,
            BARRACUDA => LampArrayKind::Headset,
            (0x0b05, 0x1a92 | 0x1a94) => LampArrayKind::Mouse,
            (0x0b05, _) => LampArrayKind::Keyboard,
            _ => return Err(CHANGED),
        };
        if lamp.LampArrayKind().map_err(|_| CHANGED)? != kind {
            return Err(CHANGED);
        }
        let count = lamp.LampCount().map_err(|_| UNAVAILABLE)?;
        if !(1..=512).contains(&count) {
            return Err(UNAVAILABLE);
        }
        // Leave fixed indicator lights alone. Do not ask for keyboard input,
        // key codes or a user's key mapping.
        let mut indices = Vec::new();
        for index in 0..count {
            let info = lamp.GetLampInfo(index).map_err(|_| CHANGED)?;
            if info.RedLevelCount().map_err(|_| CHANGED)? > 1
                && info.GreenLevelCount().map_err(|_| CHANGED)? > 1
                && info.BlueLevelCount().map_err(|_| CHANGED)? > 1
            {
                indices.push(index);
            }
        }
        if !supported_lamps(pair, count, indices.len()) {
            return Err(UNAVAILABLE);
        }
        let colors = vec![
            Color {
                A: 255,
                R: r,
                G: g,
                B: b
            };
            indices.len()
        ];
        permit.check()?;
        verify()?;
        state(&lamp)?.check(pair)?;
        permit.check()?;
        if !target.same_arrival() {
            return Err(CHANGED);
        }
        permit.check()?;
        lamp.SetColorsForIndices(&colors, &indices)
            .map_err(|_| DENIED)?;
        // Keep only this foreground lease. No background registration,
        // priority change or re-acquisition when focus returns.
        loop {
            verify()?;
            if !target.same_arrival() {
                return Err(CHANGED);
            }
            permit.emit(Status::Foreground, vec![])?;
            for _ in 0..5 {
                std::thread::park_timeout(Duration::from_millis(150));
                permit.check()?;
                state(&lamp)?.check(pair)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_requires_the_standard_lighting_interface_and_never_targets_audio() {
        assert!(collection(LUMINA, 0x59, 1, 5));
        for other in [0, 1, 2, 3, 4, 6, -1] {
            assert!(!collection(LUMINA, 0x59, 1, other));
        }
        assert!(!collection(LUMINA, 0xff00, 0x55aa, 4));
        assert!(!collection((0x18b5, 0x0071), 0x59, 1, 5));
        assert!(!collection((0x0b05, 0x1b04), 1, 6, 0));
    }

    #[test]
    fn headset_uses_six_rgb_lamps_on_interface_three_only() {
        assert!(collection(BARRACUDA, 0x59, 1, 3));
        for other in [-1, 0, 1, 2, 4] {
            assert!(!collection(BARRACUDA, 0x59, 1, other));
        }
        assert!(!collection(BARRACUDA, 0x0c, 1, 3));
        assert!(supported_lamps(BARRACUDA, 6, 6));
        for (total, rgb) in [(0, 0), (1, 1), (5, 5), (6, 5), (7, 6), (7, 7)] {
            assert!(!supported_lamps(BARRACUDA, total, rgb));
        }
        assert!(!supported_lamps(LUMINA, 2, 1));
        assert!(supported_lamps(LUMINA, 1, 1));
    }

    #[test]
    fn only_the_same_physical_collection_may_be_selected() {
        let first =
            r"\\?\hid#vid_0b05&pid_1b7e&mi_04&col01#opaque#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let second = first.to_uppercase().replace("4D1E55B2", "12345678");
        assert!(same_interface(first, &second));
        for other in [
            "unrelated".to_owned(),
            first.replace("opaque", "other"),
            first.replace("col01", "col02"),
            first.replace("mi_04", "mi_00"),
            first.replace("hid", "swd"),
            first.replace("030}", "0000}"),
        ] {
            assert!(!same_interface(first, &other));
        }
    }

    #[test]
    fn no_background_or_disabled_windows_commands() {
        let pair = (0x0b05, 0x1b04);
        let yes = State {
            pair,
            connected: true,
            available: true,
            enabled: true,
            foreground: true,
        };
        assert_eq!(yes.check(pair), Ok(()));
        assert_eq!(
            State {
                enabled: false,
                ..yes
            }
            .check(pair),
            Err(DENIED)
        );
        assert_eq!(
            State {
                available: false,
                ..yes
            }
            .check(pair),
            Err(DENIED)
        );
        assert_eq!(
            State {
                foreground: false,
                ..yes
            }
            .check(pair),
            Err(DENIED)
        );
        assert_eq!(
            State {
                connected: false,
                ..yes
            }
            .check(pair),
            Err(CHANGED)
        );
        assert_eq!(yes.check((0x0b05, 0x1b3f)), Err(CHANGED));
        for pid in [0x1ace, 0x3455, 0x1da2, 0x1a64] {
            assert!(model((0x0b05, pid)).is_none());
        }
        assert!(model((0x1234, 0x1b04)).is_none());
    }
}
