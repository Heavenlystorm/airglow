//! The Devices list and Overview tile picker share the same search and page.
//! Only build widgets for one page, even on boards with hundreds of readings.

use airglow_core::config::{OverviewTileKind, OverviewWorkspace};
use airglow_core::sensors::SensorReading;
use iced::widget::{button, row, text};
use iced::{Alignment, Element};

use crate::Message;
use crate::theme::{self, DesignTokens};
use crate::views_palette::ascii_contains_ignore_case;

pub const LIST_ID: &str = "hardware-readings";
const PAGE_SIZE: usize = 48;

/// Device rows identify live readings by stable ID, even if a driver changes
/// their display name or unit. Built-in tiles retain their own identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinTarget {
    Builtin(OverviewTileKind),
    Sensor(String),
}

pub fn has_sensor(workspace: &OverviewWorkspace, id: &str) -> bool {
    workspace.tiles.iter().any(|tile| {
        matches!(&tile.kind, OverviewTileKind::CustomSensor { sensor_id, .. } if sensor_id == id)
    })
}

impl PinTarget {
    pub fn pinned(&self, workspace: &OverviewWorkspace) -> bool {
        match self {
            Self::Builtin(kind) => workspace.tiles.iter().any(|tile| tile.kind == *kind),
            Self::Sensor(id) => has_sensor(workspace, id),
        }
    }

    pub fn message(&self) -> Message {
        match self {
            Self::Builtin(kind) => Message::AddOverviewTile(kind.clone()),
            Self::Sensor(id) => Message::PinLhmSensor(id.clone()),
        }
    }
}

pub struct Page<'a> {
    pub rows: Vec<&'a SensorReading>,
    pub total: usize,
    index: usize,
}

fn matches(reading: &SensorReading, query: &str) -> bool {
    query.split_whitespace().all(|word| {
        [
            &*reading.name,
            &*reading.hardware,
            &*reading.sensor_type,
            &*reading.hw_kind,
            &*reading.id,
            &*reading.unit,
        ]
        .iter()
        .any(|field| ascii_contains_ignore_case(field, word))
    })
}

impl<'a> Page<'a> {
    pub fn new(readings: &'a [SensorReading], query: &str, requested: usize) -> Self {
        let filtered = readings
            .iter()
            .filter(|r| query.is_empty() || matches(r, query));
        let total = if query.is_empty() {
            readings.len()
        } else {
            filtered.clone().count()
        };
        let index = requested.min(total.saturating_sub(1) / PAGE_SIZE);
        let rows = filtered.skip(index * PAGE_SIZE).take(PAGE_SIZE).collect();
        Self { rows, total, index }
    }

    pub fn controls(&self, t: DesignTokens) -> Option<Element<'static, Message>> {
        if self.total <= PAGE_SIZE {
            return None;
        }
        let start = self.index * PAGE_SIZE;
        let end = start + self.rows.len();
        let control = |label: &'static str, page: Option<usize>| {
            button(text(label).size(12).font(theme::ui_semibold(t.design)))
                .padding([5, 9])
                .class(theme::btn_secondary_cls(false))
                .on_press_maybe(page.map(Message::SensorPage))
        };
        Some(
            row![
                control("Previous", self.index.checked_sub(1)),
                text(format!("{}–{end} of {}", start + 1, self.total))
                    .size(12)
                    .font(theme::ui_font(t.design))
                    .color(theme::rgb(t.p.ink_2)),
                control("Next", (end < self.total).then_some(self.index + 1)),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(n: usize) -> Vec<SensorReading> {
        (0..n)
            .map(|i| SensorReading {
                id: format!("/cpu/0/{i}"),
                name: format!("Core {i}"),
                hardware: "Processor".into(),
                hw_kind: "Cpu".into(),
                sensor_type: if i % 2 == 0 { "Temperature" } else { "Load" }.into(),
                unit: if i % 2 == 0 { "°C" } else { "%" }.into(),
                value: i as f32,
            })
            .collect()
    }

    #[test]
    fn pins_follow_the_active_workspace_and_the_hardware_id() {
        let mut cfg = airglow_core::config::AppConfig::default();
        let original = cfg.active_workspace().id.clone();
        let builtin = PinTarget::Builtin(OverviewTileKind::CpuTemp);
        assert!(builtin.pinned(cfg.active_workspace()));
        let id = String::from("/cpu/0/0");
        let target = PinTarget::Sensor(id.clone());
        assert!(!target.pinned(cfg.active_workspace()));
        let tile = cfg
            .add_overview_tile(OverviewTileKind::CustomSensor {
                sensor_id: id,
                label: "Old driver name".into(),
                unit: "°C".into(),
            })
            .unwrap();
        assert!(target.pinned(cfg.active_workspace()));
        assert!(!PinTarget::Sensor("/cpu/0/1".into()).pinned(cfg.active_workspace()));
        cfg.create_workspace("Second view", None).unwrap();
        assert!(!target.pinned(cfg.active_workspace()));
        assert!(cfg.switch_workspace(&original));
        assert!(cfg.remove_overview_tile(&tile));
        assert!(!target.pinned(cfg.active_workspace()));
    }

    #[test]
    fn every_reading_is_reachable_in_order_without_overlap() {
        let data = readings(232);
        let all: Vec<_> = (0..5).flat_map(|i| Page::new(&data, "", i).rows).collect();
        assert_eq!(all, data.iter().collect::<Vec<_>>());
        assert_eq!(Page::new(&data, "", usize::MAX).rows.len(), 40);
        assert!(Page::new(&[], "", usize::MAX).rows.is_empty());
    }

    #[test]
    fn filtering_applies_before_paging_and_survives_disappearing_sensors() {
        let data = readings(100);
        let page = Page::new(&data, "  cPu   TEMP ", 1);
        assert_eq!(page.total, 50);
        assert_eq!(page.rows, vec![&data[96], &data[98]]);
        assert_eq!(Page::new(&data, "/cpu/0/99 %", 10).rows, vec![&data[99]]);
        assert_eq!(Page::new(&data[..96], "temperature", 1).index, 0);
        assert_eq!(Page::new(&data, "missing", 2).total, 0);
    }
}
