//! Physical stage templates. A template only writes placement, never device identity,
//! electrical order, enabled flags, LED counts, matrix wiring or scene overrides.
use super::{
    CANVAS_H, CANVAS_W, MAX_FAN_SIZE, MAX_ZONE_LENGTH, MIN_FAN_SIZE, MIN_ZONE_LENGTH, ZoneConfig,
    ZoneLayout, sanitize_angle_deg,
};
use crate::config::AppConfig;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PcPreset {
    MidTower,
    FullTower,
    RightGlass,
    Inverted,
    DualChamber,
    MicroAtx,
    MiniItx,
    VerticalItx,
    Horizontal,
    Rackmount,
    OpenBench,
    DeskLeft,
    DeskRight,
    Laptop,
    Handheld,
    Keyboard,
    Peripherals,
}

impl PcPreset {
    pub const ALL: [Self; 17] = [
        Self::MidTower,
        Self::FullTower,
        Self::RightGlass,
        Self::Inverted,
        Self::DualChamber,
        Self::MicroAtx,
        Self::MiniItx,
        Self::VerticalItx,
        Self::Horizontal,
        Self::Rackmount,
        Self::OpenBench,
        Self::DeskLeft,
        Self::DeskRight,
        Self::Laptop,
        Self::Handheld,
        Self::Keyboard,
        Self::Peripherals,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::MidTower => "Mid tower · ATX",
            Self::FullTower => "Full tower · E-ATX",
            Self::RightGlass => "Right glass · mirrored",
            Self::Inverted => "Inverted tower",
            Self::DualChamber => "Dual chamber",
            Self::MicroAtx => "Compact · microATX",
            Self::MiniItx => "Small · Mini-ITX",
            Self::VerticalItx => "Vertical · Mini-ITX",
            Self::Horizontal => "Horizontal · HTPC",
            Self::Rackmount => "Rackmount",
            Self::OpenBench => "Open bench",
            Self::DeskLeft => "Desk · PC on left",
            Self::DeskRight => "Desk · PC on right",
            Self::Laptop => "Laptop",
            Self::Handheld => "Handheld",
            Self::Keyboard => "Keyboard / keypad",
            Self::Peripherals => "Peripherals only",
        }
    }

    fn desk_only(self) -> bool {
        matches!(
            self,
            Self::Laptop | Self::Handheld | Self::Keyboard | Self::Peripherals
        )
    }
}

impl std::fmt::Display for PcPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Keep the case framing stable even if a keyboard is temporarily offline or renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PcLayout {
    pub preset: PcPreset,
    #[serde(default)]
    pub peripherals: bool,
    /// Only a suggested layout may switch templates when new hardware arrives.
    #[serde(default)]
    automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl LayoutRect {
    pub fn point(self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.w, self.y + y * self.h)
    }

    fn region(self, x: f32, y: f32, w: f32, h: f32) -> Self {
        let (x, y) = self.point(x, y);
        Self {
            x,
            y,
            w: w * self.w,
            h: h * self.h,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LayoutEdit {
    Apply(PcPreset),
    Mount {
        zone_id: String,
        location: Option<ZoneMount>,
    },
    Adjust {
        zone_id: String,
        edit: PlacementEdit,
    },
    Restore(LayoutSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlacementEdit {
    X(f32),
    Y(f32),
    Angle(f32),
    Turn90,
    Size(f32),
}

/// Restoring a session can't resurrect a removed device, rewrite its wiring or
/// overwrite a change to the number of LEDs made while arranging the rig.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSnapshot {
    layout: Option<PcLayout>,
    mounts: BTreeMap<String, ZoneMount>,
    fitted: BTreeSet<String>,
    placements: Vec<(String, Placement)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    x: f32,
    y: f32,
    angle: f32,
    size: f32,
    shape: std::mem::Discriminant<ZoneLayout>,
}

impl ZoneLayout {
    /// Scale the stored diameter or width to the longest dimension of the whole
    /// zone, so a tall keypad or a chain of small fans gets a usable size control.
    pub fn span_factor(&self) -> f32 {
        match self {
            Self::Fans { fans, .. } => super::fan_row_span(*fans),
            Self::Matrix { rows, cols, .. } => (*rows as f32 / (*cols).max(1) as f32).max(1.0),
            Self::Strip { .. } => 1.0,
        }
    }

    pub fn angle_and_size(&self) -> (f32, f32) {
        match self {
            Self::Fans { angle, size, .. }
            | Self::Strip {
                angle,
                length: size,
                ..
            }
            | Self::Matrix {
                angle,
                length: size,
                ..
            } => (*angle, *size),
        }
    }

    fn placement(&self) -> Placement {
        let (x, y) = self.center();
        let (angle, size) = self.angle_and_size();
        Placement {
            x,
            y,
            angle,
            size,
            shape: std::mem::discriminant(self),
        }
    }

    fn place(&mut self, p: Placement) -> bool {
        let previous = self.placement();
        if p.shape != previous.shape || p == previous {
            return false;
        }
        self.set_center(p.x, p.y);
        let (angle, size, min, max) = match self {
            Self::Fans {
                angle, size, fans, ..
            } => (
                angle,
                size,
                MIN_FAN_SIZE / super::fan_row_span(*fans),
                MAX_FAN_SIZE,
            ),
            Self::Strip { angle, length, .. } => (angle, length, MIN_ZONE_LENGTH, MAX_ZONE_LENGTH),
            Self::Matrix {
                angle,
                length,
                rows,
                cols,
                ..
            } => (
                angle,
                length,
                super::min_matrix_width(*rows, *cols),
                MAX_ZONE_LENGTH,
            ),
        };
        *angle = sanitize_angle_deg(p.angle);
        *size = p.size.clamp(min, max);
        self.placement() != previous
    }

    fn adjust(&mut self, edit: PlacementEdit) -> bool {
        let mut p = self.placement();
        match edit {
            PlacementEdit::X(v) if v.is_finite() => p.x = v.clamp(0.0, CANVAS_W),
            PlacementEdit::Y(v) if v.is_finite() => p.y = v.clamp(0.0, CANVAS_H),
            PlacementEdit::Angle(v) if v.is_finite() => p.angle = sanitize_angle_deg(v),
            PlacementEdit::Turn90 => p.angle = sanitize_angle_deg(p.angle + 90.0),
            PlacementEdit::Size(v) if v.is_finite() => p.size = v,
            _ => return false,
        }
        self.place(p)
    }
}

impl AppConfig {
    /// Keep a controller's SDK class hint separate from a user's mount override.
    /// Even a nameless one-zone keypad can then be reset to Auto after a restart.
    pub fn detected_mount(&self, zone: &ZoneConfig) -> ZoneMount {
        self.zone_hints
            .get(&zone.id)
            .copied()
            .unwrap_or_else(|| ZoneMount::classify(zone))
    }

    fn mounts(&self) -> BTreeMap<String, ZoneMount> {
        let mut mounts = self.zone_hints.clone();
        mounts.extend(self.zone_mounts.clone());
        mounts
    }

    pub fn suggested_layout(&self) -> PcPreset {
        PcLayout::suggest(&self.zones, &self.mounts())
    }

    /// Track template placements by binding. Indices can change during discovery
    /// or removal, and a manually positioned neighbour must stay where it was.
    pub(crate) fn fitted_ids(&self, zones: &[ZoneConfig]) -> BTreeSet<String> {
        let Some(plan) = self.pc_layout else {
            return BTreeSet::new();
        };
        zones
            .iter()
            .zip(plan.placements(zones, &self.mounts()))
            .filter(|(z, p)| z.layout.placement() == *p)
            .map(|(z, _)| z.id.clone())
            .collect()
    }

    pub fn layout_snapshot(&self) -> LayoutSnapshot {
        LayoutSnapshot {
            layout: self.pc_layout,
            mounts: self.zone_mounts.clone(),
            fitted: self.fitted_ids(&self.zones),
            placements: self
                .zones
                .iter()
                .map(|z| (z.id.clone(), z.layout.placement()))
                .collect(),
        }
    }

    pub fn edit_layout(&mut self, edit: LayoutEdit) -> bool {
        match edit {
            LayoutEdit::Apply(preset) => {
                let mounts = self.mounts();
                let plan = PcLayout::with_mounts(preset, &self.zones, &mounts);
                let changed = self.pc_layout != Some(plan);
                self.pc_layout = Some(plan);
                plan.arrange(&mut self.zones, &mounts) || changed
            }
            LayoutEdit::Mount { zone_id, location } => {
                if !self.zones.iter().any(|z| z.id == zone_id)
                    || self.zone_mounts.get(&zone_id).copied() == location
                {
                    return false;
                }
                let mut fitted = self.fitted_ids(&self.zones);
                fitted.insert(zone_id.clone());
                if let Some(mount) = location {
                    self.zone_mounts.insert(zone_id, mount);
                } else {
                    self.zone_mounts.remove(&zone_id);
                }
                self.refit(&fitted);
                true
            }
            LayoutEdit::Adjust { zone_id, edit } => self
                .zones
                .iter_mut()
                .find(|z| z.id == zone_id)
                .is_some_and(|z| z.layout.adjust(edit)),
            LayoutEdit::Restore(snapshot) => {
                let mut changed = false;
                let mut matched = 0;
                // New zones retain their current manual/automatic status. For
                // existing ones restore the status they had at session start.
                let mut fitted = self.fitted_ids(&self.zones);
                for z in &mut self.zones {
                    if let Some((_, placement)) =
                        snapshot.placements.iter().find(|(id, _)| *id == z.id)
                    {
                        matched += 1;
                        if snapshot.fitted.contains(&z.id)
                            && placement.shape == std::mem::discriminant(&z.layout)
                        {
                            fitted.insert(z.id.clone());
                        } else {
                            fitted.remove(&z.id);
                        }
                        changed |= z.layout.place(*placement);
                        if let Some(mount) = snapshot.mounts.get(&z.id).copied() {
                            changed |= self.zone_mounts.insert(z.id.clone(), mount) != Some(mount);
                        } else {
                            changed |= self.zone_mounts.remove(&z.id).is_some();
                        }
                    }
                }
                if matched > 0 && self.pc_layout != snapshot.layout {
                    self.pc_layout = snapshot.layout;
                    changed = true;
                }
                if matched > 0
                    && self.pc_layout.is_some()
                    && (matched != self.zones.len() || matched != snapshot.placements.len())
                {
                    changed |= self.refit(&fitted);
                }
                changed
            }
        }
    }

    /// Only reposition the requested devices and zones that still match their
    /// last template. Manually positioned neighbours are never moved by a rescan
    /// or by assigning a mounting location to a different device.
    fn refit(&mut self, fitted: &BTreeSet<String>) -> bool {
        let mounts = self.mounts();
        let automatic = self.pc_layout.is_some_and(|p| p.automatic);
        let preset = if automatic {
            PcLayout::suggest(&self.zones, &mounts)
        } else {
            self.pc_layout.map_or(PcPreset::MidTower, |p| p.preset)
        };
        let mut plan = PcLayout::with_mounts(preset, &self.zones, &mounts);
        plan.automatic = automatic;
        let places = plan.placements(&self.zones, &mounts);
        let mut changed = false;
        for (zone, place) in self.zones.iter_mut().zip(places) {
            if fitted.contains(&zone.id) {
                changed |= zone.layout.place(place);
            }
        }
        if self.pc_layout.is_some() || !self.zone_mounts.is_empty() {
            changed |= self.pc_layout != Some(plan);
            self.pc_layout = Some(plan);
        }
        changed
    }

    pub(crate) fn remove_layout_zone(&mut self, index: usize) -> ZoneConfig {
        let fitted = self.fitted_ids(&self.zones);
        let removed = self.zones.remove(index);
        self.accessories.remove(&removed.id);
        self.zone_mounts.remove(&removed.id);
        self.zone_hints.remove(&removed.id);
        if self.pc_layout.is_some() {
            self.refit(&fitted);
        }
        removed
    }

    /// The initial sample may have been used to choose a case before real hardware
    /// arrived. HID controllers and OpenRGB can report separately. Reflow an
    /// untouched template when a desk first appears, preserving hand edits.
    pub(crate) fn place_discovered(
        &mut self,
        added: usize,
        replaced_samples: bool,
        controllers: &[crate::openrgb::OpenRgbControllerMeta],
    ) {
        let first = self.zones.len().saturating_sub(added);
        self.zone_hints
            .retain(|id, _| self.zones[..first].iter().any(|z| &z.id == id));
        self.zone_hints
            .extend(ZoneMount::sdk_hints(&self.zones[first..], controllers));
        if replaced_samples {
            self.zone_mounts
                .retain(|id, _| self.zones.iter().any(|z| &z.id == id));
            let automatic = self.pc_layout.is_none_or(|p| p.automatic);
            let preset = self
                .pc_layout
                .filter(|p| !p.automatic)
                .map_or_else(|| self.suggested_layout(), |p| p.preset);
            self.edit_layout(LayoutEdit::Apply(preset));
            if let Some(plan) = &mut self.pc_layout {
                plan.automatic = automatic;
            }
        } else {
            let mut fitted = self.fitted_ids(&self.zones[..first]);
            fitted.extend(self.zones[first..].iter().map(|z| z.id.clone()));
            self.refit(&fitted);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneMount {
    Front,
    Top,
    Rear,
    Bottom,
    Side,
    Cooler,
    Memory,
    Graphics,
    Other,
    Keyboard,
    Mouse,
    Screen,
    Audio,
    Desk,
    Laptop,
    Gamepad,
    LeftGrip,
    RightGrip,
}

impl std::fmt::Display for ZoneMount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Front => "Front",
            Self::Top => "Top",
            Self::Rear => "Rear",
            Self::Bottom => "Bottom / PSU",
            Self::Side => "Side",
            Self::Cooler => "CPU cooler",
            Self::Graphics => "Graphics card",
            Self::Memory => "Memory",
            Self::Other => "Motherboard",
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Screen => "Monitor",
            Self::Audio => "Audio",
            Self::Desk => "Desk lighting",
            Self::Laptop => "Laptop deck",
            Self::Gamepad => "Gamepad",
            Self::LeftGrip => "Left grip",
            Self::RightGrip => "Right grip",
        })
    }
}

impl ZoneMount {
    pub const ALL: [Self; 18] = [
        Self::Front,
        Self::Top,
        Self::Rear,
        Self::Bottom,
        Self::Side,
        Self::Cooler,
        Self::Graphics,
        Self::Memory,
        Self::Other,
        Self::Keyboard,
        Self::Mouse,
        Self::Screen,
        Self::Audio,
        Self::Desk,
        Self::Laptop,
        Self::Gamepad,
        Self::LeftGrip,
        Self::RightGrip,
    ];

    pub fn external(self) -> bool {
        matches!(
            self,
            Self::Keyboard
                | Self::Mouse
                | Self::Screen
                | Self::Audio
                | Self::Desk
                | Self::Laptop
                | Self::Gamepad
                | Self::LeftGrip
                | Self::RightGrip
        )
    }

    /// OpenRGB's DEVICE_TYPE enum (RGBControllerInterface.h). Treat as layout hints
    /// only. A type never changes a device's shape, identity or electrical routing.
    pub(super) fn sdk_hints(
        zones: &[ZoneConfig],
        controllers: &[crate::openrgb::OpenRgbControllerMeta],
    ) -> BTreeMap<String, Self> {
        let mut hints = BTreeMap::new();
        for ctrl in controllers {
            let hint = match ctrl.device_type {
                1 => Self::Memory,
                2 => Self::Graphics,
                3 => Self::Cooler,
                5 | 18 => Self::Keyboard,
                6 => Self::Mouse,
                7 | 11 => Self::Desk,
                8 | 9 | 12 | 16 => Self::Audio,
                10 => Self::Gamepad,
                19 => Self::Laptop,
                20 => Self::Screen,
                _ => Self::Other,
            };
            // A one-zone controller is shown by model name alone. Keep the
            // channel's useful mounting description without renaming the model.
            let mut active = ctrl.zones.iter().filter(|z| z.led_count > 0);
            let channel = active
                .next()
                .filter(|_| active.next().is_none())
                .map(|z| Self::named(&Self::normalized(&z.name)))
                .unwrap_or(Self::Other);
            let prefix = format!("openrgb:{}:{}", ctrl.slug, ctrl.location_key);
            for zone in zones
                .iter()
                .filter(|z| super::zone_controller_prefix(&z.id) == Some(prefix.as_str()))
            {
                let named = Self::named(&Self::label(zone));
                let explicit = if named == Self::Other { channel } else { named };
                let prefer_class = !explicit.external()
                    || matches!(
                        (hint, explicit),
                        (Self::Laptop, Self::Keyboard) | (Self::Keyboard, Self::Desk)
                    );
                let mount = if hint != Self::Other && prefer_class {
                    hint
                } else {
                    explicit
                };
                if mount != Self::Other && mount != Self::classify(zone) {
                    hints.insert(zone.id.clone(), mount);
                }
            }
        }
        hints
    }

    fn label(z: &ZoneConfig) -> String {
        // Prefer a user's zone label. The controller slug helps with generic zone
        // names such as "Channel 1". Never inspect a hardware serial/path for roles.
        let slug =
            z.id.strip_prefix("openrgb:")
                .and_then(|s| s.split(':').next())
                .unwrap_or("");
        Self::normalized(&format!("{} {}", z.name, slug))
    }

    fn normalized(name: &str) -> String {
        name.to_ascii_lowercase().replace(['-', '_'], " ")
    }

    fn handheld(name: &str) -> bool {
        [
            "handheld",
            "hand held",
            "rog ally",
            "legion go",
            "steam deck",
            "msi claw",
            "ayaneo",
        ]
        .iter()
        .any(|key| name.contains(key))
    }

    pub fn classify(z: &ZoneConfig) -> Self {
        match Self::named(&Self::label(z)) {
            Self::Other if matches!(z.layout, ZoneLayout::Fans { .. }) => Self::Front,
            Self::Other
                if matches!(
                    z.layout,
                    ZoneLayout::Matrix {
                        cols: 10..,
                        rows: 3..=10,
                        ..
                    }
                ) =>
            {
                Self::Keyboard
            }
            role => role,
        }
    }

    fn named(name: &str) -> Self {
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        let word = |key| {
            name.split(|c: char| !c.is_ascii_alphabetic())
                .any(|w| w == key)
        };
        if Self::handheld(name)
            || has(&[
                "gamepad",
                "game pad",
                "joystick",
                "thumbstick",
                "grip",
                "dualsense",
            ])
        {
            if word("left") || word("links") {
                Self::LeftGrip
            } else if word("right") || word("rechts") {
                Self::RightGrip
            } else if has(&["screen", "display"]) {
                Self::Screen
            } else {
                Self::Gamepad
            }
        } else if has(&["laptop", "notebook", "netbook"]) && !has(&["display", "screen", "monitor"])
        {
            Self::Laptop
        } else if has(&[
            "keyboard",
            "keychron",
            "tastatur",
            "keypad",
            "huntsman",
            "blackwidow",
        ]) {
            Self::Keyboard
        } else if has(&[
            "mousepad",
            "mouse mat",
            "mousemat",
            "mouse pad",
            "deskmat",
            "desk pad",
            "desk",
            "light bar",
            "nanoleaf",
            "hue play",
            "wall",
        ]) {
            Self::Desk
        } else if has(&[
            "mouse",
            "maus",
            "deathadder",
            "basilisk",
            "g pro x superlight",
        ]) {
            Self::Mouse
        } else if has(&["monitor", "display", "screen", "ambilight"]) {
            Self::Screen
        } else if has(&[
            "headset",
            "headphone",
            "speaker",
            "microphone",
            "soundbar",
            "lautsprecher",
            "mikrofon",
        ]) {
            Self::Audio
        } else if has(&[
            "gpu",
            "geforce",
            "radeon",
            "graphics",
            "grafikkarte",
            "rtx ",
        ]) {
            Self::Graphics
        } else if word("ram")
            || has(&[
                "dimm",
                "dram",
                "memory",
                "ddr",
                "trident z",
                "vengeance",
                "dominator",
            ])
        {
            Self::Memory
        } else if has(&["front", "vorne"]) {
            Self::Front
        } else if word("top") || has(&["oben", "roof"]) {
            Self::Top
        } else if has(&["rear", "back fan", "exhaust", "heck", "hinten"]) {
            Self::Rear
        } else if has(&["bottom", "psu", "shroud", "unten", "boden", "underglow"]) {
            Self::Bottom
        } else if word("side") || has(&["seite", "lateral"]) {
            Self::Side
        } else if has(&["cpu", "pump", "waterblock", "cooler", "aio", "kraken"]) {
            Self::Cooler
        } else if has(&["radiator"]) {
            Self::Top
        } else if has(&["intake", "fans"]) {
            Self::Front
        } else {
            Self::Other
        }
    }
}

impl PcLayout {
    pub(super) fn suggest(zones: &[ZoneConfig], mounts: &BTreeMap<String, ZoneMount>) -> PcPreset {
        use ZoneMount::*;
        let roles: Vec<_> = zones
            .iter()
            .map(|z| {
                mounts
                    .get(&z.id)
                    .copied()
                    .unwrap_or_else(|| ZoneMount::classify(z))
            })
            .collect();
        if roles.is_empty() || roles.iter().any(|r| !r.external()) {
            return PcPreset::MidTower;
        }
        if roles
            .iter()
            .all(|r| matches!(r, Gamepad | LeftGrip | RightGrip))
            || zones
                .iter()
                .any(|z| ZoneMount::handheld(&ZoneMount::label(z)))
        {
            return PcPreset::Handheld;
        }
        if roles.contains(&Laptop) {
            return PcPreset::Laptop;
        }
        if roles.iter().all(|r| *r == Keyboard) {
            return PcPreset::Keyboard;
        }
        PcPreset::Peripherals
    }

    pub fn for_zones(preset: PcPreset, zones: &[ZoneConfig]) -> Self {
        Self::with_mounts(preset, zones, &BTreeMap::new())
    }

    pub(super) fn with_mounts(
        preset: PcPreset,
        zones: &[ZoneConfig],
        mounts: &BTreeMap<String, ZoneMount>,
    ) -> Self {
        Self {
            preset,
            automatic: false,
            peripherals: preset.desk_only()
                || matches!(preset, PcPreset::DeskLeft | PcPreset::DeskRight)
                || zones.iter().any(|z| {
                    mounts
                        .get(&z.id)
                        .copied()
                        .unwrap_or_else(|| ZoneMount::classify(z))
                        .external()
                }),
        }
    }

    /// The same bounds and orientation drive zone placement, the chassis and
    /// the airflow artwork. Coordinates are in the shared 1.6 by 1.0 scene.
    pub fn case_bounds(self) -> LayoutRect {
        use PcPreset::*;
        let (w, h) = match self.preset {
            MidTower | RightGlass | Inverted => (1.32, 0.94),
            FullTower => (1.05, 0.96),
            DualChamber => (1.54, 0.92),
            MicroAtx => (1.10, 0.82),
            MiniItx => (1.25, 0.64),
            VerticalItx => (0.63, 0.94),
            Horizontal => (1.52, 0.56),
            Rackmount => (1.55, 0.38),
            OpenBench => (1.45, 0.79),
            DeskLeft | DeskRight => (0.73, 0.88),
            Laptop => (1.24, 0.94),
            Handheld => (1.5, 0.65),
            Keyboard => (1.48, 0.63),
            Peripherals => (1.52, 0.94),
        };
        let (cx, w, h) = if self.peripherals && !self.preset.desk_only() {
            if self.preset == DeskRight {
                (1.20, w, h)
            } else if self.preset == DeskLeft {
                (0.40, w, h)
            } else {
                let k = (0.90_f32 / w).min(1.0);
                (0.48, w * k, h * k)
            }
        } else {
            (CANVAS_W * 0.5, w, h)
        };
        LayoutRect {
            x: cx - w * 0.5,
            y: (CANVAS_H - h) * 0.5,
            w,
            h,
        }
    }

    pub fn desk_bounds(self) -> Option<LayoutRect> {
        use PcPreset::*;
        if self.preset.desk_only() {
            return Some(self.case_bounds());
        }
        self.peripherals.then(|| {
            let (x, w) = match self.preset {
                DeskLeft => (0.81, 0.75),
                DeskRight => (0.04, 0.75),
                _ => (0.98, 0.58),
            };
            LayoutRect {
                x,
                y: 0.06,
                w,
                h: 0.88,
            }
        })
    }

    pub fn has_case(self) -> bool {
        !self.preset.desk_only()
    }

    /// Map an upright case's local coordinates into the selected orientation.
    pub fn project(self, x: f32, y: f32) -> (f32, f32) {
        use PcPreset::*;
        let (x, y) = match self.preset {
            RightGlass => (1.0 - x, y),
            Inverted | OpenBench => (x, 1.0 - y),
            VerticalItx => (y, 1.0 - x),
            Horizontal | Rackmount => (1.0 - y, x),
            _ => (x, y),
        };
        self.case_bounds().point(x, y)
    }

    pub(super) fn arrange(
        self,
        zones: &mut [ZoneConfig],
        mounts: &BTreeMap<String, ZoneMount>,
    ) -> bool {
        let places = self.placements(zones, mounts);
        let mut changed = false;
        for (zone, place) in zones.iter_mut().zip(places) {
            changed |= zone.layout.place(place);
        }
        changed
    }

    fn placements(
        self,
        zones: &[ZoneConfig],
        mounts: &BTreeMap<String, ZoneMount>,
    ) -> Vec<Placement> {
        let mut roles: Vec<_> = zones
            .iter()
            .map(|z| {
                let r = mounts
                    .get(&z.id)
                    .copied()
                    .unwrap_or_else(|| ZoneMount::classify(z));
                use ZoneMount::*;
                match r {
                    _ if !self.peripherals && r.external() => Other,
                    _ if self.preset == PcPreset::Keyboard && !r.external() => Keyboard,
                    _ if self.preset == PcPreset::Handheld && !r.external() => Gamepad,
                    _ if self.preset.desk_only() && !r.external() => Desk,
                    Laptop => Keyboard,
                    LeftGrip | RightGrip | Gamepad if self.preset != PcPreset::Handheld => Desk,
                    _ => r,
                }
            })
            .collect();

        if self.preset == PcPreset::Handheld {
            use ZoneMount::*;
            let mut left = roles.iter().filter(|&&r| r == LeftGrip).count();
            let mut right = roles.iter().filter(|&&r| r == RightGrip).count();
            for r in &mut roles {
                if *r == Gamepad {
                    if left <= right {
                        *r = LeftGrip;
                        left += 1;
                    } else {
                        *r = RightGrip;
                        right += 1;
                    }
                }
            }
        }
        zones
            .iter()
            .enumerate()
            .map(|(i, zone)| {
                let role = roles[i];
                let slot = roles[..i].iter().filter(|&&r| r == role).count();
                let count = roles.iter().filter(|&&r| r == role).count();
                let (rect, angle) = self.region(role, &roles);
                fit_zone(&zone.layout, rect, angle, slot, count)
            })
            .collect()
    }

    fn region(self, role: ZoneMount, roles: &[ZoneMount]) -> (LayoutRect, f32) {
        use ZoneMount::*;
        if role.external() {
            let desk = self.desk_bounds().unwrap_or_else(|| self.case_bounds());
            if self.preset == PcPreset::Handheld {
                return match role {
                    LeftGrip => (desk.region(0.025, 0.10, 0.145, 0.80), 90.0),
                    RightGrip => (desk.region(0.83, 0.10, 0.145, 0.80), 90.0),
                    Screen => (desk.region(0.21, 0.085, 0.58, 0.40), 0.0),
                    Keyboard => (desk.region(0.21, 0.52, 0.45, 0.24), 0.0),
                    Mouse => (desk.region(0.69, 0.52, 0.10, 0.24), 90.0),
                    Audio => (desk.region(0.21, 0.80, 0.25, 0.13), 0.0),
                    _ => (desk.region(0.49, 0.80, 0.30, 0.13), 0.0),
                };
            }
            if self.preset == PcPreset::Keyboard {
                return match role {
                    Keyboard => (
                        desk.region(
                            0.045,
                            0.11,
                            0.91,
                            if roles.iter().all(|&r| r == Keyboard) {
                                0.78
                            } else {
                                0.60
                            },
                        ),
                        0.0,
                    ),
                    Mouse => (desk.region(0.04, 0.77, 0.12, 0.17), 90.0),
                    Screen => (desk.region(0.19, 0.77, 0.31, 0.17), 0.0),
                    Audio => (desk.region(0.52, 0.77, 0.16, 0.17), 0.0),
                    _ => (desk.region(0.70, 0.77, 0.26, 0.17), 0.0),
                };
            }
            if self.preset == PcPreset::Laptop {
                return match role {
                    Screen => (desk.region(0.06, 0.045, 0.88, 0.39), 0.0),
                    Audio => (desk.region(0.026, 0.54, 0.07, 0.28), 90.0),
                    Keyboard => (desk.region(0.115, 0.52, 0.77, 0.29), 0.0),
                    Mouse => (desk.region(0.37, 0.84, 0.26, 0.09), 0.0),
                    _ => (desk.region(0.04, 0.951, 0.92, 0.035), 0.0),
                };
            }
            if roles.iter().all(|&r| r == Desk) {
                return (desk.region(0.035, 0.045, 0.93, 0.91), 0.0);
            }
            return match role {
                Keyboard => (desk.region(0.035, 0.535, 0.72, 0.33), 0.0),
                Mouse => (desk.region(0.79, 0.535, 0.18, 0.33), 90.0),
                Screen => (desk.region(0.05, 0.035, 0.72, 0.39), 0.0),
                Audio => (desk.region(0.82, 0.035, 0.15, 0.39), 90.0),
                _ if roles.contains(&Screen) || roles.contains(&Audio) => {
                    (desk.region(0.035, 0.89, 0.93, 0.09), 0.0)
                }
                _ => (desk.region(0.035, 0.035, 0.93, 0.39), 0.0),
            };
        }

        // Divide the interior according to installed components. Empty cooling
        // bays leave space for unknown controller channels, including large grids.
        let left = if roles.contains(&Rear) { 0.235 } else { 0.04 };
        let right = if roles.contains(&Side) {
            0.61
        } else if roles.contains(&Front) {
            0.755
        } else {
            0.955
        };
        let top = if roles.contains(&Top) { 0.31 } else { 0.055 };
        let bottom = if roles.contains(&Bottom) { 0.765 } else { 0.94 };
        let middle = bottom - top;
        let width = right - left;
        let gpu = if roles.contains(&Graphics) {
            0.34 * middle
        } else {
            0.0
        };
        let other_h = if roles.contains(&Cooler) || roles.contains(&Memory) {
            (middle - gpu) * 0.43
        } else {
            middle - gpu
        };
        let chip_h = middle - gpu - if roles.contains(&Other) { other_h } else { 0.0 };
        let mut angle = match role {
            Front | Side | Memory => 90.0,
            _ => 0.0,
        };
        let (x, y, w, h) = match role {
            Front => (0.785, 0.045, 0.195, 0.91),
            Top => (0.04, 0.035, 0.715, 0.245),
            Rear => (0.025, 0.305, 0.18, 0.285),
            Side => (0.635, 0.31, 0.12, 0.455),
            Bottom => (0.04, 0.795, 0.715, 0.17),
            Cooler => (left, top, width * 0.54, chip_h),
            Memory => (left + width * 0.565, top, width * 0.435, chip_h),
            Graphics => (left, bottom - gpu, width, gpu),
            _ => (left, bottom - gpu - other_h, width, other_h),
        };
        match self.preset {
            PcPreset::RightGlass => angle = 180.0 - angle,
            PcPreset::Inverted | PcPreset::OpenBench => angle = -angle,
            PcPreset::VerticalItx => angle -= 90.0,
            PcPreset::Horizontal | PcPreset::Rackmount => angle += 90.0,
            _ => {}
        }
        let (x0, y0) = self.project(x, y);
        let (x1, y1) = self.project(x + w, y + h);
        (
            LayoutRect {
                x: x0.min(x1),
                y: y0.min(y1),
                w: (x1 - x0).abs(),
                h: (y1 - y0).abs(),
            },
            sanitize_angle_deg(angle),
        )
    }
}

/// Fit in physical canvas units. A fan row spans one diameter plus 1.14 per
/// subsequent fan. A matrix retains its row/column ratio, holes and wiring.
fn fit_zone(layout: &ZoneLayout, rect: LayoutRect, angle: f32, slot: usize, n: usize) -> Placement {
    let vertical = matches!(angle, 90.0 | 270.0);
    // Keep repeated channels in the same grid even when the shapes differ.
    let target_aspect = if vertical { 0.32 } else { 2.8 };
    let cols = ((n as f32 * rect.w / rect.h / target_aspect).sqrt().round() as usize).clamp(1, n);
    let rows = n.div_ceil(cols);
    let cell = rect.region(
        (slot % cols) as f32 / cols as f32,
        (slot / cols) as f32 / rows as f32,
        1.0 / cols as f32,
        1.0 / rows as f32,
    );
    let (x, y) = cell.point(0.5, 0.5);
    let (w, h) = if vertical {
        (cell.h, cell.w)
    } else {
        (cell.w, cell.h)
    };
    let size = match layout {
        ZoneLayout::Fans { .. } => (w / layout.span_factor()).min(h) * 0.90,
        ZoneLayout::Strip { .. } => w * 0.90,
        ZoneLayout::Matrix { rows, cols, .. } => {
            w.min(h * (*cols).max(1) as f32 / (*rows).max(1) as f32) * 0.86
        }
    };
    Placement {
        x,
        y,
        angle,
        // Match normalize()/place() so rescans can still recognize untouched
        // placements at the minimum display size on densely populated stages.
        size: size.max(MIN_ZONE_LENGTH / layout.span_factor()),
        ..layout.placement()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ColorOrder, MAX_CONFIG_ZONES};
    use crate::geometry::{ZoneGeometry, sample_case_zones};
    use std::collections::BTreeSet;

    fn strip(name: &str) -> ZoneConfig {
        ZoneConfig {
            id: format!("openrgb:{name}:loc/z0"),
            name: name.to_string(),
            enabled: false,
            color_order: ColorOrder::Grb,
            layout: ZoneLayout::Strip {
                x: 0.3,
                y: 0.4,
                angle: 91.0,
                length: 0.5,
                leds: 31,
                reverse: true,
            },
        }
    }

    fn keyboard() -> ZoneConfig {
        let mut zone = strip("Keyboard");
        zone.layout = ZoneLayout::Matrix {
            rows: 2,
            cols: 4,
            leds: 6,
            map: vec![0, 1, -1, 2, 5, -1, 4, 3],
            x: 0.5,
            y: 0.5,
            angle: 0.0,
            length: 0.4,
            reverse: true,
        };
        zone
    }

    fn controller(device_type: i32) -> crate::openrgb::OpenRgbControllerMeta {
        use crate::openrgb::{OpenRgbControllerMeta, OpenRgbZoneInfo, OpenRgbZoneType};
        OpenRgbControllerMeta {
            link: Default::default(),
            index: 0,
            device_type,
            name: "Ω 9".into(),
            slug: "9".into(),
            vendor: String::new(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: String::new(),
            location_key: "rear-top-fan".into(),
            led_count: 6,
            zones: vec![OpenRgbZoneInfo {
                setup: Default::default(),
                index: 2,
                name: "Zone".into(),
                zone_type: OpenRgbZoneType::Matrix,
                led_count: 6,
                leds_min: 6,
                leds_max: 6,
                start_led: 0,
                matrix_rows: 2,
                matrix_cols: 4,
                matrix_map: vec![0, 1, -1, 2, 5, -1, 4, 3],
            }],
            active_mode: 0,
            direct_mode_index: Some(0),
            has_direct_mode: true,
            usb_vid_pid: None,
            remote_sdk: false,
        }
    }

    #[test]
    fn sdk_class_places_opaque_names_and_compact_matrices_without_rewriting_bindings() {
        use ZoneMount::*;
        for (kind, role, preset) in [
            (1, Memory, PcPreset::MidTower),
            (2, Graphics, PcPreset::MidTower),
            (3, Cooler, PcPreset::MidTower),
            (5, Keyboard, PcPreset::Keyboard),
            (6, Mouse, PcPreset::Peripherals),
            (7, Desk, PcPreset::Peripherals),
            (8, Audio, PcPreset::Peripherals),
            (10, Gamepad, PcPreset::Handheld),
            (18, Keyboard, PcPreset::Keyboard),
            (19, Laptop, PcPreset::Laptop),
            (20, Screen, PcPreset::Peripherals),
            (21, Other, PcPreset::MidTower),
        ] {
            let controllers = [controller(kind)];
            let mut cfg = AppConfig {
                zones: crate::geometry::discover_hardware_zones(&[], &controllers, &[], &[]),
                ..AppConfig::default()
            };
            cfg.place_discovered(1, true, &controllers);
            assert_eq!(
                cfg.zones,
                crate::geometry::synthesize_hardware_zones(&[], &controllers)
            );
            let z = &cfg.zones[0];
            assert_eq!(z.name, "Ω 9");
            assert_eq!(z.id, "openrgb:9:rear-top-fan/z2");
            assert_eq!(cfg.detected_mount(z), role);
            assert_eq!(cfg.pc_layout.unwrap().preset, preset);
            assert!(cfg.zone_mounts.is_empty());
            assert!(
                matches!(&z.layout, ZoneLayout::Matrix { rows: 2, cols: 4, leds: 6, map, .. }
                if map == &controllers[0].zones[0].matrix_map)
            );
            let saved: AppConfig =
                serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
            assert_eq!(saved.detected_mount(&saved.zones[0]), role);
        }
    }

    #[test]
    fn device_class_and_sole_channel_description_beat_ambiguous_matrix_dimensions() {
        let mut ctrl = controller(20);
        ctrl.zones[0].matrix_cols = 16;
        ctrl.zones[0].matrix_rows = 6;
        let mut cfg = AppConfig::default();
        for (kind, channel, mount) in [
            (20, "Zone", ZoneMount::Screen),
            (4, "Rear exhaust", ZoneMount::Rear),
            (4, "Side intake", ZoneMount::Side),
            (21, "Zone", ZoneMount::Keyboard),
        ] {
            ctrl.device_type = kind;
            ctrl.zones[0].name = channel.into();
            let controllers = std::slice::from_ref(&ctrl);
            cfg.zones = crate::geometry::discover_hardware_zones(&[], controllers, &[], &[]);
            cfg.place_discovered(1, true, controllers);
            assert_eq!(cfg.detected_mount(&cfg.zones[0]), mount);
            assert_eq!(cfg.zones[0].name, ctrl.name);
        }
    }

    #[test]
    fn handheld_grips_are_sided_independent_of_enumeration_and_allow_reassignment() {
        let mut cfg = AppConfig {
            zones: vec![
                strip("ROG-Ally Right stick"),
                strip("ROG Ally Left stick"),
                strip("Screen"),
            ],
            ..AppConfig::default()
        };
        cfg.place_discovered(3, true, &[]);
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::Handheld);
        let right = cfg.zones[0].layout.center().0;
        let left = cfg.zones[1].layout.center().0;
        let screen = cfg.zones[2].layout.center().0;
        assert!(left < screen && right > screen);
        let id = cfg.zones[0].id.clone();
        cfg.edit_layout(LayoutEdit::Mount {
            zone_id: id.clone(),
            location: Some(ZoneMount::LeftGrip),
        });
        assert!(cfg.zones[0].layout.center().0 < screen);
        assert_ne!(cfg.zones[0].layout.center(), cfg.zones[1].layout.center());
        cfg.edit_layout(LayoutEdit::Mount {
            zone_id: id,
            location: None,
        });
        assert_eq!(cfg.zones[0].layout.center().0, right);
    }

    #[test]
    fn late_hardware_can_expand_a_suggested_layout_but_never_switches_a_chosen_template() {
        let mut cfg = AppConfig {
            zones: vec![keyboard()],
            ..AppConfig::default()
        };
        cfg.place_discovered(1, true, &[]);
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::Keyboard);
        let mut manual = cfg.clone();
        manual.edit_layout(LayoutEdit::Apply(PcPreset::Keyboard));
        cfg.zones.push(strip("Mouse"));
        cfg.place_discovered(1, false, &[]);
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::Peripherals);
        cfg.zones.push(strip("Front fans"));
        cfg.place_discovered(1, false, &[]);
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::MidTower);
        assert!(cfg.pc_layout.unwrap().peripherals);
        manual.zones.push(strip("Front fans"));
        manual.place_discovered(1, false, &[]);
        assert_eq!(manual.pc_layout.unwrap().preset, PcPreset::Keyboard);
    }

    fn mixed() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.zones.push(keyboard());
        cfg.zones.extend(
            [
                "Mouse",
                "Headset",
                "Monitor",
                "Desk strip",
                "Side intake",
                "GPU logo",
                "GPU edge",
                "DIMM 1",
                "DIMM 2",
                "Pump",
                "ARGB 1",
                "ARGB 2",
            ]
            .map(strip),
        );
        cfg
    }

    #[test]
    fn all_presets_fit_distinct_zones_preserve_electrical_data_and_are_idempotent() {
        let original = mixed();
        let start = original.layout_snapshot();
        let mut cfg = original.clone();
        let mut stage_signatures = BTreeSet::new();
        for preset in PcPreset::ALL {
            assert!(cfg.edit_layout(LayoutEdit::Apply(preset)));
            assert!(!cfg.edit_layout(LayoutEdit::Apply(preset)), "{preset}");
            let mut centers = BTreeSet::new();
            for (prev, z) in original.zones.iter().zip(&cfg.zones) {
                let (x, y) = z.layout.center();
                assert!(
                    centers.insert((x.to_bits(), y.to_bits())),
                    "{preset} {}",
                    z.id
                );
                let geometry = ZoneGeometry::from_layout(z);
                assert_eq!(geometry.len(), prev.layout.total_leds());
                for &[x, y] in geometry.canvas_pos.iter() {
                    assert!(
                        (0.0..=CANVAS_W).contains(&x) && (0.0..=CANVAS_H).contains(&y),
                        "{preset} {} ({x}, {y})",
                        z.name
                    );
                }
                let mut normalized = z.clone();
                normalized.layout.normalize();
                assert_eq!(&normalized, z);
                normalized.layout.place(prev.layout.placement());
                assert_eq!(&normalized, prev, "non-spatial fields changed for {preset}");
            }
            assert!(
                stage_signatures.insert(centers),
                "duplicate stage for {preset}"
            );
        }
        assert!(cfg.edit_layout(LayoutEdit::Restore(start)));
        assert_eq!(cfg, original);
    }

    #[test]
    fn facing_and_quarter_turns_change_world_positions_and_effect_samples() {
        let mut cfg = AppConfig::default();
        let place = |cfg: &mut AppConfig, preset| {
            cfg.edit_layout(LayoutEdit::Apply(preset));
            ZoneGeometry::from_layout(&cfg.zones[0])
        };
        let upright = place(&mut cfg, PcPreset::MidTower);
        let mirrored = place(&mut cfg, PcPreset::RightGlass);
        let inverted = place(&mut cfg, PcPreset::Inverted);
        let flat = place(&mut cfg, PcPreset::Horizontal);
        assert!(upright.fan_rings[0].0[0] > CANVAS_W * 0.5);
        assert!(mirrored.fan_rings[0].0[0] < CANVAS_W * 0.5);
        assert!(upright.fan_rings[0].0[1] < upright.fan_rings[2].0[1]);
        assert!(inverted.fan_rings[0].0[1] > inverted.fan_rings[2].0[1]);
        assert!((flat.fan_rings[0].0[1] - flat.fan_rings[2].0[1]).abs() < 1e-5);
        assert_ne!(upright.norm_pos, mirrored.norm_pos);
        assert_ne!(upright.norm_pos, inverted.norm_pos);
    }

    #[test]
    fn additional_hardware_and_delayed_keyboard_keep_manual_positions() {
        let mut cfg = AppConfig::default();
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::DualChamber));
        cfg.zones = vec![strip("Front"), strip("Side"), strip("GPU")];
        cfg.place_discovered(3, true, &[]);
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::DualChamber);
        cfg.zones.push(keyboard());
        cfg.place_discovered(1, false, &[]);
        let plan = cfg.pc_layout.unwrap();
        assert!(plan.peripherals);
        assert!(cfg.zones[3].layout.center().0 > plan.case_bounds().x + plan.case_bounds().w);
        cfg.zones[1].layout.set_center(0.13, 0.69);
        let before = cfg.zones.clone();
        cfg.zones.push(strip("Mouse"));
        cfg.place_discovered(1, false, &[]);
        assert_eq!(&cfg.zones[..before.len()], &before);
        assert!(cfg.zones[4].layout.center().0 > plan.case_bounds().x + plan.case_bounds().w);
    }

    #[test]
    fn removing_last_peripheral_expands_case_and_retains_manual_neighbours() {
        let mut cfg = AppConfig {
            zones: vec![strip("Front"), strip("Channel 1"), strip("ARGB 1")],
            ..AppConfig::default()
        };
        let id = cfg.zones[1].id.clone();
        cfg.zone_hints.insert(id.clone(), ZoneMount::Keyboard);
        cfg.zone_mounts.insert(id.clone(), ZoneMount::Mouse);
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::DualChamber));
        let before = cfg.pc_layout.unwrap();
        assert!(before.peripherals);
        cfg.zones[2].layout.set_center(0.31, 0.73);
        let manual = cfg.zones[2].clone();
        assert_eq!(cfg.remove_layout_zone(1).id, id);
        let after = cfg.pc_layout.unwrap();
        assert_eq!(after.preset, PcPreset::DualChamber);
        assert!(!after.peripherals);
        assert!(after.case_bounds().w > before.case_bounds().w);
        assert!(cfg.zones[0].layout.center().0 > 1.0);
        assert_eq!(cfg.zones[1], manual);
        assert!(cfg.zone_mounts.is_empty() && cfg.zone_hints.is_empty());

        // A user-selected desk intentionally reserves space for peripherals.
        cfg.zones.push(keyboard());
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::DeskRight));
        cfg.remove_layout_zone(2);
        assert!(cfg.pc_layout.unwrap().peripherals);
    }

    #[test]
    fn cancel_after_keyboard_arrives_restores_the_case_with_a_visible_desk() {
        let mut cfg = AppConfig {
            zones: vec![strip("Front"), strip("ARGB 1")],
            ..AppConfig::default()
        };
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::DualChamber));
        cfg.zones[1].layout.set_center(0.17, 0.43);
        let manual = cfg.zones[1].clone();
        let before = cfg.layout_snapshot();
        let mut expected = cfg.clone();
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::DeskRight));
        for state in [&mut cfg, &mut expected] {
            state.zones.push(keyboard());
            state.place_discovered(1, false, &[]);
        }
        assert!(cfg.edit_layout(LayoutEdit::Restore(before)));
        assert_eq!(cfg, expected);
        assert_eq!(cfg.zones[1], manual);
        let desk = cfg.pc_layout.unwrap().desk_bounds().unwrap();
        assert!(cfg.zones[2].layout.center().0 >= desk.x);

        let with_keyboard = cfg.layout_snapshot();
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::RightGlass));
        cfg.remove_layout_zone(2);
        assert!(cfg.edit_layout(LayoutEdit::Restore(with_keyboard)));
        assert_eq!(cfg.pc_layout.unwrap().preset, PcPreset::DualChamber);
        assert!(!cfg.pc_layout.unwrap().peripherals);
        assert_eq!(cfg.zones[1], manual);
        assert_eq!(cfg.zones.len(), 2);
    }

    #[test]
    fn cancel_skips_removed_devices_and_preserves_simultaneous_hardware_changes() {
        let mut cfg = mixed();
        let original = cfg.layout_snapshot();
        let first = cfg.zones[0].layout.placement();
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::Inverted));
        cfg.zones.remove(1);
        cfg.zones[0].enabled = false;
        if let ZoneLayout::Fans { leds_per_fan, .. } = &mut cfg.zones[0].layout {
            *leds_per_fan = 32;
        }
        let added = strip("New controller");
        cfg.zones.insert(0, added.clone());
        assert!(cfg.edit_layout(LayoutEdit::Restore(original)));
        assert_eq!(cfg.pc_layout, None);
        assert_eq!(cfg.zones[0], added);
        assert_eq!(cfg.zones[1].layout.placement(), first);
        assert!(!cfg.zones[1].enabled);
        assert_eq!(cfg.zones[1].layout.total_leds(), 96);
        assert!(!cfg.zones.iter().any(|z| z.id == "top-radiator"));
    }

    #[test]
    fn generic_channels_can_be_mounted_without_disturbing_hand_placed_neighbours() {
        let mut cfg = AppConfig {
            zones: vec![strip("ARGB 1"), strip("ARGB 2"), strip("ARGB 3")],
            ..AppConfig::default()
        };
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::MidTower));
        cfg.zones[1].layout.set_center(0.26, 0.42);
        let manual = cfg.zones[1].clone();
        let origin = cfg.clone();
        let first = cfg.zones[0].id.clone();
        let mount = |cfg: &mut AppConfig, location| {
            cfg.edit_layout(LayoutEdit::Mount {
                zone_id: first.clone(),
                location,
            })
        };
        assert!(mount(&mut cfg, Some(ZoneMount::Front)));
        assert!(cfg.zones[0].layout.center().0 > 1.0);
        assert_eq!(cfg.zones[0].layout.angle_and_size().0, 90.0);
        assert_eq!(cfg.zones[1], manual);
        let mounted = cfg.clone();
        assert!(mount(&mut cfg, Some(ZoneMount::Mouse)));
        assert!(cfg.pc_layout.unwrap().peripherals);
        assert_eq!(cfg.zones[1], manual);
        assert!(cfg.edit_layout(LayoutEdit::Restore(mounted.layout_snapshot())));
        assert_eq!(cfg, mounted);
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::RightGlass));
        assert!(cfg.zones[0].layout.center().0 < 0.6);
        assert_eq!(cfg.zone_mounts[&first], ZoneMount::Front);
        assert!(mount(&mut cfg, None));
        assert!(cfg.zone_mounts.is_empty());
        assert!(cfg.edit_layout(LayoutEdit::Restore(origin.layout_snapshot())));
        assert_eq!(cfg, origin);
        assert!(!cfg.edit_layout(LayoutEdit::Mount {
            zone_id: "missing".into(),
            location: Some(ZoneMount::Side),
        }));
        cfg.zone_mounts.insert("missing".into(), ZoneMount::Side);
        cfg.normalize();
        assert!(cfg.zone_mounts.is_empty());
    }

    #[test]
    fn manual_controls_persist_across_rig_backup_and_legacy_configs_keep_their_stage() {
        let legacy = serde_json::to_value(AppConfig::default()).unwrap();
        assert!(legacy.get("pc_layout").is_none());
        assert!(legacy.get("zone_mounts").is_none());
        assert!(legacy.get("zone_hints").is_none());
        let mut cfg: AppConfig = serde_json::from_value(legacy).unwrap();
        assert_eq!(cfg.zones, sample_case_zones());
        assert_eq!(cfg.pc_layout, None);
        cfg.edit_layout(LayoutEdit::Apply(PcPreset::RightGlass));
        cfg.edit_layout(LayoutEdit::Mount {
            zone_id: "psu-strip".to_owned(),
            location: Some(ZoneMount::Side),
        });
        let adjust = |cfg: &mut AppConfig, edit| {
            cfg.edit_layout(LayoutEdit::Adjust {
                zone_id: "psu-strip".to_owned(),
                edit,
            })
        };
        assert!(!adjust(&mut cfg, PlacementEdit::X(f32::NAN)));
        assert!(!adjust(&mut cfg, PlacementEdit::Size(f32::INFINITY)));
        assert!(adjust(&mut cfg, PlacementEdit::X(0.17)));
        assert!(adjust(&mut cfg, PlacementEdit::Y(0.78)));
        assert!(adjust(&mut cfg, PlacementEdit::Angle(-45.0)));
        assert!(adjust(&mut cfg, PlacementEdit::Turn90));
        assert!(adjust(&mut cfg, PlacementEdit::Size(0.3)));
        assert_eq!(cfg.zones[3].layout.center(), (0.17, 0.78));
        assert_eq!(cfg.zones[3].layout.angle_and_size(), (45.0, 0.3));
        let dir = std::env::temp_dir().join(format!("airglow-layout-test-{}", std::process::id()));
        let path = crate::system::export_rig_bundle_to_dir(&cfg, &dir).unwrap();
        let saved = crate::system::import_rig_bundle(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let _ = std::fs::remove_dir(dir);
        assert_eq!(saved, cfg);
    }

    #[test]
    fn maximum_fan_chains_and_tall_matrices_fit_small_mounts_without_changing_led_counts() {
        let mut cfg = AppConfig::default();
        cfg.zones.truncate(1);
        if let ZoneLayout::Fans {
            fans, leds_per_fan, ..
        } = &mut cfg.zones[0].layout
        {
            *fans = crate::geometry::MAX_ZONE_FANS;
            *leds_per_fan = crate::geometry::MAX_ZONE_LEDS_PER_FAN;
        }
        let mut pad = keyboard();
        pad.layout = ZoneLayout::Matrix {
            rows: 1024,
            cols: 1,
            leds: 1024,
            map: (0..1024).collect(),
            x: 0.5,
            y: 0.5,
            angle: 0.0,
            length: 0.4,
            reverse: true,
        };
        cfg.zones.push(pad);
        for preset in PcPreset::ALL {
            cfg.edit_layout(LayoutEdit::Apply(preset));
            let before = cfg.zones.clone();
            for zone in &mut cfg.zones {
                zone.layout.normalize();
                let geom = ZoneGeometry::from_layout(zone);
                assert!(
                    geom.canvas_pos
                        .iter()
                        .all(|[x, y]| (0.0..=CANVAS_W).contains(x) && (0.0..=CANVAS_H).contains(y)),
                    "{preset} {}",
                    zone.name
                );
            }
            assert_eq!(cfg.zones, before);
            assert_eq!(cfg.zones[0].layout.total_leds(), 32 * 64);
            assert_eq!(cfg.zones[1].layout.total_leds(), 1024);
        }
    }

    #[test]
    fn many_identical_channels_get_unique_slots_beyond_the_old_eight() {
        let mut zones: Vec<_> = (0..MAX_CONFIG_ZONES)
            .map(|i| strip(&format!("Header {i}")))
            .collect();
        let plan = PcLayout::for_zones(PcPreset::MidTower, &zones);
        assert!(plan.arrange(&mut zones, &BTreeMap::new()));
        let centers: BTreeSet<_> = zones
            .iter()
            .map(|z| {
                let (x, y) = z.layout.center();
                (x.to_bits(), y.to_bits())
            })
            .collect();
        assert_eq!(centers.len(), zones.len());
    }

    #[test]
    fn a_sparse_map_wider_than_64_and_longer_than_4096_keeps_its_row_stride() {
        let mut key = keyboard();
        let (rows, cols) = (48, 128);
        let mut map = vec![-1; rows * cols];
        map[0] = 0;
        map[cols - 1] = 1;
        map[cols] = 2;
        map[(rows - 1) * cols] = 3;
        key.layout = ZoneLayout::Matrix {
            leds: 4,
            rows,
            cols,
            x: 0.8,
            y: 0.5,
            length: 0.7,
            angle: 0.0,
            reverse: false,
            map,
        };
        let original = key.layout.clone();
        key.layout.normalize();
        assert_eq!(key.layout, original);
        let geo = ZoneGeometry::from_layout(&key);
        let p = &geo.canvas_pos;
        assert!(p[1][0] > p[0][0]);
        assert_eq!(p[0][0], p[2][0]);
        assert_eq!(p[0][0], p[3][0]);
        assert!(p[3][1] > p[2][1] && p[2][1] > p[0][1]);
    }
}
