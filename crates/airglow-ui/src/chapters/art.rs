//! Content-addressed at compile time. No web requests or temporary image files.
//! Each chapter decodes its object once on the first visit.
use super::{Element, Length, Message, Tab};
use iced::{
    ContentFit,
    widget::{
        container,
        image::{self, Handle},
    },
};
use std::sync::OnceLock;

fn png(data: &'static [u8]) -> Handle {
    let img = ::image::load_from_memory_with_format(data, ::image::ImageFormat::Png)
        .expect("validated chapter art")
        .to_rgba8();
    Handle::from_rgba(img.width(), img.height(), img.into_raw())
}

macro_rules! plate {
    ($name:literal) => {{
        static IMAGE: OnceLock<Handle> = OnceLock::new();
        IMAGE
            .get_or_init(|| {
                png(include_bytes!(concat!(
                    "../../assets/chapters/",
                    $name,
                    ".png"
                )))
            })
            .clone()
    }};
}

pub(crate) fn wordmark() -> Handle {
    plate!("wordmark")
}

pub(crate) fn mark() -> Handle {
    plate!("icon")
}

/// Each section uses an original object from the Airglow artwork.
pub(crate) fn figure(tab: Tab, height: f32) -> Element<'static, Message> {
    let handle = match tab {
        Tab::Overview => plate!("horizon"),
        Tab::Lighting => plate!("disc"),
        Tab::Studio => plate!("couple"),
        Tab::Fans => plate!("tunnel"),
        Tab::Automations => plate!("timer"),
        Tab::Devices => plate!("ports"),
        Tab::Settings => plate!("plugs"),
    };
    container(
        image::Image::new(handle)
            .content_fit(ContentFit::Contain)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .padding([6, 12])
    .width(Length::Fill)
    .height(height)
    .into()
}
