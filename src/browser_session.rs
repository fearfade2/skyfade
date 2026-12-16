//! One isolated browser tab: reviewed search, listed result, back and find.
//! The caller owns a freshly launched native pipe; no discovery of existing
//! browsers, open tabs, extension contexts or previous user profiles.
//! Web content is data. The only two scripts are fixed isolated-world reads.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, RecvTimeoutError},
};
use std::time::{Duration, Instant, SystemTime};
use url::{Host, Url};

pub(crate) const SEARCH_ORIGIN: &str = "https://html.duckduckgo.com";
const SEARCH_PAGE: &str = "https://html.duckduckgo.com/html/";
const SEARCH_HOST: &str = "html.duckduckgo.com";
const MAX_WIRE: usize = 256 * 1024;
const MAX_SEND: usize = 64 * 1024;
const MAX_URL: usize = 2400;
const MAX_RESULT_URL: usize = 1024;
const MAX_RESULTS: usize = 12;
const MAX_HISTORY: usize = 20;
const MAX_EVENTS: usize = 192;
const MAX_AUX: usize = 48;
const BOOT: Duration = Duration::from_secs(8);
const REQUEST: Duration = Duration::from_secs(12);
const REVIEW_TTL: Duration = Duration::from_secs(25);
const PUMP: Duration = Duration::from_millis(450);
const CLOSED: &str = "Управляемая вкладка закрыта.";
const PROTOCOL: &str = "Браузер вернул неожиданный ответ. Откройте новую сессию.";
const CHANGED: &str = "Вкладка или список изменились. Подготовьте действие заново.";
const ACCESS: &str =
    "Поддерживаются только проверяемые публичные HTTPS-страницы без перенаправлений.";
const TIMED_OUT: &str = "Браузер не ответил вовремя. Сессия закрыта.";
const STOPPED: &str = "Действие отменено.";
const DNS: &str = "Не удалось подтвердить публичный адрес сайта.";
const NAV_FAILED: &str = "Страница не открылась в этой сессии.";
const NO_BACK: &str = "Нет предыдущей страницы этой сессии.";
const NO_PAGE: &str = "Сначала откройте страницу или выполните поиск.";
const NO_REVIEW: &str = "Нет действующего подтверждения.";

pub(crate) trait Transport: Send {
    /// One UTF-8 CDP JSON message, without delimiter. Transport is responsible
    /// for the framing, bounded I/O, cancellation and ownership of the child.
    fn send(
        &mut self,
        request: &[u8],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(), String>;
    fn recv(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Vec<u8>, String>;
    fn stop(&mut self);
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum Action {
    Search(String),
    OpenResult { snapshot: u64, id: u64 },
    Back,
    Find(String),
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct BrowserResult {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) host: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FindResult {
    pub(crate) count: u32,
    pub(crate) truncated: bool,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct BrowserView {
    pub(crate) url: Option<String>,
    pub(crate) snapshot: u64,
    pub(crate) results: Vec<BrowserResult>,
    pub(crate) can_go_back: bool,
    pub(crate) find: Option<FindResult>,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Review {
    pub(crate) id: u64,
    pub(crate) label: String,
    pub(crate) detail: String,
}

impl std::fmt::Debug for Action {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Search(_) => "Search(<redacted>)",
            Self::OpenResult { .. } => "OpenResult",
            Self::Back => "Back",
            Self::Find(_) => "Find(<redacted>)",
        })
    }
}
impl std::fmt::Debug for BrowserResult {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("BrowserResult")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for BrowserView {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("BrowserView")
            .field("snapshot", &self.snapshot)
            .field("results_count", &self.results.len())
            .field("can_go_back", &self.can_go_back)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for Review {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Review")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

struct Pending {
    id: u64,
    current: String,
    revision: u64,
    action: Reviewed,
    monotonic: Instant,
    wall: SystemTime,
}

impl Pending {
    fn fresh(&self) -> bool {
        Instant::now()
            .checked_duration_since(self.monotonic)
            .is_some_and(|age| age < REVIEW_TTL)
            && SystemTime::now()
                .duration_since(self.wall)
                .is_ok_and(|age| age < REVIEW_TTL)
    }
}

enum Reviewed {
    Search(Url),
    Open(BrowserResult, Url),
    Back(Url),
    Find(String),
}

fn counter() -> Result<u64, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut id = NEXT.load(Ordering::Relaxed);
    loop {
        let next = id.checked_add(1).ok_or(CLOSED)?;
        match NEXT.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Ok(id),
            Err(actual) => id = actual,
        }
    }
}

#[derive(Clone, Copy)]
struct Budget<'a> {
    deadline: Instant,
    cancel: &'a AtomicBool,
}

impl<'a> Budget<'a> {
    fn new(total: Duration, cancel: &'a AtomicBool) -> Result<Self, String> {
        let budget = Self {
            deadline: Instant::now().checked_add(total).ok_or(TIMED_OUT)?,
            cancel,
        };
        budget.check()?;
        Ok(budget)
    }

    fn check(self) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            Err(STOPPED.into())
        } else if Instant::now() >= self.deadline {
            Err(TIMED_OUT.into())
        } else {
            Ok(())
        }
    }

    fn sleep(self, idle: Duration) -> Result<(), String> {
        self.check()?;
        std::thread::sleep(idle.min(self.deadline.saturating_duration_since(Instant::now())));
        self.check()
    }
}

type DnsCheck = fn(&str, Budget<'_>) -> Result<(), String>;

fn text_input(text: &str, max: usize) -> Result<(), String> {
    if text.len() > max * 4
        || text.chars().take(max + 1).count() > max
        || text.trim().is_empty()
        || !text.chars().all(crate::core::is_reviewable)
    {
        Err(format!("Введите одну читаемую строку до {max} символов."))
    } else {
        Ok(())
    }
}

fn search_url(query: &str) -> Result<Url, String> {
    text_input(query, 180)?;
    let mut url = Url::parse(SEARCH_PAGE).map_err(|_| ACCESS)?;
    url.query_pairs_mut().append_pair("q", query);
    Ok(url)
}

fn domain_allowed(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    (1..=253).contains(&host.len())
        && suffix.len() >= 2
        && suffix.bytes().all(|c| c.is_ascii_lowercase())
        && !matches!(
            suffix,
            "localhost"
                | "local"
                | "localdomain"
                | "internal"
                | "lan"
                | "home"
                | "arpa"
                | "onion"
                | "invalid"
                | "test"
                | "example"
                | "corp"
                | "intranet"
        )
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && !label.starts_with("xn--")
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

fn basic_url(s: &str) -> Result<Url, String> {
    if s.len() > MAX_URL
        || !s.is_ascii()
        || !s.starts_with("https://")
        || s.bytes().any(|b| !b.is_ascii_graphic() || b == b'\\')
    {
        return Err(ACCESS.into());
    }
    let authority = s[8..].split(['/', '?', '#']).next().ok_or(ACCESS)?;
    if !domain_allowed(authority) {
        return Err(ACCESS.into());
    }
    let u = Url::parse(s).map_err(|_| ACCESS)?;
    let missing_root = s.len() == 8 + authority.len() && u.path() == "/";
    if u.host() != Some(Host::Domain(authority))
        || (u.as_str() != s && !missing_root)
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
        || u.fragment().is_some()
    {
        return Err(ACCESS.into());
    }
    // No ambiguous escaped separators, NUL or line breaks in the raw URL.
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'%' {
            let code =
                std::str::from_utf8(bytes.get(i + 1..i + 3).ok_or(ACCESS)?).map_err(|_| ACCESS)?;
            let n = u8::from_str_radix(code, 16).map_err(|_| ACCESS)?;
            if n.is_ascii_control() || matches!(n, b'\\') {
                return Err(ACCESS.into());
            }
        }
    }
    Ok(u)
}

fn public_result(raw: &str) -> Result<Url, String> {
    if raw.len() > MAX_RESULT_URL {
        return Err(ACCESS.into());
    }
    let input = basic_url(raw)?;
    let u = if input.host_str() == Some("duckduckgo.com") && input.path() == "/l/" {
        // Decode the exact documented shape observed in the non-JS search
        // page, never visit the redirector or guess another redirect format.
        let mut target = None;
        let mut tag = false;
        for (k, v) in input.query_pairs() {
            match k.as_ref() {
                "uddg" if target.is_none() => target = Some(basic_url(&v)?),
                "rut" if !tag && v.len() <= 128 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    tag = true;
                }
                _ => return Err(ACCESS.into()),
            }
        }
        target.ok_or(ACCESS)?
    } else {
        input
    };
    let path = u.path().to_ascii_lowercase();
    let host = u.host_str().ok_or(ACCESS)?;
    // Reject obvious authentication, cross-origin forwarding, click
    // tracking and download endpoints. No URL is fetched for discovery.
    if host == SEARCH_HOST
        || host == "duckduckgo.com"
        || path.split('/').any(|p| {
            matches!(
                p,
                "login"
                    | "logout"
                    | "signin"
                    | "sign-in"
                    | "signout"
                    | "oauth"
                    | "oauth2"
                    | "authorize"
                    | "redirect"
                    | "redir"
                    | "download"
                    | "downloads"
            )
        })
        || [
            ".zip",
            ".msi",
            ".exe",
            ".deb",
            ".appimage",
            ".apk",
            ".dmg",
            ".iso",
            ".pdf",
            ".gz",
            ".7z",
            ".js",
            ".wasm",
            ".sh",
        ]
        .iter()
        .any(|ext| path.ends_with(ext))
        || u.query_pairs().any(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "token"
                    | "key"
                    | "api_key"
                    | "access_token"
                    | "session"
                    | "password"
                    | "code"
                    | "redirect"
                    | "redirect_uri"
                    | "next"
                    | "url"
                    | "uddg"
            )
        })
    {
        return Err(ACCESS.into());
    }
    Ok(u)
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => !matches!(
            a.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(a) => {
            let [first, second, ..] = a.segments();
            (0x2000..=0x3fff).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

/// A bounded DNS preflight, only for the already approved host. This blocks
/// known special-use results at inspection time. Chromium resolves itself;
/// this is NOT pinning or a defence against a DNS rebind between lookups.
fn check_dns(host: &str, budget: Budget<'_>) -> Result<(), String> {
    budget.check()?;
    static ACTIVE_DNS: AtomicBool = AtomicBool::new(false);
    struct Lease;
    impl Drop for Lease {
        fn drop(&mut self) {
            ACTIVE_DNS.store(false, Ordering::Release);
        }
    }
    ACTIVE_DNS
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .map_err(|_| DNS)?;
    let lease = Lease;
    let host = format!("{host}.");
    let timeout = budget.deadline.min(Instant::now() + Duration::from_secs(2));
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("skyfade-browser-dns".into())
        .spawn(move || {
            let _lease = lease;
            let good = (host.as_str(), 443)
                .to_socket_addrs()
                .is_ok_and(|addresses| {
                    let mut count = 0;
                    let public = addresses.take(65).all(|a| {
                        count += 1;
                        public_ip(a.ip())
                    });
                    public && (1..=64).contains(&count)
                });
            let _ = send.try_send(good);
        })
        .map_err(|_| DNS)?;
    loop {
        budget.check()?;
        let left = timeout.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(DNS.into());
        }
        match receive.recv_timeout(left.min(Duration::from_millis(25))) {
            Ok(true) => return budget.check(),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => return Err(DNS.into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

// There is no expression string from an app, a model, a result or the user.
const READ_RESULTS: &str = r#"(() => {
  const anchors = document.getElementsByClassName("result__a");
  const rows = [];
  for (let i = 0; i < Math.min(anchors.length, 32); i++) {
    const a = anchors[i];
    if (a.tagName === "A" && typeof a.href === "string" && a.href.length <= 1024) {
      rows.push({title:(a.textContent || "").slice(0,256), href:a.href});
    }
  }
  return {url:location.href, ready:document.readyState !== "loading", rows};
})()"#;

const PAGE_READY: &str =
    r#"({url:location.href,ready:document.readyState !== "loading" && !!document.body})"#;

const FIND_TEXT: &str = r#"function(needle) {
  const raw = document.body ? document.body.innerText : "";
  const text = raw.slice(0, 131072).toLowerCase();
  needle = needle.toLowerCase();
  let at = 0, count = 0;
  while (count < 1000 && needle.length && (at = text.indexOf(needle, at)) !== -1) {
    count++; at += needle.length;
  }
  return {url:location.href, count, truncated:raw.length > 131072 || count === 1000};
}"#;

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| PROTOCOL.into())
}

fn opaque_id(v: &Value, key: &str) -> Result<String, String> {
    let id = field(v, key)?;
    if !(1..=128).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err(PROTOCOL.into());
    }
    Ok(id.into())
}

/// Grant exactly one main-frame GET to the reviewed URL. Cross-origin
/// subresources, scripts, XHR, forms, downloads and all redirects are denied
/// before dispatch. Same-origin passive image/style/font loads are bounded.
enum Gate {
    Closed,
    Navigation {
        url: Url,
        seen_document: bool,
        passive: usize,
    },
}

impl Gate {
    fn approve(&mut self, data: &Value, frame: &str) -> bool {
        let Self::Navigation {
            url,
            seen_document,
            passive,
        } = self
        else {
            return false;
        };
        let request = &data["request"];
        let method = request["method"].as_str();
        if !matches!(method, Some("GET" | "HEAD"))
            || data["frameId"].as_str() != Some(frame)
            || data.get("redirectedRequestId").is_some()
            || request.get("postData").is_some()
            || request.get("postDataEntries").is_some()
            || request["hasPostData"].as_bool() == Some(true)
        {
            return false;
        }
        let Some(raw) = request["url"].as_str() else {
            return false;
        };
        let Ok(dest) = basic_url(raw) else {
            return false;
        };
        match data["resourceType"].as_str() {
            Some("Document") if !*seen_document && method == Some("GET") && dest == *url => {
                *seen_document = true;
                true
            }
            Some("Stylesheet" | "Image" | "Font")
                if *seen_document && *passive < 32 && dest.origin() == url.origin() =>
            {
                *passive += 1;
                true
            }
            _ => false,
        }
    }
}

pub(crate) struct BrowserSession {
    pipe: Box<dyn Transport>,
    target_id: String,
    session_id: String,
    frame_id: String,
    current: String,
    history: Vec<Url>,
    view: BrowserView,
    pending: Option<Pending>,
    revision: u64,
    next_wire: u64,
    aux: BTreeMap<u64, String>,
    dns: DnsCheck,
    closed: bool,
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        self.stop();
    }
}

impl BrowserSession {
    pub(crate) fn start(
        pipe: impl Transport + 'static,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::start_checked(pipe, cancel, check_dns)
    }

    fn start_checked(
        pipe: impl Transport + 'static,
        cancel: &AtomicBool,
        dns: DnsCheck,
    ) -> Result<Self, String> {
        let mut session = Self {
            pipe: Box::new(pipe),
            target_id: String::new(),
            session_id: String::new(),
            frame_id: String::new(),
            current: "about:blank".into(),
            history: Vec::new(),
            view: BrowserView::default(),
            pending: None,
            revision: counter()?,
            next_wire: 1,
            aux: BTreeMap::new(),
            dns,
            closed: false,
        };
        let budget = Budget::new(BOOT, cancel)?;
        let mut closed = Gate::Closed;
        let targets = session.rpc(false, "Target.getTargets", json!({}), budget, &mut closed)?;
        let infos = targets["targetInfos"].as_array().ok_or(PROTOCOL)?;
        // A fresh profile has one blank page. Never select by title or
        // search another target if this one is missing or ambiguous.
        let mut pages = infos.iter().filter(|v| v["type"].as_str() == Some("page"));
        let page = pages.next().ok_or(PROTOCOL)?;
        if pages.next().is_some()
            || field(page, "url")? != "about:blank"
            || page["attached"].as_bool() != Some(false)
        {
            return Err(PROTOCOL.into());
        }
        session.target_id = opaque_id(page, "targetId")?;
        let attached = session.rpc(
            false,
            "Target.attachToTarget",
            json!({"targetId":session.target_id,"flatten":true}),
            budget,
            &mut closed,
        )?;
        session.session_id = opaque_id(&attached, "sessionId")?;

        session.rpc(
            false,
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny","eventsEnabled":false}),
            budget,
            &mut closed,
        )?;
        session.rpc(true, "Page.enable", json!({}), budget, &mut closed)?;
        session.rpc(
            true,
            "Emulation.setScriptExecutionDisabled",
            json!({"value":true}),
            budget,
            &mut closed,
        )?;
        session.rpc(
            true,
            "Network.setBypassServiceWorker",
            json!({"bypass":true}),
            budget,
            &mut closed,
        )?;
        session.rpc(
            true,
            "Fetch.enable",
            json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}],"handleAuthRequests":true}),
            budget,
            &mut closed,
        )?;
        let (frame, url) = session.frame(budget, &mut closed)?;
        if url != "about:blank" {
            return Err(CHANGED.into());
        }
        session.frame_id = frame;
        Ok(session)
    }

    pub(crate) fn view(&self) -> &BrowserView {
        &self.view
    }

    pub(crate) fn prepare(&mut self, action: Action) -> Result<Review, String> {
        self.revoke();
        if self.closed {
            return Err(CLOSED.into());
        }
        let (action, label, detail) = match action {
            Action::Search(q) => {
                let url = search_url(&q)?;
                (
                    Reviewed::Search(url),
                    "Поиск в DuckDuckGo".to_owned(),
                    format!("→ {SEARCH_ORIGIN}\n{q}"),
                )
            }
            Action::OpenResult { snapshot, id } => {
                if snapshot == 0 || snapshot != self.view.snapshot {
                    return Err(CHANGED.into());
                }
                let row = self
                    .view
                    .results
                    .iter()
                    .find(|r| r.id == id)
                    .ok_or(CHANGED)?
                    .clone();
                let url = public_result(&row.url)?;
                let detail = format!("{}\n{}", row.title, row.url);
                (Reviewed::Open(row, url), "Открыть результат".into(), detail)
            }
            Action::Back => {
                let previous = self.history.last().ok_or(NO_BACK)?.clone();
                let detail = previous.as_str().to_owned();
                (Reviewed::Back(previous), "Назад".into(), detail)
            }
            Action::Find(s) => {
                if self.view.url.is_none() {
                    return Err(NO_PAGE.into());
                }
                text_input(&s, 96)?;
                (
                    Reviewed::Find(s.clone()),
                    "Найти текст на странице".into(),
                    s,
                )
            }
        };
        let id = counter()?;
        self.pending = Some(Pending {
            id,
            current: self.current.clone(),
            revision: self.revision,
            action,
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        });
        Ok(Review { id, label, detail })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    pub(crate) fn revoke(&mut self) {
        self.pending = None;
    }

    pub(crate) fn stop(&mut self) {
        self.revoke();
        if !self.closed {
            self.closed = true;
            self.pipe.stop();
            self.view = BrowserView::default();
            self.history.clear();
            self.aux.clear();
        }
    }

    /// Optional worker-only idle barrier. No network request is permitted;
    /// queued browser fetches are explicitly rejected before returning.
    pub(crate) fn pump(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        if self.closed {
            return Err(CLOSED.into());
        }
        let result = Budget::new(PUMP, cancel).and_then(|b| {
            self.verify_owner(b)?;
            self.verify_current(b)
        });
        if result.is_err() {
            self.stop();
        }
        result
    }

    pub(crate) fn approve(&mut self, id: u64, cancel: &AtomicBool) -> Result<BrowserView, String> {
        let pending = self.pending.take().ok_or(NO_REVIEW)?;
        if self.closed
            || pending.id != id
            || !pending.fresh()
            || pending.current != self.current
            || pending.revision != self.revision
        {
            return Err(NO_REVIEW.into());
        }
        let budget = Budget::new(REQUEST, cancel)?;
        let result = self.approved(pending, budget);
        if result.is_err() {
            // Leave no uncertain control state, redirected tab or queued
            // operation to be reused. No auto-reopen/automatic retry.
            self.stop();
        }
        result
    }

    fn approved(&mut self, pending: Pending, budget: Budget<'_>) -> Result<BrowserView, String> {
        self.verify_owner(budget)?;
        self.verify_current(budget)?;
        match pending.action {
            Reviewed::Find(ref needle) => {
                if !pending.fresh() {
                    return Err(NO_REVIEW.into());
                }
                self.view.find = Some(self.find(needle, budget)?);
            }
            Reviewed::Back(ref url) => {
                (self.dns)(url.host_str().ok_or(ACCESS)?, budget)?;
                self.verify_current(budget)?;
                if !pending.fresh() {
                    return Err(NO_REVIEW.into());
                }
                self.navigate(url, budget)?;
                self.history.pop();
                self.publish(url, budget)?;
            }
            Reviewed::Search(ref url) | Reviewed::Open(_, ref url) => {
                (self.dns)(url.host_str().ok_or(ACCESS)?, budget)?;
                self.verify_current(budget)?;
                if let Reviewed::Open(ref row, _) = pending.action {
                    // Verify the exact displayed tuple (not DOM order) one
                    // last time in the actual original search document.
                    let snapshot = self.results(budget)?;
                    if !snapshot
                        .iter()
                        .any(|r| r.url == row.url && r.title == row.title)
                    {
                        return Err(CHANGED.into());
                    }
                }
                if !pending.fresh() {
                    return Err(NO_REVIEW.into());
                }
                let old = self.view.url.as_ref().map(|s| basic_url(s)).transpose()?;
                self.navigate(url, budget)?;
                if let Some(old) = old.filter(|old| old != url) {
                    if self.history.len() >= MAX_HISTORY {
                        self.history.remove(0);
                    }
                    self.history.push(old);
                }
                self.publish(url, budget)?;
            }
        }
        self.revision = counter()?;
        Ok(self.view.clone())
    }

    fn verify_owner(&mut self, budget: Budget<'_>) -> Result<(), String> {
        let listing = self.rpc(
            false,
            "Target.getTargets",
            json!({}),
            budget,
            &mut Gate::Closed,
        )?;
        let infos = listing["targetInfos"].as_array().ok_or(PROTOCOL)?;
        let mut pages = infos.iter().filter(|v| v["type"].as_str() == Some("page"));
        let page = pages.next().ok_or(CHANGED)?;
        if pages.next().is_some()
            || page["targetId"].as_str() != Some(self.target_id.as_str())
            || page["attached"].as_bool() != Some(true)
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn verify_current(&mut self, budget: Budget<'_>) -> Result<(), String> {
        let (frame, url) = self.frame(budget, &mut Gate::Closed)?;
        if frame != self.frame_id || url != self.current {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn frame(&mut self, b: Budget<'_>, gate: &mut Gate) -> Result<(String, String), String> {
        let got = self.rpc(true, "Page.getFrameTree", json!({}), b, gate)?;
        let tree = &got["frameTree"];
        if tree
            .get("childFrames")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(CHANGED.into());
        }
        let frame = &tree["frame"];
        let id = opaque_id(frame, "id")?;
        let raw = field(frame, "url")?;
        let url = if raw == "about:blank" {
            raw.to_owned()
        } else {
            basic_url(raw)?.to_string()
        };
        Ok((id, url))
    }

    fn navigate(&mut self, url: &Url, budget: Budget<'_>) -> Result<(), String> {
        let previous = self.current.clone();
        let mut gate = Gate::Navigation {
            url: url.clone(),
            seen_document: false,
            passive: 0,
        };
        let got = self.rpc(
            true,
            "Page.navigate",
            json!({"url":url.as_str(),"frameId":self.frame_id,"referrerPolicy":"noReferrer","transitionType":"typed"}),
            budget,
            &mut gate,
        )?;
        if got["frameId"].as_str() != Some(self.frame_id.as_str())
            || got.get("errorText").is_some()
            || got["isDownload"].as_bool() == Some(true)
        {
            return Err(NAV_FAILED.into());
        }
        for _ in 0..96 {
            let (id, current) = self.frame(budget, &mut gate)?;
            if id != self.frame_id || (current != previous && current != url.as_str()) {
                return Err(CHANGED.into());
            }
            if current == url.as_str() {
                // A reload to the current URL must really have traversed
                // the one reviewed document gate, not stale cached state.
                if matches!(
                    gate,
                    Gate::Navigation {
                        seen_document: true,
                        ..
                    }
                ) {
                    self.current = current;
                    return Ok(());
                }
            }
            budget.sleep(Duration::from_millis(60))?;
        }
        Err(TIMED_OUT.into())
    }

    fn publish(&mut self, page: &Url, budget: Budget<'_>) -> Result<(), String> {
        self.verify_current(budget)?;
        let results = if page.host_str() == Some(SEARCH_HOST) && page.path() == "/html/" {
            self.results(budget)?
        } else {
            self.wait_ready(budget)?;
            Vec::new()
        };
        self.view = BrowserView {
            url: Some(page.to_string()),
            snapshot: counter()?,
            results,
            can_go_back: !self.history.is_empty(),
            find: None,
        };
        Ok(())
    }

    fn wait_ready(&mut self, budget: Budget<'_>) -> Result<(), String> {
        for _ in 0..24 {
            let context = self.context(budget)?;
            let output = self.rpc(
                true,
                "Runtime.evaluate",
                json!({"expression":PAGE_READY,"contextId":context,"returnByValue":true,
                    "awaitPromise":false,"userGesture":false,"timeout":750}),
                budget,
                &mut Gate::Closed,
            )?;
            let value = self.observed(output, budget)?;
            if value["ready"].as_bool().ok_or(PROTOCOL)? {
                return Ok(());
            }
            budget.sleep(Duration::from_millis(45))?;
        }
        Err(TIMED_OUT.into())
    }

    fn context(&mut self, budget: Budget<'_>) -> Result<i64, String> {
        self.verify_current(budget)?;
        let output = self.rpc(
            true,
            "Page.createIsolatedWorld",
            json!({"frameId":self.frame_id,"worldName":"skyfade-read-v1","grantUniveralAccess":false}),
            budget,
            &mut Gate::Closed,
        )?;
        output["executionContextId"]
            .as_i64()
            .filter(|&v| v > 0)
            .ok_or_else(|| PROTOCOL.into())
    }

    fn observed(&mut self, output: Value, b: Budget<'_>) -> Result<Value, String> {
        if output.get("exceptionDetails").is_some() {
            return Err(PROTOCOL.into());
        }
        let value = output.pointer("/result/value").ok_or(PROTOCOL)?.clone();
        if value["url"].as_str() != Some(self.current.as_str()) {
            return Err(CHANGED.into());
        }
        self.verify_current(b)?;
        Ok(value)
    }

    fn results(&mut self, budget: Budget<'_>) -> Result<Vec<BrowserResult>, String> {
        let checked = basic_url(&self.current)?;
        if checked.host_str() != Some(SEARCH_HOST) || checked.path() != "/html/" {
            return Err(CHANGED.into());
        }
        let mut ready = None;
        for _ in 0..24 {
            let context = self.context(budget)?;
            let output = self.rpc(
                true,
                "Runtime.evaluate",
                json!({"expression":READ_RESULTS,"contextId":context,"returnByValue":true,
                    "awaitPromise":false,"userGesture":false,"timeout":750}),
                budget,
                &mut Gate::Closed,
            )?;
            let value = self.observed(output, budget)?;
            if value["ready"].as_bool().ok_or(PROTOCOL)? {
                ready = Some(value);
                break;
            }
            budget.sleep(Duration::from_millis(45))?;
        }
        let value = ready.ok_or(TIMED_OUT)?;
        let rows = value["rows"]
            .as_array()
            .filter(|r| r.len() <= 32)
            .ok_or(PROTOCOL)?;
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for row in rows {
            let (Some(name), Some(link)) = (row["title"].as_str(), row["href"].as_str()) else {
                continue;
            };
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if text_input(&name, 180).is_err() {
                continue;
            }
            let Ok(link) = public_result(link) else {
                continue;
            };
            let host = link.host_str().ok_or(ACCESS)?.to_owned();
            let url = link.to_string();
            if seen.insert(url.clone()) {
                out.push(BrowserResult {
                    id: out.len() as u64 + 1,
                    title: name,
                    url,
                    host,
                });
                if out.len() == MAX_RESULTS {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn find(&mut self, needle: &str, budget: Budget<'_>) -> Result<FindResult, String> {
        let context = self.context(budget)?;
        let output = self.rpc(
            true, "Runtime.callFunctionOn",
            json!({"functionDeclaration":FIND_TEXT,"executionContextId":context,
                "arguments":[{"value":needle}],"returnByValue":true,"awaitPromise":false,"userGesture":false}),
            budget,
            &mut Gate::Closed,
        )?;
        let value = self.observed(output, budget)?;
        let count = value["count"]
            .as_u64()
            .filter(|&n| n <= 1000)
            .ok_or(PROTOCOL)?;
        let truncated = value["truncated"].as_bool().ok_or(PROTOCOL)?;
        Ok(FindResult {
            count: count as u32,
            truncated,
        })
    }

    fn wire(
        &mut self,
        method: &'static str,
        params: Value,
        session: Option<&str>,
        b: Budget<'_>,
    ) -> Result<u64, String> {
        b.check()?;
        let id = self.next_wire;
        self.next_wire = id.checked_add(1).ok_or(CLOSED)?;
        let mut request = json!({"id":id,"method":method,"params":params});
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        let bytes = serde_json::to_vec(&request).map_err(|_| PROTOCOL)?;
        if bytes.len() > MAX_SEND {
            return Err(PROTOCOL.into());
        }
        self.pipe.send(&bytes, b.deadline, b.cancel)?;
        Ok(id)
    }

    fn rpc(
        &mut self,
        scoped: bool,
        method: &'static str,
        params: Value,
        b: Budget<'_>,
        gate: &mut Gate,
    ) -> Result<Value, String> {
        let session = scoped.then(|| self.session_id.clone());
        let waiting = self.wire(method, params, session.as_deref(), b)?;
        for _ in 0..MAX_EVENTS {
            b.check()?;
            let packet = self.pipe.recv(b.deadline, b.cancel)?;
            if packet.len() > MAX_WIRE || packet.contains(&0) {
                return Err(PROTOCOL.into());
            }
            let msg: Value = serde_json::from_slice(&packet).map_err(|_| PROTOCOL)?;
            let scope = msg["sessionId"].as_str();
            if let Some(id) = msg["id"].as_u64() {
                let result = msg
                    .get("result")
                    .filter(|v| v.is_object())
                    .ok_or(PROTOCOL)?;
                if msg.get("error").is_some() {
                    return Err(PROTOCOL.into());
                }
                if id == waiting && scope == session.as_deref() {
                    return Ok(result.clone());
                }
                if self
                    .aux
                    .remove(&id)
                    .as_deref()
                    .is_none_or(|s| Some(s) != scope)
                {
                    return Err(PROTOCOL.into());
                }
            } else {
                let event = field(&msg, "method")?;
                let data = &msg["params"];
                match event {
                    "Fetch.requestPaused" | "Fetch.authRequired" => {
                        self.fetch_event(event, scope, data, b, gate)?
                    }
                    "Inspector.detached" | "Browser.downloadWillBegin" => {
                        return Err(CHANGED.into())
                    }
                    "Target.detachedFromTarget"
                        if data["sessionId"].as_str() == Some(self.session_id.as_str()) =>
                    {
                        return Err(CHANGED.into());
                    }
                    "Target.targetDestroyed"
                        if data["targetId"].as_str() == Some(self.target_id.as_str()) =>
                    {
                        return Err(CHANGED.into());
                    }
                    _ => {}
                }
            }
        }
        Err(PROTOCOL.into())
    }

    fn fetch_event(
        &mut self,
        event: &str,
        scope: Option<&str>,
        data: &Value,
        b: Budget<'_>,
        gate: &mut Gate,
    ) -> Result<(), String> {
        if self.aux.len() >= MAX_AUX
            || scope != Some(self.session_id.as_str())
            || self.session_id.is_empty()
        {
            return Err(PROTOCOL.into());
        }
        let request = opaque_id(data, "requestId")?;
        let (method, params) = if event == "Fetch.authRequired" {
            (
                "Fetch.continueWithAuth",
                json!({"requestId":request,"authChallengeResponse":{"response":"CancelAuth"}}),
            )
        } else if !self.frame_id.is_empty() && gate.approve(data, &self.frame_id) {
            ("Fetch.continueRequest", json!({"requestId":request}))
        } else {
            (
                "Fetch.failRequest",
                json!({"requestId":request,"errorReason":"BlockedByClient"}),
            )
        };
        let session = self.session_id.clone();
        let id = self.wire(method, params, Some(&session), b)?;
        self.aux.insert(id, session);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    #[derive(Default)]
    struct Fake {
        out: VecDeque<Vec<u8>>,
        requests: Vec<Value>,
        url: String,
        attached: bool,
        second_page: bool,
        unexpected_wire_scope: bool,
        redirect: bool,
        ready_reads: usize,
        awaiting: Option<(u64, String, String)>,
        forced_rows: Option<Value>,
        continued_main: usize,
        stopped: usize,
    }

    impl Fake {
        fn emit(&mut self, value: Value) {
            self.out.push_back(serde_json::to_vec(&value).unwrap());
        }

        fn reply(&mut self, id: u64, session: Option<&str>, result: Value) {
            let mut answer = json!({"id":id,"result":result});
            if let Some(session) = session {
                answer["sessionId"] = json!(session);
            }
            if self.unexpected_wire_scope {
                answer["sessionId"] = json!("foreign-session");
                self.unexpected_wire_scope = false;
            }
            self.emit(answer);
        }

        fn pause(
            &mut self,
            request: &str,
            frame: &str,
            url: &str,
            method: &str,
            resource_type: &str,
            redirected: bool,
        ) {
            let mut data = json!({"requestId":request,"frameId":frame,
                "request":{"url":url,"method":method},"resourceType":resource_type});
            if redirected {
                data["redirectedRequestId"] = json!("old-request");
            }
            self.emit(
                json!({"method":"Fetch.requestPaused","sessionId":"owned-session","params":data}),
            );
        }
    }

    #[derive(Clone)]
    struct Fixture(Arc<Mutex<Fake>>);

    impl Fixture {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Fake {
                url: "about:blank".into(),
                ..Fake::default()
            })))
        }
    }

    impl Transport for Fixture {
        fn send(
            &mut self,
            raw: &[u8],
            _deadline: Instant,
            cancel: &AtomicBool,
        ) -> Result<(), String> {
            assert!(!cancel.load(Ordering::Acquire) && !raw.contains(&0));
            let message: Value = serde_json::from_slice(raw).unwrap();
            let id = message["id"].as_u64().unwrap();
            let mut f = self.0.lock().unwrap();
            assert!(f
                .requests
                .last()
                .is_none_or(|m| m["id"].as_u64().unwrap() < id));
            f.requests.push(message.clone());
            let m = message["method"].as_str().unwrap();
            let p = &message["params"];
            let session = message["sessionId"].as_str();
            match m {
                "Target.getTargets" => {
                    let mut tabs = vec![
                        json!({"targetId":"owned-tab","type":"page","url":f.url,"attached":f.attached}),
                    ];
                    if f.second_page {
                        tabs.push(json!({"targetId":"another","type":"page","url":"about:blank","attached":false}));
                    }
                    assert!(session.is_none());
                    f.reply(id, session, json!({"targetInfos":tabs}));
                }
                "Target.attachToTarget" => {
                    assert!(session.is_none());
                    assert_eq!(*p, json!({"targetId":"owned-tab","flatten":true}));
                    f.attached = true;
                    f.reply(id, session, json!({"sessionId":"owned-session"}));
                }
                "Browser.setDownloadBehavior" => {
                    assert!(session.is_none());
                    assert_eq!(*p, json!({"behavior":"deny","eventsEnabled":false}));
                    f.reply(id, session, json!({}));
                }
                "Page.enable"
                | "Network.setBypassServiceWorker"
                | "Emulation.setScriptExecutionDisabled"
                | "Fetch.enable" => {
                    assert_eq!(session, Some("owned-session"));
                    if m == "Fetch.enable" {
                        assert_eq!(
                            *p,
                            json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}],"handleAuthRequests":true})
                        );
                    }
                    f.reply(id, session, json!({}));
                }
                "Page.getFrameTree" => {
                    assert_eq!(session, Some("owned-session"));
                    let tree = json!({"frameTree":{"frame":{"id":"root-frame","url":f.url}}});
                    f.reply(id, session, tree);
                }
                "Page.navigate" => {
                    assert_eq!(session, Some("owned-session"));
                    assert_eq!(p["frameId"], "root-frame");
                    assert_eq!(p["referrerPolicy"], "noReferrer");
                    assert_eq!(p["transitionType"], "typed");
                    assert!(f.awaiting.is_none());
                    let url = p["url"].as_str().unwrap().to_owned();
                    let req_id = format!("nav-{id}");
                    // In-memory only; none of these fake requests are sent.
                    f.pause(
                        &format!("iframe-{id}"),
                        "other-frame",
                        &url,
                        "GET",
                        "Document",
                        false,
                    );
                    f.pause(
                        &format!("form-{id}"),
                        "root-frame",
                        &url,
                        "POST",
                        "Document",
                        false,
                    );
                    f.pause(
                        &format!("private-{id}"),
                        "root-frame",
                        "https://127.0.0.1/",
                        "GET",
                        "Image",
                        false,
                    );
                    f.pause(&req_id, "root-frame", &url, "GET", "Document", false);
                    f.awaiting = Some((id, url, req_id));
                }
                "Fetch.failRequest" => {
                    assert_eq!(session, Some("owned-session"));
                    assert_eq!(p["errorReason"], "BlockedByClient");
                    let request = p["requestId"].as_str().unwrap();
                    if f.awaiting
                        .as_ref()
                        .is_some_and(|(_, _, active)| request == active)
                    {
                        let (nav, _, _) = f.awaiting.take().unwrap();
                        f.reply(
                            nav,
                            session,
                            json!({"frameId":"root-frame","errorText":"test denial"}),
                        );
                    }
                    f.reply(id, session, json!({}));
                }
                "Fetch.continueRequest" => {
                    assert_eq!(session, Some("owned-session"));
                    let (nav, url, req_id) = f.awaiting.take().unwrap();
                    assert_eq!(*p, json!({"requestId":req_id}));
                    f.continued_main += 1;
                    if f.redirect {
                        let new_request = format!("redirect-{nav}");
                        let redirected = format!(
                            "{}/other",
                            Url::parse(&url).unwrap().origin().ascii_serialization()
                        );
                        f.pause(
                            &new_request,
                            "root-frame",
                            &redirected,
                            "GET",
                            "Document",
                            true,
                        );
                        f.awaiting = Some((nav, redirected, new_request));
                    } else {
                        f.url = url;
                        // Primary response can race aux acknowledgement.
                        f.reply(
                            nav,
                            session,
                            json!({"frameId":"root-frame","loaderId":"stub"}),
                        );
                    }
                    f.reply(id, session, json!({}));
                }
                "Fetch.continueWithAuth" => {
                    assert_eq!(p["authChallengeResponse"]["response"], "CancelAuth");
                    assert!(p["authChallengeResponse"]["username"].is_null());
                    f.reply(id, session, json!({}));
                }
                "Page.createIsolatedWorld" => {
                    assert_eq!(
                        *p,
                        json!({"frameId":"root-frame","worldName":"skyfade-read-v1","grantUniveralAccess":false})
                    );
                    f.reply(id, session, json!({"executionContextId":7}));
                }
                "Runtime.evaluate" => {
                    assert!(p["expression"] == READ_RESULTS || p["expression"] == PAGE_READY);
                    assert_eq!(p["returnByValue"], true);
                    assert_eq!(p["contextId"], 7);
                    let value = json!({
                        "url":f.url,
                        "ready":f.ready_reads==0,
                        "rows":f.forced_rows.clone().unwrap_or_else(||json!([
                            {"title":" One   documentation result ","href":"https://docs.example.org/guide"},
                            {"title":"Duplicate","href":"https://docs.example.org/guide"},
                            {"title":"private","href":"https://127.0.0.1/"},
                            {"title":"wrong shape","href":"https://duckduckgo.com.evil.example.org/l/?uddg=https%3A%2F%2Fdocs.example.org"},
                            {"title":"wrapper result","href":"https://duckduckgo.com/l/?uddg=https%3A%2F%2Fknowledge.example.org%2Fpage&rut=abcdef"},
                            {"title":"invalid\u{202e} title","href":"https://public.example.org/"},
                            {"title":"log in","href":"https://docs.example.org/login"},
                            {"title":"token","href":"https://docs.example.org/page?access_token=not-a-real-key"}
                        ]))
                    });
                    f.ready_reads = f.ready_reads.saturating_sub(1);
                    f.reply(
                        id,
                        session,
                        json!({"result":{"type":"object","value":value}}),
                    );
                }
                "Runtime.callFunctionOn" => {
                    assert_eq!(p["functionDeclaration"], FIND_TEXT);
                    assert_eq!(p["executionContextId"], 7);
                    assert_eq!(p["returnByValue"], true);
                    let value = json!({"url":f.url,"count":3,"truncated":false});
                    f.reply(
                        id,
                        session,
                        json!({"result":{"type":"object","value":value}}),
                    );
                }
                unknown => panic!("unsupported fixture method: {unknown}"),
            }
            Ok(())
        }

        fn recv(&mut self, _deadline: Instant, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
            assert!(!cancel.load(Ordering::Acquire));
            self.0
                .lock()
                .unwrap()
                .out
                .pop_front()
                .ok_or_else(|| "fixture expected an outbound command".into())
        }

        fn stop(&mut self) {
            // Drop on fixture failure must never panic a second time.
            if let Ok(mut f) = self.0.lock() {
                f.stopped += 1;
            }
        }
    }

    fn dns(host: &str, b: Budget<'_>) -> Result<(), String> {
        assert!(matches!(
            host,
            SEARCH_HOST | "docs.example.org" | "knowledge.example.org"
        ));
        b.check()
    }

    fn fake_session(f: &Fixture, cancel: &AtomicBool) -> BrowserSession {
        BrowserSession::start_checked(f.clone(), cancel, dns).unwrap()
    }

    fn search(s: &mut BrowserSession, q: &str, cancel: &AtomicBool) -> BrowserView {
        let r = s.prepare(Action::Search(q.into())).unwrap();
        assert!(r.detail.contains(SEARCH_ORIGIN));
        s.approve(r.id, cancel).unwrap()
    }

    #[test]
    fn search_text_is_url_data_and_unicode_bound_fits_the_wire() {
        let query = " hello &new=bad? # <> и 😀 ";
        let u = search_url(query).unwrap();
        assert_eq!(u.host_str(), Some(SEARCH_HOST));
        assert_eq!(u.path(), "/html/");
        assert_eq!(
            u.query_pairs().collect::<Vec<_>>(),
            [("q".into(), query.into())]
        );
        let plenty = search_url(&"😀".repeat(180)).unwrap();
        assert_eq!(basic_url(plenty.as_str()).unwrap(), plenty);
        for bad in ["", "  ", "a\nb", "a\u{202e}b", "a\0b"] {
            assert!(search_url(bad).is_err());
        }
    }

    #[test]
    fn lexical_url_filter_denies_local_credentials_aliases_redirectors_and_downloads() {
        for s in [
            "http://example.org/", "file:///etc/hosts", "data:text/html,test",
            "https://127.0.0.1/", "https://[::1]/", "https://2130706433/",
            "https://router.local/", "https://router.internal/", "https://my.domain.arpa/",
            "https://x:pass@example.org/", "https://@example.org/", "https://example.org:443/",
            "https://xn--example.org/", "https://example.org/./x", "https://example.org/%2e%2e/x",
            "https://example.org/a%00b", "https://example.org/a%0d%0ab", "https://example.org/a%5cb",
            "https://example.org/a\\b", "https://example.org/?access_token=abc",
            "https://example.org/oauth/authorize", "https://example.org/guides/archive.zip",
            "https://example.org/#scroll", "https://example.org/redirect",
            "https://duckduckgo.com/l/?uddg=https%3A%2F%2F127.0.0.1",
            "https://duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org&uddg=https%3A%2F%2Fexample.net",
            "https://duckduckgo.com/l/?url=https%3A%2F%2Fexample.org",
            "https://duckduckgo.com/l/",
        ] {
            assert!(public_result(s).is_err(),"{s}");
        }
        assert_eq!(
            public_result("https://docs.example.org").unwrap().as_str(),
            "https://docs.example.org/"
        );
        assert_eq!(
            public_result(
                "https://duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.example.org%2Fguide&rut=a2"
            )
            .unwrap()
            .as_str(),
            "https://docs.example.org/guide"
        );
    }

    #[test]
    fn public_address_check_denies_private_and_special_use_families() {
        for addr in [
            "127.0.0.1",
            "169.254.169.254",
            "10.3.4.5",
            "172.16.0.3",
            "192.168.10.1",
            "100.64.1.1",
            "192.0.2.1",
            "203.0.113.8",
            "198.18.1.1",
            "224.2.3.4",
            "::1",
            "fc00::1",
            "fe80::100",
            "::ffff:127.0.0.1",
            "2001:db8::1",
            "2002::1",
            "3fff::1",
        ] {
            assert!(!public_ip(addr.parse().unwrap()), "{addr}");
        }
        for addr in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_ip(addr.parse().unwrap()), "{addr}");
        }
    }

    #[test]
    fn owned_tab_bootstrap_and_full_reviewed_search_open_find_back_flow() {
        let f = Fixture::new();
        let cancel = AtomicBool::new(false);
        let mut s = fake_session(&f, &cancel);
        assert!(s.view().url.is_none());
        assert_eq!(f.0.lock().unwrap().continued_main, 0);
        f.0.lock().unwrap().ready_reads = 1;
        let first = search(&mut s, "точный запрос & c пробелами", &cancel);
        assert_eq!(first.results.len(), 2);
        assert_eq!(first.results[0].title, "One documentation result");
        assert_eq!(first.results[0].host, "docs.example.org");
        assert_eq!(first.results[1].url, "https://knowledge.example.org/page");
        assert!(!first.can_go_back && first.find.is_none());
        assert!(s
            .prepare(Action::OpenResult {
                snapshot: first.snapshot + 1,
                id: 1
            })
            .is_err());
        let approved = s
            .prepare(Action::OpenResult {
                snapshot: first.snapshot,
                id: 1,
            })
            .unwrap();
        assert!(approved.detail.contains("https://docs.example.org/guide"));
        assert_eq!(f.0.lock().unwrap().continued_main, 1);
        let result = s.approve(approved.id, &cancel).unwrap();
        assert_eq!(
            result.url.as_deref(),
            Some("https://docs.example.org/guide")
        );
        assert!(result.can_go_back && result.results.is_empty());
        assert_ne!(result.snapshot, 0);
        assert_ne!(result.snapshot, first.snapshot);
        assert!(s.approve(approved.id, &cancel).is_err());

        let data = "test '); not executable //";
        let find = s.prepare(Action::Find(data.into())).unwrap();
        let current = s.approve(find.id, &cancel).unwrap();
        assert_eq!(current.snapshot, result.snapshot);
        assert_eq!(
            current.find.unwrap(),
            FindResult {
                count: 3,
                truncated: false
            }
        );
        assert_eq!(f.0.lock().unwrap().continued_main, 2);
        let check =
            f.0.lock()
                .unwrap()
                .requests
                .iter()
                .find(|r| r["method"] == "Runtime.callFunctionOn")
                .cloned()
                .unwrap();
        assert_eq!(check["params"]["arguments"][0]["value"], data);
        assert!(!check["params"]["functionDeclaration"]
            .as_str()
            .unwrap()
            .contains(data));
        let back = s.prepare(Action::Back).unwrap();
        let returned = s.approve(back.id, &cancel).unwrap();
        assert_eq!(returned.url, first.url);
        assert_ne!(returned.snapshot, first.snapshot);
        assert!(!returned.can_go_back && returned.find.is_none());
        assert!(s
            .prepare(Action::OpenResult {
                snapshot: first.snapshot,
                id: 1
            })
            .is_err());
        s.pump(&cancel).unwrap();
        assert_eq!(f.0.lock().unwrap().continued_main, 3);
        assert_eq!(
            f.0.lock()
                .unwrap()
                .requests
                .iter()
                .filter(|v| v["method"] == "Fetch.failRequest")
                .count(),
            9
        );
        s.stop();
        assert_eq!(f.0.lock().unwrap().stopped, 1);
        assert!(s.prepare(Action::Back).is_err());
    }

    #[test]
    fn app_launch_refuses_an_existing_or_ambiguous_tab() {
        let cancel = AtomicBool::new(false);
        for escaped in [false, true] {
            let f = Fixture::new();
            if escaped {
                f.0.lock().unwrap().url = "https://docs.example.org/".into();
            } else {
                f.0.lock().unwrap().second_page = true;
            }
            assert!(BrowserSession::start_checked(f.clone(), &cancel, dns).is_err());
            let f = f.0.lock().unwrap();
            assert_eq!(f.stopped, 1);
            assert_eq!(f.requests.len(), 1);
        }
    }

    #[test]
    fn unexpected_native_popup_or_modified_result_revokes_without_navigation() {
        let cancel = AtomicBool::new(false);
        for popup in [false, true] {
            let f = Fixture::new();
            let mut s = fake_session(&f, &cancel);
            let first = search(&mut s, "test", &cancel);
            let approval = s
                .prepare(Action::OpenResult {
                    snapshot: first.snapshot,
                    id: 1,
                })
                .unwrap();
            if popup {
                f.0.lock().unwrap().second_page = true;
            } else {
                f.0.lock().unwrap().forced_rows = Some(json!([
                    {"title":"changed title","href":"https://docs.example.org/guide"}
                ]));
            }
            assert!(s.approve(approval.id, &cancel).is_err());
            assert_eq!(f.0.lock().unwrap().continued_main, 1);
            assert_eq!(f.0.lock().unwrap().stopped, 1);
        }
    }

    #[test]
    fn redirects_never_receive_an_outbound_permit_even_on_same_origin() {
        let cancel = AtomicBool::new(false);
        let f = Fixture::new();
        let mut s = fake_session(&f, &cancel);
        f.0.lock().unwrap().redirect = true;
        let r = s
            .prepare(Action::Search("try local fixture".into()))
            .unwrap();
        assert!(s.approve(r.id, &cancel).is_err());
        let f = f.0.lock().unwrap();
        assert_eq!(f.continued_main, 1);
        assert_eq!(f.stopped, 1);
        assert!(f.requests.iter().any(|r| r["method"] == "Fetch.failRequest"
            && r["params"]["requestId"]
                .as_str()
                .is_some_and(|id| id.starts_with("redirect-"))));
    }

    #[test]
    fn revocation_expiry_and_wrong_ticket_never_dispatch() {
        let cancel = AtomicBool::new(false);
        let f = Fixture::new();
        let mut s = fake_session(&f, &cancel);
        let r = s.prepare(Action::Search("test".into())).unwrap();
        s.revoke();
        assert!(s.approve(r.id, &cancel).is_err());
        let r = s.prepare(Action::Search("test".into())).unwrap();
        s.pending.as_mut().unwrap().monotonic -= REVIEW_TTL;
        assert!(s.approve(r.id, &cancel).is_err());
        let r = s.prepare(Action::Search("test".into())).unwrap();
        assert!(s.approve(r.id + 1, &cancel).is_err());
        assert!(s.approve(r.id, &cancel).is_err());
        let r = s.prepare(Action::Search("test".into())).unwrap();
        cancel.store(true, Ordering::Release);
        assert!(s.approve(r.id, &cancel).is_err());
        assert_eq!(f.0.lock().unwrap().continued_main, 0);
    }

    #[test]
    fn unexpected_session_mismatched_target_and_unsafe_request_stop_closed() {
        let cancel = AtomicBool::new(false);
        for spoof in [false, true] {
            let f = Fixture::new();
            let mut s = fake_session(&f, &cancel);
            {
                let mut m = f.0.lock().unwrap();
                if spoof {
                    m.unexpected_wire_scope = true;
                } else {
                    m.url = "https://docs.example.org/changed".into();
                }
            }
            let r = s.prepare(Action::Search("test".into())).unwrap();
            assert!(s.approve(r.id, &cancel).is_err());
            assert!(s.view().url.is_none());
            assert_eq!(f.0.lock().unwrap().stopped, 1);
            assert_eq!(f.0.lock().unwrap().continued_main, 0);
        }
    }

    #[test]
    fn idle_pump_denies_paused_navigation_and_auth_before_returning() {
        let cancel = AtomicBool::new(false);
        let f = Fixture::new();
        let mut s = fake_session(&f, &cancel);
        {
            let mut f = f.0.lock().unwrap();
            f.pause(
                "no-review",
                "root-frame",
                "https://docs.example.org/",
                "GET",
                "Document",
                false,
            );
            f.emit(json!({"method":"Fetch.authRequired","sessionId":"owned-session","params":{"requestId":"need-auth"}}));
        }
        s.pump(&cancel).unwrap();
        let f = f.0.lock().unwrap();
        assert_eq!(f.continued_main, 0);
        assert!(
            f.requests
                .iter()
                .any(|r| r["method"] == "Fetch.failRequest"
                    && r["params"]["requestId"] == "no-review")
        );
        assert!(f
            .requests
            .iter()
            .any(|r| r["method"] == "Fetch.continueWithAuth"
                && r["params"]["authChallengeResponse"]["response"] == "CancelAuth"));
    }

    #[test]
    fn gate_has_no_redirect_no_other_frame_or_script_and_only_one_document() {
        let url = basic_url("https://docs.example.org/guide").unwrap();
        let mut gate = Gate::Navigation {
            url: url.clone(),
            seen_document: false,
            passive: 0,
        };
        let packet = |href: &str, frame: &str, res: &str, verb: &str| {
            json!({
                "frameId":frame,"resourceType":res,"request":{"url":href,"method":verb}
            })
        };
        assert!(!gate.approve(
            &packet(
                "https://docs.example.org/icon.png",
                "focused",
                "Image",
                "GET"
            ),
            "focused"
        ));
        assert!(!gate.approve(&packet(url.as_str(), "other", "Document", "GET"), "focused"));
        assert!(!gate.approve(
            &packet(url.as_str(), "focused", "Document", "POST"),
            "focused"
        ));
        assert!(gate.approve(
            &packet(url.as_str(), "focused", "Document", "GET"),
            "focused"
        ));
        assert!(!gate.approve(
            &packet(url.as_str(), "focused", "Document", "GET"),
            "focused"
        ));
        assert!(!gate.approve(
            &packet(
                "https://docs.example.org/script.js",
                "focused",
                "Script",
                "GET"
            ),
            "focused"
        ));
        assert!(!gate.approve(
            &packet(
                "https://other.example.org/icon.png",
                "focused",
                "Image",
                "GET"
            ),
            "focused"
        ));
        for _ in 0..32 {
            assert!(gate.approve(
                &packet(
                    "https://docs.example.org/icon.png",
                    "focused",
                    "Image",
                    "GET"
                ),
                "focused"
            ));
        }
        assert!(!gate.approve(
            &packet(
                "https://docs.example.org/icon.png",
                "focused",
                "Image",
                "GET"
            ),
            "focused"
        ));
    }
}
