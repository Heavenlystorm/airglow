//! Bound the lengths, IDs and collection selected for a reviewed protocol.
//! We need a small subset of the HID short-item format, not a general HID
//! decoder. Unsupported layouts and ambiguous collections fail closed.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct Globals {
    page: u16,
    id: u8,
    size: usize,
    count: usize,
}

/// Lengths as used by hidapi, including one byte for the report ID. For an
/// unnumbered report writes and features use a leading zero, but reads do not.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Reports {
    pub(super) collection: (u16, u16),
    pub(super) input: BTreeMap<u8, usize>,
    pub(super) output: BTreeMap<u8, usize>,
    pub(super) feature: BTreeMap<u8, usize>,
}

pub(super) const BUFFER: usize = 4096;

impl Reports {
    pub(super) fn parse(mut bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() >= BUFFER {
            return None;
        }
        let mut g = Globals::default();
        let mut stack = Vec::new();
        let mut usage = None;
        let mut reports = Self::default();
        let mut depth = 0usize;
        let mut numbered = None;
        let mut started = false;
        while let Some((&item, tail)) = bytes.split_first() {
            let width = [0, 1, 2, 4][usize::from(item & 3)];
            let (field, rest) = tail.split_at_checked(width)?;
            bytes = rest;
            let mut raw = [0; 4];
            raw[..width].copy_from_slice(field);
            let value = u32::from_le_bytes(raw);
            let kind = item & 0xfc;
            match kind {
                0x04 => g.page = value.try_into().ok()?,
                0x08 => {
                    let page = if width == 4 {
                        (value >> 16) as u16
                    } else {
                        g.page
                    };
                    usage.get_or_insert((page, value as u16));
                }
                0x74 => g.size = value as usize,
                0x94 => g.count = value as usize,
                0x84 if width == 1 && value != 0 => g.id = value as u8,
                0xa4 if width == 0 && stack.len() < 8 => stack.push(g),
                0xb4 if width == 0 => g = stack.pop()?,
                0xa0 if width == 1 && depth < 16 => {
                    if depth == 0 {
                        if started || value != 1 {
                            return None;
                        }
                        reports.collection = usage?;
                        started = true;
                    }
                    depth += 1;
                }
                0xc0 if width == 0 => depth = depth.checked_sub(1)?,
                0x80 | 0x90 | 0xb0 if depth > 0 && width > 0 => {
                    if *numbered.get_or_insert(g.id != 0) != (g.id != 0) {
                        return None;
                    }
                    let map = match kind {
                        0x80 => &mut reports.input,
                        0x90 => &mut reports.output,
                        _ => &mut reports.feature,
                    };
                    let bits = g.count.checked_mul(g.size)?;
                    let total = map.entry(g.id).or_default();
                    *total = total.checked_add(bits)?;
                    if bits == 0 || *total > 8 * (BUFFER - 1) {
                        return None;
                    }
                }
                // Logical/physical range, unit, usage range and indices
                // do not change the report length.
                0x14 | 0x24 | 0x34 | 0x44 | 0x54 | 0x64 | 0x18 | 0x28 | 0x38 | 0x48 | 0x58
                | 0x78 | 0x88 | 0x98 => (),
                _ => return None,
            }
            if item & 0x0c == 0 {
                usage = None;
            }
        }
        if depth != 0 || !stack.is_empty() || numbered.is_none() {
            return None;
        }
        for (reads, map) in [
            (true, &mut reports.input),
            (false, &mut reports.output),
            (false, &mut reports.feature),
        ] {
            for (&id, bits) in map {
                if *bits % 8 != 0 {
                    return None;
                }
                *bits = *bits / 8 + usize::from(!reads || id != 0);
            }
        }
        Some(reports)
    }

    pub(super) fn only_output(&self, id: u8, bytes: usize) -> bool {
        self.output.len() == 1 && self.output.get(&id) == Some(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_n7_descriptor_has_numbered_64_byte_reports() {
        let data = include_str!("nzxt/n7-z790-0101.hex")
            .split_ascii_whitespace()
            .map(|pair| u8::from_str_radix(pair, 16).unwrap())
            .collect::<Vec<_>>();
        let r = Reports::parse(&data).unwrap();
        assert_eq!(r.collection, (0xff00, 1));
        assert_eq!(r.output.get(&0x2a), Some(&64));
        assert!(r.input.contains_key(&0x2b));
        assert!(!r.output.contains_key(&0x28));
        assert!(!r.only_output(0x2a, 64));
        for n in 0..data.len() {
            assert_eq!(Reports::parse(&data[..n]), None);
        }
    }

    #[test]
    fn unnumbered_io_includes_zero_prefix_for_writes_and_features_only() {
        let raw = [
            6, 0, 255, 9, 1, 0xa1, 1, 0x75, 8, 0x95, 64, 0x81, 2, 0xa4, 0x95, 192, 0x91, 2, 0xb4,
            0xb1, 2, 0xc0,
        ];
        let r = Reports::parse(&raw).unwrap();
        assert!(r.only_output(0, 193));
        assert_eq!(r.feature[&0], 65);
        assert_eq!(r.input[&0], 64);
        assert!(Reports::parse(&[raw, raw].concat()).is_none());
    }

    #[test]
    fn malformed_fields_overflows_and_mixed_report_types_fail_closed() {
        let start = [6, 0, 255, 9, 1, 0xa1, 1, 0x75, 8, 0x95, 64, 0x81, 2];
        for extra in [
            &[0x85, 0][..],
            &[0x85, 1, 0x91, 2],
            &[0x75, 1, 0x95, 7, 0x91, 2],
            &[0xb4],
            &[0xa4],
            &[0x95, 0, 0x91, 2],
            &[0x97, 255, 255, 255, 255, 0x91, 2],
            &[0xff],
            &[0xfe, 0, 0],
            &[0xc0],
        ] {
            assert!(Reports::parse(&[&start[..], extra, &[0xc0]].concat()).is_none());
        }
    }
}
