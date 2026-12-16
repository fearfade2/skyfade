//! Visible, local quick session. Live frames use their own texture and never
//! enter the review, provider, chat, clipboard, or action-witness paths.
use super::*;

impl Desk {
    pub(super) fn open_quick_session(&mut self, ctx: &Context) {
        if self.demo || self.work.is_some() || self.review.is_some() {
            return;
        }
        self.close_settings();
        self.switch_mode(Mode::Act);
        self.quick_session = true;
        self.inspector = true;
        ctx.request_repaint();
        // Opening a session never requests capture or a microphone.
        self.note(
            "Быстрая сессия. Можно печатать или записать команду по кнопке.",
            Signal::Info,
        );
    }

    fn live_allowed(&self, ctx: &Context) -> bool {
        self.quick_session
            && self.inspector
            && !self.demo
            && !self.tray_hidden
            && !self.settings_open()
            && self.mode == Mode::Act
            && self.review.is_none()
            && self.desktop_pending.is_none()
            && self.desktop_apps.is_none()
            && self
                .work
                .as_ref()
                .is_none_or(|work| work.kind == Job::Voice)
            && ctx.input(|i| {
                i.focused && i.viewport().minimized != Some(true) && !i.viewport().close_requested()
            })
    }

    pub(super) fn start_live(&mut self, ctx: &Context) {
        if self.work.is_some() || !self.live_allowed(ctx) {
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        // Any previously approved frame is deliberately dropped; thereafter
        // live frames remain strictly visual until a separate action snapshot.
        self.forget_frame();
        let allowed = self.live_allowed(ctx);
        match self.live_preview.start(&target, allowed) {
            Ok(()) => {
                self.live_explanation = None;
                self.live_started = true;
                ctx.request_repaint();
            }
            Err(error) => {
                let msg = "Не удалось начать. Проверьте выбранное окно.";
                self.live_explanation = Some(msg);
                self.note(error, Signal::Warn);
            }
        }
    }

    pub(super) fn stop_live(&mut self) {
        self.live_preview.stop();
        self.live_texture = None;
        self.live_shape = None;
        self.live_started = false;
        self.live_explanation = None;
    }

    pub(super) fn tick_live(&mut self, ctx: &Context) {
        let focused = self.live_allowed(ctx);
        let repaint = ctx.clone();
        let event = self.live_preview.tick(
            self.target.as_ref(),
            focused,
            platform::capture_live,
            move || repaint.request_repaint(),
        );
        if let Some(reason) = event.stopped {
            self.live_texture = None;
            self.live_shape = None;
            self.live_started = false;
            self.live_explanation = Some(reason.label());
            ctx.request_repaint();
        }
        if let Some(frame) = event.frame {
            let shape = frame.dimensions();
            let data = egui::ColorImage::from_rgba_unmultiplied(
                [shape.0 as usize, shape.1 as usize],
                frame.rgba(),
            );
            if let Some(texture) = self.live_texture.as_mut() {
                texture.set(data, egui::TextureOptions::LINEAR);
            } else {
                self.live_texture = Some(ctx.load_texture(
                    "skyfade-preview-only",
                    data,
                    egui::TextureOptions::LINEAR,
                ));
            }
            self.live_shape = Some(shape);
            self.live_started = false;
            ctx.request_repaint();
        }
        if let Some(delay) = event.wake_after {
            ctx.request_repaint_after(delay);
        }
    }

    pub(super) fn hide_live_if_context_lost(&mut self, ctx: &Context) {
        if self.live_preview.is_active() && !self.live_allowed(ctx) {
            self.stop_live();
            self.live_explanation =
                Some("Показ остановлен. Включите его снова, когда будете готовы.");
        }
    }

    pub(super) fn quick_controls(&mut self, ui: &mut Ui, region: Rect, s: Skin) {
        use super::session_panel::{
            session_panel, PreviewPhase, SessionIntent, SessionView, VoicePhase,
        };
        let voice = if self.work.as_ref().is_some_and(|job| job.kind == Job::Voice) {
            if voice::progress() == "Распознаю…" {
                VoicePhase::Transcribing
            } else {
                VoicePhase::Recording
            }
        } else if self.voice_state.is_ok() {
            VoicePhase::Ready
        } else {
            VoicePhase::Unavailable
        };
        let phase = if self.live_texture.is_some() {
            PreviewPhase::Live
        } else if self.live_started {
            PreviewPhase::Starting
        } else if self
            .target
            .as_ref()
            .is_some_and(|t| crate::live_preview::check_source(t).is_err())
        {
            PreviewPhase::Unavailable
        } else if self.live_explanation.is_some() {
            PreviewPhase::Paused
        } else {
            PreviewPhase::Idle
        };
        let view = SessionView {
            target_title: self.target.as_ref().map(|t| t.title.as_str()),
            preview: phase,
            voice,
            manual_snapshot: self.frame.is_some(),
            action_under_review: self.review.is_some() || self.desktop_pending.is_some(),
            busy: self.work.is_some(),
            capture_allowed: self.target.is_some() && self.desktop_pending.is_none(),
            app_control_available: true,
        };
        match session_panel(ui, region, s, view) {
            Some(SessionIntent::OpenAppChooser) => self.desktop_chooser(ui.ctx()),
            Some(SessionIntent::ChooseTarget) => self.devices(ui.ctx()),
            Some(SessionIntent::StartPreview) => self.start_live(ui.ctx()),
            Some(SessionIntent::StopSession) => self.stop(),
            Some(SessionIntent::RecordVoice) => self.microphone(ui.ctx()),
            Some(SessionIntent::CancelVoice) => {
                if self
                    .work
                    .as_ref()
                    .is_some_and(|work| work.kind == Job::Voice)
                {
                    self.work = None;
                    self.note("Запись отменена. Действие не подготовлено.", Signal::Info);
                }
            }
            Some(SessionIntent::CaptureActionSnapshot) => self.snapshot(ui.ctx()),
            None => (),
        }
    }

    pub(super) fn live_canvas(&self, ui: &mut Ui, r: Rect, s: Skin) {
        if let (Some(t), Some((w, h))) = (&self.live_texture, self.live_shape) {
            let size = vec2(w as f32, h as f32);
            let scale = (r.width() / size.x).min(r.height() / size.y);
            let frame = Rect::from_center_size(r.center(), size * scale);
            ui.painter()
                .with_clip_rect(r)
                .image(t.id(), frame, area(0., 0., 1., 1.), C::WHITE);
        } else {
            let message = if self.live_started {
                "Получаю кадр выбранного окна…"
            } else {
                self.live_explanation.unwrap_or("Превью пока выключено.")
            };
            prose(ui.painter(), r.shrink(18.), message, 14., s.muted);
        }
    }
}
