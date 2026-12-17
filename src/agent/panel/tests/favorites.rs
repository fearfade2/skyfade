//! User-visible favorites tests on a real egui workspace. No file, device,
//! microphone, credential service, network or live window is accessed.
use super::*;

fn text_rect(app: &mut Workspace, label: &str) -> Rect {
    for _ in 0..3 {
        app.frame(vec![]);
    }
    let out = app.frame(vec![]);
    out.shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                let r = Rect::from_min_size(t.pos, t.galley.size());
                s.clip_rect.contains(r.center()).then_some(r)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing visible label: {label}"))
}

fn click_label(app: &mut Workspace, label: &str) {
    let at = text_rect(app, label).center();
    app.click(at.x, at.y)
}

fn assert_inert(app: &Workspace) {
    assert!(!app.pilot.consent && !app.pilot.permission);
    assert!(app.pilot.active.is_none() && app.pilot.speech.is_none());
    assert!(app.pilot.review.is_none());
}

#[test]
fn desktop_favorites_round_trip_through_visible_controls_only_prefills() {
    let mut a = Workspace::new();
    a.key(Key::N, Modifiers::COMMAND);
    let goal = "Сверь время";
    a.frame(vec![Event::Text(goal.into())]);
    assert_eq!(a.pilot.goal, goal);
    a.pilot.nav = true;
    click_label(&mut a, "Избранное");
    assert!(a.pilot.favorites.is_some());
    click_label(&mut a, "Из черновика");
    click_label(&mut a, "Сохранить");
    assert_inert(&a);
    click_label(&mut a, goal);
    assert!(a.pilot.favorites.is_none());
    assert_eq!(a.pilot.goal, goal);
    assert!(!a.pilot.nav);
    assert!(a.pilot.page == Page::Compose);
    assert_inert(&a);
    a.key(Key::Enter, Modifiers::COMMAND);
    assert!(
        a.pilot.permission,
        "focus={:?} pending={} guard={} error={} status={}",
        a.ctx.memory(|m| m.focused()),
        a.pilot.focus_input,
        a.pilot.prefill_guard,
        a.pilot.error,
        a.pilot.status
    );
    a.key(Key::Escape, Modifiers::NONE);
    assert_inert(&a);
}

#[test]
fn compact_template_modal_blocks_underlying_hotkeys_and_keeps_actions_in_view() {
    let mut a = Workspace::new();
    a.size = [590., 360.];
    a.pilot.goal = "Проверка".into();
    a.key(Key::D, Modifiers::COMMAND);
    assert!(a.pilot.favorites.is_some());
    a.key(Key::N, Modifiers::COMMAND);
    a.key(Key::Enter, Modifiers::COMMAND);
    assert_eq!(a.pilot.goal, "Проверка");
    assert_inert(&a);
    click_label(&mut a, "Новый шаблон");
    click_label(&mut a, "Сохранить");
    assert!(a.pilot.favorites.is_some());
    click_label(&mut a, "Отмена");
    a.key(Key::Escape, Modifiers::NONE);
    assert!(a.pilot.favorites.is_none());
    assert_eq!(a.pilot.goal, "Проверка");
    assert_inert(&a);
}

#[test]
fn history_repeat_never_reuses_navigation_or_silently_overwrites_a_draft() {
    let mut a = Workspace::new();
    a.pilot.nav = true;
    a.completed(1, Ok("Ответ модели · Приватный ответ".into()));
    a.pilot.goal = "Не заменять без вопроса".into();
    click_label(&mut a, "Повторить");
    assert!(a.pilot.favorites.is_some());
    assert_eq!(a.pilot.goal, "Не заменять без вопроса");
    click_label(&mut a, "Отмена");
    assert!(a.pilot.favorites.is_none());
    assert_eq!(a.pilot.goal, "Не заменять без вопроса");
    click_label(&mut a, "Повторить");
    click_label(&mut a, "Заменить");
    assert!(a.pilot.favorites.is_none());
    assert_eq!(a.pilot.goal, "Задача 1");
    assert!(!a.pilot.nav);
    assert_inert(&a);
    a.key(Key::Z, Modifiers::COMMAND);
    assert_ne!(a.pilot.goal, "Не заменять без вопроса");
}

#[test]
fn task_bookmark_does_not_save_dialog_or_run_at_open_or_hide() {
    let mut a = Workspace::new();
    a.completed(2, Ok("Ответ модели · Не записывать эту строку".into()));
    click_label(&mut a, "В избранное");
    assert!(a.pilot.favorites.is_some());
    let _ = text_rect(&mut a, "Сохранить");
    assert_inert(&a);
    a.pilot.disarm_background();
    assert!(a.pilot.favorites.is_none());
    assert!(a.pilot.goal.is_empty());
    assert_inert(&a);
}

#[test]
fn hidden_editor_input_and_saved_key_are_rejected_without_overwriting_draft() {
    let mut a = Workspace::new();
    a.pilot.goal = "Проверь sk-just-a-fake-test".into();
    a.key(Key::D, Modifiers::COMMAND);
    click_label(&mut a, "Из черновика");
    let _ = text_rect(
        &mut a,
        "Уберите ключ, пароль или токен из названия и текста.",
    );
    assert!(a.pilot.favorites.is_some());
    assert_eq!(a.pilot.goal, "Проверь sk-just-a-fake-test");
    assert_inert(&a);
}

#[test]
fn shrunken_window_and_tray_navigation_cancel_all_pending_approvals() {
    for tiny in [false, true] {
        let mut a = Workspace::new();
        a.pilot.goal = "Сохранённый черновик".into();
        a.key(Key::D, Modifiers::COMMAND);
        assert!(a.pilot.favorites.is_some());
        a.pilot.permission = true;
        a.pilot.consent = true;
        a.pilot.editing = true;
        #[cfg(feature = "remote-providers")]
        {
            a.pilot.api.confirm_forget = true;
        }
        if tiny {
            a.size = [494., 296.];
            a.frame(vec![]);
            a.size = [1200., 760.];
        } else {
            a.pilot.dismiss_pending(&a.ctx);
            a.pilot.navigate(Page::Settings);
        }
        a.frame(vec![]);
        assert_inert(&a);
        assert!(a.pilot.favorites.is_none());
        assert_eq!(a.pilot.goal, "Сохранённый черновик");
        assert!(!a.pilot.editing);
        #[cfg(feature = "remote-providers")]
        assert!(!a.pilot.api.confirm_forget);
    }
}

#[test]
fn repeating_custom_observation_never_upgrades_to_input_even_after_switching_drafts() {
    let mut a = Workspace::new();
    a.pilot.observe_only = true;
    a.completed(4, Ok("Ответ модели · Приватный ответ".into()));
    assert!(a.pilot.entries[0].observe_only);
    a.pilot.observe_only = false;
    a.pilot.nav = true;
    click_label(&mut a, "Повторить");
    assert_eq!(a.pilot.goal, "Задача 4");
    assert!(a.pilot.observe_only);
    assert!(!a.pilot.nav);
    assert_inert(&a);
    a.key(Key::Enter, Modifiers::COMMAND);
    assert!(a.pilot.permission);
    a.key(Key::Escape, Modifiers::NONE);
    assert_inert(&a);
}

#[test]
fn templates_are_restrictive_by_default_and_cannot_widen_an_existing_read_only_draft() {
    for (toggle_off, old_mode) in [(false, false), (true, false), (true, true)] {
        let mut a = Workspace::new();
        a.size = [590., 360.];
        a.pilot.goal = "Проверяю шаблон".into();
        a.pilot.observe_only = old_mode;
        a.pilot.nav = !old_mode;
        a.key(Key::D, Modifiers::COMMAND);
        click_label(&mut a, "Из черновика");
        let _ = text_rect(
            &mut a,
            "Локально, без шифрования. Не добавляйте ключи и пароли.",
        );
        if toggle_off {
            click_label(&mut a, "Только обзор");
        }
        click_label(&mut a, "Сохранить");
        click_label(&mut a, "Проверяю шаблон");
        assert!(a.pilot.favorites.is_none());
        assert_eq!(a.pilot.observe_only, !toggle_off || old_mode);
        assert!(!a.pilot.nav);
        assert_inert(&a);
    }
}

fn paste_at(a: &mut Workspace, id: &str, text: &str) {
    a.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    a.frame(vec![Event::Paste(text.into())]);
    a.frame(vec![]);
}

#[test]
fn template_editor_rejects_long_pastes_not_just_their_last_character() {
    let mut a = Workspace::new();
    a.size = [590., 360.];
    a.key(Key::D, Modifiers::COMMAND);
    click_label(&mut a, "Новый шаблон");
    let _ = text_rect(&mut a, "Сохранить");
    paste_at(&mut a, "favorite-name", &"Я".repeat(57));
    let _ = text_rect(&mut a, "Название не изменено: максимум 56 символов.");
    paste_at(&mut a, "favorite-name", "Только пример");
    paste_at(&mut a, "favorite-body", &"Ш".repeat(701));
    let _ = text_rect(&mut a, "Текст не добавлен: максимум 700 символов.");
    let _ = text_rect(
        &mut a,
        "Локально, без шифрования. Не добавляйте ключи и пароли.",
    );
    click_label(&mut a, "Сохранить");
    let _ = text_rect(
        &mut a,
        "Введите текст задачи без скрытых символов, до 700 знаков.",
    );
    paste_at(&mut a, "favorite-body", &"Щ".repeat(700));
    click_label(&mut a, "Сохранить");
    click_label(&mut a, "Только пример");
    assert_eq!(a.pilot.goal, "Щ".repeat(700));
    assert_inert(&a);
}

#[test]
fn focus_loss_on_save_cancels_the_click_without_discarding_an_editor_draft() {
    let mut a = Workspace::new();
    a.pilot.goal = "Тест отмены сохранения".into();
    a.key(Key::D, Modifiers::COMMAND);
    click_label(&mut a, "Из черновика");
    let pos = text_rect(&mut a, "Сохранить").center();
    let pointer = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    a.frame(vec![Event::PointerMoved(pos), pointer(true)]);
    a.frame(vec![
        pointer(false),
        Event::WindowFocused(false),
        Event::WindowFocused(true),
    ]);
    let _ = text_rect(&mut a, "Сохранить");
    assert!(a.pilot.favorites.is_some());
    click_label(&mut a, "Сохранить");
    click_label(&mut a, "Тест отмены сохранения");
    assert_inert(&a);
}

#[test]
fn transient_blur_disarms_pending_history_deletion() {
    let mut a = Workspace::new();
    a.completed(7, Ok("Проверка".to_owned()));
    a.pilot.editing = true;
    a.frame(vec![
        Event::WindowFocused(false),
        Event::WindowFocused(true),
    ]);
    assert!(!a.pilot.editing);
    assert_eq!(a.pilot.entries.len(), 1);
    a.pilot.editing = true;
    a.pilot.disarm_background();
    assert!(!a.pilot.editing);
    assert_eq!(a.pilot.entries.len(), 1);
}
