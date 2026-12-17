//! Exercise the real agent workspace on an in-memory egui context. Never start a
//! desktop worker, access credentials, open a microphone or send a request.
use super::*;
use egui::{Event, Key, Modifiers, PointerButton, RawInput};

mod motion;

struct Workspace {
    ctx: Context,
    pilot: Pilot,
    size: [f32; 2],
    time: f64,
}

impl Workspace {
    fn new() -> Self {
        let ctx = Context::default();
        crate::ui::init_agent_test_fonts(&ctx);
        // No real native handle. Even an unintended start would fail closed.
        let mut pilot = Pilot::with_context(&ctx, 0);
        pilot.reduced = true;
        let mut a = Self {
            ctx,
            pilot,
            size: [1200., 760.],
            time: 0.,
        };
        a.frame(vec![]);
        a.frame(vec![]);
        a
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.05;
        self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size.into())),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ctx| self.pilot.draw_frame(ctx),
        )
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.frame(vec![]);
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

    fn completed(&mut self, number: usize, result: Result<String>) {
        self.pilot.goal = format!("Задача {number}");
        self.pilot.started = Instant::now();
        let (tx, rx) = mpsc::channel();
        self.pilot.active = Some(rx);
        tx.send(Update::Applied("Проверка".to_owned())).unwrap();
        tx.send(Update::Finish(result)).unwrap();
        self.frame(vec![]);
    }
}

#[test]
fn dock_returns_to_conversation_before_compositor_has_resized() {
    let mut a = Workspace::new();
    a.size = SIZE;
    a.completed(1, Ok("Ответ модели · готово".to_owned()));
    assert!(a.pilot.page == Page::Review);
    assert_eq!(a.pilot.current, Some(0));
    assert_eq!(a.pilot.entries[0].log, ["Проверка"]);
    assert_eq!(a.pilot.entries[0].answer(), "готово");
    assert_eq!(a.pilot.entries[0].summary().0, "Завершено");
    assert!(a.pilot.goal.is_empty());
    assert!(a.pilot.active.is_none());
    for size in [
        [494., 296.],
        [620., 400.],
        [790., 600.],
        [1200., 760.],
        [1680., 1050.],
    ] {
        a.size = size;
        a.frame(vec![]);
        a.frame(vec![]);
        assert!(a.pilot.page == Page::Review);
        assert!(a.pilot.active.is_none());
    }
    a.completed(2, Ok("Продолжите вручную · нужен вход".to_owned()));
    assert_eq!(a.pilot.entries[0].summary().0, "Нужна помощь");
    a.completed(3, Err(STOP.to_owned()));
    assert_eq!(a.pilot.entries[0].summary().0, "Прервано");
}

#[test]
fn history_eviction_keeps_back_and_forward_valid() {
    let mut a = Workspace::new();
    for i in 1..=20 {
        a.completed(i, Ok(i.to_string()));
    }
    a.pilot.open_entry(19);
    a.completed(21, Ok("21".to_owned()));
    assert_eq!(a.pilot.entries.len(), 20);
    assert_eq!(a.pilot.entries[0].goal, "Задача 21");
    assert_eq!(a.pilot.entries[19].goal, "Задача 2");
    assert!(a.pilot.forward.is_empty());
    for _ in 0..25 {
        a.key(Key::ArrowLeft, Modifiers::ALT);
        if a.pilot.page == Page::Review {
            assert!(a.pilot.current.is_some_and(|i| i < a.pilot.entries.len()));
        }
    }
    for _ in 0..25 {
        a.key(Key::ArrowRight, Modifiers::ALT);
    }
    assert_eq!(a.pilot.current, Some(0));
}

#[test]
fn search_ctrl_enter_cannot_submit_underlying_draft_and_escape_cancels_consent() {
    let mut a = Workspace::new();
    a.key(Key::N, Modifiers::COMMAND);
    a.frame(vec![Event::Text("Несохранённая задача".into())]);
    assert_eq!(a.pilot.goal, "Несохранённая задача");
    a.key(Key::K, Modifiers::COMMAND);
    a.frame(vec![Event::Text("zzz".into())]);
    assert_eq!(a.pilot.query, "zzz");
    a.key(Key::Enter, Modifiers::COMMAND);
    assert!(!a.pilot.permission);
    a.key(Key::Escape, Modifiers::NONE);
    assert!(!a.pilot.searching);
    a.click(500., 685.);
    a.key(Key::Enter, Modifiers::COMMAND);
    assert!(a.pilot.permission);
    a.frame(vec![Event::Text("подмена".into())]);
    a.key(Key::N, Modifiers::COMMAND);
    assert_eq!(a.pilot.goal, "Несохранённая задача");
    assert!(a.pilot.permission);
    a.key(Key::Escape, Modifiers::NONE);
    assert!(!a.pilot.permission && !a.pilot.consent && a.pilot.active.is_none());
    assert_eq!(a.pilot.goal, "Несохранённая задача");
}

#[test]
fn settings_and_narrow_details_return_to_unmodified_draft() {
    let mut a = Workspace::new();
    a.size = [790., 600.];
    a.pilot.goal = "Проверка".into();
    a.frame(vec![]);
    a.key(Key::Comma, Modifiers::COMMAND);
    assert!(a.pilot.page == Page::General);
    a.pilot.navigate(Page::Appearance);
    a.pilot.navigate(Page::Control);
    a.key(Key::Escape, Modifiers::NONE);
    assert!(a.pilot.page == Page::Welcome);
    a.click(764., 59.);
    assert!(a.pilot.inspector);
    a.click(660., 430.);
    assert!(!a.pilot.inspector);
    assert_eq!(a.pilot.goal, "Проверка");
    assert!(!a.pilot.permission);
}

#[test]
fn losing_visibility_disarms_an_already_visible_review() {
    let mut a = Workspace::new();
    let (_tx, rx) = mpsc::channel();
    a.pilot.active = Some(rx);
    a.size = SIZE;
    let shown = Arc::new(AtomicBool::new(false));
    a.pilot.review = Some(Review {
        shown: shown.clone(),
        what: "Проверка".into(),
        why: "Только тест".into(),
        preview: a.ctx.load_texture(
            "fixture",
            egui::ColorImage::new([160, 90], WHITE),
            Default::default(),
        ),
        point: Some([0.3, 0.3]),
        end: None,
    });
    a.frame(vec![]);
    assert!(shown.load(Ordering::Acquire));
    a.size = [300., 170.];
    a.frame(vec![]);
    assert!(!shown.load(Ordering::Acquire));
    assert!(a.pilot.stop.load(Ordering::Acquire));
}

#[test]
fn pending_dictation_drops_after_navigation_or_typing() {
    let mut a = Workspace::new();
    a.pilot.goal = "Черновик".into();
    let (tx, rx) = mpsc::channel();
    a.pilot.speech = Some(rx);
    a.pilot.navigate(Page::Settings);
    assert!(a.pilot.stop.load(Ordering::Acquire));
    assert!(tx.send(Ok("Старый текст".into())).is_err());
    a.pilot.navigate(Page::Compose);
    a.frame(vec![]);
    assert_eq!(a.pilot.goal, "Черновик");
    let (tx, rx) = mpsc::channel();
    a.pilot.stop = Arc::new(AtomicBool::new(false));
    a.pilot.speech = Some(rx);
    a.pilot.focus_input = true;
    a.frame(vec![]);
    a.frame(vec![Event::Text("!".into())]);
    assert!(a.pilot.stop.load(Ordering::Acquire));
    assert!(tx.send(Ok("Старый текст".into())).is_err());
    assert!(a.pilot.goal.contains('!'));
}

#[test]
fn fresh_draft_undo_cannot_recover_the_previous_task() {
    let mut a = Workspace::new();
    a.key(Key::N, Modifiers::COMMAND);
    a.frame(vec![Event::Text("Прошлое задание".into())]);
    a.frame(vec![]);
    a.key(Key::N, Modifiers::COMMAND);
    a.key(Key::Z, Modifiers::COMMAND);
    assert!(a.pilot.goal.is_empty());
}

#[test]
fn background_disarms_unconfirmed_action_and_voice() {
    let mut a = Workspace::new();
    let (_tx, rx) = mpsc::channel();
    a.pilot.speech = Some(rx);
    a.pilot.permission = true;
    a.pilot.consent = true;
    a.pilot.goal = "Черновик".into();
    a.pilot.disarm_background();
    assert!(a.pilot.stop.load(Ordering::Acquire));
    assert!(a.pilot.speech.is_none());
    assert!(!a.pilot.permission && !a.pilot.consent);
    assert_eq!(a.pilot.goal, "Черновик");
}

mod favorites;
