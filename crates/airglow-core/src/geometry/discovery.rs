//! Merge discovery against the same physical assignments used for playback.
//! The public merge helpers can only compare strings. Here we also have the
//! ordered SDK inventory, so preserve existing routes across a rescan.

use super::{
    ZoneConfig, discover_hardware_zones, is_sample_case_zones, merge_zones_impl,
    openrgb_slug_and_zone, zone_controller_prefix,
};
use crate::devices::HidControllerSpec;
use crate::openrgb::{OpenRgbControllerMeta, inventory_routes, parse_zone_id};
use std::collections::{HashMap, HashSet};

type Output = (usize, usize);

/// Saved index -> (controller slot, output), including dormant entries.
fn bindings(
    controllers: &[OpenRgbControllerMeta],
    native: &[(u16, u16)],
    zones: &[ZoneConfig],
    dismissed: &[String],
) -> Vec<Option<Output>> {
    let ids: Vec<_> = zones.iter().map(|z| z.id.clone()).collect();
    let mut bound = vec![None; ids.len()];
    for (slot, pairs) in inventory_routes(controllers, native, &ids, dismissed).route_zones {
        for (number, index) in pairs {
            bound[index] = Some((slot, number as usize));
        }
    }
    bound
}

pub(crate) fn merge_hardware_zones(
    existing: &[ZoneConfig],
    hid: &[HidControllerSpec],
    controllers: &[OpenRgbControllerMeta],
    dismissed: &[String],
    explicit: bool,
) -> Vec<ZoneConfig> {
    let dismissed = if explicit { &[][..] } else { dismissed };
    let mut discovered = discover_hardware_zones(hid, controllers, existing, dismissed);
    if controllers.is_empty() || discovered.is_empty() {
        return merge_zones_impl(existing, &discovered, dismissed, !explicit, &[]);
    }

    let native: Vec<_> = hid
        .iter()
        .filter(|s| s.online && s.rgb_channels > 0)
        .map(|s| (s.vid, s.pid))
        .collect();
    let before = bindings(controllers, &native, existing, dismissed);
    let mut saved = HashMap::new();
    let mut prefixes = HashMap::new();
    let mut dormant = Vec::new();
    for (zone, output) in existing.iter().zip(&before) {
        if let Some((slot, number)) = *output {
            saved.insert((slot, number), &zone.id);
            if let Some(prefix) = zone_controller_prefix(&zone.id) {
                prefixes.insert(slot, prefix);
            }
        } else if zone.id.starts_with("openrgb:") {
            dormant.push(&zone.id);
        }
    }

    // A configured header can become empty and therefore have no live route.
    // Preserve its old group only if the writer could resolve the same key on
    // one local controller and the saved header still exists with zero LEDs.
    for id in &dormant {
        let Some((slug, location, number)) = parse_zone_id(id) else {
            continue;
        };
        let mut candidates = controllers.iter().enumerate().filter(|(_, c)| {
            c.slug == slug
                && location.is_none_or(|key| {
                    key == c.location_key || Some(key) == c.link.location_alias.as_deref()
                })
        });
        if let Some((slot, c)) = candidates.next()
            && candidates.next().is_none()
            && !c.remote_sdk
            && !c.link.ambiguous
            && c.zones
                .get(number as usize)
                .is_some_and(|z| z.led_count == 0)
            && let Some(prefix) = zone_controller_prefix(id)
        {
            prefixes.entry(slot).or_insert(prefix);
        }
    }

    // Map a canonical discovery key back to the original saved key, including
    // old path aliases. Otherwise an explicit ID can preempt the whole group
    // of model-only IDs and silently redirect them to another identical hub.
    let slots: HashMap<_, _> = controllers
        .iter()
        .enumerate()
        .map(|(slot, c)| (format!("openrgb:{}:{}", c.slug, c.location_key), slot))
        .collect();
    discovered.retain_mut(|zone| {
        if !zone.id.starts_with("openrgb:") {
            return true;
        }
        let Some((prefix, suffix)) = zone.id.rsplit_once("/z") else {
            return false;
        };
        let Some(&slot) = slots.get(prefix) else {
            return false;
        };
        let Ok(number) = suffix.parse::<usize>() else {
            return false;
        };
        let unit = &controllers[slot];
        if dismissed
            .iter()
            .any(|id| unit.matches_zone_dismissal(number, id))
        {
            return false;
        }
        if let Some(id) = saved.get(&(slot, number)) {
            zone.id.clone_from(id);
        } else if dormant
            .iter()
            .any(|id| unit.matches_zone_dismissal(number, id))
        {
            // An unassigned historical key could still represent this
            // output. Do not create two layouts for it.
            return false;
        } else if let Some(&old) = prefixes.get(&slot) {
            // Omitted siblings stay omitted on an automatic scan. On an
            // explicit scan only extend a model-only group on a unique unit,
            // just like the editor's Add to layout action.
            if !explicit {
                return false;
            }
            if old == format!("openrgb:{}", unit.slug) {
                if unit.remote_sdk
                    || controllers.iter().filter(|c| c.slug == unit.slug).count() != 1
                {
                    return false;
                }
                zone.id = format!("{old}/z{number}");
            }
        }
        true
    });

    // Resolve a historical path for coverage only. New explicit keys should
    // use the current identity without rewriting the owner's existing layout.
    let linked: Vec<_> = slots
        .iter()
        .filter(|(_, slot)| prefixes.contains_key(slot))
        .map(|(key, _)| key.as_str())
        .collect();
    let mut merged = merge_zones_impl(existing, &discovered, dismissed, !explicit, &linked);
    if is_sample_case_zones(existing) || merged.len() == existing.len() {
        return merged;
    }

    // A group with *only* inactive outputs had no route to normalize above.
    // Even there, prevent a new key from waking that group on a different
    // unit. The router assigns each model independently, so discard just
    // that model's additions and retain unrelated HID and SDK discoveries.
    let after = bindings(controllers, &native, &merged, dismissed);
    let mut unsafe_models = HashSet::new();
    for (i, zone) in existing.iter().enumerate() {
        if before[i] != after[i]
            && let Some((slug, _)) = openrgb_slug_and_zone(&zone.id)
        {
            unsafe_models.insert(slug);
        }
    }
    if !unsafe_models.is_empty() {
        let added = merged.split_off(existing.len());
        merged.extend(added.into_iter().filter(|z| {
            openrgb_slug_and_zone(&z.id).is_none_or(|(slug, _)| !unsafe_models.contains(slug))
        }));
    }
    merged
}

#[cfg(test)]
mod tests;
