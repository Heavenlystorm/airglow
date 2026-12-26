//! StatusNotifierItem for Linux. A desktop with no watcher must never swallow
//! Airglow's last window. All D-Bus operations run outside iced's Tokio runtime.
pub use crate::tray_types::{TrayAction, TrayMenuState};
use airglow_core::effects::EffectId;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, ToolTip};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

type Wake = Arc<dyn Fn() + Send + Sync>;
static WAKE: Mutex<Option<Wake>> = Mutex::new(None);
static QUEUE: Mutex<Vec<TrayAction>> = Mutex::new(Vec::new());

#[derive(Debug, Default, Clone)]
pub struct RawTrayEvents(Vec<TrayAction>);

impl RawTrayEvents {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub fn install_event_handlers(on_event: Wake) {
    *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_event);
}

fn enqueue(action: TrayAction) {
    {
        let mut actions = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if actions.len() < 64 || matches!(action, TrayAction::OpenWindow | TrayAction::Quit) {
            actions.push(action);
        }
    }
    if let Some(wake) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        wake();
    }
}

pub fn drain_pending_events() -> RawTrayEvents {
    RawTrayEvents(std::mem::take(
        &mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()),
    ))
}

#[derive(Clone, PartialEq)]
struct Menu {
    presets: Vec<(String, String)>,
    preset: Option<String>,
    lights_on: bool,
    brightness: u8,
    effect: EffectId,
    curve: String,
    tuned: bool,
    animated: bool,
}

impl Menu {
    fn new(presets: Vec<(String, String)>, state: &TrayMenuState<'_>) -> Self {
        Self {
            presets,
            preset: state.active_preset.map(str::to_owned),
            lights_on: state.lights_on,
            brightness: state.brightness,
            effect: state.active_effect,
            curve: state.active_curve.to_owned(),
            tuned: state.has_tuned_curve,
            animated: state.overview_stage_animated,
        }
    }
    fn matches(&self, state: &TrayMenuState<'_>) -> bool {
        self.preset.as_deref() == state.active_preset
            && self.lights_on == state.lights_on
            && self.brightness == state.brightness
            && self.effect == state.active_effect
            && self.curve == state.active_curve
            && self.tuned == state.has_tuned_curve
            && self.animated == state.overview_stage_animated
    }
}

struct Indicator {
    menu: Menu,
    tooltip: String,
    online: Arc<AtomicBool>,
}

type Item = MenuItem<Indicator>;

fn action(label: &str, action: TrayAction) -> Item {
    StandardItem {
        label: label.to_owned(),
        activate: Box::new(move |_| enqueue(action.clone())),
        ..Default::default()
    }
    .into()
}

fn choice(label: &str, checked: bool, action: TrayAction) -> Item {
    CheckmarkItem {
        label: label.replace('_', "__"),
        checked,
        activate: Box::new(move |_| enqueue(action.clone())),
        ..Default::default()
    }
    .into()
}

fn submenu(label: &str, items: Vec<Item>) -> Item {
    SubMenu {
        label: label.to_owned(),
        submenu: items,
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "airglow".into()
    }
    fn title(&self) -> String {
        "Airglow".into()
    }
    fn icon_name(&self) -> String {
        "io.github.Heavenlystorm.Airglow".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = crate::brand::app_icon_rgba(32);
        for px in data.as_chunks_mut::<4>().0 {
            px.rotate_right(1);
        }
        vec![ksni::Icon {
            width: 32,
            height: 32,
            data,
        }]
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            icon_name: self.icon_name(),
            icon_pixmap: Vec::new(),
            title: "Airglow".into(),
            description: self.tooltip.clone(),
        }
    }
    fn activate(&mut self, _: i32, _: i32) {
        enqueue(TrayAction::OpenWindow);
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        // The panel disappeared. Restore access to the controls immediately.
        self.online.store(false, Ordering::Release);
        enqueue(TrayAction::OpenWindow);
        false
    }
    fn menu(&self) -> Vec<Item> {
        let state = &self.menu;
        let mut items = vec![
            action("Open Airglow", TrayAction::OpenWindow),
            action("Compact view", TrayAction::ToggleCompactMode),
            Item::Separator,
            choice("Lights", state.lights_on, TrayAction::ToggleLights),
            choice(
                "Animate Overview",
                state.animated,
                TrayAction::ToggleOverviewStageAnimation,
            ),
            submenu(
                "Brightness",
                [100, 75, 50, 25, 10]
                    .into_iter()
                    .map(|n| {
                        choice(
                            &format!("{n}%"),
                            n == state.brightness,
                            TrayAction::SetBrightness(n),
                        )
                    })
                    .collect(),
            ),
        ];
        if !state.presets.is_empty() {
            items.push(submenu(
                "Profiles",
                state
                    .presets
                    .iter()
                    .map(|(id, name)| {
                        choice(
                            name,
                            state.preset.as_ref() == Some(id),
                            TrayAction::ApplyPreset(id.clone()),
                        )
                    })
                    .collect(),
            ));
        }
        items.push(submenu(
            "Effects",
            EffectId::ALL
                .into_iter()
                .map(|effect| {
                    choice(
                        effect.label(),
                        state.effect == effect,
                        TrayAction::SelectEffect(effect),
                    )
                })
                .collect(),
        ));
        let mut curves = vec![
            ("Silent", "silent"),
            ("Balanced", "balanced"),
            ("Performance", "performance"),
        ];
        if state.tuned {
            curves.push(("Tuned", airglow_core::engine::TUNED_CURVE));
        }
        items.push(submenu(
            "Fan curve",
            curves
                .into_iter()
                .map(|(label, id)| {
                    choice(
                        label,
                        state.curve == id,
                        TrayAction::SelectFanCurve(id.into()),
                    )
                })
                .collect(),
        ));
        items.push(Item::Separator);
        items.push(action("Quit Airglow", TrayAction::Quit));
        items
    }
}

enum Update {
    State(Menu),
    Tooltip(String),
}

pub struct TrayController {
    online: Arc<AtomicBool>,
    updates: mpsc::SyncSender<Update>,
    menu: Menu,
    last_tooltip: Option<Instant>,
}

impl TrayController {
    pub fn new(presets: &[(String, String)], state: &TrayMenuState<'_>) -> Option<Self> {
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        let menu = Menu::new(presets.to_vec(), state);
        let online = Arc::new(AtomicBool::new(true));
        let indicator = Indicator {
            menu: menu.clone(),
            online: online.clone(),
            tooltip: String::new(),
        };
        let (ready, rx) = mpsc::sync_channel(1);
        let (updates, incoming) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("airglow-tray".into())
            .spawn(move || {
                // ksni returns an error if no StatusNotifierWatcher accepted the icon.
                let Ok(handle) = indicator.spawn() else {
                    return;
                };
                if ready.send(()).is_ok() {
                    while let Ok(update) = incoming.recv() {
                        if handle
                            .update(|tray| match update {
                                Update::Tooltip(text) => tray.tooltip = text,
                                Update::State(state) => tray.menu = state,
                            })
                            .is_none()
                        {
                            break;
                        }
                    }
                }
                handle.shutdown().wait();
            })
            .ok()?;
        rx.recv_timeout(Duration::from_millis(850)).ok()?;
        Some(Self {
            online,
            updates,
            menu,
            last_tooltip: None,
        })
    }

    pub fn is_verified_in_shell(&self) -> bool {
        self.online.load(Ordering::Acquire)
    }

    pub fn translate_events(&self, raw: RawTrayEvents) -> Vec<TrayAction> {
        raw.0
    }

    pub fn sync_state_borrowed<'a, I>(&mut self, presets: I, state: &TrayMenuState<'_>)
    where
        I: ExactSizeIterator<Item = (&'a str, &'a str)> + Clone,
    {
        if self.menu.matches(state)
            && presets.len() == self.menu.presets.len()
            && presets
                .clone()
                .zip(&self.menu.presets)
                .all(|((id, name), (old_id, old_name))| id == old_id && name == old_name)
        {
            return;
        }
        let menu = Menu::new(
            presets
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .collect(),
            state,
        );
        if self.updates.try_send(Update::State(menu.clone())).is_ok() {
            self.menu = menu;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_status_telemetry(
        &mut self,
        now: Instant,
        _rgb: [u8; 3],
        _on: bool,
        _cpu: Option<f32>,
        _gpu: Option<f32>,
        _duty: u8,
        _unit: u8,
        tooltip: impl FnOnce() -> String,
    ) {
        if self
            .last_tooltip
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(5))
        {
            return;
        }
        match self.updates.try_send(Update::Tooltip(tooltip())) {
            Ok(()) => self.last_tooltip = Some(now),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                if self.online.swap(false, Ordering::AcqRel) {
                    enqueue(TrayAction::OpenWindow);
                }
            }
            Err(mpsc::TrySendError::Full(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray;
    #[test]
    fn app_icon_is_valid_and_profiles_are_optional() {
        let state = TrayMenuState::default();
        let mut indicator = Indicator {
            menu: Menu::new(vec![], &state),
            tooltip: String::new(),
            online: Arc::new(AtomicBool::new(true)),
        };
        assert_eq!(indicator.icon_pixmap()[0].data.len(), 32 * 32 * 4);
        let n = indicator.menu().len();
        indicator
            .menu
            .presets
            .push(("a".into(), "Night_mode".into()));
        assert_eq!(indicator.menu().len(), n + 1);
    }
}
