//! Native control window. No capture, audio, input hooks or polling at startup.
//! Only a user-confirmed immutable proposal can reach platform::execute.
//! Screen/microphone workers can return observations, never actions.
use crate::{
    core::Session,
    planner, platform,
    types::{Action, Frame, Target},
    vision, voice,
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32 as C, Context, CursorIcon, FontId, Id, Key, Layout,
    Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const WINDOW: [f32; 2] = [1110., 720.];
const MIN_SIZE: [f32; 2] = [790., 600.];
const REFOCUS: Duration = Duration::from_secs(4);
const LEASE: Duration = Duration::from_secs(30);
const STALL: Duration = Duration::from_millis(850);
mod appearance;
#[cfg(feature = "browser")]
mod browser;
#[cfg(feature = "browser")]
mod browser_panel;
#[cfg(feature = "remote-providers")]
mod connections;
mod conversation;
mod desktop;
mod dive;
mod session_panel;
#[cfg(test)]
mod tests;
mod widgets;
mod workspace;
use crate::{
    chat::{Chat, Role},
    theme::ThemeBank,
};
use appearance::Appearance;
use widgets::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Signal {
    Info,
    Success,
    Warn,
    Error,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Talk,
    Act,
    See,
}

#[cfg(test)]
pub(crate) fn init_agent_test_fonts(ctx: &Context) {
    fonts(ctx);
}

pub fn launch(demo: bool, agent: bool) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("skyfade")
            .with_decorations(!agent)
            .with_inner_size(if agent { [1200., 760.] } else { WINDOW })
            .with_min_inner_size(MIN_SIZE)
            .with_icon(icon()?),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "skyfade",
        options,
        Box::new(move |cc| {
            fonts(&cc.egui_ctx);
            if agent {
                return Ok(Box::new(crate::agent::Pilot::new(cc)));
            }
            let mut desk = Desk::new(demo);
            if !demo {
                desk.tray = crate::tray::Tray::new(cc).ok();
            }
            Ok(Box::new(desk))
        }),
    )
    .map_err(|e| format!("Не удалось открыть интерфейс: {e}"))
}

fn icon() -> Result<egui::IconData, String> {
    let image = image::load_from_memory_with_format(
        include_bytes!("ui/assets/skyfade.png"),
        image::ImageFormat::Png,
    )
    .map_err(|_| "Не удалось прочитать встроенный значок приложения.")?
    .to_rgba8();
    Ok(egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Page {
    Chat,
    Themes,
    #[cfg(feature = "browser")]
    Browser,
    #[cfg(feature = "remote-providers")]
    Providers,
}

#[derive(Clone, Copy)]
struct Scene {
    page: Page,
    thread: u64,
    mode: Mode,
    demo: bool,
    inspector: bool,
    messages: usize,
}

/// Paint-only emphasis. The composer, action buttons and preview hit geometry
/// are never translated. Reduced motion also clears in-flight transitions.
struct Ease {
    since: Option<f64>,
    phase: f32,
}
impl Default for Ease {
    fn default() -> Self {
        Self {
            since: None,
            phase: 1.,
        }
    }
}
impl Ease {
    fn tick(&mut self, now: f64, duration: f64, start: bool, finish: bool) -> bool {
        if finish {
            *self = Self::default();
            return false;
        }
        if start {
            self.since = Some(now);
        }
        let Some(since) = self.since else {
            return false;
        };
        let t = ((now - since) / duration).clamp(0., 1.) as f32;
        self.phase = 1. - (1. - t).powi(3);
        if t >= 1. {
            self.since = None;
        }
        t < 1.
    }
}

/// Independent, one-shot animations. Adding a chat message cannot dim the
/// editor preview, and switching chats never plays their old messages again.
#[derive(Default)]
struct Motion {
    scene: Option<Scene>,
    page: Ease,
    inspector: Ease,
    message: Ease,
}
impl Motion {
    fn step(&mut self, now: f64, scene: Scene, reduced: bool) -> bool {
        let previous = self.scene.replace(scene);
        let changed = previous.is_none_or(|old| {
            (old.page, old.thread, old.mode, old.demo)
                != (scene.page, scene.thread, scene.mode, scene.demo)
        });
        let opened = scene.inspector && previous.is_none_or(|old| !old.inspector);
        let appended = !changed && previous.is_some_and(|old| scene.messages > old.messages);
        let page = self.page.tick(now, 0.18, changed, reduced);
        let inspector = self
            .inspector
            .tick(now, 0.20, opened, reduced || !scene.inspector);
        let message = self.message.tick(now, 0.24, appended, reduced || changed);
        page || inspector || message
    }
    fn update(&mut self, ctx: &Context, scene: Scene, reduced: bool) {
        if self.step(ctx.input(|i| i.time), scene, reduced) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Job {
    List,
    #[cfg(target_os = "linux")]
    OpenEditor,
    Capture,
    Voice,
    Advice,
    Verify,
    Chat,
    #[cfg(feature = "remote-providers")]
    Models,
}
enum Observation {
    Targets {
        list: Vec<Target>,
        #[cfg(target_os = "linux")]
        editors: Vec<platform::EditorKind>,
    },
    #[cfg(target_os = "linux")]
    EditorOpened,
    Picture(Target, Frame),
    Transcript(String),
    Advice(String),
    Verified(u64, Target),
    Reply(u64, String),
    #[cfg(feature = "remote-providers")]
    Models(Vec<String>),
    #[cfg(feature = "remote-providers")]
    Remote(u64, u64, String),
}
struct Work {
    kind: Job,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<Observation, String>>,
}
impl Drop for Work {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
struct Review {
    id: u64,
    action: Action,
    issued: Instant,
    countdown: Option<Instant>,
    verified: Option<Target>,
    seen: bool,
}
impl Review {
    fn permits_arming(&self, now: Instant, demo: bool) -> bool {
        self.seen
            && self.countdown.is_none()
            && now.saturating_duration_since(self.issued)
                + if demo { Duration::ZERO } else { REFOCUS }
                < LEASE
    }
}
#[derive(Default)]
struct Sandbox {
    text: String,
    last_click: Option<(u32, u32)>,
    light: bool,
}
impl Sandbox {
    fn surface() -> (Target, Frame) {
        let t = Target {
            id: 1,
            pid: 1,
            generation: 1,
            title: "Учебная заметка".into(),
            width: 800,
            height: 500,
        };
        let rgba = vec![0u8; t.width as usize * t.height as usize * 4];
        let f = Frame {
            width: t.width,
            height: t.height,
            rgba,
        };
        (t, f)
    }
    fn apply(&mut self, action: Action) {
        match action {
            Action::Click { x, y } => {
                self.last_click = Some((x, y));
                if (286..514).contains(&x) && (208..292).contains(&y) {
                    self.light = !self.light;
                }
            }
            Action::TypeText(t) => {
                self.text = t;
                self.last_click = None;
            }
        }
    }
}

struct Desk {
    demo: bool,
    sandbox: Sandbox,
    tray: Option<crate::tray::Tray>,
    tray_hidden: bool,
    exit_after_keyring: bool,
    closing: bool,
    was_minimized: bool,
    quick_session: bool,
    desktop_apps: Option<Vec<crate::desktop_commands::DesktopApp>>,
    desktop_pending: Option<crate::desktop_commands::Pending>,
    desktop_target: Option<Target>,
    live_preview: crate::live_preview::LivePreview,
    live_texture: Option<TextureHandle>,
    live_shape: Option<(u32, u32)>,
    live_started: bool,
    live_explanation: Option<&'static str>,
    target: Option<Target>,
    frame: Option<Arc<Frame>>,
    mode: Mode,
    chat: Chat,
    share_context: bool,
    appearance: Appearance,
    #[cfg(feature = "browser")]
    browser: browser::Browser,
    #[cfg(feature = "remote-providers")]
    connections: connections::Profiles,
    motion: Motion,
    inspector: bool,
    collapsed: bool,
    delete_pending: Option<u64>,
    focus_entry: bool,
    texture: Option<TextureHandle>,
    point: Option<(u32, u32)>,
    picker: Option<Vec<Target>>,
    picker_error: Option<String>,
    #[cfg(target_os = "linux")]
    picker_editors: Vec<platform::EditorKind>,
    #[cfg(target_os = "linux")]
    picker_open_hint: Option<String>,
    work: Option<Work>,
    voice_state: Result<String, String>,
    command: String,
    edit_epoch: u64,
    review: Option<Review>,
    session: Session,
    app_navigation: crate::app_catalog::Session,
    message: String,
    severity: Signal,
}
impl Desk {
    fn new(demo: bool) -> Self {
        let themes = if cfg!(test) {
            ThemeBank::default()
        } else {
            ThemeBank::load()
        };
        let mut desk = Self {
            demo,
            sandbox: Sandbox::default(),
            tray: None,
            tray_hidden: false,
            exit_after_keyring: false,
            closing: false,
            was_minimized: false,
            quick_session: false,
            desktop_apps: None,
            desktop_pending: None,
            desktop_target: None,
            live_preview: crate::live_preview::LivePreview::new(),
            live_texture: None,
            live_shape: None,
            live_started: false,
            live_explanation: None,
            target: None,
            frame: None,
            texture: None,
            point: None,
            mode: Mode::Talk,
            chat: Chat::default(),
            share_context: false,
            appearance: Appearance::new(themes),
            #[cfg(feature = "browser")]
            browser: browser::Browser::new(),
            #[cfg(feature = "remote-providers")]
            connections: connections::Profiles::new(),
            motion: Motion::default(),
            inspector: demo,
            collapsed: false,
            delete_pending: None,
            focus_entry: false,
            picker: None,
            picker_error: None,
            #[cfg(target_os = "linux")]
            picker_editors: Vec::new(),
            #[cfg(target_os = "linux")]
            picker_open_hint: None,
            work: None,
            voice_state: voice::status(),
            command: String::new(),
            edit_epoch: 0,
            review: None,
            session: Session::new(),
            app_navigation: crate::app_catalog::Session::new(crate::app_catalog::Host::current()),
            message: String::new(),
            severity: Signal::Info,
        };
        desk.reset(demo);
        desk
    }
    fn note(&mut self, msg: impl Into<String>, color: Signal) {
        self.message = msg.into();
        self.severity = color;
    }
    fn settings_open(&self) -> bool {
        #[cfg(feature = "browser")]
        if self.browser.open {
            return true;
        }
        #[cfg(feature = "remote-providers")]
        if self.connections.open {
            return true;
        }
        self.appearance.editing.is_some()
    }
    fn page(&self) -> Page {
        #[cfg(feature = "browser")]
        if self.browser.open {
            return Page::Browser;
        }
        #[cfg(feature = "remote-providers")]
        if self.connections.open {
            return Page::Providers;
        }
        if self.appearance.editing.is_some() {
            Page::Themes
        } else {
            Page::Chat
        }
    }
    fn close_settings(&mut self) {
        #[cfg(feature = "browser")]
        self.browser.close_panel();
        #[cfg(feature = "remote-providers")]
        self.provider_page(false);
        self.appearance.editing = None;
    }
    #[cfg(feature = "remote-providers")]
    fn show_providers(&mut self) {
        if self.demo || self.work.is_some() || self.review.is_some() {
            return;
        }
        self.stop_live();
        #[cfg(feature = "browser")]
        self.browser.close_panel();
        self.appearance.editing = None;
        self.provider_page(true);
    }

    fn show_themes(&mut self, ctx: &Context) {
        if self.work.is_some() || self.review.is_some() {
            return;
        }
        self.stop_live();
        self.close_settings();
        self.appearance.open(ctx);
    }
    fn remote_destination(&self) -> Option<String> {
        #[cfg(feature = "remote-providers")]
        if !self.demo && self.mode == Mode::Talk {
            if let Some(selected) = self.connections.selected() {
                return Some(selected.host().unwrap_or_else(|_| "Проверьте адрес".into()));
            }
        }
        None
    }
    fn disarm(&mut self) {
        self.desktop_pending = None;
        self.desktop_target = None;
        self.desktop_apps = None;
        if self
            .work
            .as_ref()
            .is_some_and(|job| job.kind == Job::Verify)
        {
            self.work = None;
        }
        self.session.stop();
        self.app_navigation.stop();
        self.review = None;
    }
    fn reset_edit(&mut self) {
        self.command = String::new();
        // Never allow undo on a previous window's text.
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
    }
    fn forget_frame(&mut self) {
        self.stop_live();
        self.disarm();
        #[cfg(target_os = "linux")]
        if !self.demo {
            crate::linux::release_preview();
        }
        self.frame = None;
        self.texture = None;
        self.point = None;
    }
    fn stop(&mut self) {
        self.quick_session = false;
        self.close_settings();
        self.work = None; // drops this job's private receiver; stale replies cannot reach a new job
        self.forget_frame();
        self.target = None;
        self.share_context = false;
        self.delete_pending = None;
        self.focus_entry = false;
        self.picker = None;
        self.picker_error = None;
        #[cfg(target_os = "linux")]
        {
            self.picker_editors.clear();
            self.picker_open_hint = None;
        }
        self.reset_edit();
        self.sandbox = Sandbox::default();
        self.note("Остановлено. Снимок и черновик удалены.", Signal::Info);
    }
    fn reset(&mut self, demo: bool) {
        self.stop();
        self.demo = demo;
        #[cfg(feature = "remote-providers")]
        if self.demo {
            self.connections.local();
        }
        self.inspector = demo;
        self.mode = if demo { Mode::Act } else { Mode::Talk };
        if demo {
            let (t, f) = Sandbox::surface();
            self.target = Some(t);
            self.frame = Some(Arc::new(f));
            self.note(
                "Тренировка. Действия остаются внутри этого окна.",
                Signal::Info,
            );
        } else {
            self.note(
                "Чаты хранятся в памяти до закрытия приложения.",
                Signal::Info,
            );
        }
    }
    fn start<F>(&mut self, ctx: &Context, job: Job, task: F)
    where
        F: FnOnce(&AtomicBool) -> Result<Observation, String> + Send + 'static,
    {
        if self.work.is_some() || (job == Job::Verify) != self.review.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let wake = ctx.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let spawn = thread::Builder::new()
            .name("okno-observation".into())
            .spawn(move || {
                if flag.load(Ordering::Acquire) {
                    return;
                }
                let result = task(&flag);
                if !flag.load(Ordering::Acquire) {
                    let _ = tx.send(result);
                }
                drop(tx);
                wake.request_repaint();
            });
        if spawn.is_err() {
            if job == Job::Verify {
                self.forget_frame();
            }
            self.note(
                "Не удалось запустить операцию. Попробуйте ещё раз.",
                Signal::Error,
            );
            return;
        }
        self.work = Some(Work {
            kind: job,
            cancel,
            rx,
        });
    }
    fn devices(&mut self, ctx: &Context) {
        if self.demo || self.work.is_some() || self.review.is_some() {
            return;
        }
        self.forget_frame();
        self.target = None;
        self.picker = Some(Vec::new());
        self.picker_error = None;
        #[cfg(target_os = "linux")]
        {
            self.picker_editors.clear();
            self.picker_open_hint = None;
        }
        self.note("Ищу окна поддерживаемых приложений…", Signal::Info);
        self.start(ctx, Job::List, |_| {
            let list = platform::list_targets()?;
            Ok(Observation::Targets {
                #[cfg(target_os = "linux")]
                editors: if list.is_empty() {
                    platform::available_editors()
                } else {
                    Vec::new()
                },
                list,
            })
        });
    }
    #[cfg(target_os = "linux")]
    fn open_picker_editor(&mut self, ctx: &Context, editor: platform::EditorKind) {
        if self.demo
            || self.work.is_some()
            || self.review.is_some()
            || !self.picker.as_ref().is_some_and(Vec::is_empty)
            || self.picker_error.is_some()
            || !self.picker_editors.contains(&editor)
        {
            return;
        }
        use crate::app_catalog::{AppId, Request};
        let app = match editor {
            platform::EditorKind::Xed => AppId::Xed,
            platform::EditorKind::KWrite => AppId::KWrite,
        };
        let request = Request::Open(app);
        let authorized = self.app_navigation.propose(request.clone()).and_then(|id| {
            self.app_navigation
                .confirm(id, |_| {
                    if platform::available_editors().contains(&editor) {
                        Ok(request.clone())
                    } else {
                        Err("Редактор больше не доступен.".into())
                    }
                })?
                .dispatch(|accepted| {
                    if accepted == &request {
                        Ok(())
                    } else {
                        Err("Запуск отменён.".into())
                    }
                })
        });
        if let Err(e) = authorized {
            self.picker_open_hint = Some(e.clone());
            self.note(e, Signal::Warn);
            return;
        }
        self.picker_open_hint = None;
        self.start(ctx, Job::OpenEditor, move |flag| {
            if flag.load(Ordering::Acquire) {
                return Err("Запуск отменён.".into());
            }
            platform::launch_editor(editor).map(|()| Observation::EditorOpened)
        });
    }
    fn choose(&mut self, target: Target) {
        self.forget_frame();
        self.picker = None;
        self.target = Some(target);
        self.note(
            "Окно выбрано. Для просмотра нажмите «Сделать снимок».",
            Signal::Success,
        );
    }
    fn switch_to_editor(&mut self) {
        use crate::app_catalog::Request;
        if self.demo
            || self.tray_hidden
            || self.work.is_some()
            || self.review.is_some()
            || !self.inspector
            || self.settings_open()
        {
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        // This is reached from the explicit "Переключиться в редактор" control,
        // never from chat, voice, tray events, or an action's refocus timer.
        let result = (|| {
            let window = platform::app_window(target.id)?;
            if window.target() != &target {
                return Err("Окно изменилось. Выберите его заново.".into());
            }
            let request = Request::Switch(window);
            let id = self.app_navigation.propose(request)?;
            let label = self
                .app_navigation
                .pending()
                .map(|(_, r)| r.label())
                .ok_or("Подтверждение устарело.")?;
            self.app_navigation
                .confirm(id, |r| match r {
                    Request::Switch(window) => {
                        platform::app_window(window.target().id).map(Request::Switch)
                    }
                    Request::Open(_) => Err("Действие не разрешено.".into()),
                })?
                .dispatch(|r| match r {
                    Request::Switch(window) => platform::activate_app_window(window),
                    Request::Open(_) => Err("Действие не разрешено.".into()),
                })?;
            Ok::<_, String>(label)
        })();
        match result {
            Ok(_) => self.note(
                "Запрошено переключение в выбранный редактор. Снимок и ввод не выполнялись.",
                Signal::Info,
            ),
            Err(e) => self.note(e, Signal::Warn),
        }
    }

    fn snapshot(&mut self, ctx: &Context) {
        if self.work.is_some() || self.review.is_some() || self.desktop_pending.is_some() {
            return;
        }
        self.stop_live();
        if self.live_preview.is_draining() {
            self.note(
                "Показ остановлен. Дождитесь окончания кадра и снова нажмите «Снимок».",
                Signal::Info,
            );
            return;
        }
        if self.work.is_some() || self.review.is_some() {
            return;
        }
        self.forget_frame();
        if self.demo {
            self.reset(true);
            return;
        }
        let Some(expected) = self.target.clone() else {
            return;
        };
        self.note("Снимаю выбранное окно…", Signal::Info);
        self.start(ctx, Job::Capture, move |cancel| {
            let fresh = platform::inspect(expected.id)?;
            if fresh != expected || cancel.load(Ordering::Acquire) {
                return Err("Окно изменилось. Выберите его заново.".into());
            }
            let frame = platform::capture(&fresh)?;
            if !frame.valid()
                || (frame.width, frame.height) != (fresh.width, fresh.height)
                || platform::inspect(fresh.id)? != fresh
            {
                return Err("Размер или заголовок окна изменился. Выберите окно заново.".into());
            }
            Ok(Observation::Picture(fresh, frame))
        });
    }
    fn microphone(&mut self, ctx: &Context) {
        if self.demo
            || self.work.is_some()
            || self.review.is_some()
            || self.desktop_pending.is_some()
        {
            return;
        }
        self.voice_state = voice::status();
        if let Err(e) = &self.voice_state {
            self.note(e.clone(), Signal::Warn);
            return;
        }
        self.note(
            "Слушаю до 6 с. Скажите «напиши доброе утро».",
            Signal::Success,
        );
        self.start(ctx, Job::Voice, |flag| {
            voice::listen(flag).map(Observation::Transcript)
        });
    }
    fn ask(&mut self, ctx: &Context) {
        if self.demo || self.mode != Mode::See || self.review.is_some() || self.work.is_some() {
            return;
        }
        let Some(frame) = self.frame.clone() else {
            return;
        };
        let question = self.command.clone();
        let text = if question.trim().is_empty() {
            "Опиши это окно"
        } else {
            question.as_str()
        };
        if let Err(e) = self
            .chat
            .push(Role::User, format!("Вопрос по снимку: {text}"))
        {
            self.note(e, Signal::Warn);
            return;
        }
        self.reset_edit();
        self.note(
            "Жду ответа от локальной модели. Действия отключены.",
            Signal::Info,
        );
        self.start(ctx, Job::Advice, move |flag| {
            vision::ask(&frame, &question, flag).map(Observation::Advice)
        });
    }
    // Local notices and screen-related turns are never added to model context.
    fn record(&mut self, role: Role, text: impl Into<String>) {
        if let Err(e) = self.chat.push(role, text) {
            self.note(e, Signal::Warn);
        }
    }
    fn help(&mut self) -> bool {
        const QUESTION: &str = "Что ты умеешь?";
        let answer = if self.demo {
            "Это тренировочная заметка. Нажмите на кнопку в снимке или введите «введи Привет». Сначала появится проверка. В другие приложения ничего не отправляется."
        } else {
            "В «Чате» можно поговорить с локальной моделью llama.cpp. Для команды выберите окно редактора и сделайте снимок. Укажите точку или напишите «введи Привет». Действие всегда нужно подтвердить. Тренировка работает и без модели."
        };
        if let [.., q, a] = self.chat.active().messages.as_slice() {
            if q.role == Role::User
                && q.text == QUESTION
                && a.role == Role::Assistant
                && a.text == answer
            {
                return true;
            }
        }
        if let Err(e) = self.chat.push(Role::User, QUESTION) {
            self.note(e, Signal::Warn);
            return false;
        }
        if let Err(e) = self.chat.push(Role::Assistant, answer) {
            self.note(e, Signal::Warn);
            return false;
        }
        self.note(
            "Справка из приложения. Без обращения к модели.",
            Signal::Info,
        );
        true
    }
    fn talk(&mut self, ctx: &Context) {
        if self.demo
            || self.mode != Mode::Talk
            || self.review.is_some()
            || self.work.is_some()
            || self.command.trim().is_empty()
        {
            return;
        }
        let text = self.command.clone();
        if matches!(
            text.trim().to_lowercase().as_str(),
            "что ты умеешь?" | "что ты умеешь" | "помощь" | "/help"
        ) {
            if self.help() {
                self.reset_edit();
            }
            return;
        }
        #[cfg(feature = "remote-providers")]
        if self.connections.selected().is_some() {
            self.remote_talk(ctx, text);
            return;
        }
        let history = if self.share_context {
            self.chat.context()
        } else {
            Vec::new()
        };
        let id = self.chat.active().id;
        if let Err(e) = self.chat.push_dialogue(Role::User, text.clone()) {
            self.note(e, Signal::Warn);
            return;
        }
        self.reset_edit();
        self.note("Жду ответа локальной модели.", Signal::Info);
        self.start(ctx, Job::Chat, move |flag| {
            vision::chat(&history, &text, flag).map(|s| Observation::Reply(id, s))
        });
    }
    fn receive(&mut self, ctx: &Context) {
        let Some(worker) = &self.work else {
            return;
        };
        let kind = worker.kind;
        let result = match worker.rx.try_recv() {
            Ok(msg) => msg,
            Err(TryRecvError::Disconnected) => Err("Операция прервана.".into()),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(400));
                return;
            }
        };
        self.work = None;
        match result {
            Err(e) => {
                #[cfg(feature = "remote-providers")]
                if kind == Job::Models {
                    self.connections.error(e);
                    return;
                }
                if kind == Job::List {
                    self.picker_error = Some(e.clone());
                }
                #[cfg(target_os = "linux")]
                if kind == Job::OpenEditor {
                    self.picker_open_hint = Some(e.clone());
                }
                if matches!(kind, Job::Chat | Job::Advice | Job::Verify) {
                    self.record(Role::System, e.clone());
                }
                if matches!(kind, Job::Capture | Job::Verify) {
                    self.forget_frame();
                }
                self.note(e, Signal::Error);
            }
            #[cfg(feature = "remote-providers")]
            Ok(Observation::Models(list)) => {
                if kind == Job::Models && self.connections.open {
                    self.connections.catalog(list);
                }
            }
            #[cfg(feature = "remote-providers")]
            Ok(Observation::Remote(thread, id, text)) => {
                if kind == Job::Chat {
                    self.remote_reply(thread, id, text);
                }
            }
            Ok(Observation::Verified(id, current)) => {
                if let Some(p) = &mut self.review {
                    if !self.demo
                        && kind == Job::Verify
                        && p.id == id
                        && p.countdown.is_some()
                        && self.target.as_ref() == Some(&current)
                    {
                        // Only the UI, after processing all cancellation input, may dispatch.
                        p.verified = Some(current);
                        return;
                    }
                }
                self.forget_frame();
                self.note("Устаревшая проверка отменена.", Signal::Error);
            }
            Ok(Observation::Targets {
                list,
                #[cfg(target_os = "linux")]
                editors,
            }) => {
                self.picker_error = None;
                #[cfg(target_os = "linux")]
                {
                    self.picker_editors = editors;
                }
                if list.is_empty() {
                    self.note(
                        "Нет доступных окон. Откройте поддерживаемый редактор и обновите список.",
                        Signal::Warn,
                    );
                } else {
                    self.note(
                        "Выберите одно окно. Снимок делается отдельно.",
                        Signal::Info,
                    );
                }
                self.picker = Some(list);
            }
            #[cfg(target_os = "linux")]
            Ok(Observation::EditorOpened) => {
                let hint =
                    "Редактор запущен. Когда он откроется, вернитесь сюда и обновите список.";
                self.picker_open_hint = Some(hint.into());
                self.note(hint, Signal::Info);
            }
            Ok(Observation::Picture(t, f)) => {
                if self.target.as_ref() != Some(&t) || !f.valid() {
                    self.forget_frame();
                    self.note("Окно изменилось. Повторите выбор.", Signal::Error);
                    return;
                }
                // Cache one texture only. Large monitors never need a GPU texture
                // larger than the preview; clicks still use the original pixels.
                let side = ctx.input(|i| i.max_texture_side).clamp(1, 2048);
                self.texture = Some(ctx.load_texture(
                    "okno-current",
                    thumbnail(&f, side),
                    egui::TextureOptions::LINEAR,
                ));
                self.frame = Some(Arc::new(f));
                self.note(
                    "Снимок готов. Укажите точку на нём или введите команду.",
                    Signal::Success,
                );
            }
            Ok(Observation::Reply(id, text)) => {
                if !self.demo
                    && kind == Job::Chat
                    && self.mode == Mode::Talk
                    && id == self.chat.active().id
                {
                    match self.chat.push_dialogue(Role::Assistant, text) {
                        Ok(()) => {
                            self.note("Ответ модели. Действия не выполнялись.", Signal::Success)
                        }
                        Err(e) => self.note(e, Signal::Warn),
                    }
                }
            }
            Ok(Observation::Advice(text)) => {
                if self.demo || self.mode != Mode::See || kind != Job::Advice {
                    return;
                }
                self.record(Role::Assistant, text);
                self.note(
                    "Ответ модели — только подсказка. Команды не выполнялись.",
                    Signal::Info,
                );
            }
            Ok(Observation::Transcript(t)) => {
                if t.trim().is_empty() || t.chars().count() > 320 || t.chars().any(char::is_control)
                {
                    self.note(
                        "Не удалось разобрать команду. Попробуйте ещё раз.",
                        Signal::Warn,
                    );
                    return;
                }
                self.disarm();
                self.reset_edit();
                self.command = t;
                self.note(
                    "Проверьте распознанный текст. Действие ещё не подготовлено.",
                    Signal::Success,
                );
            }
        }
    }
    fn plan(&mut self, ctx: &Context) {
        if self.desktop_pending.is_some() {
            return;
        }
        if self.quick_session && !self.demo && self.work.is_none() && self.review.is_none() {
            #[cfg(feature = "browser")]
            if let Some(query) = browser::search_command(&self.command) {
                self.open_browser_panel();
                self.browser.request_search(query);
                self.reset_edit();
                ctx.request_repaint();
                return;
            }
            if let Some(command) = crate::desktop_commands::parse(&self.command) {
                self.prepare_desktop_command(ctx, command);
                return;
            }
        }
        if self.mode != Mode::Act || self.review.is_some() || self.work.is_some() {
            return;
        }
        self.disarm();
        let (Some(t), Some(f)) = (&self.target, &self.frame) else {
            self.note("Сначала нужен снимок выбранного окна.", Signal::Warn);
            return;
        };
        let action = match planner::parse(&self.command, t, self.point) {
            Ok(a) => a,
            Err(e) => {
                self.note(e, Signal::Error);
                return;
            }
        };
        if let Action::TypeText(txt) = &action {
            if !ctx.fonts(|font| font.has_glyphs(&FontId::monospace(15.), txt)) {
                self.note(
                    "Часть текста нельзя показать этим шрифтом. Проверьте символы.",
                    Signal::Error,
                );
                return;
            }
        }
        let id = match self.session.propose(t, f, action.clone()) {
            Ok(id) => id,
            Err(e) => {
                self.note(e, Signal::Error);
                return;
            }
        };
        let prefix = if self.demo {
            "Тренировка"
        } else {
            "Команда"
        };
        if let Err(e) = self
            .chat
            .push(Role::User, format!("{prefix}: {}", self.command))
        {
            self.disarm();
            self.note(e, Signal::Warn);
            return;
        }
        self.review = Some(Review {
            id,
            action,
            issued: Instant::now(),
            countdown: None,
            verified: None,
            seen: false,
        });
        self.note(
            "Пока ничего не выполнено. Сверьте окно и действие.",
            Signal::Info,
        );
    }
    fn approve(&mut self, now: Instant) {
        let Some(p) = self.review.as_mut() else {
            return;
        };
        if !p.permits_arming(now, self.demo) {
            return;
        }
        p.countdown = Some(now);
        if self.demo {
            self.dispatch(now);
        } else {
            self.note(
                "Переключитесь в выбранное окно. Если оно не активно, действие отменится.",
                Signal::Warn,
            );
        }
    }
    fn verify(&mut self, ctx: &Context) {
        let (Some(p), Some(expected), Some(approved)) =
            (&self.review, self.target.clone(), self.frame.clone())
        else {
            self.forget_frame();
            self.note(
                "Не хватает данных для проверки. Сделайте новый снимок.",
                Signal::Error,
            );
            return;
        };
        if self.demo || p.countdown.is_none() || self.work.is_some() {
            return;
        }
        let id = p.id;
        let click = match &p.action {
            Action::Click { x, y } => Some((*x, *y)),
            Action::TypeText(_) => None,
        };
        self.start(ctx, Job::Verify, move |cancel| {
            let current = platform::inspect(expected.id)?;
            if current != expected || cancel.load(Ordering::Acquire) {
                return Err("Окно изменилось. Повторите выбор.".into());
            }
            if let Some((x, y)) = click {
                let fresh = platform::capture(&current)?;
                crate::core::check_click_fresh(&approved, &fresh, x, y)?;
            }
            Ok(Observation::Verified(id, current))
        });
    }
    fn tick(&mut self, ctx: &Context, now: Instant) {
        let Some(p) = &self.review else {
            return;
        };
        if now.saturating_duration_since(p.issued) >= LEASE
            || (p.countdown.is_none()
                && !self.demo
                && now.saturating_duration_since(p.issued) >= LEASE - REFOCUS)
        {
            ctx.request_repaint();
            if p.countdown.is_some() {
                self.forget_frame();
            } else {
                self.disarm();
            }
            self.note(
                "Время проверки истекло. Подготовьте действие заново.",
                Signal::Warn,
            );
        } else if let Some(start) = p.countdown {
            let elapsed = now.saturating_duration_since(start);
            if elapsed > REFOCUS + STALL {
                self.forget_frame();
                self.note(
                    "Проверка заняла слишком долго. Сделайте новый снимок.",
                    Signal::Error,
                );
                ctx.request_repaint();
            } else if elapsed >= REFOCUS {
                if p.verified.is_some() {
                    self.dispatch(now);
                    ctx.request_repaint();
                } else {
                    if self.work.is_none() {
                        self.verify(ctx);
                    }
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
    fn dispatch(&mut self, now: Instant) {
        let Some(p) = self.review.take() else {
            return;
        };
        let Some(start) = p.countdown else {
            self.disarm();
            return;
        };
        let delay = now.saturating_duration_since(start);
        if !self.demo && !(REFOCUS..=REFOCUS + STALL).contains(&delay) {
            self.disarm();
            self.note(
                "Действие отменено из-за задержки. Повторите проверку.",
                Signal::Error,
            );
            return;
        }
        let result = (|| -> Result<(), String> {
            let selected = self.target.as_ref().ok_or("Сначала выберите окно.")?;
            let current = if self.demo {
                selected.clone()
            } else {
                p.verified.ok_or("Нет свежей проверки окна.")?
            };
            if &current != selected || self.work.is_some() {
                return Err("Окно изменилось. Повторите выбор.".into());
            }
            let validated = self.session.confirm(p.id, &current)?;
            if validated != p.action {
                return Err("Команда изменилась.".into());
            }
            if self.demo {
                self.sandbox.apply(validated);
                Ok(())
            } else if start.elapsed() > REFOCUS + STALL {
                Err("Проверка заняла слишком долго. Действие отменено.".into())
            } else {
                platform::execute(&current, &validated)
            }
        })();
        self.disarm();
        if !self.demo {
            self.forget_frame();
            // The action may have changed a title, selection or editor content.
            self.target = None;
        }
        self.point = None;
        match result {
            Err(e) => {
                self.record(Role::System, e.clone());
                self.note(e, Signal::Error);
            }
            Ok(()) => {
                self.record(Role::Assistant,if self.demo{"Готово в тренировке. Другие приложения не затронуты."}else{"Команда отправлена в выбранное окно. Для следующего шага нужен новый снимок."});
                self.reset_edit();
                self.note(
                    if self.demo {
                        "Готово в тренировке. Другие приложения не затронуты."
                    } else {
                        "Действие отправлено. Для следующего шага выберите окно заново."
                    },
                    Signal::Success,
                );
            }
        }
    }
}

fn thumbnail(f: &Frame, limit: usize) -> egui::ColorImage {
    let (w, h) = (f.width as usize, f.height as usize);
    let extent = w.max(h);
    if extent <= limit {
        return egui::ColorImage::from_rgba_unmultiplied([w, h], &f.rgba);
    }
    let (sw, sh) = ((w * limit / extent).max(1), (h * limit / extent).max(1));
    let mut img = egui::ColorImage::new([sw, sh], C::BLACK);
    for y in 0..sh {
        let sy = (y * h + h / 2) / sh;
        for x in 0..sw {
            let i = (sy * w + ((x * w + w / 2) / sw)) * 4;
            img.pixels[y * sw + x] = C::from_rgb(f.rgba[i], f.rgba[i + 1], f.rgba[i + 2]);
        }
    }
    img
}

fn native_point(r: Rect, at: Pos2, t: &Target) -> Option<(u32, u32)> {
    if !r.is_positive()
        || !r.contains(at)
        || t.width == 0
        || t.height == 0
        || !at.x.is_finite()
        || !at.y.is_finite()
    {
        return None;
    }
    let x = ((at.x - r.left()) * t.width as f32 / r.width()).floor() as u32;
    let y = ((at.y - r.top()) * t.height as f32 / r.height()).floor() as u32;
    Some((x.min(t.width - 1), y.min(t.height - 1)))
}

fn canvas_point(r: Rect, x: u32, y: u32, t: &Target) -> Pos2 {
    r.min
        + vec2(
            (x as f32 + 0.5) * r.width() / t.width as f32,
            (y as f32 + 0.5) * r.height() / t.height as f32,
        )
}

impl eframe::App for Desk {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

#[derive(Clone, Copy)]
struct LayoutRects {
    rail: Rect,
    header: Rect,
    main: Rect,
    preview: Option<Rect>,
}
impl LayoutRects {
    fn new(r: Rect, collapsed: bool, preview: bool) -> Self {
        let rail_w = if collapsed || (preview && r.width() < 1280.) || r.width() < 870. {
            58.
        } else {
            (r.width() * 0.205).clamp(209., 260.)
        };
        let rail = area(r.left(), r.top(), rail_w, r.height());
        let header = area(rail.right(), r.top(), r.width() - rail.width(), 62.);
        let mid = area(
            header.left(),
            header.bottom(),
            header.width(),
            r.height() - header.height(),
        );
        if !preview {
            return Self {
                rail,
                header,
                main: mid,
                preview: None,
            };
        }
        let w = (mid.width() * 0.49).clamp(344., 770.);
        Self {
            rail,
            header,
            main: area(mid.left(), mid.top(), mid.width() - w, mid.height()),
            preview: Some(area(mid.right() - w, mid.top(), w, mid.height())),
        }
    }
}
impl Desk {
    fn tray_available(&self) -> bool {
        !self.demo && self.tray.as_ref().is_some_and(|tray| tray.available())
    }

    fn show_from_tray(&mut self, ctx: &Context) {
        self.tray_hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        #[cfg(target_os = "linux")]
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_in_tray(&mut self, ctx: &Context) {
        if self.tray_available() {
            self.stop();
            self.tray_hidden = true;
            #[cfg(target_os = "linux")]
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            // eframe 0.31.1 may sleep or spin with a fully hidden Win32
            // window. Keep a normal minimized taskbar button as fallback.
            #[cfg(target_os = "windows")]
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    /// Returns true while no visible controls should run in this frame.
    fn process_lifecycle(&mut self, ctx: &Context) -> bool {
        use crate::tray::{fired, TrayEvent};
        use egui::ViewportCommand as V;
        if self.closing {
            return true;
        }
        let flags = self.tray.as_mut().map_or(0, |tray| tray.poll());
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if minimized && !self.was_minimized && !self.tray_hidden {
            self.stop();
        }
        self.was_minimized = minimized;
        let close = ctx.input(|i| i.viewport().close_requested());
        let quit = ctx.input(crate::tray::quit_shortcut);
        let wants_exit = self.exit_after_keyring || quit || fired(flags, TrayEvent::Exit);
        if wants_exit || (close && !self.tray_available()) {
            self.stop();
            #[cfg(feature = "remote-providers")]
            if self.connections.credentials_pending() {
                if close {
                    ctx.send_viewport_cmd(V::CancelClose);
                }
                self.exit_after_keyring = true;
                ctx.request_repaint_after(Duration::from_millis(150));
                return true;
            }
            self.closing = true;
            self.live_preview.shutdown();
            ctx.send_viewport_cmd(V::Close);
            return true;
        }
        if close {
            ctx.send_viewport_cmd(V::CancelClose);
            self.hide_in_tray(ctx);
            return true;
        }
        if fired(flags, TrayEvent::Stop) {
            self.stop();
        }
        let keys = fired(flags, TrayEvent::OpenKeys);
        let quick = fired(flags, TrayEvent::QuickSession);
        if fired(flags, TrayEvent::Show)
            || keys
            || quick
            || (self.tray_hidden && !self.tray_available())
        {
            self.show_from_tray(ctx);
        }
        #[cfg(target_os = "windows")]
        if self.tray_hidden && ctx.input(|i| i.viewport().minimized == Some(false)) {
            // The Windows taskbar is also an intentional way to restore us.
            self.tray_hidden = false;
        }
        #[cfg(feature = "remote-providers")]
        if keys && self.work.is_none() && self.review.is_none() {
            self.show_providers();
        }
        if quick && !keys && !fired(flags, TrayEvent::Stop) {
            self.open_quick_session(ctx);
        }
        self.tray_hidden
    }

    fn draw(&mut self, ctx: &Context) {
        #[cfg(feature = "browser")]
        self.browser.poll(ctx);
        #[cfg(feature = "remote-providers")]
        self.poll_credentials(ctx);
        if self.process_lifecycle(ctx) {
            return;
        }
        self.tick_desktop(ctx);
        self.hide_live_if_context_lost(ctx);
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        if esc {
            if self.settings_open() {
                self.close_settings();
            } else {
                self.stop();
            }
        } else {
            self.receive(ctx);
        }
        let s = self.appearance.apply(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(s.bg))
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let size = ui.available_size().max(vec2(MIN_SIZE[0], MIN_SIZE[1]));
                        let (_, r) = ui.allocate_space(size);
                        let is_edit = self.settings_open();
                        let layout =
                            LayoutRects::new(r, self.collapsed, self.inspector && !is_edit);
                        self.sidebar(ui, layout.rail, s);
                        self.header(ui, layout.header, s);
                        // Navigation can change the panel during this pass.
                        // Draw its new contents immediately rather than flashing a blank frame.
                        let page = self.page();
                        let layout = LayoutRects::new(
                            r,
                            self.collapsed,
                            self.inspector && page == Page::Chat,
                        );
                        self.motion.update(
                            ctx,
                            Scene {
                                page,
                                thread: self.chat.active().id,
                                demo: self.demo,
                                mode: self.mode,
                                inspector: layout.preview.is_some(),
                                messages: self.chat.active().messages.len(),
                            },
                            self.appearance.reduced(),
                        );
                        match page {
                            #[cfg(feature = "browser")]
                            Page::Browser => {
                                let mut view = child(ui, layout.main, "browser-page");
                                view.set_opacity(0.83 + 0.17 * self.motion.page.phase);
                                self.browser.ui(&mut view, layout.main, s);
                            }
                            #[cfg(feature = "remote-providers")]
                            Page::Providers => {
                                let mut view = child(ui, layout.main, "provider-page");
                                view.set_opacity(0.83 + 0.17 * self.motion.page.phase);
                                self.providers_ui(&mut view, layout.main, s);
                            }
                            Page::Themes => {
                                let mut view = child(ui, layout.main, "theme-page");
                                view.set_opacity(0.83 + 0.17 * self.motion.page.phase);
                                self.themes(&mut view, layout.main, s);
                            }
                            Page::Chat => {
                                if let Some(preview) = layout.preview {
                                    let mut view = child(ui, preview, "inspector");
                                    if self.review.is_none() {
                                        view.set_opacity(0.84 + 0.16 * self.motion.inspector.phase);
                                    }
                                    self.workspace(&mut view, preview, s);
                                }
                                self.conversation(ui, layout.main, s);
                            }
                        }
                        // Handle all queued stop/cancel gestures before the final clock test.
                        self.tick(ctx, Instant::now());
                        // Observe final navigation and visibility after all controls.
                        self.tick_live(ctx);
                    });
            });
        if ctx.input(|i| {
            i.pointer.any_released() || i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)
        }) {
            ctx.request_repaint();
        }
    }
    fn switch_thread(&mut self, id: Option<u64>) {
        match id {
            Some(id) => {
                self.chat.select(id);
            }
            None => {
                if let Err(e) = self.chat.new_thread() {
                    self.disarm();
                    self.note(e, Signal::Warn);
                    return;
                }
            }
        }
        self.appearance.editing = None;
        self.reset(self.demo);
        self.focus_entry = true;
    }
    fn switch_mode(&mut self, mode: Mode) {
        if self.review.is_some() || self.work.is_some() || self.demo {
            return;
        }
        if mode != Mode::Act {
            self.quick_session = false;
            self.stop_live();
        }
        if self.mode != mode {
            self.reset_edit();
            self.point = None;
            self.mode = mode;
            self.share_context = false;
        }
        self.inspector = mode != Mode::Talk;
        self.focus_entry = true;
        self.note(
            match mode {
                Mode::Talk => "Только текст. Без снимков и действий.",
                Mode::Act => "Действие выполняется только после проверки и подтверждения.",
                Mode::See => "Модель получит снимок только по кнопке. Ответ не выполнит действие.",
            },
            Signal::Info,
        );
    }
    fn sidebar(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let compact = r.width() < 100.;
        let p = ui.painter().clone();
        p.rect_filled(r, 0, s.nav);
        p.vline(
            r.right() - 0.5,
            r.y_range(),
            Stroke::new(1.0_f32, mix(s.nav, s.text, 0.09)),
        );
        let b = r.shrink2(vec2(if compact { 9. } else { 12. }, 12.));
        let c = b.left_top() + vec2(20., 18.);
        let editing = self.settings_open();
        let frozen = self.work.is_some() || self.review.is_some();
        if !compact {
            aperture(&p, c, 26., s.key);
            p.text(
                c + vec2(24., 0.),
                Align2::LEFT_CENTER,
                "skyfade",
                bold(16.),
                s.text,
            );
        }
        let toggle = centered(b.right_top() + vec2(-20., 18.), 36., 36.);
        if s.icon_button(ui, toggle, "sidebar", Symbol::Panel, "Боковая панель", true)
            .clicked()
        {
            self.collapsed = !self.collapsed;
            if compact && self.inspector && !self.demo && !frozen {
                self.inspector = false;
                self.collapsed = false;
            }
        }
        let row = |ui: &mut Ui, y: f32, symbol: Symbol, name: &str, active: bool, enabled: bool| {
            let rect = area(b.left(), y, b.width(), 38.);
            let hit = touch(ui, rect, name, name, enabled);
            let hover = tween(ui, &hit, hit.hovered() && enabled);
            if active || hover > 0. {
                p.rect_filled(
                    rect,
                    7,
                    if active {
                        s.tint
                    } else {
                        mix(s.nav, s.hover, hover)
                    },
                );
            }
            let fg = if active || enabled { s.text } else { s.faint };
            symbol.draw(&p, rect.left_center() + vec2(20., 0.), 18., fg);
            if active {
                p.rect_filled(
                    area(rect.left() + 1., rect.center().y - 7., 2., 14.),
                    1,
                    s.key,
                );
            }
            if !compact {
                label(&p, rect.left_center() + vec2(40., 0.), name, 14., fg);
            }
            s.ring(ui, rect, &hit);
            if compact {
                hit.on_hover_text(name).clicked()
            } else {
                hit.clicked()
            }
        };
        let y = r.top() + 66.;
        if row(ui, y, Symbol::New, "Новый чат", false, !editing) {
            self.switch_thread(None);
        }
        let view = if self.demo {
            "Заметка"
        } else {
            "Окно редактора"
        };
        if row(
            ui,
            y + 41.,
            Symbol::Screen,
            view,
            self.inspector && !editing,
            !editing && !frozen,
        ) {
            if self.demo {
                self.inspector = true;
            } else if self.inspector {
                self.stop_live();
                self.inspector = false;
            } else {
                self.switch_mode(Mode::Act);
            }
        }
        let training = if self.demo {
            "Выйти из демо"
        } else {
            "Тренировка"
        };
        if row(
            ui,
            y + 82.,
            Symbol::Demo,
            training,
            self.demo && !editing,
            !editing && !frozen,
        ) {
            self.reset(!self.demo);
        }
        if !compact {
            let recent = y + 156.;
            label(
                &p,
                pos2(b.left() + 11., recent - 22.),
                "Недавние",
                13.,
                s.faint,
            );
            if self.chat.threads().iter().all(|t| t.messages.is_empty()) {
                label(
                    &p,
                    pos2(b.left() + 11., recent + 11.),
                    "Нет чатов",
                    13.,
                    s.faint,
                );
            } else {
                let mut selected = None;
                let mut remove = None;
                let mut u = child(
                    ui,
                    area(
                        b.left(),
                        recent,
                        b.width(),
                        b.bottom()
                            - recent
                            - if cfg!(feature = "browser") {
                                258.
                            } else {
                                217.
                            },
                    ),
                    "recent",
                );
                egui::ScrollArea::vertical()
                    .id_salt("threads")
                    .auto_shrink([false, false])
                    .show(&mut u, |ui| {
                        for t in self
                            .chat
                            .threads()
                            .iter()
                            .filter(|t| !t.messages.is_empty())
                        {
                            let (_, row) = ui.allocate_space(vec2(ui.available_width() - 2., 35.));
                            let current = t.id == self.chat.active().id && !editing;
                            let delete = self.delete_pending == Some(t.id);
                            let cp = ui.painter().clone();
                            let enabled = !editing && self.review.is_none();
                            let hit = touch(
                                ui,
                                area(row.left(), row.top(), row.width() - 33., row.height()),
                                ("thread", t.id),
                                &t.title,
                                enabled,
                            );
                            let hover = tween(ui, &hit, hit.hovered() && enabled);
                            if current || hover > 0. {
                                cp.rect_filled(
                                    row,
                                    7,
                                    if current {
                                        s.hover
                                    } else {
                                        mix(s.nav, s.hover, hover)
                                    },
                                );
                            }
                            if current {
                                cp.rect_filled(
                                    area(row.left() + 1., row.center().y - 6., 2., 12.),
                                    1,
                                    s.key,
                                );
                            }
                            short(
                                &cp,
                                area(row.left() + 11., row.top(), row.width() - 44., row.height()),
                                &t.title,
                                13.5,
                                if current { s.text } else { s.muted },
                            );
                            if hit.clicked() {
                                selected = Some(t.id);
                            }
                            s.ring(ui, row, &hit);
                            hit.on_hover_text(&t.title);
                            let target = centered(row.right_center() - vec2(17., 0.), 29., 30.);
                            let clear = touch(ui, target, ("erase", t.id), "Удалить чат", enabled);
                            if clear.hovered() || clear.has_focus() || current || delete {
                                let glyph = if delete { Symbol::Tick } else { Symbol::Clear };
                                glyph.draw(
                                    &cp,
                                    target.center(),
                                    15.,
                                    if delete { s.alert } else { s.faint },
                                );
                            }
                            if clear
                                .on_hover_text(if delete {
                                    "Подтвердить удаление"
                                } else {
                                    "Удалить чат"
                                })
                                .clicked()
                            {
                                remove = Some(t.id);
                            }
                        }
                    });
                if let Some(id) = selected {
                    self.switch_thread(Some(id));
                }
                if let Some(id) = remove {
                    if self.delete_pending == Some(id) {
                        self.reset(self.demo);
                        self.chat.remove(id);
                        self.note("Чат удалён из памяти.", Signal::Info);
                    } else {
                        self.delete_pending = Some(id);
                        self.note("Нажмите галочку ещё раз, чтобы удалить чат.", Signal::Warn);
                    }
                }
            }
        }
        #[cfg(feature = "browser")]
        if !self.demo
            && row(
                ui,
                b.bottom() - 205.,
                Symbol::Eye,
                "Браузер",
                self.browser.open,
                !frozen,
            )
        {
            if self.browser.open {
                self.browser.close_panel();
            } else {
                self.open_browser_panel();
            }
        }
        if !self.demo
            && row(
                ui,
                b.bottom() - 164.,
                Symbol::Action,
                "Быстрая сессия",
                self.quick_session && !editing,
                !frozen,
            )
        {
            if self.quick_session && !editing {
                self.stop();
            } else {
                self.open_quick_session(ui.ctx());
            }
        }
        #[cfg(feature = "remote-providers")]
        if !self.demo
            && row(
                ui,
                b.bottom() - 123.,
                Symbol::Providers,
                "Провайдеры",
                self.connections.open,
                !frozen,
            )
        {
            if self.connections.open {
                self.provider_page(false);
            } else {
                self.show_providers();
            }
        }
        if row(
            ui,
            b.bottom() - 82.,
            Symbol::Help,
            "Что я умею",
            false,
            !frozen,
        ) {
            self.close_settings();
            self.help();
        }
        if row(
            ui,
            b.bottom() - 41.,
            Symbol::Theme,
            "Оформление",
            self.appearance.editing.is_some(),
            !frozen,
        ) {
            if self.appearance.editing.is_some() {
                self.appearance.editing = None;
            } else {
                self.show_themes(ui.ctx());
            }
        }
    }
    fn header(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let p = ui.painter().clone();
        let center = r.center().y;
        p.hline(
            r.x_range(),
            r.bottom() - 0.5,
            Stroke::new(1.0_f32, mix(s.bg, s.text, 0.09)),
        );
        if self.settings_open() {
            if s.icon_button(
                ui,
                centered(pos2(r.left() + 34., center), 35., 35.),
                "back",
                Symbol::Back,
                "Вернуться, не сохраняя изменения",
                true,
            )
            .clicked()
            {
                self.close_settings();
            }
            label(
                &p,
                pos2(r.left() + 65., center),
                "Назад к чату",
                14.,
                s.muted,
            );
            return;
        }
        let title = if self.demo {
            "Тренировка"
        } else if self.chat.active().messages.is_empty() {
            "Новый чат"
        } else {
            self.chat.active().title.as_str()
        };
        short(
            &p,
            area(r.left() + 24., r.top(), r.width() - 343., r.height()),
            title,
            14.,
            s.text,
        );
        let busy = self.work.is_some() || self.review.is_some();
        if self.tray_available()
            && s.icon_button(
                ui,
                centered(pos2(r.right() - 311., center), 33., 33.),
                "hide-in-tray",
                Symbol::Down,
                "Свернуть в трей",
                true,
            )
            .clicked()
        {
            self.hide_in_tray(ui.ctx());
            return;
        }
        if (self.target.is_some() || self.mode != Mode::Talk) && !self.inspector {
            let at = pos2(r.right() - 211., center);
            if s.button(
                ui,
                centered(at, 134., 33.),
                "expand-context",
                "Показать окно",
                Tone::Plain,
                !busy,
            )
            .clicked()
            {
                self.inspector = true;
            }
        } else {
            #[cfg(feature = "remote-providers")]
            let selectable = !self.demo && self.mode == Mode::Talk;
            #[cfg(not(feature = "remote-providers"))]
            let selectable = false;
            #[cfg(feature = "remote-providers")]
            if selectable {
                self.provider_chip(ui, area(r.right() - 284., center - 17., 161., 34.), s);
            }
            if !selectable {
                Symbol::Lock.draw(&p, pos2(r.right() - 220., center), 15., s.faint);
                label(&p, pos2(r.right() - 207., center), "Локально", 13., s.faint);
            }
        }
        let stop = area(r.right() - 116., center - 17., 97., 34.);
        let hit = touch(ui, stop, "stop", "Стоп • Esc", true);
        let hover = tween(ui, &hit, hit.hovered());
        let fg = if busy {
            s.alert
        } else {
            mix(s.muted, s.alert, hover)
        };
        if busy || hover > 0. {
            p.rect_filled(
                stop,
                7,
                mix(s.bg, s.alert, if busy { 0.12 } else { 0.12 * hover }),
            );
        }
        Symbol::Stop.draw(&p, stop.left_center() + vec2(13., 0.), 15., fg);
        label(&p, stop.left_center() + vec2(25., 0.), "Стоп", 13., fg);
        p.text(
            stop.right_center() - vec2(7., 0.),
            Align2::RIGHT_CENTER,
            "Esc",
            FontId::proportional(11.),
            fg,
        );
        s.ring(ui, stop, &hit);
        if hit.clicked()
            || (hit.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()))
        {
            self.stop();
        }
        hit.on_hover_text("Отменить действие, убрать черновик и снимок. Esc работает в этом окне.");
    }
}
