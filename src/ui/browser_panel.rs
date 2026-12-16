//! Presentation for a private public-web session. No network, clipboard API,
//! browser process, shell, tab enumeration, credential access, or executor.
//! All returned intents are scoped to the currently rendered view.
use super::*;
use std::fmt;

const SEARCH_LIMIT: usize = 256;
const FIND_LIMIT: usize = 160;
const RESULTS_LIMIT: usize = 20;

#[derive(Default)]
pub(super) struct BrowserDraft {
    pub query: String,
    pub find: String,
}

#[derive(Clone, Copy)]
pub(super) struct TabView<'a> {
    pub id: u64,
    pub title: &'a str,
    pub origin: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct ResultRow<'a> {
    pub id: u64,
    pub title: &'a str,
    pub origin: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct FindMatches {
    pub total: usize,
    /// Optional 1-based visible match number.
    pub current: Option<usize>,
    /// True if only a bounded part of the current page could be examined.
    pub truncated: bool,
}

#[derive(Clone, Copy)]
pub(super) enum BrowserView<'a> {
    Idle {
        tab: Option<TabView<'a>>,
    },
    ReviewSearch {
        proposal: u64,
        origin: &'a str,
        query: &'a str,
    },
    Busy {
        operation: u64,
        message: &'a str,
    },
    Results {
        generation: u64,
        origin: &'a str,
        query: &'a str,
        items: &'a [ResultRow<'a>],
        tab: Option<TabView<'a>>,
    },
    ReviewOpen {
        proposal: u64,
        title: &'a str,
        origin: &'a str,
        destination: &'a str,
    },
    Find {
        tab: TabView<'a>,
        matches: Option<FindMatches>,
    },
    Error {
        message: &'a str,
    },
}

#[derive(Eq, PartialEq)]
pub(super) enum BrowserIntent {
    RequestSearch(String),
    ConfirmSearch(u64),
    ReviewOpen { generation: u64, id: u64 },
    ConfirmOpen(u64),
    ShowFind,
    RequestFind { tab_id: u64, text: String },
    CancelReview { proposal: u64 },
    Back,
    Close,
    Stop { operation: u64 },
}
impl fmt::Debug for BrowserIntent {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A state assertion or dev log must not echo any search or find text.
        out.write_str(match self {
            Self::RequestSearch(_) => "RequestSearch([redacted])",
            Self::ConfirmSearch(_) => "ConfirmSearch",
            Self::ReviewOpen { .. } => "ReviewOpen",
            Self::ConfirmOpen(_) => "ConfirmOpen",
            Self::ShowFind => "ShowFind",
            Self::RequestFind { .. } => "RequestFind([redacted])",
            Self::CancelReview { .. } => "CancelReview",
            Self::Back => "Back",
            Self::Close => "Close",
            Self::Stop { .. } => "Stop",
        })
    }
}

#[derive(Clone, Copy)]
struct Layout {
    panel: Rect,
    header: Rect,
    content: Rect,
    footer: Rect,
}
impl Layout {
    fn new(bounds: Rect) -> Option<Self> {
        if bounds.width() < 280. || bounds.height() < 342. {
            return None;
        }
        let w = (bounds.width() - if bounds.width() > 560. { 58. } else { 22. }).min(746.);
        let h = (bounds.height() - 24.).min(646.);
        let panel = centered(bounds.center(), w, h);
        Some(Self {
            panel,
            header: area(panel.left(), panel.top(), panel.width(), 57.),
            content: area(
                panel.left(),
                panel.top() + 66.,
                panel.width(),
                panel.height() - 122.,
            ),
            footer: area(panel.left(), panel.bottom() - 41., panel.width(), 39.),
        })
    }
}

/// Render one scoped page. Closing, cancelling a review, and stopping an
/// operation are distinct intents. An untrusted page title never becomes an
/// action, a button id, a URL, or model input.
pub(super) fn browser_panel(
    ui: &mut Ui,
    bounds: Rect,
    s: Skin,
    view: BrowserView<'_>,
    draft: &mut BrowserDraft,
) -> Option<BrowserIntent> {
    let b = Layout::new(bounds)?;
    let p = ui.painter().with_clip_rect(b.panel);
    p.text(
        b.header.left_top() + vec2(0., 15.),
        Align2::LEFT_CENTER,
        "Браузер",
        bold(25.),
        s.text,
    );
    label(
        &p,
        b.header.left_top() + vec2(0., 41.),
        "Отдельные вкладки Skyfade",
        13.,
        s.muted,
    );
    ui.interact(
        area(b.header.left(), b.header.top() + 29., b.header.width(), 24.),
        ui.make_persistent_id("browser-session-scope"),
        Sense::hover(),
    )
        .on_hover_text("Выход из панели, «Закрыть браузер» и «Стоп» завершают отдельную сессию. Другие вкладки не меняются.");
    p.hline(
        b.header.x_range(),
        b.header.bottom(),
        Stroke::new(1.0_f32, s.line),
    );

    let body = match view {
        BrowserView::Idle { tab } => idle(ui, b.content, s, tab, draft),
        BrowserView::ReviewSearch {
            proposal,
            origin,
            query,
        } => review(
            ui,
            b.content,
            s,
            proposal,
            ReviewDetails::Search { origin, query },
        ),
        BrowserView::Busy { operation, message } => {
            label(
                &p,
                b.content.left_top() + vec2(0., 18.),
                "Выполняется запрос",
                17.,
                s.text,
            );
            prose(
                &p,
                area(
                    b.content.left(),
                    b.content.top() + 39.,
                    b.content.width(),
                    61.,
                ),
                message,
                14.,
                s.muted,
            );
            let stop = s
                .button(
                    ui,
                    area(b.content.left(), b.content.top() + 111., 111., 36.),
                    "browser-stop",
                    "Стоп",
                    Tone::Danger,
                    operation != 0,
                )
                .on_hover_text("Остановить запрос и завершить отдельную сессию Skyfade.");
            if stop.clicked()
                || (stop.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()))
            {
                Some(BrowserIntent::Stop { operation })
            } else {
                None
            }
        }
        BrowserView::Results {
            generation,
            origin,
            query,
            items,
            tab,
        } => results(ui, b.content, s, generation, origin, query, items, tab),
        BrowserView::ReviewOpen {
            proposal,
            title,
            origin,
            destination,
        } => review(
            ui,
            b.content,
            s,
            proposal,
            ReviewDetails::Open {
                title,
                origin,
                destination,
            },
        ),
        BrowserView::Find { tab, matches } => find(ui, b.content, s, tab, matches, draft),
        BrowserView::Error { message } => {
            label(
                &p,
                b.content.left_top() + vec2(0., 17.),
                "Не удалось выполнить",
                17.,
                s.alert,
            );
            prose(
                &p,
                area(
                    b.content.left(),
                    b.content.top() + 34.,
                    b.content.width(),
                    94.,
                ),
                message,
                14.,
                s.text,
            );
            None
        }
    };

    p.hline(
        b.footer.x_range(),
        b.footer.top() - 3.,
        Stroke::new(1.0_f32, s.line),
    );
    let (back_copy, back) = match view {
        BrowserView::ReviewSearch { proposal, .. } | BrowserView::ReviewOpen { proposal, .. } => {
            ("Отмена", Some(BrowserIntent::CancelReview { proposal }))
        }
        BrowserView::Busy { .. } => ("Назад", None),
        _ => ("Назад", Some(BrowserIntent::Back)),
    };
    let back_tip = match view {
        BrowserView::Idle { .. } => "Выйти из панели и завершить отдельную сессию Skyfade.",
        BrowserView::ReviewSearch { .. } | BrowserView::ReviewOpen { .. } => {
            "Отменить это подтверждение без выполнения."
        }
        BrowserView::Find { .. } => {
            "Вернуться к предыдущему виду, сохранив результаты и открытую вкладку."
        }
        _ => "Вернуться к предыдущему виду.",
    };
    let back_hit = s
        .button(
            ui,
            area(b.footer.left(), b.footer.top() + 5., 95., 33.),
            "browser-back",
            back_copy,
            Tone::Quiet,
            back.is_some(),
        )
        .on_hover_text(back_tip);
    let close_hit = s
        .button(
            ui,
            area(b.footer.right() - 147., b.footer.top() + 5., 147., 33.),
            "browser-close",
            "Закрыть браузер",
            Tone::Quiet,
            true,
        )
        .on_hover_text("Завершить отдельную сессию Skyfade. Другие окна браузера не закрываются.");
    if close_hit.clicked() {
        Some(BrowserIntent::Close)
    } else if back_hit.clicked() {
        back
    } else {
        body
    }
}

fn checked(value: &str, max: usize) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()
        && value.chars().take(max + 1).count() <= max
        && value.chars().all(crate::core::is_reviewable))
    .then_some(value)
}

fn title_text(label: &str) -> String {
    label
        .chars()
        .take(360)
        .map(|c| {
            if c.is_whitespace() {
                ' '
            } else if crate::core::is_reviewable(c) {
                c
            } else {
                '�'
            }
        })
        .collect()
}

fn text_field(
    ui: &mut Ui,
    r: Rect,
    s: Skin,
    key: &'static str,
    text: &mut String,
    hint: &str,
    max: usize,
) -> bool {
    let id = ui.make_persistent_id(key);
    let p = ui.painter().clone();
    let focused = ui.memory(|m| m.has_focus(id));
    box_at(&p, r, 8, s.surface, if focused { s.key } else { s.line });
    let submit = focused
        && ui.input(|input| {
            let composing = input
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Ime(_)));
            !composing && input.events.iter().any(|e| matches!(
            e,
            egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers, .. }
                if modifiers.is_none()
        ))
        });
    let mut field = child(ui, r.shrink2(vec2(12., 3.)), key);
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .char_limit(max)
        .vertical_align(Align::Center)
        .font(FontId::proportional(15.))
        .frame(false);
    field.add_sized(field.available_size(), edit);
    submit
}

fn idle(
    ui: &mut Ui,
    r: Rect,
    s: Skin,
    tab: Option<TabView<'_>>,
    draft: &mut BrowserDraft,
) -> Option<BrowserIntent> {
    let p = ui.painter().clone();
    p.text(
        r.left_top() + vec2(0., 21.),
        Align2::LEFT_CENTER,
        "Поиск в интернете",
        bold(20.),
        s.text,
    );
    let input = area(r.left(), r.top() + 47., r.width(), 42.);
    let enter = text_field(
        ui,
        input,
        s,
        "browser-search-draft",
        &mut draft.query,
        "Введите поисковый запрос",
        SEARCH_LIMIT,
    );
    let next = area(r.left(), input.bottom() + 11., 157., 35.);
    let valid = checked(&draft.query, SEARCH_LIMIT);
    let press = s
        .button(
            ui,
            next,
            "browser-request-search",
            "Проверить запрос",
            Tone::Primary,
            valid.is_some(),
        )
        .clicked();
    if (enter || press) && valid.is_some() {
        return valid.map(|text| BrowserIntent::RequestSearch(text.to_owned()));
    }
    let notice = area(r.left(), next.bottom() + 8., r.width(), 38.);
    prose(
        &p,
        notice,
        "Запрос уйдёт DuckDuckGo только после подтверждения. Не вставляйте ключи и пароли.",
        13.,
        s.muted,
    );
    if let Some(tab) = tab {
        let find_slot = area(
            next.right() + 8.,
            next.top(),
            r.right() - next.right() - 8.,
            next.height(),
        );
        return find_link(ui, find_slot, s, tab);
    }
    None
}

fn find_link(ui: &mut Ui, r: Rect, s: Skin, tab: TabView<'_>) -> Option<BrowserIntent> {
    s.button(
        ui,
        area(r.left(), r.top(), r.width().min(172.), r.height()),
        "browser-show-find",
        if r.width() >= 143. {
            "Найти на вкладке"
        } else {
            "На вкладке"
        },
        Tone::Plain,
        tab.id != 0,
    )
    .on_hover_text("Локальный поиск в открытой вкладке Skyfade без запроса к сервису.")
    .clicked()
    .then_some(BrowserIntent::ShowFind)
}

fn find(
    ui: &mut Ui,
    r: Rect,
    s: Skin,
    tab: TabView<'_>,
    matches: Option<FindMatches>,
    draft: &mut BrowserDraft,
) -> Option<BrowserIntent> {
    let p = ui.painter().clone();
    p.text(
        r.left_top() + vec2(0., 18.),
        Align2::LEFT_CENTER,
        "Найти на вкладке",
        bold(20.),
        s.text,
    );
    short(
        &p,
        area(r.left(), r.top() + 35., r.width(), 23.),
        &title_text(tab.title),
        13.,
        s.muted,
    );
    prose(
        &p,
        area(r.left(), r.top() + 60., r.width(), 35.),
        tab.origin,
        13.,
        s.text,
    );
    let input = area(r.left(), r.top() + 102., r.width() - 87., 40.);
    let enter = text_field(
        ui,
        input,
        s,
        "browser-find-draft",
        &mut draft.find,
        "Текст на странице",
        FIND_LIMIT,
    );
    let valid = checked(&draft.find, FIND_LIMIT).filter(|_| tab.id != 0);
    let button = area(input.right() + 8., input.top(), 79., input.height());
    let press = s
        .button(
            ui,
            button,
            "browser-request-find",
            "Найти",
            Tone::Primary,
            valid.is_some(),
        )
        .clicked();
    let caption = match matches {
        Some(FindMatches {
            truncated: true,
            total: 0,
            ..
        }) => "Совпадений в проверенной части нет".into(),
        Some(FindMatches {
            truncated: true,
            total,
            ..
        }) => format!("Найдено не менее {total} совпадений"),
        Some(FindMatches { total: 0, .. }) => "Совпадений нет".into(),
        Some(FindMatches {
            total,
            current: Some(index),
            ..
        }) if (1..=total).contains(&index) => {
            format!("Совпадение {index} из {total}")
        }
        Some(FindMatches { total, .. }) => format!("Найдено совпадений: {total}"),
        None => "Поиск только на этой вкладке. Запрос не отправляется в интернет.".into(),
    };
    prose(
        &p,
        area(r.left(), input.bottom() + 6., r.width(), 38.),
        &caption,
        13.,
        s.muted,
    );
    if enter || press {
        return valid.map(|text| BrowserIntent::RequestFind {
            tab_id: tab.id,
            text: text.to_owned(),
        });
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn results(
    ui: &mut Ui,
    r: Rect,
    s: Skin,
    generation: u64,
    origin: &str,
    query: &str,
    items: &[ResultRow<'_>],
    tab: Option<TabView<'_>>,
) -> Option<BrowserIntent> {
    let p = ui.painter().clone();
    p.text(
        r.left_top() + vec2(0., 14.),
        Align2::LEFT_CENTER,
        "Результаты",
        bold(20.),
        s.text,
    );
    let submitted = format!("{origin}  ·  {query}");
    let summary = area(r.left(), r.top() + 28., r.width(), 27.);
    short(&p, summary, &submitted, 13., s.muted);
    ui.interact(
        summary,
        ui.make_persistent_id("browser-results-source"),
        Sense::hover(),
    )
    .on_hover_text(&submitted);
    let tools = if tab.is_some() { 43. } else { 0. };
    let list = area(r.left(), r.top() + 57., r.width(), r.height() - 57. - tools);
    let mut child = child(ui, list, "browser-results-list");
    let scope = items
        .get(..items.len().min(RESULTS_LIMIT))
        .unwrap_or_default();
    let open = egui::ScrollArea::vertical()
        .id_salt(("browser-results", generation))
        .max_height(list.height())
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let mut selected = None;
            if scope.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "Список не прочитан. Проверьте поисковую страницу в отдельном окне.",
                    )
                    .color(s.muted),
                );
            }
            for item in scope {
                let (_, row) = ui.allocate_space(vec2(ui.available_width(), 65.));
                if !ui.is_rect_visible(row) {
                    continue;
                }
                let p = ui.painter().clone();
                let open = area(row.right() - 96., row.center().y - 16., 92., 32.);
                let left = area(row.left() + 3., row.top() + 3., row.width() - 107., 26.);
                let title = title_text(item.title);
                short(&p, left, &title, 14., s.text);
                let site = area(left.left(), row.top() + 32., left.width(), 26.);
                short(&p, site, item.origin, 12.5, s.muted);
                ui.interact(
                    site,
                    ui.make_persistent_id((generation, item.id, "origin")),
                    Sense::hover(),
                )
                .on_hover_text(item.origin);
                let unambiguous =
                    item.id != 0 && scope.iter().filter(|other| other.id == item.id).count() == 1;
                let fully_visible = ui.clip_rect().contains_rect(open);
                if s.button(
                    ui,
                    open,
                    &format!("browser-result-{generation}-{}", item.id),
                    "Открыть…",
                    Tone::Plain,
                    generation != 0 && unambiguous && fully_visible,
                )
                .on_hover_text("Показать адрес для подтверждения. Сайт ещё не откроется.")
                .clicked()
                    && selected.is_none()
                {
                    selected = Some(BrowserIntent::ReviewOpen {
                        generation,
                        id: item.id,
                    });
                }
                p.hline(row.x_range(), row.bottom(), Stroke::new(1.0_f32, s.line));
            }
            selected
        })
        .inner;
    open.or_else(|| {
        tab.and_then(|tab| {
            find_link(
                ui,
                area(r.left(), list.bottom() + 5., r.width(), 34.),
                s,
                tab,
            )
        })
    })
}

enum ReviewDetails<'a> {
    Search {
        origin: &'a str,
        query: &'a str,
    },
    Open {
        title: &'a str,
        origin: &'a str,
        destination: &'a str,
    },
}

fn review(
    ui: &mut Ui,
    r: Rect,
    s: Skin,
    proposal: u64,
    data: ReviewDetails<'_>,
) -> Option<BrowserIntent> {
    let p = ui.painter().clone();
    let (heading, label_copy, operation, origin, payload, title, intent) = match data {
        ReviewDetails::Search { origin, query } => (
            "Подтвердите поиск",
            "Запрос",
            "Отправить запрос",
            origin,
            query,
            None,
            BrowserIntent::ConfirmSearch(proposal),
        ),
        ReviewDetails::Open {
            title,
            origin,
            destination,
        } => (
            "Проверьте адрес",
            "Полный адрес",
            "Открыть сайт",
            origin,
            destination,
            Some(title_text(title)),
            BrowserIntent::ConfirmOpen(proposal),
        ),
    };
    p.text(
        r.left_top() + vec2(0., 16.),
        Align2::LEFT_CENTER,
        heading,
        bold(20.),
        s.text,
    );
    let panel = area(r.left(), r.top() + 37., r.width(), r.height() - 91.);
    box_at(&p, panel, 9, s.surface, s.line);
    let inside = panel.shrink2(vec2(11., 8.));
    let mut content = child(ui, inside, "browser-review-text");
    let scroll = egui::ScrollArea::vertical()
        .id_salt(("browser-review", proposal, operation, origin, payload))
        .max_height(inside.height())
        .auto_shrink([false, false])
        .show(&mut content, |ui| {
            if let Some(title) = title {
                ui.add(
                    egui::Label::new(egui::RichText::new(title).color(s.muted).size(13.)).wrap(),
                );
                ui.add_space(8.);
            }
            for (name, value) in [("Куда", origin), (label_copy, payload)] {
                ui.label(egui::RichText::new(name).color(s.muted).size(12.));
                let mut exact = egui::text::LayoutJob::simple(
                    value.to_owned(),
                    FontId::proportional(15.),
                    s.text,
                    ui.available_width(),
                );
                exact.wrap.break_anywhere = true;
                ui.add(egui::Label::new(exact).wrap().selectable(true));
                ui.add_space(5.);
            }
        });
    let end = scroll.state.offset.y + scroll.inner_rect.height() + 2. >= scroll.content_size.y;
    let token = ui.make_persistent_id(("browser-review-end", proposal, operation, origin, payload));
    let ready = ui.ctx().data_mut(|data| {
        let read = end || data.get_temp::<bool>(token).unwrap_or_default();
        if read {
            data.insert_temp(token, true);
        }
        read
    });
    let button = area(r.right() - 157., r.bottom() - 40., 157., 37.);
    let tip = area(r.left(), button.top(), r.width() - 168., button.height());
    if !ready {
        prose(&p, tip, "Прокрутите детали до конца", 12., s.muted);
    }
    let payload_limit = if label_copy == "Запрос" {
        SEARCH_LIMIT
    } else {
        4096
    };
    let known =
        checked(origin, 512) == Some(origin) && checked(payload, payload_limit) == Some(payload);
    s.button(
        ui,
        button,
        "browser-confirm",
        operation,
        Tone::Primary,
        ready && proposal != 0 && known,
    )
    .clicked()
    .then_some(intent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};

    struct Harness {
        ctx: Context,
        time: f64,
        r: Rect,
        draft: BrowserDraft,
    }

    impl Harness {
        fn new(width: f32, height: f32) -> Self {
            let ctx = Context::default();
            fonts(&ctx);
            Self {
                ctx,
                time: 0.,
                r: area(0., 0., width, height),
                draft: BrowserDraft::default(),
            }
        }
        fn draw(
            &mut self,
            view: BrowserView<'_>,
            events: Vec<Event>,
        ) -> (Option<BrowserIntent>, egui::FullOutput) {
            let mut intent = None;
            self.time += 0.016;
            let output = self.ctx.run(
                RawInput {
                    screen_rect: Some(self.r),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let theme = appearance::preset(crate::theme::Choice::Dark, None);
                            intent = browser_panel(
                                ui,
                                self.r,
                                Skin::from_theme(&theme),
                                view,
                                &mut self.draft,
                            );
                        });
                },
            );
            (intent, output)
        }
        fn click(&mut self, view: BrowserView<'_>, pos: Pos2) -> Option<BrowserIntent> {
            let mut result = None;
            self.draw(view, vec![]);
            for pressed in [true, false] {
                let (intent, _) = self.draw(
                    view,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
                if intent.is_some() {
                    result = intent;
                }
            }
            result
        }
        fn click_text(&mut self, view: BrowserView<'_>, copy: &str) -> Option<BrowserIntent> {
            let (_, output) = self.draw(view, vec![]);
            let (r, _) = texts(&output, copy)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("missing {copy}"));
            self.click(view, r.center())
        }
        fn past_details(&mut self, view: BrowserView<'_>) {
            let b = Layout::new(self.r).unwrap();
            self.draw(
                view,
                vec![
                    Event::PointerMoved(b.content.center()),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0., -5000.),
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            for _ in 0..28 {
                self.draw(view, vec![]);
            }
        }
    }
    fn texts(output: &egui::FullOutput, needle: &str) -> Vec<(Rect, Rect)> {
        fn scan(shape: &egui::Shape, clip: Rect, needle: &str, hits: &mut Vec<(Rect, Rect)>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == needle => {
                    hits.push((t.galley.rect.translate(t.pos.to_vec2()), clip));
                }
                egui::Shape::Vec(children) => {
                    children.iter().for_each(|s| scan(s, clip, needle, hits))
                }
                _ => {}
            }
        }
        let mut hits = vec![];
        output
            .shapes
            .iter()
            .for_each(|s| scan(&s.shape, s.clip_rect, needle, &mut hits));
        hits
    }

    #[test]
    fn public_search_is_two_distinct_user_gestures_and_review_has_own_cancel() {
        let mut h = Harness::new(790., 600.);
        let query = "шахматы для начинающих";
        h.draft.query = query.into();
        let idle = BrowserView::Idle { tab: None };
        assert_eq!(h.draw(idle, vec![]).0, None);
        assert_eq!(
            h.click_text(idle, "Проверить запрос"),
            Some(BrowserIntent::RequestSearch(query.into())),
        );
        assert!(!format!("{:?}", BrowserIntent::RequestSearch(query.into())).contains(query));
        let origin = "https://search.example";
        let review = BrowserView::ReviewSearch {
            proposal: 42,
            origin,
            query,
        };
        let (_, output) = h.draw(review, vec![]);
        for value in [origin, query] {
            let (painted, visible) = texts(&output, value)[0];
            assert!(visible.expand(1.).contains_rect(painted));
        }
        assert_eq!(
            h.click_text(review, "Отмена"),
            Some(BrowserIntent::CancelReview { proposal: 42 })
        );
        assert_eq!(
            h.click_text(review, "Отправить запрос"),
            Some(BrowserIntent::ConfirmSearch(42))
        );
        assert_eq!(h.click_text(idle, "Назад"), Some(BrowserIntent::Back));
        assert_eq!(
            h.click_text(idle, "Закрыть браузер"),
            Some(BrowserIntent::Close)
        );
    }

    #[test]
    fn only_a_displayed_result_id_in_the_visible_generation_can_be_proposed() {
        let mut h = Harness::new(320., 460.);
        let rows: Vec<_> = (1..=15)
            .map(|id| ResultRow {
                id,
                title: "Заголовок результата",
                origin: "example.test",
            })
            .collect();
        let view = BrowserView::Results {
            generation: 19,
            origin: "search.example",
            query: "готовим кофе",
            items: &rows,
            tab: None,
        };
        let (_, output) = h.draw(view, vec![]);
        let buttons = texts(&output, "Открыть…");
        assert!(!buttons.is_empty() && buttons.len() < rows.len());
        assert_eq!(
            h.click(view, buttons[0].0.center()),
            Some(BrowserIntent::ReviewOpen {
                generation: 19,
                id: 1
            }),
        );
        let repeated = [rows[0], rows[0]];
        let duplicate = BrowserView::Results {
            generation: 20,
            origin: "search.example",
            query: "кофе",
            items: &repeated,
            tab: None,
        };
        assert_eq!(h.click_text(duplicate, "Открыть…"), None);
    }

    #[test]
    fn long_destination_requires_reading_and_exact_target_changes_reset_review() {
        let mut h = Harness::new(314., 438.);
        let origin = "https://verified.example";
        let destination = format!("{origin}/{}", "long-public-path-".repeat(90));
        let review = BrowserView::ReviewOpen {
            proposal: 19,
            title: "Публичный ресурс",
            origin,
            destination: &destination,
        };
        assert_eq!(h.click_text(review, "Открыть сайт"), None);
        h.past_details(review);
        assert_eq!(
            h.click_text(review, "Открыть сайт"),
            Some(BrowserIntent::ConfirmOpen(19))
        );
        let changed = format!("{destination}-different");
        let view = BrowserView::ReviewOpen {
            proposal: 19,
            title: "Публичный ресурс",
            origin,
            destination: &changed,
        };
        assert_eq!(h.click_text(view, "Открыть сайт"), None);
    }

    #[test]
    fn local_find_is_bound_to_the_displayed_tab_and_busy_stop_to_its_operation() {
        let mut h = Harness::new(314., 438.);
        h.draft.query = "не потерять поиск".into();
        h.draft.find = "видимый текст".into();
        let tab = TabView {
            id: 70,
            title: "Страница\u{202e}Данные",
            origin: "https://public.example",
        };
        let view = BrowserView::Find {
            tab,
            matches: Some(FindMatches {
                total: 3,
                current: Some(2),
                truncated: false,
            }),
        };
        let (_, output) = h.draw(view, vec![]);
        assert_eq!(texts(&output, "Совпадение 2 из 3").len(), 1);
        for (total, expected) in [
            (0, "Совпадений в проверенной части нет"),
            (3, "Найдено не менее 3 совпадений"),
        ] {
            let limited = BrowserView::Find {
                tab,
                matches: Some(FindMatches {
                    total,
                    current: None,
                    truncated: true,
                }),
            };
            let (_, output) = h.draw(limited, vec![]);
            assert_eq!(texts(&output, expected).len(), 1);
        }
        assert!(!title_text(tab.title).contains('\u{202e}'));
        assert_eq!(
            h.click_text(view, "Найти"),
            Some(BrowserIntent::RequestFind {
                tab_id: 70,
                text: "видимый текст".into()
            }),
        );
        assert_eq!(h.click_text(view, "Назад"), Some(BrowserIntent::Back));
        assert_eq!(h.draft.query, "не потерять поиск");
        let busy = BrowserView::Busy {
            operation: 50,
            message: "Тестовый запрос",
        };
        assert_eq!(h.click_text(busy, "Назад"), None);
        assert_eq!(
            h.click_text(busy, "Стоп"),
            Some(BrowserIntent::Stop { operation: 50 })
        );
        let error = BrowserView::Error {
            message: "Ничего не отправлено.",
        };
        assert_eq!(
            h.click_text(error, "Закрыть браузер"),
            Some(BrowserIntent::Close)
        );
    }
}
