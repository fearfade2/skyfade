use super::art::{icon, Icon};
use super::*;
use egui::{pos2, Align2, FontId, Rect, Sense, Stroke, StrokeKind};
#[cfg(feature = "remote-providers")]
mod connections;
mod display_prefs;
mod motion;
mod templates;
mod workspace;
#[cfg(feature = "remote-providers")]
use crate::providers::{Kind, Provider};
use display_prefs::DisplayPrefs;
use egui::{vec2, Color32 as Color, Context, RichText as Text, Ui, ViewportCommand as Cmd};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const BG: Color = Color::from_rgb(15, 15, 17);
const CARD: Color = Color::from_rgb(37, 37, 39);
const EDGE: Color = Color::from_rgb(33, 33, 36);
const SOFT: Color = Color::from_rgb(166, 166, 171);
const PINK: Color = Color::from_rgb(255, 139, 148);
const RED: Color = Color::from_rgb(237, 65, 92);
const MINT: Color = Color::from_rgb(142, 214, 188);
const WHITE: Color = Color::from_rgb(229, 229, 232);
const DIM: Color = Color::from_rgb(145, 145, 152);
pub(super) const SIZE: [f32; 2] = [494., 296.];
const ACCENTS: [Color; 5] = [
    Color::from_rgb(255, 119, 134),
    Color::from_rgb(147, 145, 236),
    Color::from_rgb(125, 190, 255),
    MINT,
    Color::from_rgb(255, 179, 111),
];
fn sub(ui: &mut Ui, s: impl Into<String>) {
    ui.label(Text::new(s).size(14.).color(SOFT));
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
    Welcome,
    General,
    Voice,
    Privacy,
    Shortcuts,
    Compose,
    Settings,
    Control,
    Appearance,
    Library,
    Help,
    Review,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Location {
    page: Page,
    index: Option<usize>,
}

struct Entry {
    // Stable across insertions: a new result must not inherit another task's scroll offset.
    started: Instant,
    elapsed: Duration,
    model: String,
    nav: bool,
    observe_only: bool,
    goal: String,
    status: String,
    log: Vec<String>,
    error: bool,
}
pub struct Pilot {
    page: Page,
    entries: Vec<Entry>,
    back: Vec<Location>,
    forward: Vec<Location>,
    started: Instant,
    inspector: bool,
    inspector_manual: bool,
    show_steps: bool,
    show_recent: bool,
    show_presets: bool,
    editing: bool,
    last_settings: String,
    focus_search: bool,
    focus_input: bool,
    reset_draft_edit: bool,
    failed_only: bool,
    reverse: bool,
    compose_height: f32,
    toast: Option<(String, Instant)>,
    collapsed: bool,
    reduced: bool,
    accent: Color,
    display_prefs: DisplayPrefs,
    accent_input: String,
    accent_error: bool,
    display_error: bool,
    voice_status: Option<String>,
    permission: bool,
    favorites: Option<workspace::Favorites>,
    prefill_guard: bool,
    current: Option<usize>,
    query: String,
    searching: bool,
    was_max: bool,
    saved_size: egui::Vec2,
    motion: motion::Motion,
    id: u64,
    logo: egui::TextureHandle,
    goal: String,
    nav: bool,
    observe_only: bool,
    consent: bool,
    #[cfg(feature = "remote-providers")]
    cloud: bool,
    #[cfg(feature = "remote-providers")]
    provider: Provider,
    #[cfg(feature = "remote-providers")]
    secret: zeroize::Zeroizing<String>,
    #[cfg(feature = "remote-providers")]
    api: connections::ApiSettings,
    status: String,
    error: bool,
    log: Vec<String>,
    review: Option<Review>,
    active: Option<Receiver<Update>>,
    stop: Arc<AtomicBool>,
    speech: Option<Receiver<Result<String>>>,
    saved: Option<egui::Rect>,
    tray: Option<crate::tray::Tray>,
    tray_hidden: bool,
    exit_requested: bool,
    closing: bool,
}
impl Pilot {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let id = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => h.window as u64,
            Ok(RawWindowHandle::Xcb(h)) => h.window.get() as u64,
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
            _ => 0,
        };
        let mut pilot = Self::from_display(&cc.egui_ctx, id, DisplayPrefs::load());
        pilot.tray = crate::tray::Tray::new(cc).ok();
        pilot
    }
    #[cfg(test)]
    fn with_context(ctx: &Context, id: u64) -> Self {
        Self::from_display(ctx, id, DisplayPrefs::default())
    }
    fn from_display(ctx: &Context, id: u64, display_prefs: DisplayPrefs) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(Color::from_rgb(235, 236, 242));
        visuals.extreme_bg_color = Color::from_gray(25);
        visuals.window_fill = Color::from_rgb(31, 31, 34);
        visuals.window_stroke = Stroke::new(1_f32, Color::from_gray(60));
        visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, Color::from_gray(55));
        visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, Color::from_gray(84));
        visuals.widgets.active.bg_stroke = Stroke::new(1_f32, Color::from_gray(110));
        visuals.widgets.hovered.weak_bg_fill = Color::from_gray(50);
        visuals.widgets.active.weak_bg_fill = Color::from_gray(57);
        visuals.widgets.open.weak_bg_fill = Color::from_gray(46);
        visuals.selection.stroke = Stroke::new(1_f32, WHITE);
        visuals.hyperlink_color = SOFT;
        visuals.widgets.inactive.bg_fill = EDGE;
        visuals.widgets.inactive.weak_bg_fill = EDGE;
        visuals.selection.bg_fill = Color::from_rgb(78, 66, 100);
        visuals.window_corner_radius = 12.into();
        visuals.menu_corner_radius = 11.into();
        visuals.popup_shadow = egui::epaint::Shadow {
            offset: [0, 5],
            blur: 20,
            spread: 1,
            color: Color::from_black_alpha(98),
        };
        visuals.text_cursor.blink = false;
        ctx.set_visuals(visuals);
        ctx.style_mut(|s| {
            if display_prefs.reduced {
                s.animation_time = 0.;
                s.scroll_animation = egui::style::ScrollAnimation::none();
            }
            s.spacing.scroll = egui::style::ScrollStyle::thin();
            s.spacing.scroll.bar_width = 5.;
            s.spacing.menu_margin = egui::Margin::same(5);
            s.interaction.tooltip_delay = 0.52;
        });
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
        #[cfg(all(feature = "remote-providers", not(test)))]
        let api = connections::ApiSettings::new();
        #[cfg(all(feature = "remote-providers", test))]
        let api = connections::ApiSettings::empty();
        Self {
            id,
            page: if display_prefs.start_in_composer {
                Page::Compose
            } else {
                Page::Welcome
            },
            back: Vec::new(),
            forward: Vec::new(),
            started: Instant::now(),
            inspector: true,
            inspector_manual: false,
            show_steps: false,
            show_recent: display_prefs.show_recents,
            show_presets: display_prefs.show_examples,
            editing: false,
            last_settings: String::new(),
            focus_search: false,
            focus_input: display_prefs.start_in_composer,
            reset_draft_edit: false,
            failed_only: false,
            reverse: false,
            compose_height: 0.,
            toast: None,
            entries: Vec::new(),
            collapsed: false,
            reduced: display_prefs.reduced,
            accent: Color::from_rgb(
                display_prefs.accent[0],
                display_prefs.accent[1],
                display_prefs.accent[2],
            ),
            display_prefs,
            accent_input: format!(
                "#{:02X}{:02X}{:02X}",
                display_prefs.accent[0], display_prefs.accent[1], display_prefs.accent[2]
            ),
            accent_error: false,
            display_error: false,
            voice_status: None,
            permission: false,
            favorites: None,
            prefill_guard: false,
            current: None,
            query: String::new(),
            searching: false,
            was_max: false,
            saved_size: vec2(1110., 720.),
            motion: motion::Motion::default(),
            logo,
            goal: String::new(),
            nav: false,
            observe_only: false,
            consent: false,
            #[cfg(feature = "remote-providers")]
            cloud: false,
            #[cfg(feature = "remote-providers")]
            provider: api
                .saved
                .as_ref()
                .map(|s| s.provider.clone())
                .unwrap_or_else(|| Provider {
                    id: 0,
                    kind: Kind::OpenAi,
                    name: "Skyfade".into(),
                    endpoint: Kind::OpenAi.endpoint().into(),
                    model: String::new(),
                }),
            #[cfg(feature = "remote-providers")]
            secret: zeroize::Zeroizing::new(String::new()),
            #[cfg(feature = "remote-providers")]
            api,
            status: "Готов к новой задаче".into(),
            error: false,
            log: Vec::new(),
            review: None,
            active: None,
            stop: Arc::new(AtomicBool::new(false)),
            speech: None,
            saved: None,
            tray: None,
            tray_hidden: false,
            exit_requested: false,
            closing: false,
        }
    }
    fn model(&self) -> Result<Model> {
        #[cfg(feature = "remote-providers")]
        if self.cloud {
            if self.api.busy() {
                return Err("Подождите завершения доступа к хранилищу.".into());
            }
            self.provider.validate()?;
            crate::providers::validate_key(&self.secret)?;
            self.check_api_binding()?;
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
        if !self.consent
            || self.favorites.is_some()
            || self.prefill_guard
            || self.active.is_some()
            || self.speech.is_some()
        {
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
            observe_only: self.observe_only,
            handle: self.id,
            updates,
            stop: self.stop.clone(),
            ctx: ctx.clone(),
        };
        self.started = Instant::now();
        self.saved = ctx.input(|i| i.viewport().outer_rect);
        self.was_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        self.saved_size = ctx.screen_rect().size();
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
        let name = self.model_name();
        self.entries.insert(
            0,
            Entry {
                started: self.started,
                goal: std::mem::take(&mut self.goal),
                elapsed: self.started.elapsed(),
                model: name,
                nav: self.nav,
                observe_only: self.observe_only,
                status: self.status.clone(),
                log: self.log.clone(),
                error: self.error,
            },
        );
        self.entries.truncate(20);
        self.reset_draft_edit = true;
        // A newly completed task starts a fresh branch of navigation. Evicting
        // the oldest result must not leave a dangling Review(None) page.
        self.forward.clear();
        let limit = self.entries.len();
        self.back.retain_mut(|loc| loc.shift_for_insert(limit));
        if let Some(i) = self.current {
            if i + 1 < limit {
                self.current = Some(i + 1);
            } else {
                self.current = None;
                self.page = Page::Compose;
            }
        }
        // Collapse the log, but preserve the user's choice for the recent task list.
        self.show_steps = false;
        self.error = false;
        self.status.clear();
        self.open_entry(0);
        self.log.clear();
        ctx.send_viewport_cmd(Cmd::WindowLevel(egui::WindowLevel::Normal));
        ctx.send_viewport_cmd(Cmd::MinInnerSize(vec2(790., 600.)));
        ctx.send_viewport_cmd(Cmd::InnerSize(self.saved_size));
        if let Some(r) = self.saved.take() {
            ctx.send_viewport_cmd(Cmd::OuterPosition(r.min))
        }
        if self.was_max {
            ctx.send_viewport_cmd(Cmd::Maximized(true));
        }
        if !self.tray_hidden && !self.exit_requested {
            ctx.send_viewport_cmd(Cmd::Minimized(false));
            ctx.send_viewport_cmd(Cmd::Focus);
        }
    }
    fn cancel_speech(&mut self) {
        // Drop the receiver too: a transcript already queued on a worker must
        // not replace a draft after navigation, cancellation or further typing.
        if self.speech.take().is_some() {
            self.stop.store(true, Ordering::Release);
            self.status.clear();
            self.error = false;
        }
    }
    fn poll(&mut self, ctx: &Context) {
        if self.speech.is_some()
            && ctx.input(|i| {
                i.key_pressed(egui::Key::Escape)
                    || i.viewport().close_requested()
                    || i.viewport().minimized == Some(true)
                    || !i.focused
            })
        {
            self.cancel_speech();
        }
        if let Some(rx) = &self.speech {
            match rx.try_recv() {
                Ok(r) => {
                    self.speech = None;
                    self.error = r.is_err();
                    match r {
                        Ok(s) => {
                            let gap = if self.goal.is_empty()
                                || self.goal.ends_with(char::is_whitespace)
                            {
                                ""
                            } else {
                                " "
                            };
                            let next = format!("{}{gap}{s}", self.goal);
                            if next.chars().count() > 700 {
                                self.error = true;
                                self.status =
                                    "Текст не добавлен: в задаче может быть до 700 символов."
                                        .into();
                            } else {
                                self.goal = next;
                                self.consent = false;
                                self.focus_input = true;
                                self.show_notice("Проверьте распознанный текст");
                            }
                        }
                        Err(e) => self.status = e,
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.speech = None;
                    self.error = true;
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
        self.error = false;
        self.status = crate::voice::progress().into();
        self.speech = Some(rx);
        self.stop = Arc::new(AtomicBool::new(false));
        let flag = self.stop.clone();
        thread::spawn(move || {
            let _ = tx.send(crate::voice::listen(&flag));
        });
    }
}
impl Location {
    fn shift_for_insert(&mut self, limit: usize) -> bool {
        if let Some(index) = &mut self.index {
            *index += 1;
            *index < limit
        } else {
            self.page != Page::Review
        }
    }
}
impl eframe::App for Pilot {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.draw_frame(ctx);
    }
}
impl Pilot {
    fn tray_available(&self) -> bool {
        self.tray.as_ref().is_some_and(|tray| tray.available())
    }

    fn disarm_background(&mut self) {
        self.editing = false;
        self.favorites = None;
        self.cancel_speech();
        self.stop.store(true, Ordering::Release);
        self.permission = false;
        self.consent = false;
        #[cfg(feature = "remote-providers")]
        {
            self.api.disarm();
        }
    }

    /// Navigation from outside the workspace (tray or compositor) must never
    /// carry a pending approval into a different page or a restored window.
    fn dismiss_pending(&mut self, ctx: &Context) {
        self.editing = false;
        self.cancel_speech();
        self.permission = false;
        self.consent = false;
        self.focus_search = false;
        self.focus_input = false;
        self.dismiss_favorites(ctx);
        #[cfg(feature = "remote-providers")]
        {
            self.api.confirm_forget = false;
        }
        ctx.memory_mut(|m| m.close_popup());
    }

    fn reveal(&mut self, ctx: &Context) {
        self.tray_hidden = false;
        ctx.send_viewport_cmd(Cmd::Visible(true));
        ctx.send_viewport_cmd(Cmd::Minimized(false));
        #[cfg(target_os = "linux")]
        ctx.send_viewport_cmd(Cmd::Focus);
    }

    fn tray_lifecycle(&mut self, ctx: &Context) -> bool {
        use crate::tray::{fired, TrayEvent};
        if self.closing {
            return true;
        }
        let flags = self.tray.as_mut().map_or(0, |t| t.poll());
        let close = ctx.input(|i| i.viewport().close_requested());
        let quit = ctx.input(crate::tray::quit_shortcut);
        let minimize = ctx.input(|i| i.viewport().minimized == Some(true));
        let tray_ready = self.tray_available();
        if self.exit_requested
            || quit
            || fired(flags, TrayEvent::Exit)
            || (close && !(tray_ready && self.display_prefs.stay_in_tray))
        {
            self.exit_requested = true;
            self.dismiss_favorites(ctx);
            self.disarm_background();
            #[cfg(feature = "remote-providers")]
            if self.api.busy() {
                if close {
                    ctx.send_viewport_cmd(Cmd::CancelClose);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
                return true;
            }
            self.closing = true;
            ctx.send_viewport_cmd(Cmd::Close);
            return true;
        }
        if close {
            ctx.send_viewport_cmd(Cmd::CancelClose);
            self.dismiss_favorites(ctx);
            self.disarm_background();
            self.tray_hidden = true;
            #[cfg(target_os = "linux")]
            ctx.send_viewport_cmd(Cmd::Visible(false));
            #[cfg(target_os = "windows")]
            ctx.send_viewport_cmd(Cmd::Minimized(true));
            return true;
        }
        if fired(flags, TrayEvent::Stop) || minimize {
            self.dismiss_favorites(ctx);
            self.disarm_background();
        }
        let keys = fired(flags, TrayEvent::OpenKeys);
        let quick = fired(flags, TrayEvent::QuickSession);
        if fired(flags, TrayEvent::Show) || keys || quick || (self.tray_hidden && !tray_ready) {
            self.reveal(ctx);
        }
        #[cfg(target_os = "windows")]
        if self.tray_hidden && ctx.input(|i| i.viewport().minimized == Some(false)) {
            self.tray_hidden = false;
        }
        if self.active.is_none() && (keys || quick) {
            self.dismiss_pending(ctx);
            if keys {
                self.navigate(Page::Settings);
            } else if quick && !fired(flags, TrayEvent::Stop) {
                self.navigate(Page::Compose);
                self.focus_input = true;
            }
        }
        self.tray_hidden
    }

    fn draw_frame(&mut self, ctx: &Context) {
        let invisible = self.tray_lifecycle(ctx);
        self.poll(ctx);
        #[cfg(feature = "remote-providers")]
        self.poll_api(ctx);
        self.motion.sync(ctx, invisible || self.reduced);
        // A pending “clear history” action must not survive an interruption,
        // even when the compositor coalesces focus loss and regain.
        if self.editing
            && ctx.input(|i| {
                !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::WindowFocused(false)))
            })
        {
            self.editing = false;
        }
        if invisible {
            return;
        }
        #[cfg(feature = "remote-providers")]
        let forget_open = self.api.confirm_forget;
        #[cfg(not(feature = "remote-providers"))]
        let forget_open = false;
        if self.active.is_none()
            && !self.permission
            && self.favorites.is_none()
            && !forget_open
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.escape(ctx);
        }
        let live = self.active.is_some();
        if ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || i.viewport().close_requested()
                || (live && i.viewport().minimized == Some(true))
        }) {
            self.stop.store(true, Ordering::Release);
        }
        let margin = 0;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(if live { BG } else { workspace::RAIL })
                    .inner_margin(margin),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                ui.spacing_mut().interact_size.y = 26.;
                if live {
                    self.dock(ui)
                } else {
                    // The compositor applies restore requests asynchronously.
                    // Never render or submit the full composer in the outgoing
                    // small review viewport on the intervening frame.
                    if ui.max_rect().height() < 360. || ui.max_rect().width() < 590. {
                        self.dismiss_pending(ctx);
                        ui.centered_and_justified(|ui| {
                            sub(ui, "Разверните окно, чтобы увидеть результат.");
                        });
                        return;
                    }
                    #[cfg(feature = "remote-providers")]
                    let forget =
                        self.api.confirm_forget && self.page == Page::Settings && self.cloud;
                    #[cfg(not(feature = "remote-providers"))]
                    let forget = false;
                    if self.permission || forget || self.favorites.is_some() {
                        ui.disable();
                    }
                    self.home(ui);
                    if self.favorites.is_some() {
                        self.favorites_dialog(ctx);
                    }
                    if self.permission {
                        self.permission_dialog(ctx);
                    }
                    #[cfg(feature = "remote-providers")]
                    if forget {
                        self.forget_dialog(ctx);
                    }
                }
            });
    }
}
#[cfg(test)]
mod tests;

impl Drop for Pilot {
    fn drop(&mut self) {
        #[cfg(feature = "remote-providers")]
        self.api.cancel_catalog();
        self.stop.store(true, Ordering::Release);
    }
}
