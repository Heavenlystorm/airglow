//! Keyboard actions on the three speed rows and navigation to a channel.
//! The button handles pointer input. Its transparent top layer participates in
//! the same Tab traversal as the app's toggles, without taking text focus.
use crate::Message;
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{
            Id, Operation, Tree,
            operation::{Focusable, Outcome, Scrollable, scrollable},
            tree,
        },
    },
    keyboard,
    widget::stack,
};

const ROWS: [&str; 3] = ["rpm-front", "rpm-top", "rpm-rear"];
pub(crate) const LIST: &str = "fans-channel-list";
pub(crate) const SELECTED: &str = "selected-fan-channel";

pub(crate) fn is_row(id: &Id) -> bool {
    ROWS.into_iter().any(|name| id == &Id::new(name))
}

pub(super) fn focusable<'a>(
    button: impl Into<Element<'a, Message>>,
    index: usize,
    color: Color,
) -> Element<'a, Message> {
    let ring = Element::new(FocusRing { index, color });
    stack![button.into(), ring].into()
}

struct FocusRing {
    index: usize,
    color: Color,
}

#[derive(Default)]
struct RowFocus(bool);

impl Focusable for RowFocus {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}

impl Widget<Message, Theme, Renderer> for FocusRing {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<RowFocus>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(RowFocus::default())
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.focusable(
            Some(&Id::new(ROWS[self.index])),
            layout.bounds(),
            tree.state.downcast_mut::<RowFocus>(),
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let focused = tree.state.downcast_mut::<RowFocus>();
        if !focused.is_focused() {
            return;
        }
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
                modifiers,
                repeat: false,
                ..
            }) if modifiers.is_empty() && !shell.is_event_captured() => {
                shell.publish(Message::OpenFanChannel(self.index));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                focused.unfocus();
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        if tree.state.downcast_ref::<RowFocus>().is_focused() {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: iced::Border::default()
                        .color(self.color)
                        .width(2)
                        .rounded(4),
                    ..Default::default()
                },
                Color::TRANSPARENT,
            );
        }
    }
}

/// The scrollable is either the channel list or the whole Fans page. Locate
/// the highlighted row in that layout, then center it without guessing heights.
#[derive(Default)]
pub(crate) struct Reveal {
    viewport: Option<Rectangle>,
    target: Option<Rectangle>,
    translation: f32,
}

impl Operation for Reveal {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new(LIST)) {
            self.viewport = Some(bounds);
            self.translation = translation.y;
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(SELECTED)) {
            self.target = Some(bounds);
        }
    }
    fn finish(&self) -> Outcome<()> {
        let (Some(view), Some(row)) = (self.viewport, self.target) else {
            return Outcome::None;
        };
        let y = (row.center_y() - view.center_y()).max(0.0);
        Outcome::Chain(Box::new(scrollable::scroll_to(
            Id::new(LIST),
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(y),
            },
        )))
    }
}

#[cfg(test)]
impl Reveal {
    pub(crate) fn visible(&self) -> bool {
        let (Some(view), Some(row)) = (self.viewport, self.target) else {
            return false;
        };
        let top = row.y - self.translation;
        top >= view.y - 1.0 && top + row.height <= view.y + view.height + 1.0
    }
}
