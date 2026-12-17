//! User-saved local templates and non-executing task prefills. A read-only
//! restriction may survive; neither actions, auto-navigation nor consent do.
use super::*;
use crate::agent::panel::templates::{Book, Template, PROMPT_LIMIT, TITLE_LIMIT};
use std::borrow::Cow;

const SEARCH: &str = "favorite-filter";
const NAME: &str = "favorite-name";
const BODY: &str = "favorite-body";

#[derive(Default)]
enum Sheet {
    #[default]
    List,
    Editor(Option<usize>, Template),
    Delete(usize),
    Replace(Prefill),
}

struct Prefill {
    text: String,
    observe_only: bool,
}

#[derive(Default)]
pub(in crate::agent::panel) struct Favorites {
    book: Book,
    view: Sheet,
    from_list: bool,
    query: String,
    message: Option<&'static str>,
    reset: bool,
}

enum Event {
    None,
    Back,
    Close,
    New,
    Draft,
    Edit(usize),
    Store,
    ConfirmDelete(usize),
    Delete(usize),
    Select(usize),
    Replace,
}

fn strip(ui: &mut Ui, h: f32) -> Rect {
    ui.allocate_space(vec2(ui.available_width(), h)).1
}

fn forget_fields(ctx: &Context) {
    for name in [SEARCH, NAME, BODY] {
        let id = egui::Id::new(name);
        egui::text_edit::TextEditState::default().store(ctx, id);
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

fn caption(ui: &mut Ui, s: &str, color: Color) {
    ui.add(egui::Label::new(Text::new(s).font(font(13., false)).color(color)).wrap());
}

fn preview(ui: &mut Ui, s: &str) {
    egui::Frame::NONE
        .fill(FIELD)
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(Text::new(s).font(font(14., false)).color(WHITE)).wrap());
        });
}

fn visible(ui: &Ui, r: Rect) -> bool {
    ui.is_enabled()
        && ui.is_visible()
        && !ui.is_sizing_pass()
        && ui.clip_rect().contains_rect(r)
        && ui.ctx().screen_rect().contains_rect(r)
}

/// Keyboard activation is intentional only on a fresh, plain Enter or Space.
/// In particular, Ctrl+Enter is never a template-save or deletion shortcut.
fn focused(i: &egui::InputState) -> bool {
    i.focused
        && !i.viewport().close_requested()
        && i.viewport().minimized != Some(true)
        && !i.events.iter().any(|e| match e {
            egui::Event::WindowFocused(false) => true,
            egui::Event::Key {
                key: egui::Key::Enter | egui::Key::Space,
                pressed: true,
                repeat,
                modifiers,
                ..
            } => *repeat || *modifiers != egui::Modifiers::NONE,
            _ => false,
        })
}

fn footer(ui: &mut Ui, positive: &str, restrict: Option<(&mut bool, Color)>) -> Event {
    let a = strip(ui, 34.);
    if let Some((selected, accent)) = restrict {
        let toggle = a.with_max_x(a.min.x + 154.);
        let resp = hit(ui, toggle, "read-only", false).on_hover_text(
            "Включено: один снимок экрана без действий. Выключено: каждый шаг требует подтверждения.",
        );
        if resp.clicked() && visible(ui, toggle) && ui.input(focused) {
            *selected = !*selected;
        }
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                *selected,
                "Только обзор",
            )
        });
        let x = motion(ui, resp.id.with("slide"), *selected, 0.16);
        let b = Rect::from_center_size(toggle.left_center() + vec2(17., 0.), vec2(30., 18.));
        let track = STROKE.lerp_to_gamma(accent, x);
        let thumb =
            if super::super::display_prefs::luminance([track.r(), track.g(), track.b()]) > 0.295 {
                BG
            } else {
                Color::WHITE
            };
        ui.painter().rect_filled(b, 10, track);
        ui.painter()
            .circle_filled(b.center() + vec2(12. * (x - 0.5), 0.), 7., thumb);
        left(
            ui,
            toggle.with_min_x(toggle.left() + 43.),
            "Только обзор",
            13.,
            INK,
        );
    }
    let w = width(ui, positive, 14.) + 36.;
    let right = a.with_min_x(a.right() - w);
    if pill(
        ui,
        place(right.min - vec2(102., 0.), 92., 34.),
        "Отмена",
        false,
    ) {
        Event::Back
    } else if pill(ui, right, positive, true) && visible(ui, a) {
        Event::Store
    } else {
        Event::None
    }
}

fn list_row(ui: &mut Ui, index: usize, item: &Template) -> Event {
    let row = strip(ui, 55.).shrink2(vec2(5., 1.));
    let primary = row.with_max_x(row.right() - 73.);
    let mode = if item.observe_only {
        "Только обзор"
    } else {
        "С подтверждением"
    };
    let resp = hit(ui, primary, "insert", false)
        .on_hover_text(format!("{mode}. Вставить в черновик без запуска."));
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            format!("Вставить: {}. {mode}", item.title),
        )
    });
    let content = primary
        .shrink2(vec2(9., 4.))
        .with_max_x(primary.right() - 35.);
    left(
        ui,
        content.with_max_y(content.top() + 22.),
        &item.title,
        14.,
        WHITE,
    );
    left(
        ui,
        content.with_min_y(content.top() + 22.),
        &item.text,
        12.5,
        SOFT,
    );
    let k = if item.observe_only {
        Icon::Screen
    } else {
        Icon::Shield
    };
    icon(
        ui,
        primary.right_center() - vec2(16., 0.),
        k,
        if resp.hovered() { WHITE } else { DIM },
    );
    let edit = square(row.right_center() - vec2(52., 0.), 28.);
    let delete = square(row.right_center() - vec2(18., 0.), 28.);
    let edit_clicked = tool(ui, edit, Icon::Write, "Изменить", SOFT);
    let delete_clicked = tool(ui, delete, Icon::Trash, "Удалить", DIM);
    if resp.clicked() && visible(ui, primary) {
        Event::Select(index)
    } else if edit_clicked && visible(ui, edit) {
        Event::Edit(index)
    } else if delete_clicked && visible(ui, delete) {
        Event::ConfirmDelete(index)
    } else {
        Event::None
    }
}

fn task_field(
    ui: &mut Ui,
    value: &mut String,
    title: bool,
    compact: bool,
    focus: bool,
) -> std::result::Result<bool, &'static str> {
    let mut candidate = Cow::Borrowed(value.as_str());
    let (name, limit, hint, why) = if title {
        (
            NAME,
            TITLE_LIMIT,
            "Например, «Проверка макета»",
            "Название не изменено: максимум 56 символов.",
        )
    } else {
        (
            BODY,
            PROMPT_LIMIT,
            "Что нужно сделать?",
            "Текст не добавлен: максимум 700 символов.",
        )
    };
    let id = egui::Id::new(name);
    let widget = if title {
        egui::TextEdit::singleline(&mut candidate)
    } else {
        egui::TextEdit::multiline(&mut candidate).desired_rows(if compact { 2 } else { 4 })
    };
    let response = ui.add(
        widget
            .id(id)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(10, 8))
            .font(font(14., false))
            .char_limit(limit + 1)
            .hint_text(hint),
    );
    if focus && title {
        response.request_focus();
    }
    if !response.changed() {
        return Ok(false);
    }
    // Never let a silently truncated paste become a valid saved instruction.
    if candidate.chars().count() > limit {
        egui::text_edit::TextEditState::default().store(ui.ctx(), id);
        ui.ctx().request_discard("preserve the unmodified template");
        ui.ctx().request_repaint();
        return Err(why);
    }
    *value = candidate.into_owned();
    Ok(true)
}

fn editor(
    ui: &mut Ui,
    item: &mut Template,
    cap: f32,
    accent: Color,
    compact: bool,
    focus: bool,
    message: &mut Option<&'static str>,
) -> Event {
    let mut form = egui::ScrollArea::vertical()
        .id_salt("favorites-form")
        .min_scrolled_height(54.)
        .max_height((cap - 32.).max(60.))
        .auto_shrink([false, true]);
    if focus {
        form = form.vertical_scroll_offset(0.);
    }
    let result = form
        .show(ui, |ui| {
            caption(ui, "Название", INK);
            let a = task_field(ui, &mut item.title, true, compact, focus);
            let h = strip(ui, 18.);
            left(ui, h, "Текст задачи", 13., INK);
            text(
                ui,
                h.right_center(),
                Align2::RIGHT_CENTER,
                &format!("{} / {}", item.text.chars().count(), PROMPT_LIMIT),
                12.,
                DIM,
                false,
            );
            let b = task_field(ui, &mut item.text, false, compact, false);
            match (a, b) {
                (Err(err), _) | (_, Err(err)) => Err(err),
                (Ok(a), Ok(b)) => Ok(a || b),
            }
        })
        .inner;
    let disclosure = ui.add(
        egui::Label::new(
            Text::new("Локально, без шифрования. Не добавляйте ключи и пароли.")
                .font(font(13., false))
                .color(SOFT),
        )
        .wrap(),
    );
    let choice = footer(ui, "Сохранить", Some((&mut item.observe_only, accent)));
    match result {
        Err(err) => {
            *message = Some(err);
            return Event::None;
        }
        Ok(true) => *message = None,
        Ok(false) => (),
    }
    if matches!(choice, Event::Store) && !visible(ui, disclosure.rect) {
        Event::None
    } else {
        choice
    }
}

impl Favorites {
    fn open(prefill: Option<std::result::Result<Template, &'static str>>) -> Self {
        let book = Book::open();
        let initial = prefill.filter(|_| book.error().is_none());
        let from_list = initial.is_none();
        let (view, message) = match initial {
            Some(Ok(item)) => (Sheet::Editor(None, item), None),
            Some(Err(err)) => (Sheet::Editor(None, Template::default()), Some(err)),
            None => (Sheet::List, None),
        };
        Self {
            book,
            view,
            from_list,
            message,
            reset: true,
            ..Self::default()
        }
    }

    fn set_view(&mut self, view: Sheet) {
        self.view = view;
        self.message = None;
        self.reset = true;
    }

    fn title(&self) -> &'static str {
        match self.view {
            Sheet::List => "Избранное",
            Sheet::Editor(None, _) => "Новый шаблон",
            Sheet::Editor(Some(_), _) => "Изменить шаблон",
            Sheet::Delete(_) => "Удалить шаблон?",
            Sheet::Replace(_) => "Заменить черновик?",
        }
    }

    fn list(&mut self, ui: &mut Ui, draft: bool, focus: bool, compact: bool, cap: f32) -> Event {
        let mut event = Event::None;
        let count = self.book.items().len();
        if count == 0 {
            ui.add_space(if compact { 4. } else { 11. });
            caption(
                ui,
                "Сохраните частую задачу, чтобы не набирать её снова.",
                INK,
            );
            caption(ui, "Вставка шаблона не запускает задачу.", SOFT);
            ui.add_space(if compact { 4. } else { 12. });
        } else {
            let search = count > 3 || !self.query.is_empty();
            let mut reset = focus;
            if search {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id(egui::Id::new(SEARCH))
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(10, 8))
                        .font(font(14., false))
                        .char_limit(90)
                        .hint_text("Найти по названию или тексту"),
                );
                if focus {
                    resp.request_focus();
                }
                reset |= resp.changed();
            }
            let query = self.query.trim();
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("favorites-rows")
                .min_scrolled_height(48.)
                .max_height(cap - if search { 43. } else { 0. })
                .auto_shrink([false, true]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                let mut found = false;
                for (i, t) in self.book.items().iter().enumerate() {
                    if !query.is_empty() && !t.matches(query) {
                        continue;
                    }
                    found = true;
                    let result = ui.push_id(("favorite", i), |ui| list_row(ui, i, t)).inner;
                    if !matches!(result, Event::None) {
                        event = result;
                    }
                }
                if !found {
                    caption(ui, "Нет совпадений. Попробуйте другое слово.", SOFT);
                }
            });
        }
        let r = strip(ui, 34.);
        if self.book.full() {
            left(
                ui,
                r,
                "24 из 24 шаблонов. Удалите один, чтобы добавить новый.",
                13.,
                SOFT,
            );
        } else {
            let right = r.with_min_x(r.right() - 151.);
            if draft
                && pill(
                    ui,
                    place(right.min - vec2(150., 0.), 140., 34.),
                    "Из черновика",
                    false,
                )
            {
                event = Event::Draft;
            }
            if pill(ui, right, "Новый шаблон", true) {
                event = Event::New
            }
        }
        event
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        accent: Color,
        draft: bool,
        compact: bool,
        focus: bool,
    ) -> Event {
        let screen = ui.ctx().screen_rect();
        ui.set_width((screen.width() - 86.).clamp(360., 474.));
        ui.spacing_mut().item_spacing = vec2(8., if compact { 6. } else { 10. });
        let title = strip(ui, 29.);
        let at = title.left_center() + vec2(9., 0.);
        match self.view {
            Sheet::Delete(_) => icon(ui, at, Icon::Trash, PINK),
            Sheet::Replace(_) => icon(ui, at, Icon::Rotate, accent),
            _ => sidebar::bookmark(ui, at, accent),
        }
        text(
            ui,
            title.left_center() + vec2(29., 0.),
            Align2::LEFT_CENTER,
            self.title(),
            19.,
            WHITE,
            true,
        );
        if tool(
            ui,
            square(title.right_center() - vec2(12., 0.), 26.),
            Icon::X,
            "Закрыть",
            SOFT,
        ) {
            return Event::Close;
        }
        let warn = self.message.or(self.book.error());
        if let Some(msg) = warn {
            caption(ui, msg, PINK);
        }
        if self.book.error().is_some() {
            let r = strip(ui, 34.);
            return if pill(ui, r.with_min_x(r.right() - 100.), "Закрыть", true) {
                Event::Close
            } else {
                Event::None
            };
        }
        // Only user-controlled, variable-length text scrolls. A visible
        // footer and plaintext-storage notice are required for Save.
        let cap =
            (screen.height() - 172. - if warn.is_some() { 46. } else { 0. }).clamp(116., 342.);
        match &mut self.view {
            Sheet::List => self.list(ui, draft, focus, compact, cap),
            Sheet::Editor(_, t) => editor(ui, t, cap, accent, compact, focus, &mut self.message),
            Sheet::Delete(i) => {
                let Some(t) = self.book.items().get(*i) else {
                    return Event::Back;
                };
                egui::ScrollArea::vertical()
                    .max_height(cap)
                    .id_salt("delete-template")
                    .show(ui, |ui| {
                        preview(ui, &t.title);
                        caption(
                            ui,
                            "Шаблон исчезнет из «Избранного». Переписка и черновик останутся.",
                            SOFT,
                        );
                    });
                match footer(ui, "Удалить", None) {
                    Event::Store => Event::Delete(*i),
                    other => other,
                }
            }
            Sheet::Replace(task) => {
                let note = if task.observe_only {
                    "Только обзор. Вставка текста не запускает задачу."
                } else {
                    "С подтверждением. Вставка текста не запускает задачу."
                };
                caption(ui, note, INK);
                let mut body = egui::ScrollArea::vertical()
                    .max_height(cap - 28.)
                    .id_salt("replace-draft");
                if focus {
                    body = body.vertical_scroll_offset(0.);
                }
                body.show(ui, |ui| preview(ui, &task.text));
                match footer(ui, "Заменить", None) {
                    Event::Store => Event::Replace,
                    other => other,
                }
            }
        }
    }

    fn show(&mut self, ctx: &Context, accent: Color, draft: bool) -> Event {
        let focus = std::mem::take(&mut self.reset);
        if focus {
            forget_fields(ctx);
        }
        let compact = ctx.screen_rect().height() < 500.;
        let padding = if compact { 16 } else { 22 };
        let frame = egui::Frame::NONE
            .fill(Color::from_rgb(28, 28, 31))
            .stroke((1., Color::from_gray(57)))
            .corner_radius(17)
            .inner_margin(padding);
        let allowed = ctx.input(focused);
        let res = egui::Modal::new(egui::Id::new("favorites-dialog"))
            .frame(frame)
            .backdrop_color(Color::from_black_alpha(148))
            .show(ctx, |ui| self.draw(ui, accent, draft, compact, focus));
        if res.should_close() {
            return Event::Back;
        }
        if !allowed
            || !res.is_top_modal
            || res.any_popup_open
            || !ctx.screen_rect().contains_rect(res.response.rect)
        {
            return Event::None;
        }
        res.inner
    }
}

impl Pilot {
    fn template_keys(&self) -> [&str; 2] {
        #[cfg(feature = "remote-providers")]
        {
            [self.secret.as_str(), self.api.input.as_str()]
        }
        #[cfg(not(feature = "remote-providers"))]
        {
            ["", ""]
        }
    }

    pub(in crate::agent::panel) fn dismiss_favorites(&mut self, ctx: &Context) {
        if self.favorites.take().is_some() {
            forget_fields(ctx);
        }
    }

    fn can_prefill(&self) -> bool {
        !self.permission
            && self.active.is_none()
            && self.review.is_none()
            && !self.tray_hidden
            && !self.exit_requested
            && !self.closing
            && !self.configuring()
    }

    fn open_templates(&mut self, prefill: Option<std::result::Result<Template, &'static str>>) {
        if !self.can_prefill() || self.favorites.is_some() {
            return;
        }
        self.cancel_speech();
        self.consent = false;
        self.focus_search = false;
        self.focus_input = false;
        self.favorites = Some(Favorites::open(prefill));
    }

    pub(super) fn open_favorites(&mut self) {
        self.open_templates(None);
    }

    pub(super) fn favorite_entry(&mut self) {
        let Some(e) = self.current.and_then(|i| self.entries.get(i)) else {
            return;
        };
        let item = Template::from_draft(&e.goal, &self.template_keys());
        self.open_templates(Some(item));
    }

    fn use_prompt(&mut self, task: Prefill) {
        if !self.can_prefill() {
            return;
        }
        self.fresh();
        self.goal = task.text;
        self.searching = false;
        self.focus_search = false;
        self.query.clear();
        // Keep only stricter settings. Choosing a template or repeating a task
        // cannot turn an observation into a request to control the desktop.
        self.nav = false;
        self.observe_only |= task.observe_only;
        self.permission = false;
        self.consent = false;
        self.prefill_guard = true;
        self.show_notice("Текст вставлен в черновик");
    }

    fn needs_replace(&self, prompt: &str) -> bool {
        !self.goal.is_empty() && self.goal != prompt
    }

    pub(super) fn repeat_prefill(&mut self) {
        if !self.can_prefill() || self.favorites.is_some() {
            return;
        }
        let Some(e) = self.current.and_then(|i| self.entries.get(i)) else {
            return;
        };
        let task = Prefill {
            text: e.goal.clone(),
            observe_only: e.observe_only || self.observe_only,
        };
        self.replace_task(task);
    }

    pub(super) fn replace_prefill(&mut self, text: String) {
        let observe_only = self.observe_only || text == TASKS[0].2;
        self.replace_task(Prefill { text, observe_only });
    }

    fn replace_task(&mut self, task: Prefill) {
        if !self.can_prefill() || self.favorites.is_some() {
            return;
        }
        if self.needs_replace(&task.text) {
            self.cancel_speech();
            self.consent = false;
            self.favorites = Some(Favorites {
                view: Sheet::Replace(task),
                reset: true,
                ..Favorites::default()
            });
        } else {
            self.use_prompt(task);
        }
    }

    pub(in crate::agent::panel) fn favorites_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.favorites.take() else {
            return;
        };
        if !self.can_prefill() {
            forget_fields(ctx);
            return;
        }
        let event = dialog.show(ctx, self.accent, !self.goal.trim().is_empty());
        let mut close = false;
        match event {
            Event::None => (),
            Event::Close => close = true,
            Event::Back if dialog.from_list && !matches!(dialog.view, Sheet::List) => {
                dialog.set_view(Sheet::List)
            }
            Event::Back => close = true,
            Event::New => dialog.set_view(Sheet::Editor(None, Template::default())),
            Event::Draft => match Template::from_draft(&self.goal, &self.template_keys()) {
                Ok(task) => dialog.set_view(Sheet::Editor(None, task)),
                Err(err) => dialog.message = Some(err),
            },
            Event::Edit(i) => {
                if let Some(item) = dialog.book.items().get(i).cloned() {
                    dialog.set_view(Sheet::Editor(Some(i), item));
                }
            }
            Event::Store => {
                if let Sheet::Editor(index, item) = &dialog.view {
                    match dialog.book.save(*index, item, &self.template_keys()) {
                        Ok(()) if dialog.from_list => {
                            dialog.query.clear();
                            dialog.set_view(Sheet::List);
                        }
                        Ok(()) => {
                            self.show_notice("Шаблон сохранён");
                            close = true;
                        }
                        Err(err) => dialog.message = Some(err),
                    }
                }
            }
            Event::ConfirmDelete(i) => dialog.set_view(Sheet::Delete(i)),
            Event::Delete(i) => match dialog.book.remove(i) {
                Ok(()) => {
                    dialog.query.clear();
                    dialog.set_view(Sheet::List);
                }
                Err(e) => dialog.message = Some(e),
            },
            Event::Select(i) => {
                if let Some(item) = dialog.book.items().get(i) {
                    let task = Prefill {
                        text: item.text.clone(),
                        observe_only: item.observe_only || self.observe_only,
                    };
                    if self.needs_replace(&task.text) {
                        dialog.set_view(Sheet::Replace(task));
                    } else {
                        self.use_prompt(task);
                        close = true;
                    }
                }
            }
            Event::Replace => {
                if let Sheet::Replace(task) = std::mem::take(&mut dialog.view) {
                    self.use_prompt(task);
                    close = true;
                }
            }
        }
        if close {
            forget_fields(ctx);
            ctx.request_repaint();
        } else {
            if dialog.reset {
                ctx.request_repaint();
            }
            self.favorites = Some(dialog);
        }
    }
}
