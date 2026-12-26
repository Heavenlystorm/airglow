//! Single-use confirmations for changes that replace saved work.
//! Keep the exact item under review so a rescan, switch or background change
//! cannot redirect an existing confirmation to a different item.

use airglow_core::automations::AutomationRule;
use airglow_core::config::{CurvePoint, OverviewWorkspace, default_curves};
use airglow_core::effects::SavedStudioEffect;
use airglow_core::system::RIG_RECOVERY_FILE;
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, text};
use iced::{Alignment, Element, Event, Font, Length, keyboard, window};

use crate::theme::{self, DesignTokens};
use crate::{AirglowApp, Message};

#[derive(PartialEq)]
enum Target {
    Quit,
    Layout(OverviewWorkspace),
    Workspace(OverviewWorkspace),
    Automation(AutomationRule),
    Studio(SavedStudioEffect),
    Curve(String, Vec<CurvePoint>),
    Restore(String),
    Legacy,
}

pub(crate) struct Review {
    request: Message,
    target: Target,
}

impl Review {
    pub fn prepare(app: &AirglowApp, request: &Message) -> Result<Option<Self>, &'static str> {
        let cfg = &app.snapshot.config;
        let unavailable = "This item has changed. Check the current selection and try again.";
        let target = match request {
            // Exit preview and the engine-error banner already have their own
            // direct exit buttons. The palette uses the normal dashboard.
            Message::QuitApp if !crate::launch_flags().preview && !app.engine_dead => {
                if app.setup.busy {
                    return Err("Wait for hardware setup to finish before quitting.");
                }
                Target::Quit
            }
            Message::ResetActiveWorkspace => Target::Layout(cfg.active_workspace().clone()),
            Message::DeleteWorkspace(id) => {
                if cfg.overview_workspaces.len() <= 1 {
                    return Err("Keep at least one workspace.");
                }
                let item = cfg
                    .overview_workspaces
                    .iter()
                    .find(|w| w.id == *id)
                    .ok_or(unavailable)?;
                Target::Workspace(item.clone())
            }
            Message::DeleteAutomation(id) => {
                let rule = cfg
                    .automations
                    .iter()
                    .find(|r| r.id == *id)
                    .ok_or(unavailable)?;
                Target::Automation(rule.clone())
            }
            Message::DeleteStudioEffect(id) => {
                let effect = cfg
                    .studio_effects
                    .iter()
                    .find(|e| e.id == *id)
                    .ok_or(unavailable)?;
                Target::Studio(effect.clone())
            }
            Message::ResetFanCurve(id) => {
                let points = cfg.fan_curves.get(id).ok_or(unavailable)?;
                if app.snapshot.effective_curve != *id {
                    return Err(unavailable);
                }
                if !default_curves().contains_key(id) {
                    return Err("Only built-in curves have factory defaults.");
                }
                Target::Curve(id.clone(), points.clone())
            }
            Message::ImportRigBundle | Message::ImportPythonSettings => {
                if app.snapshot.fan_tune.stage.is_running() {
                    return Err("Finish or cancel auto-tune before importing settings.");
                }
                if matches!(request, Message::ImportRigBundle) {
                    let path = app.import_backup_path_draft.trim().trim_matches('"').trim();
                    if path.is_empty() {
                        return Err("Choose an Airglow backup file first.");
                    }
                    Target::Restore(path.to_owned())
                } else {
                    Target::Legacy
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            request: request.clone(),
            target,
        }))
    }

    pub fn still_current(&self, app: &AirglowApp) -> bool {
        let cfg = &app.snapshot.config;
        match &self.target {
            Target::Quit => !app.setup.busy,
            Target::Layout(item) => cfg.active_workspace() == item,
            Target::Workspace(item) => {
                cfg.overview_workspaces.len() > 1 && cfg.overview_workspaces.contains(item)
            }
            Target::Automation(rule) => cfg.automations.contains(rule),
            Target::Studio(effect) => cfg.studio_effects.contains(effect),
            Target::Curve(name, points) => {
                app.snapshot.effective_curve == *name && cfg.fan_curves.get(name) == Some(points)
            }
            Target::Legacy => !app.snapshot.fan_tune.stage.is_running(),
            Target::Restore(path) => {
                !app.snapshot.fan_tune.stage.is_running()
                    && app.import_backup_path_draft.trim().trim_matches('"').trim() == path
            }
        }
    }

    pub fn into_request(self) -> Message {
        self.request
    }

    fn copy(&self, app: &AirglowApp) -> (&'static str, String, String, &'static str) {
        let recovery = || {
            format!(
                "Airglow saves your current rig as {RIG_RECOVERY_FILE} in the data folder, replacing the previous recovery copy."
            )
        };
        match &self.target {
            Target::Quit => (
                "Quit Airglow?", "Lighting and fan control will stop".into(),
                "Airglow will close the tray app and release the fans it controls. Reopen Airglow to resume your lighting and cooling settings.".into(),
                "Quit Airglow",
            ),
            Target::Layout(item) => (
                "Reset this layout?", item.name.clone(),
                "The starter tiles will replace your current arrangement. Your other workspaces and lighting profiles will stay the same.".into(),
                "Reset layout",
            ),
            Target::Workspace(item) => (
                "Delete this workspace?", item.name.clone(),
                "This removes the workspace and its tile arrangement. Your other workspaces and lighting profiles will stay the same.".into(),
                "Delete workspace",
            ),
            Target::Automation(rule) => (
                "Delete this rule?",
                format!("{}  →  {}", crate::views_system::format_trigger_desc(&rule.trigger, app.snapshot.config.settings.temp_unit), rule.action.describe(&app.snapshot.config.presets)),
                "This rule will stop running. You can turn it off instead if you want to keep it for later.".into(),
                "Delete rule",
            ),
            Target::Studio(effect) => (
                "Delete this Studio effect?", effect.name.clone(),
                "This removes the saved effect from the library. Your current layer stack will stay in the editor.".into(),
                "Delete effect",
            ),
            Target::Curve(name, _) => (
                "Reset this fan curve?", name.clone(),
                "The built-in points will replace your edits. Fans using this curve will follow the new settings immediately.".into(),
                "Reset curve",
            ),
            Target::Restore(path) => (
                "Restore this rig?", path.clone(),
                format!("This replaces your layouts, lighting, cooling and automations. Active devices can change immediately. {}", recovery()),
                "Restore rig",
            ),
            Target::Legacy => (
                "Import your old settings?", "Airglow 1.x".into(),
                format!("This can change lighting, profiles and fan controls. Your sensor and OpenRGB server addresses stay the same. {}", recovery()),
                "Import settings",
            ),
        }
    }

    pub fn view<'a>(&self, app: &AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
        let (heading, item, detail, action) = self.copy(app);
        let width = (app.window_size.width - 40.0).clamp(280.0, 478.0);
        let item = compact_label(&item);
        let buttons = row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(13.0).font(theme::ui_semibold(t.design)))
                .padding([9, 15])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::CancelReview),
            button(text(action).size(13.0).font(theme::ui_semibold(t.design)))
                .padding([9, 15])
                .style(theme::btn_danger(t))
                .on_press(Message::ConfirmReview),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let panel = container(
            column![
                text(heading)
                    .size(21.0)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(t.p.ink)),
                text(item)
                    .size(14.0)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.data_primary)),
                text(detail)
                    .size(13.5)
                    .font(font)
                    .color(theme::rgb(t.p.ink_2)),
                buttons,
                text("Esc to cancel   ·   Ctrl + Enter to confirm")
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(t.p.ink_2)),
            ]
            .spacing(14),
        )
        .padding(24)
        .width(Length::Fixed(width))
        .style(theme::palette_modal_style(t));
        let sheet = mouse_area(panel).on_press(Message::Noop);
        opaque(
            mouse_area(
                container(sheet)
                    .center(Length::Fill)
                    .style(theme::modal_backdrop_style(t)),
            )
            .on_press(Message::CancelReview),
        )
    }
}

// Long backup paths still show both the drive and the file selected.
fn compact_label(value: &str) -> String {
    let clean: String = value.chars().filter(|ch| !ch.is_control()).collect();
    let len = clean.chars().count();
    if len <= 110 {
        return clean;
    }
    let head: String = clean.chars().take(36).collect();
    let tail: String = clean.chars().skip(len - 68).collect();
    format!("{head}…{tail}")
}

/// Suppress shortcuts that could edit the view behind the dialog. Enter alone
/// can submit a path and must never commit a restore on key repeat.
pub fn events(ev: Event, status: iced::event::Status, win: window::Id) -> Option<Message> {
    match ev {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat: false,
            ..
        }) => match key {
            keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::CancelReview),
            keyboard::Key::Named(keyboard::key::Named::Enter)
                if modifiers == keyboard::Modifiers::CTRL =>
            {
                Some(Message::ConfirmReview)
            }
            _ => None,
        },
        Event::Keyboard(_) => None,
        other => crate::handle_iced_event(other, status, win),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_path_preserves_both_ends_with_multibyte_names() {
        let long = format!("C:\\{}\r\n\\résumé.json", "😀".repeat(220));
        let short = compact_label(&long);
        assert!(short.starts_with("C:\\"));
        assert!(short.ends_with("\\résumé.json"));
        assert!(short.contains('…') && short.chars().count() <= 110);
        assert!(!short.chars().any(char::is_control));
    }
}
