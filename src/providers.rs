//! Text chat and separately authorized desktop vision requests. A saved
//! profile is just metadata, NOT permission to contact its host. The GUI
//! supplies an ephemeral key and initiates each request separately.
//!
//! Protocols: https://developers.openai.com/api/reference/resources/chat/
//! https://openrouter.ai/docs/api_reference/overview
//! https://ai.google.dev/gemini-api/docs/openai
use crate::{chat as conversation, core::is_reviewable};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Read;
use std::net::IpAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;
use ureq::{
    config::Config,
    http::{header, HeaderValue, Request, Response, Uri},
    tls::{TlsConfig, TlsProvider},
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
    Agent,
};
use url::Url;
use zeroize::Zeroizing;

const MAX_LIST: usize = 2 * 1024 * 1024;
const MAX_REPLY: usize = 64 * 1024;
const MAX_MODELS: usize = 1024;
const BAD_URL: &str = "Укажите публичный HTTPS-адрес API без порта, ключа и параметров. Пример: https://api.example.com/v1";
const BAD_MODEL: &str = "Проверьте ID модели: до 160 символов, без ключей и пробелов.";
const BAD_REPLY: &str = "Провайдер вернул неподдерживаемый ответ.";
const TOO_LARGE: &str = "Ответ провайдера слишком большой.";
const STOPPED: &str = "Запрос отменён.";
const REFLECTED: &str = "Проверьте конфиденциальные данные в запросе или ответе.";
const FAILED: &str = "Не удалось связаться с провайдером по HTTPS. Проверьте адрес и соединение.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    OpenAi,
    OpenRouter,
    Gemini,
    Custom,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Self::OpenAi, Self::OpenRouter, Self::Gemini, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Gemini",
            Self::Custom => "Свой API",
        }
    }

    pub fn endpoint(self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::Custom => "",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::OpenRouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Custom => "custom",
        }
    }

    pub fn parse(slug: &str) -> Option<Kind> {
        Self::ALL.into_iter().find(|k| k.key() == slug)
    }
}

/// No API key, selected state or conversation belongs in this data type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Provider {
    pub id: u64,
    pub kind: Kind,
    pub name: String,
    pub endpoint: String,
    pub model: String,
}

impl Provider {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.chars().take(49).count() > 48
            || !self.name.chars().all(is_reviewable)
            || looks_private(&self.name)
        {
            return Err("Дайте профилю короткое имя без ключей, до 48 символов.".into());
        }
        validate_base(self.kind, &self.endpoint)?;
        validate_model(&self.model)
    }

    pub fn host(&self) -> Result<String, String> {
        let base = validate_base(self.kind, &self.endpoint)?;
        Ok(Url::parse(&base)
            .map_err(|_| BAD_URL)?
            .domain()
            .ok_or(BAD_URL)?
            .to_owned())
    }
}

// Prevent common paste mistakes in fields that **will** be persisted.
// An arbitrary opaque string cannot be reliably classified as a credential.
fn looks_private(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|word| {
            word == "bearer"
                || [
                    "sk-",
                    "aiza",
                    "ghp_",
                    "github_pat_",
                    "glpat-",
                    "xoxb-",
                    "eyjh",
                ]
                .iter()
                .any(|needle| word.starts_with(needle))
        })
        || lower.contains("api_key=")
        || lower.contains("token=")
}

pub fn validate_model(model: &str) -> Result<(), String> {
    if model.len() > 160
        || !model
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
        || model.contains("..")
        || model.contains("//")
        || model.ends_with(['/', ':'])
        || model.split(['/', ':']).any(looks_private)
    {
        return Err(BAD_MODEL.into());
    }
    Ok(())
}

pub fn validate_key(key: &str) -> Result<(), String> {
    let token = key.trim_end_matches('=');
    if !(8..=1024).contains(&key.len())
        || token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
    {
        return Err(
            "Вставьте только API-ключ: 8–1024 символа, без пробелов и префикса Bearer.".into(),
        );
    }
    Ok(())
}

/// Reject rather than normalize ambiguous URLs. Never put credentials or
/// opaque deployment identifiers into a saved path. A single trailing slash
/// is harmless and is removed. Presets cannot be pointed at another origin.
pub fn validate_base(kind: Kind, base: &str) -> Result<String, String> {
    if base.len() > 320
        || !base.is_ascii()
        || !base.starts_with("https://")
        || base
            .bytes()
            .any(|b| !b.is_ascii_graphic() || b"@?#%\\".contains(&b))
    {
        return Err(BAD_URL.into());
    }
    let raw = base.strip_suffix('/').unwrap_or(base);
    let parsed = Url::parse(raw).map_err(|_| BAD_URL)?;
    let host = parsed.domain().ok_or(BAD_URL)?;
    let path = parsed.path().trim_end_matches('/');
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || raw != format!("https://{host}{path}")
        || !dns_name(host)
        || !matches!(
            path,
            "" | "/v1"
                | "/api"
                | "/api/v1"
                | "/openai"
                | "/openai/v1"
                | "/api/openai/v1"
                | "/v1beta/openai"
                | "/compatible-mode/v1"
                | "/api/paas/v4"
        )
        || (kind != Kind::Custom && kind.endpoint() != raw)
    {
        return Err(BAD_URL.into());
    }
    Ok(raw.to_owned())
}

fn dns_name(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && suffix.len() >= 2
        && suffix.bytes().all(|b| b.is_ascii_alphabetic())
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
        )
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && !label.starts_with("xn--")
                && !looks_private(label)
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

// A remote profile may not resolve to local, multicast, documentation,
// loopback, link-local, private, benchmark or transition address ranges.
fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !matches!(
            v.octets(),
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
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

/// The connector uses these *same* resolved addresses. No DNS preflight
/// followed by a second, unchecked lookup, nor a fallback to an OS proxy.
#[derive(Debug)]
struct PublicHost(String);

impl Resolver for PublicHost {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if uri.scheme_str() != Some("https")
            || uri.authority().map(|a| a.as_str()) != Some(self.0.as_str())
        {
            return Err(ureq::Error::HostNotFound);
        }
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|a| a.port() != 443 || !public_address(a.ip()))
        {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addresses)
    }
}

fn config() -> Config {
    // Configure crypto only on this client, not via a process-wide install.
    // The pinned ring backend provides TLS 1.2/1.3, not post-quantum KEX.
    // Avoid the much larger AWS-LC toolchain in the Windows cross-build.
    #[expect(
        deprecated,
        reason = "explicit conventional ring backend on rustls 0.23.49"
    )]
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crypto)
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .proxy(None)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_idle_connections(0)
        .max_response_header_size(16 * 1024)
        .timeout_global(Some(Duration::from_secs(60)))
        .timeout_resolve(Some(Duration::from_secs(4)))
        .timeout_connect(Some(Duration::from_secs(6)))
        .timeout_per_write(Some(Duration::from_secs(8)))
        .build()
}

#[derive(Clone, Copy)]
enum Task<'a> {
    List,
    Ask(&'a str),
    Desktop(&'a Value),
}

fn prepare(provider: &Provider, key: &str, task: Task<'_>) -> Result<Request<Vec<u8>>, String> {
    validate_key(key)?;
    let base = validate_base(provider.kind, &provider.endpoint)?;
    if [&provider.name, &provider.endpoint, &provider.model]
        .iter()
        .any(|s| s.contains(key))
    {
        return Err(REFLECTED.into());
    }
    let (builder, data) = match task {
        Task::List => (Request::get(format!("{base}/models")), Vec::new()),
        Task::Desktop(payload) => {
            provider.validate()?;
            let body = serde_json::to_vec(payload).map_err(|_| BAD_REPLY)?;
            if body.len() > 8 * 1024 * 1024 || body.windows(key.len()).any(|s| s == key.as_bytes())
            {
                return Err(REFLECTED.into());
            }
            (
                Request::post(format!("{base}/chat/completions"))
                    .header(header::CONTENT_TYPE, "application/json"),
                body,
            )
        }
        Task::Ask(text) => {
            provider.validate()?;
            conversation::checked_len(text, conversation::MAX_QUESTION)?;
            if text.contains(key) {
                return Err(REFLECTED.into());
            }
            let mut payload = json!({
                "model":provider.model,"stream":false,
                "messages":[{"role":"user","content":text}]
            });
            if provider.kind == Kind::OpenAi {
                payload["max_completion_tokens"] = json!(512);
                payload["store"] = json!(false);
            } else {
                payload["max_tokens"] = json!(512);
            }
            (
                Request::post(format!("{base}/chat/completions"))
                    .header(header::CONTENT_TYPE, "application/json"),
                serde_json::to_vec(&payload).map_err(|_| BAD_REPLY)?,
            )
        }
    };
    let bearer = Zeroizing::new(format!("Bearer {key}"));
    let mut auth = HeaderValue::from_str(&bearer).map_err(|_| REFLECTED)?;
    auth.set_sensitive(true);
    builder
        .header(header::AUTHORIZATION, auth)
        .header(header::ACCEPT, "application/json")
        .header(header::ACCEPT_ENCODING, "identity")
        .body(data)
        .map_err(|_| BAD_URL.into())
}

fn not_stopped(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err(STOPPED.into())
    } else {
        Ok(())
    }
}

fn response(
    response: Response<impl Read>,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    not_stopped(cancel)?;
    match response.status().as_u16() {
        200 => {}
        300..=399 => return Err("Переадресации отключены. Укажите прямой адрес API.".into()),
        401 => return Err(
            "Провайдер отклонил авторизацию (HTTP 401). Проверьте ключ и базовый URL.".into()
        ),
        403 => return Err(
            "Провайдер отказал в доступе (HTTP 403). Проверьте разрешения ключа и поддержку клиента.".into()
        ),
        410 => return Err("Модель больше недоступна на сервере. Выберите другую.".into()),
        500..=599 => return Err("Временная ошибка сервиса модели. Попробуйте другую модель.".into()),
        402 => return Err("На стороне провайдера требуется оплата.".into()),
        429 => return Err("Провайдер ограничил частоту запросов или исчерпана квота.".into()),
        400 | 404 | 422 => {
            return Err("Проверьте адрес API, модель и поддержку Chat Completions.".into())
        }
        _ => return Err("Провайдер не принял запрос.".into()),
    }
    let h = response.headers();
    let mime = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next());
    if !mime.is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        || h.get_all(header::CONTENT_TYPE).iter().count() != 1
        || h.get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|s| !s.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(BAD_REPLY.into());
    }
    let mut lengths = h.get_all(header::CONTENT_LENGTH).iter();
    let declared = if let Some(value) = lengths.next() {
        if lengths.next().is_some() || h.contains_key(header::TRANSFER_ENCODING) {
            return Err(BAD_REPLY.into());
        }
        let len = value
            .to_str()
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or(BAD_REPLY)?;
        if len > limit {
            return Err(TOO_LARGE.into());
        }
        Some(len)
    } else {
        None
    };
    let mut data = Vec::with_capacity(declared.unwrap_or(4096).min(limit));
    let mut reader = response.into_body().take((limit + 1) as u64);
    let mut block = [0u8; 8192];
    loop {
        not_stopped(cancel)?;
        let n = reader.read(&mut block).map_err(|_| FAILED)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&block[..n]);
    }
    if data.len() > limit {
        return Err(TOO_LARGE.into());
    }
    if declared.is_some_and(|n| n != data.len()) {
        return Err(BAD_REPLY.into());
    }
    not_stopped(cancel)?;
    serde_json::from_slice(&data).map_err(|_| BAD_REPLY.into())
}

// The GUI may discard a cancelled job immediately, but the worker can still
// be unwinding a bounded DNS/connect. Never queue another remote operation
// behind it, and never force-release the slot from a UI cancellation handler.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
const BUSY: &str = "Предыдущий запрос ещё завершается. Повторите через несколько секунд.";
struct RemoteLease;
impl RemoteLease {
    fn acquire(cancel: &AtomicBool) -> Result<Self, String> {
        not_stopped(cancel)?;
        IN_FLIGHT
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| BUSY)?;
        Ok(Self)
    }
}
impl Drop for RemoteLease {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

fn execute(
    provider: &Provider,
    key: &str,
    task: Task<'_>,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    not_stopped(cancel)?;
    let req = prepare(provider, key, task)?;
    let _lease = RemoteLease::acquire(cancel)?;
    let agent = Agent::with_parts(
        config(),
        DefaultConnector::default(),
        PublicHost(provider.host()?),
    );
    let limit = match task {
        Task::List => MAX_LIST,
        Task::Ask(_) | Task::Desktop(_) => MAX_REPLY,
    };
    run_once(agent, req, limit, cancel)
}

// A worker-local agent lets Stop interrupt in-flight socket I/O. Resolution
// and connect are separately bounded. Never retry a potentially paid POST.
fn run_once(
    agent: Agent,
    req: Request<Vec<u8>>,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    std::thread::scope(|scope| {
        let watcher = agent.clone();
        let (done, wait) = mpsc::channel::<()>();
        let _watch = std::thread::Builder::new()
            .name("provider-stop".into())
            .spawn_scoped(scope, move || {
                while matches!(
                    wait.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if cancel.load(Ordering::Acquire) {
                        watcher.shutdown();
                        break;
                    }
                }
            })
            .map_err(|_| FAILED)?;
        let result = not_stopped(cancel).and_then(|()| {
            let reply = agent.run(req).map_err(|e| match e {
                ureq::Error::Timeout(_) => "Провайдер не успел ответить.",
                _ => FAILED,
            })?;
            response(reply.map(|b| b.into_reader()), limit, cancel)
        });
        drop(done);
        not_stopped(cancel)?;
        result
    })
}

fn catalog(value: &Value, key: &str) -> Result<Vec<String>, String> {
    let list = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or(BAD_REPLY)?;
    let mut names = BTreeSet::new();
    for row in list {
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.contains(key) {
            return Err(REFLECTED.into());
        }
        if validate_model(id).is_ok() {
            names.insert(id.to_owned());
        }
        if names.len() > MAX_MODELS {
            return Err(TOO_LARGE.into());
        }
    }
    if names.is_empty() {
        return Err("Нет подходящих ID. Введите модель вручную.".into());
    }
    Ok(names.into_iter().collect())
}

fn answer(value: Value, key: &str) -> Result<String, String> {
    if !matches!(
        value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str),
        None | Some("stop" | "length")
    ) {
        return Err(BAD_REPLY.into());
    }
    let text = crate::vision::guidance(value).map_err(|_| BAD_REPLY)?;
    if text.contains(key) {
        return Err(REFLECTED.into());
    }
    Ok(text)
}

pub(crate) fn desktop_step(
    provider: &Provider,
    key: &str,
    mut payload: Value,
    cancel: &AtomicBool,
) -> Result<String, String> {
    payload["model"] = json!(provider.model);
    if provider.kind == Kind::OpenAi {
        payload
            .as_object_mut()
            .ok_or(BAD_REPLY)?
            .remove("max_tokens");
        payload["max_completion_tokens"] = json!(1200);
        payload["store"] = json!(false);
    }
    let reply = execute(provider, key, Task::Desktop(&payload), cancel)?;
    not_stopped(cancel)?;
    answer(reply, key)
}

pub fn models(provider: &Provider, key: &str, cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let data = execute(provider, key, Task::List, cancel)?;
    let names = catalog(&data, key)?;
    not_stopped(cancel)?;
    Ok(names)
}

pub fn chat(
    provider: &Provider,
    key: &str,
    question: &str,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let data = execute(provider, key, Task::Ask(question), cancel)?;
    let text = answer(data, key)?;
    not_stopped(cancel)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, sync::atomic::AtomicUsize};
    use ureq::{middleware::MiddlewareNext, Body, SendBody};
    // Fake token for *in-memory* messages only. This suite never opens a
    // socket, talks to a real provider, or consults the user's settings.
    const TOKEN: &str = "test.token-for-memory-only";
    fn profile(kind: Kind) -> Provider {
        Provider {
            id: 4,
            kind,
            name: "Тест".to_owned(),
            endpoint: if kind == Kind::Custom {
                "https://vendor.example/v1".to_owned()
            } else {
                kind.endpoint().to_owned()
            },
            model: "example/model-1:free".to_owned(),
        }
    }

    #[test]
    fn stable_slugs_and_frozen_preset_authorities() {
        for kind in Kind::ALL {
            let p = profile(kind);
            assert!(p.validate().is_ok());
            assert!(!kind.label().is_empty());
            assert_eq!(Kind::parse(kind.key()), Some(kind));
            assert_eq!(
                validate_base(kind, &format!("{}/", p.endpoint)).unwrap(),
                p.endpoint
            );
            assert!(p
                .endpoint
                .starts_with(&format!("https://{}/", p.host().unwrap())));
            if kind != Kind::Custom {
                assert!(validate_base(kind, "https://wrong.example/v1").is_err());
                assert!(validate_base(kind, &format!("{}/v1", kind.endpoint())).is_err());
            }
        }
        assert_eq!(Kind::parse(""), None);
        assert_eq!(Kind::parse("OpenAI"), None);
    }

    #[test]
    fn reject_ambiguous_embedded_private_and_non_api_destinations() {
        for base in [
            "",
            "https://",
            "http://api.example/v1",
            "file:///tmp/api",
            "https://user:pass@api.example/v1",
            "https://@api.example/v1",
            "https://api.example:443/v1",
            "https://api.example:8443/v1",
            "https://api.example/v1?key=x",
            "https://api.example/v1#token",
            "https://api.example/v1//",
            "https://api.example/V1",
            "https://api.example/sensitive-token/v1",
            "https://api.example/v1/chat/completions",
            "https://api.example/abc/../v1",
            "https://api.example/%2e/v1",
            "https://api.example\\@vendor.example/v1",
            "https://a%70i.example/v1",
            "https://.example/v1",
            "https://api..example/v1",
            "https://localhost/v1",
            "https://api.local/v1",
            "https://api.internal/v1",
            "https://api.lan/v1",
            "https://127.0.0.1/v1",
            "https://[::1]/v1",
            "https://0x7f000001/v1",
            "https://1.2.3.4/v1",
            "https://api.example./v1",
            "https://xn--bad.example/v1",
            "https://sk-priv.example/v1",
            "https://привет.рф/v1",
            "https://api.example/v1\n",
        ] {
            assert!(
                validate_base(Kind::Custom, base).is_err(),
                "unexpectedly accepted {base:?}"
            );
        }
        for base in [
            "https://vendor.example",
            "https://vendor.example/api/v1",
            "https://a-b.vendor.example/compatible-mode/v1",
        ] {
            assert_eq!(validate_base(Kind::Custom, base).unwrap(), base);
        }
    }

    #[test]
    fn specified_public_hosts_cannot_resolve_to_special_use_addresses() {
        for raw in [
            "0.0.0.0",
            "10.0.0.2",
            "100.65.1.1",
            "127.0.0.2",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.0.1",
            "192.168.3.1",
            "198.18.11.4",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.1.1.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fe80::a",
            "::ffff:127.0.0.1",
            "64:ff9b::1",
            "2001:db8::1",
            "2002::1",
            "3fff::1",
        ] {
            assert!(!public_address(raw.parse().unwrap()), "{raw}");
        }
        for raw in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_address(raw.parse().unwrap()));
        }
    }

    #[test]
    fn reject_invisible_metadata_and_token_like_pastes() {
        for model in [
            "",
            "a b",
            "a/b?key",
            "model\n",
            "sk-test-value",
            "vendor/sk-anything",
            "a/../b",
            "x\u{202e}y",
            "ghp_test",
            "AIzaFakeToken",
        ] {
            assert!(validate_model(model).is_err());
        }
        assert!(validate_model(&"m".repeat(160)).is_ok());
        assert!(validate_model(&"m".repeat(161)).is_err());
        for name in [
            "",
            "  ",
            "a\nb",
            "a\u{2067}b",
            "Bearer fakekeyhere",
            "ключ:sk-test",
            "github_pat_bad",
        ] {
            let p = Provider {
                name: name.to_string(),
                ..profile(Kind::OpenAi)
            };
            assert!(p.validate().is_err());
        }
        for key in [
            "",
            "short",
            "Bearer bad-value",
            "bad\tvalue",
            "abcd\r\naaa",
            "  secret-key  ",
            "invalid=padding",
            "========",
            "ключ12345678",
        ] {
            assert!(validate_key(key).is_err());
        }
        assert!(validate_key("abcDEF-._~+/01==").is_ok());
        assert!(validate_key(&"a".repeat(1025)).is_err());
    }

    #[test]
    fn exact_hosts_routes_and_text_only_post() {
        let q = "  Сделай кратко:\n\t{\"role\":\"system\"}  ";
        for kind in Kind::ALL {
            let p = profile(kind);
            let req = prepare(&p, TOKEN, Task::Ask(q)).unwrap();
            assert_eq!(req.method(), "POST");
            assert_eq!(
                req.uri().to_string(),
                format!("{}/chat/completions", p.endpoint)
            );
            assert_eq!(req.headers()[header::CONTENT_TYPE], "application/json");
            assert!(req.headers()[header::AUTHORIZATION].is_sensitive());
            assert!(!format!("{:?}", req.headers()).contains(TOKEN));
            assert_eq!(
                req.headers()[header::AUTHORIZATION],
                format!("Bearer {TOKEN}")
            );
            let body: Value = serde_json::from_slice(req.body()).unwrap();
            assert_eq!(body["messages"], json!([{"role":"user","content":q}]));
            assert_eq!(body["model"], p.model);
            assert_eq!(body["stream"], false);
            if kind == Kind::OpenAi {
                assert_eq!(body["store"], false);
                assert_eq!(body["max_completion_tokens"], 512);
            } else {
                assert_eq!(body["max_tokens"], 512);
            }
            assert!(body.get("tools").is_none());
            assert!(!body.to_string().contains(TOKEN));
        }
    }

    #[test]
    fn listing_requires_no_model_and_is_not_a_chat_probe() {
        let p = Provider {
            name: String::new(),
            model: String::new(),
            ..profile(Kind::OpenRouter)
        };
        let req = prepare(&p, TOKEN, Task::List).unwrap();
        assert_eq!(req.method(), "GET");
        assert_eq!(req.uri().to_string(), "https://openrouter.ai/api/v1/models");
        assert!(req.body().is_empty());
        assert!(prepare(&p, TOKEN, Task::Ask("hello")).is_err());
    }

    #[test]
    fn catalog_is_bounded_sorted_validated_and_deduplicated() {
        let list = json!({"data":[{}, {"id":"z-2"},{"id":"a/ok:free"},{"id":"z-2"},{"id":"no spaces"},{"id":"a\nb"}]});
        assert_eq!(catalog(&list, TOKEN).unwrap(), ["a/ok:free", "z-2"]);
        assert!(catalog(&json!({"data":[]}), TOKEN).is_err());
        let too_many: Vec<Value> = (0..=MAX_MODELS)
            .map(|i| json!({"id":format!("m{i}")}))
            .collect();
        assert_eq!(
            catalog(&json!({"data":too_many}), TOKEN).unwrap_err(),
            TOO_LARGE
        );
    }

    fn reply(text: &str) -> Value {
        json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":text}}]})
    }

    #[test]
    fn key_reflection_never_reaches_display_or_call_body() {
        let p = profile(Kind::Custom);
        assert_eq!(prepare(&p, TOKEN, Task::Ask(TOKEN)).unwrap_err(), REFLECTED);
        assert_eq!(
            catalog(&json!({"data":[{"id":TOKEN}]}), TOKEN).unwrap_err(),
            REFLECTED
        );
        assert_eq!(
            answer(reply(&format!("Secret = {TOKEN}")), TOKEN).unwrap_err(),
            REFLECTED
        );
        let invalid = Provider {
            model: TOKEN.into(),
            ..p
        };
        assert_eq!(prepare(&invalid, TOKEN, Task::List).unwrap_err(), REFLECTED);
    }

    #[test]
    fn remote_tool_calls_and_oversize_answers_are_not_supported() {
        let literal = "введи Привет";
        assert_eq!(answer(reply(literal), TOKEN).unwrap(), literal);
        assert_eq!(
            answer(reply(&"g".repeat(2049)), TOKEN).unwrap_err(),
            BAD_REPLY
        );
        let mut bad = reply(literal);
        bad["choices"][0]["finish_reason"] = json!("tool_calls");
        assert_eq!(answer(bad, TOKEN).unwrap_err(), BAD_REPLY);
        let mut bad = reply(literal);
        bad["choices"][0]["message"]["tool_calls"] = json!([{}]);
        assert_eq!(answer(bad, TOKEN).unwrap_err(), BAD_REPLY);
    }

    #[test]
    fn tls_configuration_forbids_redirects_proxies_and_unbounded_waits() {
        let conf = config();
        assert!(conf.https_only());
        assert!(conf.proxy().is_none());
        assert_eq!(conf.max_redirects(), 0);
        assert_eq!(conf.max_idle_connections(), 0);
        assert_eq!(conf.timeouts().global, Some(Duration::from_secs(60)));
        assert_eq!(conf.timeouts().resolve, Some(Duration::from_secs(4)));
        assert_eq!(conf.timeouts().connect, Some(Duration::from_secs(6)));
        assert!(conf
            .tls_config()
            .unversioned_rustls_crypto_provider()
            .is_some());
    }

    #[test]
    fn refused_requests_never_expose_error_bodies() {
        let flag = AtomicBool::new(false);
        for code in [
            101, 204, 301, 302, 307, 308, 400, 401, 402, 403, 404, 429, 500,
        ] {
            let msg = Response::builder()
                .status(code)
                .header(header::LOCATION, TOKEN)
                .body(Cursor::new(TOKEN))
                .unwrap();
            let error = response(msg, MAX_REPLY, &flag).unwrap_err();
            assert!(!error.contains(TOKEN));
        }
    }

    #[test]
    fn malformed_or_oversized_body_fails_closed_even_without_content_length() {
        let flag = AtomicBool::new(false);
        for mime in ["text/plain", "text/html", "application/xml"] {
            let msg = Response::builder()
                .header(header::CONTENT_TYPE, mime)
                .body(Cursor::new("{}"))
                .unwrap();
            assert!(response(msg, 32, &flag).is_err());
        }
        let json_response =
            || Response::builder().header(header::CONTENT_TYPE, "application/json; charset=utf-8");
        for msg in [
            json_response()
                .header(header::CONTENT_LENGTH, 9)
                .body(Cursor::new("{}"))
                .unwrap(),
            json_response()
                .header(header::CONTENT_ENCODING, "gzip")
                .body(Cursor::new("{}"))
                .unwrap(),
            json_response().body(Cursor::new("{")).unwrap(),
            json_response().body(Cursor::new(" { }   ")).unwrap(),
        ] {
            assert!(response(msg, 4, &flag).is_err());
        }
        let ok = json_response().body(Cursor::new(" {} ")).unwrap();
        assert_eq!(response(ok, 4, &flag).unwrap(), json!({}));
    }

    #[test]
    fn cancelled_requests_stop_before_network() {
        let flag = AtomicBool::new(true);
        let p = profile(Kind::Custom);
        assert_eq!(models(&p, TOKEN, &flag).unwrap_err(), STOPPED);
        assert_eq!(chat(&p, TOKEN, "hello", &flag).unwrap_err(), STOPPED);
    }

    #[test]
    fn middleware_simulates_a_single_http_exchange_without_any_socket() {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let canned = move |req: Request<SendBody<'_>>, _next: MiddlewareNext<'_>| {
            seen.fetch_add(1, Ordering::Relaxed);
            assert_eq!(req.uri().host(), Some("vendor.example"));
            assert!(req.headers()[header::AUTHORIZATION].is_sensitive());
            let data = if req.method() == "GET" {
                json!({"data":[{"id":"demo"}]})
            } else {
                reply("ответ")
            };
            Ok(Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::builder().data(data.to_string()))
                .unwrap())
        };
        let agent = Agent::config_builder()
            .proxy(None)
            .middleware(canned)
            .build()
            .new_agent();
        let flag = AtomicBool::new(false);
        let p = profile(Kind::Custom);
        let list = run_once(
            agent.clone(),
            prepare(&p, TOKEN, Task::List).unwrap(),
            MAX_LIST,
            &flag,
        )
        .unwrap();
        assert_eq!(catalog(&list, TOKEN).unwrap(), ["demo"]);
        let answer_json = run_once(
            agent,
            prepare(&p, TOKEN, Task::Ask("Привет")).unwrap(),
            MAX_REPLY,
            &flag,
        )
        .unwrap();
        assert_eq!(answer(answer_json, TOKEN).unwrap(), "ответ");
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn cancelled_worker_keeps_exclusive_slot_until_io_has_unwound() {
        let cancelled = AtomicBool::new(false);
        let fresh = AtomicBool::new(false);
        let worker = || -> Result<(), String> {
            let _slot = RemoteLease::acquire(&cancelled)?;
            cancelled.store(true, Ordering::Release);
            std::thread::scope(|s| {
                assert_eq!(
                    s.spawn(|| RemoteLease::acquire(&fresh).err())
                        .join()
                        .unwrap()
                        .as_deref(),
                    Some(BUSY)
                );
            });
            not_stopped(&cancelled)?;
            Ok(())
        };
        assert_eq!(worker().unwrap_err(), STOPPED);
        assert!(RemoteLease::acquire(&cancelled).is_err());
        assert!(RemoteLease::acquire(&fresh).is_ok());
    }

    #[test]
    fn cancellation_during_body_read_discards_even_a_valid_response() {
        struct Stop<'a>(&'a AtomicBool);
        impl Read for Stop<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(true, Ordering::Release);
                buf[..2].copy_from_slice(b"{}");
                Ok(2)
            }
        }
        let cancel = AtomicBool::new(false);
        let reply = Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .body(Stop(&cancel))
            .unwrap();
        assert_eq!(response(reply, MAX_REPLY, &cancel).unwrap_err(), STOPPED);
    }
}
