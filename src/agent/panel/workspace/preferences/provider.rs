//! Connection settings: one destination-bound key, an explicit model
//! selector, and no inferred credentials, permissions or paid probes.
use super::*;
use crate::{agent::panel::connections::VaultState, providers::validate_base};

fn feedback(ui: &mut Ui, message: &str, bad: bool, reveal: bool) {
    if !message.is_empty() {
        ui.add_space(9.);
        let message = ui.add(
            egui::Label::new(
                Text::new(message)
                    .size(13.)
                    .color(if bad { PINK } else { CAPTION }),
            )
            .wrap(),
        );
        if reveal && !ui.clip_rect().contains_rect(message.rect) {
            // Scroll once on a new failure, never fight the user's own scrolling.
            let motion = if ui.style().animation_time == 0. {
                egui::style::ScrollAnimation::none()
            } else {
                egui::style::ScrollAnimation::duration(0.16)
            };
            ui.scroll_to_rect_animation(
                message.rect.expand2(vec2(0., 26.)),
                Some(Align::Center),
                motion,
            );
        }
        ui.add_space(6.);
    }
}

fn input(
    ui: &mut Ui,
    r: Rect,
    name: &str,
    value: &mut String,
    hint: &str,
    limit: usize,
    secret: bool,
) -> bool {
    let id = ui.id().with(name);
    let focus = ui.memory(|m| m.has_focus(id));
    let active = motion(ui, id.with("focus"), focus, 0.15);
    ui.painter().rect_filled(r, 8, FIELD);
    ui.painter().rect_stroke(
        r,
        8,
        (1., OUTLINE.lerp_to_gamma(DIM, active)),
        StrokeKind::Inside,
    );
    let mut editor = region(ui, r, name);
    let response = editor.put(
        r,
        egui::TextEdit::singleline(value)
            .id(id)
            .password(secret)
            // Keep one extra character, so a too-long paste always fails
            // validation rather than silently accepting a truncated key/URL.
            .char_limit(limit + 1)
            .frame(false)
            .vertical_align(Align::Center)
            .font(font(13., false))
            .text_color(WHITE)
            .margin(egui::Margin::symmetric(10, 4))
            .hint_text(Text::new(hint).size(13.).color(DIM))
            .desired_width((r.width() - 20.).max(40.)),
    );
    // Masking alone leaves old credentials in the text editor's undo stack.
    if secret {
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state.clear_undoer();
            state.store(ui.ctx(), id);
        }
    }
    response.changed()
}

fn field_width(ui: &Ui) -> f32 {
    let width = ui.available_width();
    if width < 440. {
        width
    } else {
        (width * 0.62).clamp(250., 366.)
    }
}

fn button_pair(rect: Rect, second: f32) -> (Rect, Rect) {
    let right = rect.with_min_x(rect.right() - second);
    (rect.with_max_x(right.left() - 8.), right)
}

impl Pilot {
    pub(super) fn cloud_fields(&mut self, ui: &mut Ui) {
        let names = Kind::ALL.map(Kind::label);
        let provider_note = if self.provider.kind == Kind::Custom {
            let bare = validate_base(self.provider.kind, &self.provider.endpoint)
                .is_ok_and(|base| !base.trim_start_matches("https://").contains('/'));
            if bare {
                "Адрес без пути. Если в документации есть /v1, добавьте его к адресу."
            } else {
                "Укажите базовый адрес из документации провайдера."
            }
        } else {
            self.provider.kind.endpoint()
        };
        let button = setting(ui, "Провайдер", provider_note, 163.);
        if let Some(i) = select(ui, button, "Провайдер", self.provider.kind.label(), &names)
        {
            if Kind::ALL[i] != self.provider.kind {
                self.api_destination_changed();
                self.provider.kind = Kind::ALL[i];
                self.provider.endpoint = self.provider.kind.endpoint().into();
                self.provider.model.clear();
            }
        }
        let custom = self.provider.kind == Kind::Custom;
        if custom {
            let at = setting(ui, "Адрес API", "", field_width(ui));
            if input(
                ui,
                at,
                "Адрес API",
                &mut self.provider.endpoint,
                "https://example.com/v1",
                320,
                false,
            ) {
                self.api_destination_changed();
            }
        }

        let matches = self.api.matches(&self.provider);
        let active = matches && !self.secret.is_empty();
        let other_key = !matches && self.api.vault == VaultState::Present;
        if active && !self.api.editing_key {
            let row = setting(ui, "Ключ API", "Сохранён в системном хранилище.", 226.);
            let (change, forget) = button_pair(row, 117.);
            if small_button(ui, change, "Заменить") {
                self.api.editing_key = true;
                self.api.clear_notice();
            }
            if small_button(ui, forget, "Забыть ключ") {
                self.api.confirm_forget = true;
            }
        } else {
            if let Some(saved) = &self.api.saved {
                if !active && self.api.vault != VaultState::Missing {
                    let note = if matches {
                        if self.api.vault == VaultState::Present {
                            "Ключ хранится в системе. Подключите его для обновления списка моделей."
                                .to_string()
                        } else {
                            "Запомнен только адрес. Наличие ключа в системе не подтверждено."
                                .to_string()
                        }
                    } else {
                        format!(
                            "Новый ключ не заменит ключ другого адреса: {}",
                            saved.provider.endpoint
                        )
                    };
                    let row = setting(ui, "Привязка ключа", &note, 241.);
                    let (connect, forget) = button_pair(row, 117.);
                    if small_button(ui, connect, "Подключить") {
                        self.restore_api(ui.ctx());
                    }
                    if small_button(ui, forget, "Забыть ключ") {
                        self.api.confirm_forget = true;
                    }
                }
            }
            if !other_key {
                self.api_key_input(
                    ui,
                    active || (matches && self.api.vault == VaultState::Present),
                );
            }
        }

        feedback(
            ui,
            &self.api.notice,
            self.api.bad,
            std::mem::take(&mut self.api.reveal_notice),
        );
        #[cfg(target_os = "linux")]
        if self.api.can_check_store {
            let at = setting(
                ui,
                "Проверка доступа",
                "Только состояние связки, без чтения и записи ключей.",
                184.,
            );
            if small_button(ui, at, "Проверить хранилище") {
                self.check_store(ui.ctx());
            }
        }
        if !other_key {
            self.model_fields(ui, active && !self.api.editing_key);
        }
    }

    fn api_key_input(&mut self, ui: &mut Ui, replacing: bool) {
        let row = setting(
            ui,
            if replacing {
                "Новый ключ API"
            } else {
                "Ключ API"
            },
            "",
            field_width(ui),
        );
        if input(
            ui,
            row,
            "Ключ API",
            &mut self.api.input,
            "Вставьте ключ для этого адреса",
            1024,
            true,
        ) {
            self.consent = false;
            self.api.retry = false;
            self.api.clear_notice();
        }
        let destination = validate_base(self.provider.kind, &self.provider.endpoint);
        let action = if self.api.retry {
            "Повторить"
        } else if replacing {
            "Заменить ключ"
        } else {
            "Сохранить ключ"
        };
        let note = match destination {
            Ok(base) if self.provider.kind == Kind::Custom => {
                format!("После сохранения Skyfade запросит список моделей: {base}/models")
            }
            _ => "После сохранения Skyfade автоматически запросит список моделей. Снимки не отправляются.".into(),
        };
        let cancel = replacing || self.api.retry;
        let row = setting(
            ui,
            "Системное хранилище",
            &note,
            if cancel { 226. } else { 133. },
        );
        let save = if cancel {
            let (back, save) = button_pair(row, 133.);
            if small_button(ui, back, "Отмена") {
                self.api.discard_input();
                self.api.clear_notice();
            }
            save
        } else {
            row
        };
        if action_button(
            ui,
            save,
            action,
            Some(self.accent),
            !self.api.input.is_empty(),
        ) {
            self.save_api_key(ui.ctx());
        }
    }

    fn model_fields(&mut self, ui: &mut Ui, connected: bool) {
        section(ui, "Модель");
        if connected {
            if self.api.catalog_error {
                feedback(
                    ui,
                    &self.api.models_notice,
                    true,
                    std::mem::take(&mut self.api.reveal_catalog_error),
                );
            }
            let loading = self.api.fetching();
            let ready = !self.api.models.is_empty();
            let detail = if loading {
                "Ожидаем ответ провайдера.".to_owned()
            } else if self.api.catalog_error && ready {
                "Показан предыдущий список моделей.".to_owned()
            } else if ready {
                format!(
                    "Найдено: {}. Проверьте поддержку изображений.",
                    self.api.models.len()
                )
            } else {
                "Можно также указать ID вручную.".to_owned()
            };
            let row = setting(
                ui,
                "Каталог моделей",
                &detail,
                if ready { 252. } else { 132. },
            );
            let reload = if ready {
                let (choose, refresh) = button_pair(row, 99.);
                if let Some(id) = self.catalog_picker(ui, choose) {
                    self.provider.model = id;
                    self.save_model_choice();
                }
                refresh
            } else {
                row
            };
            let title = if loading {
                "Загрузка…"
            } else if ready {
                "Обновить"
            } else {
                "Обновить список"
            };
            if action_button(ui, reload, title, None, !loading) {
                self.fetch_models(ui.ctx());
            }
        }
        let changed = self
            .api
            .saved
            .as_ref()
            .is_some_and(|s| s.provider.model != self.provider.model);
        let can_save = connected && changed;
        let hint = if connected {
            "Введите ID вручную"
        } else {
            "Можно выбрать после подключения"
        };
        let row = setting(ui, "ID модели", "", field_width(ui));
        let field = if can_save {
            let (editor, save) = button_pair(row, 116.);
            if small_button(ui, save, "Сохранить ID") {
                self.save_model_choice();
            }
            editor
        } else {
            row
        };
        if input(
            ui,
            field,
            "ID модели",
            &mut self.provider.model,
            hint,
            160,
            false,
        ) {
            self.consent = false;
            if connected {
                self.api.clear_notice();
            }
            if (!self.secret.is_empty() && self.provider.model.contains(self.secret.as_str()))
                || (!self.api.input.is_empty()
                    && self.provider.model.contains(self.api.input.as_str()))
            {
                self.provider.model.clear();
                self.api.failure("Не вставляйте ключ в ID модели.".into());
            }
        }
    }

    pub(in crate::agent::panel) fn forget_dialog(&mut self, ctx: &Context) {
        let Some(saved) = self.api.saved.as_ref() else {
            self.api.confirm_forget = false;
            return;
        };
        let (cancel, invalid_key) = ctx.input(|i| {
            let cancel = !i.focused
                || i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(false)))
                || i.viewport().close_requested()
                || i.viewport().minimized == Some(true)
                || i.key_pressed(egui::Key::Escape);
            let invalid = i.events.iter().any(|e| {
                matches!(e, egui::Event::Key {
                key: egui::Key::Enter | egui::Key::Space, pressed: true,
                repeat, modifiers, ..
            } if *repeat || *modifiers != egui::Modifiers::NONE)
            });
            (cancel, invalid)
        });
        let frame = egui::Frame::new()
            .fill(Color::from_rgb(27, 27, 30))
            .inner_margin(20.)
            .corner_radius(14)
            .stroke((1., STROKE));
        let response = egui::Modal::new(egui::Id::new("forget-pilot-key")).frame(frame)
            .backdrop_color(Color::from_black_alpha(155)).show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 80.).clamp(274., 392.));
                ui.spacing_mut().item_spacing.y = 0.;
                let title = strip(ui, 27.);
                left(ui, title, "Забыть ключ API?", 20., WHITE);
                ui.add_space(11.);
                ui.add(egui::Label::new(Text::new(&saved.provider.endpoint).size(14.).color(WHITE)).wrap());
                ui.add_space(11.);
                ui.add(egui::Label::new(Text::new("Ключ Skyfade для этого адреса будет удалён из системного хранилища. Чтобы подключиться заново, понадобится ключ.").size(13.).color(INK)).wrap());
                ui.add_space(21.);
                let row = strip(ui, 33.);
                let (back, forget) = button_pair(row.with_min_x(row.right() - 226.), 124.);
                (small_button(ui, back, "Отмена"), action_button(ui, forget, "Забыть ключ", Some(PINK), true))
            });
        if cancel || response.inner.0 || response.should_close() {
            self.api.confirm_forget = false;
        } else if response.inner.1
            && response.is_top_modal
            && !response.any_popup_open
            && !invalid_key
            && ctx.screen_rect().contains_rect(response.response.rect)
        {
            self.api.confirm_forget = false;
            self.forget_api_key(ctx);
        }
    }
}
