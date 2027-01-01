//! Describe the physical accessories on each output separately from the controller.
//! Discovery never sends an LED count. User-confirmed layouts only change local
//! rendering. A change to a managed OpenRGB profile is a separate transaction.
use crate::{
    catalog::{self, Shape},
    config::{AppConfig, ZoneConfig},
    devices::{self, HidControllerSpec},
    geometry::{self, MAX_ZONE_FANS, MAX_ZONE_LEDS_PER_FAN, MAX_ZONE_STRIP_LEDS, ZoneLayout},
    openrgb::{OpenRgbControllerMeta, OpenRgbZoneType},
};
mod routes;
use routes::{Edit, preflight};
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessoryLayout {
    /// A reviewed component key, or None for a custom count.
    pub profile: Option<String>,
    pub ring: bool,
    pub leds: usize,
    pub units: usize,
    pub mirrored: bool,
}

/// Optional rendering metadata must not prevent the rest of a valid profile
/// (especially its fan assignments) from loading after an incompatible edit.
/// AppConfig::normalize also checks each surviving entry against its zone.
pub(crate) fn read_accessories<'de, D>(
    input: D,
) -> Result<std::collections::BTreeMap<String, AccessoryLayout>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let serde_json::Value::Object(entries) = serde_json::Value::deserialize(input)? else {
        return Ok(Default::default());
    };
    Ok(entries
        .into_iter()
        .filter_map(|(id, raw)| {
            let layout: AccessoryLayout = serde_json::from_value(raw).ok()?;
            layout.positions().ok()?;
            Some((id, layout))
        })
        .take(crate::config::MAX_CONFIG_ZONES)
        .collect())
}

impl AccessoryLayout {
    /// Only a reviewed physical map can change positions. Counts alone
    /// retain the ordinary illustrative ring or strip geometry.
    pub fn physical_map(&self) -> Option<catalog::PhysicalLayout> {
        let part = catalog::component(self.profile.as_deref()?)?;
        let layout = part.layout?;
        (part.leds == self.leds
            && (part.shape == Shape::Ring) == self.ring
            && layout.order.len() == self.leds)
            .then_some(layout)
    }

    pub fn from_zone(zone: &ZoneConfig) -> Option<Self> {
        let (ring, leds, units) = match zone.layout {
            ZoneLayout::Fans {
                fans, leds_per_fan, ..
            } => (true, leds_per_fan, fans),
            ZoneLayout::Strip { leds, .. } => (false, leds, 1),
            ZoneLayout::Matrix { .. } => return None,
        };
        Some(Self {
            profile: None,
            ring,
            leds,
            units,
            mirrored: false,
        })
    }

    pub fn positions(&self) -> Result<usize, String> {
        if let Some(id) = &self.profile {
            let part =
                catalog::component(id).ok_or("Select a current profile or use a custom count.")?;
            if self.ring != (part.shape == Shape::Ring) || part.leds != self.leds {
                return Err("The profile changed. Select the component again.".into());
            }
        }
        if !(1..=MAX_ZONE_FANS).contains(&self.units) {
            return Err(format!("Choose 1 to {MAX_ZONE_FANS} parts."));
        }
        let max = if self.ring {
            MAX_ZONE_LEDS_PER_FAN
        } else {
            MAX_ZONE_STRIP_LEDS
        };
        if !(1..=max).contains(&self.leds) {
            return Err(format!("Enter 1 to {max} LEDs per part."));
        }
        let total = self
            .leds
            .checked_mul(if self.mirrored { 1 } else { self.units })
            .ok_or("LED count is too large.")?;
        if total > MAX_ZONE_STRIP_LEDS {
            return Err(format!(
                "Airglow supports up to {MAX_ZONE_STRIP_LEDS} positions on this output."
            ));
        }
        Ok(total)
    }

    pub fn matches(&self, zone: &ZoneConfig) -> bool {
        let Ok(total) = self.positions() else {
            return false;
        };
        match zone.layout {
            ZoneLayout::Strip { leds, .. } => !self.ring && leds == total,
            ZoneLayout::Fans {
                fans, leds_per_fan, ..
            } => self.ring && leds_per_fan == self.leds && fans == total / self.leds,
            ZoneLayout::Matrix { .. } => false,
        }
    }

    pub fn apply_to(&self, zone: &mut ZoneConfig) -> Result<(), String> {
        let count = self.positions()?;
        let (x, y) = zone.layout.center();
        let (angle, reverse, length, size) = match zone.layout {
            ZoneLayout::Strip {
                angle,
                reverse,
                length,
                ..
            } => (angle, reverse, length, 0.21),
            ZoneLayout::Fans {
                angle,
                reverse,
                size,
                ..
            } => (angle, reverse, 0.5, size),
            ZoneLayout::Matrix { .. } => {
                return Err("Use the existing matrix layout for this device.".into());
            }
        };
        zone.layout = if self.ring {
            ZoneLayout::Fans {
                fans: count / self.leds,
                leds_per_fan: self.leds,
                x,
                y,
                angle,
                size,
                reverse,
            }
        } else {
            ZoneLayout::Strip {
                leds: count,
                x,
                y,
                angle,
                length,
                reverse,
            }
        };
        zone.layout.normalize();
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bridge {
    #[default]
    Offline,
    Checking,
    Managed,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    Preview,
    Native {
        device_id: String,
    },
    OpenRgb {
        controller: u32,
        zone: usize,
        session: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub binding: Binding,
}

#[derive(Debug, Clone)]
pub enum Action {
    /// Only this action can request an SDK change. Saving the local diagram
    /// and checking the lights can never implicitly resize a controller.
    Resize {
        target: Target,
        count: usize,
        confirmed: bool,
    },
    Save {
        target: Target,
        layout: AccessoryLayout,
        confirmed: bool,
    },
    Check {
        target: Target,
        layout: AccessoryLayout,
    },
    StopCheck,
    SetUnused {
        target: Target,
        unused: bool,
    },
    /// A native or SDK sibling left out of a previous discovery pass.
    Include(Target),
}

pub(crate) enum Effect {
    Resize(Box<crate::openrgb::OpenRgbResizeRequest>),
    Updated(&'static str),
    Check(LightCheck),
    Stop,
}

/// Remove a zone from the general Devices list. Some of these outputs have
/// no editable LED layout, but they still participate in the streaming plan.
pub(crate) fn remove_zone(
    config: &mut AppConfig,
    index: usize,
    hid: &[HidControllerSpec],
    controllers: &[OpenRgbControllerMeta],
    change: &Change,
) -> Result<ZoneConfig, String> {
    if change.pending() {
        return Err("Wait for OpenRGB to finish the current change.".into());
    }
    let id = &config
        .zones
        .get(index)
        .ok_or("The selected zone changed.")?
        .id;
    if config.zones.iter().filter(|z| &z.id == id).count() != 1 {
        return Err("Several zones have this ID. Check the saved layout first.".into());
    }
    let dismissal = routes::plan_removal(id, config, hid, controllers)?;
    let removed = config.remove_layout_zone(index);
    config.scene.zone_overrides.remove(&removed.id);
    if let Some(physical) = dismissal {
        config.dismiss_zone_id(&physical);
        config.scene.zone_overrides.remove(&physical);
    }
    Ok(removed)
}

/// All editor commands resolve the *current* physical binding. An editor
/// left open across a rescan cannot target the next controller in that slot.
pub(crate) fn apply(
    action: Action,
    config: &mut AppConfig,
    inventory: &Inventory,
    hid: &[HidControllerSpec],
    controllers: &[OpenRgbControllerMeta],
    now: Instant,
) -> Result<Effect, String> {
    if matches!(action, Action::StopCheck) {
        return Ok(Effect::Stop);
    }
    if inventory.change.pending() {
        return Err("Wait for OpenRGB to finish the current change.".into());
    }
    let target = match &action {
        Action::Resize { target, .. }
        | Action::Check { target, .. }
        | Action::Save { target, .. }
        | Action::SetUnused { target, .. }
        | Action::Include(target) => target,
        Action::StopCheck => unreachable!(),
    };
    let channel = inventory.resolve(target)?;
    let id = &channel.target.id;
    let saved = channel.layout_id();
    if !matches!(action, Action::SetUnused { unused: false, .. })
        && (channel.dismissed || config.dismissed_zone_ids.contains(id))
    {
        return Err("This output was removed. Restore it first.".into());
    }
    let find = |config: &AppConfig| -> Result<usize, String> {
        let mut zones = config
            .zones
            .iter()
            .enumerate()
            .filter(|(_, z)| &z.id == saved);
        let (index, _) = zones.next().ok_or("Add the channel to the layout first.")?;
        if zones.next().is_some() {
            return Err("This output has duplicate routes. Check the layout.".into());
        }
        Ok(index)
    };
    match action {
        Action::Resize {
            confirmed, count, ..
        } => {
            if !confirmed
                || !channel.adjustable
                || inventory.bridge != Bridge::Managed
                || channel.blocked.is_some()
            {
                return Err("Confirm an adjustable output on the bundled service.".into());
            }
            if count > channel.limit || count < channel.min || channel.configured == Some(count) {
                return Err("Check the output length and controller limits.".into());
            }
            if count > 0
                && config.zones.len() >= crate::config::MAX_CONFIG_ZONES
                && find(config).is_err()
            {
                return Err("Free a zone in the layout before adding this output.".into());
            }
            let Binding::OpenRgb {
                controller,
                zone,
                session,
            } = channel.target.binding
            else {
                return Err("Only OpenRGB outputs need this step.".into());
            };
            let meta = controllers
                .iter()
                .find(|c| {
                    c.index == controller && c.link.session_id == session && c.zone_id(zone) == *id
                })
                .ok_or("The controller changed. Rescan and review the channel.")?;
            meta.resize_support(zone)?;
            preflight(channel, config, hid, controllers, Edit::Resize(count))?;
            Ok(Effect::Resize(Box::new(
                crate::openrgb::OpenRgbResizeRequest {
                    controller: meta.clone(),
                    zone_index: zone,
                    led_count: count,
                    confirmed,
                },
            )))
        }
        Action::Save {
            layout, confirmed, ..
        } => {
            if channel.fixed_native() {
                return Err("The motherboard sets its own LED layout.".into());
            }
            if !confirmed {
                return Err("Confirm that the layout matches your connected parts.".into());
            }
            channel.validate(&layout, false)?;
            let index = find(config)?;
            layout.apply_to(&mut config.zones[index])?;
            config.accessories.insert(saved.clone(), layout);
            Ok(Effect::Updated("Saved the local lighting layout."))
        }
        Action::Check { layout, target } => {
            if channel.paused() {
                return Err(
                    "Add or restore every active output on this controller before checking lights."
                        .into(),
                );
            }
            preflight(channel, config, hid, controllers, Edit::Check)?;
            let positions = channel.validate(&layout, false)?;
            let zone = &config.zones[find(config)?];
            if !zone.enabled || !config.scene.on || config.scene.brightness == 0 {
                return Err("Turn on lighting and enable this zone before testing.".into());
            }
            Ok(Effect::Check(LightCheck {
                layout_id: saved.clone(),
                target,
                positions,
                start: now,
            }))
        }
        Action::SetUnused { unused: true, .. } => {
            if channel.blocked.is_some() || matches!(channel.target.binding, Binding::Preview) {
                return Err("This output cannot be removed here.".into());
            }
            preflight(channel, config, hid, controllers, Edit::Remove)?;
            if config.zones.iter().any(|z| &z.id == saved) {
                config.remove_layout_zone(find(config)?);
            }
            config.scene.zone_overrides.remove(saved);
            config.scene.zone_overrides.remove(id);
            config.dismiss_zone_id(id);
            Ok(Effect::Updated("Airglow will leave this output unused."))
        }
        Action::SetUnused { unused: false, .. } => {
            if let Binding::OpenRgb {
                controller,
                zone,
                session,
            } = channel.target.binding
            {
                let meta = controllers
                    .iter()
                    .find(|c| {
                        c.index == controller
                            && c.link.session_id == session
                            && c.zone_id(zone) == *id
                    })
                    .ok_or("The controller changed. Review it again.")?;
                let active: Vec<_> = config.zones.iter().map(|z| z.id.clone()).collect();
                let restore = meta.restorable_dismissals(
                    zone,
                    &config.dismissed_zone_ids,
                    controllers,
                    &active,
                )?;
                config
                    .dismissed_zone_ids
                    .retain(|other| !restore.contains(other));
            } else {
                if !config.dismissed_zone_ids.contains(id) {
                    return Err("This output has not been removed.".into());
                }
                config.dismissed_zone_ids.retain(|other| other != id);
            }
            Ok(Effect::Updated(
                "Restored this output. Other unused outputs are unchanged.",
            ))
        }
        Action::Include(_) => {
            if channel.blocked.is_some()
                || channel.configured == Some(0)
                || config.zones.iter().any(|z| &z.id == saved || &z.id == id)
            {
                return Err("Select an available output with a nonzero LED count.".into());
            }
            let mut zone = geometry::discover_hardware_zones(
                hid,
                controllers,
                &config.zones,
                &config.dismissed_zone_ids,
            )
            .into_iter()
            .find(|z| &z.id == id)
            .ok_or("The current inventory has no matching route. Rescan first.")?;
            zone.id = preflight(channel, config, hid, controllers, Edit::Include)?;
            let samples = geometry::is_sample_case_zones(&config.zones);
            if !samples && config.zones.len() >= crate::config::MAX_CONFIG_ZONES {
                return Err("The layout has no free zone slots.".into());
            }
            if samples {
                config.zones.clear();
                config.accessories.clear();
                config.scene.zone_overrides.clear();
            }
            config.zones.push(zone);
            config.place_discovered(1, samples, controllers);
            Ok(Effect::Updated("Added this output to the layout."))
        }
        Action::StopCheck => Ok(Effect::Stop),
    }
}

/// Some controllers only apply colors reliably as a single transaction.
/// Missing outputs stay visible and can still be added to the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Independent,
    Complete,
    Missing,
    WaitingForSibling,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub target: Target,
    /// Set only when an older layout key differs from the hardware key.
    route_alias: Option<String>,
    pub controller: String,
    pub output: String,
    pub usb: Option<(u16, u16)>,
    pub configured: Option<usize>,
    pub network: Option<crate::openrgb::OpenRgbNetworkLighting>,
    pub coverage: Coverage,
    pub limit: usize,
    pub min: usize,
    pub adjustable: bool,
    pub external_editor: bool,
    pub backend_note: String,
    pub mode: String,
    pub segments: Vec<String>,
    pub blocked: Option<String>,
    pub dismissed: bool,
    pub deliberate_zero: bool,
}

impl Channel {
    pub fn fixed_native(&self) -> bool {
        matches!(self.target.binding, Binding::Native { .. }) && self.configured.is_some()
    }

    pub fn paused(&self) -> bool {
        matches!(
            self.coverage,
            Coverage::Missing | Coverage::WaitingForSibling
        )
    }

    pub fn needs_route(&self) -> bool {
        self.coverage == Coverage::Missing && self.blocked.is_none()
    }

    pub fn layout_id(&self) -> &String {
        self.route_alias.as_ref().unwrap_or(&self.target.id)
    }

    pub fn needs_setup(&self) -> bool {
        !self.dismissed
            && !self.deliberate_zero
            && self.blocked.is_none()
            && self.configured == Some(0)
            && (self.adjustable || self.external_editor)
    }

    pub fn status(&self) -> &'static str {
        if self.dismissed {
            "Removed"
        } else if self.blocked.is_some() {
            "Unavailable"
        } else if self.needs_route() {
            "Add to layout"
        } else if self.paused() {
            "Paused"
        } else if self.deliberate_zero {
            "Unused"
        } else if self.configured == Some(0) && self.adjustable {
            "Set up LEDs"
        } else if self.configured == Some(0) && self.external_editor {
            "Set in OpenRGB"
        } else if self.configured == Some(0) {
            "No live LEDs"
        } else if matches!(self.target.binding, Binding::Preview) {
            "Sample"
        } else {
            "Layout"
        }
    }

    pub fn validate(&self, layout: &AccessoryLayout, allow_resize: bool) -> Result<usize, String> {
        if self.dismissed {
            return Err("This output was removed. Restore it first.".into());
        }
        if let Some(why) = &self.blocked {
            return Err(why.clone());
        }
        let count = layout.positions()?;
        if self.fixed_native()
            && (layout.ring || layout.units != 1 || layout.profile.is_some() || layout.mirrored)
        {
            return Err("Onboard lights use the motherboard's fixed layout.".into());
        }
        if let Some(current) = self.configured
            && current != count
            && (!allow_resize || !self.adjustable)
        {
            return Err(if self.adjustable {
                "Apply the new LED count to OpenRGB first.".into()
            } else if current == 0 {
                self.backend_note.clone()
            } else if !self.external_editor {
                format!("This output is fixed at {current} positions. Match the reported length.")
            } else {
                format!(
                    "This output currently has {current} positions. Match that count or change it in OpenRGB, then rescan."
                )
            });
        }
        if count > self.limit || count < self.min {
            return Err(format!(
                "Use {} to {} positions on this output.",
                self.min.max(1),
                self.limit
            ));
        }
        Ok(count)
    }
}

/// Keep pending, verified and failed writes visible until the owner can read
/// the result. No status is converted into an automatic resize request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Idle,
    Applying {
        id: String,
        count: usize,
    },
    Verified {
        id: String,
        count: usize,
        previous: usize,
        session: u64,
    },
    Failed {
        id: String,
        message: String,
    },
}
impl Change {
    pub fn pending(&self) -> bool {
        matches!(self, Self::Applying { .. })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub channels: Vec<Channel>,
    pub bridge: Bridge,
    pub change: Change,
}

impl Inventory {
    pub fn resolve(&self, target: &Target) -> Result<&Channel, String> {
        let mut found = self.channels.iter().filter(|c| c.target.id == target.id);
        let ch = found
            .next()
            .ok_or("The output disconnected. Rescan and select it again.")?;
        if found.next().is_some() || ch.target.binding != target.binding {
            return Err("The output changed. Review it again before continuing.".into());
        }
        Ok(ch)
    }
    pub fn build(
        config: &AppConfig,
        hid: &[HidControllerSpec],
        controllers: &[OpenRgbControllerMeta],
        bridge: Bridge,
        change: Change,
        preview: bool,
    ) -> Self {
        // A recovery offer is valid only on the exact inventory that
        // acknowledged the change, never after reconnect or endpoint edits.
        let change = match change {
            Change::Verified {
                ref id,
                count,
                session,
                ..
            } if bridge != Bridge::Managed
                || session == 0
                || !controllers.iter().any(|meta| {
                    meta.link.session_id == session
                        && meta
                            .zones
                            .iter()
                            .any(|zone| zone.led_count == count && meta.zone_id(zone.index) == *id)
                }) =>
            {
                Change::Idle
            }
            other => other,
        };
        let mut result = Self {
            channels: Vec::new(),
            bridge,
            change,
        };
        let channels = &mut result.channels;
        let ids: Vec<_> = config.zones.iter().map(|z| z.id.clone()).collect();
        let dismissed = &config.dismissed_zone_ids;
        if preview {
            for zone in &config.zones {
                if matches!(zone.layout, ZoneLayout::Matrix { .. }) {
                    continue;
                }
                channels.push(Channel {
                    target: Target { id: zone.id.clone(), binding: Binding::Preview },
                    route_alias: None,
                    controller: "Sample PC".into(),
                    output: zone.name.clone(),
                    usb: None,
                    configured: None,
                    network: None,
                    coverage: Coverage::Independent,
                    limit: MAX_ZONE_STRIP_LEDS,
                    min: 1,
                    adjustable: false,
                    external_editor: false,
                    mode: "Preview".into(),
                    segments: vec![],
                    blocked: None,
                    dismissed: false,
                    deliberate_zero: false,
                    backend_note: "This sample uses a separate profile. No hardware commands are sent.".into(),
                });
            }
            return result;
        }
        let native: Vec<_> = hid
            .iter()
            .filter(|s| s.online && s.rgb_channels > 0)
            .map(|s| (s.vid, s.pid))
            .collect();
        for (spec, prefix) in hid
            .iter()
            .zip(devices::native_zone_prefixes(hid, &ids, dismissed))
        {
            let Some(prefix) = prefix else { continue };
            for output in spec.lighting_outputs(&prefix) {
                let id = output.id;
                let removed = dismissed.contains(&id);
                let configured = output.fixed.then_some(output.initial_leds);
                let note = if output.fixed {
                    "These lights are built into the motherboard. Several LEDs may share one color."
                } else {
                    "Set the number of addressable LEDs for Airglow. Fan speed is controlled separately."
                };
                channels.push(Channel {
                    target: Target { id, binding: Binding::Native { device_id: spec.id.clone() } },
                    route_alias: None,
                    controller: spec.name.clone(),
                    output: output.label,
                    usb: Some((spec.vid,spec.pid)),
                    configured,
                    network: None,
                    coverage: Coverage::Independent,
                    limit: output.limit,
                    min: configured.unwrap_or(1),
                    adjustable: false,
                    external_editor: false,
                    mode: "Native USB".into(),
                    segments: vec![],
                    blocked: None,
                    dismissed: removed,
                    deliberate_zero: false,
                    backend_note: note.into(),
                });
            }
        }
        let active = routes::routes(controllers, &native, &ids, dismissed);
        for (slot, ctrl) in controllers.iter().enumerate() {
            let native_owned = ctrl.link.native_owned || ctrl.matches_native_hid(&native);
            let network = ctrl.network_lighting();
            let coupled = ctrl.requires_full_frame();
            let paused = coupled
                && ctrl.zones.iter().any(|z| z.led_count > 0)
                && !ctrl
                    .has_full_route(active.keys().filter_map(|&(s, n)| (s == slot).then_some(n)));
            let razer_removed = ctrl.usb_vid_pid == Some((0x1532, 0x0f1f))
                && ctrl.zones.iter().any(|z| {
                    dismissed
                        .iter()
                        .any(|id| ctrl.matches_zone_dismissal(z.index, id))
                });
            for z in &ctrl.zones {
                let coverage = if !coupled {
                    Coverage::Independent
                } else if !paused {
                    Coverage::Complete
                } else if z.led_count > 0 && !active.contains_key(&(slot, z.index)) {
                    Coverage::Missing
                } else {
                    Coverage::WaitingForSibling
                };
                let id = ctrl.zone_id(z.index);
                let removed = dismissed
                    .iter()
                    .any(|key| ctrl.matches_zone_dismissal(z.index, key));
                let route = routes::saved_id(slot, z.index, controllers, &ids, &active);
                let blocked = if native_owned {
                    Some(
                        "Airglow already owns this lighting output through its native USB driver."
                            .into(),
                    )
                } else if ctrl.link.ambiguous {
                    Some("Several connections have the same identity. Check the controller and rescan.".into())
                } else if let Err(why) = &route {
                    Some(why.clone())
                } else if z.effects_only() {
                    Some("The size only affects firmware effects. There is no adjustable live layout.".into())
                } else if z.zone_type == OpenRgbZoneType::Matrix || !z.matrix_map.is_empty() {
                    Some("OpenRGB supplies a matrix map. Edit its position in Lighting.".into())
                } else if z.led_count > MAX_ZONE_STRIP_LEDS {
                    Some(format!(
                        "This channel is longer than Airglow’s {MAX_ZONE_STRIP_LEDS}-position editor."
                    ))
                } else if z.led_count == 0 && !z.is_resizable() {
                    Some("This output reports no LEDs and has no manual size control. Check its firmware or connection.".into())
                } else {
                    None
                };
                let limit = ctrl.resize_limit(z.index);
                let adjustable = bridge == Bridge::Managed
                    && limit.is_ok()
                    && blocked.is_none()
                    && !removed
                    && !razer_removed
                    && (!paused
                        || coverage == Coverage::Missing
                            && ctrl.zones.iter().all(|other| {
                                other.index == z.index
                                    || other.led_count == 0
                                    || active.contains_key(&(slot, other.index))
                            }));
                let note = if razer_removed && bridge == Bridge::Managed && z.is_resizable() {
                    "This Razer controller changes all lengths together. Restore its removed outputs before changing a count.".into()
                } else if !z.is_resizable() {
                    "OpenRGB sets this count. Keep the existing length.".into()
                } else if !ctrl.remote_sdk && bridge == Bridge::External && cfg!(windows) {
                    "Airglow could not verify the bundled service. If you use it, choose Repair full install in Settings and rescan. For your own server, save the length in OpenRGB’s zone editor and rescan here.".into()
                } else if ctrl.remote_sdk || bridge == Bridge::External {
                    "Use the zone editor on the computer running this OpenRGB server. Set the channel length there, save it and rescan here.".into()
                } else if bridge != Bridge::Managed {
                    "Waiting for the lighting service and its private profile.".into()
                } else if let Err(why) = &limit {
                    why.clone()
                } else {
                    "A count change updates the bundled OpenRGB profile. Confirm the wiring and channel limit first.".into()
                };
                channels.push(Channel {
                    target: Target {
                        id,
                        binding: Binding::OpenRgb {
                            controller: ctrl.index,
                            zone: z.index,
                            session: ctrl.link.session_id,
                        },
                    },
                    route_alias: route.ok().flatten(),
                    controller: network
                        .map(|info| info.provider.label().to_owned())
                        .unwrap_or_else(|| ctrl.name.clone()),
                    network,
                    coverage,
                    output: if network.is_some() || z.name.trim().is_empty() {
                        format!("Output {}", z.index + 1)
                    } else {
                        z.name.clone()
                    },
                    usb: ctrl.usb_vid_pid,
                    configured: Some(z.led_count),
                    min: if adjustable { z.leds_min } else { z.led_count },
                    limit: if adjustable {
                        limit.unwrap_or(0)
                    } else {
                        z.led_count
                    },
                    adjustable,
                    external_editor: z.is_resizable()
                        && (ctrl.remote_sdk || bridge == Bridge::External),
                    backend_note: network.map_or(note, |info| info.guidance.to_owned()),
                    mode: ctrl.link.mode.label().into(),
                    segments: if network.is_some() {
                        Vec::new()
                    } else {
                        z.setup
                            .segments
                            .iter()
                            .map(|s| format!("{} · {} LEDs", s.name, s.led_count))
                            .collect()
                    },
                    blocked,
                    dismissed: removed,
                    deliberate_zero: z.led_count == 0 && z.manually_configured(),
                });
            }
        }
        routes::label_units(channels);
        result
    }
}

pub const CHECK_DURATION: Duration = Duration::from_secs(6);
pub(crate) struct LightCheck {
    pub target: Target,
    pub layout_id: String,
    pub start: Instant,
    pub positions: usize,
}

impl LightCheck {
    /// A dim, moving white point leaves two independently identifiable ends.
    /// The caller restores the normal scene when the check expires.
    pub fn paint(&self, now: Instant, colors: &mut Vec<[u8; 3]>) {
        colors.clear();
        let n = self.positions;
        if n == 0 || n > MAX_ZONE_STRIP_LEDS {
            return;
        }
        colors.resize(n, [0, 0, 0]);
        let ms = now.saturating_duration_since(self.start).as_millis() as usize;
        if n == 1 {
            colors[0] = if ms < 3000 { [0, 92, 0] } else { [0, 22, 112] };
        } else {
            colors[0] = [0, 92, 0];
            colors[n - 1] = [0, 22, 112];
            if n > 2 && (900..5100).contains(&ms) {
                let pos = 1 + (ms - 900) * (n - 2) / 4200;
                colors[pos] = [74, 74, 74];
            }
        }
    }
}
