//! In-memory consent checks: no valid window handle, desktop, network or key vault.
use super::*;
use egui::{Event, FullOutput, Key, Modifiers, PointerButton, RawInput, Shape};

struct Dialog {
    ctx: Context,
    pilot: Pilot,
    area: Rect,
    scale: f32,
}

impl Dialog {
    fn new(size: [f32; 2], scale: f32) -> Self {
        let ctx = Context::default();
        crate::ui::init_agent_test_fonts(&ctx);
        let mut pilot = Pilot::with_context(&ctx, 0);
        pilot.permission = true;
        pilot.observe_only = true;
        pilot.goal = "Опиши экран".into();
        pilot.reduced = true;
        Self {
            ctx,
            pilot,
            area: Rect::from_min_size(Pos2::ZERO, size.into()),
            scale,
        }
    }

    fn frame(&mut self, events: Vec<Event>, focused: bool) -> FullOutput {
        let mut input = RawInput {
            screen_rect: Some(self.area),
            events,
            focused,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.scale);
        self.ctx.run(input, |ctx| self.pilot.draw_frame(ctx))
    }

    fn button(&mut self) -> Pos2 {
        self.frame(vec![], true);
        self.frame(vec![], true);
        let out = self.frame(vec![], true);
        let modal = self
            .ctx
            .memory(|m| m.area_rect(egui::Id::new("ask-permission")))
            .unwrap();
        assert!(
            self.area.contains_rect(modal),
            "Dialog {modal:?} exceeds {:?}",
            self.area
        );
        for text in [
            self.pilot.capture_notice().as_str(),
            "Отмена",
            "Разрешить и начать",
        ] {
            let r = painted(&out, text).unwrap_or_else(|| panic!("Not painted: {text}"));
            assert!(
                self.area.contains_rect(r),
                "Clipped text: {text} at {r:?} in {:?}",
                self.area
            );
        }
        painted(&out, "Разрешить и начать").unwrap().center()
    }

    fn click(&mut self, pos: Pos2, focused: bool) {
        for pressed in [true, false] {
            self.frame(
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                focused || pressed,
            );
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }],
                true,
            );
        }
    }
}

fn painted(out: &FullOutput, text: &str) -> Option<Rect> {
    out.shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text() == text => {
            let r = Rect::from_min_size(t.pos, t.galley.size());
            assert!(
                s.clip_rect.contains_rect(r),
                "Text clipped: {text} at {r:?}, clip {:?}",
                s.clip_rect
            );
            Some(r)
        }
        _ => None,
    })
}

#[test]
fn one_shot_names_the_recipient_without_suggesting_later_steps() {
    let mut d = Dialog::new([790., 600.], 1.);
    let s = d.pilot.capture_notice();
    assert!(s.contains("один снимок") && s.contains("Локальная модель"));
    assert!(!s.contains("истори"));
    d.button();
    let output = d.frame(vec![], true);
    assert!(painted(&output, "Разрешить один снимок экрана?").is_some());
    d.pilot.permission = false;
    let (_tx, rx) = mpsc::channel();
    d.pilot.active = Some(rx);
    d.area = Rect::from_min_size(Pos2::ZERO, SIZE.into());
    let dock = d.frame(vec![], true);
    assert!(painted(&dock, "Обзор экрана").is_some());
    assert!(painted(&dock, "Шаг 1 из 16").is_none());
}

#[test]
fn clipped_or_unfocused_dialog_cannot_authorize() {
    let mut d = Dialog::new([790., 600.], 1.);
    let at = d.button();
    d.click(at, false);
    assert!(!d.pilot.permission && !d.pilot.error && !d.pilot.consent && d.pilot.active.is_none());
    let mut d = Dialog::new([790., 600.], 1.);
    d.button();
    d.frame(
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        true,
    );
    assert!(!d.pilot.permission && !d.pilot.error && !d.pilot.consent && d.pilot.active.is_none());
    let mut d = Dialog::new([790., 600.], 1.);
    let at = d.button();
    d.area = Rect::from_min_size(Pos2::ZERO, vec2(520., 320.));
    d.click(at, true);
    assert!(!d.pilot.error && !d.pilot.consent && d.pilot.active.is_none());
    for key in [Key::Escape, Key::F9] {
        let mut d = Dialog::new([790., 600.], 1.);
        d.button();
        d.key(key, Modifiers::NONE);
        assert!(
            !d.pilot.permission && !d.pilot.error && !d.pilot.consent && d.pilot.active.is_none()
        );
    }
}

#[test]
fn confirmation_requires_deliberate_input_after_review() {
    let mut d = Dialog::new([790., 600.], 1.);
    let at = d.button();
    let mut button_focused = false;
    for _ in 0..10 {
        d.key(Key::Tab, Modifiers::NONE);
        let focused = d
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| d.ctx.read_response(id));
        if focused.is_some_and(|r| r.rect.contains(at)) {
            button_focused = true;
            break;
        }
    }
    assert!(button_focused, "Confirmation must be keyboard reachable");
    d.key(Key::Enter, Modifiers::COMMAND);
    assert!(d.pilot.permission && !d.pilot.error && d.pilot.active.is_none());
    d.key(Key::Enter, Modifiers::NONE);
    // A real click invokes start, which fails here because the handle is zero.
    assert!(!d.pilot.permission && d.pilot.error && !d.pilot.consent && d.pilot.active.is_none());
}

#[cfg(feature = "remote-providers")]
#[test]
fn long_goal_and_maximum_host_leave_permissions_and_buttons_visible() {
    let host = format!(
        "{}{}.com",
        format!("{}.", "w".repeat(63)).repeat(3),
        "w".repeat(57)
    );
    assert_eq!(host.len(), 253);
    for (size, scale) in [
        ([590., 360.], 1.),
        ([620., 390.], 1.5),
        ([790., 500.], 1.25),
        ([790., 600.], 2.),
        ([1200., 760.], 1.25),
    ] {
        for observe_only in [true, false] {
            let mut d = Dialog::new(size, scale);
            d.pilot.goal = "Ш".repeat(700);
            d.pilot.cloud = true;
            d.pilot.provider.kind = Kind::Custom;
            d.pilot.provider.endpoint = format!("https://{host}/v1");
            d.pilot.observe_only = observe_only;
            d.pilot.nav = !observe_only;
            let info = d.pilot.capture_notice();
            assert!(info.contains(&host) && info.contains("плату"));
            assert_eq!(info.contains("На каждом шаге"), !observe_only);
            let at = d.button();
            d.click(at, true);
            assert!(
                !d.pilot.permission
                    && d.pilot.error
                    && !d.pilot.consent
                    && d.pilot.active.is_none(),
                "No working button at {size:?}, {scale}, observer={observe_only}"
            );
        }
    }
}
