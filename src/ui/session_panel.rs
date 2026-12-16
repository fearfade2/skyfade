//! Presentation only. This module owns no timer, media, executor, or model.
//! A returned intent is a user gesture, not a capture or execution authorization.
use super::*;

pub(super) const PANEL_HEIGHT: f32 = 125.;
const MIN_WIDTH: f32 = 260.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PreviewPhase {
    Idle,
    Starting,
    Live,
    Paused,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum VoicePhase {
    Ready,
    Recording,
    Transcribing,
    Unavailable,
}

impl VoicePhase {
    fn active(self) -> bool {
        matches!(self, Self::Recording | Self::Transcribing)
    }
}

#[derive(Clone, Copy)]
pub(super) struct SessionView<'a> {
    /// Only a still-verified, explicitly selected editor is shown here.
    pub target_title: Option<&'a str>,
    pub preview: PreviewPhase,
    pub voice: VoicePhase,
    /// Never set for a frame from the automatic live preview.
    pub manual_snapshot: bool,
    /// Shows Stop even if a separate explicit review is under way.
    pub action_under_review: bool,
    /// Prevents any new operation; Stop does not depend on this flag.
    pub busy: bool,
    pub capture_allowed: bool,
    /// There is a verified application catalogue this UI may open.
    pub app_control_available: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SessionIntent {
    OpenAppChooser,
    ChooseTarget,
    StartPreview,
    StopSession,
    RecordVoice,
    CancelVoice,
    CaptureActionSnapshot,
}

#[derive(Clone, Copy)]
struct Layout {
    bounds: Rect,
    title: Rect,
    target: Rect,
    apps: Rect,
    apps_running: Rect,
    stop: Rect,
    window: Rect,
    voice: Rect,
    snapshot: Rect,
    caption: Rect,
}

impl Layout {
    fn new(bounds: Rect) -> Option<Self> {
        if bounds.width() < MIN_WIDTH || bounds.height() < PANEL_HEIGHT {
            return None;
        }
        let x = bounds.left() + 10.;
        let right = bounds.right() - 10.;
        let y = bounds.top();
        let span = right - x;
        let window = (span * 0.40).clamp(104., 150.);
        let voice = if span >= 330. {
            (span * 0.24).clamp(78., 114.)
        } else {
            38.
        };
        Some(Self {
            bounds,
            title: area(x + 13., y + 7., span - 137., 25.),
            target: area(x, y + 31., span, 18.),
            apps: area(right - 113., y + 7., 113., 27.),
            apps_running: area(right - 163., y + 7., 100., 27.),
            stop: area(right - 56., y + 7., 56., 27.),
            window: area(x, y + 53., window, 32.),
            voice: area(right - voice, y + 53., voice, 32.),
            snapshot: area(x + window + 7., y + 53., span - window - voice - 14., 32.),
            caption: area(x, y + 89., span, bounds.height() - 95.),
        })
    }
}

/// Draw the same affordances with mouse or keyboard. Stop has priority if
/// several UI events reach the panel in one pass. No active feature boots by
/// merely drawing this panel or showing its parent from the system tray.
pub(super) fn session_panel(
    ui: &mut Ui,
    bounds: Rect,
    s: Skin,
    view: SessionView<'_>,
) -> Option<SessionIntent> {
    let b = Layout::new(bounds)?;
    let selected = view.target_title.is_some();
    let live = view.preview == PreviewPhase::Live && selected;
    let running = matches!(
        view.preview,
        PreviewPhase::Starting | PreviewPhase::Live | PreviewPhase::Paused
    ) || view.voice.active()
        || view.action_under_review;
    let ready = !view.busy && !view.action_under_review;
    let clear = selected && ready;
    let slim = bounds.width() < 325.;
    let (title, state_dot) = if view.action_under_review {
        (
            if slim {
                "Проверка"
            } else {
                "Проверка действия"
            },
            s.warning,
        )
    } else {
        match view.preview {
            PreviewPhase::Starting => (
                if slim {
                    "Старт"
                } else {
                    "Открываю окно"
                },
                s.warning,
            ),
            PreviewPhase::Live if live => (
                if slim {
                    "Показ"
                } else {
                    "Живой просмотр"
                },
                s.key,
            ),
            PreviewPhase::Live => (
                if slim {
                    "Нет окна"
                } else {
                    "Окно недоступно"
                },
                s.warning,
            ),
            PreviewPhase::Paused => (
                if slim {
                    "Пауза"
                } else {
                    "Показ на паузе"
                },
                s.warning,
            ),
            PreviewPhase::Unavailable => ("Без живого показа", s.muted),
            PreviewPhase::Idle => (
                if running && slim {
                    "Сессия"
                } else {
                    "Управление ПК"
                },
                s.faint,
            ),
        }
    };
    let p = ui.painter().with_clip_rect(bounds);
    box_at(&p, b.bounds, 10, s.surface, s.line);
    p.circle_filled(
        pos2(b.bounds.left() + 13., b.title.center().y),
        3.,
        state_dot,
    );
    let title_rect = if running {
        area(
            b.title.left(),
            b.title.top(),
            (b.apps_running.left() - b.title.left() - 6.).max(21.),
            b.title.height(),
        )
    } else {
        b.title
    };
    short(&p, title_rect, title, 13., s.text);
    let target = view.target_title.unwrap_or("Окно редактора не выбрано");
    short(&p, b.target, target, 12., s.muted);
    ui.interact(
        b.target,
        ui.make_persistent_id("session-target"),
        Sense::hover(),
    )
    .on_hover_text(target);

    let mut intent = None;
    if running {
        let stop = s.button(ui, b.stop, "session-stop", "Стоп", Tone::Danger, true);
        if stop.clicked()
            || (stop.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()))
        {
            intent = Some(SessionIntent::StopSession);
        }
        stop.on_hover_text("Остановить показ и микрофон, отменить проверку (Esc).");
    }

    if s.button(
        ui,
        if running { b.apps_running } else { b.apps },
        "session-app-chooser",
        "Приложения",
        if running { Tone::Plain } else { Tone::Primary },
        view.app_control_available && ready && !view.voice.active(),
    )
    .on_hover_text(if view.app_control_available {
        "Открыть список проверенных приложений. Запуск или переключение требуют подтверждения."
    } else {
        "Управление приложениями недоступно в этой среде."
    })
    .clicked()
        && intent.is_none()
    {
        intent = Some(SessionIntent::OpenAppChooser);
    }

    let (window_copy, window_intent, window_tip, window_enabled) = match (selected, view.preview) {
        (false, _) | (true, PreviewPhase::Live) => (
            if selected {
                "Сменить окно"
            } else {
                "Выбрать окно"
            },
            SessionIntent::ChooseTarget,
            "Открыть список поддерживаемых редакторов. Показ сам не начнётся.",
            ready,
        ),
        (true, PreviewPhase::Idle | PreviewPhase::Paused) => (
            if view.preview == PreviewPhase::Paused {
                "Продолжить"
            } else {
                "Показ окна"
            },
            SessionIntent::StartPreview,
            "Локальный показ только выбранного окна. Микрофон не включается.",
            clear,
        ),
        (true, PreviewPhase::Starting | PreviewPhase::Unavailable) => (
            if view.preview == PreviewPhase::Starting {
                "Начинаю…"
            } else {
                "Без показа"
            },
            SessionIntent::StartPreview,
            "Живой показ ещё не начался или недоступен. Управление доступно отдельно.",
            false,
        ),
    };
    if s.button(
        ui,
        b.window,
        "session-window",
        window_copy,
        Tone::Plain,
        window_enabled && !view.voice.active(),
    )
    .on_hover_text(window_tip)
    .clicked()
        && intent.is_none()
    {
        intent = Some(window_intent);
    }

    let (voice_label, voice_intent, voice_tip, voice_enabled, voice_tone) = match view.voice {
        VoicePhase::Ready => (
            "Записать",
            SessionIntent::RecordVoice,
            "Записать до 6 секунд локально. Распознанный текст появится в черновике.",
            ready && (selected || view.app_control_available),
            Tone::Plain,
        ),
        VoicePhase::Recording => (
            "Отмена",
            SessionIntent::CancelVoice,
            "Микрофон пишет. Отмена не создаёт команду.",
            true,
            Tone::Danger,
        ),
        VoicePhase::Transcribing => (
            "Отмена",
            SessionIntent::CancelVoice,
            "Запись закончена. Можно отменить локальное распознавание.",
            true,
            Tone::Plain,
        ),
        VoicePhase::Unavailable => (
            "Микрофон",
            SessionIntent::RecordVoice,
            "Локальное голосовое распознавание недоступно. Можно вводить текст.",
            false,
            Tone::Plain,
        ),
    };
    let voice_hit = if b.voice.width() < 64. {
        s.icon_button(
            ui,
            b.voice,
            "session-microphone",
            if view.voice.active() {
                Symbol::Stop
            } else {
                Symbol::Voice
            },
            voice_tip,
            voice_enabled,
        )
    } else {
        s.button(
            ui,
            b.voice,
            "session-microphone",
            voice_label,
            voice_tone,
            voice_enabled,
        )
        .on_hover_text(voice_tip)
    };
    if voice_hit.clicked() && intent.is_none() {
        intent = Some(voice_intent);
    }

    let snapshot_copy = if view.manual_snapshot && b.snapshot.width() >= 105. {
        "Новый снимок"
    } else if b.snapshot.width() >= 154. {
        "Снимок для действий"
    } else {
        "Снимок"
    };
    if s.button(
        ui,
        b.snapshot,
        "session-action-snapshot",
        snapshot_copy,
        Tone::Plain,
        clear
            && view.capture_allowed
            && !view.voice.active()
            && view.preview != PreviewPhase::Starting,
    )
    .on_hover_text(
        "Приостановить показ и сделать отдельный снимок. Ввод или клик требуют подтверждения.",
    )
    .clicked()
        && intent.is_none()
    {
        intent = Some(SessionIntent::CaptureActionSnapshot);
    }

    let (hint, ink) = match view.voice {
        VoicePhase::Recording => ("Микрофон включён. Запись до 6 секунд.", s.alert),
        VoicePhase::Transcribing => ("Микрофон выключен. Распознаю запись на этом ПК.", s.muted),
        _ if view.action_under_review => (
            "Проверьте действие. Живой кадр ничего не подтверждает.",
            s.warning,
        ),
        _ if live => (
            "Только локальный показ. Для действий нужен отдельный снимок.",
            s.muted,
        ),
        _ if view.manual_snapshot => (
            "Отдельный снимок. Любое действие нужно подтвердить.",
            s.muted,
        ),
        _ if !selected && !view.app_control_available => {
            ("Для кликов и ввода выберите окно редактора.", s.muted)
        }
        _ if view.preview == PreviewPhase::Unavailable => (
            "Живой показ недоступен. Можно сделать обычный снимок.",
            s.warning,
        ),
        _ if view.preview == PreviewPhase::Starting => {
            ("Жду первый кадр. Микрофон выключен.", s.muted)
        }
        _ => (
            "Введите команду или выберите приложение. Действия подтверждаются.",
            s.muted,
        ),
    };
    prose(&p, b.caption, hint, 11.5, ink);
    intent
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};

    struct Harness {
        ctx: Context,
        elapsed: f64,
        bounds: Rect,
        view: SessionView<'static>,
    }
    impl Harness {
        fn new(width: f32) -> Self {
            let ctx = Context::default();
            fonts(&ctx);
            Self {
                ctx,
                elapsed: 0.,
                bounds: area(8., 8., width, PANEL_HEIGHT),
                view: SessionView {
                    target_title: None,
                    preview: PreviewPhase::Idle,
                    voice: VoicePhase::Ready,
                    manual_snapshot: false,
                    action_under_review: false,
                    busy: false,
                    capture_allowed: false,
                    app_control_available: false,
                },
            }
        }
        fn draw(&mut self, events: Vec<Event>) -> (Option<SessionIntent>, egui::FullOutput) {
            let mut intent = None;
            self.elapsed += 0.016;
            let raw = RawInput {
                screen_rect: Some(area(0., 0., self.bounds.right() + 8., PANEL_HEIGHT + 16.)),
                time: Some(self.elapsed),
                events,
                ..Default::default()
            };
            let output = self.ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let theme = appearance::preset(crate::theme::Choice::Dark, None);
                    intent = session_panel(ui, self.bounds, Skin::from_theme(&theme), self.view);
                });
            });
            (intent, output)
        }
        fn click(&mut self, rect: Rect) -> Option<SessionIntent> {
            self.draw(vec![]);
            let pos = rect.center();
            let mut result = None;
            for pressed in [true, false] {
                let (intent, _) = self.draw(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
                if intent.is_some() {
                    result = intent;
                }
            }
            result
        }
    }
    #[test]
    fn tray_entry_is_inert_and_target_choice_does_not_start_capture() {
        let mut h = Harness::new(319.);
        let b = Layout::new(h.bounds).unwrap();
        assert_eq!(h.draw(vec![]).0, None);
        assert_eq!(h.click(b.voice), None);
        assert_eq!(h.click(b.snapshot), None);
        assert_eq!(h.click(b.apps), None);
        assert_eq!(h.click(b.window), Some(SessionIntent::ChooseTarget));
        h.view.app_control_available = true;
        assert_eq!(h.click(b.apps), Some(SessionIntent::OpenAppChooser));
        assert_eq!(h.click(b.voice), Some(SessionIntent::RecordVoice));
        h.view.target_title = Some("Изолированное окно редактора");
        h.view.capture_allowed = true;
        assert_eq!(h.draw(vec![]).0, None);
        assert_eq!(h.click(b.window), Some(SessionIntent::StartPreview));
    }
    #[test]
    fn live_voice_and_snapshot_require_distinct_user_gestures() {
        let mut h = Harness::new(294.);
        let b = Layout::new(h.bounds).unwrap();
        h.view.target_title = Some("Изолированный редактор");
        h.view.preview = PreviewPhase::Live;
        h.view.capture_allowed = true;
        h.view.app_control_available = true;
        assert_eq!(h.draw(vec![]).0, None);
        assert_eq!(h.click(b.apps_running), Some(SessionIntent::OpenAppChooser));
        assert_eq!(h.click(b.voice), Some(SessionIntent::RecordVoice));
        h.view.voice = VoicePhase::Recording;
        assert_eq!(h.click(b.snapshot), None);
        assert_eq!(h.click(b.apps_running), None);
        assert_eq!(h.click(b.voice), Some(SessionIntent::CancelVoice));
        h.view.voice = VoicePhase::Ready;
        assert_eq!(
            h.click(b.snapshot),
            Some(SessionIntent::CaptureActionSnapshot)
        );
        h.view.preview = PreviewPhase::Paused;
        h.view.manual_snapshot = true;
        assert_eq!(h.click(b.window), Some(SessionIntent::StartPreview));
        h.view.action_under_review = true;
        h.view.busy = true;
        assert_eq!(h.click(b.voice), None);
        assert_eq!(h.click(b.snapshot), None);
        assert_eq!(h.click(b.apps_running), None);
        assert_eq!(h.click(b.stop), Some(SessionIntent::StopSession));
    }
    #[test]
    fn unavailable_or_paused_features_never_substitute_others() {
        let mut h = Harness::new(260.);
        let b = Layout::new(h.bounds).unwrap();
        h.view.target_title = Some("Окно");
        h.view.preview = PreviewPhase::Unavailable;
        h.view.voice = VoicePhase::Unavailable;
        assert_eq!(h.click(b.window), None);
        assert_eq!(h.click(b.voice), None);
        assert_eq!(h.click(b.snapshot), None);
        h.view.preview = PreviewPhase::Starting;
        h.view.capture_allowed = true;
        assert_eq!(h.click(b.snapshot), None);
        h.view.preview = PreviewPhase::Paused;
        let (intent, output) = h.draw(vec![]);
        assert_eq!(intent, None);
        assert!(!output.shapes.is_empty());
        h.view.voice = VoicePhase::Transcribing;
        assert_eq!(h.click(b.voice), Some(SessionIntent::CancelVoice));
    }

    #[test]
    fn compact_inspector_text_and_controls_are_not_clipped() {
        fn text_rect(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<(Rect, Rect)> {
            fn scan(shape: &egui::Shape, clip: Rect, needle: &str) -> Option<(Rect, Rect)> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == needle => {
                        Some((t.galley.rect.translate(t.pos.to_vec2()), clip))
                    }
                    egui::Shape::Vec(children) => {
                        children.iter().find_map(|s| scan(s, clip, needle))
                    }
                    _ => None,
                }
            }
            shapes
                .iter()
                .find_map(|s| scan(&s.shape, s.clip_rect, needle))
        }
        for width in [260., 294., 311.] {
            let mut h = Harness::new(width);
            let b = Layout::new(h.bounds).unwrap();
            h.view.target_title =
                Some("Изолированный редактор с длинным именем файла и расширением");
            h.view.preview = PreviewPhase::Live;
            h.view.capture_allowed = true;
            h.view.app_control_available = true;
            let (_, output) = h.draw(vec![]);
            for (text, control) in [
                ("Стоп", b.stop),
                ("Приложения", b.apps_running),
                ("Сменить окно", b.window),
                (
                    if b.snapshot.width() >= 154. {
                        "Снимок для действий"
                    } else {
                        "Снимок"
                    },
                    b.snapshot,
                ),
                (
                    "Только локальный показ. Для действий нужен отдельный снимок.",
                    b.caption,
                ),
            ] {
                let (painted, visible) = text_rect(&output.shapes, text).expect(text);
                assert!(
                    visible.expand(1.).contains_rect(painted),
                    "{width} {text}: {painted:?}"
                );
                assert!(
                    control.expand(1.).contains_rect(painted),
                    "{width} {text}: {painted:?}"
                );
            }
            h.view.voice = VoicePhase::Recording;
            let (_, output) = h.draw(vec![]);
            let (painted, visible) =
                text_rect(&output.shapes, "Микрофон включён. Запись до 6 секунд.").unwrap();
            assert!(visible.expand(1.).contains_rect(painted));
            assert!(b.caption.expand(1.).contains_rect(painted));
        }
    }
}
