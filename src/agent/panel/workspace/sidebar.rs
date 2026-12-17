use super::*;

// Search never changes the task or the text handed to the model.
fn normalize(s: &str) -> String {
    s.trim().to_lowercase().replace('ё', "е")
}

fn matches(s: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let text = normalize(s);
    query.split_whitespace().all(|word| text.contains(word))
}

fn button_info(ui: &Ui, response: &egui::Response, name: &str, active: bool) {
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, name)
    });
}

// Matches the 16-point grid used by the shared outline icons.
pub(super) fn bookmark(ui: &Ui, at: Pos2, ink: Color) {
    let edge = |x, y| at + vec2(x, y);
    ui.painter().add(egui::Shape::closed_line(
        vec![
            edge(-4.5, 6.),
            edge(-4.5, -4.5),
            edge(-4., -5.5),
            edge(-3., -6.),
            edge(3., -6.),
            edge(4., -5.5),
            edge(4.5, -4.5),
            edge(4.5, 6.),
            edge(0., 3.),
        ],
        egui::Stroke::new(1.15_f32, ink),
    ));
}

fn search(ui: &mut Ui, r: Rect, query: &mut String, focus: bool, hint: &str) {
    let id = ui.id().with(("text-filter", hint));
    if !ui.is_enabled() {
        ui.memory_mut(|m| m.surrender_focus(id));
    } else if focus {
        if query.is_empty() {
            egui::text_edit::TextEditState::default().store(ui.ctx(), id);
        }
        ui.memory_mut(|m| m.request_focus(id));
    }
    let active = ui.is_enabled() && ui.memory(|m| m.has_focus(id));
    ui.painter().rect_stroke(
        r,
        16,
        (1., if active { DIM } else { STROKE }),
        StrokeKind::Inside,
    );
    icon(ui, r.left_center() + vec2(17., 0.), Icon::Search, DIM);
    let bounds = r.shrink2(vec2(32., 2.));
    let mut field = region(ui, bounds, "filter");
    field.put(
        bounds,
        egui::TextEdit::singleline(query)
            .id(id)
            .frame(false)
            .vertical_align(Align::Center)
            .font(font(13., false))
            .hint_text(Text::new(hint).color(DIM))
            .char_limit(700)
            .desired_width(bounds.width()),
    );
    if !query.is_empty()
        && tool(
            ui,
            square(r.right_center() - vec2(16., 0.), 23.),
            Icon::X,
            "Очистить поиск",
            DIM,
        )
    {
        query.clear();
        egui::text_edit::TextEditState::default().store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
}
fn group(ui: &mut Ui, r: Rect, s: &str, show: &mut bool) {
    let response = ui
        .interact(r, ui.id().with(s), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    button_info(ui, &response, s, *show);
    let ink = if response.hovered() || response.has_focus() {
        INK
    } else {
        DIM
    };
    left(ui, r.with_min_x(r.left() + 8.), s, 13., ink);
    let x = r.left() + width(ui, s, 13.) + 19.;
    if response.hovered() || response.has_focus() || !*show {
        icon(
            ui,
            pos2(x, r.center().y),
            if *show {
                Icon::Down
            } else {
                Icon::ChevronRight
            },
            ink,
        );
    }
    if response.clicked() {
        *show = !*show;
    }
}
impl Pilot {
    fn settings_rail(&mut self, ui: &mut Ui, r: Rect) {
        let x = r.left() + 8.;
        let w = r.width() - 16.;
        let item = |y| place(pos2(x, r.top() + y), w, 31.);
        if row(ui, item(0.), Icon::Back, "Вернуться в приложение", false) {
            self.return_to_app();
        }
        let focus = std::mem::take(&mut self.focus_search);
        search(
            ui,
            item(46.),
            &mut self.last_settings,
            focus,
            "Поиск настроек",
        );
        let q = normalize(&self.last_settings);
        let list = place(pos2(x, r.top() + 91.), w, (r.height() - 139.).max(1.));
        let mut menu_ui = region(ui, list, "settings-sections");
        let mut destination = None;
        egui::ScrollArea::vertical()
            .id_salt("settings-nav")
            .auto_shrink([false, false])
            .show(&mut menu_ui, |ui| {
                ui.set_width(w - 5.);
                ui.spacing_mut().item_spacing.y = 1.;
                let mut found = false;
                for (group, options) in [
                    (
                        "Приложение",
                        &[
                            (
                                Icon::Settings,
                                "Общие",
                                Page::General,
                                "запуск начальный экран панель панели подробности история недавние примеры быстрые действия сброс трей трее tray фоновый режим закрытие",
                            ),
                            (
                                Icon::Palette,
                                "Внешний вид",
                                Page::Appearance,
                                "оформление тема цвет акцент hex анимация анимации движение эффекты",
                            ),
                            (
                                Icon::Voice,
                                "Голос и ввод",
                                Page::Voice,
                                "микрофон запись диктовка речь пакет распознавание",
                            ),
                            (
                                Icon::Keyboard,
                                "Сочетания клавиш",
                                Page::Shortcuts,
                                "клавиатура горячие клавиши ctrl enter esc f8 f9",
                            ),
                        ][..],
                    ),
                    (
                        "Подключения",
                        &[
                            (
                                Icon::Sliders,
                                "Модель и доступ",
                                Page::Settings,
                                "api сервер ключ подключение локально локальная llama.cpp провайдер провайдеры каталог модели endpoint url openai список",
                            ),
                            (
                                Icon::Screen,
                                "Управление компьютером",
                                Page::Control,
                                "действия навигация мышь прокрутка контроль компьютер пк рабочий стол обзор экрана подтверждение f8 f9",
                            ),
                        ][..],
                    ),
                    (
                        "Данные и безопасность",
                        &[(
                            Icon::Shield,
                            "Конфиденциальность",
                            Page::Privacy,
                            "разрешения снимки экран история хранение передача данные удаление безопасность",
                        )][..],
                    ),
                ] {
                    let mut first = true;
                    for &(icon, name, page, terms) in options {
                        if !q.is_empty() && !matches(&format!("{group} {name} {terms}"), &q) {
                            continue;
                        }
                        found = true;
                        if first {
                            let rect = ui.allocate_space(vec2(ui.available_width(), 26.)).1;
                            left(ui, rect.shrink2(vec2(8., 0.)), group, 12.5, DIM);
                            ui.add_space(4.);
                            first = false;
                        }
                        let rect = ui.allocate_space(vec2(ui.available_width(), 31.)).1;
                        let label = if page == Page::Control && rect.width() < 221. {
                            "Управление ПК"
                        } else {
                            name
                        };
                        if row(ui, rect, icon, label, self.page == page) {
                            destination = Some(page);
                        }
                    }
                    if !first {
                        ui.add_space(14.);
                    }
                }
                if !found {
                    let rect = ui.allocate_space(vec2(ui.available_width(), 31.)).1;
                    left(
                        ui,
                        rect.shrink2(vec2(8., 0.)),
                        "Ничего не найдено",
                        13.,
                        DIM,
                    );
                }
            });
        if let Some(page) = destination {
            self.navigate(page);
        }
        left(
            ui,
            place(pos2(x + 8., r.bottom() - 45.), w - 16., 31.),
            &format!("Skyfade  {}", env!("CARGO_PKG_VERSION")),
            12.,
            DIM,
        );
    }
    pub(super) fn rail(&mut self, ui: &mut Ui, r: Rect) {
        if self.configuring() {
            self.settings_rail(ui, r);
            return;
        }
        let x = r.left() + 8.;
        let w = r.width() - 18.;
        let y = r.top();
        let item = |h| place(pos2(x, y + h), w, 31.);
        let brand = place(pos2(x, y + 5.), 111., 34.);
        let resp = hit(ui, brand, "brand", false);
        button_info(ui, &resp, "Меню Skyfade", false);
        text(
            ui,
            brand.left_center() + vec2(8., 0.),
            Align2::LEFT_CENTER,
            "Skyfade",
            17.,
            INK,
            true,
        );
        icon(ui, brand.left_center() + vec2(91., 0.), Icon::Down, DIM);
        if let Some(act) = menu(
            ui,
            &resp,
            false,
            &[
                (
                    Icon::Screen,
                    "Начало работы",
                    "",
                    Action::Page(Page::Welcome),
                ),
                (
                    Icon::Settings,
                    "Настройки",
                    "Ctrl+,",
                    Action::Page(Page::General),
                ),
                (Icon::Help, "Справка", "", Action::Page(Page::Help)),
            ],
        ) {
            self.launch_action(ui, act);
        }
        let filter = square(pos2(r.right() - 66., y + 22.), 28.);
        let resp = hit(ui, filter, "filter", self.reverse || self.failed_only)
            .on_hover_text("Порядок и фильтр задач");
        button_info(
            ui,
            &resp,
            "Порядок и фильтр задач",
            self.reverse || self.failed_only,
        );
        icon(
            ui,
            filter.center(),
            Icon::Filter,
            if self.reverse || self.failed_only {
                WHITE
            } else {
                DIM
            },
        );
        if let Some(act) = menu(
            ui,
            &resp,
            false,
            &[
                (
                    Icon::History,
                    if self.reverse {
                        "Сначала новые"
                    } else {
                        "Сначала старые"
                    },
                    "",
                    Action::Reverse,
                ),
                (
                    Icon::Filter,
                    if self.failed_only {
                        "Все задачи"
                    } else {
                        "Только с ошибками"
                    },
                    "",
                    Action::Errors,
                ),
            ],
        ) {
            self.launch_action(ui, act);
        }
        if tool(
            ui,
            square(pos2(r.right() - 30., y + 22.), 28.),
            if self.searching {
                Icon::X
            } else {
                Icon::Search
            },
            if self.searching {
                "Закрыть поиск  ·  Esc"
            } else {
                "Поиск по задачам  ·  Ctrl+K"
            },
            DIM,
        ) {
            self.toggle_search();
        }
        let opened = motion(ui, ui.id().with("search"), self.searching, 0.17);
        if self.searching || opened > 0. {
            let field = item(45.);
            let mut child = region(ui, field.expand(1.), "find");
            if !self.searching || !ui.is_enabled() {
                child.disable();
            }
            child.set_opacity(opened);
            // Give the editor room to open. Never overlap the first row's hit area.
            child.shrink_clip_rect(
                field
                    .with_max_y(field.top() + opened * field.height())
                    .expand(1.),
            );
            search(
                &mut child,
                field,
                &mut self.query,
                self.focus_search,
                "Поиск по задачам",
            );
            if child.is_enabled() {
                self.focus_search = false;
            }
        }

        // Pin the footer independently of the list. At high zoom the entire
        // navigation scrolls; at typical sizes the top five commands stay put.
        let body = Rect::from_min_max(
            item(53. + (39. * opened).round()).min,
            pos2(x + w, r.bottom() - 53.),
        );
        let mut nav = region(ui, body, "rail-body");
        nav.spacing_mut().item_spacing.y = 0.;
        let compact = body.height() < 314.;
        if !compact {
            self.main_links(&mut nav);
        }
        egui::ScrollArea::vertical()
            .id_salt(("rail-scroll", self.searching, self.failed_only))
            .auto_shrink([false, false])
            .show(&mut nav, |ui| {
                ui.set_width(w - 3.);
                if compact {
                    self.main_links(ui);
                }
                self.groups(ui);
            });

        let footer = place(pos2(x, r.bottom() - 43.), w - 42., 35.);
        let resp = hit(ui, footer, "settings", false).on_hover_text("Настройки  ·  Ctrl+,");
        button_info(ui, &resp, "Настройки", false);
        image(
            ui,
            self.logo.id(),
            square(footer.left_center() + vec2(17., 0.), 20.),
        );
        left(ui, footer.with_min_x(x + 34.), "Настройки", 13.5, INK);
        if resp.clicked() {
            self.navigate(Page::General);
        }
        if tool(
            ui,
            square(pos2(r.right() - 26., footer.center().y), 30.),
            Icon::Help,
            "Как пользоваться",
            SOFT,
        ) {
            self.navigate(Page::Help);
        }
    }

    fn main_links(&mut self, ui: &mut Ui) {
        for (i, (k, label, page)) in [
            (Icon::Write, "Новая задача", Page::Compose),
            (Icon::Layers, "Сценарии", Page::Library),
            (Icon::Screen, "Рабочий стол", Page::Control),
            (Icon::Sliders, "Модель и доступ", Page::Settings),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 2 {
                let r = ui.allocate_space(vec2(ui.available_width(), 31.)).1;
                let mut favorite = region(ui, r, "favorites-control");
                let resp = hit(&mut favorite, r, "favorites", false);
                button_info(&favorite, &resp, "Избранное", false);
                let ink = if resp.hovered() { WHITE } else { INK };
                bookmark(&favorite, r.left_center() + vec2(16., 0.), ink);
                left(
                    &favorite,
                    r.with_min_x(r.left() + 32.),
                    "Избранное",
                    13.5,
                    ink,
                );
                if resp.clicked() {
                    self.open_favorites();
                }
            }
            let r = ui.allocate_space(vec2(ui.available_width(), 31.)).1;
            if row(ui, r, k, label, self.page == page) {
                if page == Page::Compose {
                    self.fresh();
                } else {
                    self.navigate(page);
                }
            }
        }
        ui.add_space(16.);
    }

    fn groups(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let show = motion(
            ui,
            ui.id().with("templates"),
            self.show_presets && !self.searching,
            0.17,
        );
        let heading = motion(ui, ui.id().with("quick-heading"), !self.searching, 0.17);
        if heading > 0. {
            let r = ui.allocate_space(vec2(w, 34. * heading)).1;
            let mut title = region(ui, r, "quick-title");
            title.set_opacity(heading);
            if self.searching {
                title.disable();
            }
            group(
                &mut title,
                place(r.min, w, 31.),
                "Быстрые действия",
                &mut self.show_presets,
            );
        }
        if show > 0. {
            let r = ui.allocate_space(vec2(w, 93. * show)).1;
            let mut child = region(ui, r, "quick");
            child.set_opacity(show);
            if self.searching || !self.show_presets {
                child.disable();
            }
            for (i, label) in ["Описать весь экран", "Найти текст", "Нажать кнопку"]
                .iter()
                .enumerate()
            {
                let (k, _, s) = TASKS[i];
                let item = place(r.min + vec2(0., 31. * i as f32), w, 31.);
                if row(&mut child, item, k, label, false) {
                    self.choose(s);
                }
            }
        }
        ui.add_space(15. * heading);
        let head = ui.allocate_space(vec2(w, 32.)).1;
        let title = head.with_max_x(head.right() - 31.);
        if self.searching {
            left(
                ui,
                title.shrink2(vec2(8., 0.)),
                if self.failed_only {
                    "Поиск в ошибках"
                } else {
                    "Результаты"
                },
                13.,
                DIM,
            );
        } else {
            group(
                ui,
                title,
                if self.failed_only {
                    "С ошибками"
                } else {
                    "Недавние"
                },
                &mut self.show_recent,
            );
        }
        if !self.entries.is_empty()
            && !self.searching
            && tool(
                ui,
                square(head.right_center() - vec2(14., 0.), 27.),
                Icon::Trash,
                "Очистить всю историю",
                DIM,
            )
        {
            self.launch_action(ui, Action::Clear);
        }
        let visible = self.show_recent || self.searching || self.editing;
        let a = motion(ui, ui.id().with("recent"), visible, 0.17);
        if a > 0. {
            ui.scope(|ui| {
                ui.set_opacity(a);
                if !visible {
                    ui.disable();
                }
                self.history(ui);
            });
        }
    }

    fn history(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        if self.editing {
            let title = ui.allocate_space(vec2(w, 26.)).1;
            left(
                ui,
                title.shrink2(vec2(8., 0.)),
                "Очистить всю историю?",
                13.,
                INK,
            );
            let r = ui.allocate_space(vec2(w, 36.)).1;
            let half = (w - 6.) / 2.;
            if pill(ui, place(r.min, half, 30.), "Очистить", false) {
                self.entries.clear();
                self.reset_draft_edit = true;
                self.back.retain(|l| l.index.is_none());
                self.forward.retain(|l| l.index.is_none());
                if self.page == Page::Review {
                    self.switch(Location {
                        page: Page::Compose,
                        index: None,
                    });
                }
                self.editing = false;
                self.failed_only = false;
            }
            if pill(
                ui,
                place(r.min + vec2(half + 6., 0.), half, 30.),
                "Отмена",
                false,
            ) {
                self.editing = false;
            }
        }

        let count = self.entries.len();
        let q = normalize(&self.query);
        let mut any = false;
        for n in 0..count {
            let i = if self.reverse { count - 1 - n } else { n };
            let e = &self.entries[i];
            if (self.failed_only && !e.error) || !matches(&e.goal, &q) {
                continue;
            }
            let r = ui.allocate_space(vec2(w, 31.)).1;
            let selected = self.current == Some(i);
            let response = hit(ui, r, ("entry", e.started), selected);
            let (summary, tint) = e.summary();
            let response = response.on_hover_ui(|ui| {
                ui.label(&e.goal);
                ui.label(Text::new(summary).color(SOFT).size(12.));
            });
            let title = if e.goal.contains(['\n', '\r', '\t']) || e.goal.contains("  ") {
                std::borrow::Cow::Owned(e.goal.split_whitespace().collect::<Vec<_>>().join(" "))
            } else {
                std::borrow::Cow::Borrowed(e.goal.trim())
            };
            button_info(ui, &response, &title, selected);
            let mut label = r.shrink2(vec2(8., 0.));
            if e.error || e.needs_help() {
                label.max.x -= 17.;
                ui.painter()
                    .circle_filled(r.right_center() - vec2(12., 0.), 3., tint);
            }
            left(
                ui,
                label,
                &title,
                13.5,
                if selected || response.hovered() {
                    WHITE
                } else {
                    INK
                },
            );
            if response.clicked() {
                self.open_entry(i);
            }
            any = true;
        }
        if !self.failed_only && matches("Начало работы Skyfade", &q) {
            let r = ui.allocate_space(vec2(w, 31.)).1;
            let selected = self.page == Page::Welcome;
            let response = hit(ui, r, "intro", selected);
            button_info(ui, &response, "Начало работы", selected);
            left(
                ui,
                r.shrink2(vec2(8., 0.)),
                "Начало работы",
                13.5,
                if selected || response.hovered() {
                    WHITE
                } else {
                    INK
                },
            );
            if response.clicked() {
                self.navigate(Page::Welcome);
            }
            any = true;
        }
        if !any {
            let r = ui.allocate_space(vec2(w, 31.)).1;
            left(
                ui,
                r.shrink2(vec2(8., 0.)),
                if self.failed_only && q.is_empty() {
                    "Нет задач с ошибками"
                } else {
                    "Ничего не найдено"
                },
                13.,
                DIM,
            );
            if self.failed_only {
                let reset = ui.allocate_space(vec2(w, 31.)).1;
                if row(ui, reset, Icon::Filter, "Показать все задачи", false) {
                    self.launch_action(ui, Action::Errors);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_for_tasks_and_settings_uses_all_terms_and_preserves_input() {
        let goal = "Найди в документе\n   отчёт за март";
        let q = normalize("  ОТЧЕТ  НАЙДИ   ");
        assert!(matches(goal, &q));
        assert!(matches(
            "Общие · Фоновый режим · трей",
            &normalize("  тРей режим")
        ));
        assert!(matches(goal, &normalize("   ")));
        assert!(!matches(goal, &normalize("отчёт апрель")));
        assert_eq!(goal, "Найди в документе\n   отчёт за март");
    }
}
