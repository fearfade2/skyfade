use super::*;

#[test]
fn focused_idle_draft_keeps_a_steady_caret_without_a_repaint_timer() {
    let mut a = Workspace::new();
    a.pilot.reduced = false;
    a.key(Key::N, Modifiers::COMMAND);
    a.frame(vec![Event::Text("Черновик".into())]);
    assert!(a.ctx.style().visuals.text_cursor.blink);
    a.time += 4.;
    for _ in 0..6 {
        a.frame(vec![]);
    }
    assert!(!a.ctx.style().visuals.text_cursor.blink);
    assert!(a.ctx.memory(|m| m.has_focus(egui::Id::new("draft"))));
    let output = a.frame(vec![]);
    assert_eq!(
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );
    a.frame(vec![Event::Text("!".into())]);
    assert!(a.ctx.style().visuals.text_cursor.blink);
    assert!(a.pilot.goal.contains('!'));
    a.pilot.reduced = true;
    a.frame(vec![Event::Text("?".into())]);
    assert!(!a.ctx.style().visuals.text_cursor.blink);
}

#[test]
fn escape_dismisses_a_persisted_overlay_before_the_draft_can_submit() {
    for reduced in [true, false] {
        let mut a = Workspace::new();
        a.size = [790., 600.];
        a.pilot.reduced = reduced;
        a.pilot.display_prefs.inspector = 1;
        a.pilot.goal = "Черновик".into();
        a.pilot.focus_input = true;
        for _ in 0..8 {
            a.frame(vec![]);
        }
        assert!(a.pilot.inspector && !a.pilot.inspector_manual);
        a.key(Key::Enter, Modifiers::COMMAND);
        assert!(!a.pilot.permission);
        a.key(Key::Escape, Modifiers::NONE);
        for _ in 0..8 {
            a.frame(vec![]);
        }
        assert!(!a.pilot.inspector && a.pilot.inspector_manual);
        assert!(a.ctx.memory(|m| m.has_focus(egui::Id::new("draft"))));
        assert_eq!(a.pilot.goal, "Черновик");
        assert!(!a.pilot.permission && a.pilot.active.is_none());
    }
}

#[test]
fn search_and_finishing_a_task_do_not_reveal_collapsed_history() {
    let mut a = Workspace::new();
    a.pilot.show_recent = false;
    a.pilot.display_prefs.show_recents = false;
    a.key(Key::K, Modifiers::COMMAND);
    a.frame(vec![Event::Text("Фильтр".into())]);
    assert!(a.pilot.searching);
    assert!(!a.pilot.show_recent);
    a.key(Key::Comma, Modifiers::COMMAND);
    assert!(!a.pilot.searching && !a.pilot.focus_search && a.pilot.query.is_empty());
    a.key(Key::Escape, Modifiers::NONE);
    assert!(a.pilot.page == Page::Welcome);
    a.completed(1, Ok("Готово".to_owned()));
    assert!(!a.pilot.show_recent);
    assert!(a.pilot.page == Page::Review);
}

#[test]
fn closing_search_or_rail_cancels_pending_clear_without_erasing_history() {
    let mut a = Workspace::new();
    a.completed(1, Ok("Готово".to_owned()));
    a.pilot.editing = true;
    a.key(Key::Escape, Modifiers::NONE);
    assert!(!a.pilot.editing);
    a.pilot.editing = true;
    a.key(Key::K, Modifiers::COMMAND);
    assert!(!a.pilot.editing && a.pilot.searching);
    a.key(Key::B, Modifiers::COMMAND);
    assert!(a.pilot.collapsed && !a.pilot.searching && !a.pilot.focus_search);
    assert_eq!(a.pilot.entries.len(), 1);
}

#[test]
fn quit_uses_press_modifiers_not_the_end_of_the_frame() {
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    for (on_event, at_end, focused, exits) in [
        (ctrl, Modifiers::NONE, true, true),
        (Modifiers::NONE, ctrl, true, false),
        (ctrl | Modifiers::ALT, ctrl, true, false),
        (ctrl, ctrl, false, false),
    ] {
        let mut a = Workspace::new();
        let events = [true, false].map(|pressed| Event::Key {
            key: Key::Q,
            physical_key: Some(Key::Q),
            pressed,
            repeat: false,
            modifiers: if pressed { on_event } else { at_end },
        });
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, a.size.into())),
            events: events.into(),
            focused,
            modifiers: at_end,
            time: Some(a.time + 0.05),
            ..Default::default()
        };
        let _ = a.ctx.run(input, |ctx| a.pilot.draw_frame(ctx));
        assert_eq!(a.pilot.closing, exits, "{on_event:?} -> {at_end:?}");
        assert_eq!(a.pilot.exit_requested, exits);
    }
}
