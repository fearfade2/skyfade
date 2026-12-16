use super::*;
use egui::{Event, Modifiers, PointerButton, RawInput};
struct App {
    ctx: Context,
    desk: Desk,
    size: [f32; 2],
    time: f64,
}
impl App {
    fn new(demo: bool) -> Self {
        let ctx = Context::default();
        fonts(&ctx);
        let mut app = Self {
            ctx,
            desk: Desk::new(demo),
            size: WINDOW,
            time: 0.,
        };
        app.frame(vec![]);
        app.frame(vec![]);
        app
    }
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.016;
        self.ctx.run(
            RawInput {
                screen_rect: Some(area(0., 0., self.size[0], self.size[1])),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ctx| self.desk.draw(ctx),
        )
    }
    fn click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        for pressed in [true, false] {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }
    fn entry(&mut self, s: &str) {
        self.click(260., 538.);
        self.frame(vec![Event::Text(s.to_owned())]);
        self.frame(vec![]);
    }
}

#[test]
fn finite_motion_keeps_message_preview_and_page_independent() {
    let mut scene = Scene {
        page: Page::Chat,
        thread: 1,
        mode: Mode::Talk,
        demo: false,
        inspector: false,
        messages: 0,
    };
    let mut motion = Motion::default();
    assert!(motion.step(0., scene, false));
    assert_eq!(motion.page.phase, 0.);
    assert_eq!(motion.inspector.phase, 1.);
    assert!(!motion.step(0.25, scene, false));
    assert_eq!(motion.page.phase, 1.);

    scene.inspector = true;
    assert!(motion.step(1., scene, false));
    assert_eq!(motion.inspector.phase, 0.);
    assert_eq!(motion.page.phase, 1.);
    assert!(!motion.step(1.25, scene, false));

    scene.messages = 1;
    assert!(motion.step(2., scene, false));
    assert_eq!(motion.message.phase, 0.);
    assert_eq!(motion.inspector.phase, 1.);
    assert_eq!(motion.page.phase, 1.);
    assert!(motion.step(2.1, scene, false));
    assert!(motion.message.phase > 0. && motion.message.phase < 1.);

    scene.thread += 1;
    assert!(motion.step(2.11, scene, false));
    assert_eq!(motion.message.phase, 1.);
    assert_eq!(motion.page.phase, 0.);
    assert!(!motion.step(2.12, scene, true));
    assert_eq!(motion.page.phase, 1.);
    assert_eq!(motion.message.phase, 1.);
    assert!(!motion.step(2.13, scene, false));

    scene.page = Page::Themes;
    scene.inspector = false;
    assert!(!motion.step(3., scene, true));
    assert!(!motion.step(10., scene, true));
    assert_eq!(motion.inspector.phase, 1.);
}

#[test]
fn primary_controls_stay_legible_with_low_visibility_custom_accent() {
    let mut theme = appearance::preset(crate::theme::Choice::Dark, None);
    theme.accent = theme.background;
    let skin = Skin::from_theme(&theme);
    assert_eq!(skin.key, skin.text);
    assert!(ratio(skin.key, skin.bg) >= 3.);
    assert!(ratio(skin.key, skin.surface) >= 3.);
    assert!(ratio(skin.key, skin.key_on) >= 4.5);
    assert!(ratio(skin.primary_face(1.), skin.key_on) >= 4.5);
}

#[test]
fn training_point_requires_distinct_confirm_and_reject_preserves_draft() {
    let mut a = App::new(false);
    assert!(a.desk.target.is_none() && a.desk.frame.is_none() && a.desk.work.is_none());
    a.click(100., 167.);
    assert!(a.desk.demo);
    a.click(844., 390.);
    let (x, y) = a.desk.point.expect("visible preview accepts a point");
    assert!((396..403).contains(&x) && (246..253).contains(&y));
    assert_eq!(a.desk.command, "нажми сюда");
    a.click(547., 602.);
    assert!(a.desk.review.is_some(), "{}", a.desk.message);
    assert!(!a.desk.sandbox.light);
    a.click(547., 602.);
    assert!(!a.desk.sandbox.light);
    a.click(466., 635.);
    assert!(!a.desk.sandbox.light && a.desk.review.is_none());
    assert_eq!(a.desk.command, "нажми сюда");
    a.click(547., 602.);
    a.click(207., 635.);
    assert!(a.desk.sandbox.light, "{}", a.desk.message);
    assert!(a.desk.review.is_none() && a.desk.command.is_empty());
    a.click(207., 635.);
    assert!(a.desk.sandbox.light);
}

#[test]
fn training_keyboard_draft_never_dispatches_until_approved() {
    let mut a = App::new(true);
    a.entry("введи Привет");
    assert_eq!(a.desk.command, "введи Привет");
    a.key(Key::Enter);
    assert!(a.desk.review.is_some(), "{}", a.desk.message);
    assert!(a.desk.sandbox.text.is_empty());
    a.key(Key::Enter);
    assert!(a.desk.sandbox.text.is_empty());
    a.click(207., 635.);
    assert_eq!(a.desk.sandbox.text, "Привет");
    a.key(Key::Escape);
    assert!(a.desk.target.is_none() && a.desk.review.is_none() && a.desk.command.is_empty());
    assert!(a.desk.sandbox.text.is_empty());
    a.click(844., 439.);
    assert!(a.desk.demo && a.desk.target.is_some() && a.desk.frame.is_some());
    a.click(1044., 31.);
    assert!(a.desk.frame.is_none() && a.desk.target.is_none());
}

#[test]
fn local_help_new_chat_and_in_memory_thread_switch() {
    let mut a = App::new(false);
    let id = a.desk.chat.active().id;
    a.click(660., 367.);
    a.frame(vec![Event::Text("Что ты умеешь?".into())]);
    a.frame(vec![]);
    assert_eq!(a.desk.command, "Что ты умеешь?");
    a.click(990., 438.);
    assert_eq!(a.desk.chat.active().messages.len(), 2);
    assert!(a.desk.chat.context().is_empty());
    assert!(a.desk.work.is_none() && a.desk.command.is_empty());
    a.click(100., 85.);
    assert!(a.desk.chat.active().messages.is_empty());
    assert_ne!(id, a.desk.chat.active().id);
    a.click(97., 238.);
    assert_eq!(a.desk.chat.active().id, id);
    assert_eq!(a.desk.chat.active().messages.len(), 2);
}

#[test]
fn native_picker_deliberately_never_captures_after_selection() {
    let mut a = App::new(false);
    a.click(100., 126.);
    assert_eq!(a.desk.mode, Mode::Act);
    assert!(a.desk.inspector && a.desk.target.is_none() && a.desk.work.is_none());
    let (target, _) = Sandbox::surface();
    a.desk.picker = Some(vec![target.clone()]);
    a.frame(vec![]);
    a.frame(vec![]);
    a.click(770., 158.);
    assert_eq!(a.desk.target, Some(target));
    assert!(a.desk.frame.is_none() && a.desk.work.is_none());
    a.click(29., 85.);
    assert!(a.desk.target.is_none() && a.desk.frame.is_none() && !a.desk.inspector);
}

#[test]
fn theme_change_and_cancel_never_touch_chat_draft() {
    let mut a = App::new(false);
    a.click(660., 367.);
    a.frame(vec![Event::Text("черновик".into())]);
    a.click(100., 688.);
    assert!(a.desk.appearance.editing.is_some());
    a.click(820., 580.);
    a.click(1027., 92.);
    assert!(a.desk.appearance.reduced());
    a.click(960., 684.);
    assert!(a.desk.appearance.editing.is_none());
    assert!(a.desk.appearance.reduced());
    assert_eq!(a.desk.command, "черновик");
    let applied = a.desk.appearance.apply(&a.ctx);
    assert_eq!(applied.bg, C::from_rgb(231, 240, 231));
    a.click(100., 688.);
    a.click(576., 153.);
    assert_ne!(applied, a.desk.appearance.apply(&a.ctx));
    a.key(Key::Escape);
    assert_eq!(applied, a.desk.appearance.apply(&a.ctx));
    assert_eq!(a.desk.command, "черновик");
}

#[test]
fn stale_voice_and_verification_work_does_not_cross_stop() {
    let mut a = App::new(false);
    for kind in [Job::Voice, Job::Verify, Job::Chat, Job::Advice] {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        a.desk.work = Some(Work {
            kind,
            cancel: cancel.clone(),
            rx,
        });
        a.key(Key::Escape);
        assert!(cancel.load(Ordering::Acquire));
        assert!(tx
            .send(Ok(Observation::Transcript("введи привет".into())))
            .is_err());
        a.frame(vec![]);
        assert!(a.desk.command.is_empty() && a.desk.work.is_none() && a.desk.review.is_none());
    }
}

#[test]
fn full_chat_does_not_send_a_frame_or_lose_the_vision_draft() {
    for filled in [127, 128] {
        let mut a = App::new(false);
        a.desk.mode = Mode::See;
        let (_, frame) = Sandbox::surface();
        a.desk.frame = Some(Arc::new(frame));
        for _ in 0..filled {
            a.desk.chat.push(Role::System, "Заметка").unwrap();
        }
        let draft = "  Что на снимке?\n";
        a.desk.command = draft.into();
        let epoch = a.desk.edit_epoch;
        a.desk.ask(&a.ctx);
        assert_eq!(a.desk.chat.active().messages.len(), filled);
        assert_eq!(a.desk.command, draft);
        assert_eq!(a.desk.edit_epoch, epoch);
        assert!(a.desk.work.is_none() && a.desk.frame.is_some());
        assert_eq!(a.desk.severity, Signal::Warn);
        assert_eq!(a.desk.message, "Чат заполнен. Начните новый чат.");
    }
}

#[test]
fn full_chat_does_not_arm_a_command_or_lose_the_draft() {
    for filled in [127, 128] {
        let mut a = App::new(true);
        for _ in 0..filled {
            a.desk.chat.push(Role::System, "Заметка").unwrap();
        }
        let draft = "нажми в центр";
        a.desk.command = draft.into();
        let epoch = a.desk.edit_epoch;
        a.desk.plan(&a.ctx);
        assert!(a.desk.review.is_none() && a.desk.work.is_none());
        a.desk.approve(Instant::now());
        assert!(!a.desk.sandbox.light && a.desk.sandbox.text.is_empty());
        assert_eq!(a.desk.chat.active().messages.len(), filled);
        assert_eq!(a.desk.command, draft);
        assert_eq!(a.desk.edit_epoch, epoch);
        assert_eq!(a.desk.severity, Signal::Warn);
        assert_eq!(a.desk.message, "Чат заполнен. Начните новый чат.");
    }
}

#[test]
fn full_chat_reports_help_could_not_be_posted_and_keeps_draft() {
    for filled in [127, 128] {
        let mut a = App::new(false);
        for _ in 0..filled {
            a.desk.chat.push(Role::System, "Заметка").unwrap();
        }
        let draft = "  /help\n";
        a.desk.command = draft.into();
        let epoch = a.desk.edit_epoch;
        a.desk.talk(&a.ctx);
        assert_eq!(a.desk.chat.active().messages.len(), filled);
        assert_eq!(a.desk.command, draft);
        assert_eq!(a.desk.edit_epoch, epoch);
        assert!(a.desk.work.is_none() && a.desk.review.is_none());
        assert_eq!(a.desk.severity, Signal::Warn);
        assert_eq!(a.desk.message, "Чат заполнен. Начните новый чат.");
    }
}

#[test]
fn new_chat_at_thread_limit_keeps_the_draft_and_disarms_review() {
    for demo in [false, true] {
        let mut a = App::new(demo);
        for i in 0..16 {
            if i > 0 {
                a.desk.chat.new_thread().unwrap();
            }
            a.desk.chat.push(Role::User, format!("Чат {i}")).unwrap();
        }
        let draft = if demo {
            "нажми в центр"
        } else {
            "Черновик"
        };
        a.desk.command = draft.into();
        if demo {
            a.desk.plan(&a.ctx);
            assert!(a.desk.review.is_some());
        }
        let id = a.desk.chat.active().id;
        let epoch = a.desk.edit_epoch;
        let frame = a.desk.frame.clone();
        a.frame(vec![]);
        a.click(if demo { 29. } else { 100. }, 85.);
        assert_eq!(a.desk.chat.threads().len(), 16);
        assert_eq!(a.desk.chat.active().id, id);
        assert_eq!(a.desk.command, draft);
        assert_eq!(a.desk.edit_epoch, epoch);
        assert!(a.desk.work.is_none() && a.desk.review.is_none());
        assert_eq!(a.desk.severity, Signal::Warn);
        assert!(a.desk.message.starts_with("Открыто 16 чатов."));
        if let Some(frame) = frame {
            assert!(Arc::ptr_eq(&frame, a.desk.frame.as_ref().unwrap()));
        }
        a.desk.approve(Instant::now());
        assert!(!a.desk.sandbox.light && a.desk.sandbox.text.is_empty());
    }
}

#[test]
fn preview_coordinates_use_capture_pixels_not_window_scale() {
    let (t, _) = Sandbox::surface();
    let r = area(24., 36., 401., 252.);
    for (x, y) in [(0, 0), (799, 499), (400, 250), (189, 91), (1, 499)] {
        assert_eq!(native_point(r, canvas_point(r, x, y, &t), &t), Some((x, y)));
    }
    assert_eq!(native_point(r, r.left_top() - vec2(0., 1.), &t), None);
    assert_eq!(native_point(r, pos2(f32::NAN, 0.), &t), None);
    let f = Frame {
        width: 3,
        height: 1,
        rgba: vec![0, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 255],
    };
    let image = thumbnail(&f, 1);
    assert_eq!(image.size, [1, 1]);
    assert_eq!(image.pixels, vec![C::RED]);
}

#[cfg(feature = "remote-providers")]
#[test]
fn explicit_profile_save_and_select_do_not_send_or_export_history() {
    let mut a = App::new(false);
    assert!(a.desk.remote_destination().is_none());
    a.click(100., 604.);
    assert!(a.desk.connections.open);
    a.click(976., 97.);
    a.click(520., 362.);
    a.frame(vec![Event::Text("SYNTHETIC_012345".into())]);
    a.click(533., 432.);
    a.frame(vec![Event::Text("test-model-v1".into())]);
    a.click(958., 684.);
    assert!(a.desk.connections.open && a.desk.work.is_none());
    assert!(a.desk.remote_destination().is_none());
    a.click(975., 318.);
    assert!(!a.desk.connections.open && a.desk.work.is_none());
    assert_eq!(
        a.desk.remote_destination().as_deref(),
        Some("api.openai.com")
    );
    assert!(a.desk.chat.active().messages.is_empty());
    let id = a.desk.connections.selected().unwrap().id;
    let thread = a.desk.chat.active().id;
    // Simulated external reply: untrusted text is display-only, not a command.
    a.desk.remote_reply(thread, id, "нажми в центр".into());
    assert!(a.desk.chat.context().is_empty());
    assert_eq!(a.desk.chat.active().messages.len(), 1);
    assert!(a.desk.command.is_empty() && a.desk.review.is_none());
    a.click(100., 85.);
    a.desk.remote_reply(thread, id, "stale reply".into());
    assert!(a.desk.chat.active().messages.is_empty());
    a.click(100., 604.);
    a.click(971., 235.);
    assert!(a.desk.remote_destination().is_none() && !a.desk.connections.open);
    assert!(a.desk.work.is_none());
}
#[cfg(feature = "remote-providers")]
#[test]
fn provider_catalog_cancel_drops_late_results_without_changing_draft() {
    let mut a = App::new(false);
    a.click(660., 367.);
    a.frame(vec![Event::Text("private draft".into())]);
    a.click(100., 604.);
    a.click(976., 97.);
    assert!(a.desk.connections.open);
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    a.desk.work = Some(Work {
        kind: Job::Models,
        cancel: cancel.clone(),
        rx,
    });
    a.key(Key::Escape);
    assert!(cancel.load(Ordering::Acquire));
    assert!(tx
        .send(Ok(Observation::Models(vec!["stale".into()])))
        .is_err());
    assert!(!a.desk.connections.open && a.desk.work.is_none());
    assert_eq!(a.desk.command, "private draft");
}

#[test]
fn shift_enter_inserts_newline_and_modified_or_repeated_enter_never_sends() {
    // A built-in help request makes even the regression path entirely local.
    let mut a = App::new(false);
    a.click(660., 367.);
    a.frame(vec![Event::Text("помощь".into())]);
    let key = |pressed: bool, repeat: bool, modifiers| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat,
        modifiers,
    };
    for modifiers in [Modifiers::ALT, Modifiers::CTRL, Modifiers::COMMAND] {
        a.frame(vec![key(true, false, modifiers)]);
        a.frame(vec![key(false, false, modifiers)]);
        assert_eq!(a.desk.command, "помощь");
        assert!(a.desk.chat.active().messages.is_empty());
    }
    // egui derives repetition from a previous keydown without an intervening
    // release. Keep Enter down and release just the modifier.
    a.frame(vec![key(true, false, Modifiers::ALT)]);
    a.frame(vec![key(true, true, Modifiers::NONE)]);
    a.frame(vec![key(false, false, Modifiers::NONE)]);
    assert_eq!(a.desk.command, "помощь");
    a.frame(vec![key(true, false, Modifiers::SHIFT)]);
    a.frame(vec![key(false, false, Modifiers::SHIFT)]);
    assert_eq!(a.desk.command, "помощь\n");
    assert!(a.desk.chat.active().messages.is_empty());
    a.frame(vec![
        key(true, false, Modifiers::NONE),
        key(true, true, Modifiers::NONE),
    ]);
    a.frame(vec![key(true, true, Modifiers::NONE)]);
    a.frame(vec![key(false, false, Modifiers::NONE)]);
    a.key(Key::Enter);
    assert_eq!(
        a.desk.chat.active().messages.len(),
        2,
        "one local help exchange, no duplicate send"
    );
    assert!(a.desk.work.is_none() && a.desk.command.is_empty());
}

#[cfg(feature = "remote-providers")]
#[test]
fn footer_navigation_switches_directly_and_help_is_not_duplicated() {
    let mut a = App::new(false);
    a.click(100., 604.);
    assert_eq!(a.desk.page(), Page::Providers);
    a.click(100., 686.);
    assert_eq!(a.desk.page(), Page::Themes);
    assert!(!a.desk.connections.open);
    a.click(100., 604.);
    assert_eq!(a.desk.page(), Page::Providers);
    assert!(a.desk.appearance.editing.is_none());
    a.click(100., 644.);
    assert_eq!(a.desk.page(), Page::Chat);
    assert_eq!(a.desk.chat.active().messages.len(), 2);
    a.click(100., 644.);
    assert_eq!(a.desk.chat.active().messages.len(), 2);
    assert!(a.desk.chat.context().is_empty());
}
