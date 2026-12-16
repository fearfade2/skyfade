//! Review and dispatch for direct, narrowly typed desktop commands.
use super::*;
use crate::desktop_commands::{Command, DesktopApp, Pending};

impl Desk {
    fn desktop_allowed(&self, ctx: &Context) -> bool {
        self.quick_session
            && self.inspector
            && !self.demo
            && !self.tray_hidden
            && !self.settings_open()
            && self.mode == Mode::Act
            && self.review.is_none()
            && self.work.is_none()
            && ctx.input(|i| {
                i.focused && i.viewport().minimized != Some(true) && !i.viewport().close_requested()
            })
    }

    pub(super) fn tick_desktop(&mut self, ctx: &Context) {
        if let Some(pending) = &self.desktop_pending {
            if !self.desktop_allowed(ctx) || !pending.fresh() {
                self.desktop_pending = None;
                self.desktop_target = None;
                self.note("Действие отменено. Подготовьте его заново.", Signal::Warn);
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if self.desktop_apps.is_some() && !self.desktop_allowed(ctx) {
            self.desktop_apps = None;
        }
    }

    pub(super) fn desktop_chooser(&mut self, ctx: &Context) {
        if !self.desktop_allowed(ctx) || self.desktop_pending.is_some() {
            return;
        }
        self.stop_live();
        self.desktop_apps = Some(
            DesktopApp::ALL
                .into_iter()
                .filter(|&app| platform::control_available(app))
                .collect(),
        );
    }

    pub(super) fn prepare_desktop_command(&mut self, ctx: &Context, command: Command) {
        if !self.desktop_allowed(ctx) || self.desktop_pending.is_some() {
            return;
        }
        if let Command::Open(app) = command {
            if !platform::control_available(app) {
                self.note("Поддерживаемое приложение не найдено.", Signal::Warn);
                return;
            }
        }
        if matches!(command, Command::SwitchEditor) && self.target.is_none() {
            self.note("Сначала выберите редактор.", Signal::Warn);
            return;
        }
        let bound = if command == Command::SwitchEditor {
            self.target.clone()
        } else {
            None
        };
        self.forget_frame();
        self.desktop_target = bound;
        self.desktop_pending = Some(Pending::new(command));
        self.note("Сверьте действие. Оно ещё не выполнено.", Signal::Info);
        ctx.request_repaint();
    }

    fn approve_desktop_command(&mut self, ctx: &Context) {
        let focused = self.desktop_allowed(ctx);
        let bound = self.desktop_target.take();
        let Some(command) = self.desktop_pending.take().and_then(|p| p.approve(focused)) else {
            self.note("Нет действующего подтверждения.", Signal::Warn);
            return;
        };
        match command {
            Command::Open(app) => match platform::control_open(app) {
                Ok(()) => self.note(format!("Запуск запрошен: {}.", app.label()), Signal::Info),
                Err(e) => self.note(e, Signal::Warn),
            },
            Command::SwitchEditor => {
                if bound.is_none() || bound.as_ref() != self.target.as_ref() {
                    self.note(
                        "Выбранное окно изменилось. Подготовьте действие заново.",
                        Signal::Warn,
                    );
                    return;
                }
                self.switch_to_editor();
            }
        }
        self.reset_edit();
    }

    pub(super) fn desktop_view(&mut self, ui: &mut Ui, r: Rect, s: Skin) -> bool {
        let width = r.width().min(370.);
        let card = centered(r.center(), width, 230.);
        let p = ui.painter().clone();
        let line = |y, h| area(card.left(), card.top() + y, width, h);
        if let Some(command) = self.desktop_pending.as_ref().map(Pending::command) {
            short(&p, line(0., 32.), command.label(), 17., s.text);
            let detail = match command {
                Command::Open(_) => "Запустится только проверенное системное приложение. Без файлов и командных аргументов.",
                Command::SwitchEditor => "skyfade попросит систему активировать ровно выбранное окно. Ввод не выполняется.",
            };
            prose(&p, line(36., 58.), detail, 13., s.muted);
            if let (Command::SwitchEditor, Some(target)) = (command, self.desktop_target.as_ref()) {
                short(&p, line(93., 30.), &target.title, 13., s.text);
            }
            let allowed = self.desktop_allowed(ui.ctx());
            if s.button(
                ui,
                line(132., 36.),
                "desktop-approve",
                "Подтвердить",
                Tone::Primary,
                allowed,
            )
            .clicked()
            {
                self.approve_desktop_command(ui.ctx());
            } else if s
                .button(
                    ui,
                    line(174., 36.),
                    "desktop-cancel",
                    "Отменить",
                    Tone::Quiet,
                    true,
                )
                .clicked()
            {
                self.desktop_pending = None;
                self.desktop_target = None;
                self.note("Действие отменено.", Signal::Info);
            }
            return true;
        }

        if let Some(apps) = self.desktop_apps.clone() {
            short(&p, line(0., 34.), "Приложения", 18., s.text);
            let label = if apps.is_empty() {
                "Системные приложения из списка не найдены."
            } else {
                "Выберите приложение. Оно не запустится до подтверждения."
            };
            prose(&p, line(36., 48.), label, 13., s.muted);
            let allowed = self.desktop_allowed(ui.ctx());
            for (i, app) in apps.into_iter().enumerate() {
                if s.button(
                    ui,
                    line(89. + i as f32 * 42., 36.),
                    match app {
                        DesktopApp::Files => "control-files",
                        DesktopApp::Calculator => "control-calculator",
                    },
                    app.label(),
                    Tone::Plain,
                    allowed,
                )
                .clicked()
                {
                    self.prepare_desktop_command(ui.ctx(), Command::Open(app));
                    return true;
                }
            }
            if s.button(
                ui,
                line(178., 36.),
                "desktop-back",
                "Назад",
                Tone::Quiet,
                true,
            )
            .clicked()
            {
                self.desktop_apps = None;
            }
            return true;
        }
        false
    }
}
