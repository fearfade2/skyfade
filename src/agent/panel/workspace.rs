use super::*;
use egui::{Align, Layout, Pos2, UiBuilder, Vec2};
const RAIL: Color = Color::from_rgb(17, 17, 20);
const WHITE: Color = Color::from_rgb(244, 244, 247);
const DIM: Color = Color::from_rgb(146, 146, 160);
fn place(at: Pos2, w: f32, h: f32) -> Rect {
    Rect::from_min_size(at, vec2(w, h))
}
fn text(ui: &Ui, at: Pos2, align: Align2, label: &str, size: f32, color: Color, strong: bool) {
    let font = if strong {
        FontId::new(size, egui::FontFamily::Name("strong".into()))
    } else {
        FontId::proportional(size)
    };
    ui.painter().text(at, align, label, font, color);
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
fn hit(ui: &mut Ui, r: Rect, id: impl std::hash::Hash, selected: bool) -> egui::Response {
    let id = ui.id().with(id);
    let response = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot =
        ui.ctx()
            .animate_bool_with_time(id.with("hover"), response.hovered() || selected, 0.12);
    if hot > 0. {
        ui.painter().rect_filled(
            r,
            9,
            Color::from_rgb(
                17 + (22. * hot) as u8,
                17 + (22. * hot) as u8,
                20 + (25. * hot) as u8,
            ),
        );
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(r, 9, (1., PINK), StrokeKind::Inside);
    }
    response
}
fn row(ui: &mut Ui, r: Rect, k: Icon, label: &str, active: bool) -> bool {
    let clicked = hit(ui, r, label, active).clicked();
    let ink = if active {
        WHITE
    } else {
        Color::from_rgb(198, 199, 210)
    };
    icon(
        ui,
        r.left_center() + vec2(18., 0.),
        k,
        if active { PINK } else { ink },
    );
    text(
        ui,
        r.left_center() + vec2(38., 0.),
        Align2::LEFT_CENTER,
        label,
        14.,
        ink,
        false,
    );
    clicked
}
fn limit(s: &str, n: usize) -> String {
    let clean = s.replace(['\n', '\r'], " ");
    if clean.chars().count() > n {
        format!("{}…", clean.chars().take(n).collect::<String>())
    } else {
        clean
    }
}
impl Pilot {
    pub(super) fn navigate(&mut self, to: Page) {
        self.page = to;
        self.changed = Instant::now();
    }
    fn fresh(&mut self) {
        self.goal.clear();
        self.consent = false;
        self.error = false;
        self.log.clear();
        self.status.clear();
        self.navigate(Page::Compose);
    }
    fn model_name(&self) -> String {
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            return if self.provider.model.is_empty() {
                "Выбрать модель".into()
            } else {
                limit(&self.provider.model, 28)
            };
        }
        "Локальная модель".into()
    }
    fn rail(&mut self, ui: &mut Ui, r: Rect) {
        ui.painter().rect_filled(r, 0, RAIL);
        let x = r.left() + 12.;
        let y = r.top();
        let width = r.width() - 24.;
        ui.painter().image(
            self.logo.id(),
            place(pos2(x + 7., y + 17.), 30., 30.),
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            WHITE,
        );
        text(
            ui,
            pos2(x + 45., y + 32.),
            Align2::LEFT_CENTER,
            "Skyfade",
            18.,
            WHITE,
            true,
        );
        let fold = place(pos2(r.right() - 45., y + 15.), 32., 32.);
        if hit(ui, fold, "fold", false)
            .on_hover_text("Свернуть меню")
            .clicked()
        {
            self.collapsed = true;
        }
        icon(ui, fold.center(), Icon::Panel, DIM);
        let line = |h| place(pos2(x, y + h), width, 38.);
        if row(
            ui,
            line(72.),
            Icon::Write,
            "Новая задача",
            self.page == Page::Compose,
        ) {
            self.fresh();
        }
        if row(
            ui,
            line(114.),
            Icon::Sliders,
            "Модель и доступ",
            self.page == Page::Settings,
        ) {
            self.navigate(Page::Settings)
        }
        text(
            ui,
            pos2(x + 10., y + 193.),
            Align2::LEFT_CENTER,
            "Недавние",
            13.,
            DIM,
            true,
        );
        if self.entries.is_empty() {
            text(
                ui,
                pos2(x + 10., y + 226.),
                Align2::LEFT_CENTER,
                "Задач пока нет",
                13.,
                DIM,
                false,
            );
        } else {
            let clear = place(pos2(r.right() - 44., y + 178.), 30., 30.);
            if hit(ui, clear, "clear", false)
                .on_hover_text("Очистить список задач")
                .clicked()
            {
                self.entries.clear();
                self.fresh();
            }
            icon(ui, clear.center(), Icon::X, DIM);
            let area =
                Rect::from_min_max(pos2(x, y + 213.), pos2(r.right() - 12., r.bottom() - 118.));
            let mut list = region(ui, area, "recents");
            egui::ScrollArea::vertical().show(&mut list, |ui| {
                for i in 0..self.entries.len() {
                    let (_, r) = ui.allocate_space(vec2(width, 34.));
                    let e = &self.entries[i];
                    let chosen = hit(ui, r, ("history", i), false)
                        .on_hover_text(&e.goal)
                        .clicked();
                    icon(
                        ui,
                        r.left_center() + vec2(14., 0.),
                        Icon::Archive,
                        if e.error { PINK } else { DIM },
                    );
                    text(
                        ui,
                        r.left_center() + vec2(32., 0.),
                        Align2::LEFT_CENTER,
                        &limit(&e.goal, 19),
                        13.,
                        WHITE,
                        false,
                    );
                    if chosen {
                        self.goal = e.goal.clone();
                        self.status = e.status.clone();
                        self.log = e.log.clone();
                        self.error = e.error;
                        self.consent = false;
                        self.navigate(Page::Review)
                    }
                }
            });
        }
        let bottom = r.bottom() - 94.;
        if row(
            ui,
            place(pos2(x, bottom), width, 36.),
            Icon::Help,
            "Как пользоваться",
            self.page == Page::Help,
        ) {
            self.navigate(Page::Help)
        }
        ui.painter()
            .hline(x + 8. ..=r.right() - 20., bottom + 44., (1., EDGE));
        text(
            ui,
            pos2(x + 9., bottom + 68.),
            Align2::LEFT_CENTER,
            "Skyfade  0.2.0",
            12.,
            DIM,
            false,
        );
        text(
            ui,
            pos2(r.right() - 21., bottom + 68.),
            Align2::RIGHT_CENTER,
            "PREVIEW",
            10.,
            PINK,
            true,
        );
    }
    fn compose(&mut self, ui: &mut Ui, r: Rect) {
        let wide = (r.width() - 60.).min(720.);
        let cx = r.center().x;
        let y = r.top() + ((r.height() - 448.) * 0.43).max(10.);
        let left = cx - wide / 2.;
        let t = ui.input(|s| s.time) as f32;
        let still = self.reduced || !ui.input(|i| i.focused);
        if !still {
            ui.ctx().request_repaint_after(Duration::from_millis(45));
        }
        mascot(ui, pos2(cx, y + 45.), t, still);
        text(
            ui,
            pos2(cx, y + 116.),
            Align2::CENTER_CENTER,
            "Чем помочь на экране?",
            if wide < 520. { 28. } else { 33. },
            WHITE,
            true,
        );
        let bar = place(pos2(left, y + 166.), wide, 145.);
        let edit = ui.id().with("goal");
        let focused = ui.memory(|m| m.has_focus(edit));
        let amt = ui
            .ctx()
            .animate_bool_with_time(edit.with("focus"), focused, 0.2);
        let p = ui.painter().clone();
        p.rect_filled(bar.translate(vec2(0., 5.)), 22, Color::from_black_alpha(30));
        p.rect_filled(bar, 22, CARD);
        p.rect_stroke(
            bar,
            22,
            Stroke::new(
                1.2_f32,
                Color::from_rgb(65 + (amt * 106.) as u8, 65, 75 + (amt * 25.) as u8),
            ),
            StrokeKind::Inside,
        );
        let mut a = region(
            ui,
            place(bar.min + vec2(20., 16.), wide - 40., 73.),
            "input",
        );
        egui::ScrollArea::vertical().show(&mut a, |ui| {
            let resp = ui.add(
                egui::TextEdit::multiline(&mut self.goal)
                    .id(edit)
                    .hint_text("Опишите задачу или продиктуйте её…")
                    .frame(false)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(17.))
                    .char_limit(700),
            );
            if resp.changed() {
                self.consent = false;
                self.error = false
            }
        });
        let cy = bar.bottom() - 31.;
        let model = place(pos2(left + 10., cy - 17.), (wide - 145.).min(260.), 34.);
        if hit(ui, model, "model", false)
            .on_hover_text("Настроить модель")
            .clicked()
        {
            self.navigate(Page::Settings);
        }
        icon(ui, pos2(left + 29., cy), Icon::Sliders, SOFT);
        text(
            ui,
            pos2(left + 49., cy),
            Align2::LEFT_CENTER,
            &self.model_name(),
            13.,
            SOFT,
            false,
        );
        let voice = Rect::from_center_size(pos2(bar.right() - 84., cy), Vec2::splat(35.));
        if hit(ui, voice, "voice", self.speech.is_some())
            .on_hover_text("Диктовать задачу")
            .clicked()
        {
            if self.speech.is_some() {
                self.stop.store(true, Ordering::Release);
            } else {
                self.speech()
            }
        }
        icon(
            ui,
            voice.center(),
            Icon::Voice,
            if self.speech.is_some() { PINK } else { WHITE },
        );
        let launch = Rect::from_center_size(pos2(bar.right() - 33., cy), Vec2::splat(38.));
        let enabled = !self.goal.trim().is_empty() && self.speech.is_none();
        let send =
            hit(ui, launch, "launch", false).on_hover_text("Запустить задачу  ·  Ctrl+Enter");
        p.circle_filled(
            launch.center(),
            if send.hovered() && enabled { 20. } else { 18. },
            if enabled {
                RED
            } else {
                Color::from_rgb(75, 73, 83)
            },
        );
        icon(ui, launch.center(), Icon::Arrow, WHITE);
        let mut hint = region(
            ui,
            place(pos2(left + 2., bar.bottom() + 13.), wide - 4., 96.),
            "consent",
        );
        let mut consent =
            "Разрешить снимки всего экрана локальной модели на эту задачу".to_string();
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            consent = format!(
                "Разрешить отправку снимков всего экрана, задачи и шагов на {}",
                self.provider
                    .host()
                    .unwrap_or_else(|_| "указанный сервер".into())
            );
        }
        hint.checkbox(&mut self.consent, Text::new(consent).size(13.).color(SOFT));
        if enabled
            && (send.clicked() || ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)))
        {
            if let Err(e) = self.start(ui.ctx()) {
                self.error = true;
                self.status = e;
            }
        }
        if self.error || self.speech.is_some() {
            hint.label(Text::new(&self.status).color(PINK).size(13.));
            return;
        }
        let choices = [
            (
                Icon::Search,
                "Найти текст",
                "В открытом редакторе открой поиск и найди слово «макет».",
            ),
            (
                Icon::Pointer,
                "Нажать кнопку",
                "Найди на экране кнопку «Далее» и нажми её один раз.",
            ),
            (
                Icon::Screen,
                "Изучить экран",
                "Кратко опиши, что сейчас видно на экране, без кликов и ввода.",
            ),
        ];
        let chip_width = (wide / 3. - 8.).min(162.);
        for (i, (k, label, task)) in choices.into_iter().enumerate() {
            let rect = Rect::from_center_size(
                pos2(cx + (i as f32 - 1.) * (chip_width + 10.), y + 410.),
                vec2(chip_width, 36.),
            );
            let resp = hit(ui, rect, label, false);
            p.rect_stroke(rect, 10, (1., EDGE), StrokeKind::Inside);
            icon(ui, rect.left_center() + vec2(18., 0.), k, DIM);
            text(
                ui,
                rect.center() + vec2(11., 0.),
                Align2::CENTER_CENTER,
                label,
                12.5,
                SOFT,
                false,
            );
            if resp.clicked() {
                self.goal = task.into();
                self.consent = false;
                ui.memory_mut(|m| m.request_focus(edit));
            }
        }
    }
    fn details(&mut self, ui: &mut Ui, r: Rect) {
        let wide = (r.width() - 64.).min(610.);
        let mut body = region(
            ui,
            place(
                pos2(r.center().x - wide / 2., r.top() + 16.),
                wide,
                r.height() - 32.,
            ),
            "details",
        );
        egui::ScrollArea::vertical().show(&mut body,|ui|{
            ui.set_width(wide-12.);
            ui.spacing_mut().item_spacing=vec2(8.,12.);
            match self.page{
                Page::Settings=>{
                    card().show(ui,|ui|{
                        ui.set_width(wide-54.);
                        ui.spacing_mut().interact_size.y=34.;
                        self.settings(ui)
                    });
                    card().show(ui,|ui|{
                        ui.set_width(wide-54.);
                        ui.label(title("Разрешения и вид",18.));
                        ui.checkbox(&mut self.nav,"Автоматически наводить мышь и прокручивать");
                        ui.checkbox(&mut self.reduced,"Уменьшить движение");
                        sub(ui,"Клики, клавиши, перетаскивание и ввод текста всегда требуют F8. До 16 шагов и 5 минут на задачу.");
                    });
                    if ui.add(button("Готово")).clicked(){self.consent=false;self.navigate(Page::Compose)}
                }
                Page::Help=>{
                    ui.label(title("Первые шаги",26.));
                    let help=[
                        ("01   Подключите модель","В «Модель и доступ» выберите локальный llama.cpp или API со зрением. Укажите модель, которая понимает изображения и возвращает JSON."),
                        ("02   Подготовьте экран","Откройте нужное приложение. Закройте личные документы и уведомления. Агент видит весь экран. При выборе API снимки отправляются провайдеру."),
                        ("03   Дайте задачу","Введите команду и разрешите снимки на одну задачу. Нажмите стрелку. За 4 секунды переключитесь в нужное окно с помощью Alt+Tab."),
                        ("04   Проверьте действие","Сверьте цель на миниатюре и текст. F8 подтверждает шаг, F9 останавливает сеанс. Активное приложение тоже может получить эти клавиши. Не подтверждайте платежи, удаление, ввод паролей и незнакомые команды."),
                        ("05   Завершение","После шага агент сверит экран с задачей. При сомнении остановите сеанс. Задачи хранятся в памяти до выхода. Для старого режима запускайте skyfade --classic.")];
                    for (heading,explain) in help{ui.label(title(heading,16.));sub(ui,explain);ui.add_space(6.);}
                    if ui.add(button("К задаче")).clicked(){self.navigate(Page::Compose)}
                }
                Page::Review=>{
                    ui.label(title("Результат задачи",25.));
                    sub(ui,&self.goal);
                    card().show(ui,|ui|{
                        ui.set_width(wide-54.);
                        ui.label(Text::new(&self.status).color(if self.error{PINK}else{MINT}).size(16.));
                        for (i,s) in self.log.iter().enumerate(){sub(ui,format!("{:02}    {s}",i+1));}
                    });
                    ui.horizontal(|ui|{
                        if ui.add(button("Повторить")).clicked(){self.consent=false;self.error=false;self.navigate(Page::Compose)}
                        if ui.button("Новая задача").clicked(){self.fresh();}
                    });
                }
                Page::Compose=>{}
            }
        });
    }
    pub(super) fn home(&mut self, ui: &mut Ui) {
        let total = ui.max_rect();
        let amt = if self.reduced {
            if self.collapsed {
                0.
            } else {
                1.
            }
        } else {
            ui.ctx()
                .animate_bool_with_time(ui.id().with("rail-open"), !self.collapsed, 0.2)
        };
        let side = total.width().mul_add(0.20, 0.).clamp(195., 238.);
        let rail = place(
            total.min - vec2(side * (1. - amt), 0.),
            side,
            total.height(),
        );
        if amt > 0.001 {
            self.rail(ui, rail)
        }
        let base = Rect::from_min_max(pos2(rail.right(), total.top()), total.max);
        ui.painter().vline(
            base.left(),
            base.y_range(),
            (1., Color::from_rgb(39, 39, 45)),
        );
        let head = base.left_top() + vec2(23., 30.);
        if self.collapsed {
            let rect = Rect::from_center_size(head + vec2(6., 0.), Vec2::splat(35.));
            if hit(ui, rect, "unfold", false).clicked() {
                self.collapsed = false
            }
            icon(ui, rect.center(), Icon::Panel, SOFT)
        }
        let name = match self.page {
            Page::Compose => "Рабочий стол",
            Page::Help => "Справка",
            Page::Review => "История",
            Page::Settings => "Настройки",
        };
        text(
            ui,
            head + vec2(if self.collapsed { 34. } else { 0. }, 0.),
            Align2::LEFT_CENTER,
            name,
            14.,
            WHITE,
            true,
        );
        let gate = place(pos2(base.right() - 190., base.top() + 13.), 171., 34.);
        if hit(ui, gate, "access", false).clicked() {
            self.navigate(Page::Settings)
        }
        icon(ui, gate.left_center() + vec2(18., 0.), Icon::Shield, MINT);
        text(
            ui,
            gate.left_center() + vec2(34., 0.),
            Align2::LEFT_CENTER,
            if self.nav {
                "Автопрокрутка"
            } else {
                "С подтверждением"
            },
            13.,
            SOFT,
            false,
        );
        let r = Rect::from_min_max(base.min + vec2(0., 54.), base.max - vec2(0., 36.));
        let progress = if self.reduced {
            1.
        } else {
            (self.changed.elapsed().as_secs_f32() / 0.24).min(1.)
        };
        let mut content = region(ui, r, "page");
        if progress < 1. {
            content.set_opacity(0.3 + 0.7 * progress);
            ui.ctx().request_repaint();
        }
        if self.page == Page::Compose {
            self.compose(&mut content, r)
        } else {
            self.details(&mut content, r)
        }
        text(
            ui,
            base.center_bottom() - vec2(0., 20.),
            Align2::CENTER_CENTER,
            "F8   Подтвердить шаг         ·         F9   Остановить         ·         До 16 шагов",
            12.,
            DIM,
            false,
        );
    }
}
