//! An isolated desktop walkthrough. PNGs come from the shipping widget tree.
//! Controls dispatch normal app messages. No wallpaper, OS windows or private
//! hardware reports are captured. Encode frame_%04d.png at 30 frames/s.
use super::*;

const FPS: u32 = 30;

fn ease(v: f32) -> f32 {
    let t = v.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[test]
#[ignore = "Run alone in a fresh preview directory with CHAPTER_FRAMES set"]
fn walkthrough() {
    let root = PathBuf::from(std::env::var_os("CHAPTER_FRAMES").unwrap());
    std::fs::create_dir_all(&root).unwrap();
    let mut app = test_app();
    app.set_window_state_for_bench(true, false);
    app.window_size = Size::new(1600.0, 900.0);
    app.motion.set_pref(MotionPref::Full);
    app.sync_ui_live_preview();
    let mut renderer = new_renderer();
    let mut cache = Cache::default();
    let mut frame = 0u32;
    let slot = |t: Tab| Tab::ALL.iter().position(|v| *v == t).unwrap() as u16;
    let mut transition_count = 0;
    for (tab, count) in [
        (Tab::Overview, 135),
        (Tab::Fans, 180),
        (Tab::Lighting, 135),
        (Tab::Studio, 105),
        (Tab::Automations, 75),
        (Tab::Devices, 90),
        (Tab::Settings, 75),
        (Tab::Overview, 75),
    ] {
        let previous = app.tab;
        if tab != previous {
            if tab == Tab::Fans {
                drop(app.update(Message::OpenFanChannel(2)));
                assert_eq!(app.cooling.channel, Some(2));
                cache = revealed_channel(&app, &mut renderer);
            } else {
                drop(app.update(Message::SelectTab(tab)));
            }
            transition_count += 1;
        }
        let start = app.snapshot.fan_temp.unwrap_or_default().round();
        println!("Frame {frame}, {}", tab.label());
        for i in 0..count {
            let time = frame as f32 / FPS as f32;
            let now = Instant::now();
            app.boot_instant = now - Duration::from_secs_f32(time + 1.0);
            drop(app.update(Message::AnimTick));
            if tab != previous && i < 18 {
                // Step the native transition at the delivery rate even if disk
                // writes run more slowly on the test machine.
                app.motion.navigated(
                    slot(previous),
                    slot(tab),
                    Instant::now() - Duration::from_secs_f32(i as f32 / FPS as f32),
                );
            }
            let mut cursor = mouse::Cursor::Unavailable;
            match tab {
                Tab::Overview if previous == tab => {
                    let preset = match i {
                        35 => Some("silent"),
                        70 => Some("performance"),
                        109 => Some("balanced"),
                        _ => None,
                    };
                    if let Some(name) = preset {
                        drop(app.update(Message::SelectFanCurveStatic(name)));
                    }
                    if i >= 114 {
                        cursor = mouse::Cursor::Available(Point::new(525.0, 370.0));
                    }
                }
                Tab::Fans => {
                    if (30..152).contains(&i) {
                        let amount =
                            ease((i as f32 - 30.0) / 53.0) - ease((i as f32 - 108.0) / 43.0);
                        let sample = (start + (97.0 - start) * amount).round() as u8;
                        drop(app.update(Message::TestFanTemperature(Some(sample))));
                        if i == 100 {
                            assert_eq!(app.snapshot.fan_duty, 100);
                        }
                    } else if i == 152 {
                        drop(app.update(Message::TestFanTemperature(None)));
                    }
                }
                Tab::Lighting if i == 63 => {
                    drop(app.update(Message::SelectEffect(EffectId::Aurora)));
                }
                Tab::Studio => {
                    if i == 60 {
                        assert!(!app.snapshot.studio_preview_frames.is_empty());
                    }
                }
                Tab::Devices if (17..80).contains(&i) => {
                    let y = 85.0 + 144.0 * ease((i as f32 - 17.0) / 62.0);
                    cursor = mouse::Cursor::Available(Point::new(478.0, y));
                }
                Tab::Overview if i == 0 => {
                    drop(app.update(Message::ApplyPreset("first-light".into())));
                }
                _ => {}
            }
            // Let the controls carry the demonstration, without notifications
            // from the unusually rapid series of test actions.
            app.toast = None;
            let (next, size, pixels) = paint(&app, &mut renderer, cache, cursor, 1.6);
            cache = next;
            assert_eq!(size, Size::new(2560, 1440));
            png(&root.join(format!("frame_{frame:04}.png")), size, &pixels);
            frame += 1;
        }
    }
    assert_eq!(transition_count, 7);
    assert_eq!(frame, FPS * 29);
    assert!(app.engine.rx.borrow().fan_temp.is_none());
    app.engine.shutdown();
}
