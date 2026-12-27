//! An Overview page for first launch and the reusable connection check.
//! Choices only change the instructions or navigate. Device writes, installation
//! and zone replacement stay behind the existing actions on their own pages.

use airglow_core::devices::DiscoveredDevice;
use airglow_core::engine::EngineSnapshot;
use airglow_core::lighting_setup::Inventory;
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Font, Length, Padding};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::theme::{self, DesignTokens};
use crate::views::quantity;
use crate::{AirglowApp, Message, SettingsSection, Tab, views};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupGoal {
    Lighting,
    Cooling,
    Sensors,
}

impl SetupGoal {
    pub fn cycle(self, forward: bool) -> Self {
        use SetupGoal::*;
        match (self, forward) {
            (Lighting, true) | (Sensors, false) => Cooling,
            (Cooling, true) | (Lighting, false) => Sensors,
            (Sensors, true) | (Cooling, false) => Lighting,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Usb {
    online: usize,
    busy: usize,
    rgb: usize,
    fan_ports: usize,
}

fn usb_summary(devices: &[DiscoveredDevice]) -> Usb {
    let mut usb = Usb::default();
    for device in devices {
        if device.online {
            usb.online += 1;
            usb.rgb += usize::from(device.rgb_channels);
            usb.fan_ports += usize::from(device.fan_ports);
        } else {
            usb.busy += 1;
        }
    }
    usb
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SensorSource {
    Live,
    Native,
    Partial,
    NativeOffline,
    Cached,
    Simulated,
    Windows,
}

fn sensor_source(s: &airglow_core::sensors::SensorSnapshot, demo: bool) -> SensorSource {
    if s.is_cached_fallback {
        SensorSource::Cached
    } else if s.has_live_sensors() && s.thermal_incomplete() {
        SensorSource::Partial
    } else if s.lhm_connected {
        SensorSource::Live
    } else if s.has_native_sensors() {
        SensorSource::Native
    } else if s.native.is_some() {
        SensorSource::NativeOffline
    } else if demo && s.online {
        SensorSource::Simulated
    } else {
        SensorSource::Windows
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelSetup {
    Managed,
    External,
}

impl ChannelSetup {
    fn first(inventory: &Inventory) -> Option<Self> {
        // Follow the channel editor's first eligible output. A remote
        // controller can require external editing even on a managed bridge.
        let channel = crate::channel_ui::preferred(inventory).filter(|ch| ch.needs_setup())?;
        Some(if channel.adjustable {
            Self::Managed
        } else {
            Self::External
        })
    }

    fn instructions(self) -> Step {
        let destination = Destination::Channels(self);
        match self {
            Self::Managed => Step(
                "Set up the connected lights",
                "An output has no LED count. If lights are attached, choose the parts or enter a count, then review the wiring before applying.",
                destination,
            ),
            Self::External => Step(
                "Set the LED count in OpenRGB",
                "Check which output is empty. If lights are attached, set its length on the computer running OpenRGB, save and select Rescan here.",
                destination,
            ),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Connections {
    usb: Usb,
    rgb: bool,
    sample: bool,
    zones: usize,
    sensors: SensorSource,
    fan_temp: bool,
    fan_channels: usize,
    sdk_enabled: bool,
    sdk_online: bool,
    sdk_devices: u32,
    setup_output: Option<ChannelSetup>,
}

impl Connections {
    fn read(app: &AirglowApp) -> Self {
        let s = &app.snapshot;
        let settings = &s.config.settings;
        let sdk_online = settings.openrgb_enabled && s.openrgb.connected;
        Self {
            usb: usb_summary(&s.hid_devices),
            rgb: views::has_rgb_controller(app),
            sample: s.using_sample_zones,
            zones: s.frames.iter().filter(|f| f.enabled).count(),
            sensors: sensor_source(&s.sensors, settings.demo_mode),
            fan_temp: s.fan_temp.is_some(),
            fan_channels: s.lhm_channels.iter().filter(|c| !c.is_pump).count(),
            sdk_enabled: settings.openrgb_enabled,
            sdk_online,
            sdk_devices: s.openrgb.controller_count,
            setup_output: if sdk_online
                && !s.openrgb.starting
                && !app.engine_dead
                && !crate::launch_flags().preview
            {
                ChannelSetup::first(&s.led_setup)
            } else {
                None
            },
        }
    }

    fn next_step(&self, goal: SetupGoal) -> Step {
        use Destination::*;
        use SetupGoal::*;
        if goal == Lighting
            && let Some(setup) = self.setup_output
        {
            if !self.rgb || self.sample || self.zones == 0 {
                return setup.instructions();
            }
            return Step(
                "Choose your first effect",
                match setup {
                    ChannelSetup::Managed => {
                        "Choose an effect for your connected lights. If another output is wired, set up its LEDs here."
                    }
                    ChannelSetup::External => {
                        "Choose an effect for your connected lights. If another output is wired, set its count in OpenRGB and rescan here."
                    }
                },
                Lights,
            );
        }
        match goal {
            Lighting if self.rgb && (self.sample || self.zones == 0) => Step(
                "Match the preview to your PC",
                "A lighting controller is connected. Check your zones in Devices. Use Rediscover zones there if the layout is still a sample.",
                Devices,
            ),
            Lighting if self.rgb => Step(
                "Choose your first effect",
                "Select the whole rig or a single zone in Lighting. Changes appear on connected lights as you edit.",
                Lights,
            ),
            Lighting if self.usb.busy > 0 => Step(
                "Check the USB connection",
                if cfg!(target_os = "linux") {
                    "Close other lighting apps, reconnect the controller and select Rescan. If access is still blocked, sign out and back in."
                } else {
                    "Airglow found a controller it could not open. Check which app is using it, then rescan in Devices."
                },
                Devices,
            ),
            Lighting if self.sdk_online && self.sdk_devices == 0 && self.sample => Step(
                "Try lighting on the sample PC",
                "Choose an effect and see how it looks on screen. When you connect a supported light, select Rescan to find it.",
                Preview,
            ),
            Lighting if self.sdk_online && self.sdk_devices == 0 => Step(
                "Reconnect your lights",
                "OpenRGB is running. Reconnect a supported light, then select Rescan to check your saved zones.",
                Devices,
            ),
            Lighting if self.sdk_online => Step(
                "Check your lighting zones",
                "OpenRGB found devices, but none currently report lights. Check Devices for available zones and close any other app controlling them.",
                Devices,
            ),
            Lighting if !self.sdk_enabled => Step(
                "Connect your lighting",
                "Supported USB controllers work directly. For other lights, turn on OpenRGB in Sensors and devices.",
                Setup,
            ),
            Lighting => Step(
                "Try an effect on screen",
                if cfg!(target_os = "linux") {
                    "Try the sample PC while Airglow checks your devices. The included OpenRGB bridge starts automatically."
                } else {
                    "The full installer includes OpenRGB. Preview the sample PC while Airglow checks for lights, or select Rescan after connecting a device."
                },
                Preview,
            ),
            Cooling | Sensors if self.sensors == SensorSource::Cached => Step(
                "Waiting for fresh readings",
                "Airglow is reconnecting to LibreHardwareMonitor. The last readings are still visible. Check the connection before tuning fans.",
                Setup,
            ),
            Cooling | Sensors if self.sensors == SensorSource::NativeOffline => Step(
                "Check available Linux sensors",
                "Airglow checks Linux automatically. This system currently exposes no hardware readings. Processor and memory usage are available on Overview.",
                Devices,
            ),
            Cooling | Sensors if self.sensors == SensorSource::Partial => Step(
                "Check missing temperatures",
                "A sensor stopped reporting. Devices shows the readings still available. Airglow checks for the missing sensor on each poll.",
                Devices,
            ),
            Sensors if self.sensors == SensorSource::Native => Step(
                "Pin your Linux readings",
                "Open Devices to view the readings Linux provides. Pin individual sensors to Overview to follow them over time.",
                Devices,
            ),
            Cooling if self.sensors == SensorSource::Native && self.usb.fan_ports == 0 => Step(
                "Review fan speeds",
                "Linux fan and pump speeds are read-only. You can preview curves in Fans. A supported USB fan controller is needed to change speeds.",
                Fans,
            ),
            Cooling | Sensors if !matches!(self.sensors, SensorSource::Live | SensorSource::Native) => Step(
                "Connect hardware sensors",
                if cfg!(target_os = "linux") {
                    "Airglow reads local Linux sensors automatically when the server address is empty. Check the address if you use a remote LibreHardwareMonitor server."
                } else {
                    "The full installer sets up temperature and fan readings. Check the connection in Settings if the readings stay offline."
                },
                Setup,
            ),
            Cooling if !self.fan_temp => Step(
                "Check your temperature source",
                "Sensors are connected, but the selected temperature is unavailable. Choose a source with a reading before editing the curve.",
                Fans,
            ),
            Cooling if self.fan_channels == 0 && self.usb.fan_ports == 0 => Step(
                "Check for fan controls",
                "Temperatures are available. No USB fan ports or motherboard fan channels were found. Check what your controller exposes in Fans.",
                Fans,
            ),
            Cooling => Step(
                "Review your fan channels",
                "Check the temperature source and each channel before choosing a fan curve. Opening Fans leaves the current settings in place.",
                Fans,
            ),
            Sensors => Step(
                "Make Overview your own",
                "LibreHardwareMonitor is connected. Choose Customize on Overview to add the temperatures, loads and power readings you want to follow.",
                Overview,
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Preview,
    Lights,
    Devices,
    Channels(ChannelSetup),
    Setup,
    Fans,
    Overview,
}

impl Destination {
    fn action(self) -> (&'static str, Message) {
        match self {
            Self::Preview => ("Preview lighting", Message::SelectTab(Tab::Lighting)),
            Self::Lights => ("Open Lighting", Message::SelectTab(Tab::Lighting)),
            Self::Devices => ("Open Devices", Message::SelectTab(Tab::Devices)),
            Self::Channels(ChannelSetup::Managed) => ("Set up LEDs", Message::ShowChannelSetup),
            Self::Channels(ChannelSetup::External) => ("View channels", Message::ShowChannelSetup),
            Self::Setup => (
                "Connection settings",
                Message::JumpSettingsSection(SettingsSection::SensorsDevices),
            ),
            Self::Fans => ("Open Fans", Message::SelectTab(Tab::Fans)),
            Self::Overview => ("Open Overview", Message::SelectTab(Tab::Overview)),
        }
    }

    fn secondary(self, setup: Option<ChannelSetup>) -> Option<Destination> {
        match self {
            Self::Preview => Some(Self::Setup),
            Self::Lights => setup.map(Self::Channels),
            _ => None,
        }
    }
}

struct Step(&'static str, &'static str, Destination);

fn panel(t: DesignTokens) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(theme::card_surface_mid(t).into()),
        border: iced::Border::default().rounded(theme::panel_radius_for(t)),
        text_color: Some(theme::rgb(t.p.ink)),
        ..Default::default()
    }
}

fn action<'a>(
    t: DesignTokens,
    label: &'static str,
    msg: Message,
    primary: bool,
) -> Element<'a, Message> {
    let btn = button(text(label).size(13).font(theme::ui_semibold(t.design)))
        .padding([9, 15])
        .on_press(msg);
    if primary {
        btn.style(move |_, status| {
            let fill = match status {
                button::Status::Hovered => t.p.ink_2,
                button::Status::Pressed => t.p.ink_3,
                _ => t.p.ink,
            };
            button::Style {
                background: Some(theme::rgb(fill).into()),
                text_color: theme::rgb(t.p.ground),
                border: iced::Border::default().rounded(t.p.radius_ctl),
                ..Default::default()
            }
        })
        .into()
    } else {
        btn.class(theme::btn_secondary_cls(false)).into()
    }
}

fn goals<'a>(t: DesignTokens, goal: SetupGoal) -> Element<'a, Message> {
    let mut tabs = row![].spacing(3);
    for (item, label) in [
        (SetupGoal::Lighting, "Lighting"),
        (SetupGoal::Cooling, "Fans"),
        (SetupGoal::Sensors, "Sensors"),
    ] {
        let selected = item == goal;
        tabs = tabs.push(
            button(
                text(label)
                    .size(13)
                    .font(theme::ui_semibold(t.design))
                    .center()
                    .width(Length::Fill),
            )
            .padding([8, 4])
            .width(Length::FillPortion(1))
            .style(theme::segmented_pill_style(t, selected))
            .on_press(Message::ChooseSetupGoal(item)),
        );
    }
    container(tabs)
        .padding(3)
        .width(Length::Fill)
        .style(theme::segmented_track_style(t))
        .into()
}

fn instructions<'a>(
    t: DesignTokens,
    font: Font,
    goal: SetupGoal,
    step: Step,
    setup: Option<ChannelSetup>,
    tight: bool,
) -> Element<'a, Message> {
    let Step(heading, detail, destination) = step;
    let (label, msg) = destination.action();
    let mut actions = row![action(t, label, msg, true)].spacing(8);
    if let Some(other) = destination.secondary(setup) {
        let (label, msg) = other.action();
        let label = if other == Destination::Setup {
            "Check connections"
        } else {
            label
        };
        actions = actions.push(action(t, label, msg, false));
    }
    let content = column![
        text("Where do you want to start?")
            .font(theme::ui_semibold(t.design))
            .size(16),
        goals(t, goal),
        column![
            text(heading)
                .font(theme::ui_semibold(t.design))
                .size(if tight { 18 } else { 21 }),
            text(detail)
                .font(font)
                .size(14)
                .color(theme::rgb(t.p.ink_2))
                .line_height(1.42),
        ]
        .spacing(7),
        actions.wrap(),
    ]
    .spacing(if tight { 12 } else { 18 });
    container(content)
        .width(Length::Fill)
        .padding(if tight { 16 } else { 22 })
        .style(panel(t))
        .into()
}

fn preview<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    c: Connections,
    tight: bool,
) -> Element<'a, Message> {
    let rig = if c.sample {
        "Sample rig"
    } else if c.rgb {
        "Your rig"
    } else {
        "Saved layout"
    };
    let scene = &app.snapshot.effective_scene;
    let label = if scene.on {
        scene.effect.label()
    } else {
        "Lights off"
    };
    let mut header = row![
        text(rig).size(16).font(theme::ui_semibold(t.design)),
        Space::new().width(Length::Fill),
        text(format!(
            "{label}  ·  {} {}",
            c.zones,
            if c.zones == 1 { "zone" } else { "zones" }
        ))
        .font(font)
        .size(13)
        .color(theme::rgb(t.p.ink_2)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if c.zones > 0 && !app.engine_dead {
        header = header.push(
            button(text("PC layout").size(12.5).font(theme::ui_semibold(t.design)))
                .padding([5, 10])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::OpenPcLayout),
        );
    }
    let header = header.wrap().vertical_spacing(4);
    // The setup preview should never change the user's active lighting scope.
    let stage = container(views::overview_stage(app, t).map(|_| Message::Noop))
        .width(Length::Fill)
        .height(Length::Fill);
    container(column![header, stage].spacing(12))
        .padding(if tight { 14 } else { 18 })
        .width(Length::Fill)
        .height(Length::Fill)
        .style(panel(t))
        .into()
}

struct Check {
    icon: UiIcon,
    name: &'static str,
    state: String,
    detail: String,
    live: bool,
    destination: Destination,
}

fn checks(c: Connections, snapshot: &EngineSnapshot) -> [Check; 3] {
    let (usb, usb_hint) = if c.usb.online > 0 {
        let mut detail = format!(
            "{} and {}",
            quantity(c.usb.rgb, "RGB channel", "RGB channels"),
            quantity(c.usb.fan_ports, "fan port", "fan ports")
        );
        if c.usb.busy > 0 {
            detail.push_str(&format!(" · {} unavailable", c.usb.busy));
        }
        (format!("{} connected", c.usb.online), detail)
    } else if c.usb.busy > 0 {
        (
            "Unavailable".into(),
            "Another app may be using the controller.".into(),
        )
    } else {
        (
            "None detected".into(),
            "Supported NZXT and ASUS Aura controllers connect directly.".into(),
        )
    };
    let (sdk, sdk_hint) = if !c.sdk_enabled {
        (
            "Off".into(),
            "Enable the SDK connection to use OpenRGB devices.".into(),
        )
    } else if snapshot.openrgb.starting {
        (
            "Starting".into(),
            "Airglow is checking for compatible lights. This can take a few seconds.".into(),
        )
    } else if !c.sdk_online {
        (
            "Offline".into(),
            "For compatible keyboards, RAM, graphics cards and other lights.".into(),
        )
    } else if c.sdk_devices == 0 {
        (
            "No devices".into(),
            "OpenRGB is running. Connect a supported light and select Rescan.".into(),
        )
    } else {
        (
            quantity(c.sdk_devices as usize, "device", "devices"),
            "OpenRGB is connected. Check individual zones in Devices.".into(),
        )
    };
    let (sensors, sensor_hint) = match c.sensors {
        SensorSource::Live => (
            "Connected",
            format!(
                "LibreHardwareMonitor reports {}.",
                quantity(snapshot.sensors.readings.len(), "reading", "readings")
            ),
        ),
        SensorSource::Native => (
            "Linux",
            format!("Linux reports {}. Fan speeds are read-only.",
                quantity(snapshot.sensors.readings.len(), "reading", "readings")),
        ),
        SensorSource::Partial => (
            "Partial",
            views::missing_temperature_hint(&snapshot.sensors).into(),
        ),
        SensorSource::NativeOffline => (
            "System only",
            "Linux has no hardware readings available. Airglow will check again automatically.".into(),
        ),
        SensorSource::Cached => (
            "Reconnecting",
            "Showing the last sensor readings while Airglow retries.".into(),
        ),
        SensorSource::Simulated => (
            "Demo mode",
            "Temperatures and power are simulated. CPU and memory usage come from your system.".into(),
        ),
        SensorSource::Windows => (
            if cfg!(target_os = "linux") { "System only" } else { "Windows only" },
            if cfg!(target_os = "linux") {
                "CPU and memory use are available while Airglow checks Linux sensors.".into()
            } else {
                "CPU and memory usage are available without LibreHardwareMonitor.".into()
            },
        ),
    };
    [
        Check {
            icon: UiIcon::Devices,
            name: "USB controllers",
            state: usb,
            detail: usb_hint,
            live: c.usb.online > 0,
            destination: Destination::Devices,
        },
        Check {
            icon: UiIcon::Lighting,
            name: "OpenRGB",
            state: sdk,
            detail: sdk_hint,
            live: c.sdk_online,
            destination: if c.sdk_online {
                Destination::Devices
            } else {
                Destination::Setup
            },
        },
        Check {
            icon: UiIcon::Sliders,
            name: "Hardware sensors",
            state: sensors.into(),
            detail: sensor_hint,
            live: matches!(c.sensors, SensorSource::Live | SensorSource::Native),
            destination: if snapshot.sensors.native.is_some() || c.sensors == SensorSource::Partial {
                Destination::Devices
            } else {
                Destination::Setup
            },
        },
    ]
}

fn check_row<'a>(check: Check, t: DesignTokens, font: Font, narrow: bool) -> Element<'a, Message> {
    let p = t.p;
    let color = if check.live && !p.is_light {
        p.ok
    } else {
        p.ink_2
    };
    let name = row![
        icon_canvas(check.icon, theme::rgb(p.ink_2), 17.0),
        text(check.name).font(theme::ui_semibold(t.design)).size(14),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let status = row![
        views::status_dot(if check.live { p.ok } else { p.ink_3 }, 7.0),
        text(check.state)
            .font(theme::ui_semibold(t.design))
            .size(13)
            .color(theme::rgb(color)),
    ]
    .spacing(7)
    .align_y(Alignment::Center);
    let detail = text(check.detail)
        .font(font)
        .size(13)
        .color(theme::rgb(p.ink_2))
        .width(Length::Fill);
    let label = if check.destination == Destination::Devices {
        "Devices"
    } else {
        "Settings"
    };
    let link = button(
        row![
            text(label).font(theme::ui_semibold(t.design)).size(12.5),
            icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 12.0),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    )
    .padding([7, 9])
    .style(theme::btn_frameless(t))
    .on_press(check.destination.action().1);
    let body: Element<'a, Message> = if narrow {
        column![
            row![name, Space::new().width(Length::Fill), status]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap(),
            row![detail, link].align_y(Alignment::Center).spacing(10)
        ]
        .spacing(5)
        .into()
    } else {
        row![name.width(175), status.width(142), detail, link]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    };
    container(body).padding([9, 0]).into()
}

fn hardware<'a>(
    app: &'a AirglowApp,
    c: Connections,
    t: DesignTokens,
    font: Font,
    narrow: bool,
) -> Element<'a, Message> {
    let checking = cfg!(windows) && app.setup.checking();
    let mut rescan = button(
        row![
            icon_canvas(UiIcon::Refresh, theme::rgb(t.p.ink_2), 14.0),
            text(if checking { "Checking…" } else { "Rescan" })
                .size(13)
                .font(theme::ui_semibold(t.design)),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([7, 12])
    .class(theme::btn_secondary_cls(false));
    if !checking && !app.setup.busy && !app.engine_dead {
        rescan = rescan.on_press(Message::RefreshSetupState);
    }
    let mut list = column![
        row![
            text("Connections")
                .size(17)
                .font(theme::ui_semibold(t.design)),
            Space::new().width(Length::Fill),
            rescan,
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(4);
    if app.engine_dead {
        list = list.push(
            text("Hardware checks are unavailable. Restart Airglow to reconnect.")
                .font(font)
                .size(14),
        );
    } else {
        for check in checks(c, &app.snapshot) {
            list = list.push(
                container(Space::new().height(1))
                    .width(Length::Fill)
                    .style(theme::rule_style(t)),
            );
            list = list.push(check_row(check, t, font, narrow));
        }
    }
    let note = if !cfg!(windows) {
        None
    } else if app.setup.busy {
        Some(app.setup.phase_text())
    } else if app.setup.check_failed() {
        Some("Could not check the installed components. Try Rescan.")
    } else if app.setup.reboot_note_visible_for(
        app.snapshot.sensors.lhm_connected && !app.snapshot.sensors.is_cached_fallback,
        c.sdk_online,
        c.sdk_enabled,
    ) {
        Some("Restart Windows to finish setup. See Settings for details.")
    } else if app.setup.error_message().is_some() {
        Some("The last setup reported an issue. Review the details in Settings.")
    } else {
        None
    };
    if let Some(note) = note {
        list = list.push(
            row![
                text(note)
                    .size(13)
                    .font(font)
                    .color(theme::rgb(t.p.ink))
                    .width(Length::Fill),
                action(t, "Review setup", Destination::Setup.action().1, false),
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        );
    }
    container(list)
        .width(Length::Fill)
        .padding([14, 20])
        .style(panel(t))
        .into()
}

fn recommended(app: &AirglowApp, c: Connections, goal: SetupGoal) -> Step {
    if app.engine_dead {
        Step(
            "Hardware unavailable",
            "Restart Airglow to check your devices again. You can still review the connection settings.",
            Destination::Setup,
        )
    } else if crate::launch_flags().preview {
        match goal {
            SetupGoal::Lighting => Step(
                "Make the sample rig yours",
                "Pick an effect, change the two colours or select a single zone. Your real lights stay as they are.",
                Destination::Lights,
            ),
            SetupGoal::Cooling => Step(
                "Explore a fan curve",
                "Compare the built-in curves and drag a point to change the target speed. The preview leaves physical fans alone.",
                Destination::Fans,
            ),
            SetupGoal::Sensors => Step(
                "Build a dashboard",
                if c.sensors == SensorSource::Simulated {
                    "Try Customize on Overview. Temperatures and power are simulated. Processor and memory usage come from your system."
                } else {
                    "Choose Customize on Overview to arrange the processor, memory and network readings from your system."
                },
                Destination::Overview,
            ),
        }
    } else {
        c.next_step(goal)
    }
}

fn preview_links<'a>(t: DesignTokens, font: Font) -> Element<'a, Message> {
    let mut list = column![
        text("More to explore")
            .size(17)
            .font(theme::ui_semibold(t.design)),
    ]
    .spacing(10);
    for (icon, name, detail, tab) in [
        (
            UiIcon::Studio,
            "Studio",
            "Layer several effects and adjust how they blend.",
            Tab::Studio,
        ),
        (
            UiIcon::Automations,
            "Automations",
            "Try changing the lighting profile at a set time.",
            Tab::Automations,
        ),
        (
            UiIcon::Settings,
            "Appearance",
            "Change the theme, accent colour and animation level.",
            Tab::Settings,
        ),
    ] {
        let msg = if tab == Tab::Settings {
            Message::JumpSettingsSection(SettingsSection::Appearance)
        } else {
            Message::SelectTab(tab)
        };
        list = list.push(
            container(Space::new().height(1))
                .width(Length::Fill)
                .style(theme::rule_style(t)),
        );
        list = list.push(
            row![
                icon_canvas(icon, theme::rgb(t.p.ink_2), 16.0),
                text(detail)
                    .font(font)
                    .size(13.5)
                    .color(theme::rgb(t.p.ink_2))
                    .width(Length::Fill),
                action(t, name, msg, false),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    container(list)
        .width(Length::Fill)
        .padding([16, 20])
        .style(panel(t))
        .into()
}

pub fn primary_action(app: &AirglowApp, goal: SetupGoal) -> Message {
    recommended(app, Connections::read(app), goal).2.action().1
}

pub fn view<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    goal: SetupGoal,
) -> Element<'a, Message> {
    let width = app.window_size.width
        - if crate::shell::rail_mode(app) {
            crate::shell::RAIL_W
        } else {
            crate::shell::SIDEBAR_W
        }
        - 56.0;
    let narrow = width < 770.0;
    let tight = app.window_size.height < 790.0 || width < 925.0;
    let gap = if tight { 12 } else { 18 };
    let c = Connections::read(app);
    let exploring = crate::launch_flags().preview;
    let title = column![
        text(if exploring {
            "Explore Airglow"
        } else {
            "Set up Airglow"
        })
        .size(27)
        .font(theme::ui_semibold(t.design))
        .color(theme::rgb(t.p.ink)),
        text(if exploring {
            "Try a sample PC. Launch Airglow normally when you’re ready to connect devices."
        } else {
            "Choose a goal to see what’s ready on this PC."
        })
        .font(font)
        .size(14)
        .color(theme::rgb(t.p.ink_2)),
    ]
    .spacing(5)
    .width(Length::Fill);
    let done = action(
        t,
        "Go to Overview",
        Message::SelectTab(Tab::Overview),
        false,
    );
    let header = row![title, done].spacing(14).align_y(Alignment::Center);
    let step = recommended(app, c, goal);
    let guide = instructions(t, font, goal, step, c.setup_output, tight);
    let rig = preview(app, t, font, c, tight);
    let top: Element<'a, Message> = if narrow {
        column![guide, container(rig).height(260).width(Length::Fill)]
            .spacing(gap)
            .into()
    } else {
        row![
            container(rig)
                .width(Length::FillPortion(11))
                .height(Length::Fill),
            container(guide)
                .width(Length::FillPortion(10))
                .height(Length::Fill)
                .center_y(Length::Fill)
                .style(panel(t)),
        ]
        // Both children fill their parent. A scrolling Overview gives us no
        // intrinsic height, so reserve space for the canvas and the longest tip.
        .height((app.window_size.height - 425.0).clamp(320.0, 420.0))
        .spacing(gap)
        .into()
    };
    let help = text("Use the left and right arrows to switch goals, Enter to continue or Esc for Overview. Find this guide again with Ctrl + K.")
        .font(font)
        .size(13)
        .color(theme::rgb(t.p.ink_2));
    let details = if exploring {
        preview_links(t, font)
    } else {
        hardware(app, c, t, font, narrow)
    };
    let mut page = column![header, top, details, help]
        .spacing(gap)
        .width(Length::Fill);
    if !exploring
        && app
            .snapshot
            .conflicts
            .iter()
            .any(|c| !app.snapshot.config.is_conflict_warning_hidden(&c.name))
    {
        page = page.push(
            container(
                row![
                    text("Another RGB app may be using your lights. Review the detected apps before changing controllers.")
                        .size(13).font(font).color(theme::rgb(t.p.ink)).width(Length::Fill),
                    action(t, "Review in Devices", Message::SelectTab(Tab::Devices), false),
                ].spacing(12).align_y(Alignment::Center)
            ).padding([10, 14]).style(theme::banner_style(t, t.p.warm)),
        );
    }
    container(page)
        .max_width(1260)
        .padding(
            Padding::default()
                .top(if tight { 4 } else { 14 })
                .bottom(16),
        )
        .center_x(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use airglow_core::lighting_setup::{Bridge, Change};
    use airglow_core::openrgb::parse_controller_data;
    use airglow_core::sensors::SensorSnapshot;

    fn offline() -> Connections {
        Connections {
            usb: Usb::default(),
            rgb: false,
            sample: true,
            zones: 4,
            sensors: SensorSource::Windows,
            fan_temp: false,
            fan_channels: 0,
            sdk_enabled: true,
            sdk_online: false,
            sdk_devices: 0,
            setup_output: None,
        }
    }

    #[test]
    fn keyboard_selection_wraps_both_ways() {
        use SetupGoal::*;
        for (from, to) in [(Lighting, Cooling), (Cooling, Sensors), (Sensors, Lighting)] {
            assert_eq!(from.cycle(true), to);
            assert_eq!(to.cycle(false), from);
        }
    }

    #[test]
    fn usb_counts_only_open_channels_and_distinguishes_fan_only_controllers() {
        let device = |online, rgb_channels, fan_ports| DiscoveredDevice {
            id: "usb".into(),
            name: "Controller".into(),
            kind: "Test".into(),
            online,
            rgb_channels,
            fan_ports,
            note: String::new(),
        };
        assert_eq!(
            usb_summary(&[device(true, 0, 6), device(false, 2, 4)]),
            Usb {
                online: 1,
                busy: 1,
                rgb: 0,
                fan_ports: 6
            },
        );
        assert_eq!(
            usb_summary(&[device(true, 2, 4), device(true, 3, 0)]).rgb,
            5
        );
    }

    #[test]
    fn lighting_advice_follows_discovery_and_zone_mapping() {
        use SetupGoal::Lighting;
        let mut c = offline();
        assert_eq!(c.next_step(Lighting).2, Destination::Preview);
        c.sdk_enabled = false;
        assert_eq!(c.next_step(Lighting).2, Destination::Setup);
        c.usb.busy = 1;
        assert_eq!(c.next_step(Lighting).2, Destination::Devices);
        c.usb.busy = 0;
        c.sdk_enabled = true;
        c.sdk_online = true;
        assert_eq!(c.next_step(Lighting).2, Destination::Preview);
        let empty = c.next_step(Lighting);
        assert!(empty.0.contains("sample PC"));
        c.sample = false;
        assert_eq!(c.next_step(Lighting).2, Destination::Devices);
        assert!(!c.next_step(Lighting).1.contains("sample PC"));
        c.sample = true;
        c.sdk_devices = 2;
        assert_ne!(empty.0, c.next_step(Lighting).0);
        assert!(empty.1.contains("Rescan"));
        c.rgb = true;
        assert_eq!(c.next_step(Lighting).2, Destination::Devices);
        c.sample = false;
        assert_eq!(c.next_step(Lighting).2, Destination::Lights);
        c.zones = 0;
        assert_eq!(c.next_step(Lighting).2, Destination::Devices);
    }

    #[test]
    fn empty_outputs_point_to_the_editor_that_owns_the_count() {
        let descriptor =
            include_bytes!("../../airglow-core/src/openrgb/fixtures/node-pro-v5-0.bin");
        for (bridge, setup, label) in [
            (Bridge::Managed, ChannelSetup::Managed, "Set up LEDs"),
            (Bridge::External, ChannelSetup::External, "View channels"),
        ] {
            let mut controller = parse_controller_data(0, descriptor, 5).0;
            controller.link.session_id = 77;
            controller.link.server_protocol = 6;
            let mut inventory = Inventory::build(
                &Default::default(),
                &[],
                &[controller],
                bridge,
                Change::Idle,
                false,
            );
            let c = Connections {
                sdk_online: true,
                sdk_devices: 1,
                setup_output: ChannelSetup::first(&inventory),
                ..offline()
            };
            let Step(_, detail, destination) = c.next_step(SetupGoal::Lighting);
            assert_eq!(destination, Destination::Channels(setup));
            assert_eq!(destination.action().0, label);
            assert!(matches!(destination.action().1, Message::ShowChannelSetup));
            assert_eq!(detail.contains("OpenRGB"), setup == ChannelSetup::External);
            assert_eq!(destination.secondary(c.setup_output), None);

            for ch in &mut inventory.channels {
                ch.deliberate_zero = true;
            }
            assert_eq!(ChannelSetup::first(&inventory), None);
            for ch in &mut inventory.channels {
                ch.deliberate_zero = false;
                ch.dismissed = true;
            }
            assert_eq!(ChannelSetup::first(&inventory), None);
            for ch in &mut inventory.channels {
                ch.dismissed = false;
                ch.blocked = Some("Disconnected".into());
            }
            assert_eq!(ChannelSetup::first(&inventory), None);
        }
    }

    #[test]
    fn partial_setup_keeps_lighting_primary_and_the_empty_output_reachable() {
        for setup in [ChannelSetup::Managed, ChannelSetup::External] {
            let mut c = Connections {
                rgb: true,
                sample: false,
                sdk_online: true,
                sdk_devices: 2,
                setup_output: Some(setup),
                ..offline()
            };
            let Step(_, detail, destination) = c.next_step(SetupGoal::Lighting);
            assert_eq!(destination, Destination::Lights);
            assert_eq!(detail.contains("OpenRGB"), setup == ChannelSetup::External);
            assert_eq!(
                destination.secondary(c.setup_output),
                Some(Destination::Channels(setup))
            );
            assert_eq!(destination.secondary(None), None);
            c.zones = 0;
            assert_eq!(
                c.next_step(SetupGoal::Lighting).2,
                Destination::Channels(setup)
            );
        }
    }

    #[test]
    fn simulated_and_stale_temperatures_are_never_advertised_as_live() {
        let mut s = SensorSnapshot::default();
        assert_eq!(sensor_source(&s, false), SensorSource::Windows);
        s.online = true;
        assert_eq!(sensor_source(&s, true), SensorSource::Simulated);
        s.lhm_connected = true;
        assert_eq!(sensor_source(&s, true), SensorSource::Live);
        s.is_cached_fallback = true;
        assert_eq!(sensor_source(&s, true), SensorSource::Cached);
        assert_eq!(sensor_source(&s, false), SensorSource::Cached);
    }

    #[test]
    fn partial_telemetry_guide_sends_missing_lhm_peers_to_devices() {
        let mut sample = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(51.0),
            gpu_temp: Some(45.0),
            ..Default::default()
        };
        sample.lhm_thermal.gpu_missing = true;
        let mut current = offline();
        current.sensors = sensor_source(&sample, true);
        current.fan_temp = true;
        current.fan_channels = 2;
        for goal in [SetupGoal::Cooling, SetupGoal::Sensors] {
            assert_eq!(current.next_step(goal).2, Destination::Devices);
        }
        sample.is_cached_fallback = true;
        assert_eq!(sensor_source(&sample, true), SensorSource::Cached);
        sample.is_cached_fallback = false;
        sample.online = false;
        sample.lhm_connected = false;
        assert_eq!(sensor_source(&sample, true), SensorSource::Windows);
    }

    #[test]
    fn linux_hwmon_guide_distinguishes_live_partial_and_unavailable_sensors() {
        use airglow_core::sensors::NativeSensorStatus;
        let mut sample = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            ..Default::default()
        };
        let mut current = offline();
        current.sensors = sensor_source(&sample, true);
        assert_eq!(current.sensors, SensorSource::Native);
        assert_eq!(current.next_step(SetupGoal::Sensors).2, Destination::Devices);
        assert_eq!(current.next_step(SetupGoal::Cooling).2, Destination::Fans);
        assert!(current.next_step(SetupGoal::Cooling).1.contains("read-only"));
        sample.native.as_mut().unwrap().cpu_missing = true;
        assert_eq!(sensor_source(&sample, true), SensorSource::Partial);
        sample.online = false;
        assert_eq!(sensor_source(&sample, false), SensorSource::NativeOffline);
    }

    #[test]
    fn cooling_and_monitoring_require_live_data_and_only_navigate() {
        use SetupGoal::*;
        let mut c = offline();
        for source in [
            SensorSource::Windows,
            SensorSource::Simulated,
            SensorSource::Cached,
        ] {
            c.sensors = source;
            for goal in [Cooling, Sensors] {
                assert!(matches!(
                    c.next_step(goal).2.action().1,
                    Message::JumpSettingsSection(SettingsSection::SensorsDevices)
                ));
            }
        }
        c.sensors = SensorSource::Live;
        assert!(matches!(
            c.next_step(Sensors).2.action().1,
            Message::SelectTab(Tab::Overview)
        ));
        let missing_temp = c.next_step(Cooling);
        c.fan_temp = true;
        let missing_controls = c.next_step(Cooling);
        c.usb.fan_ports = 2;
        let ready = c.next_step(Cooling);
        assert_ne!(missing_temp.0, missing_controls.0);
        assert_ne!(ready.0, missing_controls.0);
        c.usb.fan_ports = 0;
        c.fan_channels = 1;
        assert_eq!(ready.0, c.next_step(Cooling).0);
        for step in [missing_temp, missing_controls, ready] {
            assert!(matches!(step.2.action().1, Message::SelectTab(Tab::Fans)));
        }
    }
}
