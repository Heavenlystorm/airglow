//! Reviewed component layouts. These describe the accessories, not their USB controllers.

pub mod evidence;
#[cfg(test)]
mod tests;

/// Exact product verified against a wildcard detector. No entry claims
/// matching firmware or a successful physical lighting test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeUsb {
    pub vid: u16,
    pub pid: u16,
    pub model: &'static str,
    pub detector: &'static str,
    pub requirement: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// Read the same records checked at build time. Null IDs and historical records
/// are deliberately retained for readers, never used to detect a device.
pub fn evidence() -> &'static [evidence::Evidence] {
    static DATA: std::sync::LazyLock<evidence::Registry> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../hardware/evidence.json"))
            .expect("evidence was validated at build time")
    });
    &DATA.tests
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Ring,
    Strip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wiring {
    Series,
    Mirror,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentProfile {
    pub id: &'static str,
    pub model: &'static str,
    pub aliases: &'static [&'static str],
    pub leds: usize,
    pub shape: Shape,
    pub wiring: Wiring,
    pub controller: Option<&'static str>,
    pub source: &'static str,
    /// Only present when an actual physical layout is documented.
    pub layout: Option<PhysicalLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalLayout {
    /// Coordinate index for each successive LED on the wire.
    pub order: &'static [u16],
    /// Thousandths of the layout width and height, measured from the top left.
    pub coordinates: &'static [[u16; 2]],
    pub source: &'static str,
}

impl PhysicalLayout {
    /// Normalized coordinates, indexed by position on the signal wire.
    /// The catalog validator requires a full permutation of distinct points.
    pub fn point(&self, wire: usize) -> Option<[f32; 2]> {
        let index = usize::from(*self.order.get(wire)?);
        let [x, y] = *self.coordinates.get(index)?;
        Some([f32::from(x) / 1000.0, f32::from(y) / 1000.0])
    }
}

pub fn components() -> &'static [ComponentProfile] {
    COMPONENTS
}

pub fn component(id: &str) -> Option<&'static ComponentProfile> {
    components().iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Experimental,
    Unverified,
    Tested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeProfile {
    pub id: &'static str,
    pub vid: u16,
    pub pid: u16,
    pub model: &'static str,
    pub aliases: &'static [&'static str],
    pub rgb: u8,
    pub pwm: u8,
    pub family: &'static str,
    pub protocol_version: u8,
    pub windows: Support,
    pub linux: Support,
}

pub fn native_profiles() -> &'static [NativeProfile] {
    NATIVE
}

pub fn native(vid: u16, pid: u16) -> Option<&'static NativeProfile> {
    native_profiles()
        .iter()
        .find(|p| (p.vid, p.pid) == (vid, pid))
}
