//! Device setup is a draft. Only an explicit confirmation here can request
//! the separately validated managed-server transaction in the engine.
mod diagram;
mod editor;
#[cfg(test)]
mod tests;

use crate::{AirglowApp, Message};
use airglow_core::{
    catalog::{self, Shape},
    engine::{EngineCommand, EngineSnapshot},
    lighting_setup::{
        AccessoryLayout, Action as Command, Binding, Bridge, Change, Channel, Inventory, Target,
    },
    openrgb::OpenRgbControllerInfo,
};
use iced::Task;
use std::time::Instant;

pub use editor::{entry_points, view};

#[derive(Debug, Clone)]
pub enum Action {
    Open,
    OpenAt(Target),
    Outputs,
    Back,
    Select(Target),
    PickPart,
    Query(String),
    Profile(&'static str),
    Custom(bool),
    Units(String),
    Leds(String),
    Mirror(bool),
    Review(Operation),
    Confirm,
    Cancel,
    Check,
    Stop,
    Rescan,
    NetworkHelp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Save,
    Resize,
    RestoreCount,
    Unused,
    Restore,
    Include,
}

fn message(action: Action) -> Message {
    Message::ChannelSetup(action)
}

#[derive(Debug)]
struct Draft {
    target: Target,
    original_count: Option<usize>,
    profile: Option<&'static str>,
    ring: bool,
    leds: String,
    units: String,
    mirrored: Option<bool>,
    search: Option<String>,
    review: Option<(Operation, Channel)>,
    submitted: Option<(usize, usize)>,
    test_started: Option<Instant>,
    test_seen: bool,
}

impl Draft {
    fn new(snapshot: &EngineSnapshot, ch: &Channel) -> Self {
        let config = &snapshot.config;
        let id = ch.layout_id();
        // A fixed native output gets its count from the controller, even
        // when an imported layout describes a different number of LEDs.
        let zone = config.zones.iter().find(|zone| &zone.id == id)
            .filter(|_| !ch.fixed_native());
        let saved = config
            .accessories
            .get(id)
            .filter(|layout| zone.is_some_and(|z| layout.matches(z)));
        let layout = saved
            .cloned()
            .or_else(|| zone.and_then(AccessoryLayout::from_zone));
        let positions = layout
            .as_ref()
            .map(|l| l.leds)
            .or(ch.configured)
            .unwrap_or(0);
        let profile = saved
            .and_then(|l| l.profile.as_deref())
            .and_then(catalog::component)
            .map(|p| p.id);
        Draft {
            target: ch.target.clone(),
            original_count: ch.configured,
            profile,
            ring: layout.as_ref().is_some_and(|l| l.ring),
            leds: if positions == 0 {
                String::new()
            } else {
                positions.to_string()
            },
            units: layout.as_ref().map_or(1, |l| l.units).to_string(),
            mirrored: saved
                .map(|l| l.mirrored)
                .or_else(|| layout.as_ref().filter(|l| l.units > 1).map(|_| false)),
            search: None,
            review: None,
            submitted: None,
            test_started: None,
            test_seen: false,
        }
    }

    fn set_part(&mut self, id: &'static str) {
        if let Some(part) = catalog::component(id) {
            self.profile = Some(part.id);
            self.ring = part.shape == Shape::Ring;
            self.leds = part.leds.to_string();
            // The profile describes typical wiring. Splitters can change it.
            self.mirrored = None;
            self.search = None;
        }
    }

    fn layout(&self) -> Result<AccessoryLayout, String> {
        let units: usize = self
            .units
            .parse()
            .map_err(|_| "Enter a whole number of parts.")?;
        let leds = self
            .leds
            .parse()
            .map_err(|_| "Enter the LED count for one part.")?;
        let layout = AccessoryLayout {
            profile: self.profile.map(str::to_owned),
            ring: self.ring,
            leds,
            units,
            mirrored: self.mirrored.unwrap_or(false),
        };
        layout.positions()?;
        if units > 1 && self.mirrored.is_none() {
            return Err("Choose series or mirrored to match your wiring.".into());
        }
        Ok(layout)
    }

    fn resolve<'a>(&self, inventory: &'a Inventory) -> Result<&'a Channel, String> {
        let ch = inventory.resolve(&self.target)?;
        if self.original_count != ch.configured {
            return Err(
                "The reported LED count changed. Select this output again to review it.".into(),
            );
        }
        Ok(ch)
    }

    fn previous_count(&self, inventory: &Inventory) -> Option<usize> {
        if let Change::Verified {
            id,
            count,
            previous,
            session,
        } = &inventory.change
            && matches!(self.target.binding,Binding::OpenRgb {session:live,..} if live==*session)
            && id == &self.target.id
            && self.original_count == Some(*count)
            && count != previous
        {
            return Some(*previous);
        }
        None
    }

    fn command(&self, inventory: &Inventory, op: Operation) -> Result<Command, String> {
        let ch = self.resolve(inventory)?;
        if inventory.change.pending() {
            return Err("Wait for the current channel change to finish.".into());
        }
        let target = ch.target.clone();
        let demo = matches!(target.binding, Binding::Preview);
        if matches!(op, Operation::Resize | Operation::RestoreCount) {
            if demo || !ch.adjustable || inventory.bridge != Bridge::Managed {
                return Err("This server manages its own channel lengths.".into());
            }
            let count = if op == Operation::RestoreCount {
                self.previous_count(inventory)
                    .ok_or("The previous count is unavailable.")?
            } else {
                ch.validate(&self.layout()?, true)?
            };
            if ch.configured == Some(count) || count > ch.limit || count < ch.min {
                return Err("Check the channel limits and current count.".into());
            }
            return Ok(Command::Resize {
                target,
                count,
                confirmed: true,
            });
        }
        if op == Operation::Save {
            if ch.fixed_native() {
                return Err("The motherboard sets its own LED layout.".into());
            }
            let layout = self.layout()?;
            ch.validate(&layout, false)?;
            return Ok(Command::Save {
                target,
                layout,
                confirmed: true,
            });
        }
        if demo {
            return Err("Preview keeps its sample outputs.".into());
        }
        if op == Operation::Restore && ch.dismissed {
            return Ok(Command::SetUnused {
                target,
                unused: false,
            });
        }
        if !ch.dismissed && ch.blocked.is_none() {
            if op == Operation::Include && ch.configured != Some(0) {
                return Ok(Command::Include(target));
            }
            if op == Operation::Unused {
                return Ok(Command::SetUnused {
                    target,
                    unused: true,
                });
            }
        }
        Err("Review the current output before making changes.".into())
    }
}

#[derive(Default)]
pub struct State {
    draft: Option<Draft>,
    error: Option<String>,
    network_help: bool,
    outputs_open: bool,
}

impl State {
    pub(crate) fn refresh(&mut self, snapshot: &EngineSnapshot) {
        let inventory = &snapshot.led_setup;
        let Some(draft) = self.draft.as_mut() else {
            if let Some(ch) = preferred(inventory) {
                self.draft = Some(Draft::new(snapshot, ch));
            }
            return;
        };
        if snapshot.checking_leds.as_deref() == Some(&draft.target.id)
            && draft.test_started.is_some()
        {
            draft.test_seen = true;
        }
        // Only carry the unsaved diagram across our own verified readback.
        // An unrelated rescan cannot press Confirm on a replacement device.
        if let Some((from, to)) = draft.submitted {
            match &inventory.change {
                Change::Verified {
                    id,
                    count,
                    previous,
                    ..
                } if id == &draft.target.id && *previous == from && *count == to => {
                    let mut matches = inventory.channels.iter().filter(|ch| &ch.target.id == id);
                    if let Some(ch) = matches.next()
                        && matches.next().is_none()
                        && ch.configured == Some(to)
                        && ch.blocked.is_none()
                        && !ch.dismissed
                    {
                        draft.target = ch.target.clone();
                        draft.original_count = ch.configured;
                        draft.submitted = None;
                        draft.review = None;
                        self.error = None;
                    }
                }
                Change::Failed { id, .. } if id == &draft.target.id => draft.submitted = None,
                _ => {}
            }
        }
        if let Some((_, reviewed)) = &draft.review
            && (inventory.change.pending() || draft.resolve(inventory).ok() != Some(reviewed))
        {
            draft.review = None;
            self.error = Some("The output changed. Review it again before confirming.".into());
        }
    }
}

fn rank(ch: &Channel) -> u8 {
    if ch.needs_route() {
        0
    } else if ch.dismissed {
        5
    } else if ch.blocked.is_some() {
        4
    } else if ch.needs_setup() && ch.adjustable {
        0
    } else if ch.needs_setup() {
        1
    } else if ch.deliberate_zero {
        3
    } else {
        2
    }
}

pub(crate) fn preferred(inventory: &Inventory) -> Option<&Channel> {
    inventory.channels.iter().min_by_key(|ch| rank(ch))
}

pub(crate) fn for_sdk(inventory: &Inventory, index: u32) -> Option<&Channel> {
    inventory.channels.iter()
        .filter(|ch| matches!(ch.target.binding, Binding::OpenRgb {controller,..} if controller == index))
        .min_by_key(|ch| rank(ch))
}

pub(crate) fn for_native<'a>(inventory: &'a Inventory, id: &str) -> Option<&'a Channel> {
    inventory
        .channels
        .iter()
        .filter(|ch| matches!(&ch.target.binding, Binding::Native {device_id} if device_id == id))
        .min_by_key(|ch| rank(ch))
}

pub(crate) fn for_layout<'a>(inventory: &'a Inventory, id: &str) -> Option<&'a Channel> {
    let mut matching = inventory.channels.iter().filter(|ch| ch.layout_id() == id);
    let channel = matching.next()?;
    (matching.next().is_none() && !channel.dismissed && channel.blocked.is_none())
        .then_some(channel)
}

pub(crate) fn close(app: &mut AirglowApp) {
    if app.channel_setup.take().is_some() {
        app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
    }
}

pub fn update(app: &mut AirglowApp, action: Action) -> Task<Message> {
    if app.tab != crate::Tab::Devices {
        return Task::none();
    }
    if matches!(action, Action::Open | Action::OpenAt(_)) && app.report.is_none() {
        let mut state = State::default();
        if let Action::OpenAt(target) = action {
            match app.snapshot.led_setup.resolve(&target) {
                Ok(ch) => state.draft = Some(Draft::new(&app.snapshot, ch)),
                Err(why) => {
                    app.show_toast(why, 0xffbb78);
                    return Task::none();
                }
            }
        } else {
            state.refresh(&app.snapshot);
        }
        app.channel_setup = Some(state);
        return Task::none();
    }
    let Some(state) = app.channel_setup.as_mut() else {
        return Task::none();
    };
    state.error = None;
    let inventory = &app.snapshot.led_setup;
    match action {
        Action::Back if state.outputs_open => state.outputs_open = false,
        Action::Back if state.network_help => state.network_help = false,
        Action::Outputs => {
            state.outputs_open = !state.outputs_open;
            state.network_help = false;
            if let Some(d) = state.draft.as_mut() {
                d.review = None;
                d.search = None;
            }
            app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
        }
        Action::Back => {
            if let Some(draft) = state.draft.as_mut()
                && (draft.review.take().is_some() || draft.search.take().is_some())
            {
                return Task::none();
            }
            close(app);
        }
        Action::NetworkHelp => {
            state.outputs_open = false;
            state.network_help = !state.network_help;
            if let Some(d) = state.draft.as_mut() {
                d.review = None;
                d.search = None;
            }
            app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
        }
        Action::Select(target) => {
            state.outputs_open = false;
            state.network_help = false;
            if let Ok(ch) = inventory.resolve(&target) {
                state.draft = Some(Draft::new(&app.snapshot, ch));
            } else {
                state.error =
                    Some("That output is unavailable or has a duplicate identity.".into());
            }
            app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
        }
        Action::Rescan => {
            if !crate::launch_flags().preview && !inventory.change.pending() {
                if let Some(d) = state.draft.as_mut() {
                    d.review = None;
                    d.submitted = None;
                }
                app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
                return app.update(Message::RescanHardware);
            }
        }
        Action::Stop => {
            if let Some(d) = state.draft.as_mut() {
                d.test_started = None;
                d.test_seen = false;
            }
            app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
        }
        other => {
            let Some(draft) = state.draft.as_mut() else {
                return Task::none();
            };
            if matches!(
                other,
                Action::Check
                    | Action::Profile(_)
                    | Action::Custom(_)
                    | Action::Units(_)
                    | Action::Leds(_)
                    | Action::Mirror(_)
                    | Action::Confirm
            ) {
                draft.test_started = None;
                draft.test_seen = false;
            }
            let current = other.clone();
            let review = draft.review.take();
            let result: Result<Option<Command>, String> = (|| {
                match other {
                    Action::PickPart => draft.search = Some(String::new()),
                    Action::Query(q) => draft.search = Some(q.chars().take(80).collect()),
                    Action::Profile(id) => draft.set_part(id),
                    Action::Custom(ring) => {
                        draft.profile = None;
                        draft.ring = ring;
                        draft.search = None;
                        draft.mirrored = None;
                    }
                    Action::Units(s) => draft.units = number(s)?,
                    Action::Leds(s) if draft.profile.is_none() => draft.leds = number(s)?,
                    Action::Mirror(m) => draft.mirrored = Some(m),
                    Action::Cancel => draft.search = None,
                    Action::Review(op) => {
                        draft.command(inventory, op)?;
                        draft.review = Some((op, draft.resolve(inventory)?.clone()));
                    }
                    Action::Confirm => {
                        let (op, reviewed) =
                            review.ok_or("Review this change before confirming.")?;
                        if draft.resolve(inventory)? != &reviewed {
                            return Err("The output changed. Review this change again.".into());
                        }
                        let command = draft.command(inventory, op)?;
                        if let Command::Resize { count, .. } = &command {
                            if crate::launch_flags().preview {
                                return Err("Hardware setup is unavailable in Preview.".into());
                            }
                            draft.submitted = Some((reviewed.configured.unwrap_or(0), *count));
                        }
                        return Ok(Some(command));
                    }
                    Action::Check => {
                        let layout = draft.layout()?;
                        let channel = draft.resolve(inventory)?;
                        if channel.paused() {
                            return Err(
                                "Add or restore the active outputs before running a check.".into(),
                            );
                        }
                        channel.validate(&layout, false)?;
                        draft.test_started = Some(Instant::now());
                        return Ok(Some(Command::Check {
                            target: draft.target.clone(),
                            layout,
                        }));
                    }
                    _ => {}
                }
                Ok(None)
            })();
            match result {
                Err(why) => state.error = Some(why),
                Ok(Some(command)) => {
                    app.send_engine(EngineCommand::LightingSetup(command));
                }
                Ok(None)
                    if app.snapshot.checking_leds.is_some()
                        && !matches!(current, Action::Review(_) | Action::Cancel) =>
                {
                    app.send_engine(EngineCommand::LightingSetup(Command::StopCheck));
                }
                Ok(None) => {}
            }
        }
    }
    Task::none()
}

fn number(value: String) -> Result<String, String> {
    if value.len() > 4 || !value.bytes().all(|v| v.is_ascii_digit()) {
        Err("Use whole numbers only.".into())
    } else {
        Ok(value)
    }
}

/// A connection, a mode request and a visual confirmation are separate facts.
pub(crate) fn controller_summary(
    snap: &EngineSnapshot,
    ctrl: &OpenRgbControllerInfo,
) -> (String, &'static str, bool) {
    let Some(meta) = snap
        .openrgb_meta
        .iter()
        .find(|meta| meta.index == ctrl.index)
    else {
        return (
            "Waiting for a fresh controller list".into(),
            "Detected",
            false,
        );
    };
    if meta.link.native_owned {
        return (
            "Lighting is handled by the USB driver".into(),
            "Native USB",
            true,
        );
    }
    if meta.link.ambiguous {
        return (
            "Several devices share this identity".into(),
            "Check device",
            false,
        );
    }
    if let Some(lan) = meta.network_lighting() {
        return (
            format!("{} · {} color slots", lan.provider.label(), lan.positions),
            "Network",
            true,
        );
    }
    let channels = || {
        snap.led_setup.channels.iter().filter(|ch| matches!(ch.target.binding, Binding::OpenRgb {controller,..} if controller == ctrl.index))
    };
    if channels().any(|ch| ch.paused()) {
        return (
            "Lighting paused · Add or restore each active output".into(),
            "Paused",
            false,
        );
    }
    if channels().any(|ch| ch.needs_setup() && ch.adjustable) {
        return ("Detected · Set up LEDs".into(), "Setup", false);
    }
    if channels().any(Channel::needs_setup) {
        return (
            "Set the channel length in OpenRGB, then rescan".into(),
            "Setup",
            false,
        );
    }
    if channels().all(|ch| ch.dismissed || ch.deliberate_zero) && channels().next().is_some() {
        return ("All outputs are unused or removed".into(), "Unused", false);
    }
    if ctrl.led_count == 0 {
        if let Some(reason) = channels().find_map(|ch| ch.blocked.clone()) {
            return (reason, "No live LEDs", false);
        }
        if channels().any(|ch| !ch.dismissed && !ch.deliberate_zero) {
            return (
                channels().next().unwrap().backend_note.clone(),
                "No live LEDs",
                false,
            );
        }
        return (
            "The controller reports no lighting zones".into(),
            "Detected",
            false,
        );
    }
    (
        format!("{} · {} LEDs", meta.link.mode.label(), ctrl.led_count),
        "Detected",
        true,
    )
}
