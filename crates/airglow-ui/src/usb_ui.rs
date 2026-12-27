//! Devices-only, explicit USB sessions. Drafts are local to the selected
//! endpoint and cannot become part of a preset, startup action or IPC scene.

use crate::{
    AirglowApp, Message, TempUnit, format_hex_rgb, parse_hex_rgb,
    theme::{self, DesignTokens},
    views::status_dot,
    views_palette::watch_text_input,
};
use airglow_core::{
    engine::EngineCommand,
    lighting_usb::{Action as Command, Capability, Controller, Key, Light, Reading, Status},
};
use iced::{
    Alignment, Element, Font, Length, Task,
    widget::{Space, button, checkbox, column, row, text, text_input},
};

#[derive(Debug, Clone)]
pub enum Action {
    Open(Key),
    Charge(Key),
    Count(Key, usize, u8),
    Hex(Key, usize, String),
    ConfirmOwner(Key, bool),
    Start(Key),
    Switch(Key, bool),
    Stop(Key),
    Close,
}

fn message(action: Action) -> Message {
    Message::Usb(action)
}

#[derive(Debug)]
pub(crate) struct Draft {
    key: Key,
    ports: Vec<(u8, String)>,
    confirmed: bool,
}

impl Draft {
    fn new(device: &Controller, color: [u8; 3]) -> Self {
        Self {
            key: device.key,
            ports: vec![
                (
                    u8::from(matches!(
                        device.capability,
                        Capability::WindowsLighting | Capability::Chroma
                    )),
                    format_hex_rgb(color)
                );
                usize::from(device.capability.ports())
            ],
            confirmed: false,
        }
    }

    fn validate(&self, kind: Capability) -> Result<Vec<Light>, &'static str> {
        Self::selected(&self.ports, kind)
    }

    fn selected(ports: &[(u8, String)], kind: Capability) -> Result<Vec<Light>, &'static str> {
        let mut selected = vec![];
        let mut total = 0u16;
        if ports.len() != usize::from(kind.ports()) {
            return Err("The number of ports changed. Reopen this device.");
        }
        for (port, (count, hex)) in ports.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            if *count > kind.max_per_port() {
                return Err("Choose a supported fan count.");
            }
            let rgb = parse_hex_rgb(hex)
                .filter(|_| {
                    hex.trim()
                        .trim_start_matches('#')
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit())
                })
                .ok_or("Enter an RGB colour such as #96C8FF.")?;
            total += u16::from(*count);
            selected.push(Light {
                port: port as u8,
                fans: *count,
                rgb,
            });
        }
        if selected.is_empty() {
            return Err("Select a connected port first.");
        }
        if total > u16::from(kind.max_total()) {
            return Err("Use at most six SWAFAN EX fans across the controller.");
        }
        Ok(selected)
    }

    fn request(&self, kind: Capability) -> Option<Command> {
        if !self.confirmed || kind == Capability::ProfileSwitch {
            return None;
        }
        if matches!(kind, Capability::Query | Capability::MouseCharge) {
            return Some(Command::Read(self.key));
        }
        Some(Command::Apply(self.key, self.validate(kind).ok()?))
    }
}

fn available(device: &Controller) -> bool {
    (matches!(
        device.status,
        Status::Available
            | Status::Stopped
            | Status::Sent
            | Status::Switched(_)
            | Status::Failed(_)
    ) || (device.capability == Capability::Chroma && device.status == Status::BatterySample))
        && (device.charge_ready || device.capability.controls_lighting())
        && !matches!(
            device.capability,
            Capability::Identify
                | Capability::Bridge
                | Capability::Kernel
                | Capability::LocalMonitor
        )
}

pub(crate) fn refresh(app: &mut AirglowApp) {
    if app.usb_draft.as_ref().is_some_and(|draft| {
        !app.snapshot
            .usb_controllers
            .iter()
            .any(|d| d.key == draft.key && available(d))
    }) {
        app.usb_draft = None;
    }
}

pub(crate) fn update(app: &mut AirglowApp, action: Action) -> Task<Message> {
    if app.engine_dead
        || crate::launch_flags().preview
        || app.tab != crate::Tab::Devices
        || airglow_core::engine::hardware_output_disabled()
    {
        app.usb_draft = None;
        return Task::none();
    }
    let devices = &app.snapshot.usb_controllers;
    let request = match action {
        Action::Close => {
            app.usb_draft = None;
            None
        }
        Action::Charge(key) => devices
            .iter()
            .find(|d| {
                d.key == key
                    && d.capability == Capability::Chroma
                    && d.has_charge()
                    && !d.checking_owner
                    && d.charge_ready
                    && available(d)
            })
            .map(|_| Command::Read(key)),
        Action::Open(key) => {
            let Some(d) = devices.iter().find(|d| d.key == key && available(d)) else {
                return Task::none();
            };
            if matches!(
                d.capability,
                Capability::Passive
                    | Capability::CachedBattery
                    | Capability::Battery
                    | Capability::Headset
                    | Capability::FanSnapshot
            ) {
                Some(Command::Read(key))
            } else {
                app.usb_draft = Some(Draft::new(d, app.snapshot.effective_scene.params.color));
                None
            }
        }
        Action::Count(key, i, count) => {
            if let Some(d) = devices.iter().find(|d| d.key == key && available(d))
                && count <= d.capability.max_per_port()
                && let Some(draft) = app.usb_draft.as_mut().filter(|v| v.key == key)
                && let Some(port) = draft.ports.get_mut(i)
            {
                port.0 = count;
                draft.confirmed = false;
            }
            None
        }
        Action::Hex(key, i, value) => {
            if let Some(draft) = app.usb_draft.as_mut().filter(|v| v.key == key)
                && let Some(port) = draft.ports.get_mut(i)
            {
                port.1 = value.chars().take(16).collect();
                draft.confirmed = false;
            }
            None
        }
        Action::ConfirmOwner(key, value) => {
            if let Some(draft) = app.usb_draft.as_mut().filter(|v| v.key == key) {
                draft.confirmed = value;
            }
            None
        }
        Action::Switch(key, on) => devices
            .iter()
            .find(|d| {
                d.key == key
                    && d.capability == Capability::ProfileSwitch
                    && !d.checking_owner
                    && available(d)
            })
            .filter(|_| {
                app.usb_draft
                    .as_ref()
                    .is_some_and(|v| v.key == key && v.confirmed)
            })
            .map(|_| Command::Switch(key, on)),
        Action::Start(key) => devices
            .iter()
            .find(|d| d.key == key && !d.checking_owner && available(d))
            .and_then(|d| {
                app.usb_draft
                    .as_ref()
                    .filter(|v| v.key == key)?
                    .request(d.capability)
            }),
        Action::Stop(key) => Some(Command::Stop(key)),
    };
    if let Some(command) = request
        && app.send_engine(EngineCommand::UsbController(command))
    {
        app.usb_draft = None;
    }
    Task::none()
}

fn prompt(kind: Capability) -> &'static str {
    match kind {
        Capability::Chroma => "Set one static colour through a running OpenRazer session.",
        Capability::WindowsLighting => "Use Windows Dynamic Lighting while Airglow is in front.",
        Capability::RivalZones => "Set individual strip colours on the wired mouse.",
        Capability::MouseCharge => "Request one battery reading.",
        Capability::FanSnapshot => {
            "Read cached speeds from your running Lian Li Linux 1.4.1 session."
        }
        Capability::ProfileSwitch => "Switch the saved lighting pattern on or off.",
        Capability::Passive => "Listen for sensor reports without sending commands.",
        Capability::Query => "Request live readings without changing fan speeds.",
        Capability::Kernel => "Readings from Linux hardware monitoring.",
        Capability::LocalMonitor => "Readings from LibreHardwareMonitor on this PC.",
        Capability::Identify => "Identified only. No controls are available.",
        Capability::Bridge => "Waiting for a compatible OpenRGB controller.",
        Capability::CachedBattery => {
            "Listen up to four seconds for a cached Eruption battery update."
        }
        Capability::Battery => "Read the charge once from a running OpenRazer session.",
        Capability::Headset => {
            "Check the microphone position and available battery reading through Linux."
        }
        Capability::NzxtHeaders => {
            "Fixed colour on four NZXT headers. Standard ARGB stays untouched."
        }
        Capability::SlFans => "Fixed colour on UNI FAN SL Redragon chains.",
        Capability::SwafanEx => "Direct colour for SWAFAN EX fans only.",
    }
}

fn status(d: &Controller) -> &'static str {
    match d.status {
        Status::Available => prompt(d.capability),
        Status::Blocked(reason) | Status::Failed(reason) => reason,
        Status::Connecting => "Checking the selected device…",
        Status::Monitoring
            if matches!(d.capability, Capability::Kernel | Capability::LocalMonitor) =>
        {
            prompt(d.capability)
        }
        Status::Monitoring if d.readings.is_empty() => {
            "Listening. No connected probes reported a value."
        }
        Status::Monitoring => "Monitoring only. Fan settings stay unchanged.",
        Status::Foreground => {
            "Windows is showing this colour. Switching to another app ends the session."
        }
        Status::KeepingColor => {
            "Refreshing every two seconds. Stop ends the refresh. Lights may keep their last colour."
        }
        Status::Sent if d.capability == Capability::Chroma => {
            "OpenRazer accepted the colour. It may keep this effect after you exit."
        }
        Status::Sent if d.capability == Capability::RivalZones => {
            "The mouse acknowledged the selected zones. Nothing was saved to flash."
        }
        Status::Sent => "Colour sent. Check the lights on the selected ports.",
        Status::Stopped if d.capability == Capability::ProfileSwitch => {
            "The saved switch may already have changed. Check Personal on the Katana."
        }
        Status::Stopped if d.capability.ports() == 0 => "Monitoring stopped.",
        Status::Stopped => "Session stopped. The controller may keep its last colour.",
        Status::CachedBatterySample => {
            "Cached Eruption reading. The device may have reported this earlier."
        }
        Status::BatterySample if d.capability == Capability::MouseCharge => {
            "Last reported charge. A wireless receiver can retain an earlier reading."
        }
        Status::BatterySample => "Last OpenRazer reading. Refresh available after one minute.",
        Status::FanSample => {
            "Recent speeds from Lian Li Linux. This snapshot expires in five seconds."
        }
        Status::Switched(true) => "The Katana acknowledged lights on for the Personal profile.",
        Status::Switched(false) => "The Katana acknowledged lights off for the Personal profile.",
        Status::HeadsetSample => {
            "Last headset reading. The mic position does not tell you if it is muted."
        }
    }
}

fn value(reading: &Reading, unit: TempUnit) -> String {
    let v = reading.value;
    let value = match reading.unit {
        "°C" => unit.format_temp(v),
        "rpm" => format!("{v:.0} rpm"),
        "up" => {
            if v == 1.0 {
                "raised".into()
            } else {
                "lowered".into()
            }
        }
        "%" => format!("{v:.1}%"),
        other => format!("{v:.1} {other}"),
    };
    format!("{}  {value}", reading.label)
}

pub(crate) fn view<'a>(
    app: &'a AirglowApp,
    device: &'a Controller,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    let key = device.key;
    let kind = device.capability;
    let draft = app
        .usb_draft
        .as_ref()
        .filter(|v| v.key == key && available(device));
    let hint = if matches!(device.status, Status::Blocked(_) | Status::Failed(_)) {
        t.p.warm
    } else {
        t.p.ink_2
    };
    let mut heading = row![
        column![
            text(device.name)
                .font(theme::ui_semibold(t.design))
                .size(13.5),
            text(device.id())
                .font(theme::mono_font())
                .size(11.5)
                .color(theme::rgb(t.p.ink_2)),
        ]
        .width(Length::Fill)
        .spacing(3)
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let button_action = if device.status.active()
        && !matches!(kind, Capability::Kernel | Capability::LocalMonitor)
    {
        Some(("Stop", Action::Stop(key)))
    } else if draft.is_some() {
        Some(("Cancel", Action::Close))
    } else if available(device) {
        let caption = match kind {
            Capability::Passive => "Monitor",
            Capability::Battery | Capability::MouseCharge => "Read charge",
            Capability::CachedBattery => "Listen",
            Capability::Headset => "Read status",
            Capability::ProfileSwitch => "Lighting switch",
            Capability::FanSnapshot => "Read speeds",
            Capability::Query => "Readings",
            _ => "Set colour",
        };
        Some((caption, Action::Open(key)))
    } else {
        None
    };
    if kind == Capability::Chroma
        && device.has_charge()
        && device.charge_ready
        && draft.is_none()
        && available(device)
    {
        heading = heading.push(
            button(
                text("Read charge")
                    .size(12)
                    .font(theme::ui_semibold(t.design)),
            )
            .padding([6, 10])
            .class(theme::btn_secondary_cls(false))
            .on_press_maybe((!device.checking_owner).then(|| message(Action::Charge(key)))),
        );
    }
    if let Some((caption, action)) = button_action {
        heading = heading.push(
            button(text(caption).size(12).font(theme::ui_semibold(t.design)))
                .padding([6, 10])
                .class(theme::btn_secondary_cls(false))
                .on_press(message(action)),
        );
    }
    let mut body = column![
        heading,
        text(
            if device.usb == (0x1532, 0x0096) && device.status == Status::Available {
                "Set the scroll wheel colour only, through OpenRazer."
            } else {
                status(device)
            }
        )
        .size(12.5)
        .font(font)
        .color(theme::rgb(hint)),
    ]
    .spacing(6);
    if kind == Capability::Bridge
        && let Some(profile) = airglow_core::lighting_usb::bridge_product(device.usb)
    {
        body = body.push(
            text(profile.requirement)
                .size(12.5)
                .font(font)
                .color(theme::rgb(t.p.ink_2)),
        );
        if cfg!(target_os = "linux") {
            body=body.push(text(format!("For optional USB access, run airglow --usb-setup {} in a terminal to see the steps.",device.id()))
                .size(12.5).font(font).color(theme::rgb(t.p.ink_2)));
        }
        if device.usb.0 == 0x046d {
            body=body.push(text("OpenRGB can change idle timers or lighting on wake. Check your settings before enabling its driver.")
                .size(12.5).font(font).color(theme::rgb(t.p.ink_2)));
        }
    }
    if !device.readings.is_empty() {
        let mut readings = row![].spacing(18);
        for reading in device.readings.iter() {
            let item = value(reading, app.snapshot.config.settings.temp_unit);
            readings = readings.push(
                text(item)
                    .size(13)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.data_primary)),
            );
        }
        body = body.push(readings.wrap().vertical_spacing(5));
    }
    let Some(draft) = draft else {
        return body.into();
    };
    let warning = match kind {
        Capability::ProfileSwitch => {
            "Select Personal on your Katana first. The switch can stay set after exit. Airglow leaves your colours and audio settings untouched."
        }
        Capability::Query if device.usb == (0x264a, 0x2329) => {
            "Only the Toughpower i1650W is supported. Read the model, temperature and fan speed. Leave other cooling software running if needed."
        }
        Capability::MouseCharge => {
            "Keep the mouse awake. The receiver can return an earlier reading. Wait one minute between requests."
        }
        Capability::Chroma => {
            "Leave effect sync off in OpenRazer. This change can stay on the device and in OpenRazer after Airglow closes."
        }
        Capability::WindowsLighting if device.usb == (0x1532, 0x0574) => {
            "Both earcups mirror the six lights. Windows sets one colour until Airglow loses focus. Audio and microphone settings stay unchanged."
        }
        Capability::WindowsLighting if device.usb == (0x18b5, 0x0070) => {
            "First select Dynamic Lighting on the Lumina. The speakers share one Windows colour. Switching apps ends the session."
        }
        Capability::WindowsLighting => {
            "Windows must allow foreground lighting control. Switching apps ends the session. Your Windows settings stay unchanged."
        }
        Capability::RivalZones => {
            "Selected zones switch to a static colour until the mouse loses power. Brightness and onboard settings stay unchanged."
        }
        Capability::NzxtHeaders => {
            "Requires firmware 1.1.0 and four NZXT headers. A colour can stay set after exit."
        }
        Capability::SlFans => {
            "Enter the connected fan counts. This hub applies settings together, so pending changes on other ports can take effect. Bright colours are limited. The colour may stay after exit."
        }
        Capability::SwafanEx => {
            "Choose up to three fans per port and six in total. Unselected ports can return to their own lighting."
        }
        _ => {
            "This requests fresh sensor reports every two seconds. Leave other cooling software running if it is needed."
        }
    };
    body = body.push(
        text(warning)
            .font(font)
            .size(12.5)
            .color(theme::rgb(t.p.ink_2)),
    );
    for (i, (count, hex)) in draft.ports.iter().enumerate() {
        let mut line = row![].spacing(6).align_y(Alignment::Center);
        if matches!(kind, Capability::WindowsLighting | Capability::Chroma) {
            line = line.push(
                text(if device.usb == (0x1532, 0x0096) {
                    "Scroll wheel"
                } else {
                    "RGB lights"
                })
                .font(font)
                .size(12.5),
            );
        } else if matches!(kind, Capability::NzxtHeaders | Capability::RivalZones) {
            let zone = if kind == Capability::RivalZones {
                ["Top", "Middle", "Bottom"][i].to_owned()
            } else {
                format!("NZXT RGB {}", i + 1)
            };
            line = line.push(
                checkbox(*count == 1)
                    .label(zone)
                    .text_size(13)
                    .style(theme::checkbox_style(t))
                    .on_toggle(move |on| message(Action::Count(key, i, u8::from(on)))),
            );
        } else {
            line = line
                .push(text(format!("Port {}", i + 1)).font(font).size(12.5))
                .push(
                    button(text("−").font(font).size(13))
                        .padding([4, 8])
                        .class(theme::btn_secondary_cls(false))
                        .on_press_maybe(
                            count
                                .checked_sub(1)
                                .map(|n| message(Action::Count(key, i, n))),
                        ),
                )
                .push(text(format!("{count}")).font(theme::mono_font()).size(13))
                .push(
                    button(text("+").font(font).size(13))
                        .padding([4, 8])
                        .class(theme::btn_secondary_cls(false))
                        .on_press_maybe(
                            (*count < kind.max_per_port())
                                .then(|| message(Action::Count(key, i, count + 1))),
                        ),
                );
        }
        line = line.push(Space::new().width(Length::Fill));
        if *count > 0 {
            if let Some([r, g, b]) = parse_hex_rgb(hex) {
                line = line.push(status_dot(u32::from_be_bytes([0, r, g, b]), 13.0));
            }
            line = line.push(watch_text_input(
                text_input("#RRGGBB", hex)
                    .size(13)
                    .font(theme::mono_font())
                    .width(Length::Fixed(96.))
                    .padding([6, 8])
                    .style(theme::text_input_style(t))
                    .on_input(move |s| message(Action::Hex(key, i, s))),
            ));
        } else {
            line = line.push(
                text("Skip")
                    .size(12)
                    .font(font)
                    .color(theme::rgb(t.p.ink_2)),
            );
        }
        body = body.push(line);
    }
    if kind.ports() > 0
        && let Err(reason) = draft.validate(kind)
    {
        body = body.push(
            text(reason)
                .size(12)
                .font(font)
                .color(theme::rgb(t.p.ink_2)),
        );
    }
    let label = if kind == Capability::Chroma {
        "OpenRazer effect sync is off and I want to save this colour."
    } else if kind == Capability::ProfileSwitch {
        "I want to change the saved Personal profile. No other app controls the lights."
    } else if kind == Capability::SlFans {
        "This is the SL Redragon hub and Airglow has sole control."
    } else if kind == Capability::SwafanEx {
        "I use SWAFAN EX and Airglow has sole control of this box."
    } else {
        "No other app is using this controller."
    };
    if device.checking_owner {
        body = body.push(
            text("Checking for another lighting controller…")
                .size(12)
                .font(font)
                .color(theme::rgb(t.p.ink_2)),
        );
    }
    body = body.push(
        checkbox(draft.confirmed)
            .label(label)
            .text_size(12.5)
            .style(theme::checkbox_style(t))
            .on_toggle(move |v| message(Action::ConfirmOwner(key, v))),
    );
    if kind == Capability::ProfileSwitch {
        let switch = |caption: &'static str, on| {
            button(text(caption).size(13).font(theme::ui_semibold(t.design)))
                .padding([8, 14])
                .class(theme::btn_secondary_cls(false))
                .on_press_maybe(
                    (draft.confirmed && !device.checking_owner)
                        .then(|| message(Action::Switch(key, on))),
                )
        };
        return body
            .push(
                row![switch("Lights on", true), switch("Lights off", false)]
                    .spacing(8)
                    .wrap(),
            )
            .into();
    }
    body.push(
        button(
            text(match kind {
                Capability::Query => "Start monitoring",
                Capability::MouseCharge => "Read once",
                _ => "Apply colour",
            })
            .size(13)
            .font(theme::ui_semibold(t.design)),
        )
        .padding([8, 14])
        .style(theme::btn_primary(t))
        .on_press_maybe(
            draft
                .request(kind)
                .filter(|_| !device.checking_owner)
                .map(|_| message(Action::Start(key))),
        ),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_selected_ports_and_complete_colours_enter_a_request() {
        let mut ports = vec![(0, String::new()); 5];
        let kind = Capability::SwafanEx;
        assert!(Draft::selected(&ports, kind).is_err());
        ports[3] = (3, "#bCD".into());
        assert_eq!(
            Draft::selected(&ports, kind).unwrap(),
            vec![Light {
                port: 3,
                fans: 3,
                rgb: [187, 204, 221]
            }]
        );
        ports[1] = (3, "#010203".into());
        assert_eq!(
            Draft::selected(&ports, kind).unwrap()[0],
            Light {
                port: 1,
                fans: 3,
                rgb: [1, 2, 3]
            }
        );
        ports[2] = (1, "#135".into());
        assert!(Draft::selected(&ports, kind).is_err());
        ports[3].0 = 0;
        ports[1].0 = 4;
        assert!(Draft::selected(&ports, kind).is_err());
        for malformed in [
            "", "#a", "#12", "ö1", "32323", "1324357", "#+10203", "#gg0000", "##123",
        ] {
            ports[1] = (1, malformed.into());
            assert!(Draft::selected(&ports, kind).is_err());
        }
    }

    #[test]
    fn chain_and_zone_limits_are_distinct() {
        for kind in [
            Capability::NzxtHeaders,
            Capability::SlFans,
            Capability::WindowsLighting,
            Capability::RivalZones,
            Capability::Chroma,
        ] {
            let mut ports =
                vec![(kind.max_per_port(), "#ffffff".to_owned()); kind.ports() as usize];
            assert_eq!(Draft::selected(&ports, kind).unwrap().len(), ports.len());
            ports[0].0 += 1;
            assert!(Draft::selected(&ports, kind).is_err());
            ports.remove(0);
            assert!(Draft::selected(&ports, kind).is_err());
        }
    }

    #[test]
    fn sensors_keep_their_units_and_mic_position_is_not_a_mute_claim() {
        let format = |unit: &'static str, number: f32| {
            value(
                &Reading {
                    label: "Channel",
                    unit,
                    value: number,
                },
                TempUnit::C,
            )
        };
        assert_eq!(format("rpm", 1050.), "Channel  1050 rpm");
        assert_eq!(format("up", 1.), "Channel  raised");
        assert_eq!(format("up", 0.), "Channel  lowered");
        assert_eq!(format("%", 81.), "Channel  81.0%");
        assert_eq!(format("L/h", 116.25), "Channel  116.2 L/h");
    }
}
