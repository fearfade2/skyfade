//! Visible browser desk. Only confirmed commands can reach the serial worker;
//! neither chat replies, arbitrary code, file URLs nor an existing browser can.
use super::browser_panel::{
    browser_panel, BrowserDraft, BrowserIntent, BrowserView as PanelView, FindMatches, ResultRow,
    TabView,
};
use super::*;
use crate::browser_session::{Action, BrowserSession, BrowserView, SEARCH_ORIGIN};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::time::SystemTime;

const REVIEW_TTL: Duration = Duration::from_secs(25);

fn clean_input(input: &str) -> Option<String> {
    let v = input.trim();
    (!v.is_empty()
        && v.chars().count() <= 120
        && v.len() <= 480
        && !v.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| v.to_owned())
}

/// Recognize only the browser-search prefix, preserving case in the query.
pub(super) fn search_command(command: &str) -> Option<String> {
    let text = command.trim();
    let mut parts = text.splitn(4, ' ');
    let q = match (
        parts.next()?.to_lowercase().as_str(),
        parts.next()?.to_lowercase().as_str(),
        parts.next()?.to_lowercase().as_str(),
    ) {
        ("найди" | "поищи", "в", "интернете") => parts.next()?,
        _ => return None,
    };
    clean_input(q)
}

enum Reviewed {
    Search(String),
    Open {
        snapshot: u64,
        result: u64,
        title: String,
        origin: String,
        destination: String,
    },
}
struct Proposal {
    id: u64,
    created: Instant,
    wall: SystemTime,
    action: Reviewed,
}
impl Proposal {
    fn fresh(&self) -> bool {
        Instant::now()
            .checked_duration_since(self.created)
            .is_some_and(|age| age < REVIEW_TTL)
            && SystemTime::now()
                .duration_since(self.wall)
                .is_ok_and(|age| age < REVIEW_TTL)
    }
}

struct Job {
    id: u64,
    action: Action,
}
struct Outcome {
    id: u64,
    data: Result<BrowserView, String>,
}
struct Worker {
    tx: SyncSender<Job>,
    rx: Receiver<Outcome>,
    cancelled: Arc<AtomicBool>,
}
impl Worker {
    fn start(ctx: &Context) -> Result<Self, String> {
        let (tx, inbox) = sync_channel::<Job>(1);
        let (out, rx) = sync_channel::<Outcome>(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let wake = ctx.clone();
        thread::Builder::new()
            .name("skyfade-private-browser".into())
            .spawn(move || {
                let mut session: Option<BrowserSession> = None;
                loop {
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let job = if let Some(active) = &mut session {
                        match inbox.recv_timeout(Duration::from_millis(750)) {
                            Ok(job) => job,
                            Err(RecvTimeoutError::Disconnected) => break,
                            Err(RecvTimeoutError::Timeout) => {
                                // Service/deny browser requests without issuing
                                // any navigation while no action is approved.
                                if active.pump(&flag).is_err() {
                                    if !flag.load(Ordering::Acquire) {
                                        let _ = out.send(Outcome {
                                            id: 0,
                                            data: Err(
                                                "Отдельное окно браузера закрылось или изменилось."
                                                    .into(),
                                            ),
                                        });
                                        wake.request_repaint();
                                    }
                                    break;
                                }
                                continue;
                            }
                        }
                    } else {
                        match inbox.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let data = (|| {
                        if session.is_none() && matches!(job.action, Action::Search(_)) {
                            session = Some(crate::browser_transport::start(&flag)?);
                        }
                        let active = session.as_mut().ok_or("Сначала начните поиск.")?;
                        let prepared = active.prepare(job.action)?;
                        if flag.load(Ordering::Acquire) {
                            active.revoke();
                            return Err("Действие отменено.".into());
                        }
                        active.approve(prepared.id, &flag)?;
                        Ok(active.view().clone())
                    })();
                    if session.as_ref().is_some_and(BrowserSession::is_closed) {
                        session = None;
                    }
                    if flag.load(Ordering::Acquire)
                        || out.send(Outcome { id: job.id, data }).is_err()
                    {
                        break;
                    }
                    wake.request_repaint();
                }
                if let Some(mut s) = session {
                    s.stop();
                }
            })
            .map_err(|_| "Не удалось запустить отдельный браузер.".to_owned())?;
        Ok(Self { tx, rx, cancelled })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(super) struct Browser {
    pub(super) open: bool,
    capable: bool,
    draft: BrowserDraft,
    proposal: Option<Proposal>,
    busy: Option<u64>,
    next_id: u64,
    worker: Option<Worker>,
    view: Option<BrowserView>,
    search_query: String,
    find_open: bool,
    error: Option<String>,
}
impl Browser {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            capable: false,
            draft: BrowserDraft::default(),
            proposal: None,
            busy: None,
            next_id: 1,
            worker: None,
            view: None,
            search_query: String::new(),
            find_open: false,
            error: None,
        }
    }

    fn id(&mut self) -> Option<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1)?;
        Some(id)
    }

    fn error(&mut self, error: impl Into<String>) {
        self.error = Some(
            error
                .into()
                .chars()
                .filter(|c| !c.is_control())
                .take(235)
                .collect(),
        );
    }

    fn close_browser(&mut self) {
        self.proposal = None;
        self.busy = None;
        self.worker = None;
        self.view = None;
        self.search_query.clear();
        self.find_open = false;
        self.error = None;
        self.draft = BrowserDraft::default();
    }
    pub(super) fn close_panel(&mut self) {
        self.close_browser();
        self.open = false;
    }

    pub(super) fn request_search(&mut self, query: String) {
        if self.busy.is_some() {
            return;
        }
        let Some(query) = clean_input(&query) else {
            self.error("Введите короткий поисковый запрос без переносов строк.");
            return;
        };
        if !self.capable {
            self.error("Не найден поддерживаемый Chromium для отдельного окна.");
            return;
        }
        self.propose(Reviewed::Search(query));
    }

    fn propose(&mut self, action: Reviewed) {
        let Some(id) = self.id() else { return };
        self.error = None;
        self.proposal = Some(Proposal {
            id,
            created: Instant::now(),
            wall: SystemTime::now(),
            action,
        });
    }

    fn start(&mut self, ctx: &Context, action: Action) {
        if self.busy.is_some() || !self.open || !ctx.input(|i| i.focused) {
            return;
        }
        let Some(id) = self.id() else { return };
        if self.worker.is_none() {
            match Worker::start(ctx) {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    self.error(e);
                    return;
                }
            }
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.tx.try_send(Job { id, action }).is_ok())
        {
            self.busy = Some(id);
            self.error = None;
            ctx.request_repaint();
        } else {
            self.close_browser();
            self.error("Сеанс прервался. Начните новый поиск.");
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if self.proposal.as_ref().is_some_and(|review| !review.fresh()) {
            self.proposal = None;
            self.error("Подтверждение устарело. Повторите выбор.");
        } else if self.proposal.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        let Some(worker) = &self.worker else { return };
        let output = match worker.rx.try_recv() {
            Ok(out) => out,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.close_browser();
                self.error("Браузерный сеанс завершился.");
                return;
            }
        };
        if output.id == 0 {
            self.close_browser();
            if let Err(message) = output.data {
                self.error(message);
            }
            return;
        }
        if self.busy.take() != Some(output.id) {
            // Different work could never mutate this visible browser state.
            self.close_browser();
            return;
        }
        match output.data {
            Ok(view) => self.view = Some(view),
            Err(error) => {
                self.view = None;
                self.find_open = false;
                self.error(error);
            }
        }
    }

    fn confirm(&mut self, ctx: &Context, proposal: u64, search: bool) {
        let Some(p) = self.proposal.take() else {
            return;
        };
        if p.id != proposal || !p.fresh() || !ctx.input(|i| i.focused) {
            self.error("Действие не подтверждено. Повторите выбор.");
            return;
        }
        match p.action {
            Reviewed::Search(query) if search => {
                self.view = None;
                self.search_query = query.clone();
                self.find_open = false;
                self.start(ctx, Action::Search(query));
            }
            Reviewed::Open {
                snapshot, result, ..
            } if !search => {
                self.find_open = false;
                self.start(
                    ctx,
                    Action::OpenResult {
                        snapshot,
                        id: result,
                    },
                );
            }
            _ => self.error("Действие отменено."),
        }
    }

    fn intent(&mut self, ctx: &Context, intent: BrowserIntent) {
        match intent {
            BrowserIntent::RequestSearch(query) => self.request_search(query),
            BrowserIntent::ConfirmSearch(id) => self.confirm(ctx, id, true),
            BrowserIntent::ReviewOpen { generation, id } => {
                if self.busy.is_some() {
                    return;
                }
                let candidate = self
                    .view
                    .as_ref()
                    .filter(|view| view.snapshot == generation)
                    .and_then(|view| view.results.iter().find(|row| row.id == id))
                    .cloned();
                if let Some(candidate) = candidate {
                    self.propose(Reviewed::Open {
                        snapshot: generation,
                        result: id,
                        title: candidate.title,
                        origin: candidate.host,
                        destination: candidate.url,
                    });
                } else {
                    self.error("Список результатов изменился. Откройте поиск снова.");
                }
            }
            BrowserIntent::ConfirmOpen(id) => self.confirm(ctx, id, false),
            BrowserIntent::CancelReview { proposal } => {
                if self.proposal.as_ref().is_some_and(|p| p.id == proposal) {
                    self.proposal = None;
                }
            }
            BrowserIntent::ShowFind => {
                if self.view.as_ref().is_some_and(|v| v.url.is_some()) && self.busy.is_none() {
                    self.find_open = true;
                    self.error = None;
                }
            }
            BrowserIntent::RequestFind { tab_id, text } => {
                if self.find_open
                    && self
                        .view
                        .as_ref()
                        .is_some_and(|v| v.snapshot == tab_id && v.url.is_some())
                {
                    if let Some(text) = clean_input(&text) {
                        self.start(ctx, Action::Find(text));
                    }
                }
            }
            BrowserIntent::Back => {
                if self.error.take().is_some() {
                    return;
                }
                if self.find_open {
                    self.find_open = false;
                } else if self.view.as_ref().is_some_and(|v| v.can_go_back) {
                    self.start(ctx, Action::Back);
                }
            }
            BrowserIntent::Close => self.close_browser(),
            BrowserIntent::Stop { operation } => {
                if self.busy == Some(operation) {
                    self.close_browser();
                }
            }
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, region: Rect, skin: Skin) {
        let b = centered(
            region.center(),
            (region.width() - 44.).min(760.),
            (region.height() - 24.).min(670.),
        );
        let url = self
            .view
            .as_ref()
            .and_then(|v| v.url.as_deref())
            .and_then(|url| url::Url::parse(url).ok());
        let host = url
            .as_ref()
            .and_then(url::Url::host_str)
            .unwrap_or_default();
        let tab = self
            .view
            .as_ref()
            .filter(|_| !host.is_empty())
            .map(|v| TabView {
                id: v.snapshot,
                title: host,
                origin: host,
            });
        let rows: Vec<_> = self
            .view
            .as_ref()
            .into_iter()
            .flat_map(|v| v.results.iter())
            .map(|r| ResultRow {
                id: r.id,
                title: &r.title,
                origin: &r.host,
            })
            .collect();
        let view = if let Some(operation) = self.busy {
            PanelView::Busy {
                operation,
                message: "Работаю в отдельном окне Chromium…",
            }
        } else if let Some(error) = &self.error {
            PanelView::Error { message: error }
        } else if let Some(proposal) = &self.proposal {
            match &proposal.action {
                Reviewed::Search(query) => PanelView::ReviewSearch {
                    proposal: proposal.id,
                    origin: SEARCH_ORIGIN,
                    query,
                },
                Reviewed::Open {
                    title,
                    origin,
                    destination,
                    ..
                } => PanelView::ReviewOpen {
                    proposal: proposal.id,
                    title,
                    origin,
                    destination,
                },
            }
        } else if let Some(tab) = tab.filter(|_| self.find_open) {
            let matches = self
                .view
                .as_ref()
                .and_then(|v| v.find.as_ref())
                .map(|f| FindMatches {
                    total: f.count as usize,
                    current: None,
                    truncated: f.truncated,
                });
            PanelView::Find { tab, matches }
        } else if let Some(v) = self
            .view
            .as_ref()
            .filter(|_| !rows.is_empty() || host == "html.duckduckgo.com")
        {
            PanelView::Results {
                generation: v.snapshot,
                origin: SEARCH_ORIGIN,
                query: &self.search_query,
                items: &rows,
                tab,
            }
        } else {
            PanelView::Idle { tab }
        };
        if let Some(intent) = browser_panel(ui, b, skin, view, &mut self.draft) {
            self.intent(ui.ctx(), intent);
        }
    }
}

impl Desk {
    pub(super) fn open_browser_panel(&mut self) {
        if self.demo || self.work.is_some() || self.review.is_some() {
            return;
        }
        self.close_settings();
        self.forget_frame();
        self.browser.open = true;
        self.browser.capable = crate::browser_transport::available();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_and_cancellation_have_no_transport() {
        let mut b = Browser::new();
        b.open = true;
        b.capable = true;
        b.request_search("Rust".into());
        let id = b.proposal.as_ref().unwrap().id;
        assert!(b.worker.is_none() && b.busy.is_none());
        let ctx = Context::default();
        b.intent(&ctx, BrowserIntent::CancelReview { proposal: id });
        assert!(b.proposal.is_none() && b.worker.is_none() && b.busy.is_none());
        b.request_search("Cinnamon".into());
        // A delayed approval for the cancelled "Rust" request cannot start
        // either the old operation or the newly prepared query.
        b.confirm(&ctx, id, true);
        assert!(b.proposal.is_none() && b.worker.is_none() && b.busy.is_none());
    }

    #[test]
    fn invalid_or_local_looking_secrets_do_not_create_empty_proposals() {
        let mut b = Browser::new();
        b.open = true;
        b.capable = true;
        for s in [" ", "abc\ndef", "\u{202e}safe.example"] {
            b.request_search(s.into());
            assert!(b.proposal.is_none());
            assert!(b.worker.is_none());
        }
    }

    #[test]
    fn search_command_preserves_query_and_rejects_other_routes() {
        assert_eq!(
            search_command("Найди в интернете Rust GTK").as_deref(),
            Some("Rust GTK")
        );
        assert_eq!(search_command("Открой сайт Rust"), None);
        assert!(search_command("найди в интернете раз\nдва").is_none());
    }
}
