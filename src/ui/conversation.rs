use super::*;

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Talk => "Чат",
            Self::Act => "Команда",
            Self::See => "По снимку",
        }
    }
    fn symbol(self) -> Symbol {
        match self {
            Self::Talk => Symbol::Chat,
            Self::Act => Symbol::Action,
            Self::See => Symbol::Eye,
        }
    }
}

impl Desk {
    fn is_browser_search_command(&self) -> bool {
        #[cfg(feature = "browser")]
        {
            super::browser::search_command(&self.command).is_some()
        }
        #[cfg(not(feature = "browser"))]
        {
            false
        }
    }

    pub(super) fn conversation(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let wide = r.width() > 580.;
        let margin = if wide { 40. } else { 18. };
        let w = (r.width() - 2. * margin).min(702.);
        let cx = r.center().x;
        let editor_h = if wide { 124. } else { 117. };
        let empty = self.chat.active().messages.is_empty();
        let start = empty && !self.inspector && self.mode == Mode::Talk && !self.demo;
        let p = ui.painter().clone();
        let caption_h = if self.mode == Mode::See || self.remote_destination().is_some() {
            52.
        } else {
            37.
        };
        // Keep the text field under the cursor when a status changes severity.
        // A tighter split needs an extra line for the same warnings.
        let status_h = if w < 360. { 62. } else { 43. };
        let y = if start {
            r.center().y - 48.
        } else {
            r.bottom() - editor_h - caption_h - status_h - 9.
        };
        let composer = area(cx - w * 0.5, y, w, editor_h);
        let status = area(cx - w * 0.5, r.bottom() - status_h - 7., w, status_h);
        if self.review.is_some() {
            self.review_ui(
                ui,
                area(cx - w * 0.5, r.top() + 10., w, status.top() - r.top() - 23.),
                s,
            );
        } else {
            if start {
                let phase = self.motion.page.phase;
                p.text(
                    pos2(cx, y - 64. + 4. * (1. - phase)),
                    Align2::CENTER_CENTER,
                    "С чего начнём?",
                    bold(30.),
                    mix(s.bg, s.text, 0.86 + 0.14 * phase),
                );
                p.text(
                    pos2(cx, y - 30. + 4. * (1. - phase)),
                    Align2::CENTER_CENTER,
                    "Чат и управление окнами",
                    FontId::proportional(14.),
                    s.muted,
                );
            } else if empty {
                let c = pos2(cx, (r.top() + composer.top()) * 0.5 - 20.);
                let (title, description) = if self.demo {
                    (
                        "Попробуйте на заметке",
                        "Отметьте точку или введите «введи Привет». Другие окна не затрагиваются.",
                    )
                } else if self.mode == Mode::See {
                    ("Вопрос по снимку","Выберите окно и сделайте снимок. Ответ локальной модели не запустит действие.")
                } else if self.frame.is_some() {
                    ("Всё готово","Укажите точку на снимке или введите команду. Проверка не запустит действие.")
                } else {
                    (
                        "Команда для окна",
                        "Выберите редактор и сделайте снимок. Я покажу действие до выполнения.",
                    )
                };
                let symbol = if self.demo {
                    Symbol::Demo
                } else {
                    self.mode.symbol()
                };
                symbol.draw(&p, c - vec2(0., 39.), 20., s.muted);
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    title,
                    bold(if w > 390. { 22. } else { 19. }),
                    s.text,
                );
                let desc = p.layout(
                    description.into(),
                    FontId::proportional(14.),
                    s.muted,
                    w.min(353.),
                );
                p.galley(pos2(cx - desc.size().x * 0.5, c.y + 27.), desc, s.muted);
            } else {
                self.timeline(
                    ui,
                    area(
                        composer.left(),
                        r.top() + 3.,
                        w,
                        composer.top() - r.top() - 21.,
                    ),
                    s,
                );
            }
            self.composer(ui, composer, s);
            let note = area(
                composer.left() + 12.,
                composer.bottom() + 3.,
                w - 24.,
                caption_h,
            );
            let disclosure=match self.mode{
                Mode::Talk if self.share_context=>"Текст и до 4 пар сообщений в llama.cpp · 127.0.0.1:8080",
                Mode::Talk if self.command.trim().is_empty()=>"Локальная модель   ·   Только текст",
                Mode::Talk=>"Только текст в llama.cpp   ·   127.0.0.1:8080",
                Mode::Act if self.demo=>"Тренировка без доступа к другим окнам",
                Mode::Act=>"Проверка не выполняет действие",
                Mode::See=>"«Спросить» отправит снимок и вопрос в локальный процесс llama.cpp · 127.0.0.1:8080",
            };
            let (line, fg) = if let Some(host) = self.remote_destination() {
                (
                    format!("Только это сообщение → {host}   ·   Возможна плата"),
                    s.warning,
                )
            } else {
                (disclosure.to_string(), s.muted)
            };
            let g = p.layout(line, FontId::proportional(12.5), fg, note.width());
            p.galley(pos2(note.left(), note.center().y - g.size().y * 0.5), g, fg);
            if self.mode == Mode::Talk && self.remote_destination().is_none() {
                ui.interact(note,ui.make_persistent_id("local-service"),Sense::hover()).on_hover_text("Вопрос отправится локальной модели llama.cpp на 127.0.0.1:8080. Без снимков или действий.");
            }
            if start && wide {
                let row = composer.bottom() + 75.;
                let items = [
                    (Symbol::Help, "Что ты умеешь?", 154.),
                    (Symbol::Screen, "Выбрать окно", 145.),
                    (Symbol::Demo, "Тренировка", 134.),
                ];
                let width = items.iter().map(|(_, _, w)| w).sum::<f32>();
                let mut x = cx - width * 0.5;
                for (i, (icon, text, width)) in items.iter().enumerate() {
                    let rect = area(x, row - 18., *width, 36.);
                    let hit = touch(ui, rect, ("shortcut", i), text, self.work.is_none());
                    let hover = tween(ui, &hit, hit.hovered() && self.work.is_none());
                    if hover > 0. {
                        p.rect_filled(rect, 7, mix(s.bg, s.hover, hover));
                    }
                    let fg = mix(s.muted, s.text, hover);
                    icon.draw(&p, rect.left_center() + vec2(18., 0.), 15., fg);
                    label(&p, rect.left_center() + vec2(35., 0.), text, 13., fg);
                    s.ring(ui, rect, &hit);
                    if hit.clicked() {
                        match i {
                            0 => {
                                self.help();
                            }
                            1 => self.switch_mode(Mode::Act),
                            _ => self.reset(true),
                        }
                    }
                    x += *width;
                }
            }
        }
        let color = s.signal(self.severity);
        if !start
            || self.work.is_some()
            || self.severity != Signal::Info
            || self.message != "Чаты хранятся в памяти до закрытия приложения."
        {
            let status_text = if self.work.as_ref().is_some_and(|job| job.kind == Job::Voice) {
                format!(
                    "{}   Запись до 6 с. Скажите «напиши доброе утро».",
                    voice::progress()
                )
            } else {
                self.message.clone()
            };
            let msg = p.layout(
                status_text,
                FontId::proportional(12.5),
                color,
                status.width() - 29.,
            );
            let top = (status.center().y - msg.size().y * 0.5).max(status.top());
            if matches!(self.severity, Signal::Warn | Signal::Error) {
                p.circle_filled(pos2(status.left() + 4., top + 8.), 2.5, color);
            }
            p.with_clip_rect(status)
                .galley(pos2(status.left() + 12., top), msg, color);
            ui.interact(status, ui.make_persistent_id("status"), Sense::hover())
                .on_hover_text(&self.message);
        }
    }

    fn composer(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let running = self.work.is_some();
        let fresh = self.frame.is_some();
        let p = ui.painter().clone();
        let field_id = Id::new(("intent", self.edit_epoch));
        let focused = ui.memory(|m| m.has_focus(field_id));
        let focus = if self.appearance.reduced() {
            if focused {
                1.
            } else {
                0.
            }
        } else {
            ui.ctx()
                .animate_bool_responsive(field_id.with("focus"), focused)
        };
        box_at(&p, r, 13, s.surface, mix(s.line, s.key, 0.63 * focus));
        p.hline(
            r.left() + 12. ..=r.right() - 12.,
            r.bottom() - 51.,
            Stroke::new(1.0_f32, s.line),
        );
        let field = area(
            r.left() + 17.,
            r.top() + 13.,
            r.width() - 34.,
            r.height() - 68.,
        );
        let mut u = child(ui, field, "entry");
        let (hint, limit) = match self.mode {
            Mode::Talk => ("Спросите что-нибудь…", crate::chat::MAX_QUESTION),
            Mode::Act if self.quick_session => ("Например: открой файлы", 320),
            Mode::Act => ("Например: введи Привет", 320),
            Mode::See => ("Что на этом снимке?", 512),
        };
        // egui's standard consume_key deliberately ignores extra Shift/Alt
        // modifiers. A chat send needs an exact, first, unmodified press.
        // Leave Shift+Enter intact so the editor can insert its newline.
        let (enter, block_activation) = ui.input_mut(|input| {
            let mut plain_press = false;
            let mut blocked = false;
            input.events.retain(|event| {
                match event {
                    egui::Event::Ime(_) => blocked = true,
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } => {
                        if !modifiers.is_none() {
                            blocked = true;
                        } else if focused && self.mode != Mode::See {
                            plain_press |= !repeat;
                            return false;
                        } else if *repeat {
                            blocked = true;
                        }
                    }
                    _ => {}
                }
                true
            });
            (plain_press && !blocked, blocked)
        });
        let response = egui::ScrollArea::vertical()
            .id_salt(("draft", self.edit_epoch))
            .auto_shrink([false, false])
            .show(&mut u, |ui| {
                let text = if self.mode == Mode::Act {
                    egui::TextEdit::singleline(&mut self.command)
                } else {
                    egui::TextEdit::multiline(&mut self.command)
                        .desired_rows(2)
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            Key::Enter,
                        ))
                };
                let text = text
                    .id(field_id)
                    .frame(false)
                    .char_limit(limit)
                    .font(FontId::proportional(16.))
                    .interactive(!running)
                    .desired_width(ui.available_width())
                    .hint_text(egui::RichText::new(hint).size(16.).color(s.faint));
                ui.add_sized(ui.available_size(), text)
            })
            .inner;
        if self.focus_entry {
            response.request_focus();
            self.focus_entry = false;
        }
        if response.changed() {
            self.disarm();
        }
        let cy = r.bottom() - 29.;
        let mode_x = if self.demo {
            r.left() + 10.
        } else {
            r.left() + 48.
        };
        if !self.demo {
            let plus = centered(pos2(r.left() + 26., cy), 32., 32.);
            if s.icon_button(
                ui,
                plus,
                "choose",
                Symbol::Plus,
                "Открыть панель выбранного окна",
                !running,
            )
            .clicked()
            {
                if self.mode == Mode::Talk {
                    self.switch_mode(Mode::Act);
                } else {
                    self.inspector = true;
                }
            }
        }
        let mode_w = if self.mode == Mode::Talk { 78. } else { 114. };
        let mode_r = area(mode_x, cy - 16., mode_w, 32.);
        if self.demo {
            Symbol::Demo.draw(&p, mode_r.left_center() + vec2(16., 0.), 17., s.key);
            label(
                &p,
                mode_r.left_center() + vec2(33., 0.),
                "Тренировка",
                13.,
                s.muted,
            );
        } else {
            self.mode_picker(ui, mode_r, s, !running);
        }
        if self.mode == Mode::Talk && self.remote_destination().is_none() && self.chat.has_context()
        {
            let bx = mode_r.right() + 8.;
            let checkbox = area(bx, cy - 16., (r.right() - bx - 92.).clamp(54., 114.), 32.);
            let hit = touch(
                ui,
                checkbox,
                "share-context",
                "Добавить до четырёх предыдущих пар вопрос–ответ",
                !running,
            );
            let glyph = centered(checkbox.left_center() + vec2(12., 0.), 15., 15.);
            box_at(
                &p,
                glyph,
                4,
                if self.share_context {
                    s.key
                } else {
                    C::TRANSPARENT
                },
                s.muted,
            );
            if self.share_context {
                Symbol::Tick.draw(
                    &p,
                    glyph.center(),
                    14.,
                    if luminance(s.key) > 0.179 {
                        C::BLACK
                    } else {
                        C::WHITE
                    },
                );
            }
            label(
                &p,
                checkbox.left_center() + vec2(24., 0.),
                if checkbox.width() > 88. {
                    "Контекст"
                } else {
                    " +4"
                },
                13.,
                s.muted,
            );
            if hit
                .on_hover_text(
                    "Добавить до 4 последних пар вопрос–ответ в запрос. Без снимков и команд.",
                )
                .clicked()
            {
                self.share_context = !self.share_context;
            }
        }
        let submit = centered(pos2(r.right() - 30., cy), 36., 36.);
        let enabled = match self.mode {
            Mode::Talk => !self.command.trim().is_empty(),
            Mode::Act => {
                (fresh
                    || (self.quick_session
                        && !self.demo
                        && (crate::desktop_commands::parse(&self.command).is_some()
                            || self.is_browser_search_command())))
                    && self.desktop_pending.is_none()
                    && !self.command.trim().is_empty()
            }
            Mode::See => fresh,
        };
        if !self.demo {
            let mic = centered(pos2(r.right() - 75., cy), 34., 34.);
            let tip = match &self.voice_state {
                Ok(_) => "Записать команду локально, до 6 с",
                Err(e) => e.as_str(),
            };
            if s.icon_button(ui, mic, "voice", Symbol::Voice, tip, !running)
                .clicked()
            {
                self.microphone(ui.ctx());
            }
        }
        let submittable = enabled && !running;
        let tip = match self.mode {
            Mode::Talk if self.remote_destination().is_some() => {
                "Отправить только это сообщение внешнему провайдеру. Возможна плата."
            }
            Mode::Talk => "Отправить текст локальной модели",
            Mode::Act => "Проверить действие",
            Mode::See => "Спросить локальную модель о снимке",
        };
        if let Some(job) = self.work.as_ref() {
            let stop = touch(ui, submit, "cancel-job", "Остановить", true);
            p.rect_filled(submit, 8, s.text);
            Symbol::Stop.draw(&p, submit.center(), 18., s.bg);
            s.ring(ui, submit, &stop);
            if stop.on_hover_text("Отменить текущую операцию").clicked() {
                let kind = job.kind;
                self.work = None;
                if kind == Job::Capture {
                    self.forget_frame();
                }
                if matches!(kind, Job::Chat | Job::Advice) {
                    self.record(Role::System, "Запрос отменён.");
                }
                self.note("Операция отменена.", Signal::Info);
            }
        } else {
            let send = touch(ui, submit, "send", tip, submittable);
            let hover = tween(ui, &send, send.hovered() && submittable);
            let pressed = submittable && send.is_pointer_button_down_on();
            let face = if pressed && !self.appearance.reduced() {
                submit.shrink(1.)
            } else {
                submit
            };
            p.rect_filled(
                face,
                8,
                if submittable {
                    s.primary_face(hover)
                } else {
                    s.hover
                },
            );
            Symbol::Send.draw(
                &p,
                face.center(),
                18.,
                if submittable { s.key_on } else { s.faint },
            );
            if submittable {
                s.ring(ui, submit, &send);
            }
            if (send.on_hover_text(tip).clicked() && !block_activation) || (enter && !running) {
                match self.mode {
                    Mode::Talk => self.talk(ui.ctx()),
                    Mode::Act => self.plan(ui.ctx()),
                    Mode::See => self.ask(ui.ctx()),
                }
            }
        }
    }

    fn mode_picker(&mut self, ui: &mut Ui, r: Rect, s: Skin, enabled: bool) {
        let p = ui.painter().clone();
        let response = touch(ui, r, "mode", self.mode.name(), enabled);
        let popup = ui.make_persistent_id("mode-popup");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let active = ui.memory(|m| m.is_popup_open(popup));
        let hover = tween(ui, &response, enabled && (response.hovered() || active));
        if hover > 0. || active {
            p.rect_filled(r, 7, mix(s.surface, s.hover, hover));
        }
        self.mode
            .symbol()
            .draw(&p, r.left_center() + vec2(12., 0.), 17., s.muted);
        label(
            &p,
            r.left_center() + vec2(27., 0.),
            self.mode.name(),
            13.,
            s.text,
        );
        Symbol::Down.draw(&p, r.right_center() - vec2(12., 0.), 14., s.muted);
        s.ring(ui, r, &response);
        if !enabled {
            return;
        }
        egui::popup_above_or_below_widget(
            ui,
            popup,
            &response,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(239.);
                for mode in [Mode::Talk, Mode::Act, Mode::See] {
                    let (_, r) = ui.allocate_space(vec2(239., 45.));
                    let hit = touch(ui, r, mode.name(), mode.name(), true);
                    let p = ui.painter();
                    if hit.hovered() || mode == self.mode {
                        p.rect_filled(r, 7, s.hover);
                    }
                    mode.symbol()
                        .draw(p, r.left_center() + vec2(17., 0.), 18., s.key);
                    label(
                        p,
                        r.left_center() + vec2(36., -8.),
                        mode.name(),
                        14.,
                        s.text,
                    );
                    let sub = match mode {
                        Mode::Talk => "Только текст",
                        Mode::Act => "Клик или ввод с проверкой",
                        Mode::See => "Спросить локальную модель",
                    };
                    label(p, r.left_center() + vec2(36., 10.), sub, 12., s.muted);
                    if hit.clicked() {
                        self.switch_mode(mode);
                    }
                }
            },
        );
    }

    fn timeline(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let mut u = child(ui, r, "timeline");
        let thread = self.chat.active();
        egui::ScrollArea::vertical()
            .id_salt(("messages", thread.id))
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(&mut u, |ui| {
                ui.add_space(11.);
                for (index, m) in thread.messages.iter().enumerate() {
                    let width = (ui.available_width() - 12.).max(48.);
                    let user = m.role == Role::User;
                    let system = m.role == Role::System;
                    let measure = if user {
                        width * 0.81 - 22.
                    } else {
                        (width - 39.).min(614.)
                    };
                    let fg = if system { s.muted } else { s.text };
                    let size = if system { 13. } else { 15. };
                    let g = ui.painter().layout(
                        m.text.clone(),
                        FontId::proportional(size),
                        fg,
                        measure.max(24.),
                    );
                    // Allocate the same total row height whether or not its
                    // text is painted. Scroll geometry must not jump at the clip.
                    let padding = if user {
                        29.
                    } else if system {
                        22.
                    } else {
                        46.
                    };
                    let (_, row) = ui.allocate_space(vec2(width, g.size().y + padding));
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let p = ui.painter().clone();
                    let x = if user {
                        row.right() - g.size().x - 13.
                    } else {
                        row.left() + 15.
                    };
                    let top = if user || system { 8. } else { 25. };
                    let at = pos2(x, row.top() + top);
                    let body = Rect::from_min_size(at, g.size());
                    let phase = if !system && index + 1 == thread.messages.len() {
                        self.motion.message.phase
                    } else {
                        1.
                    };
                    let offset = vec2(0., 5. * (1. - phase));
                    if user {
                        p.rect_filled(
                            body.expand2(vec2(12., 8.)).translate(offset),
                            10,
                            mix(s.bg, s.surface, 0.74 + 0.26 * phase),
                        );
                    } else if system {
                        p.circle_filled(pos2(row.left() + 5., at.y + 8.), 2.5, s.faint);
                    } else {
                        p.text(
                            pos2(x, row.top() + 11.) + offset,
                            Align2::LEFT_CENTER,
                            "skyfade",
                            bold(12.),
                            s.muted,
                        );
                    }
                    p.galley_with_override_text_color(
                        at + offset,
                        g,
                        mix(s.bg, fg, 0.84 + 0.16 * phase),
                    );
                    let hit_box = body.expand2(vec2(5., 4.));
                    let hit = touch(
                        ui,
                        hit_box,
                        ("message", index),
                        "Скопировать сообщение",
                        true,
                    );
                    if hit.hovered() || hit.has_focus() {
                        let cx = if user {
                            body.left() - 24.
                        } else {
                            (body.right() + 16.).min(row.right() - 7.)
                        };
                        Symbol::Copy.draw(&p, pos2(cx, body.top() + 9.), 13., s.muted);
                    }
                    s.ring(ui, hit_box, &hit);
                    if hit.on_hover_text("Нажмите, чтобы скопировать").clicked()
                    {
                        ui.ctx().copy_text(m.text.clone());
                    }
                }
            });
    }
}
