use super::*;
use egui::{CursorIcon, Key, Modifiers, ResizeDirection};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Page(Page),
    Fresh,
    Find,
    ClearDraft,
    Sidebar,
    Info,
    Close,
    Exit,
    Task(usize),
    CopyGoal,
    Repeat,
    Local,
    #[cfg(feature = "remote-providers")]
    Cloud,
    Manual,
    Auto,
    Observe,
    Reverse,
    Errors,
    Clear,
    SelectAll,
    Undo,
}
pub(super) fn menu(
    ui: &mut Ui,
    resp: &egui::Response,
    above: bool,
    items: &[(Icon, &str, &str, Action)],
) -> Option<Action> {
    let id = resp.id.with("menu");
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let mut choice = None;
    let direction = if above {
        egui::AboveOrBelow::Above
    } else {
        egui::AboveOrBelow::Below
    };
    let mut anchor = resp.clone();
    anchor.rect = anchor
        .rect
        .translate(vec2(0., if above { -5. } else { 5. }));
    egui::popup_above_or_below_widget(
        ui,
        id,
        &anchor,
        direction,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            let w = items
                .iter()
                .map(|(_, s, key, _)| width(ui, s, 13.) + width(ui, key, 12.) + 64.)
                .fold(204_f32, f32::max);
            ui.set_width(w);
            for (i, (k, s, key, action)) in items.iter().enumerate() {
                let r = ui.allocate_space(vec2(w, 31.)).1;
                let response = hit(ui, r, (id, i), false);
                if response.clicked() {
                    choice = Some(*action);
                }
                icon(ui, r.left_center() + vec2(16., 0.), *k, INK);
                left(ui, r.with_min_x(r.left() + 34.), s, 13., WHITE);
                text(
                    ui,
                    r.right_center() - vec2(10., 0.),
                    Align2::RIGHT_CENTER,
                    key,
                    12.,
                    DIM,
                    false,
                );
            }
        },
    );
    choice
}
pub(super) fn drag_title(ui: &mut Ui, r: Rect, allow_max: bool) {
    // A drag surface has no keyboard action; do not make it an invisible Tab stop.
    let sense = Sense::click_and_drag() - Sense::focusable_noninteractive();
    let resp = ui.interact(r, ui.id().with("drag-title"), sense);
    if allow_max && resp.double_clicked() {
        ui.ctx().send_viewport_cmd(Cmd::Maximized(
            !ui.input(|s| s.viewport().maximized.unwrap_or(false)),
        ));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(Cmd::StartDrag);
    }
}
pub(super) fn resize(ui: &mut Ui, r: Rect) {
    if ui.input(|s| s.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(at) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let direction = match (
        at.x < r.left() + 4.,
        at.x > r.right() - 4.,
        at.y < r.top() + 4.,
        at.y > r.bottom() - 4.,
    ) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, _, _, _) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, true, _, _) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ui.ctx().set_cursor_icon(direction.1);
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.ctx().send_viewport_cmd(Cmd::BeginResize(direction.0));
    }
}
impl Pilot {
    pub(super) fn launch_action(&mut self, ui: &Ui, act: Action) {
        use Action::*;
        self.consent = false;
        match act {
            Page(to) => self.navigate(to),
            Fresh => self.fresh(),
            Task(i) => self.choose(TASKS[i].2),
            Find => self.toggle_search(),
            ClearDraft => {
                self.cancel_speech();
                self.reset_draft_edit = true;
                self.goal.clear();
                self.error = false;
                self.focus_input = true;
            }
            Sidebar => self.toggle_rail(),
            Info => {
                self.inspector_manual = true;
                self.inspector = !self.inspector;
            }
            Close => {
                self.cancel_speech();
                ui.ctx().send_viewport_cmd(Cmd::Close);
            }
            Exit => {
                self.exit_requested = true;
                ui.ctx().request_repaint();
            }
            CopyGoal => {
                if let Some(e) = self.current.and_then(|i| self.entries.get(i)) {
                    ui.ctx().copy_text(e.goal.clone());
                    self.show_notice("Задача скопирована");
                }
            }
            Repeat => self.repeat_prefill(),
            Local => {
                #[cfg(feature = "remote-providers")]
                {
                    self.api_mode(ui.ctx(), false);
                }
                self.error = false;
            }
            #[cfg(feature = "remote-providers")]
            Cloud => {
                self.api_mode(ui.ctx(), true);
                self.error = false;
                if self.model().is_err() {
                    self.navigate(super::Page::Settings);
                }
            }
            Auto => {
                self.nav = true;
                self.observe_only = false;
            }
            Manual => {
                self.nav = false;
                self.observe_only = false;
            }
            Observe => {
                self.nav = false;
                self.observe_only = true;
            }
            Errors => {
                self.failed_only = !self.failed_only;
                self.show_recent = true;
            }
            Reverse => self.reverse = !self.reverse,
            Clear => {
                self.editing = true;
                self.show_recent = true;
            }
            SelectAll | Undo => {
                let key = if matches!(act, SelectAll) {
                    Key::A
                } else {
                    Key::Z
                };
                ui.memory_mut(|m| m.request_focus(egui::Id::new("draft")));
                ui.ctx().input_mut(|i| {
                    i.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers {
                            command: true,
                            ctrl: true,
                            ..Default::default()
                        },
                    })
                });
            }
        }
    }
    pub(super) fn chrome(&mut self, ui: &mut Ui, r: Rect) {
        let y = r.top() + 18.;
        let mut x = r.left() + 20.;
        if !self.configuring() {
            if tool(
                ui,
                square(pos2(x, y), 27.),
                Icon::Panel,
                "Боковая панель  ·  Ctrl+B",
                SOFT,
            ) {
                self.toggle_rail();
            }
            for forward in [false, true] {
                x += 33.;
                let enabled = if forward {
                    !self.forward.is_empty()
                } else {
                    !self.back.is_empty()
                };
                let rect = square(pos2(x, y), 27.);
                let kind = if forward {
                    Icon::ChevronRight
                } else {
                    Icon::Back
                };
                if enabled {
                    if tool(
                        ui,
                        rect,
                        kind,
                        if forward {
                            "Вперёд"
                        } else {
                            "Назад"
                        },
                        SOFT,
                    ) {
                        if forward {
                            self.next();
                        } else {
                            self.previous();
                        }
                    }
                } else {
                    icon(ui, rect.center(), kind, Color::from_gray(63));
                }
            }
            x += 19.;
        } else {
            x -= 11.;
        }
        let chat = self.chat();
        use Action as A;
        for label in ["Файл", "Правка", "Вид", "Справка"] {
            let w = width(ui, label, 13.) + 21.;
            let mr = place(pos2(x, y - 13.), w, 26.);
            x += w;
            let inside = ui.memory(|m| m.is_popup_open(ui.id().with(label).with("menu")));
            let resp = hit(ui, mr, label, inside);
            text(
                ui,
                mr.center(),
                Align2::CENTER_CENTER,
                label,
                13.,
                if resp.hovered() || inside { WHITE } else { DIM },
                false,
            );
            let mut items = match label {
                "Файл" => vec![
                    (Icon::Write, "Новая задача", "Ctrl+N", A::Fresh),
                    (
                        Icon::Settings,
                        "Настройки",
                        "Ctrl+,",
                        A::Page(Page::General),
                    ),
                    (Icon::X, "Закрыть окно", "Alt+F4", A::Close),
                    (Icon::SquareStop, "Выйти", "Ctrl+Q", A::Exit),
                ],
                "Правка" if chat => vec![
                    (Icon::Rotate, "Отменить ввод", "Ctrl+Z", A::Undo),
                    (Icon::Write, "Выделить текст", "Ctrl+A", A::SelectAll),
                    (Icon::Trash, "Очистить поле", "", A::ClearDraft),
                ],
                "Правка" => vec![
                    (Icon::Search, "Поиск по задачам", "Ctrl+K", A::Find),
                    (
                        Icon::Sliders,
                        "Модель и доступ",
                        "",
                        A::Page(Page::Settings),
                    ),
                ],
                "Вид" => vec![(Icon::Palette, "Внешний вид", "", A::Page(Page::Appearance))],
                _ => vec![
                    (Icon::Help, "Как пользоваться", "", A::Page(Page::Help)),
                    (
                        Icon::Keyboard,
                        "Сочетания клавиш",
                        "",
                        A::Page(Page::Shortcuts),
                    ),
                    (Icon::Screen, "Начало работы", "", A::Page(Page::Welcome)),
                ],
            };
            if label == "Вид" {
                if !self.configuring() {
                    items.push((Icon::Panel, "Боковая панель", "Ctrl+B", A::Sidebar));
                }
                if chat {
                    items.push((Icon::SidebarRight, "Подробности задачи", "", A::Info));
                }
            }
            if let Some(action) = menu(ui, &resp, false, &items) {
                self.launch_action(ui, action);
            }
        }
        let right = r.right() - 102.;
        drag_title(ui, place(pos2(x, y - 14.), (right - x).max(0.), 29.), true);
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        for (i, tip) in [
            "Свернуть",
            if maximized {
                "Восстановить"
            } else {
                "Развернуть"
            },
            "Закрыть",
        ]
        .into_iter()
        .enumerate()
        {
            let center = pos2(right + 16. + 33. * i as f32, y);
            let rect = Rect::from_center_size(center, vec2(32., 26.));
            let resp = ui
                .interact(rect, ui.id().with(("window", i)), Sense::click())
                .on_hover_text(tip);
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tip)
            });
            let amt = motion(ui, resp.id, resp.hovered(), 0.1);
            let ink = if resp.hovered() { WHITE } else { INK };
            if amt > 0. {
                ui.painter().rect_filled(
                    rect,
                    7,
                    if i == 2 {
                        Color::from_rgb(185, 46, 56)
                    } else {
                        CARD
                    }
                    .gamma_multiply(amt),
                );
            }
            if resp.has_focus() {
                ui.painter()
                    .rect_stroke(rect, 7, (1., DIM), StrokeKind::Inside);
            }
            match i {
                0 => {
                    ui.painter()
                        .line_segment([center + vec2(-4., 3.), center + vec2(4., 3.)], (1.35, ink));
                }
                1 if maximized => icon(ui, center, Icon::Copy, ink),
                1 => {
                    ui.painter()
                        .rect_stroke(square(center, 9.), 1, (1.2, ink), StrokeKind::Inside);
                }
                _ => icon(ui, center, Icon::X, ink),
            }
            if resp.clicked() {
                if i != 1 {
                    self.cancel_speech();
                }
                ui.ctx().send_viewport_cmd(match i {
                    0 => Cmd::Minimized(true),
                    1 => Cmd::Maximized(!maximized),
                    _ => Cmd::Close,
                });
            }
        }
    }
    pub(super) fn thread_header(&mut self, ui: &mut Ui, r: Rect) {
        let y = r.top() + 23.;
        let caption = match self.page {
            Page::Compose => "Новая задача",
            Page::Welcome => "Начало работы",
            Page::Review => self
                .current
                .and_then(|i| self.entries.get(i))
                .map(|e| e.goal.as_str())
                .unwrap_or("Задача"),
            Page::Library => "Сценарии",
            Page::Help => "Справка",
            _ => "Настройки",
        };
        let w = width(ui, caption, 13.).min(r.width() - 198.);
        let title = place(pos2(r.left() + 12., y - 15.), w + 39., 30.);
        let resp = hit(ui, title, "heading", false);
        left(
            ui,
            title
                .with_min_x(title.left() + 9.)
                .with_max_x(title.right() - 24.),
            caption,
            13.,
            WHITE,
        );
        icon(ui, title.right_center() - vec2(15., 0.), Icon::Down, DIM);
        let mut actions = vec![
            (Icon::Write, "Новая задача", "Ctrl+N", Action::Fresh),
            (Icon::Search, "Поиск по задачам", "Ctrl+K", Action::Find),
        ];
        if self.page == Page::Review {
            actions.insert(0, (Icon::Copy, "Копировать задачу", "", Action::CopyGoal));
            actions.insert(1, (Icon::Rotate, "Повторить", "", Action::Repeat));
        }
        if let Some(act) = menu(ui, &resp, false, &actions) {
            self.launch_action(ui, act);
        }
        let mut x = r.right() - 26.;
        if self.chat() {
            let rect = square(pos2(x, y), 29.);
            let resp =
                hit(ui, rect, "details", false).on_hover_text("Показать или скрыть подробности");
            icon(
                ui,
                rect.center(),
                Icon::SidebarRight,
                if self.inspector { WHITE } else { SOFT },
            );
            if resp.clicked() {
                self.launch_action(ui, Action::Info);
            }
            x -= 36.;
        }
        if tool(
            ui,
            square(pos2(x, y), 29.),
            Icon::Sliders,
            "Настроить модель",
            INK,
        ) {
            self.navigate(Page::Settings);
        }
        if tool(
            ui,
            square(pos2(x - 36., y), 29.),
            Icon::Keyboard,
            "Сочетания клавиш",
            INK,
        ) {
            self.navigate(Page::Shortcuts);
        }
    }
}
