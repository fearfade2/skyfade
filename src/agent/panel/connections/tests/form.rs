//! Real egui interaction tests with in-memory vault and model catalog only.
//! Locate controls by their painted labels instead of fixed pixel positions.
use super::*;
use egui::{Event, Key, Modifiers, PointerButton, RawInput, Rect};

struct Form {
    ctx: Context,
    app: Pilot,
    size: [f32; 2],
    time: f64,
    labels: Vec<(String, Rect)>,
}

impl Form {
    fn new(size: [f32; 2]) -> Self {
        let (ctx, app) = new_client();
        let mut f = Self {
            ctx,
            app,
            size,
            time: 0.,
            labels: vec![],
        };
        f.idle();
        f
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let output = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size.into())),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ctx| self.app.draw_frame(ctx),
        );
        assert!(!output.platform_output.commands.iter().any(|cmd| {
            matches!(cmd, egui::OutputCommand::CopyText(text) if text.contains(TOKEN) || text.contains(OTHER))
        }), "credential reached the clipboard");
        self.labels = output
            .shapes
            .into_iter()
            .filter_map(|s| {
                let egui::Shape::Text(t) = s.shape else {
                    return None;
                };
                let name = t.galley.text().to_owned();
                assert!(
                    !name.contains(TOKEN) && !name.contains(OTHER),
                    "Unmasked API key"
                );
                let r = Rect::from_min_size(t.pos, t.galley.size()).intersect(s.clip_rect);
                (r.width() > 0. && r.height() > 0.).then_some((name, r))
            })
            .collect();
    }
    fn idle(&mut self) {
        self.frame(vec![]);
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
        self.idle();
    }

    fn label(&self, label: &str) -> Rect {
        self.labels
            .iter()
            .rev()
            .find(|(t, _)| t == label)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| {
                panic!(
                    "missing visible label {label:?}; got {:?}",
                    self.labels.iter().map(|(t, _)| t).collect::<Vec<_>>()
                )
            })
    }

    fn click(&mut self, label: &str) {
        let pos = self.label(label).center();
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
        self.idle();
    }

    fn connected(&mut self) {
        save(&self.ctx, &mut self.app, TOKEN);
        assert!(self.app.check_api_binding().is_ok());
        self.idle();
    }
}

#[test]
fn catalog_search_stays_open_for_mouse_typing_and_commits_keyboard_choice() {
    for size in [[790., 600.], [1200., 760.], [1680., 1050.]] {
        let mut f = Form::new(size);
        f.connected();
        f.click("Выбрать модель");
        f.label("Найти по ID");
        f.click("Найти по ID");
        assert!(f.ctx.memory(|m| m.any_popup_open()));
        f.frame(vec![Event::Text("ViSion".into())]);
        f.idle();
        assert_eq!(f.app.api.filter, "ViSion");
        f.label("alpha/vision-a");
        f.label("beta/vision-b");
        assert!(!f.labels.iter().any(|(t, _)| t == "other/text"));
        f.key(Key::ArrowDown);
        f.key(Key::Enter);
        assert_eq!(f.app.provider.model, "beta/vision-b");
        assert!(!f.ctx.memory(|m| m.any_popup_open()));
        assert_eq!(
            f.app.api.saved.as_ref().unwrap().provider.model,
            "beta/vision-b"
        );
        assert!(!f.app.consent && !f.app.permission && f.app.active.is_none());
        assert_eq!(f.app.api.backend.0.lock().unwrap().requests.len(), 1);
    }
}

#[test]
fn catalog_no_match_escape_or_click_does_not_autoselect_first_item() {
    let mut f = Form::new([1200., 760.]);
    f.app.provider.model = "manual/default".into();
    f.connected();
    f.click("Выбрать модель");
    f.frame(vec![Event::Text("no match".into())]);
    f.idle();
    f.label("Нет совпадений");
    f.key(Key::Enter);
    assert_eq!(f.app.provider.model, "manual/default");
    f.key(Key::Escape);
    assert!(f.app.page == Page::Settings && !f.ctx.memory(|m| m.any_popup_open()));
    f.click("Выбрать модель");
    f.click("alpha/vision-a");
    assert_eq!(f.app.provider.model, "alpha/vision-a");
    assert!(!f.app.permission && !f.app.consent);
}

#[test]
fn selected_model_near_virtualized_tail_is_reachable_with_keyboard() {
    let mut f = Form::new([790., 600.]);
    f.app.api.backend.0.lock().unwrap().catalog = (0..1000)
        .map(|i| format!("fixture/vision-{i:04}"))
        .collect();
    f.app.provider.model = "fixture/vision-0998".into();
    f.connected();
    f.click("Выбрать модель");
    f.key(Key::ArrowDown);
    f.label("fixture/vision-0999");
    f.key(Key::Enter);
    assert_eq!(f.app.provider.model, "fixture/vision-0999");
}

#[test]
fn forget_dialog_requires_confirmation_and_preserves_saved_target_on_cancel() {
    let mut f = Form::new([790., 600.]);
    f.connected();
    let original = f.app.api.saved.clone().unwrap();
    f.app.api_destination_changed();
    f.app.provider.endpoint = "https://new.example.com/api/v1".into();
    f.idle();
    f.click("Забыть ключ");
    assert!(f.app.api.confirm_forget);
    f.label("Забыть ключ API?");
    f.label(URL);
    f.key(Key::Escape);
    assert!(!f.app.api.confirm_forget);
    assert_eq!(
        f.app.api.saved.as_ref().unwrap().account(),
        original.account()
    );
    f.click("Забыть ключ");
    f.click("Отмена");
    assert!(f
        .app
        .api
        .backend
        .0
        .lock()
        .unwrap()
        .entries
        .contains_key(&original.account()));
    f.click("Забыть ключ");
    f.click("Забыть ключ");
    settle(&f.ctx, &mut f.app);
    assert!(f.app.api.saved.is_none());
    assert!(f.app.api.backend.0.lock().unwrap().entries.is_empty());
    assert_eq!(f.app.provider.endpoint, "https://new.example.com/api/v1");
}

#[test]
fn unavailable_default_retries_only_explicitly_and_masks_the_draft() {
    let mut f = Form::new([1200., 760.]);
    f.app.api.backend.0.lock().unwrap().vault_error = Some(Error::NoDefault);
    f.click("Вставьте ключ для этого адреса");
    f.frame(vec![Event::Paste(TOKEN.into())]);
    f.click("Сохранить ключ");
    settle(&f.ctx, &mut f.app);
    f.idle();
    f.label("Повторить");
    assert!(f
        .labels
        .iter()
        .any(|(t, _)| t.contains("постоянной связки")));
    assert!(!f
        .labels
        .iter()
        .any(|(t, _)| t.contains("Сохранён в системном")));
    assert!(f.app.api.input.as_str() == TOKEN);
    assert!(f.app.api.backend.0.lock().unwrap().requests.is_empty());
    f.app.api.backend.0.lock().unwrap().vault_error = None;
    f.click("Повторить");
    settle(&f.ctx, &mut f.app);
    f.idle();
    f.label("Сохранён в системном хранилище.");
    assert!(f.app.api.input.is_empty());
    assert_eq!(f.app.api.backend.0.lock().unwrap().requests.len(), 1);
}

#[test]
fn long_model_id_and_bad_status_do_not_force_the_right_edge_offscreen() {
    for reduced in [true, false] {
        let mut f = Form::new([790., 600.]);
        f.app.reduced = reduced;
        // Advance the same egui clock used by the page entrance animation.
        f.time += 0.25;
        f.idle();
        let id = format!("model/{}", "a".repeat(154));
        f.app.api.backend.0.lock().unwrap().catalog = vec![id.clone()];
        f.connected();
        f.click("Выбрать модель");
        let r = f.label(&id);
        assert!(r.right() <= 790. && r.width() <= 395.);
        f.click(&id);
        assert_eq!(f.app.provider.model, id);
        f.label("Забыть ключ");
        f.label("Обновить");
        f.app.api.backend.0.lock().unwrap().list_error =
            Some("HTTP 403 · Проверьте разрешения ключа".into());
        f.click("Обновить");
        settle(&f.ctx, &mut f.app);
        // The full-motion scroll lasts 160 ms; sample after 400 ms.
        for _ in 0..4 {
            f.idle();
        }
        assert!(!f.app.api.reveal_catalog_error);
        assert!(
            f.app.api.catalog_error,
            "expected the refresh operation to fail"
        );
        assert!(
            f.labels.iter().any(|(t, _)| t.contains("HTTP 403")),
            "catalog failure did not scroll into view: {:?}",
            f.labels
        );
        assert_eq!(f.app.provider.model, id);
    }
}

#[test]
fn keyboard_open_does_not_confirm_a_model_and_escape_is_non_destructive() {
    let mut f = Form::new([1200., 760.]);
    f.connected();
    f.click("Выбрать модель");
    f.click("beta/vision-b");
    assert_eq!(f.app.provider.model, "beta/vision-b");
    f.key(Key::Enter);
    assert!(f.ctx.memory(|m| m.any_popup_open()));
    f.label("Найти по ID");
    f.frame(vec![Event::Text("alpha".into())]);
    f.idle();
    assert_eq!(f.app.api.filter, "alpha");
    f.key(Key::Escape);
    assert_eq!(f.app.provider.model, "beta/vision-b");
    assert!(!f.ctx.memory(|m| m.any_popup_open()));
}

#[test]
fn rapid_focus_change_or_escape_cannot_confirm_key_deletion() {
    for cancel in [
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    ] {
        let mut f = Form::new([1200., 760.]);
        f.connected();
        f.click("Забыть ключ");
        let pos = f.label("Забыть ключ").center();
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        f.frame(vec![Event::PointerMoved(pos), pointer(true)]);
        let mut events = cancel;
        events.push(pointer(false));
        f.frame(events);
        f.idle();
        assert!(!f.app.api.confirm_forget && !f.app.api.busy());
        assert_eq!(f.app.api.backend.0.lock().unwrap().entries.len(), 1);
    }
}

#[test]
fn oversize_key_paste_is_rejected_without_truncating_to_a_valid_secret() {
    let mut f = Form::new([1200., 760.]);
    f.click("Вставьте ключ для этого адреса");
    f.frame(vec![Event::Paste("x".repeat(8192))]);
    assert_eq!(f.app.api.input.len(), 1025);
    f.click("Сохранить ключ");
    assert!(f.app.api.bad);
    let io = f.app.api.backend.0.lock().unwrap();
    assert!(io.metadata.is_none() && io.entries.is_empty() && io.requests.is_empty());
}

#[test]
fn masked_field_does_not_copy_or_restore_a_discarded_key() {
    let mut f = Form::new([1200., 760.]);
    f.click("Вставьте ключ для этого адреса");
    f.frame(vec![Event::Paste(TOKEN.into())]);
    f.frame(vec![Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    // The Form::frame clipboard assertion inspects every output command.
    f.frame(vec![Event::Copy]);
    f.app.disarm_background();
    f.idle();
    f.click("Вставьте ключ для этого адреса");
    f.frame(vec![Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    assert!(f.app.api.input.is_empty());
    assert!(f.app.api.backend.0.lock().unwrap().entries.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn status_button_requires_an_explicit_separate_retry_to_save() {
    let mut f = Form::new([1200., 760.]);
    let io = f.app.api.backend.0.clone();
    io.lock().unwrap().vault_error = Some(Error::NoDefault);
    save(&f.ctx, &mut f.app, TOKEN);
    f.idle();
    f.label("Повторить");
    f.label("Проверить хранилище");
    io.lock().unwrap().vault_error = None;
    f.click("Проверить хранилище");
    settle(&f.ctx, &mut f.app);
    f.idle();
    assert_eq!(io.lock().unwrap().status_checks, 1);
    assert!(io.lock().unwrap().entries.is_empty());
    assert!(io.lock().unwrap().requests.is_empty());
    assert!(f.app.api.input.as_str() == TOKEN);
    assert!(f.labels.iter().any(|(t, _)| t.contains("Связка доступна")));
    f.click("Повторить");
    settle(&f.ctx, &mut f.app);
    f.idle();
    assert_eq!(io.lock().unwrap().entries.len(), 1);
    assert_eq!(io.lock().unwrap().requests.len(), 1);
    f.label("Сохранён в системном хранилище.");
}
