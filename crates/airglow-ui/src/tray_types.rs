//! Tray actions and menu state shared by Windows and Linux.

use airglow_core::effects::EffectId;

#[derive(Debug, Clone)]
pub enum TrayAction {
    OpenWindow,
    ToggleCompactMode,
    ToggleLights,
    ToggleOverviewStageAnimation,
    SetBrightness(u8),
    ApplyPreset(String),
    SelectEffect(EffectId),
    SelectFanCurve(String),
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayMenuState<'a> {
    pub lights_on: bool,
    pub brightness: u8,
    pub active_preset: Option<&'a str>,
    pub active_effect: EffectId,
    pub active_curve: &'a str,
    /// An auto-tune has saved a "tuned" curve, so the Fan Curves submenu lists it too.
    pub has_tuned_curve: bool,
    pub overview_stage_animated: bool,
}

impl Default for TrayMenuState<'static> {
    fn default() -> Self {
        Self {
            lights_on: true,
            brightness: 100,
            active_preset: None,
            active_effect: EffectId::Gradient,
            active_curve: "balanced",
            has_tuned_curve: false,
            overview_stage_animated: true,
        }
    }
}
