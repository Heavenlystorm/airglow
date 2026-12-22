//! Native Windows system tray integration powered by Tauri's `tray-icon` + `muda`.
//! Exposes Open, Compact Mini-Mode, Lights On, Lighting Canvas Animation toggle, Brightness presets,
//! Profiles/Effects/Fan Curves submenus with active checkmarks, Quit, live-tinted icon, and °C/°F tooltip.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airglow_core::effects::EffectId;
use muda::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::brand;

const BRIGHTNESS_LEVELS: [u8; 5] = [100, 75, 50, 25, 10];
const TRAY_STATUS_THROTTLE: Duration = Duration::from_secs(1);
const TRAY_TOOLTIP_CADENCE: Duration = Duration::from_secs(5);
const TRAY_TOOLTIP_TEMP_DEADBAND: f32 = 2.0;
const TRAY_TOOLTIP_DUTY_DEADBAND: u8 = 3;
/// Coalesces Windows double-click bursts (`Click(Up)` -> `DoubleClick` -> `Click(Up)`)
/// on the tray icon into a single open wakeup.
const TRAY_OPEN_COALESCE_WINDOW: Duration = Duration::from_millis(350);

static TRAY_EVENTS: Mutex<Vec<TrayIconEvent>> = Mutex::new(Vec::new());
static LAST_TRAY_OPEN_EVENT: Mutex<Option<Instant>> = Mutex::new(None);
static MENU_EVENTS: Mutex<Vec<MenuEvent>> = Mutex::new(Vec::new());
static EVENT_HANDLERS_INSTALLED: AtomicBool = AtomicBool::new(false);

fn is_open_tray_event(ev: &TrayIconEvent) -> bool {
    matches!(
        ev,
        TrayIconEvent::Click {
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
            ..
        } | TrayIconEvent::DoubleClick {
            button: tray_icon::MouseButton::Left,
            ..
        }
    )
}

fn should_accept_tray_open_event(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|prev| now.saturating_duration_since(prev) < TRAY_OPEN_COALESCE_WINDOW) {
        return false;
    }
    *last = Some(now);
    true
}

#[derive(Debug, Clone, Default)]
pub struct RawTrayEvents {
    pub open_clicks: usize,
    pub menu_ids: Vec<MenuId>,
}

impl RawTrayEvents {
    pub fn is_empty(&self) -> bool {
        self.open_clicks == 0 && self.menu_ids.is_empty()
    }
}

/// Installs event-driven `tray-icon` and `muda` callbacks that queue actionable events
/// and immediately invoke `on_event` so the UI background stream can wake on demand
/// without polling on a periodic timer.
pub fn install_event_handlers(on_event: Arc<dyn Fn() + Send + Sync>) {
    EVENT_HANDLERS_INSTALLED.store(true, Ordering::Release);
    let on_tray = Arc::clone(&on_event);
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if is_open_tray_event(&ev) {
            let accept = LAST_TRAY_OPEN_EVENT
                .lock()
                .map(|mut last| should_accept_tray_open_event(&mut last, Instant::now()))
                .unwrap_or(true);
            if !accept {
                return;
            }
            if let Ok(mut queue) = TRAY_EVENTS.lock() {
                queue.push(ev);
            }
            on_tray();
        }
    }));
    MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
        if let Ok(mut queue) = MENU_EVENTS.lock() {
            queue.push(ev);
        }
        on_event();
    })));
}

/// Drains all currently queued tray icon and menu events immediately so the event-driven
/// background stream empties the queues before parking on `Notify::notified()`.
pub fn drain_pending_events() -> RawTrayEvents {
    let mut out = RawTrayEvents::default();
    let queued_tray = TRAY_EVENTS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for ev in queued_tray {
        if is_open_tray_event(&ev) {
            out.open_clicks += 1;
        }
    }
    if !EVENT_HANDLERS_INSTALLED.load(Ordering::Acquire) {
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if is_open_tray_event(&ev) {
                out.open_clicks += 1;
            }
        }
    }
    let queued_menu = MENU_EVENTS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    out.menu_ids.reserve(queued_menu.len());
    for ev in queued_menu {
        out.menu_ids.push(ev.id);
    }
    if !EVENT_HANDLERS_INSTALLED.load(Ordering::Acquire) {
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            out.menu_ids.push(ev.id);
        }
    }
    out
}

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

fn nearest_brightness_preset(b: u8) -> u8 {
    BRIGHTNESS_LEVELS
        .iter()
        .copied()
        .min_by_key(|&lvl| (lvl as i16 - b as i16).abs())
        .unwrap_or(100)
}

struct MenuBindings {
    open_id: MenuId,
    compact_id: MenuId,
    lights_id: MenuId,
    lights_item: CheckMenuItem,
    overview_anim_id: MenuId,
    overview_anim_item: CheckMenuItem,
    quit_id: MenuId,
    brightness_items: Vec<(MenuId, u8, CheckMenuItem)>,
    preset_items: Vec<(MenuId, String, CheckMenuItem)>,
    effect_items: Vec<(MenuId, EffectId, CheckMenuItem)>,
    curve_items: Vec<(MenuId, String, CheckMenuItem)>,
}

pub struct TrayController {
    tray: TrayIcon,
    bindings: MenuBindings,
    presets_snapshot: Vec<(String, String)>,
    last_tint_key: (u8, u8, u8),
    last_tooltip: String,
    last_lights_on: bool,
    last_overview_anim: bool,
    last_brightness_preset: u8,
    last_preset: Option<String>,
    last_effect: EffectId,
    last_curve: String,
    last_has_tuned: bool,
    last_sync: Option<Instant>,
    last_icon_update: Option<Instant>,
    last_lights_for_icon: bool,
    last_tooltip_update: Option<Instant>,
    last_tooltip_cpu: Option<f32>,
    last_tooltip_gpu: Option<f32>,
    last_tooltip_duty: u8,
    last_tooltip_unit: u8,
}

fn presets_match_borrowed<'a, I>(snapshot: &[(String, String)], presets: I) -> bool
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut count = 0usize;
    for (id, name) in presets {
        match snapshot.get(count) {
            Some((old_id, old_name)) if old_id == id && old_name == name => count += 1,
            _ => return false,
        }
    }
    count == snapshot.len()
}

fn should_regenerate_icon(
    key: (u8, u8, u8),
    last_key: (u8, u8, u8),
    lights_on: bool,
    last_lights: bool,
    last_update: Option<Instant>,
    now: Instant,
) -> bool {
    if key == last_key && last_update.is_some() {
        return false;
    }
    match last_update {
        None => true,
        Some(t) => lights_on != last_lights || now.saturating_duration_since(t) >= TRAY_STATUS_THROTTLE,
    }
}

fn build_menu(presets: &[(String, String)], state: &TrayMenuState<'_>) -> (Menu, MenuBindings) {
    let menu = Menu::new();
    let open_item = MenuItem::new("Open Airglow", true, None);
    let compact_item = MenuItem::new("Compact Mini-Mode", true, None);
    let lights_item = CheckMenuItem::new("Lights On", true, state.lights_on, None);
    let overview_anim = state.overview_stage_animated;
    let overview_anim_item =
        CheckMenuItem::new("Lighting Canvas Animation", true, overview_anim, None);
    let quit_item = MenuItem::new("Quit Airglow", true, None);

    let open_id = open_item.id().clone();
    let compact_id = compact_item.id().clone();
    let lights_id = lights_item.id().clone();
    let overview_anim_id = overview_anim_item.id().clone();
    let quit_id = quit_item.id().clone();

    let _ = menu.append(&open_item);
    let _ = menu.append(&compact_item);
    let _ = menu.append(&lights_item);
    let _ = menu.append(&overview_anim_item);
    let _ = menu.append(&PredefinedMenuItem::separator());

    // Brightness submenu
    let bright_sub = Submenu::new("Brightness", true);
    let active_b = nearest_brightness_preset(state.brightness);
    let mut brightness_items = Vec::with_capacity(BRIGHTNESS_LEVELS.len());
    for lvl in BRIGHTNESS_LEVELS {
        let item = CheckMenuItem::new(format!("{lvl}%"), true, lvl == active_b, None);
        brightness_items.push((item.id().clone(), lvl, item.clone()));
        let _ = bright_sub.append(&item);
    }
    let _ = menu.append(&bright_sub);

    // Profiles submenu
    let profiles_sub = Submenu::new("Profiles", true);
    let mut preset_items = Vec::with_capacity(presets.len());
    for (pid, name) in presets {
        let checked = state.active_preset == Some(pid.as_str());
        let item = CheckMenuItem::new(name, true, checked, None);
        preset_items.push((item.id().clone(), pid.clone(), item.clone()));
        let _ = profiles_sub.append(&item);
    }
    let _ = menu.append(&profiles_sub);

    // Built-in Effects submenu
    let effects_sub = Submenu::new("Effects", true);
    let mut effect_items = Vec::with_capacity(EffectId::ALL.len());
    for eff in EffectId::ALL {
        let item = CheckMenuItem::new(eff.label(), true, state.active_effect == eff, None);
        effect_items.push((item.id().clone(), eff, item.clone()));
        let _ = effects_sub.append(&item);
    }
    let _ = menu.append(&effects_sub);

    // Fan Curves submenu
    let curves_sub = Submenu::new("Fan Curves", true);
    let mut curve_items = Vec::with_capacity(4);
    let tuned = state.has_tuned_curve.then_some(("tuned", "Tuned"));
    for (id, label) in [
        ("silent", "Silent"),
        ("balanced", "Balanced"),
        ("performance", "Performance"),
    ]
    .into_iter()
    .chain(tuned)
    {
        let item = CheckMenuItem::new(label, true, state.active_curve == id, None);
        curve_items.push((item.id().clone(), id.to_string(), item.clone()));
        let _ = curves_sub.append(&item);
    }
    let _ = menu.append(&curves_sub);

    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    (
        menu,
        MenuBindings {
            open_id,
            compact_id,
            lights_id,
            lights_item,
            overview_anim_id,
            overview_anim_item,
            quit_id,
            brightness_items,
            preset_items,
            effect_items,
            curve_items,
        },
    )
}

impl TrayController {
    pub fn new(presets: &[(String, String)], state: &TrayMenuState<'_>) -> Option<Self> {
        if !crate::platform::is_shell_taskbar_ready() {
            return None;
        }
        let (menu, bindings) = build_menu(presets, state);
        let rgba = brand::tray_mark_rgba(32, [0, 155, 222]);
        let icon = Icon::from_rgba(rgba, 32, 32).ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Airglow")
            .with_icon(icon)
            .build()
            .ok()?;

        Some(Self {
            tray,
            bindings,
            presets_snapshot: presets.to_vec(),
            last_tint_key: (0, 0, 0),
            last_tooltip: "Airglow".to_string(),
            last_lights_on: state.lights_on,
            last_overview_anim: state.overview_stage_animated,
            last_brightness_preset: nearest_brightness_preset(state.brightness),
            last_preset: state.active_preset.map(str::to_string),
            last_effect: state.active_effect,
            last_curve: state.active_curve.to_string(),
            last_has_tuned: state.has_tuned_curve,
            last_sync: None,
            last_icon_update: None,
            last_lights_for_icon: state.lights_on,
            last_tooltip_update: None,
            last_tooltip_cpu: None,
            last_tooltip_gpu: None,
            last_tooltip_duty: u8::MAX,
            last_tooltip_unit: u8::MAX,
        })
    }

    /// Probes Windows Shell via `Shell_NotifyIconW(NIM_MODIFY)` (`set_tooltip`) to confirm
    /// `NIM_ADD` actually registered this tray icon. Unlike `Shell_NotifyIconGetRect`
    /// (`self.tray.rect()`), `NIM_MODIFY` succeeds even when the icon sits inside Windows 10's
    /// closed `^` hidden-icons overflow flyout (`S_FALSE`) or before taskbar layout completes,
    /// returning `Err` only when Explorer rejected `NIM_MODIFY`.
    pub fn is_verified_in_shell(&self) -> bool {
        #[cfg(windows)]
        {
            self.tray.set_tooltip(Some(self.last_tooltip.as_str())).is_ok()
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    #[allow(dead_code)]
    pub fn sync_state(&mut self, presets: &[(String, String)], state: &TrayMenuState<'_>) {
        self.sync_state_borrowed(
            presets.iter().map(|(id, name)| (id.as_str(), name.as_str())),
            state,
        );
    }

    /// Zero-allocation tray menu sync accepting borrowed `(id, name)` preset pairs.
    /// Only clones strings and rebuilds the native menu when the preset list actually changes.
    pub fn sync_state_borrowed<'a, I>(&mut self, presets: I, state: &TrayMenuState<'_>)
    where
        I: IntoIterator<Item = (&'a str, &'a str)> + Clone,
    {
        let next_overview_anim = state.overview_stage_animated;
        let next_bright = nearest_brightness_preset(state.brightness);

        // A new preset list, or a Tuned curve appearing or going, needs a rebuilt menu.
        if !presets_match_borrowed(&self.presets_snapshot, presets.clone())
            || self.last_has_tuned != state.has_tuned_curve
        {
            let owned: Vec<(String, String)> = presets
                .into_iter()
                .map(|(id, name)| (id.to_string(), name.to_string()))
                .collect();
            let (menu, bindings) = build_menu(&owned, state);
            self.presets_snapshot = owned;
            self.bindings = bindings;
            self.tray.set_menu(Some(Box::new(menu)));
            self.last_lights_on = state.lights_on;
            self.last_overview_anim = next_overview_anim;
            self.last_brightness_preset = next_bright;
            self.last_preset = state.active_preset.map(str::to_string);
            self.last_effect = state.active_effect;
            self.last_curve = state.active_curve.to_string();
            self.last_has_tuned = state.has_tuned_curve;
            return;
        }

        if self.last_lights_on != state.lights_on {
            self.last_lights_on = state.lights_on;
            self.bindings.lights_item.set_checked(state.lights_on);
        }
        if self.last_overview_anim != next_overview_anim {
            self.last_overview_anim = next_overview_anim;
            self.bindings
                .overview_anim_item
                .set_checked(next_overview_anim);
        }
        if self.last_brightness_preset != next_bright {
            self.last_brightness_preset = next_bright;
            for (_, lvl, item) in &self.bindings.brightness_items {
                item.set_checked(*lvl == next_bright);
            }
        }
        if self.last_preset.as_deref() != state.active_preset {
            self.last_preset = state.active_preset.map(str::to_string);
            for (_, pid, item) in &self.bindings.preset_items {
                item.set_checked(self.last_preset.as_deref() == Some(pid.as_str()));
            }
        }
        if self.last_effect != state.active_effect {
            self.last_effect = state.active_effect;
            for (_, eff, item) in &self.bindings.effect_items {
                item.set_checked(*eff == state.active_effect);
            }
        }
        if self.last_curve != state.active_curve {
            self.last_curve = state.active_curve.to_string();
            for (_, cid, item) in &self.bindings.curve_items {
                item.set_checked(cid == state.active_curve);
            }
        }
    }

    #[allow(dead_code)]
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        self.translate_events(drain_pending_events())
    }

    pub fn translate_events(&self, raw: RawTrayEvents) -> Vec<TrayAction> {
        let mut actions = Vec::with_capacity(raw.open_clicks + raw.menu_ids.len());
        for _ in 0..raw.open_clicks {
            actions.push(TrayAction::OpenWindow);
        }
        for id in raw.menu_ids {
            if id == self.bindings.open_id {
                actions.push(TrayAction::OpenWindow);
            } else if id == self.bindings.compact_id {
                actions.push(TrayAction::ToggleCompactMode);
            } else if id == self.bindings.lights_id {
                actions.push(TrayAction::ToggleLights);
            } else if id == self.bindings.overview_anim_id {
                actions.push(TrayAction::ToggleOverviewStageAnimation);
            } else if id == self.bindings.quit_id {
                actions.push(TrayAction::Quit);
            } else if let Some((_, lvl, _)) = self
                .bindings
                .brightness_items
                .iter()
                .find(|(bid, _, _)| *bid == id)
            {
                actions.push(TrayAction::SetBrightness(*lvl));
            } else if let Some((_, pid, _)) = self
                .bindings
                .preset_items
                .iter()
                .find(|(bid, _, _)| *bid == id)
            {
                actions.push(TrayAction::ApplyPreset(pid.clone()));
            } else if let Some((_, eff, _)) = self
                .bindings
                .effect_items
                .iter()
                .find(|(bid, _, _)| *bid == id)
            {
                actions.push(TrayAction::SelectEffect(*eff));
            } else if let Some((_, cid, _)) = self
                .bindings
                .curve_items
                .iter()
                .find(|(bid, _, _)| *bid == id)
            {
                actions.push(TrayAction::SelectFanCurve(cid.clone()));
            }
        }
        actions
    }

    /// Returns `true` when at least 1 second has elapsed since the last tray status sync
    /// (or on the very first sync), allowing callers to skip formatting tooltips at 30–60 FPS.
    pub fn should_sync(&self, now: Instant) -> bool {
        self.last_sync
            .is_none_or(|t| now.saturating_duration_since(t) >= TRAY_STATUS_THROTTLE)
    }

    /// Returns `true` when tray icon/tooltip status should refresh immediately (power state
    /// changed or `should_sync(now)` is due).
    pub fn should_sync_status(&self, now: Instant, lights_on: bool) -> bool {
        lights_on != self.last_lights_for_icon || self.should_sync(now)
    }

    #[allow(dead_code)]
    pub fn update_status(&mut self, avg_rgb: [u8; 3], lights_on: bool, tooltip: &str) {
        self.update_status_at(Instant::now(), avg_rgb, lights_on, tooltip);
    }

    /// Throttled status sync that only invokes `make_tooltip` when a refresh is due
    /// (first sync, `lights_on` toggle, or >= 1 s elapsed), avoiding per-frame String formatting.
    pub fn update_status_lazy(
        &mut self,
        now: Instant,
        avg_rgb: [u8; 3],
        lights_on: bool,
        make_tooltip: impl FnOnce() -> String,
    ) {
        if !self.should_sync_status(now, lights_on) {
            return;
        }
        let tip = make_tooltip();
        self.update_status_at(now, avg_rgb, lights_on, &tip);
    }

    /// Throttled status sync with ±2°C / ±3% deadband & 5s cadence for tooltip IPC so ±1°C
    /// sensor noise doesn't trigger `Shell_NotifyIconW` every second.
    #[allow(clippy::too_many_arguments)]
    pub fn update_status_telemetry(
        &mut self,
        now: Instant,
        avg_rgb: [u8; 3],
        lights_on: bool,
        cpu_temp: Option<f32>,
        gpu_temp: Option<f32>,
        fan_duty: u8,
        unit_id: u8,
        make_tooltip: impl FnOnce() -> String,
    ) {
        if !self.should_sync_status(now, lights_on) {
            return;
        }
        let lights_changed = lights_on != self.last_lights_for_icon;
        self.update_icon_at(now, avg_rgb, lights_on);

        let temp_moved = |prev: Option<f32>, cur: Option<f32>| match (prev, cur) {
            (Some(a), Some(b)) => (a - b).abs() >= TRAY_TOOLTIP_TEMP_DEADBAND,
            (None, None) => false,
            _ => true,
        };
        let tooltip_due = self.last_tooltip_update.is_none_or(|t| {
            lights_changed
                || unit_id != self.last_tooltip_unit
                || fan_duty.abs_diff(self.last_tooltip_duty) >= TRAY_TOOLTIP_DUTY_DEADBAND
                || temp_moved(self.last_tooltip_cpu, cpu_temp)
                || temp_moved(self.last_tooltip_gpu, gpu_temp)
                || now.saturating_duration_since(t) >= TRAY_TOOLTIP_CADENCE
        });
        if tooltip_due {
            let tip = make_tooltip();
            let push_ok = if tip != self.last_tooltip {
                self.tray.set_tooltip(Some(tip.as_str())).is_ok()
            } else {
                true
            };
            if push_ok {
                self.last_tooltip = tip;
                self.last_tooltip_update = Some(now);
                self.last_tooltip_cpu = cpu_temp;
                self.last_tooltip_gpu = gpu_temp;
                self.last_tooltip_duty = fan_duty;
                self.last_tooltip_unit = unit_id;
            } else {
                // Explorer may be restarting (`TaskbarCreated`); invalidate cache so the next tick
                // re-pushes the live tooltip immediately once Explorer returns.
                self.last_tooltip.clear();
                self.last_tooltip_update = None;
            }
        }
    }

    fn update_icon_at(&mut self, now: Instant, avg_rgb: [u8; 3], lights_on: bool) {
        self.last_sync = Some(now);
        let target = if lights_on { avg_rgb } else { [80, 84, 90] };
        let key = (target[0] / 24, target[1] / 24, target[2] / 24);
        if should_regenerate_icon(
            key,
            self.last_tint_key,
            lights_on,
            self.last_lights_for_icon,
            self.last_icon_update,
            now,
        ) {
            let rgba = brand::tray_mark_rgba(32, target);
            if let Ok(icon) = Icon::from_rgba(rgba, 32, 32) {
                if self.tray.set_icon(Some(icon)).is_ok() {
                    self.last_tint_key = key;
                    self.last_icon_update = Some(now);
                    self.last_lights_for_icon = lights_on;
                } else {
                    self.last_tint_key = (u8::MAX, u8::MAX, u8::MAX);
                    self.last_icon_update = None;
                }
            }
        } else {
            self.last_lights_for_icon = lights_on;
        }
    }

    fn update_status_at(&mut self, now: Instant, avg_rgb: [u8; 3], lights_on: bool, tooltip: &str) {
        self.update_icon_at(now, avg_rgb, lights_on);
        if tooltip != self.last_tooltip {
            if self.tray.set_tooltip(Some(tooltip)).is_ok() {
                self.last_tooltip = tooltip.to_string();
                self.last_tooltip_update = Some(now);
            } else {
                self.last_tooltip.clear();
                self.last_tooltip_update = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_preset_comparison_matches_exact_order_and_length() {
        let snap = vec![
            ("a".to_string(), "Alpha".to_string()),
            ("b".to_string(), "Beta".to_string()),
        ];
        assert!(presets_match_borrowed(&snap, [("a", "Alpha"), ("b", "Beta")]));
        assert!(!presets_match_borrowed(&snap, [("a", "Alpha")]));
        assert!(!presets_match_borrowed(
            &snap,
            [("a", "Alpha"), ("b", "Beta"), ("c", "Gamma")]
        ));
        assert!(!presets_match_borrowed(&snap, [("a", "Alpha"), ("b", "Changed")]));
    }

    #[test]
    fn icon_regeneration_is_throttled_to_1hz_except_on_power_toggle() {
        let t0 = Instant::now();
        // First update always fires.
        assert!(should_regenerate_icon((1, 2, 3), (0, 0, 0), true, true, None, t0));
        // Same key never regenerates once initialized.
        assert!(!should_regenerate_icon((1, 2, 3), (1, 2, 3), true, true, Some(t0), t0 + Duration::from_secs(5)));
        // Animated tint drift inside 1s window is throttled.
        assert!(!should_regenerate_icon(
            (4, 2, 3),
            (1, 2, 3),
            true,
            true,
            Some(t0),
            t0 + Duration::from_millis(200)
        ));
        // After 1s, animated tint drift updates.
        assert!(should_regenerate_icon(
            (4, 2, 3),
            (1, 2, 3),
            true,
            true,
            Some(t0),
            t0 + Duration::from_secs(1)
        ));
        // Power toggle updates immediately even inside 1s window.
        assert!(should_regenerate_icon(
            (5, 5, 5),
            (1, 2, 3),
            false,
            true,
            Some(t0),
            t0 + Duration::from_millis(50)
        ));
    }

    #[test]
    fn drain_pending_events_empties_queued_events_immediately() {
        let _ = drain_pending_events();
        MENU_EVENTS.lock().unwrap().push(MenuEvent {
            id: MenuId::new("test-menu-item"),
        });
        let first = drain_pending_events();
        assert!(!first.is_empty());
        assert_eq!(first.menu_ids.len(), 1);
        assert_eq!(first.menu_ids[0], MenuId::new("test-menu-item"));
        let second = drain_pending_events();
        assert!(second.is_empty());
    }

    #[test]
    fn open_tray_event_only_matches_left_click_up_and_left_double_click() {
        let id = tray_icon::TrayIconId::new("airglow");
        let pos = tray_icon::dpi::PhysicalPosition::new(0.0, 0.0);
        let rect = tray_icon::Rect {
            position: pos,
            size: tray_icon::dpi::PhysicalSize::new(16, 16),
        };
        assert!(is_open_tray_event(&TrayIconEvent::Click {
            id: id.clone(),
            position: pos,
            rect,
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
        }));
        assert!(!is_open_tray_event(&TrayIconEvent::Click {
            id: id.clone(),
            position: pos,
            rect,
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Down,
        }));
        assert!(!is_open_tray_event(&TrayIconEvent::Click {
            id: id.clone(),
            position: pos,
            rect,
            button: tray_icon::MouseButton::Right,
            button_state: tray_icon::MouseButtonState::Up,
        }));
        assert!(is_open_tray_event(&TrayIconEvent::DoubleClick {
            id: id.clone(),
            position: pos,
            rect,
            button: tray_icon::MouseButton::Left,
        }));
        assert!(!is_open_tray_event(&TrayIconEvent::DoubleClick {
            id: id.clone(),
            position: pos,
            rect,
            button: tray_icon::MouseButton::Right,
        }));
        assert!(!is_open_tray_event(&TrayIconEvent::DoubleClick {
            id,
            position: pos,
            rect,
            button: tray_icon::MouseButton::Middle,
        }));
    }

    #[test]
    fn tray_open_coalesces_double_click_burst_within_window() {
        let mut last = None;
        let t0 = Instant::now();
        // First click-up opens immediately.
        assert!(should_accept_tray_open_event(&mut last, t0));
        // DoubleClick + second click-up from the same double-click are coalesced.
        assert!(!should_accept_tray_open_event(
            &mut last,
            t0 + Duration::from_millis(100)
        ));
        assert!(!should_accept_tray_open_event(
            &mut last,
            t0 + Duration::from_millis(160)
        ));
        // A fresh click after the burst window is accepted again.
        assert!(should_accept_tray_open_event(
            &mut last,
            t0 + TRAY_OPEN_COALESCE_WINDOW
        ));
    }
}
