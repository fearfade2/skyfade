use super::*;
use egui::{Align, Layout, Pos2, UiBuilder, Vec2};

mod chrome;
mod conversation;
mod favorites;
pub(super) use favorites::Favorites;
mod pages;
mod preferences;
mod sidebar;
use super::motion::toggle as motion;
use chrome::{drag_title, menu, Action};

pub(super) const RAIL: Color = Color::from_rgb(14, 14, 16);
const INK: Color = Color::from_rgb(194, 194, 199);
const FIELD: Color = Color::from_rgb(24, 24, 27);
const STROKE: Color = Color::from_rgb(48, 48, 51);
const TASKS: [(Icon, &str, &str); 6] = [
    (
        Icon::Screen,
        "Опиши весь экран",
        "Опиши, что сейчас видно на экране, без кликов и ввода.",
    ),
    (
        Icon::Search,
        "Найди слово в документе",
        "В открытом редакторе открой поиск и найди слово «макет».",
    ),
    (
        Icon::Pointer,
        "Нажми кнопку в приложении",
        "Найди кнопку «Далее» в активном окне и нажми её один раз.",
    ),
    (
        Icon::Write,
        "Набери текст в редакторе",
        "Введи в пустой строке открытого редактора «План на сегодня».",
    ),
    (
        Icon::Layers,
        "Перейди к следующему полю",
        "Нажми Tab один раз и опиши, какое поле теперь выбрано.",
    ),
    (
        Icon::Archive,
        "Прокрути страницу ниже",
        "Прокрути страницу немного вниз и опиши, что появилось на экране.",
    ),
];
fn place(at: Pos2, w: f32, h: f32) -> Rect {
    Rect::from_min_size(at, vec2(w, h))
}
fn square(at: Pos2, n: f32) -> Rect {
    Rect::from_center_size(at, Vec2::splat(n))
}
fn region(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}
fn font(size: f32, bold: bool) -> FontId {
    if bold {
        FontId::new(size, egui::FontFamily::Name("strong".into()))
    } else {
        FontId::proportional(size)
    }
}
fn width(ui: &Ui, s: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(s.to_owned(), font(size, false), WHITE)
        .size()
        .x
        .ceil()
}
fn text(ui: &Ui, at: Pos2, align: Align2, s: &str, size: f32, c: Color, bold: bool) {
    let g = ui
        .painter()
        .layout_no_wrap(s.to_owned(), font(size, bold), c);
    let r = align.anchor_size(at, g.size());
    ui.painter().galley(r.min, g, c);
}
fn left(ui: &Ui, r: Rect, s: &str, size: f32, color: Color) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        s.replace(['\n', '\r'], " "),
        font(size, false),
        color,
    );
    job.wrap.max_width = r.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = ui.painter().layout_job(job);
    let min = r.left_center() - vec2(0., g.size().y * 0.5);
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .galley(min, g, color);
}
fn line(ui: &Ui, r: Rect) {
    ui.painter().hline(r.x_range(), r.bottom(), (1., EDGE));
}
fn hit(ui: &mut Ui, r: Rect, key: impl std::hash::Hash, selected: bool) -> egui::Response {
    let id = ui.id().with(key);
    let resp = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = motion(ui, id.with("hover"), resp.hovered() || selected, 0.11);
    let amt = motion(ui, id.with("push"), resp.is_pointer_button_down_on(), 0.08);
    if hot > 0. {
        let c = if selected {
            Color::from_rgb(32, 32, 35)
        } else {
            Color::from_rgb(42, 42, 45)
        };
        ui.painter().rect_filled(
            r.shrink(amt * 1.1),
            9,
            c.gamma_multiply(if selected { hot } else { hot * 0.68 }),
        );
    }
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(r, 9, (1., DIM), StrokeKind::Inside);
    }
    resp
}
fn tool(ui: &mut Ui, r: Rect, k: Icon, title: &str, color: Color) -> bool {
    let resp = hit(ui, r, title, false).on_hover_text(title);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    icon(
        ui,
        r.center(),
        k,
        if resp.hovered() { WHITE } else { color },
    );
    resp.clicked()
}
fn row(ui: &mut Ui, r: Rect, k: Icon, label: &str, active: bool) -> bool {
    let resp = hit(ui, r, label, active);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, label)
    });
    let c = if active || resp.hovered() { WHITE } else { INK };
    icon(ui, r.left_center() + vec2(16., 0.), k, c);
    left(
        ui,
        place(r.min + vec2(32., 0.), r.width() - 40., r.height()),
        label,
        13.5,
        c,
    );
    resp.clicked()
}
fn pill(ui: &mut Ui, r: Rect, s: &str, primary: bool) -> bool {
    let resp = ui
        .interact(r, ui.id().with(s), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), s));
    let hot = motion(ui, resp.id.with("ink"), resp.hovered(), 0.12);
    let press = motion(
        ui,
        resp.id.with("scale"),
        resp.is_pointer_button_down_on(),
        0.085,
    );
    let fill = if primary {
        Color::from_gray(228 + (hot * 24.) as u8)
    } else {
        Color::from_gray(37 + (hot * 11.) as u8)
    };
    ui.painter().rect_filled(r.shrink(press), 9, fill);
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(r.expand(1.), 9, (1., DIM), StrokeKind::Inside);
    }
    text(
        ui,
        r.center(),
        Align2::CENTER_CENTER,
        s,
        14.,
        if primary { BG } else { WHITE },
        false,
    );
    resp.clicked()
}
fn image(ui: &Ui, tex: egui::TextureId, r: Rect) {
    ui.painter().image(
        tex,
        r,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color::WHITE,
    );
}
fn rail_width(width: f32) -> f32 {
    (width * 0.211).clamp(222., 290.).round()
}

fn inspector_overlay(width: f32, rail_open: bool) -> bool {
    width - if rail_open { rail_width(width) } else { 0. } < 781.
}
impl Page {
    fn is_settings(self) -> bool {
        matches!(
            self,
            Self::General
                | Self::Settings
                | Self::Control
                | Self::Appearance
                | Self::Shortcuts
                | Self::Voice
                | Self::Privacy
        )
    }
}
impl Pilot {
    fn location(&self) -> Location {
        Location {
            page: self.page,
            index: self.current,
        }
    }
    fn switch(&mut self, loc: Location) {
        self.cancel_speech();
        self.current = loc.index;
        if self.configuring() != loc.page.is_settings() {
            self.close_search();
            self.focus_input = false;
        }
        self.page = loc.page;
        self.motion.enter();
        self.permission = false;
        self.consent = false;
        if !self.page.is_settings() {
            self.last_settings.clear();
        }
        self.show_steps = false;
        self.editing = false;
    }
    fn visit(&mut self, to: Location) {
        if self.location() != to {
            if !(self.configuring() && to.page.is_settings()) {
                self.back.push(self.location());
                if self.back.len() > 48 {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
            self.switch(to);
        }
    }
    pub(super) fn navigate(&mut self, page: Page) {
        self.visit(Location { page, index: None });
    }
    pub(super) fn open_entry(&mut self, i: usize) {
        self.visit(Location {
            page: Page::Review,
            index: Some(i),
        });
    }
    fn previous(&mut self) {
        if let Some(page) = self.back.pop() {
            self.forward.push(self.location());
            self.switch(page);
        }
    }
    fn next(&mut self) {
        if let Some(page) = self.forward.pop() {
            self.back.push(self.location());
            self.switch(page);
        }
    }
    fn return_to_app(&mut self) {
        if self.back.is_empty() {
            self.navigate(Page::Compose)
        } else {
            self.previous();
        }
    }
    fn fresh(&mut self) {
        self.cancel_speech();
        self.close_search();
        self.editing = false;
        self.error = false;
        self.status.clear();
        self.goal.clear();
        self.reset_draft_edit = true;
        self.navigate(Page::Compose);
        self.focus_input = true;
    }
    fn choose(&mut self, s: &str) {
        self.replace_prefill(s.into());
    }
    fn configuring(&self) -> bool {
        self.page.is_settings()
    }
    fn chat(&self) -> bool {
        matches!(self.page, Page::Welcome | Page::Compose | Page::Review)
    }
    pub(super) fn model_name(&self) -> String {
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            return if self.provider.model.is_empty() {
                "Выбрать модель".into()
            } else if self.provider.validate().is_ok() {
                self.provider.model.clone()
            } else {
                "Проверить модель".into()
            };
        }
        "Локальная модель".into()
    }
    pub(super) fn escape(&mut self, ctx: &Context) {
        if ctx.memory(|m| m.any_popup_open()) {
            ctx.memory_mut(|m| m.close_popup());
        } else if self.configuring() && !self.last_settings.is_empty() {
            self.last_settings.clear();
        } else if self.editing {
            self.editing = false;
        } else if self.searching {
            self.close_search();
        } else if self.configuring() || !self.chat() {
            self.return_to_app();
        } else if self.inspector
            && (self.inspector_manual
                || inspector_overlay(ctx.screen_rect().width(), !self.collapsed))
        {
            // Esc must also dismiss an overlay opened by a saved preference.
            self.inspector_manual = true;
            self.inspector = false;
            if inspector_overlay(ctx.screen_rect().width(), !self.collapsed) {
                self.focus_input = true;
            }
        } else if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }
    pub(super) fn show_notice(&mut self, s: &str) {
        self.toast = Some((s.into(), Instant::now()));
    }
    fn close_search(&mut self) {
        self.searching = false;
        self.focus_search = false;
        self.query.clear();
    }
    fn toggle_rail(&mut self) {
        self.collapsed = !self.collapsed;
        if self.collapsed {
            self.close_search();
            self.editing = false;
        }
    }
    fn toggle_search(&mut self) {
        if self.configuring() {
            self.return_to_app();
        }
        self.collapsed = false;
        self.editing = false;
        self.focus_input = false;
        self.searching = !self.searching;
        self.focus_search = self.searching;
        self.query.clear();
    }
    fn shortcuts(&mut self, ui: &mut Ui) {
        let h = ui.allocate_space(vec2(ui.available_width(), 37.)).1;
        left(ui, h, "Сочетания клавиш", 24., WHITE);
        sub(ui, "Быстрые действия в Skyfade");
        ui.add_space(28.);
        for (s, key) in [
            ("Новая задача", "Ctrl + N"),
            ("Избранное", "Ctrl + D"),
            ("Поиск по задачам", "Ctrl + K"),
            ("Показать или скрыть боковую панель", "Ctrl + B"),
            ("Открыть настройки", "Ctrl + ,"),
            ("Запустить задачу", "Ctrl + Enter"),
            ("Подтвердить шаг", "F8"),
            ("Остановить выполнение", "F9"),
            ("Закрыть меню или вернуться", "Esc"),
        ] {
            let r = ui.allocate_space(vec2(ui.available_width(), 48.)).1;
            line(ui, r);
            left(ui, r, s, 14., WHITE);
            let w = width(ui, key, 13.) + 20.;
            let cap = Rect::from_center_size(r.right_center() - vec2(w / 2., 0.), vec2(w, 25.));
            ui.painter().rect_filled(cap, 7, CARD);
            text(
                ui,
                cap.center(),
                Align2::CENTER_CENTER,
                key,
                13.,
                INK,
                false,
            );
        }
    }
    fn hotkeys(&mut self, ui: &mut Ui) {
        if self.favorites.is_some() || !ui.is_enabled() {
            return;
        }
        #[cfg(feature = "remote-providers")]
        if self.api.confirm_forget {
            return;
        }
        if !ui.is_enabled()
            || !ui.input(|i| i.focused)
            || self.permission
            || ui.memory(|m| m.any_popup_open())
        {
            return;
        }
        use egui::{Key, Modifiers};
        let cmd = |k| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, k));
        if !self.configuring() && cmd(Key::D) {
            self.open_favorites();
            ui.disable();
            return;
        }
        if cmd(Key::N) {
            self.fresh();
        }
        if !self.configuring() && cmd(Key::B) {
            self.toggle_rail();
        }
        if cmd(Key::K) {
            if self.configuring() {
                self.focus_search = true;
            } else {
                self.toggle_search();
            }
        }
        if cmd(Key::Comma) && !self.configuring() {
            self.navigate(Page::General);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft)) {
            self.previous();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight)) {
            self.next();
        }
    }
    pub(super) fn home(&mut self, ui: &mut Ui) {
        self.hotkeys(ui);
        let total = ui.max_rect();
        if !self.inspector_manual {
            self.inspector = match self.display_prefs.inspector {
                1 => true,
                2 => false,
                _ => total.width() >= 1150.,
            };
        }
        self.chrome(ui, total);
        let open = !self.collapsed || self.configuring();
        let t = motion(ui, ui.id().with("rail-open"), open, 0.205);
        let side = rail_width(total.width());
        let rail = place(
            total.min + vec2(-((1. - t) * side).round(), 36.),
            side,
            total.height() - 36.,
        );
        if t > 0. {
            let mut rr = region(ui, rail, "sidebar");
            if !open {
                rr.disable();
            }
            self.rail(&mut rr, rail);
        }
        let base = Rect::from_min_max(pos2(rail.right(), rail.top()), total.max);
        let round = egui::CornerRadius {
            nw: 11,
            sw: 11,
            ne: 0,
            se: 0,
        };
        ui.painter().rect_filled(base, round, BG);
        ui.painter().rect_stroke(
            base,
            round,
            (1., Color::from_rgb(25, 25, 28)),
            StrokeKind::Inside,
        );
        let top = if self.configuring() { 32. } else { 46. };
        if !self.configuring() {
            self.thread_header(ui, base);
        }
        let mut r = base.with_min_y(base.top() + top);
        let chat = self.chat();
        // Decide docking from the final width, not the moving edge of the
        // sidebar. Resize the reserved space separately from the visible sheet.
        let overlay = inspector_overlay(total.width(), open);
        let show = chat && self.inspector;
        let v = motion(ui, ui.id().with("info"), show, 0.205);
        let docked = motion(ui, ui.id().with("docked"), show && !overlay, 0.205);
        let shade = (v - docked).max(0.);
        let info_width = (base.width() * 0.254).clamp(222., 300.).round();
        let drawer = place(
            pos2(base.right() - info_width - 10., r.top() + 3.),
            info_width,
            (r.height() - 18.).min(if self.page == Page::Review {
                292.
            } else {
                262.
            }),
        );
        if chat {
            let reserve = ((info_width + 10.) * docked).round();
            // The compositor may resize straight from a wide to a compact view.
            r.max.x -= reserve.min((base.width() - 500.).max(0.));
        }
        let ease = self.motion.page(ui);
        let mut content = region(ui, r, "page");
        if chat && ((overlay && show) || shade > 0.) {
            content.disable();
        }
        if chat {
            self.conversation(&mut content, r, ease);
        } else {
            content.set_opacity(0.1 + 0.9 * ease);
            self.details(&mut content, r.translate(vec2(0., 6. * (1. - ease))));
        }
        if v > 0. && chat {
            let d = drawer.translate(vec2(((1. - v) * (info_width + 10.)).round(), 0.));
            if shade > 0. {
                let out = r;
                let sense = Sense::click() - Sense::focusable_noninteractive();
                let modal = ui.interact(out, ui.id().with("close-info"), sense);
                if modal.clicked() && !d.contains(modal.interact_pointer_pos().unwrap_or_default())
                {
                    self.inspector = false;
                    self.inspector_manual = true;
                }
                ui.painter()
                    .rect_filled(out, 0, Color::from_black_alpha((70. * shade) as u8));
            }
            let mut sheet = region(ui, d.intersect(base), "info");
            if !show {
                sheet.disable();
            }
            sheet.set_opacity(v);
            self.inspector_panel(&mut sheet, d);
        }
        if let Some((msg, time)) = &self.toast {
            if let Some(fade) = motion::notice(ui, time.elapsed().as_secs_f32()) {
                let pt = pos2(base.center().x, base.top() + 56. + (1. - fade) * 4.);
                let rect = Rect::from_center_size(pt, vec2(width(ui, msg, 13.) + 32., 32.));
                ui.painter()
                    .rect_filled(rect, 16, CARD.gamma_multiply(fade));
                text(
                    ui,
                    pt,
                    Align2::CENTER_CENTER,
                    msg,
                    13.,
                    WHITE.gamma_multiply(fade),
                    false,
                );
            } else {
                self.toast = None;
            }
        }
        if self.prefill_guard
            && ui.input(|i| !i.key_down(egui::Key::Enter) && !i.pointer.any_down())
        {
            self.prefill_guard = false;
        }
        if ui.is_enabled() && !self.permission && self.favorites.is_none() {
            chrome::resize(ui, total);
        }
    }
}
