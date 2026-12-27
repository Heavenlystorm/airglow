//! Controller-wide drivers cannot safely accept a fallback, a partial
//! sequence of zone packets or a mode change without complete routing.
use super::{MAX_ZONES_PER_CONTROLLER, OpenRgbControllerMeta};
use crate::engine::ZoneFrame;

impl OpenRgbControllerMeta {
    /// Check that every nonempty SDK zone appears exactly once, with valid
    /// offsets and no extra indices. A fully empty controller needs no routes.
    /// Input order is immaterial for editor previews.
    pub fn has_full_route(&self, routed: impl IntoIterator<Item = usize>) -> bool {
        if self.zones.len() > MAX_ZONES_PER_CONTROLLER {
            return false;
        }
        let mut seen = [0u64; MAX_ZONES_PER_CONTROLLER.div_ceil(64)];
        for index in routed {
            if index >= self.zones.len() {
                return false;
            }
            let word = &mut seen[index / 64];
            let flag = 1u64 << (index % 64);
            if *word & flag != 0 {
                return false;
            }
            *word |= flag;
        }
        let mut offset = 0usize;
        for (index, zone) in self.zones.iter().enumerate() {
            let present = (seen[index / 64] >> (index % 64)) & 1 != 0;
            if zone.index != index || zone.start_led != offset || (zone.led_count > 0) != present {
                return false;
            }
            let Some(end) = offset.checked_add(zone.led_count) else {
                return false;
            };
            offset = end;
        }
        offset == self.led_count
    }

    /// The SDK router produces pairs in physical order. Never compact a
    /// missing output, copy a neighbor or infer a legacy positional binding.
    pub(super) fn has_full_input(&self, pairs: &[(u32, usize)], frames: &[ZoneFrame]) -> bool {
        self.has_full_route(pairs.iter().map(|&(zone, _)| zone as usize))
            && pairs.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && pairs.iter().all(|&(number, index)| {
                frames.get(index).is_some_and(|frame| {
                    !frame.colors.is_empty()
                        && self.matches_zone_dismissal(number as usize, &frame.zone_id)
                })
            })
    }
}

#[cfg(test)]
mod tests;
