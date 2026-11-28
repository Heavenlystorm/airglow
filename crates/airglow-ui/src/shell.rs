//! App shell for every design: a grouped navigation sidebar (Light / Air / Rig) with the
//! profile switcher, search, live readouts and the lights switch. It folds to an icon rail in
//! narrow windows (or when the user pins it), and the rail can "peek" the full sidebar as an
//! overlay without reflowing the page.

use airglow_core::sensors;
use iced::widget::{Space, button, column, container, mouse_area, row, stack, text, tooltip};
use iced::{Alignment, Element, Font, Length, Padding};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::canvas_widgets::BrandMarkCanvas;
use crate::theme::{self, DesignTokens};
use crate::views;
use crate::{AirglowApp, Message, SettingsSection, Tab};

/// Full sidebar width (logical px).
pub const SIDEBAR_W: f32 = 224.0;
/// Icon rail width (logical px).
pub const RAIL_W: f32 = 64.0;
/// Below this logical window width the sidebar folds to the rail automatically.
pub const AUTO_RAIL_BELOW: f32 = 1180.0;

/// Navigation groups, in sidebar order.
pub const GROUPS: [(&str, &[Tab]); 3] = [
    ("Light", &[Tab::Overview, Tab::Lighting, Tab::Studio]),
    ("Air", &[Tab::Fans, Tab::Automations]),
    ("Rig", &[Tab::Devices, Tab::Settings]),
];

pub fn tab_icon(tab: Tab) -> UiIcon {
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

/// True when the window is too narrow for the full sidebar.
pub fn is_narrow(app: &AirglowApp) -> bool {
    app.window_size.width < AUTO_RAIL_BELOW
}

/// True when the inline sidebar renders as the icon rail.
pub fn rail_mode(app: &AirglowApp) -> bool {
    is_narrow(app) || app.snapshot.config.appearance.sidebar_collapsed
}

fn update_available(app: &AirglowApp) -> bool {
    matches!(
        app.snapshot.update_status,
        airglow_core::updates::UpdateStatus::Available { .. }
            | airglow_core::updates::UpdateStatus::ReadyToRestart { .. }
    )
}

fn brand_mark<'a>(t: DesignTokens, size: f32) -> Element<'a, Message> {
    container(
        iced::widget::canvas(BrandMarkCanvas {
            palette: t.p,
            accent_override: t.accent_override,
        })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size)),
    )
    .padding(4)
    .style(theme::brand_badge_style(t))
    .into()
}

fn active_profile(app: &AirglowApp) -> (String, String, [u8; 3]) {
    let cfg = &app.snapshot.config;
    let scene = &app.snapshot.effective_scene;
    match cfg
        .active_preset
        .as_deref()
        .and_then(|pid| cfg.presets.iter().find(|pr| pr.id == pid))
    {
        Some(pr) => (
            pr.name.clone(),
            pr.effect.label().to_string(),
            views::preset_dot_color(pr.effect, pr.params.color),
        ),
        None => (
            scene.effect.label().to_string(),
            "Custom lighting".to_string(),
            views::preset_dot_color(scene.effect, scene.params.color),
        ),
    }
}

fn hint<'a>(
    content: impl Into<Element<'a, Message>>,
    label: &'a str,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(label).size(12).font(font).color(theme::rgb(t.p.ink)))
            .padding([5, 9])
            .style(theme::tooltip_style(t)),
        tooltip::Position::Right,
    )
    .gap(10)
    .into()
}

struct Readout {
    label: &'static str,
    value: String,
    color: u32,
}

fn readouts(app: &AirglowApp, t: DesignTokens) -> Vec<Readout> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let mut out = Vec::new();
    let pins = &app.snapshot.config.appearance.header_pins;
    let pins: Vec<&str> = if pins.is_empty() {
        vec!["cpu_temp", "gpu_temp"]
    } else {
        pins.iter().map(String::as_str).collect()
    };
    for pin in pins {
        match pin {
            "cpu_temp" => out.push(Readout {
                label: "CPU",
                value: sensors::format_temp(s.cpu_temp, unit),
                color: views::thermal_temp_color(s.cpu_temp, t, p.ink),
            }),
            "gpu_temp" => out.push(Readout {
                label: "GPU",
                value: sensors::format_temp(s.gpu_temp, unit),
                color: views::thermal_temp_color(s.gpu_temp, t, p.ink),
            }),
            "total_power" => out.push(Readout {
                label: "Power",
                value: s
                    .total_power_w
                    .map(|v| format!("{v:.0} W"))
                    .unwrap_or_else(|| "—".to_string()),
                color: p.ink,
            }),
            "fan_duty" => out.push(Readout {
                label: "Fans",
                value: format!("{}%", app.snapshot.fan_duty),
                color: p.ink,
            }),
            "ram_load" => out.push(Readout {
                label: "Memory",
                value: format!("{:.0}%", s.ram_load),
                color: p.ink,
            }),
            _ => {}
        }
    }
    out
}

/// Full sidebar (also used as the narrow-window peek overlay).
pub fn view_sidebar<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let design = t.design;
    let semibold = theme::ui_semibold(design);
    let numeral = theme::display_font(design);

    // Brand row + fold button
    let fold_btn = button(icon_canvas(UiIcon::PanelLeft, theme::rgb(p.ink_3), 15.0))
        .padding(6)
        .style(theme::btn_ghost(t, false))
        .on_press(Message::ToggleSidebar);
    let brand = row![
        brand_mark(t, 20.0),
        text("Airglow").size(15).font(semibold).color(theme::rgb(p.ink)),
        Space::new().width(Length::Fill),
        hint(fold_btn, "Fold sidebar (Ctrl+B)", t, font),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    // Profile switcher
    let (prof_name, prof_sub, prof_dot) = active_profile(app);
    let profile_btn = button(
        row![
            views::color_dot(prof_dot, 9.0),
            column![
                text(views::truncate_str(&prof_name, 20))
                    .size(13)
                    .font(semibold)
                    .color(theme::rgb(p.ink)),
                text(views::truncate_str(&prof_sub, 24))
                    .size(11)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(1)
            .width(Length::Fill),
            icon_canvas(
                if app.profile_menu_open {
                    UiIcon::ChevronUp
                } else {
                    UiIcon::ChevronDown
                },
                theme::rgb(p.ink_3),
                12.0,
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .style(theme::btn_secondary(t, app.profile_menu_open))
    .on_press(Message::ToggleProfileMenu);

    let search_btn = button(
        row![
            icon_canvas(UiIcon::Search, theme::rgb(p.ink_3), 14.0),
            text("Search").size(12.5).font(font).color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
            text("Ctrl K").size(11).font(font).color(theme::rgb(p.ink_3)),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding([7, 10])
    .width(Length::Fill)
    .style(theme::search_field_btn(t))
    .on_press(Message::ToggleCommandPalette);

    // Navigation groups
    let mut nav = column![].spacing(2);
    let upd = update_available(app);
    for (group, tabs) in GROUPS {
        nav = nav.push(
            container(text(group).size(11.5).font(semibold).color(theme::rgb(p.ink_3)))
                .padding(Padding {
                    top: 14.0,
                    right: 10.0,
                    bottom: 5.0,
                    left: 12.0,
                }),
        );
        for &tab in tabs {
            let active = app.tab == tab;
            let icon_col = if active {
                theme::rgb(if p.is_light { p.brass } else { p.brass_hi })
            } else {
                theme::rgb(p.ink_3)
            };
            let mut item = row![
                container(Space::new())
                    .width(Length::Fixed(3.0))
                    .height(Length::Fixed(16.0))
                    .style(theme::nav_indicator_style(t, active)),
                icon_canvas(tab_icon(tab), icon_col, 16.0),
                text(tab.label())
                    .size(13.5)
                    .font(if active { semibold } else { font }),
                Space::new().width(Length::Fill),
            ]
            .spacing(9)
            .align_y(Alignment::Center);
            if tab == Tab::Settings && upd {
                item = item.push(views::status_dot(p.brass_hi, 6.0));
            }
            nav = nav.push(
                button(item)
                    .padding(Padding {
                        top: 7.0,
                        right: 10.0,
                        bottom: 7.0,
                        left: 4.0,
                    })
                    .width(Length::Fill)
                    .style(theme::sidebar_item_style(t, active))
                    .on_press(Message::SelectTab(tab)),
            );

            // Settings sections nest under Settings while it is open.
            if tab == Tab::Settings && active {
                for sec in SettingsSection::ALL {
                    let sec_active = app.settings_section == sec;
                    let mut sec_row = row![
                        text(sec.short_label())
                            .size(12.5)
                            .font(if sec_active { semibold } else { font }),
                        Space::new().width(Length::Fill),
                    ]
                    .align_y(Alignment::Center);
                    if sec == SettingsSection::Updates && upd {
                        sec_row = sec_row.push(views::status_dot(p.brass_hi, 6.0));
                    }
                    nav = nav.push(
                        button(sec_row)
                            .padding(Padding {
                                top: 5.0,
                                right: 10.0,
                                bottom: 5.0,
                                left: 41.0,
                            })
                            .width(Length::Fill)
                            .style(theme::sidebar_sub_item_style(t, sec_active))
                            .on_press(Message::SelectSettingsSection(sec)),
                    );
                }
            }
        }
    }

    // Footer: live readouts + lights switch + window tools
    let mut readout_col = column![].spacing(5);
    for r in readouts(app, t) {
        readout_col = readout_col.push(
            row![
                text(r.label).size(12).font(font).color(theme::rgb(p.ink_3)),
                Space::new().width(Length::Fill),
                text(r.value).size(14).font(numeral).color(theme::rgb(r.color)),
            ]
            .align_y(Alignment::Center),
        );
    }

    let on = app.snapshot.effective_scene.on;
    let lights_btn = button(
        row![
            icon_canvas(
                UiIcon::Power,
                theme::rgb(if on {
                    if p.is_light { p.brass } else { p.brass_hi }
                } else {
                    p.ink_3
                }),
                15.0,
            ),
            text(if on { "Lights on" } else { "Lights off" })
                .size(13)
                .font(semibold)
                .color(theme::rgb(if on { p.ink } else { p.ink_2 })),
            Space::new().width(Length::Fill),
            views::pill_toggle(t, on, Message::TogglePower),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding([7, 10])
    .width(Length::Fill)
    .style(theme::btn_ghost(t, false))
    .on_press(Message::TogglePower);

    let scale_pct = (app.effective_scale_factor() * 100.0).round() as u16;
    let tools = row![
        hint(
            button(icon_canvas(UiIcon::Minimize, theme::rgb(p.ink_2), 14.0))
                .padding(7)
                .style(theme::btn_ghost(t, false))
                .on_press(Message::ToggleCompactMode),
            "Mini window (Ctrl+M)",
            t,
            font,
        ),
        hint(
            button(icon_canvas(
                UiIcon::Expand,
                theme::rgb(if app.is_fullscreen { p.brass_hi } else { p.ink_2 }),
                14.0,
            ))
            .padding(7)
            .style(theme::btn_ghost(t, app.is_fullscreen))
            .on_press(Message::ToggleFullscreen),
            "Full screen (F11)",
            t,
            font,
        ),
        Space::new().width(Length::Fill),
        hint(
            button(
                text(if app.snapshot.config.appearance.ui_scale_pct == 0 {
                    format!("Auto {scale_pct}%")
                } else {
                    format!("{scale_pct}%")
                })
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            )
            .padding([6, 8])
            .style(theme::btn_ghost(t, false))
            .on_press(Message::CycleUiScale),
            "Interface size (Ctrl + / Ctrl -)",
            t,
            font,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center);

    let footer = column![
        container(readout_col).padding([0, 12]),
        lights_btn,
        tools,
    ]
    .spacing(8);

    let body = column![
        container(brand).padding(Padding {
            top: 14.0,
            right: 4.0,
            bottom: 14.0,
            left: 8.0,
        }),
        profile_btn,
        Space::new().height(8),
        search_btn,
        theme::styled_scrollable(nav, t).height(Length::Fill),
        footer,
    ]
    .spacing(0)
    .height(Length::Fill);

    container(body)
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 12.0,
            left: 10.0,
        })
        .width(Length::Fixed(SIDEBAR_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Icon-only rail for narrow windows.
pub fn view_rail<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let numeral = theme::display_font(t.design);
    let upd = update_available(app);

    let expand_label = if is_narrow(app) {
        "Show sidebar (Ctrl+B)"
    } else {
        "Unfold sidebar (Ctrl+B)"
    };
    let mark = hint(
        button(brand_mark(t, 20.0))
            .padding(0)
            .style(theme::btn_frameless(t))
            .on_press(Message::ToggleSidebar),
        expand_label,
        t,
        font,
    );

    let (prof_name, _, prof_dot) = active_profile(app);
    let profile = hint(
        button(
            container(views::color_dot(prof_dot, 12.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::btn_secondary(t, app.profile_menu_open))
        .on_press(Message::ToggleProfileMenu),
        "Switch profile",
        t,
        font,
    );
    let _ = prof_name;

    let search = hint(
        button(
            container(icon_canvas(UiIcon::Search, theme::rgb(p.ink_2), 15.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::btn_ghost(t, false))
        .on_press(Message::ToggleCommandPalette),
        "Search (Ctrl+K)",
        t,
        font,
    );

    let mut nav = column![].spacing(4).align_x(Alignment::Center);
    for (gi, (_, tabs)) in GROUPS.iter().enumerate() {
        if gi > 0 {
            nav = nav.push(
                container(Space::new())
                    .width(Length::Fixed(20.0))
                    .height(Length::Fixed(1.0))
                    .style(theme::rule_style(t)),
            );
        }
        for &tab in tabs.iter() {
            let active = app.tab == tab;
            let icon_col = if active {
                theme::rgb(if p.is_light { p.brass } else { p.brass_hi })
            } else {
                theme::rgb(p.ink_2)
            };
            let mut glyph: Element<'a, Message> = container(icon_canvas(tab_icon(tab), icon_col, 17.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into();
            if tab == Tab::Settings && upd {
                glyph = stack![
                    glyph,
                    container(views::status_dot(p.brass_hi, 6.0))
                        .align_right(Length::Fill)
                        .padding([5, 6]),
                ]
                .into();
            }
            nav = nav.push(hint(
                button(glyph)
                    .width(Length::Fixed(40.0))
                    .height(Length::Fixed(38.0))
                    .padding(0)
                    .style(theme::sidebar_item_style(t, active))
                    .on_press(Message::SelectTab(tab)),
                tab.label(),
                t,
                font,
            ));
        }
    }

    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let cpu = text(sensors::format_temp(s.cpu_temp, unit))
        .size(12.5)
        .font(numeral)
        .color(theme::rgb(views::thermal_temp_color(s.cpu_temp, t, p.ink_2)));

    let on = app.snapshot.effective_scene.on;
    let power = hint(
        button(
            container(icon_canvas(
                UiIcon::Power,
                theme::rgb(if on { t.primary_ink } else { p.ink_2 }),
                15.0,
            ))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::power_circle_btn(t, on))
        .on_press(Message::TogglePower),
        if on { "Turn lights off" } else { "Turn lights on" },
        t,
        font,
    );

    let body = column![
        Space::new().height(12),
        mark,
        Space::new().height(12),
        profile,
        search,
        Space::new().height(6),
        theme::styled_scrollable(nav, t).height(Length::Fill),
        cpu,
        Space::new().height(4),
        power,
    ]
    .spacing(6)
    .align_x(Alignment::Center)
    .height(Length::Fill);

    container(body)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        })
        .width(Length::Fixed(RAIL_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Floating profile list opened from the sidebar switcher.
pub fn view_profile_menu<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    left: f32,
    top: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let semibold = theme::ui_semibold(t.design);
    let cfg = &app.snapshot.config;

    let mut list = column![].spacing(2);
    for pr in &cfg.presets {
        let active = cfg.active_preset.as_deref() == Some(pr.id.as_str());
        let mut r = row![
            views::color_dot(views::preset_dot_color(pr.effect, pr.params.color), 9.0),
            column![
                text(views::truncate_str(&pr.name, 26))
                    .size(13)
                    .font(if active { semibold } else { font }),
                text(pr.effect.label())
                    .size(11)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(1)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if active {
            r = r.push(icon_canvas(
                UiIcon::Check,
                theme::rgb(if p.is_light { p.brass } else { p.brass_hi }),
                13.0,
            ));
        }
        list = list.push(
            button(r)
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::sidebar_item_style(t, active))
                .on_press(Message::ApplyPreset(pr.id.clone())),
        );
    }

    let manage = button(
        row![
            icon_canvas(UiIcon::Sliders, theme::rgb(p.ink_2), 13.0),
            text("Manage profiles").size(12.5).font(font),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding([7, 10])
    .width(Length::Fill)
    .style(theme::btn_ghost(t, false))
    .on_press(Message::SelectTab(Tab::Lighting));

    let card = container(
        column![
            container(text("Profiles").size(11.5).font(semibold).color(theme::rgb(p.ink_3)))
                .padding([4, 10]),
            theme::styled_scrollable(list, t).height(Length::Shrink),
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(theme::rule_style(t)),
            manage,
        ]
        .spacing(6),
    )
    .padding(8)
    .width(Length::Fixed(264.0))
    .max_height(520.0)
    .style(theme::palette_modal_style(t));

    let positioned = container(mouse_area(card).on_press(Message::Noop))
        .padding(Padding {
            top,
            right: 0.0,
            bottom: 0.0,
            left,
        })
        .width(Length::Fill)
        .height(Length::Fill);

    mouse_area(positioned)
        .on_press(Message::CloseProfileMenu)
        .into()
}

/// Narrow-window peek: the full sidebar floats over the page with a scrim.
pub fn view_peek<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let scrim = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::ToggleSidebar);
    row![
        theme::shadow_wrap(view_sidebar(app, t, font), t, 0.0, theme::modal_shadow(t)),
        scrim
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
