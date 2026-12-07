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

/// Wraps `content` in a [`Shift`].
pub(crate) fn shift<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    offset: Vector,
    scale: f32,
) -> Element<'a, Message> {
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

/// Transparent wrapper around a `text_input` that publishes [`Message::TextInputClicked`]
/// whenever the user left-clicks inside its bounds (without consuming the event or changing
/// layout/state), allowing global keyboard shortcuts (`Ctrl+Z`/`Ctrl+Y`/`Ctrl+1-7`) to stay
/// out of the way while a text field is focused.
pub(crate) struct WatchTextInput<'a> {
    content: Element<'a, Message>,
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
        if matches!(
            event,
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && cursor.is_over(layout.bounds())
        {
            shell.publish(Message::TextInputClicked);
        }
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
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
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

fn ascii_starts_with_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

fn ascii_find_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return Some(0);
    }
    let hb = haystack.as_bytes();
    if nb.len() > hb.len() {
        return None;
    }
    hb.windows(nb.len())
        .position(|w| w.eq_ignore_ascii_case(nb))
}

fn token_score(token: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    if title.eq_ignore_ascii_case(token) {
        return Some(1000);
    }
    if ascii_starts_with_ignore_case(title, token) {
        return Some(860 - title.len() as i32);
    }
    if title
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| ascii_starts_with_ignore_case(w, token))
    {
        return Some(760 - title.len() as i32);
    }
    if let Some(idx) = ascii_find_ignore_case(title, token) {
        return Some(640 - idx as i32 * 3);
    }
    if category.eq_ignore_ascii_case(token) || ascii_starts_with_ignore_case(category, token) {
        return Some(520);
    }
    if subtitle
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| ascii_starts_with_ignore_case(w, token))
    {
        return Some(440);
    }
    if let Some(idx) = ascii_find_ignore_case(subtitle, token) {
        return Some(340 - (idx as i32).min(80));
    }
    None
}

fn palette_match_score(query: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    let q = query.trim();
    if q.is_empty() {
        return Some(100);
    }

    let phrase_bonus = if ascii_find_ignore_case(title, q).is_some() {
        260
    } else if ascii_find_ignore_case(subtitle, q).is_some() {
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

#[allow(clippy::too_many_arguments)]
fn try_push_palette(
    scored: &mut Vec<(i32, PaletteItem)>,
    query: &str,
    title: &str,
    title_static: Option<&'static str>,
    subtitle: &str,
    subtitle_static: Option<&'static str>,
    category: &'static str,
    icon: UiIcon,
    swatch: Option<[u8; 3]>,
    make_msg: impl FnOnce() -> Message,
) {
    let sc = if query.is_empty() {
        if scored.len() >= MAX_PALETTE_RESULTS {
            return;
        }
        100
    } else {
        let Some(sc) = palette_match_score(query, title, category, subtitle) else {
            return;
        };
        sc
    };
    scored.push((
        sc,
        PaletteItem {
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
        },
    ));
}

pub fn filtered_palette_items(app: &AirglowApp) -> Vec<PaletteItem> {
    let query = app.palette_query.trim();
    let empty_query = query.is_empty();
    let mut scored: Vec<(i32, PaletteItem)> = Vec::with_capacity(MAX_PALETTE_RESULTS);
    let mut title_buf = String::with_capacity(64);
    let mut sub_buf = String::with_capacity(96);

    // Quick actions
    let lights_on = app.snapshot.effective_scene.on;
    let lights_title = if lights_on {
        "Turn lights off"
    } else {
        "Turn lights on"
    };
    try_push_palette(
        &mut scored,
        query,
        lights_title,
        Some(lights_title),
        "Toggle all RGB zones smoothly",
        Some("Toggle all RGB zones smoothly"),
        "Action",
        UiIcon::Power,
        Some(if lights_on {
            [110, 100, 120]
        } else {
            [255, 195, 139]
        }),
        || Message::TogglePower,
    );

    let fs_title = if app.is_fullscreen {
        "Exit fullscreen (F11)"
    } else {
        "Toggle fullscreen (F11)"
    };
    try_push_palette(
        &mut scored,
        query,
        fs_title,
        Some(fs_title),
        "Switch between crisp windowed mode and true fullscreen",
        Some("Switch between crisp windowed mode and true fullscreen"),
        "Viewport",
        UiIcon::Expand,
        Some([165, 222, 206]),
        || Message::ToggleFullscreen,
    );

    let theater_title = if app.theater_rig {
        "Exit theater rig mode (Shift+F11)"
    } else {
        "Theater rig mode (Shift+F11)"
    };
    try_push_palette(
        &mut scored,
        query,
        theater_title,
        Some(theater_title),
        "Cinematic full-viewport living rig with a floating CPU, GPU and power HUD",
        Some("Cinematic full-viewport living rig with a floating CPU, GPU and power HUD"),
        "Viewport",
        UiIcon::Lighting,
        Some([255, 195, 139]),
        || Message::ToggleTheaterRig,
    );

    let edit_tiles_title = if app.edit_tiles_mode {
        "Finish editing dashboard tiles"
    } else {
        "Customize dashboard tiles"
    };
    try_push_palette(
        &mut scored,
        query,
        edit_tiles_title,
        Some(edit_tiles_title),
        "Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles",
        Some("Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles"),
        "Workshop",
        UiIcon::Customize,
        Some([244, 143, 177]),
        || Message::ToggleEditTilesMode,
    );

    let stage_anim_title = if app.snapshot.config.appearance.overview_stage_animated {
        "Lighting canvas animation: turn off"
    } else {
        "Lighting canvas animation: turn on"
    };
    try_push_palette(
        &mut scored,
        query,
        stage_anim_title,
        Some(stage_anim_title),
        "Pause Overview lighting canvas animation while keeping the rig board and temps visible",
        Some("Pause Overview lighting canvas animation while keeping the rig board and temps visible"),
        "Performance",
        UiIcon::Sparkle,
        Some([165, 222, 206]),
        || Message::ToggleOverviewStageAnimation,
    );

    try_push_palette(
        &mut scored,
        query,
        "Add Overview tile",
        Some("Add Overview tile"),
        "Open the tile catalog (controls, 12 sensors and live LHM sensors)",
        Some("Open the tile catalog (controls, 12 sensors and live LHM sensors)"),
        "Workshop",
        UiIcon::Plus,
        Some([197, 155, 255]),
        || Message::OpenAddTileFromPalette,
    );

    sub_buf.clear();
    let _ = write!(
        sub_buf,
        "Check GitHub releases for newer Airglow builds (v{})",
        airglow_core::updates::current_version()
    );
    try_push_palette(
        &mut scored,
        query,
        "Check for updates",
        Some("Check for updates"),
        &sub_buf,
        None,
        "Updates",
        UiIcon::Refresh,
        Some([107, 203, 247]),
        || Message::CheckForUpdates,
    );

    try_push_palette(
        &mut scored,
        query,
        "Keyboard shortcuts",
        Some("Keyboard shortcuts"),
        "View all quick keys and UI zoom shortcuts (? or Ctrl+/)",
        Some("View all quick keys and UI zoom shortcuts (? or Ctrl+/)"),
        "Action",
        UiIcon::Sparkle,
        Some([209, 185, 240]),
        || Message::ToggleShortcuts,
    );

    let compact_title = if app.compact_window {
        "Expand full Airglow window"
    } else {
        "Switch to compact mini-mode"
    };
    try_push_palette(
        &mut scored,
        query,
        compact_title,
        Some(compact_title),
        "430×404 desktop companion widget (Ctrl+M)",
        Some("430×404 desktop companion widget (Ctrl+M)"),
        "Viewport",
        UiIcon::Minimize,
        Some([244, 143, 177]),
        || Message::ToggleCompactMode,
    );

    let customize_title = if app.customize_open {
        "Close control center drawer"
    } else {
        "Open control center drawer"
    };
    try_push_palette(
        &mut scored,
        query,
        customize_title,
        Some(customize_title),
        "Accent colour, UI scale, rig style, FPS power mode and header pins",
        Some("Accent colour, UI scale, rig style, FPS power mode and header pins"),
        "Action",
        UiIcon::Sliders,
        Some([244, 143, 177]),
        || Message::OpenCustomizeFromPalette,
    );

    try_push_palette(
        &mut scored,
        query,
        "Surprise me (Studio)",
        Some("Surprise me (Studio)"),
        "Generate a fresh multi-layer Studio lighting scene",
        Some("Generate a fresh multi-layer Studio lighting scene"),
        "Studio",
        UiIcon::Studio,
        Some([197, 155, 255]),
        || Message::StudioSurpriseMe,
    );

    // UI Scale / HiDPI Zoom commands (`Ctrl + / Ctrl - / Ctrl 0`)
    for &(pct, raw_lbl) in UI_SCALE_PRESETS {
        let sub = if pct == 0 {
            "Automatic 1.25× on 1440p and 1.50× on 4K displays"
        } else {
            "Set manual crisp vector UI scale factor (Ctrl + / Ctrl -)"
        };
        if pct == 0 {
            try_push_palette(
                &mut scored,
                query,
                "UI scale: auto (HiDPI), Ctrl+0",
                Some("UI scale: auto (HiDPI), Ctrl+0"),
                sub,
                Some(sub),
                "Scale",
                UiIcon::Expand,
                None,
                || Message::SetUiScalePct(pct),
            );
        } else {
            title_buf.clear();
            let _ = write!(title_buf, "UI scale: {raw_lbl} zoom");
            try_push_palette(
                &mut scored,
                query,
                &title_buf,
                None,
                sub,
                Some(sub),
                "Scale",
                UiIcon::Expand,
                None,
                || Message::SetUiScalePct(pct),
            );
        }
    }

    if empty_query && scored.len() >= MAX_PALETTE_RESULTS {
        return scored.into_iter().map(|(_, it)| it).collect();
    }

    if let Some(rem) = app.snapshot.sleep_timer_remaining_s {
        sub_buf.clear();
        let _ = write!(sub_buf, "Counting down ({}m {:02}s left)", rem / 60, rem % 60);
        try_push_palette(
            &mut scored,
            query,
            "Cancel sleep timer",
            Some("Cancel sleep timer"),
            &sub_buf,
            None,
            "Sleep",
            UiIcon::Reset,
            Some([255, 138, 117]),
            || Message::CancelSleepTimer,
        );
    }
    for mins in [15u16, 30, 60] {
        title_buf.clear();
        let _ = write!(title_buf, "Sleep timer: {mins} min");
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            "Smoothly dim over the final 2 minutes, then turn lights off",
            Some("Smoothly dim over the final 2 minutes, then turn lights off"),
            "Sleep",
            UiIcon::Power,
            Some([209, 185, 240]),
            || Message::StartSleepTimer(mins),
        );
    }

    try_push_palette(
        &mut scored,
        query,
        "Rescan hardware",
        Some("Rescan hardware"),
        "Refresh USB HID controllers, OpenRGB SDK and LHM fans",
        Some("Refresh USB HID controllers, OpenRGB SDK and LHM fans"),
        "Devices",
        UiIcon::Refresh,
        Some([165, 222, 206]),
        || Message::RescanHardware,
    );

    // Tabs (all 7)
    for (idx, tab) in Tab::ALL.iter().enumerate() {
        title_buf.clear();
        let _ = write!(title_buf, "Go to {}", tab.label());
        sub_buf.clear();
        let _ = write!(sub_buf, "Switch workspace view (shortcut {})", idx + 1);
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            &sub_buf,
            None,
            "Tab",
            tab_ui_icon(*tab),
            None,
            || Message::SelectTab(*tab),
        );
    }

    // Settings Sections
    for sec in crate::SettingsSection::ALL {
        title_buf.clear();
        let _ = write!(title_buf, "Settings: {}", sec.label());
        let sub = sec.subtitle();
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            sub,
            Some(sub),
            "Settings",
            UiIcon::Settings,
            None,
            || Message::JumpSettingsSection(sec),
        );
    }

    // Saved Looks
    for look in &app.snapshot.config.saved_looks {
        let swatch = look
            .accent_override
            .unwrap_or_else(|| theme::hex_to_rgb_arr(look.design.palette().brass));
        title_buf.clear();
        let _ = write!(title_buf, "Look: {}", look.name);
        sub_buf.clear();
        let _ = write!(sub_buf, "{} · {} rig", look.design.label(), look.rig_style.label());
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            &sub_buf,
            None,
            "Look",
            UiIcon::Customize,
            Some(swatch),
            || Message::ApplyLook(look.id.clone()),
        );
    }

    // Profiles
    for preset in &app.snapshot.config.presets {
        title_buf.clear();
        let _ = write!(title_buf, "Profile: {}", preset.name);
        sub_buf.clear();
        let _ = write!(
            sub_buf,
            "{} · {}% brightness",
            preset.effect.label(),
            preset.brightness
        );
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            &sub_buf,
            None,
            "Profile",
            UiIcon::Sparkle,
            Some(crate::views::scene_dot_color(preset.effect, &preset.params)),
            || Message::ApplyPreset(preset.id.clone()),
        );
    }

    // All 20 Effects
    for eff in EffectId::ALL {
        title_buf.clear();
        let _ = write!(title_buf, "Effect: {}", eff.label());
        let sub = eff.description();
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            sub,
            Some(sub),
            "Effect",
            UiIcon::Lighting,
            Some(preset_dot_color(
                eff,
                app.snapshot.config.scene.params.color,
            )),
            || Message::SelectEffect(eff),
        );
    }

    // 10 Color Harmonies
    for (idx, h) in HARMONIES.iter().enumerate() {
        title_buf.clear();
        let _ = write!(title_buf, "Palette: {}", h.name);
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            "Apply 3-colour lighting harmony",
            Some("Apply 3-colour lighting harmony"),
            "Harmony",
            UiIcon::Sparkle,
            Some(h.colors[0]),
            || Message::ApplyHarmony(idx),
        );
    }

    // Fan curves
    for (id, label, desc) in [
        ("silent", "Silent", "Whisper-quiet acoustic curve"),
        ("balanced", "Balanced", "Everyday quiet-to-cool ramp"),
        ("performance", "Performance", "Aggressive thermal headroom"),
    ] {
        title_buf.clear();
        let _ = write!(title_buf, "Fan curve: {label}");
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            desc,
            Some(desc),
            "Fans",
            UiIcon::Fans,
            Some([165, 222, 206]),
            || Message::SelectFanCurve(id.to_string()),
        );
    }

    // All Designs
    for d in DesignId::ALL {
        title_buf.clear();
        let _ = write!(title_buf, "Design: {}", d.label());
        let sub = d.tagline();
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            sub,
            Some(sub),
            "Design",
            UiIcon::Customize,
            Some(theme::hex_to_rgb_arr(d.palette().brass)),
            || Message::SetDesign(d),
        );
    }

    // Accent swatches
    for (name, rgb) in ACCENT_SWATCHES {
        title_buf.clear();
        let _ = write!(title_buf, "Accent: {name}");
        try_push_palette(
            &mut scored,
            query,
            &title_buf,
            None,
            "Live accent colour override across all themes",
            Some("Live accent colour override across all themes"),
            "Accent",
            UiIcon::Sparkle,
            Some(*rgb),
            || Message::SetAccentOverride(Some(*rgb)),
        );
    }
    try_push_palette(
        &mut scored,
        query,
        "Accent: design default",
        Some("Accent: design default"),
        "Reset accent colour override",
        Some("Reset accent colour override"),
        "Accent",
        UiIcon::Reset,
        None,
        || Message::SetAccentOverride(None),
    );

    if empty_query {
        scored.truncate(MAX_PALETTE_RESULTS);
        return scored.into_iter().map(|(_, it)| it).collect();
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored
        .into_iter()
        .take(MAX_PALETTE_RESULTS)
        .map(|(_, it)| it)
        .collect()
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
    container(Space::new().width(Length::Fill).height(1))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c)),
            ..Default::default()
        })
        .into()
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

const ROW_H: f32 = 46.0;
const ROW_GAP: f32 = 2.0;

pub fn view_command_palette<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let items = filtered_palette_items(app);
    let count = items.len();
    let sel_idx = if count == 0 {
        0
    } else {
        app.palette_selected.min(count - 1)
    };
    let compact = app.compact_window;
    // The selection plate glides between rows (with a touch of overshoot on Full); motion off
    // keeps the plate on the selected row's own button.
    let glide_secs = match app.motion.level {
        MotionLevel::Full => 0.2,
        MotionLevel::Reduced => 0.12,
        MotionLevel::Off => 0.0,
    };
    let plate_glides = glide_secs > 0.0 && count > 0;

    let top_pad = if compact {
        16.0
    } else {
        (app.window_size.height * 0.09).clamp(40.0, 96.0)
    };
    // Show as many rows as the window comfortably holds (search, rules, footer and margins
    // take about 150 px).
    let room = app.window_size.height - top_pad - 150.0 - 24.0;
    let max_rows = (((room + ROW_GAP) / (ROW_H + ROW_GAP)).floor().max(3.0) as usize).min(9);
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

    let sub_max = if compact { 34 } else { 74 };
    let mut list_col = column![].spacing(ROW_GAP);
    if count == 0 {
        list_col = list_col.push(
            container(
                text(format!("No commands match \"{}\"", app.palette_query))
                    .size(13)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            )
            .padding([22, 12])
            .center_x(Length::Fill),
        );
    } else {
        for (idx, item) in items.into_iter().enumerate() {
            let selected = idx == sel_idx;
            let leading: Element<'a, Message> =
                match item.swatch.filter(|_| swatch_is_subject(item.category)) {
                    Some(rgb) => color_dot(rgb, 10.0),
                    None => icon_canvas(
                        item.icon,
                        theme::rgb(if selected { accent_ink(t) } else { p.ink_2 }),
                        15.0,
                    ),
                };
            let tile = container(leading)
                .center_x(Length::Fixed(30.0))
                .center_y(Length::Fixed(30.0))
                .style(icon_tile_style(t, selected));

            let mut r = row![
                tile,
                column![
                    text(item.title)
                        .size(13.5)
                        .font(if selected { med } else { font }),
                    text(truncate_str(&item.subtitle, sub_max))
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            if !compact {
                r = r.push(
                    text(item.category)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                );
            }
            if selected {
                r = r.push(keycap(t, "↵"));
            }

            let row_btn = button(container(r).center_y(Length::Fill))
                .padding([0, 10])
                .width(Length::Fill)
                .height(Length::Fixed(ROW_H));
            let row_btn = if plate_glides {
                row_btn.style(result_row_style_bare(t, selected))
            } else {
                row_btn.style(result_row_style(t, selected))
            };
            list_col = list_col.push(shift(
                row_btn.on_press(Message::PaletteExecuteIndex(idx)),
                Vector::new(0.0, cascade(app, idx, visible_rows, 10.0)),
                1.0,
            ));
        }
    }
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
        // The plate rides its row through the entrance cascade too.
        let plate = shift(
            plate,
            Vector::new(0.0, cascade(app, sel_idx, visible_rows, 10.0)),
            1.0,
        );
        underlay(list_col, plate)
    } else {
        list_col.into()
    };

    let modal_w = if compact { 404.0 } else { 640.0 };
    let scrolls = count > visible_rows;
    let list_height = if count == 0 {
        76.0
    } else {
        (visible_rows as f32) * ROW_H + (visible_rows.saturating_sub(1) as f32) * ROW_GAP
    };

    let hint_label = |s: &'static str| text(s).size(11.5).font(font).color(theme::rgb(p.ink_3));
    let mut footer = row![
        row![keycap(t, "↑"), keycap(t, "↓"), hint_label("Navigate")]
            .spacing(4)
            .align_y(Alignment::Center),
        row![keycap(t, "↵"), hint_label("Run")]
            .spacing(5)
            .align_y(Alignment::Center),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    if !compact {
        footer = footer.push(
            row![keycap(t, "Esc"), hint_label("Close")]
                .spacing(5)
                .align_y(Alignment::Center),
        );
    }
    footer = footer.push(Space::new().width(Length::Fill)).push(
        text(format!(
            "{count} {}",
            if count == 1 { "result" } else { "results" }
        ))
        .size(11.5)
        .font(font)
        .color(theme::rgb(p.ink_3)),
    );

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
        section("Anywhere in Windows", SHORTCUTS_GLOBAL, SHORTCUTS_SEARCH.len()),
    ]
    .spacing(20)
    .width(Length::Fill);

    let header = row![
        column![
            text("Keyboard shortcuts")
                .size(20)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            text("Keys that work across Airglow, plus a few that work anywhere in Windows.")
                .size(12.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(4)
        .width(Length::Fill),
        esc_button(t, Message::ToggleShortcuts),
    ]
    .spacing(12)
    .align_y(Alignment::Start);

    let modal_w = 720.0;
    let face = container(
        column![
            container(header).padding(Padding {
                top: 20.0,
                right: 18.0,
                bottom: 16.0,
                left: 24.0,
            }),
            sheet_rule(t),
            container(row![left_col, right_col].spacing(32)).padding(Padding {
                top: 18.0,
                right: 24.0,
                bottom: 20.0,
                left: 24.0,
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
                Space::new().height(Length::Fixed(92.0)),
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
            .style(theme::btn_secondary(t, appr.accent_override.is_none()))
            .on_press(Message::SetAccentOverride(None)),
    );

    // UI Scale segmented rail
    let mut scale_rail = row![].spacing(2);
    for &(pct, lbl) in UI_SCALE_PRESETS {
        scale_rail = scale_rail.push(
            button(text(lbl).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.ui_scale_pct == pct))
                .on_press(Message::SetUiScalePct(pct)),
        );
    }

    // Rig Style segmented rail
    let mut rig_rail = row![].spacing(2);
    for style in RigStyle::ALL {
        rig_rail = rig_rail.push(
            button(text(style.label()).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.rig_style == style))
                .on_press(Message::SetRigStyle(style)),
        );
    }

    // GPU Power Mode segmented rail
    let mut fps_rail = row![].spacing(2);
    for (fps, fps_label) in [(15u8, "15 fps"), (30, "30 fps"), (60, "60 fps")] {
        fps_rail = fps_rail.push(
            button(text(fps_label).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.ui_fps_cap == fps))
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
        .style(theme::btn_secondary(t, app.edit_tiles_mode))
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
        .style(theme::btn_secondary(t, false))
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
        .style(theme::btn_secondary(t, app.theater_rig))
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
                .style(theme::btn_secondary(t, pinned))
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

    container(
        column![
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
                button(
                    row![
                        icon_canvas(UiIcon::Check, theme::rgb(t.primary_ink), 12.0),
                        text("Done").size(12).font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 13])
                .style(theme::btn_primary(t))
                .on_press(Message::ToggleCustomizeDrawer),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                column![label("Accent colour"), accent_row]
                    .spacing(8)
                    .width(Length::FillPortion(5)),
                column![
                    label("Interface size"),
                    container(scale_rail)
                        .padding(2)
                        .style(theme::segmented_track_style(t)),
                ]
                .spacing(8)
                .width(Length::FillPortion(4)),
                column![
                    label("Rig style and frame rate"),
                    row![
                        container(rig_rail)
                            .padding(2)
                            .style(theme::segmented_track_style(t)),
                        container(fps_rail)
                            .padding(2)
                            .style(theme::segmented_track_style(t)),
                    ]
                    .spacing(6),
                ]
                .spacing(8)
                .width(Length::FillPortion(5)),
            ]
            .spacing(16)
            .align_y(Alignment::End),
            toggles_row,
            row![
                column![label("Overview tiles"), tile_row]
                    .spacing(8)
                    .width(Length::FillPortion(7)),
                column![label("Sidebar readouts"), pin_row]
                    .spacing(8)
                    .width(Length::FillPortion(5)),
            ]
            .spacing(16),
        ]
        .spacing(16),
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
        .style(theme::btn_ghost(t, false))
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
}
