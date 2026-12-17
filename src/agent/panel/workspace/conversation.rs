use super::*;

const DRAFT_SIZE: f32 = 15.;
const DRAFT_LIMIT: usize = 700;

// Format by count, not the last digit alone: 11, 12, 13 and 14 are exceptions.
fn steps(count: usize) -> String {
    let noun = match (count % 100, count % 10) {
        (11..=14, _) => "шагов",
        (_, 1) => "шаг",
        (_, 2..=4) => "шага",
        _ => "шагов",
    };
    format!("{count} {noun}")
}

fn button_info(ui: &Ui, response: &egui::Response, name: &str) {
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
}

fn mode_icon(observe_only: bool, nav: bool) -> Icon {
    if observe_only {
        Icon::Screen
    } else if nav {
        Icon::Pointer
    } else {
        Icon::Shield
    }
}

fn label(ui: &mut Ui, msg: &str, size: f32, c: Color, bold: bool) {
    ui.add(
        egui::Label::new(Text::new(msg).font(font(size, bold)).color(c))
            .wrap()
            .selectable(true),
    );
}
fn spacer(ui: &mut Ui, h: f32) {
    ui.add_space(h);
}
fn bubble(ui: &mut Ui, s: &str) {
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let w = (ui.available_width() * 0.83).min(608.);
        egui::Frame::NONE
            .fill(Color::from_rgb(29, 29, 32))
            .inner_margin(egui::Margin::symmetric(16, 11))
            .corner_radius(18)
            .show(ui, |ui| {
                ui.set_max_width(w - 32.);
                ui.add(
                    egui::Label::new(Text::new(s).size(14.5).color(WHITE))
                        .wrap()
                        .selectable(true),
                );
            });
    });
}

fn keypair(ui: &Ui, r: Rect, s: &str, k: &str) {
    let kw = width(ui, k, 12.) + 14.;
    let cap = Rect::from_center_size(r.right_center() - vec2(kw / 2., 0.), vec2(kw, 21.));
    left(ui, r.with_max_x(cap.left() - 5.), s, 13., INK);
    ui.painter()
        .rect_filled(cap, 6, Color::from_rgb(45, 45, 49));
    text(ui, cap.center(), Align2::CENTER_CENTER, k, 12., INK, false);
}
impl Entry {
    pub(super) fn needs_help(&self) -> bool {
        self.status.starts_with("Продолжите вручную · ")
    }
    pub(in crate::agent::panel) fn answer(&self) -> &str {
        self.status
            .strip_prefix("Ответ модели · ")
            .unwrap_or(&self.status)
    }
    pub(in crate::agent::panel) fn summary(&self) -> (&'static str, Color) {
        if self.error {
            ("Прервано", PINK)
        } else if self.needs_help() {
            ("Нужна помощь", ACCENTS[4])
        } else {
            ("Завершено", MINT)
        }
    }
}
impl Pilot {
    pub(super) fn inspector_panel(&mut self, ui: &mut Ui, r: Rect) {
        let card = r;
        ui.painter()
            .rect_filled(card, 17, Color::from_rgb(33, 33, 36));
        let x = card.left() + 17.;
        let y = card.top();
        let w = card.width() - 34.;
        let item = |v| place(pos2(x, y + v), w, 30.);
        let entry = self.current.and_then(|i| self.entries.get(i));
        left(
            ui,
            item(8.),
            if entry.is_some() {
                "Результат"
            } else {
                "Параметры задачи"
            },
            13.,
            SOFT,
        );
        let close = tool(
            ui,
            square(pos2(card.right() - 23., y + 23.), 25.),
            Icon::X,
            "Закрыть панель",
            DIM,
        );
        if close {
            self.inspector = false;
            self.inspector_manual = true;
        }
        let past = entry.is_some();
        let mut dy = 0.;
        if let Some(e) = entry {
            let r = item(39.);
            let (summary, color) = e.summary();
            ui.painter()
                .circle_filled(r.left_center() + vec2(6., 0.), 3.5, color);
            left(
                ui,
                r.with_min_x(r.left() + 21.).with_max_x(r.right() - 41.),
                summary,
                13.,
                WHITE,
            );
            text(
                ui,
                r.right_center(),
                Align2::RIGHT_CENTER,
                &format!("{} с", e.elapsed.as_secs()),
                12.,
                DIM,
                false,
            );
            dy = 30.;
        }
        let observe = entry.map_or(self.observe_only, |e| e.observe_only);
        let nav = entry.map_or(self.nav, |e| e.nav);
        let mode = if observe {
            "Обзор экрана"
        } else if nav {
            "Автонаведение"
        } else {
            "С подтверждением"
        };
        let model = entry.map_or_else(|| self.model_name(), |e| e.model.clone());
        for (i, (k, s, to)) in [
            (Icon::Layers, model.as_str(), Page::Settings),
            (mode_icon(observe, nav), mode, Page::Control),
        ]
        .into_iter()
        .enumerate()
        {
            let a = item(38. + dy + i as f32 * 32.);
            if !past {
                let resp = hit(ui, a.expand2(vec2(7., 0.)), ("jump", i), false).on_hover_text(s);
                button_info(ui, &resp, s);
                if resp.clicked() {
                    self.navigate(to);
                }
                if resp.hovered() {
                    icon(ui, a.right_center() - vec2(5., 0.), Icon::ChevronRight, INK);
                }
            } else {
                ui.interact(a, ui.id().with(("past-setting", i)), Sense::hover())
                    .on_hover_text(s);
            }
            icon(ui, a.left_center() + vec2(7., 0.), k, INK);
            left(
                ui,
                a.with_min_x(x + 23.).with_max_x(a.right() - 14.),
                s,
                13.,
                WHITE,
            );
        }
        ui.painter()
            .hline(x..=x + w, y + dy + 111., (1., Color::from_gray(53)));
        let title = item(119. + dy);
        left(ui, title, "Сочетания клавиш", 13., SOFT);
        if tool(
            ui,
            square(title.right_center() - vec2(6., 0.), 24.),
            Icon::Launch,
            "Все сочетания клавиш",
            DIM,
        ) {
            self.navigate(Page::Shortcuts);
        }
        keypair(ui, item(152. + dy), "Запуск", "Ctrl + Enter");
        keypair(ui, item(185. + dy), "Подтвердить", "F8");
        keypair(ui, item(218. + dy), "Остановить", "F9");
    }
    pub(super) fn conversation(&mut self, ui: &mut Ui, r: Rect, transition: f32) {
        let w = (r.width() - 46.).clamp(260., 736.).floor();
        let x = (r.center().x - w / 2.).round();
        let count = self.goal.chars().count();
        let counter = if count >= DRAFT_LIMIT - 100 { 71. } else { 0. };
        let extra = ui
            .painter()
            .layout(
                self.goal.clone(),
                font(DRAFT_SIZE, false),
                WHITE,
                w - 38. - counter,
            )
            .size()
            .y;
        let desired = (extra + 73.).clamp(94., (r.height() * 0.36).clamp(94., 204.));
        self.compose_height = motion::extent(ui, ui.id().with("bar-h"), desired);
        let bar = place(
            pos2(x, (r.bottom() - self.compose_height - 15.).round()),
            w,
            self.compose_height,
        );
        let status = self.error || self.speech.is_some();
        let list = place(
            pos2(x, r.top()),
            w + 10.,
            (bar.top() - r.top() - if status { 70. } else { 14. }).max(1.),
        );
        let mut body = region(ui, list, "conversation");
        body.set_opacity(0.1 + 0.9 * transition);
        let task = self
            .current
            .and_then(|i| self.entries.get(i))
            .map(|e| e.started);
        let id = ("thread", self.page as u8, task);
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(&mut body, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(7., 0.);
                spacer(ui, 14. + 6. * (1. - transition));
                match self.page {
                    Page::Welcome => self.welcome(ui, w, list.height()),
                    Page::Review => self.messages(ui, w),
                    Page::Compose => self.empty_task(ui, w, list.height()),
                    _ => {}
                }
                spacer(ui, 8.);
            });
        if status {
            let mut hint = region(
                ui,
                place(pos2(x + 5., bar.top() - 56.), w - 10., 51.),
                "warning",
            );
            egui::ScrollArea::vertical().show(&mut hint, |ui| {
                ui.label(
                    Text::new(&self.status)
                        .color(if self.error { PINK } else { INK })
                        .size(13.),
                );
            });
        }
        self.composer(ui, bar, counter);
    }
    fn welcome(&mut self, ui: &mut Ui, w: f32, h: f32) {
        // This is a sample, not the user's history. The link only fills the draft.
        spacer(ui, ((h - 411.) * 0.46).max(0.));
        let sample = "Найди слово «макет» в открытом документе";
        let cap = ui.allocate_space(vec2(w, 25.)).1;
        text(
            ui,
            cap.right_center() - vec2(8., 0.),
            Align2::RIGHT_CENTER,
            "Пример задачи",
            12.5,
            DIM,
            false,
        );
        bubble(ui, sample);
        spacer(ui, 30.);
        label(ui, "Как работает Skyfade", 18., WHITE, true);
        spacer(ui, 19.);

        let steps = [
            (
                Icon::Shield,
                "Проверьте доступ",
                "Skyfade попросит разрешение на снимки всего экрана только для этой задачи.",
            ),
            (
                Icon::Screen,
                "Перейдите в редактор",
                "После запуска у вас будет 4 секунды, чтобы переключиться в нужное окно.",
            ),
            (
                Icon::Search,
                "Проверьте действие",
                "Skyfade покажет, куда нажать. F8 подтверждает шаг, F9 останавливает задачу.",
            ),
        ];
        for (i, (kind, title, detail)) in steps.into_iter().enumerate() {
            let desc = ui
                .painter()
                .layout(detail.into(), font(13.5, false), SOFT, w - 39.);
            let row = ui.allocate_space(vec2(w, 43. + desc.size().y)).1;
            let at = row.min + vec2(10., 10.);
            if i + 1 < steps.len() {
                ui.painter()
                    .vline(at.x, at.y + 14. ..=row.bottom() - 4., (1., STROKE));
            }
            icon(ui, at, kind, INK);
            text(
                ui,
                at + vec2(23., 0.),
                Align2::LEFT_CENTER,
                title,
                14.5,
                WHITE,
                false,
            );
            ui.painter().galley(row.min + vec2(33., 25.), desc, SOFT);
        }

        let r = ui.allocate_space(vec2(w, 35.)).1;
        let action = r.with_max_x(r.left() + width(ui, "Вставить пример", 13.5) + 47.);
        let resp = hit(ui, action, "use-example", false);
        button_info(ui, &resp, "Вставить пример");
        let ink = if resp.hovered() { WHITE } else { self.accent };
        icon(ui, action.left_center() + vec2(11., 0.), Icon::Corner, ink);
        left(
            ui,
            action.with_min_x(action.left() + 26.),
            "Вставить пример",
            13.5,
            ink,
        );
        if resp.clicked() {
            self.choose(TASKS[1].2);
        }
        let more = place(
            action.right_top() + vec2(4., 0.),
            width(ui, "Как пользоваться", 13.) + 20.,
            35.,
        );
        let guide = hit(ui, more, "guide", false);
        button_info(ui, &guide, "Как пользоваться");
        if guide.clicked() {
            self.navigate(Page::Help);
        }
        left(
            ui,
            more.shrink2(vec2(8., 0.)),
            "Как пользоваться",
            13.,
            if guide.hovered() { WHITE } else { SOFT },
        );
    }

    fn empty_task(&mut self, ui: &mut Ui, w: f32, h: f32) {
        // Use the entire allocated height, not only painter coordinates: the
        // bottom row must remain reachable under zoom and multiline drafts.
        let labels = ["Описать весь экран", "Найти текст", "Нажать кнопку"];
        let sizes = labels.map(|s| width(ui, s, 13.) + 45.);
        let span = sizes.iter().sum::<f32>() + 12.;
        let stacked = w < span;
        let height = if stacked { 192. } else { 119. };
        spacer(ui, ((h - height - 23.) * 0.46).max(0.));
        let r = ui.allocate_space(vec2(w, height)).1;
        let center = r.center_top();
        text(
            ui,
            center + vec2(0., 18.),
            Align2::CENTER_CENTER,
            "С чего начнём?",
            26.,
            WHITE,
            false,
        );
        text(
            ui,
            center + vec2(0., 53.),
            Align2::CENTER_CENTER,
            "Выберите пример или опишите задачу",
            13.5,
            SOFT,
            false,
        );
        let mut x = center.x - span / 2.;
        for (i, label) in labels.into_iter().enumerate() {
            let rect = if stacked {
                place(
                    pos2(center.x - 93., center.y + 82. + i as f32 * 37.),
                    186.,
                    33.,
                )
            } else {
                place(pos2(x, center.y + 82.), sizes[i], 34.)
            };
            x += sizes[i] + 6.;
            let resp = hit(ui, rect, label, false).on_hover_text(TASKS[i].2);
            button_info(ui, &resp, label);
            let ink = if resp.hovered() || resp.has_focus() {
                WHITE
            } else {
                INK
            };
            icon(ui, rect.left_center() + vec2(17., 0.), TASKS[i].0, ink);
            left(ui, rect.with_min_x(rect.left() + 32.), label, 13., ink);
            if resp.clicked() {
                self.choose(TASKS[i].2);
            }
        }
    }

    fn messages(&mut self, ui: &mut Ui, w: f32) {
        let Some(e) = self.current.and_then(|i| self.entries.get(i)) else {
            return;
        };
        bubble(ui, &e.goal);
        spacer(ui, 18.);
        let count = e.log.len();
        let elapsed = e.elapsed.as_secs();
        let status = e.summary().0;
        let s = if count == 0 {
            format!("{status}  ·  {elapsed} с")
        } else {
            format!("{status}  ·  {elapsed} с  ·  {}", steps(count))
        };
        let head = ui.allocate_space(vec2(w, 30.)).1;
        let button = head.with_max_x(head.left() + width(ui, &s, 13.) + 33.);
        if count > 0 {
            let response = hit(ui, button, "steps", false);
            button_info(
                ui,
                &response,
                if self.show_steps {
                    "Скрыть шаги"
                } else {
                    "Показать шаги"
                },
            );
            if response.clicked() {
                self.show_steps = !self.show_steps;
            }
            icon(
                ui,
                button.right_center() - vec2(13., 0.),
                if self.show_steps {
                    Icon::Down
                } else {
                    Icon::ChevronRight
                },
                DIM,
            );
        }
        left(ui, button, &s, 13., DIM);
        let reveal = motion(ui, ui.id().with(("log", e.started)), self.show_steps, 0.19);
        if count > 0 && reveal > 0. {
            let lines: Vec<_> = e
                .log
                .iter()
                .map(|line| {
                    ui.painter()
                        .layout(line.clone(), font(13., false), SOFT, w - 38.)
                })
                .collect();
            let height = lines.iter().map(|g| g.size().y + 13.).sum::<f32>();
            let r = ui.allocate_space(vec2(w, height * reveal)).1;
            let mut steps = region(ui, r, "steps");
            steps.set_opacity(reveal);
            let mut y = r.top() + 6.;
            steps
                .painter()
                .vline(r.left() + 9., r.y_range(), (1., STROKE));
            for g in lines {
                let pt = pos2(r.left() + 9., y + 8.);
                steps.painter().circle_filled(pt, 6., BG);
                steps.painter().circle_stroke(pt, 3., (1.15, DIM));
                let dy = g.size().y + 13.;
                steps.painter().galley(pos2(r.left() + 26., y), g, SOFT);
                y += dy;
            }
        }
        spacer(ui, 9.);
        if e.error {
            label(ui, "Задача остановлена", 14., WHITE, true);
            spacer(ui, 7.);
        }
        label(
            ui,
            e.answer(),
            15.,
            if e.error { INK } else { WHITE },
            false,
        );
        spacer(ui, 13.);
        let tools = ui.allocate_space(vec2(w, 30.)).1;
        let copy = tool(
            ui,
            square(tools.left_center() + vec2(13., 0.), 26.),
            Icon::Copy,
            "Скопировать ответ",
            DIM,
        );
        let retry = place(
            tools.min + vec2(34., 0.),
            width(ui, "Повторить", 12.5) + 34.,
            29.,
        );
        let repeat =
            hit(ui, retry, "repeat", false).on_hover_text("Скопировать задачу в поле ввода");
        button_info(ui, &repeat, "Повторить");
        let ink = if repeat.hovered() { WHITE } else { DIM };
        icon(ui, retry.left_center() + vec2(12., 0.), Icon::Rotate, ink);
        left(
            ui,
            retry.with_min_x(retry.left() + 25.),
            "Повторить",
            12.5,
            ink,
        );

        let star = place(
            retry.right_top() + vec2(6., 0.),
            width(ui, "В избранное", 12.5) + 35.,
            29.,
        );
        let mut favorite = region(ui, star, "save-control");
        let save = hit(&mut favorite, star, "save-prompt", false)
            .on_hover_text("Сохранить текст задачи как шаблон");
        button_info(&favorite, &save, "В избранное");
        let ink = if save.hovered() { WHITE } else { DIM };
        sidebar::bookmark(&favorite, star.left_center() + vec2(12., 0.), ink);
        left(
            &favorite,
            star.with_min_x(star.left() + 25.),
            "В избранное",
            12.5,
            ink,
        );
        if copy {
            ui.ctx().copy_text(e.answer().to_owned());
            self.show_notice("Ответ скопирован");
        }
        if repeat.clicked() {
            self.launch_action(ui, Action::Repeat);
        }
        if save.clicked() {
            self.favorite_entry();
        }
    }

    fn composer(&mut self, ui: &mut Ui, bar: Rect, counter: f32) {
        let id = egui::Id::new("draft");
        if self.reset_draft_edit {
            // Previous tasks must not be recoverable through the new draft's undo stack.
            egui::text_edit::TextEditState::default().store(ui.ctx(), id);
            self.reset_draft_edit = false;
        }
        if self.focus_input && ui.is_enabled() && !self.searching && !self.focus_search {
            // Modal layers outlive the closing event for one egui frame. Do
            // not consume the pending focus until the draft can receive it.
            if ui.memory(|m| m.allows_interaction(ui.layer_id())) {
                ui.memory_mut(|m| m.request_focus(id));
                self.focus_input = false;
            } else {
                ui.ctx().request_repaint();
            }
        }
        let focused = ui.is_enabled() && ui.input(|i| i.focused) && ui.memory(|m| m.has_focus(id));
        let f = motion(ui, id.with("focused"), focused, 0.145);
        let paint = ui.painter().clone();
        paint.rect_filled(bar.translate(vec2(0., 2.)), 20, Color::from_black_alpha(40));
        paint.rect_filled(bar, 20, CARD);
        paint.rect_stroke(
            bar,
            20,
            (1., STROKE.lerp_to_gamma(Color::from_rgb(79, 79, 85), f)),
            StrokeKind::Inside,
        );
        let send_key = self.favorites.is_none()
            && !self.prefill_guard
            && focused
            && !self.focus_search
            && !self.permission
            && !ui.memory(|m| m.any_popup_open())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let input = place(
            bar.min + vec2(16., 14.),
            bar.width() - 32. - counter,
            bar.height() - 60.,
        );
        let mut edit = region(ui, input, "input");
        let mut overflow = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut edit, |ui| {
                let hint = if self.page == Page::Review {
                    "Опишите следующую задачу…"
                } else {
                    "Опишите задачу для Skyfade…"
                };
                // The native editor silently truncates a paste at char_limit.
                // Keep one sentinel character and reject the whole edit rather
                // than turning a shortened request into a valid instruction.
                let mut candidate = std::borrow::Cow::Borrowed(self.goal.as_str());
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut candidate)
                        .id(id)
                        .frame(false)
                        .margin(0)
                        .hint_text(Text::new(hint).color(SOFT).size(DRAFT_SIZE))
                        .desired_rows(1)
                        .desired_width(f32::INFINITY)
                        .font(font(DRAFT_SIZE, false))
                        .char_limit(DRAFT_LIMIT + 1),
                );
                if resp.changed() {
                    let next = candidate.into_owned();
                    self.cancel_speech();
                    self.consent = false;
                    overflow = next.chars().count() > DRAFT_LIMIT;
                    self.error = overflow;
                    if overflow {
                        self.reset_draft_edit = true;
                        self.status = format!(
                            "Текст не добавлен: в задаче может быть до {DRAFT_LIMIT} символов."
                        );
                        ui.ctx().request_discard("preserve the unmodified task");
                        ui.ctx().request_repaint();
                    } else {
                        self.goal = next;
                    }
                }
            });
        if ui.is_enabled()
            && !self.permission
            && ui.input(|s| {
                s.pointer.primary_pressed()
                    && s.pointer
                        .interact_pos()
                        .is_some_and(|p| input.expand(5.).contains(p))
            })
            && !ui.memory(|m| m.any_popup_open())
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        if counter > 0. {
            let count = self.goal.chars().count();
            let ink = if count >= DRAFT_LIMIT {
                ACCENTS[4]
            } else {
                SOFT
            };
            let at = bar.right_top() + vec2(-16., 22.);
            text(
                ui,
                at,
                Align2::RIGHT_CENTER,
                &format!("{count} / {DRAFT_LIMIT}"),
                11.5,
                ink,
                false,
            );
        }
        let y = bar.bottom() - 24.;
        let add = square(pos2(bar.left() + 23., y), 30.);
        let resp = hit(ui, add, "add", false).on_hover_text("Добавить сценарий");
        button_info(ui, &resp, "Добавить сценарий");
        icon(
            ui,
            add.center(),
            Icon::Plus,
            if resp.hovered() { WHITE } else { INK },
        );
        let items = TASKS
            .iter()
            .enumerate()
            .map(|(i, (k, s, _))| (*k, *s, "", Action::Task(i)))
            .collect::<Vec<_>>();
        if let Some(act) = menu(ui, &resp, true, &items) {
            self.launch_action(ui, act);
        }
        let send = square(pos2(bar.right() - 24., y), 32.);
        let mic = square(send.center() - vec2(37., 0.), 30.);
        let gate_left = add.right() + 3.;
        let model_right = mic.left() - 4.;
        let room = model_right - gate_left - 6.;
        let narrow = room < 308.;
        let (long, short, tip) = if self.observe_only {
            ("Обзор экрана", "Обзор", "Один снимок экрана, без действий")
        } else if self.nav {
            (
                "Автонаведение",
                "Авто",
                "Автонаведение и прокрутка без подтверждения",
            )
        } else {
            (
                "С подтверждением",
                "С F8",
                "Подтверждать каждый шаг клавишей F8",
            )
        };
        let gate = if narrow { short } else { long };
        let gate_w = (width(ui, gate, 13.) + 48.).min((room - 51.).max(46.));
        let gate_rect = place(pos2(gate_left, y - 15.), gate_w, 30.);
        let resp = hit(ui, gate_rect, "access", false).on_hover_text(tip);
        button_info(ui, &resp, &format!("Режим: {long}"));
        let ink = if self.nav { ACCENTS[4] } else { self.accent };
        icon(
            ui,
            gate_rect.left_center() + vec2(13., 0.),
            mode_icon(self.observe_only, self.nav),
            ink,
        );
        let gate_text = gate_rect
            .with_min_x(gate_rect.left() + 26.)
            .with_max_x(gate_rect.right() - 17.);
        left(ui, gate_text, gate, 13., ink);
        icon(
            ui,
            gate_rect.right_center() - vec2(10., 0.),
            Icon::Down,
            ink,
        );
        if let Some(act) = menu(
            ui,
            &resp,
            true,
            &[
                (
                    if !self.nav && !self.observe_only {
                        Icon::Check
                    } else {
                        Icon::Shield
                    },
                    "Подтверждать каждый шаг",
                    "",
                    Action::Manual,
                ),
                (
                    if self.nav { Icon::Check } else { Icon::Pointer },
                    "Автонаведение и прокрутка",
                    "",
                    Action::Auto,
                ),
                (
                    if self.observe_only {
                        Icon::Check
                    } else {
                        Icon::Screen
                    },
                    "Обзор экрана · без действий",
                    "",
                    Action::Observe,
                ),
                (
                    Icon::Sliders,
                    "Настройки управления",
                    "",
                    Action::Page(Page::Control),
                ),
            ],
        ) {
            self.launch_action(ui, act);
        }
        let name = self.model_name();
        #[cfg(feature = "remote-providers")]
        let local = !self.cloud;
        #[cfg(not(feature = "remote-providers"))]
        let local = true;
        let model = if narrow && local {
            "Локально"
        } else {
            &name
        };
        let model_w = (width(ui, model, 13.) + 33.).min(room - gate_w);
        let model_rect = place(pos2(model_right - model_w, y - 15.), model_w, 30.);
        let resp = hit(ui, model_rect, "model", false).on_hover_text(&name);
        button_info(ui, &resp, &format!("Модель: {name}"));
        left(
            ui,
            place(model_rect.min + vec2(7., 0.), model_w - 27., 30.),
            model,
            13.,
            WHITE,
        );
        icon(
            ui,
            model_rect.right_center() - vec2(11., 0.),
            Icon::Down,
            SOFT,
        );
        let provider_items = [
            (
                if local { Icon::Check } else { Icon::Screen },
                "Локальная модель",
                "",
                Action::Local,
            ),
            #[cfg(feature = "remote-providers")]
            (
                if local { Icon::Globe } else { Icon::Check },
                "Через API",
                "",
                Action::Cloud,
            ),
            (
                Icon::Sliders,
                "Модель и доступ",
                "",
                Action::Page(Page::Settings),
            ),
        ];
        if let Some(act) = menu(ui, &resp, true, &provider_items) {
            self.launch_action(ui, act);
        }
        if tool(
            ui,
            mic,
            if self.speech.is_some() {
                Icon::SquareStop
            } else {
                Icon::Voice
            },
            if self.speech.is_some() {
                "Остановить запись"
            } else {
                "Диктовать задачу"
            },
            if self.speech.is_some() { PINK } else { INK },
        ) {
            if self.speech.is_some() {
                self.cancel_speech();
            } else {
                self.speech();
            }
        }
        let enabled = self.favorites.is_none()
            && !self.prefill_guard
            && ui.is_enabled()
            && !overflow
            && !self.goal.trim().is_empty()
            && self.speech.is_none()
            && !self.permission;
        let resp = ui
            .interact(
                send,
                ui.id().with("send"),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            )
            .on_hover_cursor(if enabled {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Default
            })
            .on_hover_text(if self.goal.trim().is_empty() {
                "Сначала опишите задачу"
            } else {
                "Запустить задачу  ·  Ctrl+Enter"
            });
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Запустить задачу")
        });
        let ready = motion(ui, resp.id.with("enabled"), enabled, 0.145);
        let hot = motion(ui, resp.id.with("hover"), enabled && resp.hovered(), 0.11);
        let down = motion(
            ui,
            resp.id.with("press"),
            enabled && resp.is_pointer_button_down_on(),
            0.08,
        );
        paint.circle_filled(
            send.center(),
            15. + hot - 1.6 * down,
            Color::from_gray(136).lerp_to_gamma(WHITE, ready),
        );
        icon(ui, send.center(), Icon::Arrow, BG);
        if resp.has_focus() {
            paint.circle_stroke(send.center(), 17., (1., DIM));
        }
        if enabled && (resp.clicked() || send_key) {
            match crate::chat::checked_len(&self.goal, DRAFT_LIMIT).and_then(|_| self.model()) {
                Ok(_) => {
                    self.permission = true;
                    self.error = false;
                }
                Err(e) => {
                    self.status = e;
                    self.error = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn step_labels_follow_russian_plural_rules() {
        for (n, expected) in [
            (0, "0 шагов"),
            (1, "1 шаг"),
            (2, "2 шага"),
            (5, "5 шагов"),
            (11, "11 шагов"),
            (14, "14 шагов"),
            (21, "21 шаг"),
            (112, "112 шагов"),
        ] {
            assert_eq!(steps(n), expected);
        }
    }

    fn frame(ctx: &Context, app: &mut Pilot, events: Vec<egui::Event>) {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(790., 600.))),
                focused: true,
                events,
                ..Default::default()
            },
            |ctx| app.draw_frame(ctx),
        );
    }

    fn command(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }
    }

    #[test]
    fn oversized_paste_never_submits_a_truncated_draft_or_replaces_the_selection() {
        use egui::{Event::Paste, Key};
        let ctx = Context::default();
        crate::ui::init_agent_test_fonts(&ctx);
        let mut app = Pilot::with_context(&ctx, 0);
        app.reduced = true;
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![command(Key::N, true)]);
        frame(&ctx, &mut app, vec![command(Key::N, false)]);
        frame(&ctx, &mut app, vec![Paste("я".repeat(DRAFT_LIMIT + 1))]);
        assert!(app.goal.is_empty() && app.error);
        assert!(app.status.contains("700"));

        let original = "Сохрани черновик";
        frame(&ctx, &mut app, vec![Paste(original.into())]);
        assert_eq!(app.goal, original);
        assert!(!app.error);
        frame(&ctx, &mut app, vec![command(Key::A, true)]);
        frame(&ctx, &mut app, vec![command(Key::A, false)]);
        frame(
            &ctx,
            &mut app,
            vec![Paste("ё".repeat(701)), command(Key::Enter, true)],
        );
        frame(&ctx, &mut app, vec![command(Key::Enter, false)]);
        assert_eq!(app.goal, original);
        assert!(app.error && !app.permission && !app.consent && app.active.is_none());

        // Replacing a selection, including non-ASCII input, is judged by the
        // final character count. Neither byte size nor the old text count.
        frame(&ctx, &mut app, vec![command(Key::A, true)]);
        frame(&ctx, &mut app, vec![command(Key::A, false)]);
        let full = "я".repeat(DRAFT_LIMIT);
        frame(&ctx, &mut app, vec![Paste(full.clone())]);
        assert_eq!(app.goal, full);
        assert!(!app.error && !app.permission && app.active.is_none());
        frame(&ctx, &mut app, vec![Paste("!".into())]);
        assert_eq!(app.goal, full);
        assert!(app.error && !app.permission && app.active.is_none());
    }
}
