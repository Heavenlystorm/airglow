//! Device owner observations. The review holds the exact payload that the
//! clipboard receives. No report actions can change hardware or send a request.
use crate::views_palette::watch_text_input;
use airglow_core::hardware_report::{Feature, HardwareReport, Outcome};
use airglow_core::lighting_setup::Bridge;
use iced::widget::{Space, button, checkbox, column, container, pick_list, row, text, text_input};
use iced::{Alignment, Element, Font, Length, Task};

use crate::theme::{self, DesignTokens};
use crate::{AirglowApp, Message};

#[derive(Clone, Debug)]
pub enum Action {
    Open,
    Close,
    Back,
    Include(usize, bool),
    Select(usize),
    MissingId(String),
    AddMissing,
    Result(usize, Feature, Outcome),
    Seconds(usize, Feature, String),
    Review,
    Edit,
    Copy,
}

fn message(action: Action) -> Message {
    Message::HardwareReport(action)
}

pub struct State {
    draft: HardwareReport,
    current: Option<usize>,
    missing_id: String,
    problem: Option<&'static str>,
    review: Option<String>,
    copied: bool,
    example: bool,
}

impl State {
    fn new(draft: HardwareReport) -> Self {
        Self {
            draft,
            current: None,
            missing_id: String::new(),
            problem: None,
            review: None,
            copied: false,
            example: false,
        }
    }

    fn from_app(app: &AirglowApp) -> Self {
        let snapshot = &app.snapshot;
        let mut report = HardwareReport::from_snapshot(snapshot, &snapshot.openrgb_meta);
        if let Some(backend) = app.setup.backend.as_ref()
            && let Some(manifest) = backend.manifest.as_ref()
        {
            let openrgb = manifest
                .components
                .openrgb
                .as_ref()
                .filter(|_| {
                    backend.openrgb_installed && snapshot.led_setup.bridge == Bridge::Managed
                })
                .map(|component| component.version.as_str());
            let lhm = manifest
                .components
                .lhm
                .as_ref()
                .filter(|_| {
                    backend.lhm_installed
                        && manifest.tasks.sensors.is_some()
                        && crate::setup_ui::is_default_lhm_url(&snapshot.config.settings.lhm_url)
                        && crate::setup_ui::is_default_lhm_url(&manifest.lhm_url)
                })
                .map(|component| component.version.as_str());
            report.set_installed_versions(openrgb, lhm);
        }
        Self::new(report)
    }

    fn included(&self, index: usize) -> bool {
        self.draft
            .devices
            .get(index)
            .is_some_and(|row| row.included)
    }

    fn device_label(&self, index: usize) -> String {
        let label = self.draft.devices[index].label();
        // Distinguish identical devices only in the current draft. The
        // temporary row number never becomes a persistent device identifier.
        if self.draft.devices.len() > 1 {
            format!("{}. {label}", index + 1)
        } else {
            label
        }
    }

    /// The only side effect a draft can ask for is a *reviewed* clipboard write.
    fn apply(&mut self, action: Action) -> Option<String> {
        if self.draft.is_preview() {
            return None;
        }
        if let Some(payload) = &self.review {
            match action {
                Action::Edit => {
                    self.review = None;
                    self.copied = false;
                }
                Action::Copy if !self.example => {
                    self.copied = true;
                    return Some(payload.clone());
                }
                _ => {}
            }
            return None;
        }
        self.problem = None;
        match action {
            Action::Include(index, included) => {
                let row = self.draft.devices.get_mut(index)?;
                row.included = included;
                if included {
                    self.current = Some(index);
                } else if self.current == Some(index) {
                    self.current = self.draft.devices.iter().position(|row| row.included);
                }
            }
            Action::Select(index) if self.included(index) => self.current = Some(index),
            Action::MissingId(value) => {
                let value = value.trim();
                if value.len() <= 19 && value.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
                    self.missing_id = value.to_ascii_uppercase();
                } else {
                    self.missing_id.clear();
                    self.problem =
                        Some("Enter only a product ID. Leave out paths and serial numbers.");
                }
            }
            Action::AddMissing => {
                if self.draft.add_missing(&self.missing_id) {
                    self.current = self.draft.devices.len().checked_sub(1);
                    self.missing_id.clear();
                } else {
                    self.problem = Some("Use a complete USB or PCI ID that isn't already listed.");
                }
            }
            Action::Result(index, feature, outcome)
                if self.current == Some(index) && self.included(index) =>
            {
                self.draft.devices[index].set_result(feature, outcome);
            }
            Action::Seconds(index, feature, value)
                if self.current == Some(index) && self.included(index) =>
            {
                let seconds = if value.is_empty() {
                    None
                } else if value.len() <= 5
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(seconds @ 0..=86_400) = value.parse::<u32>()
                {
                    Some(seconds)
                } else {
                    self.draft.devices[index].set_seconds(feature, None);
                    self.problem =
                        Some("Enter whole seconds from 0 to 86400, or leave the field blank.");
                    return None;
                };
                self.draft.devices[index].set_seconds(feature, seconds);
            }
            Action::Review if self.draft.selected_count() > 0 => {
                self.review = Some(self.draft.to_json());
            }
            _ => {}
        }
        None
    }
}

pub fn update(app: &mut AirglowApp, action: Action) -> Task<Message> {
    if app.tab != crate::Tab::Devices || app.compact_window || app.theater_rig {
        app.report = None;
        return Task::none();
    }
    match action {
        Action::Open => {
            crate::channel_ui::close(app);
            app.report = Some(State::from_app(app));
        }
        Action::Back if app.report.as_ref().is_some_and(|s| s.review.is_some()) => {
            if let Some(state) = app.report.as_mut() {
                state.apply(Action::Edit);
            }
        }
        Action::Back | Action::Close => app.report = None,
        _ if app.snapshot.config.settings.demo_mode || airglow_core::engine::preview_mode() => {
            app.report = None;
        }
        _ => {
            if let Some(state) = &mut app.report
                && let Some(payload) = state.apply(action)
            {
                return iced::clipboard::write(payload);
            }
        }
    }
    Task::none()
}

/// Exercise both report pages in an isolated developer screenshot. This
/// never uses a real inventory, submits a hardware command or writes a clipboard.
pub(crate) fn dev_draft(app: &mut AirglowApp, review: bool) -> Task<Message> {
    if app.tab != crate::Tab::Devices
        || crate::dev_snapshot::requested_path().is_none()
        || std::env::var("AIRGLOW_NO_HARDWARE").as_deref() != Ok("1")
        || !airglow_core::engine::hardware_output_disabled()
        || airglow_core::engine::preview_mode()
        || app.snapshot.config.settings.demo_mode
    {
        return Task::none();
    }
    let mut state = State::new(HardwareReport::default());
    state.example = true;
    for action in [
        Action::MissingId("1E71:2022".into()),
        Action::AddMissing,
        Action::Result(0, Feature::Rpm, Outcome::Requested),
        Action::Result(0, Feature::Reconnect, Outcome::Failed),
        Action::Seconds(0, Feature::Reconnect, "30".into()),
    ] {
        state.apply(action);
    }
    if review {
        state.apply(Action::Review);
    }
    app.report = Some(state);
    Task::none()
}

fn intro<'a>(t: DesignTokens, heading: &'static str, detail: &'static str) -> Element<'a, Message> {
    column![
        text(heading)
            .font(theme::ui_semibold(t.design))
            .size(15)
            .color(theme::rgb(t.p.ink)),
        text(detail)
            .font(theme::ui_font(t.design))
            .size(12.5)
            .color(theme::rgb(t.p.ink_2)),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

fn card<'a>(t: DesignTokens, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(t.pad(16))
        .class(theme::rich_instrument_card_cls(None, false))
        .into()
}

fn devices<'a>(state: &'a State, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let count = state.draft.selected_count();
    let mut list = column![
        row![
            text("Devices")
                .font(theme::ui_semibold(t.design))
                .size(15)
                .width(Length::Fill)
                .color(theme::rgb(t.p.ink)),
            text(format!("{count} selected"))
                .font(font)
                .size(12)
                .color(theme::rgb(t.p.ink_2)),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(10);
    if state.draft.devices.is_empty() {
        list = list.push(
            text("No local devices are available. You can still report a missing device by its product ID.")
                .font(font)
                .size(13)
                .color(theme::rgb(t.p.ink_2)),
        );
    }
    for (index, device) in state.draft.devices.iter().enumerate() {
        let active = state.current == Some(index);
        let mut line = row![
            checkbox(device.included)
                .label(state.device_label(index))
                .size(16)
                .text_size(12.5)
                .spacing(9)
                .font(font)
                .width(Length::Fill)
                .style(theme::checkbox_style(t))
                .on_toggle(move |value| message(Action::Include(index, value))),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if device.included {
            line = line.push(
                button(
                    text(if active { "Editing" } else { "Edit" })
                        .font(font)
                        .size(12),
                )
                .padding([5, 9])
                .class(theme::btn_secondary_cls(active))
                .on_press(message(Action::Select(index))),
            );
        }
        list = list.push(container(line).padding([4, 0]).width(Length::Fill));
    }
    let input = watch_text_input(
        text_input("VID:PID", &state.missing_id)
            .font(theme::mono_font())
            .size(13)
            .padding([8, 10])
            .on_input(|value| message(Action::MissingId(value)))
            .on_submit(message(Action::AddMissing))
            .style(theme::text_input_style(t)),
    );
    let add = button(text("Add").size(13).font(theme::ui_semibold(t.design)))
        .padding([8, 14])
        .class(theme::btn_secondary_cls(false))
        .on_press_maybe((!state.missing_id.is_empty()).then(|| message(Action::AddMissing)));
    let missing = card(
        t,
        column![
            intro(
                t,
                "Missing a device?",
                "Enter the USB vendor and product ID, or all four PCI fields. Adding it marks detection as failed.",
            ),
            row![input, add].align_y(Alignment::Center).spacing(8),
            text("USB  1E71:2022\nPCI   10DE:2786:1458:40E6")
                .font(theme::mono_font())
                .size(11.5)
                .color(theme::rgb(t.p.ink_2)),
        ]
        .spacing(10),
    );
    column![card(t, list), missing]
        .spacing(t.sp(12))
        .width(Length::Fill)
        .into()
}

fn result_row<'a>(
    state: &'a State,
    index: usize,
    feature: Feature,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    let device = &state.draft.devices[index];
    let outcome = device.result(feature);
    let status_color = match outcome {
        Outcome::Works => t.p.ok,
        Outcome::Failed => t.p.hot,
        Outcome::Partial => t.p.warm,
        Outcome::Requested => t.p.brass,
        _ => t.p.ink_3,
    };
    let choice = pick_list(Outcome::ALL, Some(outcome), move |value| {
        message(Action::Result(index, feature, value))
    })
    .width(Length::Fixed(151.0))
    .padding([6, 9])
    .text_size(12.5)
    .font(font)
    .style(move |_, status| {
        let passive = matches!(status, pick_list::Status::Active);
        let default = matches!(outcome, Outcome::Untested | Outcome::NotApplicable);
        pick_list::Style {
            text_color: theme::rgb(if default { t.p.ink_2 } else { t.p.ink }),
            placeholder_color: theme::rgb(t.p.ink_3),
            handle_color: theme::rgb(t.p.ink_2),
            background: theme::rgba(status_color, if default { 0.08 } else { 0.14 }).into(),
            border: iced::Border {
                width: 1.0,
                radius: t.ctl_radius().into(),
                color: if passive {
                    theme::rgba(status_color, if default { 0.18 } else { 0.55 })
                } else {
                    theme::rgb(t.p.brass)
                },
            },
        }
    })
    .menu_style(move |_| iced::widget::overlay::menu::Style {
        text_color: theme::rgb(t.p.ink),
        background: theme::rgb(t.p.raised).into(),
        selected_text_color: theme::rgb(t.primary_ink),
        selected_background: theme::rgb(t.p.brass).into(),
        border: iced::Border {
            width: 1.0,
            radius: t.ctl_radius().into(),
            color: theme::rgb(t.p.line),
        },
        shadow: iced::Shadow::default(),
    });
    let mut result = column![
        row![
            text(match (device.is_kraken_telemetry(), feature) {
                (true, Feature::Rpm) => "Pump RPM",
                (true, Feature::Sensors) => "Coolant temperature",
                _ => feature.label(),
            })
            .size(13)
            .font(font)
            .width(Length::Fill)
            .color(theme::rgb(t.p.ink)),
            choice,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(6);
    if matches!(feature, Feature::Wake | Feature::Reconnect)
        && matches!(outcome, Outcome::Works | Outcome::Partial | Outcome::Failed)
    {
        let duration = device
            .seconds(feature)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let entry = watch_text_input(
            text_input("Optional", &duration)
                .size(12.5)
                .on_input(move |value| message(Action::Seconds(index, feature, value)))
                .width(Length::Fixed(100.0))
                .font(theme::mono_font())
                .padding([5, 9])
                .style(theme::text_input_style(t)),
        );
        result = result.push(
            row![
                text(if outcome == Outcome::Failed {
                    "Seconds waited"
                } else {
                    "Seconds to recover"
                })
                .font(font)
                .size(12)
                .color(theme::rgb(t.p.ink_2))
                .width(Length::Fill),
                entry,
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        );
    }
    result.width(Length::Fill).into()
}

fn outcomes<'a>(
    state: &'a State,
    t: DesignTokens,
    font: Font,
    split: bool,
) -> Element<'a, Message> {
    let Some(index) = state.current.filter(|&index| state.included(index)) else {
        return card(
            t,
            column![
                intro(
                    t,
                    "What did you test?",
                    "Select a device to record the results you observed. You can include a failure or ask for a feature you haven't tested.",
                ),
                intro(
                    t,
                    "What gets copied?",
                    "Review the selected product IDs, available software versions, device capabilities and your results before copying. Airglow leaves out serials, paths, account names and network addresses.",
                ),
            ]
            .spacing(20),
        );
    };
    let heading = text(state.device_label(index))
        .font(theme::ui_semibold(t.design))
        .size(15)
        .color(theme::rgb(t.p.ink));
    let group = |name: &'static str, features: &[Feature]| {
        let mut rows = column![
            text(name)
                .font(theme::ui_semibold(t.design))
                .size(12.5)
                .color(theme::rgb(t.p.ink_2)),
        ]
        .spacing(7);
        for &feature in features {
            rows = rows.push(result_row(state, index, feature, t, font));
        }
        rows.width(Length::Fill)
    };
    use Feature::*;
    if let Some(features) = state.draft.devices[index].usb_features() {
        return card(
            t,
            column![
                heading,
                text("Record only what you tested. This entry shares the USB product ID and your observations. Device names, colours and live readings stay private.")
                    .size(12.5)
                    .font(font)
                    .color(theme::rgb(t.p.ink_2)),
                group("USB checks", features),
            ]
            .spacing(14),
        );
    }
    if state.draft.devices[index].is_kraken_telemetry() {
        return card(
            t,
            column![
                heading,
                text("Record whether the readings worked. Live values and control settings stay out of the report.")
                    .size(12.5)
                    .font(font)
                    .color(theme::rgb(t.p.ink_2)),
                group("Read-only sensors", &[Detection, Rpm, Sensors]),
            ]
            .spacing(14),
        );
    }
    let lighting = group(
        "Detection and lighting",
        &[Detection, StaticColor, LiveEffects, Zones, Lcd],
    );
    let fans = group("Cooling and sensors", &[Rpm, FanControl, Sensors]);
    let recovery = group("Recovery", &[Wake, Reconnect, Restore]);
    let controls: Element<'a, Message> = if split {
        row![
            lighting,
            column![fans, recovery].spacing(16).width(Length::Fill)
        ]
        .spacing(24)
        .into()
    } else {
        column![lighting, fans, recovery].spacing(16).into()
    };
    card(
        t,
        column![
            heading,
            text("Choose what you observed. Requested means you want the feature but haven't tested it. Untested results stay out of the report.")
                .size(12.5)
                .font(font)
                .color(theme::rgb(t.p.ink_2)),
            controls,
        ]
        .spacing(14),
    )
}

fn render<'a>(state: &'a State, t: DesignTokens, font: Font, width: f32) -> Element<'a, Message> {
    let count = state.draft.selected_count();
    let preview = state.draft.is_preview();
    let reviewing = state.review.is_some();
    let narrow = width < 720.0;
    let title = if reviewing {
        "Review hardware report"
    } else {
        "Hardware report"
    };
    let detail = if state.example {
        "Development example with synthetic results. Copying is disabled."
    } else if preview {
        "Reports use real devices and owner observations."
    } else if reviewing {
        "Check the exact text below. Copying puts it on your system clipboard. If you share it, add the test date and steps."
    } else {
        "Choose what to include. Your draft stays here until you copy it. Closing it clears your selections."
    };
    let heading = column![
        text(title)
            .size(if narrow { 21 } else { 25 })
            .font(theme::display_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
        text(detail)
            .size(12.5)
            .font(font)
            .color(theme::rgb(t.p.ink_2)),
    ]
    .spacing(4)
    .width(Length::Fill);

    let body: Element<'a, Message> = if preview {
        card(
            t,
            intro(
                t,
                "Sample data is excluded",
                "Open Airglow normally with demo mode off, then return to Devices to report working or missing hardware.",
            ),
        )
    } else if let Some(payload) = &state.review {
        card(
            t,
            text(payload.as_str())
                .font(theme::mono_font())
                .size(12.5)
                .color(theme::rgb(t.p.ink))
                .width(Length::Fill),
        )
    } else {
        let list = devices(state, t, font);
        let results = outcomes(state, t, font, width >= 1070.0);
        if narrow {
            column![list, results].spacing(t.sp(12)).into()
        } else {
            row![
                container(list).width(Length::FillPortion(2)),
                container(results).width(Length::FillPortion(3)),
            ]
            .spacing(t.sp(14))
            .into()
        }
    };
    let scroll = theme::styled_scrollable(
        container(body).width(Length::Fill).padding(iced::Padding {
            right: 12.0,
            ..Default::default()
        }),
        t,
    )
    .height(Length::Fill);
    let secondary = if reviewing {
        ("Edit results", Action::Edit)
    } else {
        ("Back to Devices", Action::Close)
    };
    let mut footer = row![
        button(text(secondary.0).size(12.5).font(font))
            .class(theme::btn_secondary_cls(false))
            .padding([8, 12])
            .on_press(message(secondary.1)),
        Space::new().width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !preview {
        if !narrow {
            footer = footer.push(
                text(if state.copied {
                    "Check the paste before sharing.".into()
                } else {
                    format!("{count} selected · Nothing is uploaded")
                })
                .size(12.5)
                .font(font)
                .color(theme::rgb(t.p.ink_2)),
            );
        }
        let primary = if reviewing {
            (
                if state.copied {
                    "Copy again"
                } else {
                    "Copy report"
                },
                Action::Copy,
            )
        } else {
            ("Review report", Action::Review)
        };
        footer = footer.push(
            button(
                text(primary.0)
                    .size(12.5)
                    .font(theme::ui_semibold(t.design)),
            )
            .padding([8, 12])
            .style(theme::btn_primary(t))
            .on_press_maybe(
                (count > 0 && !(state.example && reviewing)).then(|| message(primary.1)),
            ),
        );
    }
    let mut form = column![heading, scroll].spacing(t.sp(if narrow { 10 } else { 14 }));
    if reviewing && !preview && !state.example {
        // Only a constant URL. The report never enters a query or a log.
        form = form.push(row![
            button(text("Open blank GitHub issue").size(12.5).font(font))
                .class(theme::btn_secondary_cls(false))
                .padding([6,10])
                .on_press(Message::OpenUrl("https://github.com/Heavenlystorm/airglow/issues/new?template=hardware-report.yml".into())),
            text("Public if submitted. Nothing is attached.").size(12.0).font(font).color(theme::rgb(t.p.ink_2)),
        ].spacing(8).align_y(Alignment::Center).wrap());
    }
    if let Some(problem) = state.problem {
        form = form.push(
            text(problem)
                .size(12.5)
                .font(font)
                .color(theme::rgb(t.p.warm)),
        );
    }
    container(
        form.push(footer)
            .width(Length::Fill)
            .max_width(1420)
            .height(Length::Fill),
    )
    .padding(if narrow { [10, 12] } else { [18, 26] })
    .center_x(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub fn view<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let Some(state) = app.report.as_ref() else {
        return Space::new().into();
    };
    let nav = if crate::shell::rail_mode(app) {
        crate::shell::RAIL_W
    } else {
        crate::shell::SIDEBAR_W
    };
    render(state, t, font, app.window_size.width - nav)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(state: &mut State, id: &str) {
        state.apply(Action::MissingId(id.into()));
        state.apply(Action::AddMissing);
    }

    #[test]
    fn empty_drafts_and_example_data_cannot_copy() {
        let mut state = State::new(HardwareReport::default());
        state.apply(Action::Review);
        assert!(state.review.is_none());
        assert!(state.apply(Action::Copy).is_none());
        state.example = true;
        add(&mut state, "1E71:2022");
        state.apply(Action::Review);
        assert!(state.review.is_some());
        assert!(state.apply(Action::Copy).is_none());
        assert!(!state.copied);
    }

    #[test]
    fn pasted_paths_never_save_or_reuse_an_old_valid_id() {
        let mut state = State::new(HardwareReport::default());
        state.apply(Action::MissingId("1e71:2022".into()));
        assert_eq!(state.missing_id, "1E71:2022");
        state.apply(Action::MissingId(
            r"C:\Users\private\VID_1E71&PID_2022".into(),
        ));
        assert!(state.missing_id.is_empty() && state.problem.is_some());
        state.apply(Action::AddMissing);
        assert!(state.draft.devices.is_empty());
        add(&mut state, "1E71:2022");
        add(&mut state, "1E71:2022");
        assert_eq!(state.draft.selected_count(), 1);
        assert!(state.problem.is_some());
    }

    #[test]
    fn review_freezes_selected_rows_and_requires_fresh_review_after_editing() {
        let mut state = State::new(HardwareReport::default());
        add(&mut state, "1E71:2022");
        add(&mut state, "10DE:2786:1458:40E6");
        state.apply(Action::Result(0, Feature::Rpm, Outcome::Works));
        assert_eq!(
            state.draft.devices[0].result(Feature::Rpm),
            Outcome::Untested
        );
        state.apply(Action::Include(1, false));
        assert_eq!(state.current, Some(0));
        state.apply(Action::Result(0, Feature::Rpm, Outcome::Requested));
        state.apply(Action::Select(1));
        state.apply(Action::Include(usize::MAX, true));
        assert_eq!(state.current, Some(0));
        assert!(state.apply(Action::Copy).is_none());
        state.apply(Action::Review);
        let reviewed = state.review.clone().unwrap();
        assert!(reviewed.contains("requested") && !reviewed.contains("10DE:2786"));
        state.apply(Action::Include(1, true));
        state.apply(Action::Result(0, Feature::Rpm, Outcome::Works));
        assert_eq!(state.apply(Action::Copy), Some(reviewed.clone()));
        assert_eq!(state.draft.to_json(), reviewed);
        state.apply(Action::Edit);
        assert!(state.review.is_none() && !state.copied);
        state.apply(Action::Include(0, false));
        assert!(state.current.is_none());
        assert!(state.apply(Action::Copy).is_none());
    }

    #[test]
    fn measured_times_do_not_carry_over_between_results() {
        let mut state = State::new(HardwareReport::default());
        add(&mut state, "1E71:2022");
        let feature = Feature::Reconnect;
        state.apply(Action::Result(0, feature, Outcome::Failed));
        state.apply(Action::Seconds(0, feature, "60".into()));
        assert_eq!(state.draft.devices[0].seconds(feature), Some(60));
        state.apply(Action::Result(0, feature, Outcome::Works));
        assert_eq!(state.draft.devices[0].seconds(feature), None);
        for invalid in ["86401", "30.5", "-1", "12 seconds", "token=abc"] {
            state.apply(Action::Seconds(0, feature, invalid.into()));
            assert!(state.problem.is_some());
            assert_eq!(state.draft.devices[0].seconds(feature), None);
        }
        state.apply(Action::Seconds(0, feature, "0".into()));
        assert_eq!(state.draft.devices[0].seconds(feature), Some(0));
        state.apply(Action::Seconds(0, feature, String::new()));
        assert_eq!(state.draft.devices[0].seconds(feature), None);
    }

    #[tokio::test]
    async fn report_form_and_review_fit_narrow_and_split_layouts() {
        use airglow_core::config::DesignId;
        use iced::advanced::{layout, renderer::Headless, widget::Tree};
        use iced::{Pixels, Renderer, Size};

        fn check_width(node: &layout::Node, x: f32, width: f32) {
            let b = node.bounds();
            let left = x + b.x;
            assert!(
                left >= -1.0 && left + b.width <= width + 1.0,
                "{b:?} at {x} outside {width}"
            );
            for child in node.children() {
                check_width(child, left, width);
            }
        }

        let t = DesignTokens::for_appearance(DesignId::Aurora, None, false);
        let font = theme::ui_font(t.design);
        let renderer = Renderer::new(font, Pixels(14.0), Some("tiny-skia"))
            .await
            .unwrap();
        let mut state = State::new(HardwareReport::default());
        for page in 0..3 {
            if page == 1 {
                add(&mut state, "1E71:2022");
                add(&mut state, "10DE:2786:1458:40E6");
                state.apply(Action::Result(1, Feature::Wake, Outcome::Works));
                state.apply(Action::Result(1, Feature::Reconnect, Outcome::Failed));
            } else if page == 2 {
                state.apply(Action::Review);
            }
            for width in [340.0, 719.0, 720.0, 1069.0, 1070.0, 1450.0] {
                let viewport = Size::new(width, 488.0);
                let limits = layout::Limits::new(Size::ZERO, viewport);
                let mut form = render(&state, t, font, width);
                let mut tree = Tree::new(form.as_widget());
                let root = form.as_widget_mut().layout(&mut tree, &renderer, &limits);
                assert_eq!(root.size(), viewport);
                check_width(&root, 0.0, width);
                let form = &root.children()[0];
                let footer = form.children().last().unwrap().bounds();
                assert!(form.bounds().y + footer.y + footer.height <= viewport.height);
            }
        }
    }
}
