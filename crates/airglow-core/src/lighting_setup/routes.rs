//! Compare the actual streaming assignments, including legacy names, before
//! changing the set of writable outputs. Never apply a guess to another hub.
use super::*;
use std::collections::BTreeMap;

pub(super) type Routes<'a> = BTreeMap<(usize, usize), &'a str>;

pub(super) fn routes<'a>(
    controllers: &[OpenRgbControllerMeta],
    native: &[(u16, u16)],
    ids: &'a [String],
    dismissed: &[String],
) -> Routes<'a> {
    let plan = crate::openrgb::inventory_routes(controllers, native, ids, dismissed);
    let mut result = BTreeMap::new();
    for (slot, zones) in plan.route_zones {
        for (number, index) in zones {
            result.insert((slot, number as usize), ids[index].as_str());
        }
    }
    result
}

/// The hardware identity stays canonical across all actions. The user's
/// saved layout, transforms and scene overrides keep their original key.
pub(super) fn saved_id(
    slot: usize,
    zone: usize,
    controllers: &[OpenRgbControllerMeta],
    ids: &[String],
    active: &Routes<'_>,
) -> Result<Option<String>, String> {
    let unit = &controllers[slot];
    let output = unit
        .zones
        .get(zone)
        .filter(|z| z.index == zone)
        .ok_or("Unknown output. Rescan the controller.")?;
    let key = (slot, zone);
    let routed = active.get(&key).copied();
    let mut matches = ids.iter().filter(|id| {
        if !unit.matches_zone_dismissal(zone, id) {
            return false;
        }
        // A wildcard already driving a different unit cannot be our layout.
        !active
            .iter()
            .any(|(other, name)| *other != key && **name == **id)
    });
    let Some(found) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err("Several saved layouts match this output. Resolve the duplicate in Lighting before editing.".into());
    }
    // A cold start may report zero LEDs for a previously active channel.
    // Only keep its old key when the identity is unambiguous. For a live
    // output insist on a route chosen by the real writer.
    if routed != Some(found.as_str())
        && (output.led_count > 0
            || unit.remote_sdk
            || controllers
                .iter()
                .filter(|other| other.matches_zone_dismissal(zone, found))
                .count()
                != 1)
    {
        return Err("A saved layout cannot be matched to this output safely. Check the controller in Lighting and rescan.".into());
    }
    Ok((found != &unit.zone_id(zone)).then(|| found.clone()))
}

/// The generic Remove command is also available on matrix, offline and
/// fixed-size zones. Simulate both the deletion and its dismissal, just as
/// the writer will see them. Never persist a wildcard for an identified unit.
pub(super) fn plan_removal(
    saved: &str,
    config: &AppConfig,
    hid: &[HidControllerSpec],
    controllers: &[OpenRgbControllerMeta],
) -> Result<Option<String>, String> {
    use crate::openrgb::parse_zone_id;
    let Some((slug, location, number)) = parse_zone_id(saved) else {
        return Ok(Some(saved.to_owned()));
    };
    let ids: Vec<_> = config.zones.iter().map(|z| z.id.clone()).collect();
    let native: Vec<_> = hid
        .iter()
        .filter(|s| s.online && s.rgb_channels > 0)
        .map(|s| (s.vid, s.pid))
        .collect();
    let mut before = routes(controllers, &native, &ids, &config.dismissed_zone_ids);
    let active = before
        .iter()
        .find_map(|(&k, &id)| (id == saved).then_some(k));
    let zone = number as usize;
    let matching: Vec<_> = controllers
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            (location.is_some() || !c.remote_sdk) && c.matches_zone_dismissal(zone, saved)
        })
        .map(|(slot, _)| (slot, zone))
        .collect();
    // An unassigned duplicate can be discarded without suppressing the
    // actual writer. An offline model-only key must not hide a saved twin.
    let other_saved = ids.iter().any(|id| {
        id != saved && parse_zone_id(id).is_some_and(|(s, _, n)| s == slug && n == number)
    });
    let target = active.or_else(|| match matching.as_slice() {
        [one] if !before.contains_key(one) => Some(*one),
        _ => None,
    });
    let dismissal = if let Some((slot, index)) = target {
        let physical = controllers[slot].zone_id(index);
        if controllers
            .iter()
            .filter(|c| c.matches_zone_dismissal(index, &physical))
            .count()
            != 1
            || controllers[slot].link.ambiguous
        {
            return Err("Several controllers share this output identity. Check the connections and rescan before removing it.".into());
        }
        before.remove(&(slot, index));
        Some(physical)
    } else if matching.is_empty() && (location.is_some() || !other_saved) {
        Some(saved.to_owned())
    } else {
        None
    };
    let kept: Vec<_> = ids.iter().filter(|id| *id != saved).cloned().collect();
    let mut dismissed = config.dismissed_zone_ids.clone();
    if let Some(ref id) = dismissal {
        dismissed.push(id.clone());
    }
    if before != routes(controllers, &native, &kept, &dismissed) {
        return Err("Removing this zone would move or disconnect another output. Review the saved layout in Lighting first.".into());
    }
    Ok(dismissal)
}

pub(super) enum Edit {
    Check,
    Include,
    Remove,
    Resize(usize),
}

/// Validate even inactive siblings. A model-only group can otherwise lose
/// its free slot when an explicit key is added, removed or becomes eligible.
pub(super) fn preflight(
    channel: &Channel,
    config: &AppConfig,
    hid: &[HidControllerSpec],
    controllers: &[OpenRgbControllerMeta],
    edit: Edit,
) -> Result<String, String> {
    let Binding::OpenRgb {
        controller,
        zone,
        session,
    } = channel.target.binding
    else {
        return Ok(channel.target.id.clone());
    };
    let slot = controllers
        .iter()
        .position(|m| {
            m.index == controller
                && m.link.session_id == session
                && m.zone_id(zone) == channel.target.id
                && m.zones.get(zone).is_some_and(|z| z.index == zone)
        })
        .ok_or("The controller changed. Review it again.")?;
    let unit = &controllers[slot];
    let native: Vec<_> = hid
        .iter()
        .filter(|s| s.online && s.rgb_channels > 0)
        .map(|s| (s.vid, s.pid))
        .collect();
    let ids: Vec<_> = config.zones.iter().map(|z| z.id.clone()).collect();
    let dismissed = &config.dismissed_zone_ids;
    let mut before = routes(controllers, &native, &ids, dismissed);
    let key = (slot, zone);
    let physical = channel.target.id.as_str();
    let saved = channel.layout_id();
    if saved_id(slot, zone, controllers, &ids, &before)?
        .as_deref()
        .unwrap_or(physical)
        != saved
    {
        return Err("The layout changed. Review the channel again.".into());
    }
    if matches!(edit, Edit::Check | Edit::Resize(_))
        && unit.requires_full_frame()
        && unit.zones.iter().any(|z| z.led_count > 0)
    {
        // Changing a count rebuilds the controller buffer. An already-live
        // target can be under review, but all live siblings must be owned.
        let target_eligible = matches!(edit, Edit::Resize(_)) && unit.zones[zone].led_count > 0;
        let active = before
            .keys()
            .filter_map(|&(s, n)| (s == slot && (!target_eligible || n != zone)).then_some(n));
        if !unit.has_full_route(active.chain(target_eligible.then_some(zone))) {
            return Err(
                "Add or restore the active outputs on this controller before continuing.".into(),
            );
        }
    }
    if matches!(edit, Edit::Check) {
        return if before.get(&key).copied() == Some(saved.as_str()) {
            Ok(physical.into())
        } else {
            Err("The selected output has no live route. Rescan before checking it.".into())
        };
    }
    before.remove(&key);
    let verify = |next: &[OpenRgbControllerMeta], proposed: &[String], target: Option<&str>| {
        let mut after = routes(next, &native, proposed, dismissed);
        after.remove(&key) == target && before == after
    };
    let changed = "This change would move or disconnect a saved output on another channel. Review the older layout in Lighting first.";
    let mut next;
    let inventory = match edit {
        Edit::Check => unreachable!(),
        Edit::Remove => {
            let kept: Vec<_> = ids.iter().filter(|id| *id != saved).cloned().collect();
            let mut next_dismissed = dismissed.clone();
            next_dismissed.push(physical.to_owned());
            if before != routes(controllers, &native, &kept, &next_dismissed) {
                return Err(changed.into());
            }
            return Ok(physical.into());
        }
        Edit::Resize(count) => {
            next = controllers.to_vec();
            let ctrl = &mut next[slot];
            ctrl.led_count = ctrl
                .led_count
                .checked_sub(ctrl.zones[zone].led_count)
                .and_then(|n| n.checked_add(count))
                .ok_or("Invalid controller length.")?;
            ctrl.zones[zone].led_count = count;
            let existing = ids.iter().any(|id| id == saved);
            if !verify(
                &next,
                &ids,
                (existing && count > 0).then_some(saved.as_str()),
            ) {
                return Err(changed.into());
            }
            if existing || count == 0 {
                return Ok(physical.into());
            }
            &next[..]
        }
        Edit::Include => controllers,
    };
    // A newly enabled channel must have a usable route even when it still
    // needs a separate "Add to layout" click after the descriptor is read.
    let mut proposed = ids.clone();
    proposed.push(physical.to_owned());
    if verify(inventory, &proposed, Some(physical)) {
        return Ok(physical.into());
    }
    let old_prefix = format!("openrgb:{}/z", unit.slug);
    if !unit.remote_sdk
        && controllers
            .iter()
            .filter(|other| other.slug == unit.slug)
            .count()
            == 1
        && before
            .iter()
            .any(|((index, _), id)| *index == slot && id.starts_with(&old_prefix))
    {
        let legacy = format!("{old_prefix}{zone}");
        if !ids.contains(&legacy) {
            proposed.pop();
            proposed.push(legacy.clone());
            if verify(inventory, &proposed, Some(&legacy)) {
                return Ok(legacy);
            }
        }
    }
    Err(changed.into())
}

/// Number identical controllers in the current inventory, without putting
/// serial numbers, paths or host names in the headings.
pub(super) fn label_units(channels: &mut [Channel]) {
    let mut units: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut last = None;
    for (i, ch) in channels.iter().enumerate() {
        let same = match (&last, &ch.target.binding) {
            (Some(Binding::Native { device_id: a }), Binding::Native { device_id: b }) => a == b,
            (
                Some(Binding::OpenRgb { controller: a, .. }),
                Binding::OpenRgb { controller: b, .. },
            ) => a == b,
            _ => false,
        };
        if !same {
            units.entry(ch.controller.clone()).or_default().push(i);
            last = Some(ch.target.binding.clone());
        }
    }
    let mut starts = BTreeMap::new();
    for indices in units.values() {
        for (i, start) in indices.iter().enumerate() {
            starts.insert(*start, (indices.len() > 1).then_some(i + 1));
        }
    }
    let mut number = None;
    for (i, ch) in channels.iter_mut().enumerate() {
        if let Some(&next) = starts.get(&i) {
            number = next;
        }
        if let Some(n) = number {
            ch.controller.push_str(&format!(" #{n}"));
        }
    }
}
