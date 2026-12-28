//! Overlays: the command palette (`Ctrl+K`), the keyboard shortcuts sheet (`?` / `Ctrl+/`),
//! the Overview control center drawer and the floating toast.
//!
//! In Aurora (glass) the palette, the shortcuts sheet and the toast are floating frosted
//! sheets: a near-opaque tinted base that carries the shadow, under a light haze that catches
//! the top edge. Keys render as quiet Geist Mono caps; colour is kept for the things that are
//! colours (profiles, effects, designs, accents).
//!
//! Motion: sheet rows cascade in as a sheet rises, the palette's selection plate glides from
//! row to row, and the toast's dot pops as it lands. The small motion widgets the shell and
//! the lighting views share ([`shift`], [`glide`], [`flare_pulse`]) live here too.

use std::borrow::Cow;
use std::f32::consts::PI;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Instant;

use airglow_core::config::{ACCENT_SWATCHES, DesignId, RigStyle, UI_SCALE_PRESETS};
use airglow_core::effects::{EffectId, HARMONIES};
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self as adv_widget, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay, renderer};
use iced::border::Radius;
use iced::font::Weight;
use iced::gradient::Linear;
use iced::mouse;
use iced::widget::{Space, button, column, container, mouse_area, row, text, text_input};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians,
    Rectangle, Shadow, Size, Theme, Transformation, Vector,
};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::motion::{self, MotionLevel};
use crate::theme::{self, DesignTokens};
use crate::views::{color_dot, pill_toggle, preset_dot_color, status_dot, truncate_str};
use crate::{AirglowApp, Message, Tab};

// ---------------------------------------------------------------------------
// Motion helpers shared by the shell, the palette and the lighting views
// ---------------------------------------------------------------------------

/// Content drawn moved by `offset` and scaled by `scale` about its centre, in place: same
/// layer and clip as before, with layout and the widget tree untouched (the wrapper is
/// transparent to both, so adding or settling it never resets widget state). Identity draws
/// straight through, so a settled wrapper renders exactly like its content.
pub(crate) struct Shift<'a, Message> {
    content: Element<'a, Message>,
    offset: Vector,
    scale: f32,
}

/// Wraps `content` in a [`Shift`] (short-circuiting to zero heap allocations when settled,
/// since `Shift` is transparent to widget tree tags, states, and children).
pub(crate) fn shift<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    offset: Vector,
    scale: f32,
) -> Element<'a, Message> {
    if offset == Vector::ZERO && (scale - 1.0).abs() < 1e-4 {
        return content.into();
    }
    Element::new(Shift {
        content: content.into(),
        offset,
        scale: scale.max(0.01),
    })
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Shift<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn adv_widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if self.offset == Vector::ZERO && (self.scale - 1.0).abs() < 1e-4 {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
            return;
        }
        let b = layout.bounds();
        let (cx, cy) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        let tf = Transformation::translate(cx + self.offset.x, cy + self.offset.y)
            * Transformation::scale(self.scale)
            * Transformation::translate(-cx, -cy);
        let inverse = tf.inverse();
        renderer.with_transformation(tf, |renderer| {
            self.content.as_widget().draw(
                tree,
                renderer,
                theme,
                style,
                layout,
                cursor * inverse,
                &(*viewport * inverse),
            );
        });
    }
}

/// Transparent wrapper around a `text_input` that tracks pointer/touch presses and inner
/// keyboard `Focusable` focus transitions (e.g. `Tab` / `Shift+Tab` / `Escape`) without
/// altering layout, keeping global shortcuts out of the way whenever a text field is focused.
pub(crate) struct WatchTextInput<'a> {
    content: Element<'a, Message>,
}

#[derive(Default)]
struct WatchTextInputState {
    was_focused: bool,
}

#[derive(Default)]
struct ProbeInnerFocused {
    focused: bool,
}

impl adv_widget::Operation for ProbeInnerFocused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn adv_widget::Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&adv_widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn adv_widget::operation::Focusable,
    ) {
        if state.is_focused() {
            self.focused = true;
        }
    }
}

pub(crate) fn watch_text_input<'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(WatchTextInput {
        content: content.into(),
    })
}

impl Widget<Message, Theme, iced::Renderer> for WatchTextInput<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<WatchTextInputState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(WatchTextInputState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn adv_widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let pointer_hit = match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                cursor.is_over(bounds)
            }
            iced::Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => {
                bounds.contains(*position)
            }
            _ => false,
        };
        if pointer_hit {
            shell.publish(Message::TextInputClicked);
        }

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        // Query inner Focusable state so Tab-focusing (or programmatic/Escape focus changes)
        // syncs `text_input_focused` immediately without poisoning `text_input_click_guard`.
        if matches!(
            event,
            iced::Event::Keyboard(_)
                | iced::Event::Mouse(mouse::Event::ButtonPressed(_))
                | iced::Event::Touch(iced::touch::Event::FingerPressed { .. })
                | iced::Event::Window(iced::window::Event::RedrawRequested(_))
        ) {
            let mut probe = ProbeInnerFocused::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut probe,
            );
            let state = tree.state.downcast_mut::<WatchTextInputState>();
            if probe.focused != state.was_focused {
                state.was_focused = probe.focused;
                if probe.focused && !pointer_hit {
                    shell.publish(Message::TextInputKeyboardFocused);
                } else if !probe.focused {
                    shell.publish(Message::TextInputFocusRecheck);
                }
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

/// Under-layer that slides its content (laid out at the top) down to `target`, easing from
/// wherever it was last drawn. It keeps its own clock and asks for frames only while it moves,
/// so it also follows changes the motion engine never hears about (arrowing through the
/// palette). A fresh widget tree places the content without travel.
pub(crate) struct Glide<'a, Message> {
    content: Element<'a, Message>,
    target: f32,
    secs: f32,
    overshoot: bool,
}

/// Wraps `content` in a [`Glide`] (`secs` 0 places it without travel).
pub(crate) fn glide<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    target: f32,
    secs: f32,
    overshoot: bool,
) -> Element<'a, Message> {
    Element::new(Glide {
        content: content.into(),
        target,
        secs,
        overshoot,
    })
}

#[derive(Debug, Clone, Copy)]
struct GlideState {
    from: f32,
    to: f32,
    since: Option<Instant>,
}

impl GlideState {
    fn at(&self, now: Instant, secs: f32, overshoot: bool) -> f32 {
        let Some(t0) = self.since else {
            return self.to;
        };
        if secs <= 0.0 {
            return self.to;
        }
        let p = (now.saturating_duration_since(t0).as_secs_f32() / secs).clamp(0.0, 1.0);
        let e = if overshoot {
            motion::ease_out_back(p)
        } else {
            motion::ease_out(p)
        };
        self.from + (self.to - self.from) * e
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Glide<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<GlideState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(GlideState {
            from: f32::NAN,
            to: f32::NAN,
            since: None,
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let size = limits.resolve(Length::Fill, Length::Fill, child.size());
        layout::Node::with_children(size, vec![child])
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let now = Instant::now();
        let st = tree.state.downcast_mut::<GlideState>();
        if st.to.is_nan() || self.secs <= 0.0 {
            *st = GlideState {
                from: self.target,
                to: self.target,
                since: None,
            };
        } else if (st.to - self.target).abs() > 0.01 {
            let current = st.at(now, self.secs, self.overshoot);
            *st = GlideState {
                from: current,
                to: self.target,
                since: Some(now),
            };
        }
        if let Some(t0) = st.since {
            if now.saturating_duration_since(t0).as_secs_f32() < self.secs {
                shell.request_redraw();
            } else {
                st.since = None;
            }
        }
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let st = tree.state.downcast_ref::<GlideState>();
        // Until `update` has seen a new target, keep drawing where the plate already is.
        let y = if st.to.is_nan() {
            self.target
        } else {
            st.at(Instant::now(), self.secs, self.overshoot)
        };
        let Some(child) = layout.children().next() else {
            return;
        };
        renderer.with_translation(Vector::new(0.0, y), |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child,
                cursor,
                viewport,
            );
        });
    }
}

/// `base` with a decoration drawn beneath it in the same render layer (unlike a `Stack`, which
/// clips every upper layer and would trim glows that spill past `base`). `base` sets the size
/// and takes all input; the decoration is laid out over the same area and only sees events so
/// it can ask for frames.
pub(crate) struct Underlay<'a, Message> {
    /// `[decoration, base]`, in drawing order.
    children: [Element<'a, Message>; 2],
}

/// Wraps `base` in an [`Underlay`] with `under` beneath it.
pub(crate) fn underlay<'a, Message: 'a>(
    base: impl Into<Element<'a, Message>>,
    under: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Underlay {
        children: [under.into(), base.into()],
    })
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Underlay<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.children[1].as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.children[1].as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let [under, base] = &mut self.children;
        let (under_tree, base_tree) = tree.children.split_at_mut(1);
        let base_node = base
            .as_widget_mut()
            .layout(&mut base_tree[0], renderer, limits);
        let size = base_node.size();
        let under_node = under.as_widget_mut().layout(
            &mut under_tree[0],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        layout::Node::with_children(size, vec![under_node, base_node])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn adv_widget::Operation,
    ) {
        if let Some(base_layout) = layout.children().nth(1) {
            self.children[1].as_widget_mut().operate(
                &mut tree.children[1],
                base_layout,
                renderer,
                operation,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let mut layouts = layout.children();
        let (Some(under_layout), Some(base_layout)) = (layouts.next(), layouts.next()) else {
            return;
        };
        let [under, base] = &mut self.children;
        let (under_tree, base_tree) = tree.children.split_at_mut(1);
        base.as_widget_mut().update(
            &mut base_tree[0],
            event,
            base_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        under.as_widget_mut().update(
            &mut under_tree[0],
            event,
            under_layout,
            mouse::Cursor::Unavailable,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        layout.children().nth(1).map_or(mouse::Interaction::None, |base_layout| {
            self.children[1].as_widget().mouse_interaction(
                &tree.children[1],
                base_layout,
                cursor,
                viewport,
                renderer,
            )
        })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let base_layout = layout.children().nth(1)?;
        let [_, base] = &mut self.children;
        base.as_widget_mut().overlay(
            &mut tree.children[1],
            base_layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut layouts = layout.children();
        let (Some(under_layout), Some(base_layout)) = (layouts.next(), layouts.next()) else {
            return;
        };
        self.children[0].as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            under_layout,
            mouse::Cursor::Unavailable,
            viewport,
        );
        self.children[1].as_widget().draw(
            &tree.children[1],
            renderer,
            theme,
            style,
            base_layout,
            cursor,
            viewport,
        );
    }
}

/// Linear 0 → 1 time of the latest floating layer's entrance (the engine hands it out eased).
fn overlay_time(app: &AirglowApp) -> f32 {
    let eased = app.motion.overlay().clamp(0.0, 1.0);
    1.0 - (1.0 - eased).cbrt()
}

/// Linear landing time of the toast on its own clock.
fn toast_time(app: &AirglowApp) -> f32 {
    let eased = app.motion.toast().clamp(0.0, 1.0);
    1.0 - (1.0 - eased).cbrt()
}

/// Drop (px) of the `index`-th of `count` sheet rows while a floating layer enters: rows
/// follow one another up into place within the sheet's own entrance, so the cascade lands
/// with the sheet. Full motion only; 0 once settled.
pub(crate) fn cascade(app: &AirglowApp, index: usize, count: usize, lift: f32) -> f32 {
    if app.motion.level != MotionLevel::Full {
        return 0.0;
    }
    let t = overlay_time(app);
    if t >= 1.0 {
        return 0.0;
    }
    const SPAN: f32 = 0.5;
    let step = if count > 1 {
        (1.0 - SPAN) / (count - 1) as f32
    } else {
        0.0
    };
    let local = ((t - index.min(count.saturating_sub(1)) as f32 * step) / SPAN).clamp(0.0, 1.0);
    (1.0 - motion::ease_out(local)) * lift
}

/// The lighting flare split into two envelopes: a quick `pop` (0 → 1 → 0 within the first
/// 0.4 s, Full motion only) and a `glow` that swells at once and fades over the flare's 1.4 s
/// (softer on Reduced). Both are 0 when nothing changed or motion is off.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FlarePulse {
    pub pop: f32,
    pub glow: f32,
}

pub(crate) fn flare_pulse(app: &AirglowApp) -> FlarePulse {
    let level = app.motion.flare_level();
    if level <= 0.0 {
        return FlarePulse::default();
    }
    // The engine eases the flare as (1 - t)²; recover linear time.
    let t = (1.0 - level.sqrt()).clamp(0.0, 1.0);
    let glow = if t < 0.08 {
        motion::ease_out(t / 0.08)
    } else {
        (1.0 - (t - 0.08) / 0.92).powi(2)
    };
    match app.motion.level {
        MotionLevel::Full => FlarePulse {
            pop: (PI * (t / 0.28).min(1.0)).sin().max(0.0),
            glow,
        },
        MotionLevel::Reduced => FlarePulse {
            pop: 0.0,
            glow: glow * 0.6,
        },
        MotionLevel::Off => FlarePulse::default(),
    }
}

/// The face (fill, edge, shadow) of a button style as a container style, for plates that
/// travel under rows whose own fill is held back while they move.
pub(crate) fn button_face(s: button::Style) -> container::Style {
    container::Style {
        background: s.background,
        border: s.border,
        shadow: s.shadow,
        snap: s.snap,
        ..Default::default()
    }
}

/// Linear mix of two colours (`t` clamped to 0..1; the ends return `a` and `b` exactly, so
/// settled states match the unanimated styles bit for bit).
pub(crate) fn mix(a: Color, b: Color, t: f32) -> Color {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

pub const PALETTE_INPUT_ID: &str = "airglow_command_palette_input";

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub title: Cow<'static, str>,
    pub subtitle: Cow<'static, str>,
    pub category: &'static str,
    pub icon: UiIcon,
    pub swatch: Option<[u8; 3]>,
    pub message: Message,
}

const MAX_PALETTE_RESULTS: usize = 16;

fn tab_ui_icon(tab: Tab) -> UiIcon {
    match tab {
        Tab::Overview => UiIcon::Overview,
        Tab::Lighting => UiIcon::Lighting,
        Tab::Studio => UiIcon::Studio,
        Tab::Fans => UiIcon::Fans,
        Tab::Automations => UiIcon::Automations,
        Tab::Devices => UiIcon::Devices,
        Tab::Settings => UiIcon::Settings,
    }
}

#[inline]
fn ascii_starts_with_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

#[inline]
pub(crate) fn ascii_find_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let nb = needle.as_bytes();
    let n = nb.len();
    if n == 0 {
        return Some(0);
    }
    let hb = haystack.as_bytes();
    if n > hb.len() {
        return None;
    }
    let first = nb[0];
    let first_lo = first.to_ascii_lowercase();
    let is_alpha = first_lo.is_ascii_alphabetic();
    let end = hb.len() - n;
    let rest = &nb[1..];
    let mut i = 0;
    while i <= end {
        let b = hb[i];
        let hit = if is_alpha {
            (b | 0x20) == first_lo
        } else {
            b == first
        };
        if hit && (rest.is_empty() || hb[i + 1..i + n].eq_ignore_ascii_case(rest)) {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn ascii_contains_ignore_case(haystack: &str, needle: &str) -> bool {
    ascii_find_ignore_case(haystack, needle).is_some()
}

#[inline]
fn has_word_start_match_from(haystack: &str, needle: &str, first_idx: usize) -> bool {
    let mut pos = first_idx;
    loop {
        if pos == 0 {
            return true;
        }
        if let Some(prev_ch) = haystack[..pos].chars().next_back()
            && !prev_ch.is_alphanumeric()
        {
            return true;
        }
        let next_start = pos
            + haystack[pos..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
        if next_start >= haystack.len() {
            return false;
        }
        match ascii_find_ignore_case(&haystack[next_start..], needle) {
            Some(rel) => pos = next_start + rel,
            None => return false,
        }
    }
}

fn token_score(token: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    if let Some(idx) = ascii_find_ignore_case(title, token) {
        if idx == 0 {
            if title.len() == token.len() {
                return Some(1000);
            }
            return Some(860 - title.len() as i32);
        }
        if has_word_start_match_from(title, token, idx) {
            return Some(760 - title.len() as i32);
        }
        return Some(640 - idx as i32 * 3);
    }
    if ascii_starts_with_ignore_case(category, token) {
        return Some(520);
    }
    if let Some(idx) = ascii_find_ignore_case(subtitle, token) {
        if has_word_start_match_from(subtitle, token, idx) {
            return Some(440);
        }
        return Some(340 - (idx as i32).min(80));
    }
    None
}

#[inline]
const fn ascii_char_mask(s: &str) -> u64 {
    let bytes = s.as_bytes();
    let mut mask = 0u64;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let lo = b | 0x20;
        if lo >= b'a' && lo <= b'z' {
            mask |= 1u64 << (lo - b'a');
        } else if b >= b'0' && b <= b'9' {
            mask |= 1u64 << (26 + (b - b'0'));
        }
        i += 1;
    }
    mask
}

/// 64-bit ASCII intra-token bigram bloom filter (case-insensitive): every consecutive pair of
/// non-whitespace bytes inside any query token must also appear inside title/category/subtitle.
/// Rejects ~95%+ of non-matching palette entries in 2 CPU instructions (`(entry & q) != q`).
#[inline]
const fn ascii_bigram_mask(s: &str) -> u64 {
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return 0;
    }
    let mut mask = 0u64;
    let mut i = 0;
    while i + 1 < bytes.len() {
        let a = bytes[i];
        let b = bytes[i + 1];
        if !a.is_ascii_whitespace() && !b.is_ascii_whitespace() {
            let la = if a >= b'A' && a <= b'Z' { a | 0x20 } else { a };
            let lb = if b >= b'A' && b <= b'Z' { b | 0x20 } else { b };
            let h = ((la as u32).wrapping_mul(31).wrapping_add(lb as u32)) & 63;
            mask |= 1u64 << h;
        }
        i += 1;
    }
    mask
}

/// Fixed-capacity stack string buffer for dynamic palette formatting without heap allocation.
struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    #[inline]
    fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: only valid UTF-8 strings are pushed via `fmt::Write::write_str`.
        unsafe { std::str::from_utf8_unchecked(&self.buf[..self.len]) }
    }
}

impl<const N: usize> std::fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let rem = N - self.len;
        let bytes = s.as_bytes();
        if bytes.len() <= rem {
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        } else {
            // Truncate cleanly at a UTF-8 char boundary.
            let mut take = rem;
            while take > 0 && !s.is_char_boundary(take) {
                take -= 1;
            }
            self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
        }
        Ok(())
    }
}

struct PreparedQuery<'a> {
    q: &'a str,
    mask: u64,
    bigram_mask: u64,
    single_token: bool,
}

impl<'a> PreparedQuery<'a> {
    #[inline]
    fn new(raw: &'a str) -> Self {
        let q = raw.trim();
        let single_token = !q.as_bytes().iter().any(u8::is_ascii_whitespace);
        let mask = ascii_char_mask(q);
        let bigram_mask = ascii_bigram_mask(q);
        Self {
            q,
            mask,
            bigram_mask,
            single_token,
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

#[inline]
fn palette_match_score_prepared(
    pq: &PreparedQuery<'_>,
    title: &str,
    category: &str,
    subtitle: &str,
) -> Option<i32> {
    let q = pq.q;
    if q.is_empty() {
        return Some(100);
    }

    if pq.single_token {
        if let Some(idx) = ascii_find_ignore_case(title, q) {
            let base = if idx == 0 {
                if title.len() == q.len() {
                    1000
                } else {
                    860 - title.len() as i32
                }
            } else if has_word_start_match_from(title, q, idx) {
                760 - title.len() as i32
            } else {
                640 - idx as i32 * 3
            };
            return Some(260 + base);
        }
        if ascii_starts_with_ignore_case(category, q) {
            let bonus = if ascii_contains_ignore_case(subtitle, q) {
                100
            } else {
                0
            };
            return Some(520 + bonus);
        }
        if let Some(idx) = ascii_find_ignore_case(subtitle, q) {
            let base = if has_word_start_match_from(subtitle, q, idx) {
                440
            } else {
                340 - (idx as i32).min(80)
            };
            return Some(100 + base);
        }
        return None;
    }

    let phrase_bonus = if ascii_contains_ignore_case(title, q) {
        260
    } else if ascii_contains_ignore_case(subtitle, q) {
        100
    } else {
        0
    };

    let mut total = phrase_bonus;
    let mut matched_any = false;
    for tok in q.split_whitespace() {
        matched_any = true;
        let sc = token_score(tok, title, category, subtitle)?;
        total += sc;
    }
    if matched_any { Some(total) } else { Some(100) }
}

#[cfg(test)]
fn palette_match_score(query: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    let pq = PreparedQuery::new(query);
    palette_match_score_prepared(&pq, title, category, subtitle)
}

#[derive(Clone, Copy)]
enum StaticPaletteAction {
    UiScale(u16),
    SleepTimer(u16),
    RescanHardware,
    SelectTab(Tab),
    JumpSettings(crate::SettingsSection),
    SelectEffect(EffectId),
    ApplyHarmony(usize),
    SelectFanCurve(&'static str),
    SetDesign(DesignId),
    SetAccent(Option<[u8; 3]>),
}

struct StaticCatalogEntry {
    title: Box<str>,
    subtitle: Box<str>,
    category: &'static str,
    icon: UiIcon,
    swatch: Option<[u8; 3]>,
    action: StaticPaletteAction,
    all_mask: u64,
    all_bigrams: u64,
}

struct StaticPaletteCatalog {
    updates_subtitle: Box<str>,
    updates_mask: u64,
    updates_bigrams: u64,
    ui_scales: Box<[StaticCatalogEntry]>,
    sleep_and_nav: Box<[StaticCatalogEntry]>,
    effects_to_accents: Box<[StaticCatalogEntry]>,
}

fn static_palette_catalog() -> &'static StaticPaletteCatalog {
    static CATALOG: OnceLock<StaticPaletteCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mk = |title: String,
                  subtitle: String,
                  category: &'static str,
                  icon: UiIcon,
                  swatch: Option<[u8; 3]>,
                  action: StaticPaletteAction| {
            let all_mask =
                ascii_char_mask(&title) | ascii_char_mask(category) | ascii_char_mask(&subtitle);
            let all_bigrams = ascii_bigram_mask(&title)
                | ascii_bigram_mask(category)
                | ascii_bigram_mask(&subtitle);
            StaticCatalogEntry {
                title: title.into_boxed_str(),
                subtitle: subtitle.into_boxed_str(),
                category,
                icon,
                swatch,
                action,
                all_mask,
                all_bigrams,
            }
        };

        let updates_subtitle = format!(
            "Check GitHub releases for newer Airglow builds (v{})",
            airglow_core::updates::current_version()
        )
        .into_boxed_str();
        let updates_mask = ascii_char_mask("Check for updates")
            | ascii_char_mask("Updates")
            | ascii_char_mask(&updates_subtitle);
        let updates_bigrams = ascii_bigram_mask("Check for updates")
            | ascii_bigram_mask("Updates")
            | ascii_bigram_mask(&updates_subtitle);

        let mut ui_scales = Vec::with_capacity(UI_SCALE_PRESETS.len());
        for &(pct, raw_lbl) in UI_SCALE_PRESETS {
            let (title, sub) = if pct == 0 {
                (
                    "UI scale: auto (HiDPI), Ctrl+0".to_string(),
                    "Automatic 1.25× on 1440p and 1.50× on 4K displays".to_string(),
                )
            } else {
                (
                    format!("UI scale: {raw_lbl} zoom"),
                    "Set manual crisp vector UI scale factor (Ctrl + / Ctrl -)".to_string(),
                )
            };
            ui_scales.push(mk(
                title,
                sub,
                "Scale",
                UiIcon::Expand,
                None,
                StaticPaletteAction::UiScale(pct),
            ));
        }

        let mut sleep_and_nav = Vec::with_capacity(3 + 1 + Tab::ALL.len() + crate::SettingsSection::ALL.len());
        for mins in [15u16, 30, 60] {
            sleep_and_nav.push(mk(
                format!("Sleep timer: {mins} min"),
                "Smoothly dim over the final 2 minutes, then turn lights off".to_string(),
                "Sleep",
                UiIcon::Power,
                Some([209, 185, 240]),
                StaticPaletteAction::SleepTimer(mins),
            ));
        }
        if !crate::launch_flags().preview {
            sleep_and_nav.push(mk(
                "Rescan hardware".to_string(),
                "Check USB controllers, OpenRGB lights and fan speeds".to_string(),
                "Devices",
                UiIcon::Refresh,
                Some([165, 222, 206]),
                StaticPaletteAction::RescanHardware,
            ));
        }

        for (idx, &tab) in Tab::ALL.iter().enumerate() {
            sleep_and_nav.push(mk(
                format!("Go to {}", tab.label()),
                format!("Switch workspace view (shortcut {})", idx + 1),
                "Tab",
                tab_ui_icon(tab),
                None,
                StaticPaletteAction::SelectTab(tab),
            ));
        }
        for sec in crate::SettingsSection::ALL {
            sleep_and_nav.push(mk(
                format!("Settings: {}", sec.label()),
                sec.subtitle().to_string(),
                "Settings",
                UiIcon::Settings,
                None,
                StaticPaletteAction::JumpSettings(sec),
            ));
        }

        let mut effects_to_accents = Vec::with_capacity(
            EffectId::ALL.len() + HARMONIES.len() + 3 + DesignId::ALL.len() + ACCENT_SWATCHES.len() + 1,
        );
        for eff in EffectId::ALL {
            effects_to_accents.push(mk(
                format!("Effect: {}", eff.label()),
                eff.description().to_string(),
                "Effect",
                UiIcon::Lighting,
                None,
                StaticPaletteAction::SelectEffect(eff),
            ));
        }
        for (idx, h) in HARMONIES.iter().enumerate() {
            effects_to_accents.push(mk(
                format!("Palette: {}", h.name),
                "Apply 3-colour lighting harmony".to_string(),
                "Harmony",
                UiIcon::Sparkle,
                Some(h.colors[0]),
                StaticPaletteAction::ApplyHarmony(idx),
            ));
        }
        for (id, label, desc) in [
            ("silent", "Silent", "Whisper-quiet acoustic curve"),
            ("balanced", "Balanced", "Everyday quiet-to-cool ramp"),
            ("performance", "Performance", "Aggressive thermal headroom"),
        ] {
            effects_to_accents.push(mk(
                format!("Fan curve: {label}"),
                desc.to_string(),
                "Fans",
                UiIcon::Fans,
                Some([165, 222, 206]),
                StaticPaletteAction::SelectFanCurve(id),
            ));
        }
        for d in DesignId::ALL {
            effects_to_accents.push(mk(
                format!("Design: {}", d.label()),
                d.tagline().to_string(),
                "Design",
                UiIcon::Customize,
                Some(theme::hex_to_rgb_arr(d.palette().brass)),
                StaticPaletteAction::SetDesign(d),
            ));
        }
        for &(name, rgb) in ACCENT_SWATCHES {
            effects_to_accents.push(mk(
                format!("Accent: {name}"),
                "Live accent colour override across all themes".to_string(),
                "Accent",
                UiIcon::Sparkle,
                Some(rgb),
                StaticPaletteAction::SetAccent(Some(rgb)),
            ));
        }
        effects_to_accents.push(mk(
            "Accent: design default".to_string(),
            "Reset accent colour override".to_string(),
            "Accent",
            UiIcon::Reset,
            None,
            StaticPaletteAction::SetAccent(None),
        ));

        StaticPaletteCatalog {
            updates_subtitle,
            updates_mask,
            updates_bigrams,
            ui_scales: ui_scales.into_boxed_slice(),
            sleep_and_nav: sleep_and_nav.into_boxed_slice(),
            effects_to_accents: effects_to_accents.into_boxed_slice(),
        }
    })
}

/// Top-K insertion container preserving exact descending score & stable tie-breaking order
/// inside a single `Vec<PaletteItem>` allocation (zero intermediate `(i32, PaletteItem)` Vec).
struct TopKPalette {
    items: Vec<PaletteItem>,
    scores: [i32; MAX_PALETTE_RESULTS],
}

impl TopKPalette {
    #[inline]
    fn new(cap: usize) -> Self {
        Self {
            items: Vec::with_capacity(cap),
            scores: [i32::MIN; MAX_PALETTE_RESULTS],
        }
    }

    #[inline]
    fn is_full(&self) -> bool {
        self.items.len() >= MAX_PALETTE_RESULTS
    }

    #[inline]
    fn insert(&mut self, score: i32, make_item: impl FnOnce() -> PaletteItem) {
        let len = self.items.len();
        if len >= MAX_PALETTE_RESULTS && score <= self.scores[MAX_PALETTE_RESULTS - 1] {
            return;
        }
        let mut pos = len;
        while pos > 0 && score > self.scores[pos - 1] {
            pos -= 1;
        }
        if len < MAX_PALETTE_RESULTS {
            if pos < len {
                self.scores.copy_within(pos..len, pos + 1);
            }
            self.scores[pos] = score;
            self.items.insert(pos, make_item());
        } else {
            self.scores.copy_within(pos..MAX_PALETTE_RESULTS - 1, pos + 1);
            self.scores[pos] = score;
            self.items.pop();
            self.items.insert(pos, make_item());
        }
    }

    #[inline]
    fn push_empty_query(&mut self, make_item: impl FnOnce() -> PaletteItem) {
        if self.items.len() < MAX_PALETTE_RESULTS {
            let idx = self.items.len();
            self.scores[idx] = 100;
            self.items.push(make_item());
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn try_push_palette(
    out: &mut TopKPalette,
    pq: &PreparedQuery<'_>,
    title: &str,
    title_static: Option<&'static str>,
    subtitle: &str,
    subtitle_static: Option<&'static str>,
    category: &'static str,
    icon: UiIcon,
    swatch: Option<[u8; 3]>,
    make_msg: impl FnOnce() -> Message,
) {
    if pq.is_empty() {
        out.push_empty_query(|| PaletteItem {
            title: match title_static {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(title.to_string()),
            },
            subtitle: match subtitle_static {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(subtitle.to_string()),
            },
            category,
            icon,
            swatch,
            message: make_msg(),
        });
        return;
    }
    let Some(sc) = palette_match_score_prepared(pq, title, category, subtitle) else {
        return;
    };
    out.insert(sc, || PaletteItem {
        title: match title_static {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(title.to_string()),
        },
        subtitle: match subtitle_static {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(subtitle.to_string()),
        },
        category,
        icon,
        swatch,
        message: make_msg(),
    });
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn try_push_palette_masked(
    out: &mut TopKPalette,
    pq: &PreparedQuery<'_>,
    entry_mask: u64,
    entry_bigrams: u64,
    title: &'static str,
    subtitle: &'static str,
    category: &'static str,
    icon: UiIcon,
    swatch: Option<[u8; 3]>,
    make_msg: impl FnOnce() -> Message,
) {
    if !pq.is_empty()
        && ((entry_mask & pq.mask) != pq.mask || (entry_bigrams & pq.bigram_mask) != pq.bigram_mask)
    {
        return;
    }
    try_push_palette(
        out,
        pq,
        title,
        Some(title),
        subtitle,
        Some(subtitle),
        category,
        icon,
        swatch,
        make_msg,
    );
}

#[inline]
fn scan_static_slice(
    out: &mut TopKPalette,
    pq: &PreparedQuery<'_>,
    entries: &'static [StaticCatalogEntry],
    scene_color: [u8; 3],
) {
    let q_mask = pq.mask;
    let q_bigrams = pq.bigram_mask;
    if pq.is_empty() {
        for e in entries {
            if out.is_full() {
                return;
            }
            let swatch = match e.action {
                StaticPaletteAction::SelectEffect(eff) => Some(preset_dot_color(eff, scene_color)),
                _ => e.swatch,
            };
            let msg = static_entry_message(e.action);
            out.push_empty_query(|| PaletteItem {
                title: Cow::Borrowed(e.title.as_ref()),
                subtitle: Cow::Borrowed(e.subtitle.as_ref()),
                category: e.category,
                icon: e.icon,
                swatch,
                message: msg,
            });
        }
        return;
    }

    for e in entries {
        if (e.all_mask & q_mask) != q_mask || (e.all_bigrams & q_bigrams) != q_bigrams {
            continue;
        }
        let Some(sc) =
            palette_match_score_prepared(pq, e.title.as_ref(), e.category, e.subtitle.as_ref())
        else {
            continue;
        };
        out.insert(sc, || {
            let swatch = match e.action {
                StaticPaletteAction::SelectEffect(eff) => Some(preset_dot_color(eff, scene_color)),
                _ => e.swatch,
            };
            PaletteItem {
                title: Cow::Borrowed(e.title.as_ref()),
                subtitle: Cow::Borrowed(e.subtitle.as_ref()),
                category: e.category,
                icon: e.icon,
                swatch,
                message: static_entry_message(e.action),
            }
        });
    }
}

#[inline]
fn static_entry_message(action: StaticPaletteAction) -> Message {
    match action {
        StaticPaletteAction::UiScale(pct) => Message::SetUiScalePct(pct),
        StaticPaletteAction::SleepTimer(mins) => Message::StartSleepTimer(mins),
        StaticPaletteAction::RescanHardware => Message::RescanHardware,
        StaticPaletteAction::SelectTab(tab) => Message::SelectTab(tab),
        StaticPaletteAction::JumpSettings(sec) => Message::JumpSettingsSection(sec),
        StaticPaletteAction::SelectEffect(eff) => Message::SelectEffect(eff),
        StaticPaletteAction::ApplyHarmony(idx) => Message::ApplyHarmony(idx),
        StaticPaletteAction::SelectFanCurve(id) => Message::SelectFanCurveStatic(id),
        StaticPaletteAction::SetDesign(d) => Message::SetDesign(d),
        StaticPaletteAction::SetAccent(rgb) => Message::SetAccentOverride(rgb),
    }
}

pub fn filtered_palette_items(app: &AirglowApp) -> Vec<PaletteItem> {
    let pq = PreparedQuery::new(&app.palette_query);
    let empty_query = pq.is_empty();
    let cat = static_palette_catalog();
    let scene_color = app.snapshot.config.scene.params.color;
    let mut out = TopKPalette::new(if empty_query { MAX_PALETTE_RESULTS } else { 8 });

    // Quick actions (compile-time char + bigram masks reject non-matches in 2 instructions)
    const fn qm(a: &str, b: &str, c: &str) -> (u64, u64) {
        (
            ascii_char_mask(a) | ascii_char_mask(b) | ascii_char_mask(c),
            ascii_bigram_mask(a) | ascii_bigram_mask(b) | ascii_bigram_mask(c),
        )
    }

    let lights_on = app.snapshot.effective_scene.on;
    let (lights_title, (lm, lb)) = if lights_on {
        const M: (u64, u64) = qm("Turn lights off", "Action", "Toggle all RGB zones smoothly");
        ("Turn lights off", M)
    } else {
        const M: (u64, u64) = qm("Turn lights on", "Action", "Toggle all RGB zones smoothly");
        ("Turn lights on", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        lm,
        lb,
        lights_title,
        "Toggle all RGB zones smoothly",
        "Action",
        UiIcon::Power,
        Some(if lights_on {
            [110, 100, 120]
        } else {
            [255, 195, 139]
        }),
        || Message::TogglePower,
    );

    let (fs_title, (fm, fb)) = if app.is_fullscreen {
        const M: (u64, u64) = qm(
            "Exit fullscreen (F11)",
            "Viewport",
            "Switch between crisp windowed mode and true fullscreen",
        );
        ("Exit fullscreen (F11)", M)
    } else {
        const M: (u64, u64) = qm(
            "Toggle fullscreen (F11)",
            "Viewport",
            "Switch between crisp windowed mode and true fullscreen",
        );
        ("Toggle fullscreen (F11)", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        fm,
        fb,
        fs_title,
        "Switch between crisp windowed mode and true fullscreen",
        "Viewport",
        UiIcon::Expand,
        Some([165, 222, 206]),
        || Message::ToggleFullscreen,
    );

    let (theater_title, (tm, tb)) = if app.theater_rig {
        const M: (u64, u64) = qm(
            "Exit theater rig mode (Shift+F11)",
            "Viewport",
            "Cinematic full-viewport living rig with a floating CPU, GPU and power HUD",
        );
        ("Exit theater rig mode (Shift+F11)", M)
    } else {
        const M: (u64, u64) = qm(
            "Theater rig mode (Shift+F11)",
            "Viewport",
            "Cinematic full-viewport living rig with a floating CPU, GPU and power HUD",
        );
        ("Theater rig mode (Shift+F11)", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        tm,
        tb,
        theater_title,
        "Cinematic full-viewport living rig with a floating CPU, GPU and power HUD",
        "Viewport",
        UiIcon::Lighting,
        Some([255, 195, 139]),
        || Message::ToggleTheaterRig,
    );

    let (edit_tiles_title, (em, eb)) = if app.edit_tiles_mode {
        const M: (u64, u64) = qm(
            "Finish editing dashboard tiles",
            "Workshop",
            "Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles",
        );
        ("Finish editing dashboard tiles", M)
    } else {
        const M: (u64, u64) = qm(
            "Customize dashboard tiles",
            "Workshop",
            "Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles",
        );
        ("Customize dashboard tiles", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        em,
        eb,
        edit_tiles_title,
        "Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles",
        "Workshop",
        UiIcon::Customize,
        Some([244, 143, 177]),
        || Message::ToggleEditTilesMode,
    );

    let (stage_anim_title, (sm, sb)) = if app.snapshot.config.appearance.overview_stage_animated {
        const M: (u64, u64) = qm(
            "Lighting canvas animation: turn off",
            "Performance",
            "Pause Overview lighting canvas animation while keeping the rig board and temps visible",
        );
        ("Lighting canvas animation: turn off", M)
    } else {
        const M: (u64, u64) = qm(
            "Lighting canvas animation: turn on",
            "Performance",
            "Pause Overview lighting canvas animation while keeping the rig board and temps visible",
        );
        ("Lighting canvas animation: turn on", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        sm,
        sb,
        stage_anim_title,
        "Pause Overview lighting canvas animation while keeping the rig board and temps visible",
        "Performance",
        UiIcon::Sparkle,
        Some([165, 222, 206]),
        || Message::ToggleOverviewStageAnimation,
    );

    const ADD_TILE_M: (u64, u64) = qm(
        "Add Overview tile",
        "Workshop",
        "Add controls, built-in sensors or live hardware readings",
    );
    try_push_palette_masked(
        &mut out,
        &pq,
        ADD_TILE_M.0,
        ADD_TILE_M.1,
        "Add Overview tile",
        "Add controls, built-in sensors or live hardware readings",
        "Workshop",
        UiIcon::Plus,
        Some([197, 155, 255]),
        || Message::OpenAddTileFromPalette,
    );

    if !crate::launch_flags().preview {
        try_push_palette_masked(
            &mut out,
            &pq,
            cat.updates_mask,
            cat.updates_bigrams,
            "Check for updates",
            cat.updates_subtitle.as_ref(),
            "Updates",
            UiIcon::Refresh,
            Some([107, 203, 247]),
            || Message::CheckForUpdates,
        );
        // Make a full exit reachable when Windows hides the tray icon. Keep it
        // out of the default suggestions, and route it through the review sheet.
        if !empty_query && !app.engine_dead {
            const QUIT_HELP: &str = "Exit the tray app and stop Airglow fan control";
            const QUIT_M: (u64, u64) = qm("Quit Airglow", "Action", QUIT_HELP);
            try_push_palette_masked(
                &mut out,
                &pq,
                QUIT_M.0,
                QUIT_M.1,
                "Quit Airglow",
                QUIT_HELP,
                "Action",
                UiIcon::Close,
                None,
                || Message::QuitApp,
            );
        }
    }

    if !app.engine_dead && !app.snapshot.config.zones.is_empty() {
        const LAYOUT_HELP: &str = "Arrange lighting zones, case fans and desk devices";
        const LAYOUT_M: (u64, u64) = qm("PC layout", "Lighting", LAYOUT_HELP);
        try_push_palette_masked(
            &mut out,
            &pq,
            LAYOUT_M.0,
            LAYOUT_M.1,
            "PC layout",
            LAYOUT_HELP,
            "Lighting",
            UiIcon::Customize,
            None,
            || Message::OpenPcLayout,
        );
    }

    const GUIDE_HELP: &str = "Get started with lighting, fans, hardware and sensors";
    const GUIDE_M: (u64, u64) = qm("Setup guide", "Help", GUIDE_HELP);
    try_push_palette_masked(
        &mut out,
        &pq,
        GUIDE_M.0,
        GUIDE_M.1,
        "Setup guide",
        GUIDE_HELP,
        "Help",
        UiIcon::Devices,
        None,
        || Message::OpenSetupGuide(crate::SetupGoal::Lighting),
    );

    const SHORTCUTS_M: (u64, u64) = qm(
        "Keyboard shortcuts",
        "Action",
        "View all quick keys and UI zoom shortcuts (? or Ctrl+/)",
    );
    try_push_palette_masked(
        &mut out,
        &pq,
        SHORTCUTS_M.0,
        SHORTCUTS_M.1,
        "Keyboard shortcuts",
        "View all quick keys and UI zoom shortcuts (? or Ctrl+/)",
        "Action",
        UiIcon::Sparkle,
        Some([209, 185, 240]),
        || Message::ToggleShortcuts,
    );

    let (compact_title, (cm, cb)) = if app.compact_window {
        const M: (u64, u64) = qm(
            "Expand full Airglow window",
            "Viewport",
            "430×404 desktop companion widget (Ctrl+M)",
        );
        ("Expand full Airglow window", M)
    } else {
        const M: (u64, u64) = qm(
            "Switch to compact mini-mode",
            "Viewport",
            "430×404 desktop companion widget (Ctrl+M)",
        );
        ("Switch to compact mini-mode", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        cm,
        cb,
        compact_title,
        "430×404 desktop companion widget (Ctrl+M)",
        "Viewport",
        UiIcon::Minimize,
        Some([244, 143, 177]),
        || Message::ToggleCompactMode,
    );

    let (customize_title, (czm, czb)) = if app.customize_open {
        const M: (u64, u64) = qm(
            "Close control center drawer",
            "Action",
            "Accent colour, UI scale, rig style, FPS power mode and header pins",
        );
        ("Close control center drawer", M)
    } else {
        const M: (u64, u64) = qm(
            "Open control center drawer",
            "Action",
            "Accent colour, UI scale, rig style, FPS power mode and header pins",
        );
        ("Open control center drawer", M)
    };
    try_push_palette_masked(
        &mut out,
        &pq,
        czm,
        czb,
        customize_title,
        "Accent colour, UI scale, rig style, FPS power mode and header pins",
        "Action",
        UiIcon::Sliders,
        Some([244, 143, 177]),
        || Message::OpenCustomizeFromPalette,
    );

    const SURPRISE_M: (u64, u64) = qm(
        "Surprise me (Studio)",
        "Studio",
        "Generate a fresh multi-layer Studio lighting scene",
    );
    try_push_palette_masked(
        &mut out,
        &pq,
        SURPRISE_M.0,
        SURPRISE_M.1,
        "Surprise me (Studio)",
        "Generate a fresh multi-layer Studio lighting scene",
        "Studio",
        UiIcon::Studio,
        Some([197, 155, 255]),
        || Message::StudioSurpriseMe,
    );

    // UI Scale / HiDPI Zoom commands (`Ctrl + / Ctrl - / Ctrl 0`)
    scan_static_slice(&mut out, &pq, &cat.ui_scales, scene_color);
    if empty_query && out.is_full() {
        return out.items;
    }

    if let Some(rem) = app.snapshot.sleep_timer_remaining_s {
        let mut sub_buf = StackStr::<64>::new();
        let _ = write!(sub_buf, "Counting down ({}m {:02}s left)", rem / 60, rem % 60);
        try_push_palette(
            &mut out,
            &pq,
            "Cancel sleep timer",
            Some("Cancel sleep timer"),
            sub_buf.as_str(),
            None,
            "Sleep",
            UiIcon::Reset,
            Some([255, 138, 117]),
            || Message::CancelSleepTimer,
        );
    }

    // Sleep timers, hardware rescan, all 7 Tabs, all 6 Settings sections
    scan_static_slice(&mut out, &pq, &cat.sleep_and_nav, scene_color);

    // Saved Looks (dynamic; char + bigram pre-filter skips formatting non-matches!)
    const LOOK_BASE_MASK: u64 = ascii_char_mask("Look: rig");
    const LOOK_BASE_BG: u64 = ascii_bigram_mask("Look:") | ascii_bigram_mask("rig");
    let q_mask = pq.mask;
    let q_bg = pq.bigram_mask;
    for look in &app.snapshot.config.saved_looks {
        if !empty_query {
            let mask = LOOK_BASE_MASK
                | ascii_char_mask(&look.name)
                | ascii_char_mask(look.design.label())
                | ascii_char_mask(look.rig_style.label());
            if (mask & q_mask) != q_mask {
                continue;
            }
            let bg = LOOK_BASE_BG
                | ascii_bigram_mask(&look.name)
                | ascii_bigram_mask(look.design.label())
                | ascii_bigram_mask(look.rig_style.label());
            if (bg & q_bg) != q_bg {
                continue;
            }
        }
        let mut title_buf = StackStr::<96>::new();
        let _ = write!(title_buf, "Look: {}", look.name);
        let mut sub_buf = StackStr::<96>::new();
        let _ = write!(sub_buf, "{} · {} rig", look.design.label(), look.rig_style.label());
        let swatch = look
            .accent_override
            .unwrap_or_else(|| theme::hex_to_rgb_arr(look.design.palette_for(look.chapters_dark).brass));
        try_push_palette(
            &mut out,
            &pq,
            title_buf.as_str(),
            None,
            sub_buf.as_str(),
            None,
            "Look",
            UiIcon::Customize,
            Some(swatch),
            || Message::ApplyLook(look.id.clone()),
        );
    }

    // Profiles (dynamic; char + bigram pre-filter skips formatting non-matches!)
    const PROFILE_BASE_MASK: u64 = ascii_char_mask("Profile: brightness 0123456789");
    const PROFILE_BASE_BG: u64 =
        ascii_bigram_mask("Profile:") | ascii_bigram_mask("brightness");
    for preset in &app.snapshot.config.presets {
        if !empty_query {
            let mask = PROFILE_BASE_MASK
                | ascii_char_mask(&preset.name)
                | ascii_char_mask(preset.effect.label());
            if (mask & q_mask) != q_mask {
                continue;
            }
            // Note: numeric brightness bigrams (like "85%") only matter if query has digits/%;
            // only apply bigram check when query has no digits or `%`.
            if (q_mask >> 26) == 0 && !pq.q.as_bytes().contains(&b'%') {
                let bg = PROFILE_BASE_BG
                    | ascii_bigram_mask(&preset.name)
                    | ascii_bigram_mask(preset.effect.label());
                if (bg & q_bg) != q_bg {
                    continue;
                }
            }
        }
        let mut title_buf = StackStr::<96>::new();
        let _ = write!(title_buf, "Profile: {}", preset.name);
        let mut sub_buf = StackStr::<96>::new();
        let _ = write!(
            sub_buf,
            "{} · {}% brightness",
            preset.effect.label(),
            preset.brightness
        );
        try_push_palette(
            &mut out,
            &pq,
            title_buf.as_str(),
            None,
            sub_buf.as_str(),
            None,
            "Profile",
            UiIcon::Sparkle,
            Some(crate::views::scene_dot_color(preset.effect, &preset.params)),
            || Message::ApplyPreset(preset.id.clone()),
        );
    }

    // Effects, Harmonies, Fan curves, Designs, Accents
    scan_static_slice(&mut out, &pq, &cat.effects_to_accents, scene_color);
    push_dynamic_tuned_curve(&mut out, &pq, &app.snapshot.config.fan_curves);

    out.items
}

fn push_dynamic_tuned_curve(
    out: &mut TopKPalette,
    pq: &PreparedQuery<'_>,
    fan_curves: &std::collections::BTreeMap<String, Vec<airglow_core::config::CurvePoint>>,
) {
    if fan_curves.contains_key(airglow_core::engine::TUNED_CURVE) {
        try_push_palette(
            out,
            pq,
            "Fan curve: Tuned",
            Some("Fan curve: Tuned"),
            "Auto-tuned acoustic and thermal curve",
            Some("Auto-tuned acoustic and thermal curve"),
            "Fans",
            UiIcon::Fans,
            Some([165, 222, 206]),
            || Message::SelectFanCurve(airglow_core::engine::TUNED_CURVE.to_string()),
        );
    }
}

// ---------------------------------------------------------------------------
// Shared overlay pieces: key caps and floating sheets
// ---------------------------------------------------------------------------

/// Geist Medium (period face on retro designs).
fn medium(t: DesignTokens) -> Font {
    Font {
        weight: Weight::Medium,
        ..theme::ui_font(t.design)
    }
}

/// Accent ink that reads on the design's ground.
fn accent_ink(t: DesignTokens) -> u32 {
    if t.p.is_light {
        t.p.brass
    } else {
        t.p.brass_hi
    }
}

fn flat(radius: f32) -> Border {
    Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: Radius::from(radius),
    }
}

/// Quiet key-cap plate: a faint fill with a fine lit edge, never the accent.
fn keycap_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 5.0 };
        let (bg, border) = if t.glass {
            (theme::glass_fill(0.07), theme::glass_edge(0.14, radius))
        } else if t.design == DesignId::Contrast {
            (
                theme::rgb(p.well),
                Border {
                    color: theme::rgb(p.line),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        } else if p.is_light {
            (
                Color::from_rgba(0.10, 0.09, 0.07, 0.05),
                Border {
                    color: Color::from_rgba(0.10, 0.09, 0.07, 0.16),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        } else {
            (
                Color::from_rgba(1.0, 1.0, 1.0, 0.05),
                Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border,
            text_color: Some(theme::rgb(p.ink_2)),
            ..Default::default()
        }
    }
}

/// One key cap in Geist Mono (Consolas on retro designs). Single glyphs get a square cap.
pub(crate) fn keycap<'a>(t: DesignTokens, label: &'a str) -> Element<'a, Message> {
    let cap = container(
        text(label)
            .size(10.5)
            .font(theme::mono_font())
            .color(theme::rgb(t.p.ink_2)),
    )
    .style(keycap_style(t));
    if label.chars().count() == 1 {
        cap.center_x(Length::Fixed(19.0))
            .center_y(Length::Fixed(19.0))
            .into()
    } else {
        cap.padding([0, 6]).center_y(Length::Fixed(19.0)).into()
    }
}

/// A run of key caps; `"|"` separates alternatives with a quiet "or".
fn key_combo<'a>(t: DesignTokens, keys: &'a [&'a str], font: Font) -> Element<'a, Message> {
    let mut caps = row![].spacing(4).align_y(Alignment::Center);
    for k in keys {
        if *k == "|" {
            caps = caps.push(
                container(text("or").size(11).font(font).color(theme::rgb(t.p.ink_3)))
                    .padding([0, 3]),
            );
        } else {
            caps = caps.push(keycap(t, k));
        }
    }
    caps.into()
}

/// Clickable key cap (the Esc closers on sheets).
fn keycap_btn_style(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::shortcut_badge_btn(t, false)(theme, status);
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if pressed {
                theme::glass_shade(0.2)
            } else if hovered {
                theme::glass_fill(0.13)
            } else {
                theme::glass_fill(0.07)
            })),
            text_color: theme::rgb(if hovered { t.p.ink } else { t.p.ink_2 }),
            border: theme::glass_edge(if hovered { 0.2 } else { 0.14 }, 6.0),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

fn esc_button<'a>(t: DesignTokens, on_press: Message) -> Element<'a, Message> {
    button(text("Esc").size(10.5).font(theme::mono_font()))
        .padding([3, 8])
        .style(keycap_btn_style(t))
        .on_press(on_press)
        .into()
}

/// Base of a floating glass sheet: an opaque, faintly accent-tinted plate that carries the
/// drop shadow. Without real blur, page text would read through any translucency.
pub(crate) fn sheet_base_style(
    t: DesignTokens,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let base = theme::mix_color(theme::rgb(0x15131e), theme::rgb(t.p.brass), 0.06);
        container::Style {
            background: Some(Background::Color(base)),
            border: flat(radius),
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.03, 0.62),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 48.0,
            },
            snap: true,
            ..Default::default()
        }
    }
}

/// Face of a floating glass sheet: a light haze that catches the top edge, warmed a touch by
/// the live accent. Other designs keep the shared modal frame.
pub(crate) fn sheet_style(t: DesignTokens, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        if !t.glass {
            return theme::palette_modal_style(t)(theme);
        }
        let lit = theme::mix_color(Color::WHITE, theme::rgb(t.p.brass), 0.35);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, Color { a: 0.085, ..lit })
                    .add_stop(0.45, theme::glass_fill(0.045))
                    .add_stop(1.0, theme::glass_fill(0.03)),
            ))),
            border: theme::glass_edge(0.16, radius),
            text_color: Some(theme::rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

/// Lifts a sheet face: the glass base on Aurora, the shared shadow shell elsewhere.
fn float_sheet<'a>(
    face: container::Container<'a, Message>,
    t: DesignTokens,
    radius: f32,
) -> container::Container<'a, Message> {
    if t.glass {
        container(face).style(sheet_base_style(t, radius))
    } else {
        theme::shadow_wrap(face, t, radius, theme::modal_shadow(t))
    }
}

/// Full-width hairline inside sheets.
fn sheet_rule<'a>(t: DesignTokens) -> Element<'a, Message> {
    let c = if t.glass {
        theme::glass_fill(0.08)
    } else {
        theme::rgba(t.line_soft, 0.75)
    };
    crate::views::rule_line(c, true)
}

/// Borderless input for the palette's search line; the sheet itself is the field.
fn bare_input_style(t: DesignTokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| {
        let p = t.p;
        text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: flat(0.0),
            icon: theme::rgb(p.ink_3),
            placeholder: theme::rgb(p.ink_3),
            value: theme::rgb(p.ink),
            selection: theme::rgba(p.brass, 0.36),
        }
    }
}

/// Palette result row. Glass: a lit pill with a hairline edge for the selection.
fn result_row_style(
    t: DesignTokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::palette_row_btn(t, selected)(theme, status);
        }
        let p = t.p;
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (bg, edge, ink) = if selected {
            (
                theme::glass_fill(if hovered { 0.13 } else { 0.10 }),
                Some(0.15),
                p.ink,
            )
        } else if pressed {
            (theme::glass_shade(0.2), None, p.ink)
        } else if hovered {
            (theme::glass_fill(0.05), None, p.ink)
        } else {
            (Color::TRANSPARENT, None, p.ink_2)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: theme::rgb(ink),
            border: match edge {
                Some(a) => theme::glass_edge(a, 10.0),
                None => flat(10.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Palette row whose selection plate rides on the gliding layer beneath: the selected row
/// keeps its ink but draws no fill of its own.
fn result_row_style_bare(
    t: DesignTokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = result_row_style(t, selected)(theme, status);
        if selected {
            let rest = result_row_style(t, false)(theme, button::Status::Active);
            style.background = rest.background;
            style.border = rest.border;
            style.shadow = rest.shadow;
        }
        style
    }
}

/// The selection plate that glides between palette rows.
fn result_plate_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |theme| button_face(result_row_style(t, true)(theme, button::Status::Active))
}

/// Leading tile on a palette row.
fn icon_tile_style(t: DesignTokens, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 8.0 };
        let bg = if t.glass {
            theme::glass_fill(if selected { 0.11 } else { 0.06 })
        } else if t.design == DesignId::Contrast {
            theme::rgb(p.well)
        } else if p.is_light {
            Color::from_rgba(0.10, 0.09, 0.07, if selected { 0.08 } else { 0.05 })
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, if selected { 0.08 } else { 0.05 })
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: if t.glass {
                theme::glass_edge(if selected { 0.14 } else { 0.08 }, radius)
            } else {
                flat(radius)
            },
            ..Default::default()
        }
    }
}

/// Categories whose swatch is the subject itself (a profile, effect, palette or design colour).
fn swatch_is_subject(category: &str) -> bool {
    matches!(
        category,
        "Profile" | "Effect" | "Harmony" | "Design" | "Accent" | "Look"
    )
}

pub const PALETTE_SCROLL_ID: &str = "airglow-palette-scroll";

const ROW_H: f32 = 46.0;
const ROW_GAP: f32 = 2.0;

fn palette_viewport_metrics(count: usize, window_height: f32, compact: bool) -> (usize, f32) {
    let top_pad = if compact || window_height < 480.0 {
        12.0
    } else {
        (window_height * 0.09).clamp(40.0, 96.0)
    };
    let room = (window_height - top_pad - 160.0 - 16.0).max(ROW_H);
    let max_rows = (((room + ROW_GAP) / (ROW_H + ROW_GAP)).floor().max(1.0) as usize).min(9);
    let visible_rows = count.clamp(1, max_rows);
    let list_height = if count == 0 {
        76.0_f32.min(room)
    } else {
        ((visible_rows as f32) * ROW_H + (visible_rows.saturating_sub(1) as f32) * ROW_GAP)
            .min(room)
    };
    (visible_rows, list_height)
}

/// Computes the vertical scroll offset (in logical pixels) needed to keep `selected` visible
/// inside the Command Palette result list as `↑` / `↓` moves past the 9-row viewport.
pub fn palette_scroll_into_view(
    current_y: f32,
    selected: usize,
    count: usize,
    window_height: f32,
    compact: bool,
) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let (visible_rows, list_height) = palette_viewport_metrics(count, window_height, compact);
    if count <= visible_rows {
        return 0.0;
    }
    let sel = selected.min(count - 1);
    let stride = ROW_H + ROW_GAP;
    let content_h = (count as f32) * ROW_H + (count.saturating_sub(1) as f32) * ROW_GAP;
    let max_scroll = (content_h - list_height).max(0.0);
    let cur = current_y.clamp(0.0, max_scroll);
    let row_top = (sel as f32) * stride;
    let row_bottom = row_top + ROW_H;
    let next = if row_top < cur {
        row_top
    } else if row_bottom > cur + list_height {
        row_bottom - list_height
    } else {
        cur
    };
    next.clamp(0.0, max_scroll)
}

pub fn view_command_palette<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let owned_items = filtered_palette_items(app);
    let count = owned_items.len();
    let sel_idx = if count == 0 {
        0
    } else {
        app.palette_selected.min(count - 1)
    };
    let compact = app.compact_window;
    let avail_w = (app.window_size.width - 24.0).max(240.0);
    let modal_w = (if compact { 404.0_f32 } else { 640.0_f32 }).min(avail_w);
    let tight_modal = compact || modal_w < 460.0;
    // The selection plate glides between rows (with a touch of overshoot on Full); motion off
    // keeps the plate on the selected row's own button.
    let glide_secs = match app.motion.level {
        MotionLevel::Full => 0.2,
        MotionLevel::Reduced => 0.12,
        MotionLevel::Off => 0.0,
    };
    let plate_glides = glide_secs > 0.0 && count > 0;

    let top_pad = if compact || app.window_size.height < 480.0 {
        12.0
    } else {
        (app.window_size.height * 0.09).clamp(40.0, 96.0)
    };
    // Show as many rows as the window comfortably holds (search, rules, footer and margins
    // take about 160 px).
    let room = (app.window_size.height - top_pad - 160.0 - 16.0).max(ROW_H);
    let max_rows = (((room + ROW_GAP) / (ROW_H + ROW_GAP)).floor().max(1.0) as usize).min(9);
    let visible_rows = count.clamp(1, max_rows);

    let search_bar = row![
        icon_canvas(UiIcon::Search, theme::rgb(p.ink_3), 17.0),
        text_input(
            if compact {
                "Search commands"
            } else {
                "Search tabs, effects, profiles, designs and timers"
            },
            &app.palette_query
        )
        .id(iced::widget::Id::new(PALETTE_INPUT_ID))
        .size(16)
        .font(font)
        .padding([6, 0])
        .style(bare_input_style(t))
        .on_input(Message::PaletteQueryChanged)
        .on_submit(Message::PaletteExecuteSelected)
        .width(Length::Fill),
        esc_button(t, Message::CloseCommandPalette),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let sub_max = if tight_modal { 34 } else { 74 };
    let list_col = if count == 0 {
        column![
            container(
                text(format!("No commands match \"{}\"", app.palette_query))
                    .size(13)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            )
            .padding([22, 12])
            .center_x(Length::Fill),
        ]
        .spacing(ROW_GAP)
    } else {
        let build_row = |idx: usize,
                         title: Cow<'a, str>,
                         subtitle: Cow<'a, str>,
                         category: &'static str,
                         icon: UiIcon,
                         swatch: Option<[u8; 3]>|
         -> Element<'a, Message> {
            let selected = idx == sel_idx;
            let leading: Element<'a, Message> =
                match swatch.filter(|_| swatch_is_subject(category)) {
                    Some(rgb) => color_dot(rgb, 10.0),
                    None => icon_canvas(
                        icon,
                        theme::rgb(if selected { accent_ink(t) } else { p.ink_2 }),
                        15.0,
                    ),
                };
            let tile = container(leading)
                .center_x(Length::Fixed(30.0))
                .center_y(Length::Fixed(30.0))
                .style(icon_tile_style(t, selected));

            let sub_display: Cow<'a, str> = match subtitle {
                Cow::Borrowed(s) => truncate_str(s, sub_max),
                Cow::Owned(s) => match truncate_str(&s, sub_max) {
                    Cow::Borrowed(_) => Cow::Owned(s),
                    Cow::Owned(tr) => Cow::Owned(tr),
                },
            };
            let mut r = row![
                tile,
                column![
                    text(title)
                        .size(13.5)
                        .font(if selected { med } else { font }),
                    text(sub_display)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            if !tight_modal {
                r = r.push(
                    text(category)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                );
            }
            if selected {
                r = r.push(keycap(t, "↵"));
            }

            let row_btn = button(r.height(Length::Fill))
                .padding([0, 10])
                .width(Length::Fill)
                .height(Length::Fixed(ROW_H));
            let row_btn = if plate_glides {
                row_btn.style(result_row_style_bare(t, selected))
            } else {
                row_btn.style(result_row_style(t, selected))
            }
            .on_press(Message::PaletteExecuteIndex(idx));
            let dy = cascade(app, idx, visible_rows, 10.0);
            if dy == 0.0 {
                row_btn.into()
            } else {
                shift(row_btn, Vector::new(0.0, dy), 1.0)
            }
        };

        let mut rows: Vec<Element<'a, Message>> = Vec::with_capacity(count);
        for (idx, item) in owned_items.into_iter().enumerate() {
            rows.push(build_row(
                idx,
                item.title,
                item.subtitle,
                item.category,
                item.icon,
                item.swatch,
            ));
        }
        iced::widget::Column::with_children(rows).spacing(ROW_GAP)
    };
    let list: Element<'a, Message> = if plate_glides {
        let plate = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fixed(ROW_H))
            .style(result_plate_style(t));
        let plate = glide(
            plate,
            sel_idx as f32 * (ROW_H + ROW_GAP),
            glide_secs,
            app.motion.level == MotionLevel::Full,
        );
        let plate = {
            let dy = cascade(app, sel_idx, visible_rows, 10.0);
            if dy == 0.0 {
                plate
            } else {
                shift(plate, Vector::new(0.0, dy), 1.0)
            }
        };
        underlay(list_col, plate)
    } else {
        list_col.into()
    };

    let scrolls = count > visible_rows;
    let list_height = if count == 0 {
        76.0_f32.min(room)
    } else {
        ((visible_rows as f32) * ROW_H + (visible_rows.saturating_sub(1) as f32) * ROW_GAP)
            .min(room)
    };

    let hint_label = |s: &'static str| text(s).size(11.5).font(font).color(theme::rgb(p.ink_3));
    let mut footer_hints = row![
        row![keycap(t, "↑"), keycap(t, "↓"), hint_label("Navigate")]
            .spacing(4)
            .align_y(Alignment::Center),
        row![keycap(t, "↵"), hint_label("Run")]
            .spacing(5)
            .align_y(Alignment::Center),
    ]
    .spacing(if tight_modal { 10 } else { 16 })
    .align_y(Alignment::Center);
    if !tight_modal {
        footer_hints = footer_hints.push(
            row![keycap(t, "Esc"), hint_label("Close")]
                .spacing(5)
                .align_y(Alignment::Center),
        );
    }
    const RESULT_LABELS: [&str; 17] = [
        "0 results",
        "1 result",
        "2 results",
        "3 results",
        "4 results",
        "5 results",
        "6 results",
        "7 results",
        "8 results",
        "9 results",
        "10 results",
        "11 results",
        "12 results",
        "13 results",
        "14 results",
        "15 results",
        "16 results",
    ];
    let result_label: Cow<'static, str> = if let Some(&s) = RESULT_LABELS.get(count) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(format!("{count} results"))
    };
    let footer = row![
        footer_hints.width(Length::Fill).wrap().vertical_spacing(4),
        text(result_label)
            .size(11.5)
            .font(font)
            .color(theme::rgb(p.ink_3)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let face = container(
        column![
            container(search_bar).padding(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 12.0,
                left: 18.0,
            }),
            sheet_rule(t),
            container(
                theme::styled_scrollable(
                    container(list)
                        .padding(Padding {
                            top: 0.0,
                            right: if scrolls { 10.0 } else { 0.0 },
                            bottom: 0.0,
                            left: 0.0,
                        })
                        .width(Length::Fill),
                    t,
                )
                .id(iced::widget::Id::new(PALETTE_SCROLL_ID))
                .height(Length::Fixed(list_height)),
            )
            .padding(8),
            sheet_rule(t),
            container(footer).padding(Padding {
                top: 10.0,
                right: 18.0,
                bottom: 11.0,
                left: 18.0,
            }),
        ]
        .spacing(0),
    )
    .width(Length::Fixed(modal_w))
    .style(sheet_style(t, 16.0));

    let modal_card = mouse_area(float_sheet(face, t, 16.0).width(Length::Fixed(modal_w)))
        .on_press(Message::Noop);

    mouse_area(
        container(
            column![
                Space::new().height(Length::Fixed(top_pad)),
                container(modal_card).center_x(Length::Fill),
                Space::new().height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::CloseCommandPalette)
    .into()
}

/// Keyboard shortcuts sheet (`?` or `Ctrl+/`). `"|"` in a key list separates alternatives.
const SHORTCUTS_WINDOW: &[(&[&str], &str)] = &[
    (&["1–7", "|", "Ctrl", "1–7"], "Switch tabs"),
    (&["Ctrl", "B"], "Fold or show the sidebar"),
    (&["Ctrl", "+", "|", "Ctrl", "-"], "Zoom in or out"),
    (&["Ctrl", "0"], "Reset zoom to auto"),
    (&["F11"], "Full screen"),
    (&["Shift", "F11"], "Theater rig mode"),
    (&["Ctrl", "M"], "Mini window"),
    (&["Esc"], "Close the open overlay"),
];

const SHORTCUTS_SEARCH: &[(&[&str], &str)] = &[
    (&["Ctrl", "K"], "Command palette"),
    (&["?", "|", "Ctrl", "/"], "This sheet"),
    (&["↑", "↓", "Enter"], "Move through and run commands"),
    (&["Ctrl", "Z"], "Studio undo (30 steps)"),
    (&["Ctrl", "Y", "|", "Ctrl", "Shift", "Z"], "Studio redo"),
];

const SHORTCUTS_GLOBAL: &[(&[&str], &str)] = &[
    (&["Ctrl", "Alt", "Shift", "L"], "Lights on or off"),
    (&["Ctrl", "Alt", "Shift", "P"], "Next profile"),
    (&["Ctrl", "Alt", "Shift", "A"], "Open Airglow"),
];

/// Keyboard shortcuts sheet, settled (no entrance cascade). See [`view_shortcuts_sheet`].
pub fn view_shortcuts_modal<'a>(t: DesignTokens, font: iced::Font) -> Element<'a, Message> {
    shortcuts_sheet(None, t, font)
}

/// Keyboard shortcuts sheet whose rows cascade in, column by column, as the sheet rises.
/// Same sheet as [`view_shortcuts_modal`]; main.rs switches to this one to get the motion.
pub fn view_shortcuts_sheet<'a>(
    app: &AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    shortcuts_sheet(Some(app), t, font)
}

fn shortcuts_sheet<'a>(
    app: Option<&AirglowApp>,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    // Rows in each column follow one another up into place.
    let rows_per_col = SHORTCUTS_WINDOW
        .len()
        .max(SHORTCUTS_SEARCH.len() + SHORTCUTS_GLOBAL.len());
    let lift = |i: usize| app.map_or(0.0, |app| cascade(app, i, rows_per_col, 8.0));

    let section = |title: &'static str,
                   rows: &'static [(&'static [&'static str], &'static str)],
                   first: usize| {
        let mut col = column![
            container(text(title).size(12).font(med).color(theme::rgb(p.ink_3))).padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 4.0,
                left: 0.0,
            })
        ]
        .spacing(0)
        .width(Length::Fill);
        for (i, (keys, desc)) in rows.iter().enumerate() {
            if i > 0 {
                col = col.push(sheet_rule(t));
            }
            col = col.push(shift(
                container(
                    row![
                        text(*desc)
                            .size(13)
                            .font(font)
                            .color(theme::rgb(p.ink_2))
                            .width(Length::Fill),
                        key_combo(t, keys, font),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([7, 0])
                .width(Length::Fill),
                Vector::new(0.0, lift(first + i)),
                1.0,
            ));
        }
        col
    };

    let left_col = section("Navigation and window", SHORTCUTS_WINDOW, 0);
    let right_col = column![
        section("Search and Studio", SHORTCUTS_SEARCH, 0),
        cfg!(windows).then(|| section("Anywhere in Windows", SHORTCUTS_GLOBAL, SHORTCUTS_SEARCH.len())),
    ]
    .spacing(20)
    .width(Length::Fill);

    let (win_w, win_h) = app
        .map(|a| (a.window_size.width, a.window_size.height))
        .unwrap_or((1280.0, 800.0));
    let modal_w = (win_w - 28.0).clamp(320.0, 720.0);
    let compact = modal_w < 580.0 || win_h < 520.0;
    let top_pad = if compact {
        16.0
    } else {
        (win_h * 0.11).clamp(24.0, 92.0)
    };
    let max_body_h = (win_h - top_pad - 118.0).max(160.0);

    let header = row![
        column![
            text("Keyboard shortcuts")
                .size(if compact { 16 } else { 20 })
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            text(if cfg!(windows) { "Keys that work across Airglow, plus a few that work anywhere in Windows." } else { "Use these shortcuts while Airglow is active." })
                .size(if compact { 11.5 } else { 12.5 })
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(4)
        .width(Length::Fill),
        esc_button(t, Message::ToggleShortcuts),
    ]
    .spacing(12)
    .align_y(Alignment::Start);

    let body_inner: Element<'a, Message> = if compact {
        container(column![left_col, right_col].spacing(18))
            .padding(Padding {
                top: 14.0,
                right: 16.0,
                bottom: 16.0,
                left: 16.0,
            })
            .width(Length::Fill)
            .into()
    } else {
        container(row![left_col, right_col].spacing(32))
            .padding(Padding {
                top: 18.0,
                right: 24.0,
                bottom: 20.0,
                left: 24.0,
            })
            .width(Length::Fill)
            .into()
    };

    let body_scroll = container(
        theme::styled_scrollable(body_inner, t)
            .width(Length::Fill)
            .height(Length::Shrink),
    )
    .max_height(max_body_h)
    .width(Length::Fill);

    let face = container(
        column![
            container(header).padding(Padding {
                top: if compact { 14.0 } else { 20.0 },
                right: if compact { 14.0 } else { 18.0 },
                bottom: if compact { 12.0 } else { 16.0 },
                left: if compact { 16.0 } else { 24.0 },
            }),
            sheet_rule(t),
            body_scroll,
        ]
        .spacing(0),
    )
    .width(Length::Fixed(modal_w))
    .style(sheet_style(t, 16.0));

    let modal_card = mouse_area(float_sheet(face, t, 16.0).width(Length::Fixed(modal_w)))
        .on_press(Message::Noop);

    mouse_area(
        container(
            column![
                Space::new().height(Length::Fixed(top_pad)),
                container(modal_card).center_x(Length::Fill),
                Space::new().height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::ToggleShortcuts)
    .into()
}

/// Elevated control-center panel. Glass: a brighter frosted card so it reads above the page.
fn drawer_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        if !t.glass {
            return theme::drawer_panel_style(t)(theme);
        }
        let lit = theme::mix_color(Color::WHITE, theme::rgb(t.p.brass), 0.25);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, Color { a: 0.12, ..lit })
                    .add_stop(1.0, theme::glass_fill(0.06)),
            ))),
            border: theme::glass_edge(0.17, 18.0),
            text_color: Some(theme::rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

/// Interactive collapsible Control Center / Customize Drawer right on Overview.
pub fn view_customize_drawer<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let appr = &app.snapshot.config.appearance;
    let label = |s: &'static str| text(s).size(12).font(med).color(theme::rgb(p.ink_2));

    // Live Accent swatches
    let mut accent_row = row![].spacing(7).align_y(Alignment::Center);
    for (name, rgb) in ACCENT_SWATCHES {
        let selected = appr.accent_override == Some(*rgb);
        let _ = name;
        accent_row = accent_row.push(
            button(Space::new().width(20).height(20))
                .padding(0)
                .width(Length::Fixed(23.0))
                .height(Length::Fixed(23.0))
                .style(theme::swatch_btn(*rgb, selected, t))
                .on_press(Message::SetAccentOverride(Some(*rgb))),
        );
    }
    accent_row = accent_row.push(
        button(text("Default").size(11.5).font(font))
            .padding([4, 10])
            .class(theme::btn_secondary_cls(appr.accent_override.is_none()))
            .on_press(Message::SetAccentOverride(None)),
    );

    // UI Scale segmented rail
    let mut scale_rail = row![].spacing(2);
    for &(pct, lbl) in UI_SCALE_PRESETS {
        scale_rail = scale_rail.push(
            button(text(lbl).size(11.5).font(font))
                .padding([4, 9])
                .class(theme::segmented_pill_cls(appr.ui_scale_pct == pct))
                .on_press(Message::SetUiScalePct(pct)),
        );
    }

    // Rig Style segmented rail
    let mut rig_rail = row![].spacing(2);
    for style in RigStyle::ALL {
        rig_rail = rig_rail.push(
            button(text(style.label()).size(11.5).font(font))
                .padding([4, 9])
                .class(theme::segmented_pill_cls(appr.rig_style == style))
                .on_press(Message::SetRigStyle(style)),
        );
    }

    // GPU Power Mode segmented rail
    let mut fps_rail = row![].spacing(2);
    for (fps, fps_label) in [(15u8, "15 fps"), (30, "30 fps"), (60, "60 fps")] {
        fps_rail = fps_rail.push(
            button(text(fps_label).size(11.5).font(font))
                .padding([4, 9])
                .class(theme::segmented_pill_cls(appr.ui_fps_cap == fps))
                .on_press(Message::SetUiFpsCap(fps)),
        );
    }

    // Dashboard Tile Workshop quick actions
    let tile_row = row![
        button(
            row![
                icon_canvas(UiIcon::Customize, theme::rgb(accent_ink(t)), 12.5),
                text(if app.edit_tiles_mode {
                    "Done editing"
                } else {
                    "Edit tiles"
                })
                .size(12)
                .font(med),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(theme::btn_secondary_cls(app.edit_tiles_mode))
        .on_press(Message::ToggleEditTilesMode),
        button(
            row![
                icon_canvas(UiIcon::Plus, theme::rgb(p.ink_2), 12.0),
                text("Add tile").size(12).font(med),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(theme::btn_secondary_cls(false))
        .on_press(Message::ToggleAddTileCatalog),
        button(
            row![
                icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0),
                text("Theater").size(12).font(font),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(theme::btn_secondary_cls(app.theater_rig))
        .on_press(Message::ToggleTheaterRig),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    // Header pinned sensor chips (the active plate shows the state; no check marks)
    let mut pin_row = row![].spacing(6).align_y(Alignment::Center);
    for (key, pin_label) in [
        ("cpu_temp", "CPU °"),
        ("gpu_temp", "GPU °"),
        ("total_power", "Watts"),
        ("fan_duty", "Fans %"),
        ("ram_load", "RAM %"),
    ] {
        let pinned = appr.is_header_pinned(key);
        pin_row = pin_row.push(
            button(text(pin_label).size(11.5).font(font))
                .padding([4, 10])
                .class(theme::btn_secondary_cls(pinned))
                .on_press(Message::ToggleHeaderPin(key.to_string())),
        );
    }

    let toggle = |on: bool, msg: Message, name: &'static str| {
        row![
            pill_toggle(t, on, msg),
            text(name).size(12).font(font).color(theme::rgb(p.ink)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
    };
    let fill_width = app.snapshot.config.fullscreen_fill_width;
    let toggles_row = row![
        t.chapters().then(|| toggle(appr.chapters_dark, Message::ToggleChaptersDark, "Dark mode")),
        toggle(appr.airflow_lines, Message::ToggleAirflowLines, "Airflow"),
        toggle(
            appr.spinning_fans,
            Message::ToggleSpinningFans,
            "Spinning fans"
        ),
        toggle(appr.ambient_bloom, Message::ToggleAmbientBloom, "Bloom"),
        toggle(
            appr.firefly_particles,
            Message::ToggleFireflyParticles,
            "Motes"
        ),
        toggle(
            appr.overview_stage_animated,
            Message::ToggleOverviewStageAnimation,
            "Lighting canvas animation"
        ),
        toggle(
            appr.compact_density,
            Message::ToggleCompactDensity,
            "Compact"
        ),
        toggle(
            fill_width,
            Message::SetFullscreenFillWidth(!fill_width),
            "Full-bleed width"
        ),
    ]
    .spacing(18)
    .align_y(Alignment::Center)
    .wrap()
    .vertical_spacing(10);

    let accent_row = accent_row.wrap().vertical_spacing(6);
    let tile_row = tile_row.wrap().vertical_spacing(6);
    let pin_row = pin_row.wrap().vertical_spacing(6);
    let narrow_drawer = app.window_size.width < 900.0;
    let done_btn = button(
        row![
            icon_canvas(UiIcon::Check, theme::rgb(t.primary_ink), 12.0),
            text("Done").size(12).font(theme::ui_semibold(t.design)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([5, 13])
    .style(theme::btn_primary(t))
    .on_press(Message::ToggleCustomizeDrawer);
    let header: Element<'a, Message> = if app.window_size.width < 680.0 {
        column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(accent_ink(t)), 15.0),
                text("Control center")
                    .size(15)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(Length::Fill),
                done_btn,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text("Changes preview live and save automatically")
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(4)
        .into()
    } else {
        row![
            icon_canvas(UiIcon::Sliders, theme::rgb(accent_ink(t)), 15.0),
            text("Control center")
                .size(15)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            Space::new().width(6),
            text("Changes preview live and save automatically")
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            done_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    };
    let rig_and_fps = row![
        container(rig_rail.wrap().vertical_spacing(2))
            .padding(2)
            .style(theme::segmented_track_style(t)),
        container(fps_rail.wrap().vertical_spacing(2))
            .padding(2)
            .style(theme::segmented_track_style(t)),
    ]
    .spacing(6)
    .wrap()
    .vertical_spacing(6);
    let scale_block = column![
        label("Interface size"),
        container(scale_rail.wrap().vertical_spacing(2))
            .padding(2)
            .style(theme::segmented_track_style(t)),
    ]
    .spacing(8);
    let controls_row: Element<'a, Message> = if narrow_drawer {
        column![
            column![label("Accent colour"), accent_row].spacing(8),
            scale_block,
            column![label("Rig style and frame rate"), rig_and_fps].spacing(8),
        ]
        .spacing(12)
        .into()
    } else {
        row![
            column![label("Accent colour"), accent_row]
                .spacing(8)
                .width(Length::FillPortion(5)),
            scale_block.width(Length::FillPortion(4)),
            column![label("Rig style and frame rate"), rig_and_fps]
                .spacing(8)
                .width(Length::FillPortion(5)),
        ]
        .spacing(16)
        .align_y(Alignment::End)
        .into()
    };
    let tiles_and_pins: Element<'a, Message> = if narrow_drawer {
        column![
            column![label("Overview tiles"), tile_row].spacing(8),
            column![label("Sidebar readouts"), pin_row].spacing(8),
        ]
        .spacing(12)
        .into()
    } else {
        row![
            column![label("Overview tiles"), tile_row]
                .spacing(8)
                .width(Length::FillPortion(7)),
            column![label("Sidebar readouts"), pin_row]
                .spacing(8)
                .width(Length::FillPortion(5)),
        ]
        .spacing(16)
        .into()
    };

    container(
        column![header, controls_row, toggles_row, tiles_and_pins].spacing(16),
    )
    .padding(t.pad(18))
    .width(Length::Fill)
    .style(drawer_style(t))
    .into()
}

/// Floating bottom-right toast (auto-fades after 3.5 s), settled. See [`view_toast`].
pub fn view_toast_overlay<'a>(
    message: &'a str,
    accent: u32,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    toast(None, message, accent, t, font)
}

/// Floating toast whose accent dot pops and flashes its glow as the toast lands. Same toast
/// as [`view_toast_overlay`]; main.rs switches to this one to get the motion.
pub fn view_toast<'a>(
    app: &AirglowApp,
    message: &'a str,
    accent: u32,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    toast(Some(app), message, accent, t, font)
}

/// The toast's accent dot with an extra glow (`glow` 0 matches `status_dot(accent, 8.0)`).
fn toast_dot<'a>(accent: u32, glow: f32) -> Element<'a, Message> {
    let c = theme::rgb(accent);
    container(Space::new().width(8.0).height(8.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(c)),
            border: Border {
                radius: Radius::from(999.0),
                ..Default::default()
            },
            shadow: Shadow {
                color: Color {
                    a: 0.55 + 0.4 * glow,
                    ..c
                },
                offset: Vector::ZERO,
                blur_radius: 6.0 + 12.0 * glow,
            },
            ..Default::default()
        })
        .into()
}

fn toast<'a>(
    app: Option<&AirglowApp>,
    message: &'a str,
    accent: u32,
    t: DesignTokens,
    _font: iced::Font,
) -> Element<'a, Message> {
    // Landing: the dot swells past full size and settles while its glow flashes and fades.
    let landing = app
        .filter(|app| app.motion.level == MotionLevel::Full)
        .map(toast_time)
        .filter(|&t| t < 1.0);
    let dot = match landing {
        Some(lt) => {
            let bump = (PI * lt).sin();
            shift(
                toast_dot(accent, bump),
                Vector::ZERO,
                0.6 + 0.4 * motion::ease_out(lt) + 0.55 * bump,
            )
        }
        None => status_dot(accent, 8.0),
    };
    let content = row![
        dot,
        text(message)
            .size(13)
            .font(if t.glass {
                medium(t)
            } else {
                theme::ui_semibold(t.design)
            })
            .color(theme::rgb(t.p.ink)),
        button(icon_canvas(
            UiIcon::Close,
            theme::rgb(if t.glass { t.p.ink_3 } else { t.p.ink_2 }),
            11.0
        ))
        .padding(6)
        .class(theme::btn_ghost_cls(false))
        .on_press(Message::DismissToast),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let pill: Element<'a, Message> = if t.glass {
        float_sheet(
            container(content)
                .padding(Padding {
                    top: 6.0,
                    right: 6.0,
                    bottom: 6.0,
                    left: 16.0,
                })
                .style(sheet_style(t, 14.0)),
            t,
            14.0,
        )
        .into()
    } else {
        theme::shadow_wrap(
            container(content)
                .padding(Padding {
                    top: 5.0,
                    right: 8.0,
                    bottom: 5.0,
                    left: 15.0,
                })
                .style(theme::toast_pill_style(t, accent)),
            t,
            if t.borderless { 12.0 } else { 999.0 },
            iced::Shadow {
                color: iced::Color::from_rgba(
                    0.02,
                    0.01,
                    0.06,
                    if t.p.is_light { 0.18 } else { 0.56 },
                ),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
        )
        .into()
    };

    container(
        column![
            Space::new().height(Length::Fill),
            row![Space::new().width(Length::Fill), pill],
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .padding([20, 24])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::palette_match_score;

    #[test]
    fn palette_matcher_matches_pink_cleanly_without_scattered_noise() {
        assert!(
            palette_match_score("pink", "Accent: Rose Pink", "Accent", "Live accent").is_some()
        );
        assert!(
            palette_match_score("pink", "Look: Firefly Pink", "Look", "Firefly · Living rig")
                .is_some()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Spore",
                "Design",
                "Warm espresso and oyster pink"
            )
            .is_some()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Paper",
                "Design",
                "Daylight paper and dark ink"
            )
            .is_none()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Darkroom",
                "Design",
                "Print-black with amber safelight"
            )
            .is_none()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Graphite",
                "Design",
                "Charcoal workshop, warm ivory and brass"
            )
            .is_none()
        );
        assert!(
            palette_match_score("firefly p", "Look: Firefly Pink", "Look", "Firefly").is_some()
        );
        assert!(palette_match_score("125%", "UI Scale: 125% Zoom", "Scale", "HiDPI").is_some());
    }

    #[test]
    fn ascii_case_insensitive_matcher_ranks_matches_and_handles_utf8() {
        let exact = palette_match_score("AURORA", "Aurora", "Design", "Frosted glass").unwrap();
        let prefix =
            palette_match_score("AURORA", "Aurora Sky", "Design", "Frosted glass").unwrap();
        let substr =
            palette_match_score("AURORA", "Design: Aurora", "Design", "Frosted glass").unwrap();
        assert!(exact > prefix);
        assert!(prefix > substr);
        assert!(
            palette_match_score("430×404", "Compact", "Viewport", "430×404 desktop widget")
                .is_some()
        );
        assert_eq!(
            palette_match_score("   ", "Anything", "Action", "Desc"),
            Some(100)
        );
    }

    #[test]
    fn palette_matcher_handles_leading_multibyte_after_alphanumeric() {
        // Previously panicked slicing mid-'×' (next_start = pos + 1).
        assert!(palette_match_score("×", "UI scale", "Scale", "1.25×").is_some());
        assert!(palette_match_score("×404", "Compact", "Viewport", "430×404").is_some());
        assert!(palette_match_score("×404", "Compact", "Viewport", "12×34 56×404").is_some());
        assert!(palette_match_score("×9", "Compact", "Viewport", "1.25×").is_none());
    }

    #[test]
    fn palette_includes_tuned_fan_curve_only_when_present() {
        use super::{PreparedQuery, TopKPalette, push_dynamic_tuned_curve};
        use airglow_core::engine::TUNED_CURVE;
        use std::collections::BTreeMap;

        let pq = PreparedQuery::new("tuned");
        let mut map = BTreeMap::new();
        let mut out = TopKPalette::new(16);
        push_dynamic_tuned_curve(&mut out, &pq, &map);
        assert!(out.items.is_empty());

        map.insert(TUNED_CURVE.to_string(), vec![]);
        let mut out = TopKPalette::new(16);
        push_dynamic_tuned_curve(&mut out, &pq, &map);
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0].title, "Fan curve: Tuned");
    }

    #[test]
    fn palette_scroll_into_view_tracks_selection_past_row_9_and_wraparound() {
        use super::palette_scroll_into_view;

        // 16 results in a 900px tall window -> 9 visible rows (rows 0..=8 fit at y=0).
        let mut y = 0.0;
        for sel in 0..=8 {
            y = palette_scroll_into_view(y, sel, 16, 900.0, false);
            assert_eq!(y, 0.0, "row {sel} already fits without scrolling");
        }
        // Moving down to row 9..=15 scrolls the viewport smoothly downward.
        y = palette_scroll_into_view(y, 9, 16, 900.0, false);
        assert!(y > 0.0, "row 9 must scroll down into view");
        let y_row9 = y;
        y = palette_scroll_into_view(y, 15, 16, 900.0, false);
        assert!(y > y_row9, "row 15 scrolls to bottom of list");

        // Wrapping 15 -> 0 scrolls straight back to top (0.0).
        y = palette_scroll_into_view(y, 0, 16, 900.0, false);
        assert_eq!(y, 0.0);

        // Wrapping 0 -> 15 via ArrowUp scrolls straight to the bottom row.
        let wrapped_up = palette_scroll_into_view(0.0, 15, 16, 900.0, false);
        assert!(wrapped_up > y_row9);
    }
}
