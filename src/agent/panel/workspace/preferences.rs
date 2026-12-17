//! Preferences use the same content column on every screen. Each row owns
//! its full height, including wrapped copy. Painting a control cannot move
//! a following row or its separator.
use super::*;
#[cfg(feature = "remote-providers")]
mod catalog;
#[cfg(feature = "remote-providers")]
mod provider;

const CAPTION: Color = Color::from_rgb(156, 156, 164);
const RULE: Color = Color::from_rgb(34, 34, 37);
const OUTLINE: Color = Color::from_rgb(43, 43, 47);

fn strip(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_space(vec2(ui.available_width(), height)).1
}

fn heading(ui: &mut Ui, title: &str, subtitle: &str) {
    let title_rect = strip(ui, 33.);
    left(ui, title_rect, title, 24., WHITE);
    ui.add_space(6.);
    let galley = ui.painter().layout(
        subtitle.to_owned(),
        font(14., false),
        CAPTION,
        ui.available_width(),
    );
    let space = strip(ui, galley.size().y);
    ui.painter().galley(space.min, galley, CAPTION);
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(23.);
    let space = strip(ui, 36.);
    left(ui, space.translate(vec2(0., -3.)), title, 15., WHITE);
    ui.painter()
        .hline(space.x_range(), space.bottom(), (1., RULE));
}

/// Reserve centered control space and lay out both pieces of copy as one group.
fn setting(ui: &mut Ui, name: &str, description: &str, width: f32) -> Rect {
    let full = ui.available_width();
    let width = width.min(full);
    let inline = full - width - 24.;
    // Side-by-side controls on desktop; stack fields under their labels
    // instead of squeezing both into narrow strings in a small viewport.
    let stacked = width > 104. && inline < if description.is_empty() { 116. } else { 172. };
    let available = if stacked { full } else { inline.max(40.) };
    let label = ui
        .painter()
        .layout(name.to_owned(), font(13.5, false), WHITE, available);
    let note = (!description.is_empty()).then(|| {
        ui.painter().layout(
            description.to_owned(),
            font(13., false),
            CAPTION,
            available.min(540.),
        )
    });
    let text_height = label.size().y + note.as_ref().map_or(0., |g| g.size().y + 4.);
    let height = if stacked {
        text_height + 64.
    } else {
        (text_height + 26.).max(if note.is_some() { 64. } else { 51. })
    };
    let bounds = strip(ui, height.ceil());
    let top = if stacked {
        bounds.left_top() + vec2(0., 12.)
    } else {
        bounds.left_center() - vec2(0., text_height * 0.5)
    };
    let offset = label.size().y + 4.;
    ui.painter().galley(top, label, WHITE);
    if let Some(g) = note {
        ui.painter().galley(top + vec2(0., offset), g, CAPTION);
    }
    ui.painter()
        .hline(bounds.x_range(), bounds.bottom(), (1., RULE));
    if stacked {
        Rect::from_min_size(bounds.left_bottom() - vec2(0., 42.), vec2(width, 30.))
    } else {
        Rect::from_center_size(
            bounds.right_center() - vec2(width * 0.5, 0.),
            vec2(width, 30.),
        )
    }
}

fn toggle(ui: &mut Ui, name: &str, description: &str, value: &mut bool, accent: Color) {
    let target = setting(ui, name, description, 36.);
    let mut resp = ui
        .interact(target, ui.id().with(name), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, name)
    });
    let t = motion(ui, resp.id.with("slide"), *value, 0.16);
    let hot = motion(ui, resp.id.with("hover"), resp.hovered(), 0.16);
    let track = Rect::from_center_size(target.right_center() - vec2(16., 0.), vec2(32., 20.));
    let off = Color::from_rgb(42, 42, 46).lerp_to_gamma(STROKE, hot);
    let active = accent.lerp_to_gamma(BG, 0.12 - 0.09 * hot);
    ui.painter()
        .rect_filled(track, 10, off.lerp_to_gamma(active, t));
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(track.expand(2.), 12, (1., CAPTION), StrokeKind::Inside);
    }
    let center = track.center() + vec2(12. * (t - 0.5), 0.);
    let radius = if resp.is_pointer_button_down_on() {
        7.
    } else {
        8.
    };
    // Keep an on-state thumb legible with custom light (including white) accents.
    let thumb = if t > 0.6
        && super::super::display_prefs::luminance([active.r(), active.g(), active.b()]) > 0.295
    {
        BG
    } else {
        Color::WHITE
    };
    ui.painter().circle_filled(center, radius, thumb);
}

fn small_button(ui: &mut Ui, r: Rect, s: &str) -> bool {
    action_button(ui, r, s, None, true)
}

fn action_button(ui: &mut Ui, r: Rect, label: &str, color: Option<Color>, enabled: bool) -> bool {
    let enabled = ui.is_enabled() && enabled;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(r, ui.id().with(label), sense);
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hot = motion(ui, resp.id.with("hover"), enabled && resp.hovered(), 0.14);
    let (fill, ink) = match color {
        Some(color) if enabled => (color.lerp_to_gamma(Color::WHITE, hot * 0.14), BG),
        _ => (
            FIELD.lerp_to_gamma(CARD, hot),
            if enabled { WHITE } else { DIM },
        ),
    };
    let pressed = motion(
        ui,
        resp.id.with("pressed"),
        enabled && resp.is_pointer_button_down_on(),
        0.075,
    );
    ui.painter().rect_filled(r.shrink(pressed), 8, fill);
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(r.expand(2.), 10, (1., CAPTION), StrokeKind::Inside);
    }
    text(
        ui,
        r.center(),
        Align2::CENTER_CENTER,
        label,
        13.,
        ink,
        false,
    );
    enabled && resp.clicked()
}

fn select(ui: &mut Ui, r: Rect, title: &str, current: &str, options: &[&str]) -> Option<usize> {
    let id = ui.id().with(title);
    let popup_id = id.with("options");
    let response = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ComboBox,
            ui.is_enabled(),
            format!("{title} · {current}"),
        )
    });
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    let turn = motion(ui, id.with("arrow"), open, 0.16);
    let hot = motion(ui, id.with("hover"), open || response.hovered(), 0.16);
    ui.painter()
        .rect_filled(r, 8, FIELD.lerp_to_gamma(CARD, hot));
    let edge = if response.has_focus() {
        DIM
    } else {
        OUTLINE.lerp_to_gamma(STROKE, hot)
    };
    ui.painter()
        .rect_stroke(r, 8, (1., edge), StrokeKind::Inside);
    left(
        ui,
        r.with_min_x(r.left() + 11.).with_max_x(r.right() - 28.),
        current,
        13.,
        WHITE,
    );
    let side = r.right_center() - vec2(14., 0.);
    let dy = 2. * (1. - 2. * turn);
    ui.painter().add(egui::Shape::line(
        vec![
            side - vec2(4., dy),
            side + vec2(0., dy),
            side + vec2(4., -dy),
        ],
        (1.3, CAPTION),
    ));
    if !open {
        return None;
    }
    if !ui.is_rect_visible(r) {
        ui.memory_mut(|m| m.close_popup());
        return None;
    }
    let above = r.bottom() + options.len() as f32 * 31. + 16. > ui.ctx().screen_rect().bottom();
    let side = if above {
        egui::AboveOrBelow::Above
    } else {
        egui::AboveOrBelow::Below
    };
    let mut popup = region(ui, r, title);
    popup.spacing_mut().menu_margin = 5.into();
    popup.visuals_mut().menu_corner_radius = 11.into();
    popup.visuals_mut().window_fill = Color::from_rgb(29, 29, 32);
    popup.visuals_mut().window_stroke = Stroke::new(1_f32, STROKE);
    let mut choice = None;
    egui::popup::popup_above_or_below_widget(
        &popup,
        popup_id,
        &response,
        side,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            for (index, label) in options.iter().copied().enumerate() {
                let slot = strip(ui, 30.);
                let option = ui
                    .interact(slot, ui.id().with(index), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                option.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        current == label,
                        label,
                    )
                });
                if option.clicked() {
                    choice = Some(index);
                    ui.memory_mut(|m| m.close_popup());
                }
                let hot = motion(
                    ui,
                    option.id.with("hover"),
                    option.hovered() || option.has_focus(),
                    0.12,
                );
                ui.painter().rect_filled(
                    slot,
                    7,
                    Color::from_rgb(29, 29, 32).lerp_to_gamma(STROKE, hot),
                );
                left(ui, slot.shrink2(vec2(8., 0.)), label, 13., WHITE);
                if current == label {
                    icon(ui, slot.right_center() - vec2(14., 0.), Icon::Check, INK);
                }
            }
        },
    );
    choice
}

fn shortcut(ui: &Ui, r: Rect, key: &str) {
    let cap = Rect::from_center_size(r.right_center() - vec2(15., 0.), vec2(30., 22.));
    ui.painter().rect_filled(cap, 5, FIELD);
    ui.painter()
        .rect_stroke(cap, 5, (1., OUTLINE), StrokeKind::Inside);
    text(
        ui,
        cap.center(),
        Align2::CENTER_CENTER,
        key,
        12.,
        INK,
        false,
    );
}

impl Pilot {
    fn persist_display(&mut self) {
        self.display_error = self.display_prefs.save().is_err();
    }

    pub(super) fn general(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Общие",
            "Настройте, как открывается Skyfade и что видно в рабочей области.",
        );
        section(ui, "Запуск и рабочая область");
        let before = self.display_prefs;
        let options = ["Начало работы", "Новая задача"];
        let r = setting(
            ui,
            "Начальный экран",
            "Открывается при следующем запуске приложения.",
            174.,
        );
        if let Some(i) = select(
            ui,
            r,
            "Начальный экран",
            options[usize::from(self.display_prefs.start_in_composer)],
            &options,
        ) {
            self.display_prefs.start_in_composer = i == 1;
        }
        let options = ["Автоматически", "Показывать", "Скрывать"];
        let r = setting(
            ui,
            "Панель подробностей",
            "Справа от переписки. В режиме «Автоматически» видна в широком окне.",
            174.,
        );
        if let Some(i) = select(
            ui,
            r,
            "Панель подробностей",
            options[self.display_prefs.inspector],
            &options,
        ) {
            self.display_prefs.inspector = i;
            self.inspector_manual = false;
        }
        toggle(
            ui,
            "Недавние задачи",
            "Показывать историю текущего сеанса в левом меню.",
            &mut self.display_prefs.show_recents,
            self.accent,
        );
        toggle(
            ui,
            "Быстрые действия",
            "Показывать примеры задач в левом меню.",
            &mut self.display_prefs.show_examples,
            self.accent,
        );
        if before.show_recents != self.display_prefs.show_recents {
            self.show_recent = self.display_prefs.show_recents;
        }
        if before.show_examples != self.display_prefs.show_examples {
            self.show_presets = self.display_prefs.show_examples;
        }
        section(ui, "Фоновый режим");
        let background = if self.tray_available() {
            "Закрытие окна оставляет значок Skyfade в системной панели. «Выйти» завершает приложение."
        } else {
            "В текущем сеансе системный трей недоступен. При закрытии Skyfade завершится."
        };
        toggle(
            ui,
            "Оставлять в трее",
            background,
            &mut self.display_prefs.stay_in_tray,
            self.accent,
        );
        section(ui, "О приложении");
        let r = setting(
            ui,
            "Версия Skyfade",
            "Установленная версия приложения.",
            135.,
        );
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            env!("CARGO_PKG_VERSION"),
            13.,
            CAPTION,
            false,
        );
        let r = setting(
            ui,
            "Оформление и панели",
            "Восстановить начальный экран, панели и акцент. Настройки трея и движения не изменятся.",
            112.,
        );
        if small_button(ui, r, "Сбросить вид") {
            self.display_prefs = DisplayPrefs {
                stay_in_tray: before.stay_in_tray,
                reduced: before.reduced,
                ..DisplayPrefs::default()
            };
            self.show_recent = self.display_prefs.show_recents;
            self.show_presets = self.display_prefs.show_examples;
            self.inspector_manual = false;
            self.reduced = self.display_prefs.reduced;
            self.accent = ACCENTS[1];
            self.accent_input = "#9391EC".into();
            self.accent_error = false;
            self.show_notice("Стандартный вид восстановлен");
        }
        if before != self.display_prefs {
            self.persist_display();
        }
    }

    pub(super) fn voice_settings(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Голос и ввод",
            "Диктовка превращает речь в черновик. Задача от этого не запускается.",
        );
        section(ui, "Диктовка");
        let r = setting(ui, "Голосовой пакет",
            "Проверьте, установлен ли пакет локального распознавания. Проверка не включает микрофон.", 129.);
        if small_button(ui, r, "Проверить") {
            #[cfg(feature = "voice")]
            {
                self.voice_status = Some(crate::voice::status().unwrap_or_else(|e| e));
            }
            #[cfg(not(feature = "voice"))]
            {
                self.voice_status = Some("Диктовка не включена в этой сборке.".into());
            }
        }
        if let Some(ref status) = self.voice_status {
            ui.add_space(11.);
            sub(ui, status);
        }
        let r = setting(ui, "Запись", "Начинается только по нажатию на микрофон в поле ввода. Черновик можно исправить перед отправкой.", 98.);
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            "До 6 секунд",
            13.,
            CAPTION,
            false,
        );
        let r = setting(ui, "Обработка аудио", "Распознавание выполняется на ПК, звук не отправляется провайдеру и не сохраняется в аудиофайл.", 98.);
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            "На устройстве",
            13.,
            CAPTION,
            false,
        );
    }

    pub(super) fn privacy_settings(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Конфиденциальность",
            "Что Skyfade сохраняет и когда получает доступ к рабочему столу.",
        );
        section(ui, "Доступ и данные");
        for (name, note, state) in [
            ("Снимки экрана", "Skyfade запрашивает доступ перед каждой задачей. На снимке виден весь экран.", "По запросу"),
            ("Обработка снимков", "При выборе API снимки, текст задачи и история шагов передаются указанному провайдеру.", "Локально / API"),
            ("Управление компьютером", "Клик, ввод и перетаскивание подтверждаются отдельно. F9 останавливает сеанс.", "Подтверждение"),
            ("История задач", "История рабочего сеанса не записывается на диск.", "До выхода"),
            ("Избранное", "У добавленных вами шаблонов хранятся название, текст и настройка «Только обзор». Удалить шаблоны можно в «Избранном».", "На устройстве"),
            ("Оформление", "Цвет, анимации и вид панелей хранятся на устройстве.", "На устройстве"),
        ] {
            let r = setting(ui, name, note, 133.);
            text(ui, r.right_center(), Align2::RIGHT_CENTER, state, 13., CAPTION, false);
        }
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Модель и доступ",
            "Для анализа экрана нужна модель с поддержкой изображений.",
        );
        section(ui, "Подключение");
        #[cfg(feature = "remote-providers")]
        {
            let mode_note = if self.cloud {
                "Снимки отправляются провайдеру только с разрешения на задачу.".to_string()
            } else if let Some(saved) = &self.api.saved {
                format!(
                    "При выборе API Skyfade запросит список моделей по адресу {}/models.",
                    saved.provider.endpoint
                )
            } else {
                "Подключите сервис через API или запустите модель на этом ПК.".to_string()
            };
            let r = setting(ui, "Обработка снимков", &mode_note, 163.);
            let modes = ["Локально", "Через API"];
            if let Some(i) = select(
                ui,
                r,
                "Обработка снимков",
                modes[usize::from(self.cloud)],
                &modes,
            ) {
                self.api_mode(ui.ctx(), i == 1);
            }
            if self.cloud {
                ui.add_enabled_ui(!self.api.busy(), |ui| self.cloud_fields(ui));
            }
        }
        #[cfg(feature = "remote-providers")]
        let local = !self.cloud;
        #[cfg(not(feature = "remote-providers"))]
        let local = true;
        if local {
            let r = setting(
                ui,
                "Сервер llama.cpp",
                "Запустите llama-server с моделью и визуальным проектором.",
                143.,
            );
            text(
                ui,
                r.right_center(),
                Align2::RIGHT_CENTER,
                "127.0.0.1:8080",
                13.,
                CAPTION,
                false,
            );
        }

        section(ui, "Разрешения");
        let disclosure = if local {
            "Перед каждой задачей Skyfade запросит разрешение. Снимки получит локальный сервер."
        } else {
            "Перед каждой задачей Skyfade запросит разрешение. Провайдер получит снимки, текст задачи и историю шагов. За запросы может взиматься плата."
        };
        let r = setting(ui, "Снимки всего экрана", disclosure, 108.);
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            "По запросу",
            13.,
            CAPTION,
            false,
        );
        self.navigation_toggle(ui);
        let r = setting(
            ui,
            "Управление компьютером",
            "Клики, ввод текста и перетаскивание требуют подтверждения.",
            99.,
        );
        if small_button(ui, r, "Подробнее") {
            self.navigate(Page::Control);
        }
    }

    fn navigation_toggle(&mut self, ui: &mut Ui) {
        let before = self.nav;
        let note = if self.observe_only {
            self.nav = false;
            "В режиме «Обзор экрана» управление отключено. Режим выбирается в поле задачи."
        } else {
            "Разрешить агенту двигать курсор и прокручивать страницы без подтверждения."
        };
        ui.add_enabled_ui(!self.observe_only, |ui| {
            toggle(
                ui,
                "Автонаведение и прокрутка",
                note,
                &mut self.nav,
                self.accent,
            );
        });
        if self.nav != before {
            self.consent = false;
        }
    }

    pub(super) fn controls(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Управление",
            "Настройте действия агента и проверьте сочетания клавиш.",
        );
        section(ui, "Действия агента");
        self.navigation_toggle(ui);
        let r = setting(
            ui,
            "Подтверждение шага",
            "Перед кликом, вводом или перетаскиванием проверьте действие и его цель на снимке.",
            68.,
        );
        shortcut(ui, r, "F8");
        let r = setting(
            ui,
            "Остановка задачи",
            "Нажмите F9 или выберите «Стоп». Уже выполненные действия сохранятся.",
            68.,
        );
        shortcut(ui, r, "F9");
        section(ui, "Ограничения сеанса");
        let r = setting(
            ui,
            "Переход к приложению",
            "После запуска переключитесь в нужное окно с помощью Alt + Tab.",
            90.,
        );
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            "4 секунды",
            13.,
            CAPTION,
            false,
        );
        let r = setting(
            ui,
            "Длительность задачи",
            "Сеанс завершится через 5 минут или после 16 шагов.",
            155.,
        );
        text(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            "5 минут · 16 шагов",
            13.,
            CAPTION,
            false,
        );
    }

    pub(super) fn appearance(&mut self, ui: &mut Ui) {
        heading(
            ui,
            "Внешний вид",
            "Настройки применяются сразу и сохраняются после перезапуска.",
        );
        section(ui, "Оформление");
        let before = self.display_prefs;
        let names = [
            "Коралловый",
            "Сиреневый",
            "Небесный",
            "Мятный",
            "Персиковый",
        ];
        let tones = setting(
            ui,
            "Акцентный цвет",
            "Цвет переключателей и элементов управления.",
            159.,
        );
        for (i, c) in ACCENTS.into_iter().enumerate() {
            let center = tones.left_center() + vec2(15. + 32. * i as f32, 0.);
            let name = names[i];
            let resp = ui
                .interact(square(center, 30.), ui.id().with(name), Sense::click())
                .on_hover_text(name)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                self.accent = c;
                self.accent_input = format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
                self.accent_error = false;
            }
            let selected = self.accent == c;
            resp.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    selected,
                    name,
                )
            });
            let t = motion(
                ui,
                resp.id.with("hover"),
                resp.hovered() || resp.has_focus(),
                0.12,
            );
            ui.painter().circle_filled(center, 10. + t, c);
            if selected {
                ui.painter().circle_stroke(center, 13., (1., c));
                icon(ui, center, Icon::Check, BG);
            }
        }

        let r = setting(ui, "Свой акцент", "HEX-цвет для элементов интерфейса. Выберите достаточно светлый оттенок для тёмного фона.", 176.);
        let button = r.with_min_x(r.right() - 91.);
        let edit = r.with_max_x(button.left() - 8.);
        ui.painter().rect_filled(edit, 7, FIELD);
        ui.painter()
            .rect_stroke(edit, 7, (1., OUTLINE), StrokeKind::Inside);
        let mut editor = region(ui, edit, "custom-accent");
        let value = editor.put(
            edit,
            egui::TextEdit::singleline(&mut self.accent_input)
                .id(ui.id().with("accent-hex"))
                .frame(false)
                .char_limit(14)
                .font(egui::TextStyle::Monospace)
                .margin(egui::Margin::symmetric(8, 5))
                .hint_text("#A8D8FF")
                .desired_width(edit.width()),
        );
        if value.changed() {
            self.accent_error = false;
        }
        if small_button(ui, button, "Применить") {
            match super::super::display_prefs::parse_accent(&self.accent_input) {
                Some([r, g, b]) => {
                    self.accent = Color::from_rgb(r, g, b);
                    self.accent_input = format!("#{r:02X}{g:02X}{b:02X}");
                    self.accent_error = false;
                }
                None => self.accent_error = true,
            }
        }
        if self.accent_error {
            ui.add_space(10.);
            ui.label(Text::new("Укажите светлый цвет, например #A8D8FF.").color(PINK));
        }
        toggle(
            ui,
            "Уменьшить движение",
            "Отключить переходы, анимацию панелей и мигание курсора.",
            &mut self.reduced,
            self.accent,
        );
        self.display_prefs.reduced = self.reduced;
        self.display_prefs.accent = [self.accent.r(), self.accent.g(), self.accent.b()];
        if before != self.display_prefs {
            self.persist_display();
        }
    }
}
