use super::{Action, Draft, Operation, diagram, message};
use crate::{
    AirglowApp, Message, report_ui,
    theme::{self, DesignTokens},
    views_palette::watch_text_input,
};
use airglow_core::{
    catalog::{self, ComponentProfile, Shape, Wiring},
    lighting_setup::{AccessoryLayout, Binding, Bridge, Change, Channel, Coverage},
};
use iced::{
    Alignment, Element, Font, Length,
    widget::{Space, button, column, container, row, text, text_input},
};

fn label<'a>(value: impl Into<String>, size: f32, font: Font, ink: u32) -> Element<'a, Message> {
    text(value.into())
        .size(size)
        .font(font)
        .color(theme::rgb(ink))
        .into()
}

fn choice<'a>(
    t: DesignTokens,
    caption: impl Into<String>,
    action: Action,
    selected: bool,
) -> Element<'a, Message> {
    button(
        text(caption.into())
            .font(theme::ui_semibold(t.design))
            .size(13),
    )
    .padding([8, 13])
    .class(theme::btn_secondary_cls(selected))
    .on_press(message(action))
    .into()
}

fn primary<'a>(t: DesignTokens, caption: &str, action: Action) -> Element<'a, Message> {
    button(
        text(caption.to_owned())
            .font(theme::ui_semibold(t.design))
            .size(13),
    )
    .padding([9, 15])
    .style(theme::btn_primary(t))
    .on_press(message(action))
    .into()
}

pub fn entry_points<'a>(t: DesignTokens, preview: bool) -> Element<'a, Message> {
    let title = if preview {
        "Try LED setup"
    } else {
        "Set up LEDs"
    };
    let mut entry = row![
        button(text(title).font(theme::ui_semibold(t.design)).size(12.5))
            .padding([8, 14])
            .class(theme::btn_secondary_cls(false))
            .on_press(message(Action::Open)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !preview {
        entry = entry.push(
            button(
                text("Hardware report")
                    .font(theme::ui_semibold(t.design))
                    .size(12.5),
            )
            .padding([8, 14])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::HardwareReport(report_ui::Action::Open)),
        );
    }
    entry.into()
}

fn status<'a>(app: &'a AirglowApp, ch: &'a Channel) -> &'static str {
    if app.snapshot.checking_leds.as_deref() == Some(&ch.target.id) {
        return "Checking lights";
    }
    if ch.dismissed || ch.blocked.is_some() {
        return ch.status();
    }
    if let Some(saved) = app.snapshot.config.accessories.get(ch.layout_id()) {
        if let (Ok(saved), Some(live)) = (saved.positions(), ch.configured)
            && saved != live
        {
            return "Review count";
        }
        return "Layout saved";
    }
    if ch.configured != Some(0)
        && !app
            .snapshot
            .config
            .zones
            .iter()
            .any(|z| &z.id == ch.layout_id())
    {
        return "Add to layout";
    }
    ch.status()
}

fn channel_list<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    draft: Option<&Draft>,
) -> Element<'a, Message> {
    let inventory = &app.snapshot.led_setup;
    let bold = theme::ui_semibold(t.design);
    let mut list = column![].spacing(t.sp(7)).width(Length::Fill);
    let mut last = None;
    for ch in &inventory.channels {
        let selected = draft.is_some_and(|d| d.target == ch.target);
        let id = (ch.controller.as_str(), ch.usb);
        if last != Some(id) {
            let name = label(&ch.controller, 14.0, bold, t.p.ink);
            let mut group = column![name].spacing(3);
            if let Some((vid, pid)) = ch.usb {
                group = group.push(label(
                    format!("{vid:04X}:{pid:04X}"),
                    11.5,
                    theme::mono_font(),
                    t.p.ink_2,
                ));
            }
            list = list.push(container(group).padding(iced::Padding {
                top: if last.is_none() { 0.0 } else { 10.0 },
                bottom: 4.0,
                left: 3.0,
                right: 0.0,
            }));
            last = Some(id);
        }
        let count = ch
            .configured
            .map(|n| {
                if ch.network.is_some() {
                    format!("   ·   {n} color slots")
                } else if ch.fixed_native() && n == 1 {
                    "   ·   1 position".into()
                } else if ch.fixed_native() {
                    format!("   ·   {n} positions")
                } else {
                    format!("   ·   {n} LEDs")
                }
            })
            .unwrap_or_default();
        let state = status(app, ch);
        let content = column![
            text(ch.output.as_str()).size(14).font(bold),
            text(format!("{state}{count}")).size(12).font(font),
        ]
        .spacing(3)
        .width(Length::Fill);
        list = list.push(
            button(content)
                .padding([10, 12])
                .width(Length::Fill)
                .class(theme::btn_secondary_cls(selected))
                .on_press(message(Action::Select(ch.target.clone()))),
        );
    }
    if inventory.channels.is_empty() {
        list = list.push(label("No channels available", 15.0, bold, t.p.ink));
    }
    for dev in app
        .snapshot
        .hid_devices
        .iter()
        .filter(|d| !d.online || d.rgb_channels == 0)
    {
        list = list.push(label(
            format!("{} · {}", dev.name, dev.note),
            13.0,
            font,
            t.p.ink_2,
        ));
    }
    for ctrl in app
        .snapshot
        .openrgb_meta
        .iter()
        .filter(|m| m.zones.is_empty())
    {
        list = list.push(label(
            format!(
                "{} reports no zones.",
                ctrl.network_lighting()
                    .map(|n| n.provider.label())
                    .unwrap_or(ctrl.name.as_str())
            ),
            13.0,
            font,
            t.p.ink_2,
        ));
    }
    container(list)
        .padding(iced::Padding {
            right: 10.0,
            ..Default::default()
        })
        .width(Length::Fill)
        .into()
}

fn condensed(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(super) fn part_matches(part: &ComponentProfile, query: &str) -> bool {
    let key = condensed(query);
    if key.is_empty() {
        return query.trim().is_empty();
    }
    std::iter::once(part.model)
        .chain(part.aliases.iter().copied())
        .any(|candidate| condensed(candidate).contains(&key))
}

fn picker<'a>(query: &'a str, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let bold = theme::ui_semibold(t.design);
    let mut results = column![
        row![label("Choose a part",20.0,bold,t.p.ink),Space::new().width(Length::Fill),choice(t,"Back",Action::Cancel,false)].align_y(Alignment::Center),
        watch_text_input(text_input("Model or part number",query).size(14).font(font)
            .style(theme::text_input_style(t)).padding(10).on_input(|s|message(Action::Query(s)))),
        row![choice(t,"Custom fan",Action::Custom(true),false),choice(t,"Custom strip",Action::Custom(false),false)].spacing(8),
        label("The part sets the LED count. Check connector type and power limits against your controller’s manual.",13.0,font,t.p.ink_2)
    ].spacing(10).width(Length::Fill);
    let mut any = false;
    for part in catalog::components()
        .iter()
        .filter(|p| part_matches(p, query))
    {
        any = true;
        results = results.push(
            button(
                row![
                    text(part.model).font(bold).size(13.5).width(Length::Fill),
                    text(format!("{} LEDs", part.leds)).font(font).size(13)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([10, 12])
            .width(Length::Fill)
            .class(theme::btn_secondary_cls(false))
            .on_press(message(Action::Profile(part.id))),
        );
    }
    if !any {
        results = results.push(label(
            "No matching part. Use the count from the manufacturer with a custom fan or strip.",
            14.0,
            font,
            t.p.ink,
        ));
    }
    results.into()
}

fn field<'a>(
    title: &str,
    value: &'a str,
    t: DesignTokens,
    font: Font,
    action: fn(String) -> Action,
) -> Element<'a, Message> {
    column![
        label(title, 12.5, font, t.p.ink_2),
        watch_text_input(
            text_input("Count", value)
                .padding([8, 10])
                .size(15)
                .font(theme::mono_font())
                .width(Length::Fixed(110.0))
                .style(theme::text_input_style(t))
                .on_input(move |s| message(action(s)))
        )
    ]
    .spacing(5)
    .into()
}

fn wiring_note(layout: Option<&AccessoryLayout>, draft: &Draft) -> &'static str {
    let selected = draft.profile.and_then(catalog::component);
    if let Some(layout) = layout
        && layout.units == 1
    {
        return "With a single part, the LED count is the same either way.";
    }
    match (draft.mirrored, selected.map(|p| p.wiring)) {
        (Some(true), _) => "Each part repeats the same signal, as with a splitter.",
        (Some(false), _) => "One signal passes through each part in order.",
        (_, Some(Wiring::Mirror)) => {
            "This model usually mirrors. Check how your splitter is wired."
        }
        (_, Some(Wiring::Series)) => "This model usually runs in series. Check for a splitter.",
        _ => "In series, the signal continues to the next part. A splitter usually repeats it.",
    }
}

fn caption(layout: &AccessoryLayout, count: usize) -> String {
    match (layout.units, layout.mirrored) {
        (1, _) if count == 1 => "1 LED position".into(),
        (1, _) => format!("{count} LED positions"),
        (n, true) => format!("{count} positions repeated on {n} parts"),
        (n, false) => format!("{} × {n} = {count} LED positions", layout.leds),
    }
}

fn confirmation<'a>(
    app: &'a AirglowApp,
    d: &Draft,
    op: Operation,
    ch: &Channel,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    let bold = theme::ui_semibold(t.design);
    let count = d.layout().and_then(|l| l.positions()).unwrap_or(0);
    let (title, details, button) = match op {
        Operation::Resize | Operation::RestoreCount => {
            let from = ch.configured.unwrap_or(0);
            let to = if op == Operation::Resize {
                count
            } else {
                d.previous_count(&app.snapshot.led_setup).unwrap_or(0)
            };
            let details = if to == 0 {
                "This sets the output to zero in the bundled OpenRGB profile. Its LEDs will stop receiving colors. You can set the count again here."
            } else {
                "Check the wiring, voltage and power limits first. This changes the bundled OpenRGB profile and briefly pauses its lighting. Airglow will read the count back before you save a layout."
            };
            (
                format!("Change {from} LEDs to {to}?"),
                details,
                "Apply count",
            )
        }
        Operation::Save => (
            format!("Save {count} positions?"),
            "Confirm that the part count, wiring and LED order match this output. This saves the diagram in Airglow on this computer.",
            "Save layout",
        ),
        Operation::Unused => (
            "Leave this output unused?".into(),
            if ch.coverage != Coverage::Independent && ch.configured.is_some_and(|n| n > 0) {
                "This controller updates all active outputs together. Leaving one out pauses the whole controller. Airglow removes this zone and its local overrides. The OpenRGB count stays the same."
            } else if ch.fixed_native() {
                "Airglow will remove the onboard zone and its overrides. Your ARGB headers will keep their settings. You can restore the zone here."
            } else {
                "Airglow will remove this zone and its local overrides, then skip it on future scans. The OpenRGB count stays the same. You can restore the output here."
            },
            "Leave unused",
        ),
        Operation::Restore => (
            "Restore this output?".into(),
            "This makes the output available again. Other removed zones stay hidden. Check the LED count before adding it back.",
            "Restore",
        ),
        Operation::Include => (
            "Add this output to Lighting?".into(),
            "The active scene can start sending colors to this channel. Other removed zones stay hidden.",
            "Add output",
        ),
    };
    let mut review = column![
        label(title, 23.0, bold, t.p.ink),
        label(
            format!("{}   /   {}", ch.controller, ch.output),
            15.0,
            bold,
            t.data_primary
        ),
        label(details, 14.0, font, t.p.ink_2)
    ]
    .spacing(t.sp(14))
    .width(Length::Fill);
    if matches!(op, Operation::Save | Operation::Resize)
        && let Ok(layout) = d.layout()
    {
        let model = d.profile.and_then(catalog::component).map_or(
            if layout.ring {
                "Custom fan"
            } else {
                "Custom strip"
            },
            |p| p.model,
        );
        let wiring = if layout.units == 1 {
            "one part"
        } else if layout.mirrored {
            "mirrored"
        } else {
            "series"
        };
        review = review
            .push(label(
                format!(
                    "{model}   ·   {} × {} LEDs   ·   {wiring}",
                    layout.units, layout.leds
                ),
                14.0,
                font,
                t.p.ink,
            ))
            .push(diagram::view(
                &layout,
                t,
                None,
                app.window_size.width < 1050.0,
            ));
    }
    review
        .push(
            row![
                primary(t, button, Action::Confirm),
                choice(t, "Cancel", Action::Cancel, false)
            ]
            .spacing(9),
        )
        .into()
}

fn feedback<'a>(
    app: &'a AirglowApp,
    d: &Draft,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    let change = &app.snapshot.led_setup.change;
    match change {
        Change::Applying { id, count } if id == &d.target.id => label(
            format!("Applying {count} LEDs and checking the controller…"),
            14.0,
            font,
            t.data_primary,
        ),
        Change::Applying { .. } => label(
            "Another output is being updated. Wait for verification.",
            14.0,
            font,
            t.p.ink_2,
        ),
        Change::Failed { id, message } if id == &d.target.id => label(
            format!("{message} Rescan to read the current count. No automatic retry."),
            14.0,
            font,
            t.p.warm,
        ),
        Change::Verified {
            id,
            count,
            previous,
            ..
        } if id == &d.target.id && d.original_count == Some(*count) => {
            let detail = match d.resolve(&app.snapshot.led_setup) {
                Ok(ch) if ch.adjustable => format!(
                    "OpenRGB reports {count} LEDs · Limit {}. Recheck after restart.",
                    ch.limit
                ),
                _ => format!("OpenRGB read back {count} LEDs. Check again after restart."),
            };
            let mut line = row![label(detail, 13.5, font, t.p.ok,)]
                .align_y(Alignment::Center)
                .spacing(10);
            if d.command(&app.snapshot.led_setup, Operation::RestoreCount)
                .is_ok()
            {
                line = line.push(choice(
                    t,
                    format!("Restore {previous} LEDs"),
                    Action::Review(Operation::RestoreCount),
                    false,
                ));
            }
            line.wrap().into()
        }
        _ => Space::new().height(0).into(),
    }
}

fn edit<'a>(
    app: &'a AirglowApp,
    d: &'a Draft,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    let snap = &app.snapshot;
    let bold = theme::ui_semibold(t.design);
    let inventory = &snap.led_setup;
    let Ok(ch) = d.resolve(inventory) else {
        return column![
            label("Review the connection",21.0,bold,t.p.ink),
            feedback(app,d,t,font),
            label("This output changed or disconnected. Select it from the latest list to review the reported count. Airglow will not repeat a change.",14.0,font,t.p.ink_2),
        ].spacing(10).into();
    };
    if let Some((op, _)) = &d.review {
        return confirmation(app, d, *op, ch, t, font);
    }
    if let Some(query) = &d.search {
        return picker(query, t, font);
    }
    let sample = matches!(ch.target.binding, Binding::Preview);
    let mut body = column![label(&ch.output, 21.5, bold, t.p.ink)]
        .spacing(t.sp(10))
        .width(Length::Fill);
    if !sample {
        body = body.push(label(
            format!("{}   ·   {}", ch.controller, ch.mode),
            13.5,
            font,
            t.p.ink_2,
        ));
    }
    let verified = matches!(&inventory.change, Change::Verified { id, count, .. }
        if *id == d.target.id && d.original_count == Some(*count));
    if verified
        || inventory.change.pending()
        || matches!(&inventory.change, Change::Failed {id,..} if *id==d.target.id)
    {
        body = body.push(feedback(app, d, t, font));
    }
    if inventory.change.pending() {
        return body.into();
    }
    if ch.paused() {
        body = body.push(label(
            "Lighting paused. This controller updates all active outputs together. Restore any removed outputs and add each nonzero channel to the layout.",
            13.5, bold, t.p.warm,
        ));
    }
    if ch.dismissed {
        return body
            .push(label(
                "You removed this output. It stays out of the layout until restored.",
                14.0,
                font,
                t.p.ink_2,
            ))
            .push(choice(
                t,
                "Restore output",
                Action::Review(Operation::Restore),
                false,
            ))
            .into();
    }
    if let Some(why) = &ch.blocked {
        return body.push(label(why, 14.0, font, t.p.ink_2)).into();
    }
    let limit = match (ch.configured, ch.network) {
        (_, Some(info)) => format!("{}   ·   {} color slots", info.layout, info.positions),
        (Some(1), _) if ch.fixed_native() => "1 fixed color position".into(),
        (Some(n), _) if ch.fixed_native() => format!("{n} fixed color positions"),
        (Some(n), _) if ch.adjustable => format!(
            "OpenRGB reports {n} LEDs   ·   Up to {} available",
            ch.limit
        ),
        (Some(n), _) => format!("OpenRGB reports {n} LEDs"),
        (None, _) if sample => "Try a different part or change how the fans are wired.".to_string(),
        (None, _) => format!("Up to {} addressable LEDs on this output", ch.limit),
    };
    if !verified || !ch.adjustable {
        body = body.push(label(limit, 14.0, bold, t.data_primary));
    }
    let zone = snap
        .config
        .zones
        .iter()
        .find(|zone| zone.id == *ch.layout_id());
    let saved = snap.config.accessories.get(ch.layout_id());
    if let Some(saved) = saved
        && let Ok(prev) = saved.positions()
        && let Some(live) = ch.configured
        && prev != live
    {
        body=body.push(label(format!("You saved {prev} positions. The controller now reports {live}. Review the wiring before continuing. Nothing was reapplied."),13.5,bold,t.p.warm));
    }
    if !ch.segments.is_empty() {
        body = body.push(label(
            format!("Segments   ·   {}", ch.segments.join("   /   ")),
            12.5,
            font,
            t.p.ink_2,
        ));
    }
    if !sample && (!verified || !ch.adjustable) {
        body = body.push(label(&ch.backend_note, 13.0, font, t.p.ink_2));
    }
    if ch.configured == Some(0) && !ch.adjustable {
        if ch.deliberate_zero {
            body = body.push(label(
                "This channel was explicitly set to zero in OpenRGB.",
                13.0,
                font,
                t.p.ink_2,
            ));
        }
        return body
            .push(choice(
                t,
                "Leave unused",
                Action::Review(Operation::Unused),
                false,
            ))
            .into();
    }
    if zone.is_none() && ch.configured != Some(0) {
        body = body
            .push(label(
                "This output is available but has no zone in Lighting.",
                13.5,
                font,
                t.p.ink_2,
            ))
            .push(choice(
                t,
                "Add to layout",
                Action::Review(Operation::Include),
                false,
            ));
    } else if ch.configured.is_none() && saved.is_none() && !sample {
        body = body.push(label(
            "The current layout is an estimate. Enter the count printed on your parts.",
            13.0,
            font,
            t.p.ink_2,
        ));
    }
    let layout = d.layout();
    if !ch.fixed_native() {
        let part = d.profile.and_then(catalog::component);
        let model = part.map_or(if d.ring { "Custom fan" } else { "Custom strip" }, |p| {
            p.model
        });
        body = body.push(
            row![
                container(label(model, 16.0, bold, t.p.ink)).width(Length::Fill),
                choice(t, "Choose part", Action::PickPart, false),
            ]
            .align_y(Alignment::Center)
            .spacing(10),
        );
        let mut quantity = row![field("Parts", &d.units, t, font, Action::Units)]
            .spacing(16)
            .align_y(Alignment::Center);
        if let Some(part) = part {
            quantity = quantity.push(label(
                format!(
                    "{} positions per {}",
                    part.leds,
                    if part.shape == Shape::Ring {
                        "fan"
                    } else {
                        "strip"
                    }
                ),
                14.0,
                bold,
                t.p.ink,
            ));
            if part.aliases.contains(&"CL-F083-PL20SW-A") {
                body = body.push(label(
                    "The Riing Trio 20 has 60 positions. OpenRGB 1.1’s Riing Trio driver allows 54 per output. Check your controller before choosing a layout.",
                    13.0,
                    font,
                    t.p.warm,
                ));
            }
            if let Some(controller) = part.controller
                && let Some((vid, pid)) = ch.usb
                && controller != format!("{vid:04X}:{pid:04X}")
            {
                body=body.push(label(format!("This profile lists controller {controller}. Confirm that the connector and controller match your setup."),13.0,font,t.p.warm));
            }
        } else {
            quantity = quantity.push(field("LEDs per part", &d.leds, t, font, Action::Leds));
        }
        body = body
            .push(quantity)
            .push(
                row![
                    choice(
                        t,
                        "In series",
                        Action::Mirror(false),
                        d.mirrored == Some(false)
                    ),
                    choice(
                        t,
                        "Mirrored",
                        Action::Mirror(true),
                        d.mirrored == Some(true)
                    ),
                ]
                .spacing(8),
            )
            .push(label(
                wiring_note(layout.as_ref().ok(), d),
                13.0,
                font,
                t.p.ink_2,
            ));
    }
    let is_checking = snap.checking_leds.as_deref() == Some(&ch.target.id);
    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    match layout {
        Ok(layout) => {
            let positions = layout.positions().unwrap_or(0);
            let elapsed = if is_checking {
                d.test_started.map(|v| v.elapsed().as_millis() as usize)
            } else {
                None
            };
            let diagram = column![
                label(caption(&layout, positions), 14.5, bold, t.p.ink),
                diagram::view(&layout, t, elapsed, app.window_size.width < 1050.0),
                label(
                    if positions == 1 {
                        "One LED changes from green to blue."
                    } else if positions == 2 {
                        "First LED green   ·   Last LED blue"
                    } else {
                        "Green first   ·   White moves in order during the check   ·   Blue last"
                    },
                    12.5,
                    font,
                    t.p.ink_2
                )
            ]
            .spacing(5)
            .align_x(Alignment::Center);
            body = body.push(
                container(diagram)
                    .width(Length::Fill)
                    .padding([10, 14])
                    .style(theme::well_style(t)),
            );
            if d.test_seen && !is_checking && !sample {
                let question = match positions {
                    1 => "Did the light change from green to blue?",
                    2 => "Was the first LED green and the last blue?",
                    _ => {
                        "Were the ends green and blue? Did the white light move in the right order?"
                    }
                };
                body = body.push(label(question, 14.0, bold, t.p.ink)).push(label(
                    if ch.fixed_native() {
                        "If the board stayed dark, rescan and check that motherboard lighting is enabled."
                    } else {
                        "If not, check the output and wiring, adjust the layout and test again."
                    },
                    13.0,
                    font,
                    t.p.ink_2,
                ));
            }
            match ch.validate(&layout, true) {
                Err(why) => body = body.push(label(why, 13.5, bold, t.p.warm)),
                Ok(count) if ch.configured.is_some_and(|n| n != count) => {
                    actions = actions.push(primary(
                        t,
                        "Review LED count",
                        Action::Review(Operation::Resize),
                    ));
                }
                Ok(_) if zone.is_some() => {
                    if is_checking {
                        actions = actions.push(primary(t, "Stop check", Action::Stop));
                    } else {
                        let powered = snap.config.scene.on
                            && snap.config.scene.brightness > 0
                            && zone.is_some_and(|z| z.enabled);
                        if !ch.paused() && !powered {
                            body = body.push(label(
                                "Enable the zone and turn up the lights to run a check.",
                                13.0,
                                font,
                                t.p.ink_2,
                            ));
                        } else if !ch.paused() {
                            actions = actions.push(choice(
                                t,
                                if sample {
                                    "Preview 6 s"
                                } else if d.test_seen {
                                    "Check again · 6 s"
                                } else {
                                    "Check lights · 6 s"
                                },
                                Action::Check,
                                false,
                            ));
                        }
                        if !ch.fixed_native() {
                            actions = if saved != Some(&layout) {
                                actions.push(primary(t, "Review layout", Action::Review(Operation::Save)))
                            } else {
                                actions.push(label("Layout saved", 13.0, bold, t.p.ok))
                            };
                        }
                    }
                }
                _ => {}
            }
        }
        Err(why) => body = body.push(label(why, 13.5, font, t.p.warm)),
    }
    body = body.push(actions.wrap());
    if !sample && !is_checking {
        body = body.push(
            button(text("Leave this output unused").size(12.5).font(font))
                .padding([7, 0])
                .class(theme::btn_ghost_cls(false))
                .on_press(message(Action::Review(Operation::Unused))),
        );
    }
    body.into()
}

pub fn view<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let Some(state) = app.channel_setup.as_ref() else {
        return Space::new().into();
    };
    let inventory = &app.snapshot.led_setup;
    let bold = theme::ui_semibold(t.design);
    let sample = crate::launch_flags().preview
        && inventory
            .channels
            .iter()
            .all(|ch| matches!(ch.target.binding, Binding::Preview));
    let narrow = app.window_size.width < 830.0;
    let message = if sample {
        "Choose the parts connected to each output"
    } else {
        match inventory.bridge {
            Bridge::Managed => "Bundled OpenRGB profile",
            Bridge::External => "OpenRGB server   ·   Edit counts in OpenRGB",
            Bridge::Checking => "Checking OpenRGB ownership…",
            Bridge::Offline => "OpenRGB offline",
        }
    };
    let title = column![
        label(
            "Lighting channels",
            if narrow { 19.0 } else { 23.0 },
            bold,
            t.p.ink
        ),
        label(message, 12.5, font, t.p.ink_2)
    ]
    .spacing(3);
    let mut bar = row![choice(t, "Back", Action::Back, false)]
        .spacing(if narrow { 6 } else { t.sp(14) })
        .align_y(Alignment::Center);
    if narrow {
        // Short windows need the entire pane for the selected channel.
        // The output chooser replaces it until an output is selected.
        bar = bar.push(choice(t, "Outputs", Action::Outputs, state.outputs_open));
    } else {
        bar = bar.push(title).push(Space::new().width(Length::Fill));
    }
    if !sample && !inventory.change.pending() {
        bar = bar
            .push(choice(
                t,
                if narrow { "Network" } else { "Network lights" },
                Action::NetworkHelp,
                state.network_help,
            ))
            .push(choice(t, "Rescan", Action::Rescan, false));
    }
    let bar: Element<'a, Message> = if narrow {
        column![bar.wrap(), label(message, 12.5, font, t.p.ink_2)]
            .spacing(6)
            .into()
    } else {
        bar.into()
    };
    let list = container(
        theme::styled_scrollable(channel_list(app, t, font, state.draft.as_ref()), t)
            .height(Length::Fill),
    )
    .padding(t.pad(16))
    .height(Length::Fill)
    .width(if narrow {
        Length::Fill
    } else {
        Length::FillPortion(3)
    })
    .style(theme::panel_style(t));
    let mut work = column![].width(Length::Fill).spacing(10);
    if let Some(error) = &state.error {
        work = work.push(label(error, 14.0, bold, t.p.warm));
    }
    if state.network_help {
        use airglow_core::openrgb::OpenRgbNetworkProvider;
        work = work.push(label("Use an existing OpenRGB connection",20.0,bold,t.p.ink))
            .push(label("Airglow reads the network lights configured by your OpenRGB server. This page sends no discovery requests. A separate OpenRGB installation has its own settings.",14.0,font,t.p.ink_2));
        for (provider, detail) in [
            (
                OpenRgbNetworkProvider::Govee,
                "Some models report a single color even when the light has several segments. Direct mode alone cannot confirm live effects.",
            ),
            (
                OpenRgbNetworkProvider::Ddp,
                "DDP can send colors to several kinds of receivers. Check the model and the first and last LEDs at the receiver.",
            ),
        ] {
            work = work
                .push(label(provider.label(), 16.0, bold, t.data_primary))
                .push(label(provider.setup(), 14.0, font, t.p.ink))
                .push(label(detail, 13.5, font, t.p.ink_2));
        }
        work = work.push(label(
            "After saving the settings on that server, choose Rescan here.",
            14.0,
            bold,
            t.p.ink,
        ));
    } else if let Some(draft) = &state.draft {
        work = work.push(edit(app, draft, t, font));
    } else {
        let detail = if sample {
            "Loading sample channels…"
        } else if app.snapshot.config.settings.openrgb_enabled {
            "Check USB power and make sure only one lighting app is controlling the device. If you use your own OpenRGB server, enable its SDK server and rescan."
        } else {
            "Plug in a supported USB controller and rescan. For other lighting devices, enable OpenRGB under Settings."
        };
        work = work
            .push(label("Connect a lighting controller", 20.0, bold, t.p.ink))
            .push(label(detail, 14.0, font, t.p.ink_2));
        if !sample {
            work = work.push(
                row![
                    button(text("Connection settings").size(13).font(bold))
                        .padding([8, 13])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::JumpSettingsSection(
                            crate::SettingsSection::SensorsDevices
                        )),
                    button(text("Hardware report").size(13).font(bold))
                        .padding([8, 13])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::HardwareReport(report_ui::Action::Open))
                ]
                .spacing(8)
                .wrap(),
            );
        }
        if let Change::Failed { message, .. } = &inventory.change {
            work = work.push(label(message, 13.5, font, t.p.warm));
        }
    }
    let page = container(
        theme::styled_scrollable(
            container(work)
                .padding(iced::Padding {
                    right: 12.0,
                    bottom: 9.0,
                    ..Default::default()
                })
                .width(Length::Fill),
            t,
        )
        .height(Length::Fill),
    )
    .style(theme::panel_style(t))
    .height(Length::Fill)
    .width(if narrow {
        Length::Fill
    } else {
        Length::FillPortion(7)
    })
    .padding(t.pad(19));
    let split: Element<'a, Message> = if narrow {
        if state.outputs_open {
            list.into()
        } else {
            page.into()
        }
    } else {
        row![list, page]
            .spacing(t.sp(14))
            .height(Length::Fill)
            .into()
    };
    column![bar, split]
        .padding(if narrow { [10, 12] } else { [18, 26] })
        .spacing(t.sp(14))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
