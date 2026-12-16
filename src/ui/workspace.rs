//! Compact, collapsible single-window inspector and explicit action review.
use super::*;

impl Desk {
    pub(super) fn workspace(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let pane = area(r.left(), r.top() + 3., r.width() - 16., r.height() - 19.);
        let p = ui.painter().clone();
        p.rect_filled(pane, 16, s.nav);
        let b = pane.shrink(16.);
        let header = area(b.left(), b.top(), b.width(), 33.);
        let frozen = self.work.is_some() || self.review.is_some();
        let title = self
            .target
            .as_ref()
            .map(|t| t.title.as_str())
            .unwrap_or(if self.demo {
                "Тренировка"
            } else if self.picker.is_some() {
                "Доступные окна"
            } else {
                "Окно редактора"
            });
        let reserve = if self.target.is_some() && !self.demo {
            if self.frame.is_some() {
                152.
            } else {
                116.
            }
        } else if self.target.is_some() || self.picker.is_some() {
            80.
        } else {
            42.
        };
        let name = area(
            b.left() + 4.,
            b.top(),
            b.width() - reserve - 4.,
            header.height(),
        );
        short(&p, name, title, 14., s.text);
        ui.interact(name, ui.make_persistent_id("title"), Sense::hover())
            .on_hover_text(title);
        let item = |i: f32| {
            centered(
                pos2(header.right() - 16. - i * 36., header.center().y),
                32.,
                32.,
            )
        };
        if s.icon_button(
            ui,
            item(0.),
            "hide",
            Symbol::Dismiss,
            "Свернуть панель окна",
            !frozen,
        )
        .clicked()
        {
            self.stop_live();
            self.inspector = false;
        }
        if self.demo && self.frame.is_some() {
            if s.icon_button(
                ui,
                item(1.),
                "training-reset",
                Symbol::Refresh,
                "Сбросить заметку",
                !frozen,
            )
            .clicked()
            {
                self.reset(true);
            }
        } else if self.picker.is_some() {
            if s.icon_button(
                ui,
                item(1.),
                "refresh",
                Symbol::Refresh,
                "Обновить список",
                !frozen,
            )
            .clicked()
            {
                self.devices(ui.ctx());
            }
        } else if self.target.is_some() {
            if s.icon_button(
                ui,
                item(if self.frame.is_some() { 3. } else { 2. }),
                "activate-selected-editor",
                Symbol::Arrow,
                "Переключиться в редактор",
                !frozen,
            )
            .clicked()
            {
                self.switch_to_editor();
            }
            if s.icon_button(
                ui,
                item(1.),
                "reselect",
                Symbol::Screen,
                "Сменить окно",
                !frozen,
            )
            .clicked()
            {
                self.devices(ui.ctx());
            }
            if self.frame.is_some()
                && s.icon_button(
                    ui,
                    item(2.),
                    "retake",
                    Symbol::Camera,
                    "Сделать новый снимок",
                    !frozen,
                )
                .clicked()
            {
                self.snapshot(ui.ctx());
            }
        }
        let controls = if self.quick_session && !self.demo {
            session_panel::PANEL_HEIGHT + 10.
        } else {
            0.
        };
        if controls > 0. {
            self.quick_controls(
                ui,
                area(
                    b.left(),
                    header.bottom() + 10.,
                    b.width(),
                    session_panel::PANEL_HEIGHT,
                ),
                s,
            );
        }
        let body = area(
            b.left(),
            header.bottom() + 15. + controls,
            b.width(),
            b.height() - 84. - controls,
        );
        if self.quick_session && self.desktop_view(ui, body, s) {
            // App catalogue and confirmation replace the preview temporarily.
        } else if self.picker.is_some() {
            self.picker_ui(ui, body, s);
        } else if self.frame.is_some() {
            self.preview(ui, body, s);
        } else if self.quick_session && self.target.is_some() {
            self.live_canvas(ui, body, s);
        } else if self.quick_session {
            prose(
                &p,
                body.shrink(18.),
                "Например, напишите «открой калькулятор» или выберите приложение на панели.",
                14.,
                s.muted,
            );
        } else {
            self.pending(ui, body, s);
        }
        let status = if self.picker.is_some() {
            "Только поддерживаемые редакторы".into()
        } else if let Some((x, y)) = self.point {
            format!("Точка    X {x}    Y {y}")
        } else if self.frame.is_some() && self.mode == Mode::Act {
            "Клик здесь отмечает точку".into()
        } else if self.demo {
            "Без доступа к другим окнам".into()
        } else if self.frame.is_some() {
            "Снимок в памяти".into()
        } else {
            "Нет постоянного захвата экрана".into()
        };
        let size = self
            .target
            .as_ref()
            .map(|t| format!("{} × {}", t.width, t.height));
        let row = area(b.left() + 3., b.bottom() - 23., b.width() - 6., 24.);
        let width = if size.is_some() {
            row.width() - 88.
        } else {
            row.width()
        };
        short(
            &p,
            area(row.left(), row.top(), width, row.height()),
            &status,
            12.,
            if self.point.is_some() { s.key } else { s.faint },
        );
        if let Some(size) = size {
            p.text(
                row.right_center(),
                Align2::RIGHT_CENTER,
                size,
                FontId::proportional(11.),
                s.faint,
            );
        }
    }

    fn pending(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let p = ui.painter().clone();
        let c = r.center() - vec2(0., 15.);
        let waiting = self
            .work
            .as_ref()
            .is_some_and(|job| job.kind == Job::Capture);
        let (symbol, lead, hint, cta) = if self.demo {
            (
                Symbol::Demo,
                "Тренировка",
                "Без ввода в другие приложения",
                "Начать заново",
            )
        } else if self.target.is_some() {
            (
                Symbol::Camera,
                "Окно выбрано",
                "Снимок останется в памяти",
                if waiting {
                    "Снимаю…"
                } else {
                    "Сделать снимок"
                },
            )
        } else {
            (
                Symbol::Screen,
                "Одно окно",
                "Например, заметка в редакторе",
                "Выбрать окно",
            )
        };
        symbol.draw(&p, c - vec2(0., 68.), 35., s.key);
        p.text(
            c - vec2(0., 20.),
            Align2::CENTER_CENTER,
            lead,
            bold(20.),
            s.text,
        );
        middle(&p, c + vec2(0., 10.), hint, 13., s.muted);
        let action = centered(c + vec2(0., 64.), 165., 40.);
        if s.button(
            ui,
            action,
            "begin",
            cta,
            Tone::Primary,
            self.work.is_none() && self.review.is_none(),
        )
        .clicked()
        {
            if self.demo {
                self.reset(true);
            } else if self.target.is_some() {
                self.snapshot(ui.ctx());
            } else {
                self.devices(ui.ctx());
            }
        }
    }

    fn picker_ui(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let items = self.picker.as_deref().unwrap_or_default();
        if items.is_empty() {
            let waiting = self.work.as_ref().is_some_and(|job| job.kind == Job::List);
            let failure = self.picker_error.as_deref();
            let heading = if waiting {
                "Ищу редакторы…"
            } else if failure.is_some() {
                "Окна недоступны"
            } else {
                "Нет открытых редакторов"
            };
            #[cfg(target_os = "linux")]
            let empty_hint =
                "Откройте или разверните Xed либо KWrite. Другие приложения не отображаются.";
            #[cfg(not(target_os = "linux"))]
            let empty_hint = "Откройте поддерживаемый редактор, затем обновите список.";
            let detail = failure.unwrap_or(if waiting {
                "Снимок не делается при поиске."
            } else {
                empty_hint
            });
            #[cfg(target_os = "linux")]
            let detail = if self
                .work
                .as_ref()
                .is_some_and(|job| job.kind == Job::OpenEditor)
            {
                "Открываю редактор…"
            } else {
                self.picker_open_hint.as_deref().unwrap_or(detail)
            };
            let card = centered(r.center(), r.width().min(310.), 210.);
            let p = ui.painter().clone();
            short(
                &p,
                area(card.left(), card.top(), card.width(), 30.),
                heading,
                17.,
                s.text,
            );
            prose(
                &p,
                area(card.left(), card.top() + 32., card.width(), 64.),
                detail,
                13.,
                s.muted,
            );
            if !waiting {
                if s.button(
                    ui,
                    area(card.left(), card.top() + 107., card.width(), 34.),
                    "picker-refresh",
                    "Обновить список",
                    Tone::Plain,
                    self.work.is_none() && self.review.is_none(),
                )
                .clicked()
                {
                    self.devices(ui.ctx());
                    return;
                }
                #[cfg(target_os = "linux")]
                if failure.is_none() {
                    let editors = self.picker_editors.clone();
                    let gap = 6.;
                    let width = (card.width() - gap * (editors.len().saturating_sub(1) as f32))
                        / editors.len().max(1) as f32;
                    for (i, editor) in editors.into_iter().enumerate() {
                        let label = format!("Открыть {}", editor.label());
                        if s.button(
                            ui,
                            area(
                                card.left() + i as f32 * (width + gap),
                                card.top() + 148.,
                                width,
                                34.,
                            ),
                            if i == 0 {
                                "picker-open-first"
                            } else {
                                "picker-open-second"
                            },
                            &label,
                            Tone::Quiet,
                            self.work.is_none() && self.review.is_none(),
                        )
                        .clicked()
                        {
                            self.open_picker_editor(ui.ctx(), editor);
                            break;
                        }
                    }
                }
            }
            return;
        }
        let mut u = child(ui, r, "picker");
        let mut selected = None;
        egui::ScrollArea::vertical()
            .id_salt("editors")
            .auto_shrink([false, false])
            .show(&mut u, |ui| {
                for (index, t) in items.iter().enumerate() {
                    let (_, r) = ui.allocate_space(vec2(ui.available_width() - 5., 61.));
                    let meta = format!("{} × {}", t.width, t.height);
                    let label_text = format!("{}, {}", t.title, meta);
                    let resp = touch(ui, r, ("window", t.id, index), &label_text, true);
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(r, 9, s.hover);
                    }
                    Symbol::Screen.draw(p, r.left_center() + vec2(18., 0.), 18., s.key);
                    short(
                        p,
                        area(r.left() + 39., r.top() + 4., r.width() - 69., 29.),
                        &t.title,
                        15.,
                        s.text,
                    );
                    label(p, r.left_bottom() + vec2(39., -18.), &meta, 12., s.muted);
                    Symbol::Arrow.draw(p, r.right_center() - vec2(15., 0.), 15., s.faint);
                    s.ring(ui, r, &resp);
                    if resp.clicked() {
                        selected = Some(t.clone());
                    }
                    resp.on_hover_text(&t.title);
                }
            });
        if let Some(t) = selected {
            self.choose(t);
        }
    }

    fn preview(&mut self, ui: &mut Ui, body: Rect, s: Skin) {
        let Some(t) = &self.target else {
            return;
        };
        let size = vec2(t.width as f32, t.height as f32);
        let scale = (body.width() / size.x).min(body.height() / size.y);
        let r = Rect::from_center_size(body.center(), size * scale);
        let p = ui.painter().with_clip_rect(r);
        if self.demo {
            self.sandbox.preview(&p, r, s);
        } else if let Some(texture) = &self.texture {
            p.image(texture.id(), r, area(0., 0., 1., 1.), C::WHITE);
        } else {
            return;
        }
        if self.work.is_none() && self.review.is_none() && self.mode == Mode::Act {
            let response = ui
                .interact(r, ui.make_persistent_id("preview"), Sense::click())
                .on_hover_cursor(CursorIcon::Crosshair);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::ImageButton,
                    true,
                    "Указать точку на снимке",
                )
            });
            if let Some(at) = response
                .interact_pointer_pos()
                .filter(|_| response.clicked())
            {
                if let Some(coords) = native_point(r, at, t) {
                    self.disarm();
                    self.point = Some(coords);
                    self.reset_edit();
                    self.command = "нажми сюда".to_owned();
                    self.note(
                        "Точка отмечена. Нажмите стрелку, чтобы проверить действие.",
                        Signal::Success,
                    );
                }
            }
        }
        let marker = match self.review.as_ref().map(|v| &v.action) {
            Some(Action::Click { x, y }) => Some((*x, *y)),
            Some(Action::TypeText(_)) => None,
            None => self.point,
        };
        if let (Some((x, y)), Some(t)) = (marker, self.target.as_ref()) {
            let at = canvas_point(r, x, y, t);
            p.circle_stroke(at, 10., Stroke::new(4.5_f32, C::BLACK));
            p.circle_stroke(at, 10., Stroke::new(2.5_f32, C::WHITE));
            p.circle(at, 3., s.accent, Stroke::new(1.0_f32, C::BLACK));
        }
    }

    pub(super) fn review_ui(&mut self, ui: &mut Ui, b: Rect, s: Skin) {
        let (Some(review), Some(t)) = (&mut self.review, &self.target) else {
            return;
        };
        let now = Instant::now();
        let p = ui.painter().clone();
        let running = review.countdown.is_some();
        let head = if running {
            "Подтверждено"
        } else {
            "Проверка действия"
        };
        let top = b.top() + 17.;
        p.text(
            pos2(b.left(), top),
            Align2::LEFT_CENTER,
            head,
            bold(if b.width() < 370. { 18. } else { 21. }),
            s.text,
        );
        if !running {
            let time = LEASE
                .saturating_sub(if self.demo { Duration::ZERO } else { REFOCUS })
                .saturating_sub(now.saturating_duration_since(review.issued));
            p.text(
                pos2(b.right(), top),
                Align2::RIGHT_CENTER,
                format!("{} с", time.as_secs_f32().ceil() as u32),
                FontId::proportional(13.),
                s.muted,
            );
        }
        let split = b.width() * 0.55;
        let approve = area(b.left(), b.bottom() - 44., split - 5., 43.);
        let cancel = area(
            b.left() + split + 5.,
            approve.top(),
            b.width() - split - 5.,
            43.,
        );
        let height = if self.demo { 51. } else { 85. };
        let warning = area(b.left(), approve.top() - height - 10., b.width(), height);
        let details = area(
            b.left(),
            b.top() + 54.,
            b.width(),
            warning.top() - b.top() - 62.,
        );
        let mut u = child(ui, details, "review-text");
        let out = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(("review", review.id))
            .show(&mut u, |ui| {
                ui.set_width(ui.available_width() - 6.);
                let row = |ui: &mut Ui, heading: &str, value: &str| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(heading).size(13.).color(s.muted))
                            .wrap(),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(value)
                                .font(FontId::monospace(15.))
                                .color(s.text),
                        )
                        .wrap(),
                    );
                };
                let header = if self.demo {
                    "В тренировке".to_owned()
                } else {
                    format!("Окно   ·   PID {}", t.pid)
                };
                row(ui, &header, &t.title);
                ui.add_space(16.);
                match &review.action {
                    Action::Click { x, y } => row(ui, "Один клик", &format!("X {x}   Y {y}")),
                    Action::TypeText(text) => row(ui, "Ввести текст без Enter", text),
                }
            });
        if out.state.offset.y + out.inner_rect.height() >= out.content_size.y - 1. {
            review.seen = true;
        }
        let note = if !review.seen {
            "Прокрутите данные до конца, чтобы увидеть всё действие."
        } else if self.demo {
            "Выполнится только в тренировке."
        } else if running {
            "Переключитесь в выбранное окно. Если оно не в фокусе, действие отменится."
        } else if matches!(review.action, Action::Click { .. }) {
            "За 4 с переключитесь в это окно. Перед кликом сделаем ещё один снимок для сверки точки."
        } else {
            "За 4 с переключитесь в выбранное поле. Проверьте позицию курсора и выделение."
        };
        prose(
            &p,
            warning,
            note,
            14.,
            if self.demo { s.muted } else { s.warning },
        );
        let mut accept = false;
        if let Some(start) = review.countdown {
            let remaining = REFOCUS
                .saturating_sub(now.saturating_duration_since(start))
                .as_secs_f32();
            let bar = area(approve.left(), approve.bottom() - 4., approve.width(), 3.);
            p.rect_filled(bar, 3, s.line);
            p.rect_filled(
                area(
                    bar.left(),
                    bar.top(),
                    bar.width() * remaining / REFOCUS.as_secs_f32(),
                    3.,
                ),
                3,
                s.key,
            );
            let caption = if remaining <= 0. {
                "Сверяю окно…".to_owned()
            } else {
                format!("Осталось  {:.1} с", remaining)
            };
            middle(&p, approve.center() - vec2(0., 5.), &caption, 15., s.key);
        } else {
            let enabled = review.permits_arming(now, self.demo);
            accept = s
                .button(
                    ui,
                    approve,
                    "approve",
                    "Подтвердить",
                    Tone::Primary,
                    enabled,
                )
                .clicked()
                && enabled;
        }
        let reject = s.button(
            ui,
            cancel,
            "reject",
            "Отменить",
            if running { Tone::Danger } else { Tone::Plain },
            true,
        );
        if reject.clicked()
            || (reject.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()))
        {
            if running {
                self.forget_frame();
            } else {
                self.disarm();
            }
            self.record(Role::System, "Действие отменено.");
            self.note("Команда осталась черновиком.", Signal::Info);
        } else if accept {
            self.approve(now);
        }
    }
}

impl Sandbox {
    fn preview(&self, p: &Painter, r: Rect, s: Skin) {
        let scale = r.width() / 800.;
        let c = r.center();
        let bg = if self.light {
            C::from_rgb(240, 231, 208)
        } else {
            C::from_rgb(35, 38, 53)
        };
        let alt = if self.light {
            C::from_rgb(93, 56, 22)
        } else {
            C::from_rgb(218, 220, 251)
        };
        let fg = if self.light {
            C::from_rgb(51, 38, 21)
        } else {
            C::from_rgb(241, 241, 247)
        };
        p.rect_filled(r, 14, bg);
        let sun = c - vec2(0., 151.) * scale;
        let shade = if self.light {
            C::from_rgb(243, 145, 38)
        } else {
            C::from_rgb(178, 184, 248)
        };
        for i in (0..15).rev() {
            let f = i as f32 / 15.;
            p.circle_filled(
                sun,
                (37. + f * 60.) * scale,
                mix(bg, shade, (1. - f).powi(2) * 0.3),
            );
        }
        p.circle_filled(sun, 36. * scale, shade);
        if !self.light {
            p.circle_filled(sun + vec2(13., -11.) * scale, 33. * scale, bg);
        }
        let words = if self.light {
            "Свет включён"
        } else {
            "Свет выключен"
        };
        p.text(
            c - vec2(0., 72.) * scale,
            Align2::CENTER_CENTER,
            words,
            bold((30. * scale).max(15.)),
            fg,
        );
        let button = Rect::from_center_size(c, vec2(228., 84.) * scale);
        p.rect_filled(button, 11, alt);
        middle(
            p,
            c,
            if self.light {
                "Выключить"
            } else {
                "Включить"
            },
            (24. * scale).max(13.),
            bg,
        );
        let text = if self.text.is_empty() {
            "Здесь появится ваш текст"
        } else {
            &self.text
        };
        let bar = Rect::from_center_size(c + vec2(0., 139.) * scale, vec2(651., 88.) * scale);
        p.rect_filled(bar, 8, mix(bg, fg, 0.07));
        short(
            p,
            bar.shrink2(vec2(12., 0.)),
            text,
            (21. * scale).max(12.),
            if self.text.is_empty() {
                mix(bg, fg, 0.74)
            } else {
                fg
            },
        );
        if let Some((x, y)) = self.last_click {
            let at = r.min + vec2(x as f32 + 0.5, y as f32 + 0.5) * scale;
            p.circle_stroke(at, 7., Stroke::new(2.0_f32, s.nav));
            p.circle_stroke(at, 8., Stroke::new(1.0_f32, s.key));
        }
    }
}
