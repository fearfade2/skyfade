use super::art::{icon, mascot, Icon};
use super::*;
use egui::{pos2, Align2, FontId, Rect, Sense, Stroke, StrokeKind};
mod workspace;
#[cfg(feature = "remote-providers")]
use crate::providers::{Kind, Provider};
use egui::{vec2, Color32 as Color, Context, RichText as Text, Ui, ViewportCommand as Cmd};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const BG: Color = Color::from_rgb(24, 24, 28);
const CARD: Color = Color::from_rgb(34, 34, 40);
const EDGE: Color = Color::from_rgb(53, 54, 67);
const SOFT: Color = Color::from_rgb(176, 178, 195);
const PINK: Color = Color::from_rgb(255, 97, 135);
const RED: Color = Color::from_rgb(211, 18, 65);
const MINT: Color = Color::from_rgb(124, 221, 186);
const SIZE: [f32; 2] = [494., 284.];
fn title(s: impl Into<String>, size: f32) -> Text {
    Text::new(s)
        .font(egui::FontId::new(
            size,
            egui::FontFamily::Name("strong".into()),
        ))
        .color(Color::WHITE)
}
fn sub(ui: &mut Ui, s: impl Into<String>) {
    ui.label(Text::new(s).color(SOFT).size(14.));
}
fn card() -> egui::Frame {
    egui::Frame::NONE
        .fill(CARD)
        .stroke((1., EDGE))
        .corner_radius(16)
        .inner_margin(20)
}
fn button(s: &str) -> egui::Button<'_> {
    egui::Button::new(title(s, 15.))
        .fill(RED)
        .corner_radius(10)
        .min_size(vec2(130., 42.))
}
struct Review {
    shown: Arc<AtomicBool>,
    what: String,
    why: String,
    preview: egui::TextureHandle,
    point: Option<[f32; 2]>,
    end: Option<[f32; 2]>,
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Page {
    Compose,
    Settings,
    Help,
    Review,
}
struct Entry {
    goal: String,
    status: String,
    log: Vec<String>,
    error: bool,
}
pub struct Pilot {
    page: Page,
    entries: Vec<Entry>,
    collapsed: bool,
    reduced: bool,
    changed: Instant,
    id: u64,
    logo: egui::TextureHandle,
    goal: String,
    nav: bool,
    consent: bool,
    #[cfg(feature = "remote-providers")]
    cloud: bool,
    #[cfg(feature = "remote-providers")]
    provider: Provider,
    #[cfg(feature = "remote-providers")]
    secret: zeroize::Zeroizing<String>,
    status: String,
    error: bool,
    log: Vec<String>,
    review: Option<Review>,
    active: Option<Receiver<Update>>,
    stop: Arc<AtomicBool>,
    speech: Option<Receiver<Result<String>>>,
    saved: Option<egui::Rect>,
}
impl Pilot {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let id = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => h.window as u64,
            Ok(RawWindowHandle::Xcb(h)) => h.window.get() as u64,
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
            _ => 0,
        };
        let ctx = &cc.egui_ctx;
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(Color::from_rgb(235, 236, 242));
        visuals.extreme_bg_color = BG;
        visuals.widgets.inactive.bg_fill = EDGE;
        visuals.widgets.inactive.weak_bg_fill = EDGE;
        visuals.selection.bg_fill = RED;
        ctx.set_visuals(visuals);
        let image = image::load_from_memory(include_bytes!("../ui/assets/skyfade.png"))
            .expect("embedded PNG")
            .to_rgba8();
        let logo = ctx.load_texture(
            "skyfade",
            egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            ),
            Default::default(),
        );
        Self {
            id,
            page: Page::Compose,
            entries: Vec::new(),
            collapsed: false,
            reduced: false,
            changed: Instant::now(),
            logo,
            goal: String::new(),
            nav: false,
            consent: false,
            #[cfg(feature = "remote-providers")]
            cloud: false,
            #[cfg(feature = "remote-providers")]
            provider: Provider {
                id: 0,
                kind: Kind::OpenAi,
                name: "Skyfade".into(),
                endpoint: Kind::OpenAi.endpoint().into(),
                model: String::new(),
            },
            #[cfg(feature = "remote-providers")]
            secret: zeroize::Zeroizing::new(String::new()),
            status: "Готов к новой задаче".into(),
            error: false,
            log: Vec::new(),
            review: None,
            active: None,
            stop: Arc::new(AtomicBool::new(false)),
            speech: None,
            saved: None,
        }
    }
    fn model(&self) -> Result<Model> {
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            self.provider.validate()?;
            crate::providers::validate_key(&self.secret)?;
            if self.goal.contains(&**self.secret) {
                return Err("Уберите ключ из текста задания.".into());
            }
            return Ok(Model::Cloud(
                self.provider.clone(),
                Arc::new(self.secret.clone()),
            ));
        }
        Ok(Model::Local)
    }
    fn start(&mut self, ctx: &Context) -> Result<()> {
        if !self.consent || self.active.is_some() || self.speech.is_some() {
            return Err("Проверьте разрешения сеанса.".into());
        }
        if self.id == 0 {
            return Err("Нужен локальный сеанс X11 или Windows.".into());
        }
        crate::chat::checked_len(&self.goal, 700)?;
        let model = self.model()?;
        let (updates, rx) = mpsc::channel();
        self.stop = Arc::new(AtomicBool::new(false));
        let job = Job {
            goal: self.goal.clone(),
            model,
            nav: self.nav,
            handle: self.id,
            updates,
            stop: self.stop.clone(),
            ctx: ctx.clone(),
        };
        self.saved = ctx.input(|i| i.viewport().outer_rect);
        ctx.send_viewport_cmd(Cmd::Maximized(false));
        ctx.send_viewport_cmd(Cmd::MinInnerSize(SIZE.into()));
        ctx.send_viewport_cmd(Cmd::InnerSize(SIZE.into()));
        ctx.send_viewport_cmd(Cmd::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(Cmd::OuterPosition(egui::pos2(32., 42.)));
        self.status = "Запускаю сеанс…".into();
        self.consent = false;
        self.error = false;
        self.log.clear();
        self.active = Some(rx);
        thread::spawn(move || {
            let result = job.run();
            job.stop.store(true, Ordering::Release);
            let _ = job.emit(Update::Finish(result));
        });
        Ok(())
    }
    fn finish(&mut self, ctx: &Context, result: Result<String>) {
        self.active = None;
        self.review = None;
        self.error = result.is_err();
        self.status = result.unwrap_or_else(|e| e);
        self.entries.insert(
            0,
            Entry {
                goal: self.goal.clone(),
                status: self.status.clone(),
                log: self.log.clone(),
                error: self.error,
            },
        );
        self.entries.truncate(20);
        self.navigate(Page::Review);
        ctx.send_viewport_cmd(Cmd::WindowLevel(egui::WindowLevel::Normal));
        ctx.send_viewport_cmd(Cmd::MinInnerSize(vec2(790., 600.)));
        ctx.send_viewport_cmd(Cmd::InnerSize(vec2(1110., 720.)));
        if let Some(r) = self.saved.take() {
            ctx.send_viewport_cmd(Cmd::OuterPosition(r.min))
        }
        ctx.send_viewport_cmd(Cmd::Minimized(false));
        ctx.send_viewport_cmd(Cmd::Focus);
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.speech {
            match rx.try_recv() {
                Ok(r) => {
                    self.speech = None;
                    self.error = r.is_err();
                    match r {
                        Ok(s) => {
                            self.goal = s;
                            self.consent = false;
                            self.status = "Проверьте распознанную задачу.".into()
                        }
                        Err(e) => self.status = e,
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.speech = None;
                    self.status = "Микрофон недоступен.".into()
                }
                _ => {
                    self.status = crate::voice::progress().into();
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
        }
        while let Some(rx) = &self.active {
            match rx.try_recv() {
                Ok(Update::Status(s)) => {
                    self.status = s;
                    self.review = None;
                }
                Ok(Update::Review {
                    shown,
                    what,
                    why,
                    preview,
                    point,
                    end,
                }) => {
                    self.review = Some(Review {
                        shown,
                        what,
                        why,
                        point,
                        end,
                        preview: ctx.load_texture("step", preview, Default::default()),
                    })
                }
                Ok(Update::Applied(s)) => {
                    self.status = "Проверяю результат…".into();
                    self.log.push(s);
                    self.review = None;
                }
                Ok(Update::Finish(r)) => self.finish(ctx, r),
                Err(TryRecvError::Disconnected) => self.finish(ctx, Err("Сеанс прерван.".into())),
                Err(TryRecvError::Empty) => break,
            }
        }
    }
    fn speech(&mut self) {
        if let Err(e) = crate::voice::status() {
            self.error = true;
            self.status = e;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.speech = Some(rx);
        self.stop = Arc::new(AtomicBool::new(false));
        let flag = self.stop.clone();
        thread::spawn(move || {
            let _ = tx.send(crate::voice::listen(&flag));
        });
    }
    fn settings(&mut self, ui: &mut Ui) {
        ui.label(title("Модель со зрением", 19.));
        ui.add_space(9.);
        #[cfg(feature = "remote-providers")]
        {
            ui.horizontal(|ui| {
                if ui
                    .selectable_value(&mut self.cloud, false, "На компьютере")
                    .changed()
                    | ui.selectable_value(&mut self.cloud, true, "Через API")
                        .changed()
                {
                    self.consent = false;
                }
            });
            ui.add_space(10.);
            if self.cloud {
                let p = &mut self.provider;
                if ui.button("BluesMinds   ·   /v1").clicked() {
                    if p.endpoint != "https://api.bluesminds.com/v1" {
                        self.secret.clear();
                    }
                    p.endpoint = "https://api.bluesminds.com/v1".into();
                    p.kind = Kind::Custom;
                    p.model = "openai/gpt-6-sol".into();
                    self.consent = false;
                }
                let old = p.kind;
                egui::ComboBox::from_id_salt("kind")
                    .selected_text(p.kind.label())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for k in Kind::ALL {
                            ui.selectable_value(&mut p.kind, k, k.label());
                        }
                    });
                if old != p.kind {
                    p.endpoint = p.kind.endpoint().into();
                    p.model.clear();
                    self.secret.clear();
                    self.consent = false;
                }
                if p.kind == Kind::Custom
                    && ui
                        .add(
                            egui::TextEdit::singleline(&mut p.endpoint)
                                .hint_text("https://…/v1")
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                {
                    self.secret.clear();
                    self.consent = false;
                }
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut p.model)
                            .hint_text("ID модели со зрением")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.consent = false;
                }
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut *self.secret)
                            .password(true)
                            .hint_text("API-ключ на этот запуск")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.consent = false;
                }
                ui.add_space(6.);
                sub(
                    ui,
                    "Ключ хранится в памяти до выхода. Провайдер может брать плату за каждый шаг.",
                );
                if ui.small_button("Очистить ключ").clicked() {
                    self.secret.clear();
                    self.consent = false;
                }
                return;
            }
        }
        ui.label(Text::new("llama.cpp  •  127.0.0.1:8080").color(MINT));
        sub(ui,"Запустите llama-server с визуальной моделью и проектором. Снимки обрабатывает ваш локальный сервер.");
    }
    fn dock(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.image((self.logo.id(), vec2(29., 29.)));
            ui.label(title(
                format!("Skyfade   /   {:02} из 16", self.log.len() + 1),
                16.,
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(button("Стоп  ·  F9")).clicked() {
                    self.stop.store(true, Ordering::Release);
                }
            });
        });
        ui.add_space(6.);
        if let Some(r) = &self.review {
            let label = ui.add(egui::Label::new(title(&r.what, 15.)).wrap());
            if ui.clip_rect().contains_rect(label.rect) {
                r.shown.store(true, Ordering::Release);
            }
            ui.horizontal(|ui| {
                let size = r.preview.size_vec2();
                let rect = ui
                    .image((r.preview.id(), size * (184. / size.x).min(100. / size.y)))
                    .rect;
                for pt in [r.point, r.end].into_iter().flatten() {
                    let p = rect.min + vec2(pt[0] * rect.width(), pt[1] * rect.height());
                    ui.painter().circle_stroke(p, 6., (2., Color::WHITE));
                    ui.painter().circle_stroke(p, 4., (2., RED));
                }
                ui.vertical(|ui| {
                    sub(ui, &r.why);
                });
            });
            ui.label(
                Text::new("F8   Подтвердить шаг в активном окне")
                    .color(MINT)
                    .size(15.),
            );
        } else {
            ui.add_space(24.);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(title(&self.status, 17.));
            });
            ui.add_space(12.);
            sub(
                ui,
                "Проверьте цель перед подтверждением. Не переключайте окно во время шага.",
            );
        }
    }
}
impl eframe::App for Pilot {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if self.active.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.navigate(Page::Compose);
            self.consent = false;
        }
        let live = self.active.is_some();
        if ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || i.viewport().close_requested()
                || (live && i.viewport().minimized == Some(true))
        }) {
            self.stop.store(true, Ordering::Release);
        }
        let margin = if live { 14 } else { 0 };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG).inner_margin(margin))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                ui.spacing_mut().interact_size.y = 26.;
                if live {
                    self.dock(ui)
                } else {
                    self.home(ui);
                }
            });
    }
}
impl Drop for Pilot {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
