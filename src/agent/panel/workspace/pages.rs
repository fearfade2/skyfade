use super::*;
fn strip(ui: &mut Ui, h: f32) -> Rect {
    ui.allocate_space(vec2(ui.available_width(), h)).1
}
fn heading(ui: &mut Ui, s: &str, desc: &str) {
    let a = strip(ui, 40.);
    left(ui, a, s, 25., WHITE);
    sub(ui, desc);
    ui.add_space(24.);
}
fn setting(ui: &mut Ui, name: &str, desc: &str, control: f32) -> Rect {
    let w = ui.available_width() - control - 24.;
    let g = ui
        .painter()
        .layout(desc.to_owned(), font(13., false), SOFT, w);
    let h = (g.size().y + 50.).max(72.);
    let r = strip(ui, h);
    left(ui, place(r.min + vec2(0., 13.), w, 20.), name, 14., WHITE);
    ui.painter().galley(r.min + vec2(0., 36.), g, SOFT);
    line(ui, r);
    place(r.right_center() - vec2(control, 17.), control, 34.)
}
// egui treats Enter and Space on a focused button as a click, including
// repeated and modified key presses. A submit shortcut is never consent.
fn repeated_or_modified_confirmation(input: &egui::InputState) -> bool {
    input.events.iter().any(|event| {
        matches!(event,
            egui::Event::Key {
                key: egui::Key::Enter | egui::Key::Space,
                pressed: true,
                repeat,
                modifiers,
                ..
            } if *repeat || *modifiers != egui::Modifiers::NONE
        )
    })
}

impl Pilot {
    fn capture_notice(&self) -> String {
        let scope = if cfg!(target_os = "windows") {
            "основного экрана"
        } else {
            "всего экрана"
        };
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            let Ok(host) = self.provider.host() else {
                return "Проверьте адрес API в настройках модели.".into();
            };
            return if self.observe_only {
                format!("Один снимок {scope} и текст задачи получит {host}. Провайдер может взимать плату.")
            } else {
                format!("На каждом шаге {host} получит снимок {scope}, текст задачи и историю действий. Провайдер может взимать плату.")
            };
        }
        if self.observe_only {
            format!("Локальная модель получит один снимок {scope} и текст задачи.")
        } else {
            format!("Локальная модель получит снимки {scope}, текст задачи и историю шагов.")
        }
    }

    fn permission_contents(&self, ui: &mut Ui, padding: i8, compact: bool) -> (bool, bool) {
        let screen = ui.ctx().screen_rect();
        let w = if compact {
            (screen.width() - 52.).clamp(426., 620.)
        } else {
            426.
        };
        let gap = if compact { 5. } else { 8. };
        ui.set_width(w);
        ui.spacing_mut().item_spacing.y = gap;
        let h = strip(ui, 29.);
        let title = if self.observe_only {
            "Разрешить один снимок экрана?"
        } else {
            "Разрешить снимки экрана?"
        };
        icon(
            ui,
            h.left_center() + vec2(9., 0.),
            Icon::Screen,
            self.accent,
        );
        left(ui, h.with_min_x(h.left() + 30.), title, 20., WHITE);
        let (mode, ink) = if self.observe_only {
            (
                "Без кликов, ввода и прокрутки. Выбирать окно не нужно.",
                SOFT,
            )
        } else if self.nav {
            (
                "Наведение и прокрутка без запроса. Остальные действия подтвердите клавишей F8.",
                ACCENTS[4],
            )
        } else {
            ("Подтверждайте каждое действие клавишей F8.", SOFT)
        };
        let timing = if self.observe_only {
            "Скройте личные данные до запуска. Снимок будет сделан через 4 секунды."
        } else {
            "Доступ на одну задачу. Скройте личное. За 4 секунды выберите окно."
        };
        // Keep the destination, permissions and buttons in view. Only the
        // user's task may scroll, including with a long API host.
        let size = if compact { 13. } else { 14. };
        let notices = [
            (self.capture_notice(), SOFT),
            (mode.into(), ink),
            (timing.into(), SOFT),
        ]
        .map(|(s, color)| ui.painter().layout(s, font(size, false), color, w));
        let lines: f32 = notices.iter().map(|g| g.size().y).sum();
        let goal_pad: i8 = if compact { 6 } else { 10 };
        let fixed = 29. + 36. + gap * 5. + 2. * f32::from(padding + goal_pad) + 32.;
        let goal_h = (screen.height() - lines - fixed).clamp(20., 72.);
        egui::Frame::NONE
            .fill(FIELD)
            .inner_margin(goal_pad)
            .corner_radius(10)
            .show(ui, |ui| {
                ui.set_width(w - 2. * f32::from(goal_pad));
                // Keep one scroll state for the modal, not one per user draft.
                let mut scroll = egui::ScrollArea::vertical()
                    .max_height(goal_h)
                    .min_scrolled_height(18.)
                    .id_salt("review-goal");
                if !ui.memory(|m| m.areas().visible_last_frame(&ui.layer_id())) {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    let label = ui
                        .add(egui::Label::new(Text::new(&self.goal).size(14.).color(WHITE)).wrap());
                    if label.rect.height() > goal_h && ui.is_enabled() && ui.input(|i| i.focused) {
                        let shift = ui.input(|i| {
                            i.key_pressed(egui::Key::PageUp) as i32
                                - i.key_pressed(egui::Key::PageDown) as i32
                        });
                        if shift != 0 {
                            ui.scroll_with_delta_animation(
                                vec2(0., shift as f32 * (goal_h - 16.).max(16.)),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                    }
                });
            });
        let mut visible = ui.is_enabled() && ui.is_visible() && !ui.is_sizing_pass();
        for notice in notices {
            let bounds = ui.add(egui::Label::new(notice).selectable(false)).rect;
            visible &= ui.clip_rect().contains_rect(bounds) && screen.contains_rect(bounds);
        }
        ui.add_space(4.);
        let a = strip(ui, 36.);
        let ok = place(a.right_top() - vec2(190., 0.), 190., 36.);
        let cancel = pill(
            ui,
            place(ok.min - vec2(108., 0.), 98., 36.),
            "Отмена",
            false,
        );
        let confirm = pill(ui, ok, "Разрешить и начать", true)
            && visible
            && ui.clip_rect().contains_rect(a)
            && screen.contains_rect(a);
        (cancel, confirm)
    }

    pub(in crate::agent::panel) fn permission_dialog(&mut self, ctx: &Context) {
        let screen = ctx.screen_rect();
        let compact = screen.height() < 500.;
        let padding = if compact { 12 } else { 24 };
        let frame = egui::Frame::NONE
            .fill(Color::from_rgb(28, 28, 31))
            .corner_radius(19)
            .inner_margin(padding)
            .stroke((1., STROKE));
        let resp = egui::Modal::new(egui::Id::new("ask-permission"))
            .frame(frame)
            .backdrop_color(Color::from_black_alpha(157))
            .show(ctx, |ui| self.permission_contents(ui, padding, compact));
        let (cancel, confirm) = resp.inner;
        if cancel
            || resp.should_close()
            || ctx.input(|i| {
                !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::WindowFocused(false)))
                    || i.key_pressed(egui::Key::Escape)
                    || i.key_pressed(egui::Key::F9)
                    || i.viewport().close_requested()
                    || i.viewport().minimized == Some(true)
            })
        {
            self.permission = false;
            self.consent = false;
        } else if confirm
            && resp.is_top_modal
            && !resp.any_popup_open
            && screen.contains_rect(resp.response.rect)
            && !ctx.input(repeated_or_modified_confirmation)
        {
            self.permission = false;
            self.consent = true;
            if let Err(e) = self.start(ctx) {
                self.status = e;
                self.error = true;
            }
            self.consent = false;
        }
    }

    pub(super) fn details(&mut self, ui: &mut Ui, r: Rect) {
        let w = (r.width() - 56.).min(768.);
        let mut body = region(
            ui,
            place(
                pos2(r.center().x - w / 2., r.top() + 4.),
                w + 12.,
                r.height() - 6.,
            ),
            "content",
        );
        egui::ScrollArea::vertical().id_salt(self.page as u8).show(&mut body,|ui|{
        ui.set_width(w);
        ui.spacing_mut().item_spacing=vec2(8.,0.);
        match self.page{
            Page::General=>self.general(ui),
            Page::Voice=>self.voice_settings(ui),
            Page::Privacy=>self.privacy_settings(ui),
            Page::Settings=>self.settings(ui),
            Page::Control=>self.controls(ui),
            Page::Appearance=>self.appearance(ui),
            Page::Library=>{
                heading(ui,"Сценарии","Выберите пример и уточните задачу перед запуском.");
                for (i,(k,s,q)) in TASKS.into_iter().enumerate(){
                    let r=strip(ui,65.);
                    let resp=hit(ui,r.shrink2(vec2(0.,2.)),("template",i),false).on_hover_text(q);
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), s));
                    icon(ui,r.left_center()+vec2(18.,0.),k,self.accent);
                    left(ui,place(r.min+vec2(42.,9.),w-79.,23.),s,15.,WHITE);
                    left(ui,place(r.min+vec2(42.,32.),w-79.,23.),q,13.,SOFT);
                    icon(ui,r.right_center()-vec2(18.,0.),Icon::Next,DIM);
                    line(ui,r);
                    if resp.clicked(){self.choose(q);}
                }
            }
            Page::Help=>{
                heading(ui,"Справка","Как выполнить задачу на рабочем столе");
                for (s,q,key) in [
                    ("Подключите модель","В настройках выберите локальную модель со зрением или подключите API.",""),
                    ("Опишите задачу","Скройте личные данные и разрешите снимки на одну задачу. Если вы выбрали API, провайдер получит снимки всего экрана.","Ctrl + Enter"),
                    ("Обзор экрана","Для описания без управления выберите «Обзор экрана». Skyfade сделает один снимок через 4 секунды. Переключаться в другое окно не нужно.",""),
                    ("Задача с действиями","После запуска у вас будет четыре секунды на выбор приложения.","Alt + Tab"),
                    ("Проверьте действие","Сверьте текст и позицию на снимке перед подтверждением. Не подтверждайте платежи, удаление данных и ввод паролей.","F8"),
                    ("Остановите сеанс","Нажмите «Стоп» или F9. На Windows активное приложение тоже может получить F8 и F9. История хранится до выхода.","F9")
                ]{
                    let r=setting(ui,s,q,98.);
                    if !key.is_empty(){
                        let cap=Rect::from_center_size(r.right_center()-vec2(width(ui,key,13.)*0.5+10.,0.),vec2(width(ui,key,13.)+20.,28.));
                        ui.painter().rect_filled(cap,7,CARD);
                        text(ui,cap.center(),Align2::CENTER_CENTER,key,13.,WHITE,false);
                    }
                }
            }
            Page::Shortcuts=>self.shortcuts(ui),
            Page::Compose|Page::Review|Page::Welcome=>{}
        }
        if self.configuring() && self.display_error {
            ui.add_space(14.);
            ui.label(Text::new("Не удалось сохранить оформление. Изменения действуют в этом сеансе.").color(PINK));
        }
        ui.add_space(22.);
    });
    }
    pub(in crate::agent::panel) fn dock(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let h = place(r.min, r.width(), 55.);
        drag_title(ui, h.with_max_x(h.right() - 134.), false);
        image(
            ui,
            self.logo.id(),
            square(h.left_center() + vec2(27., 0.), 24.),
        );
        text(
            ui,
            h.left_center() + vec2(47., 0.),
            Align2::LEFT_CENTER,
            "Skyfade",
            16.,
            WHITE,
            true,
        );
        let caption = if self.observe_only {
            "Обзор экрана".into()
        } else {
            format!("Шаг {} из {MAX_STEPS}", (self.log.len() + 1).min(MAX_STEPS))
        };
        text(
            ui,
            h.left_center() + vec2(131., 0.),
            Align2::LEFT_CENTER,
            &caption,
            13.,
            SOFT,
            false,
        );
        let cancel = place(h.right_center() - vec2(118., 16.), 102., 32.);
        ui.painter()
            .rect_filled(cancel, 9, Color::from_rgb(60, 32, 39));
        let stop = hit(ui, cancel, "stop", false);
        stop.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                "Остановить задачу · F9",
            )
        });
        text(
            ui,
            cancel.center(),
            Align2::CENTER_CENTER,
            "Стоп  ·  F9",
            14.,
            PINK,
            false,
        );
        if stop.clicked() {
            self.stop.store(true, Ordering::Release);
        }
        line(ui, h);
        let bottom = place(pos2(r.left(), r.bottom() - 46.), r.width(), 46.);
        let body = Rect::from_min_max(
            h.left_bottom() + vec2(16., 11.),
            bottom.right_top() - vec2(16., 6.),
        );
        if let Some(review) = &self.review {
            let mut content = region(ui, body, "approval");
            content.spacing_mut().item_spacing.y = 9.;
            let label = content
                .add(egui::Label::new(Text::new(&review.what).size(15.).color(WHITE)).wrap());
            // A fully displayed action and its thumbnail are both required.
            // If either vanishes after arming, cancel instead of accepting F8
            // against a proposal the user can no longer inspect.
            let mut shown = false;
            let area = content.available_rect_before_wrap();
            if area.height() > 12. {
                let sz = review.preview.size_vec2();
                let scale = (186. / sz.x).min(area.height() / sz.y).min(114. / sz.y);
                let pic = Rect::from_min_size(area.min, sz * scale);
                shown = content.clip_rect().contains_rect(label.rect)
                    && content.clip_rect().contains_rect(pic)
                    && pic.width() >= 26.
                    && pic.height() >= 26.
                    && r.width() >= SIZE[0] - 1.
                    && r.height() >= SIZE[1] - 1.
                    && ui.clip_rect().contains_rect(bottom)
                    && ui.clip_rect().contains_rect(cancel)
                    && ui.input(|i| {
                        i.viewport().minimized != Some(true) && !i.viewport().close_requested()
                    });
                image(&content, review.preview.id(), pic);
                for pt in [review.point, review.end].into_iter().flatten() {
                    let at = pic.min + vec2(pt[0] * pic.width(), pt[1] * pic.height());
                    content.painter().circle_stroke(at, 6., (2., WHITE));
                    content.painter().circle_stroke(at, 4., (2., RED));
                }
                let mut reason = region(&mut content, area.with_min_x(pic.right() + 14.), "reason");
                egui::ScrollArea::vertical().show(&mut reason, |ui| sub(ui, &review.why));
            }
            if review.shown.swap(shown, Ordering::AcqRel) && !shown {
                self.stop.store(true, Ordering::Release);
            }
            ui.painter()
                .hline(bottom.x_range(), bottom.top(), (1., EDGE));
            if shown {
                let cap =
                    Rect::from_center_size(bottom.left_center() + vec2(33., 0.), vec2(34., 24.));
                ui.painter().rect_filled(cap, 6, self.accent);
                text(ui, cap.center(), Align2::CENTER_CENTER, "F8", 13., BG, true);
                text(
                    ui,
                    bottom.left_center() + vec2(61., 0.),
                    Align2::LEFT_CENTER,
                    "Подтвердить шаг в активном окне",
                    14.,
                    WHITE,
                    false,
                );
            } else {
                text(
                    ui,
                    bottom.center(),
                    Align2::CENTER_CENTER,
                    "Шаг не виден целиком. Подтверждение недоступно.",
                    14.,
                    PINK,
                    false,
                );
            }
        } else {
            let mut body_ui = region(ui, body, "progress");
            body_ui.add_space(32.);
            body_ui.horizontal(|ui| {
                if self.reduced || ui.style().animation_time == 0. {
                    let r = ui.allocate_space(vec2(17., 17.)).1;
                    icon(ui, r.center(), Icon::History, self.accent);
                } else {
                    ui.add(egui::Spinner::new().size(17.).color(self.accent));
                }
                ui.label(Text::new(&self.status).size(16.).color(WHITE));
            });
            body_ui.add_space(8.);
            let hint = if self.observe_only {
                "Один снимок без управления компьютером. Переключаться в другое окно не нужно."
            } else {
                "Проверьте цель перед подтверждением. Оставьте нужное окно активным до завершения шага."
            };
            sub(&mut body_ui, hint);
        }
    }
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
