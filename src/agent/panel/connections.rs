use super::*;
#[cfg(not(test))]
use crate::theme::{settings_dir, write_config};
use crate::{
    keyring::Secret,
    providers::{validate_base, validate_model},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(not(test))]
use std::path::PathBuf;
#[cfg(not(test))]
mod backend;
#[cfg(test)]
#[path = "connections/fixture.rs"]
mod backend;
use backend::Backend;
use zeroize::Zeroize;

const RECONNECT: &str = "Подключите ключ для этого адреса в настройках модели.";
#[cfg(not(test))]
const FILE: &str = "desktop-connection.json";
const IO: &str = "Не удалось сохранить параметры подключения.";
const BUSY: &str = "Подождите завершения операции.";
const INVALID: &str = "Настройки подключения повреждены или недоступны. Ключ не был изменён.";

#[derive(Clone)]
pub(super) struct SavedConnection {
    pub(super) provider: Provider,
    namespace: String,
}

#[cfg(not(test))]
fn path() -> Option<PathBuf> {
    settings_dir().map(|d| d.join(FILE))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut result = String::new();
    for b in bytes {
        let _ = write!(&mut result, "{b:02x}");
    }
    result
}

fn same_destination(a: &Provider, b: &Provider) -> bool {
    a.kind == b.kind
        && validate_base(a.kind, &a.endpoint)
            .ok()
            .zip(validate_base(b.kind, &b.endpoint).ok())
            .is_some_and(|(a, b)| a == b)
}

fn clean(mut p: Provider, key: Option<&str>) -> Result<Provider> {
    p.endpoint = validate_base(p.kind, &p.endpoint)?;
    p.model = p.model.trim().into();
    if !p.model.is_empty() {
        validate_model(&p.model)?;
    }
    if key.is_some_and(|key| p.endpoint.contains(key) || p.model.contains(key)) {
        return Err("Не вставляйте ключ в адрес API или ID модели.".into());
    }
    p.id = 0;
    p.name = "Skyfade".into();
    Ok(p)
}

impl SavedConnection {
    fn new(provider: Provider) -> Result<Self> {
        let mut nonce = [0; 32];
        getrandom::getrandom(&mut nonce)
            .map_err(|_| "Не удалось создать защищённую привязку ключа.")?;
        Ok(Self {
            provider,
            namespace: hex(&nonce),
        })
    }

    fn from_value(v: Value) -> Option<Self> {
        let fields = v.as_object()?;
        if fields.len() != 5 || v["version"].as_u64()? != 1 {
            return None;
        }
        let namespace = v["namespace"].as_str()?;
        if namespace.len() != 64
            || !namespace
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        let p = clean(
            Provider {
                id: 0,
                name: "Skyfade".into(),
                kind: Kind::parse(v["kind"].as_str()?)?,
                endpoint: v["endpoint"].as_str()?.into(),
                model: v["model"].as_str()?.into(),
            },
            None,
        )
        .ok()?;
        Some(Self {
            provider: p,
            namespace: namespace.into(),
        })
    }

    #[cfg(not(test))]
    fn load() -> Result<Option<Self>> {
        let p = path().ok_or(INVALID)?;
        let bytes = match crate::theme::read_config(&p, 8192) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(INVALID.into()),
        };
        let v = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if v == json!({"version":1,"empty":true}) {
            return Ok(None);
        }
        Self::from_value(v).map(Some).ok_or_else(|| INVALID.into())
    }

    fn metadata(saved: Option<&Self>) -> Value {
        match saved {
            Some(s) => json!({"version":1, "namespace":s.namespace, "kind":s.provider.kind.key(),
                "endpoint":s.provider.endpoint, "model":s.provider.model}),
            None => json!({"version":1, "empty":true}),
        }
    }

    fn account(&self) -> String {
        let mut h = Sha256::new();
        h.update(b"skyfade/pilot-vault/v1\0");
        h.update(self.namespace.as_bytes());
        h.update([0]);
        h.update(self.provider.kind.key().as_bytes());
        h.update([0]);
        h.update(self.provider.endpoint.as_bytes());
        hex(&h.finalize())
    }
}

enum Update {
    Loaded(SavedConnection, Result<Option<Secret>>),
    Bound {
        requested: SavedConnection,
        key: Secret,
        outcome: SaveOutcome,
    },
    Forgotten(Result<bool>, bool),
    #[cfg(target_os = "linux")]
    Checked(Result<()>),
}

enum SaveOutcome {
    Stored,
    // Failed before touching the binding, or safely rolled back.
    Unchanged(String),
    VaultFailure(String),
    // A write may have reached the vault (e.g. timeout). Retain the namespace
    // for recovery, but never claim success or send a request.
    Unconfirmed(String),
}

impl Backend {
    fn bind(
        &self,
        old: Option<&SavedConnection>,
        requested: &SavedConnection,
        key: &Secret,
    ) -> SaveOutcome {
        use crate::keyring::Error;
        if let Some(previous) = old {
            if previous.account() != requested.account() {
                // Older versions could leave a descriptor behind after a failed
                // vault write. A definitive "not found" is the only permission
                // to re-use this single slot for another destination.
                match self.load(previous) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        return SaveOutcome::Unchanged(
                            "Сначала удалите ключ прежнего адреса через «Забыть ключ».".into(),
                        )
                    }
                    Err(e) => return SaveOutcome::VaultFailure(e),
                }
            }
        }
        // Never create a vault credential without a recoverable, non-secret
        // descriptor. A first failure does not turn a URL into a saved key.
        if let Err(e) = self.write(Some(requested)) {
            return SaveOutcome::Unchanged(e);
        }
        match self.save(requested, key) {
            Ok(()) => SaveOutcome::Stored,
            Err(
                e @ (Error::Unavailable
                | Error::NoDefault
                | Error::Locked
                | Error::InvalidIdentity
                | Error::InvalidSecret),
            ) => {
                if self.write(old).is_ok() {
                    SaveOutcome::VaultFailure(e.to_string())
                } else {
                    SaveOutcome::Unconfirmed(format!("{e} {IO}"))
                }
            }
            Err(e) => SaveOutcome::Unconfirmed(e.to_string()),
        }
    }
}

struct Catalog {
    account: String,
    stop: Arc<AtomicBool>,
    response: Receiver<Result<Vec<String>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VaultState {
    Unverified,
    Present,
    Missing,
}

type WorkerResult = Result<Update>;
pub(super) struct ApiSettings {
    pub(super) saved: Option<SavedConnection>,
    pub(super) input: zeroize::Zeroizing<String>,
    work: Option<Receiver<WorkerResult>>,
    backend: Backend,
    blocked: bool,
    active_account: Option<String>,
    activate_on_return: bool,
    pub(super) vault: VaultState,
    pub(super) editing_key: bool,
    pub(super) retry: bool,
    pub(super) notice: String,
    pub(super) bad: bool,
    pub(super) reveal_notice: bool,
    #[cfg(target_os = "linux")]
    pub(super) can_check_store: bool,
    #[cfg(target_os = "linux")]
    checking_store: bool,
    pub(super) confirm_forget: bool,
    pub(super) models: Vec<String>,
    pub(super) filter: String,
    pub(super) cursor: usize,
    pub(super) models_notice: String,
    pub(super) catalog_error: bool,
    pub(super) reveal_catalog_error: bool,
    catalog: Option<Catalog>,
}

impl ApiSettings {
    #[cfg(not(test))]
    pub(super) fn new() -> Self {
        let mut state = Self::empty();
        match SavedConnection::load() {
            Ok(value) => state.saved = value,
            Err(e) => {
                state.blocked = true;
                state.failure(e);
            }
        }
        state
    }

    pub(super) fn empty() -> Self {
        Self {
            saved: None,
            input: zeroize::Zeroizing::new(String::new()),
            backend: Default::default(),
            work: None,
            blocked: false,
            active_account: None,
            activate_on_return: false,
            vault: VaultState::Unverified,
            editing_key: false,
            retry: false,
            notice: String::new(),
            bad: false,
            reveal_notice: false,
            #[cfg(target_os = "linux")]
            can_check_store: false,
            #[cfg(target_os = "linux")]
            checking_store: false,
            confirm_forget: false,
            models: vec![],
            filter: String::new(),
            cursor: 0,
            models_notice: String::new(),
            catalog_error: false,
            reveal_catalog_error: false,
            catalog: None,
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.work.is_some()
    }
    pub(super) fn fetching(&self) -> bool {
        self.catalog.is_some()
    }
    pub(super) fn matches(&self, p: &Provider) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|s| same_destination(&s.provider, p))
    }
    pub(super) fn failure(&mut self, e: String) {
        #[cfg(target_os = "linux")]
        {
            self.can_check_store = false;
        }
        self.bad = true;
        self.reveal_notice = true;
        self.notice = e;
    }
    fn storage_failure(&mut self, e: String) {
        self.failure(e);
        #[cfg(target_os = "linux")]
        {
            self.can_check_store = true;
        }
    }

    pub(super) fn clear_notice(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.can_check_store = false;
        }
        if !self.blocked {
            self.notice.clear();
            self.bad = false;
            self.reveal_notice = false;
        }
    }
    pub(super) fn discard_input(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.checking_store = false;
        }
        // An empty string after Select All + Delete can still hold secret
        // bytes in spare capacity. Drop the zeroizing buffer once, including
        // its capacity, instead of re-clearing it on each idle frame.
        if self.input.capacity() > 0 {
            self.input = zeroize::Zeroizing::new(String::new());
        }
        self.editing_key = false;
        self.retry = false;
    }
    pub(super) fn disarm(&mut self) {
        self.cancel_catalog();
        self.discard_input();
        self.activate_on_return = false;
        self.confirm_forget = false;
    }
    pub(super) fn cancel_catalog(&mut self) {
        if let Some(catalog) = self.catalog.take() {
            catalog.stop.store(true, Ordering::Release);
        }
        self.models.clear();
        self.models_notice.clear();
        self.filter.clear();
        self.cursor = 0;
        self.catalog_error = false;
        self.reveal_catalog_error = false;
    }

    fn start(
        &mut self,
        ctx: &Context,
        worker: impl FnOnce() -> WorkerResult + Send + 'static,
    ) -> Result<()> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.blocked {
            return Err(INVALID.into());
        }
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        thread::Builder::new()
            .name("skyfade-pilot-vault".into())
            .spawn(move || {
                let _ = tx.send(worker());
                wake.request_repaint();
            })
            .map_err(|_| "Не удалось открыть хранилище ключей.")?;
        self.work = Some(rx);
        self.bad = false;
        self.notice = "Системное хранилище…".into();
        Ok(())
    }

    fn restore(&mut self, ctx: &Context) -> Result<()> {
        let s = self.saved.clone().ok_or("Сначала сохраните подключение.")?;
        let io = self.backend.clone();
        self.start(ctx, move || {
            let result = io.load(&s);
            Ok(Update::Loaded(s, result))
        })?;
        self.activate_on_return = true;
        Ok(())
    }

    fn save(&mut self, ctx: &Context, p: Provider) -> Result<()> {
        if self.input.is_empty() {
            return Err("Введите новый ключ API.".into());
        }
        let key = Secret::new(&self.input).map_err(|e| e.to_string())?;
        let p = clean(p, Some(key.as_str()))?;
        let requested = match &self.saved {
            Some(old) if same_destination(&old.provider, &p) => SavedConnection {
                provider: p,
                namespace: old.namespace.clone(),
            },
            Some(_) if self.vault == VaultState::Present => {
                return Err("Сначала удалите прежний ключ через «Забыть ключ».".into())
            }
            _ => SavedConnection::new(p)?,
        };
        let old = self.saved.clone();
        let io = self.backend.clone();
        self.start(ctx, move || {
            let outcome = io.bind(old.as_ref(), &requested, &key);
            Ok(Update::Bound {
                requested,
                key,
                outcome,
            })
        })?;
        self.discard_input();
        self.activate_on_return = true;
        Ok(())
    }

    fn forget(&mut self, ctx: &Context) -> Result<()> {
        let old = self.saved.clone().ok_or("Сохранённого подключения нет.")?;
        let io = self.backend.clone();
        self.start(ctx, move || match io.delete(&old) {
            Err(e) => Ok(Update::Forgotten(Err(e), false)),
            Ok(existed) => Ok(Update::Forgotten(io.write(None).map(|_| existed), true)),
        })
    }

    fn fetch(&mut self, ctx: &Context, p: Provider, key: &str) -> Result<()> {
        if self.busy() || self.fetching() {
            return Err(BUSY.into());
        }
        let account = self.active_account.clone().ok_or(RECONNECT)?;
        let key = Secret::new(key).map_err(|e| e.to_string())?;
        let mut p = p;
        p.model.clear();
        let p = clean(p, Some(key.as_str()))?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let wake = ctx.clone();
        let io = self.backend.clone();
        thread::Builder::new()
            .name("skyfade-pilot-models".into())
            .spawn(move || {
                let _ = tx.send(io.models(&p, &key, &flag));
                wake.request_repaint();
            })
            .map_err(|_| "Не удалось запустить поиск моделей.")?;
        self.catalog = Some(Catalog {
            account,
            stop,
            response: rx,
        });
        self.models_notice = "Загружаю список моделей…".into();
        self.catalog_error = false;
        self.reveal_catalog_error = false;
        Ok(())
    }
}

impl Pilot {
    fn accepts_vault_result(&self, ctx: &Context) -> bool {
        self.cloud
            && !self.tray_hidden
            && !self.exit_requested
            && !ctx.input(|i| i.viewport().minimized == Some(true))
    }

    /// The vault account includes the installation namespace, provider kind,
    /// canonical host *and path*. Never trust a visible model/URL as proof
    /// that the credential currently in RAM belongs to this provider.
    pub(super) fn check_api_binding(&self) -> Result<()> {
        if !self.cloud
            || self.secret.is_empty()
            || !self.api.matches(&self.provider)
            || self.api.saved.as_ref().map(SavedConnection::account) != self.api.active_account
        {
            return Err(RECONNECT.into());
        }
        if !self.api.input.is_empty() {
            return Err("Сохраните новый ключ или отмените замену в настройках модели.".into());
        }
        if self.provider.model.contains(self.secret.as_str())
            || self.provider.endpoint.contains(self.secret.as_str())
        {
            return Err("Не вставляйте ключ в адрес API или ID модели.".into());
        }
        Ok(())
    }

    pub(super) fn api_mode(&mut self, ctx: &Context, enabled: bool) {
        self.cloud = enabled;
        self.consent = false;
        if !enabled {
            self.api_destination_changed();
        } else if self.api.matches(&self.provider)
            && self.secret.is_empty()
            && !self.api.busy()
            && self.api.input.is_empty()
        {
            if let Err(e) = self.api.restore(ctx) {
                self.api.failure(e);
            }
        } else if !self.secret.is_empty()
            && self.api.models.is_empty()
            && !self.api.fetching()
            && self.api.input.is_empty()
        {
            self.fetch_models(ctx);
        }
    }

    pub(super) fn api_destination_changed(&mut self) {
        self.secret.zeroize();
        self.api.active_account = None;
        self.api.disarm();
        self.api.clear_notice();
        self.consent = false;
    }

    pub(super) fn restore_api(&mut self, ctx: &Context) {
        if let Some(s) = &self.api.saved {
            let p = s.provider.clone();
            self.api_destination_changed();
            self.provider = p;
            if let Err(e) = self.api.restore(ctx) {
                self.api.failure(e);
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn check_store(&mut self, ctx: &Context) {
        if self.api.busy()
            || !self.api.can_check_store
            || self.page != Page::Settings
            || !self.accepts_vault_result(ctx)
            || self.api.confirm_forget
        {
            return;
        }
        let io = self.api.backend.clone();
        match self
            .api
            .start(ctx, move || Ok(Update::Checked(io.status())))
        {
            Ok(()) => {
                self.api.checking_store = true;
                self.api.notice = "Проверяю состояние хранилища…".into();
            }
            Err(e) => self.api.storage_failure(e),
        }
    }

    pub(super) fn save_api_key(&mut self, ctx: &Context) {
        self.consent = false;
        let mut p = self.provider.clone();
        if !self.secret.is_empty() {
            match clean(p, Some(&self.secret)) {
                Err(e) => {
                    self.api.failure(e);
                    return;
                }
                Ok(checked) => p = checked,
            }
        }
        match self.api.save(ctx, p) {
            Ok(()) => {
                self.api.cancel_catalog();
                self.secret.zeroize();
                self.api.active_account = None;
            }
            Err(e) => self.api.failure(e),
        }
    }

    pub(super) fn forget_api_key(&mut self, ctx: &Context) {
        self.api_destination_changed();
        if let Err(e) = self.api.forget(ctx) {
            self.api.failure(e);
        }
    }

    pub(super) fn fetch_models(&mut self, ctx: &Context) {
        if let Err(e) = self
            .check_api_binding()
            .and_then(|_| self.api.fetch(ctx, self.provider.clone(), &self.secret))
        {
            self.api.models_notice = e;
            self.api.catalog_error = true;
            self.api.reveal_catalog_error = true;
        }
    }

    pub(super) fn save_model_choice(&mut self) {
        self.consent = false;
        let result = (|| {
            if self.api.busy() {
                return Err(BUSY.into());
            }
            self.check_api_binding()?;
            let old = self.api.saved.as_ref().ok_or(RECONNECT)?;
            let p = clean(self.provider.clone(), Some(self.secret.as_str()))?;
            validate_model(&p.model)?;
            let saved = SavedConnection {
                provider: p,
                namespace: old.namespace.clone(),
            };
            self.api.backend.write(Some(&saved))?;
            self.provider.clone_from(&saved.provider);
            self.api.saved = Some(saved);
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.api.clear_notice();
                self.show_notice("Модель сохранена");
            }
            Err(e) => self.api.failure(e),
        }
    }

    fn activate_api_key(&mut self, ctx: &Context, saved: &SavedConnection, key: Secret) {
        self.api.active_account = Some(saved.account());
        self.secret = key.into_zeroizing();
        self.api.vault = VaultState::Present;
        self.api.clear_notice();
        self.fetch_models(ctx);
    }

    fn apply_vault_result(&mut self, ctx: &Context, result: WorkerResult) {
        let activate =
            std::mem::take(&mut self.api.activate_on_return) && self.accepts_vault_result(ctx);
        self.api.clear_notice();
        match result {
            Err(e) => self.api.failure(e),
            #[cfg(target_os = "linux")]
            Ok(Update::Checked(result)) => {
                if !std::mem::take(&mut self.api.checking_store)
                    || self.page != Page::Settings
                    || !self.accepts_vault_result(ctx)
                {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.api.notice = if self.api.retry && !self.api.input.is_empty() {
                            "Связка доступна и разблокирована. Нажмите «Повторить», чтобы сохранить ключ.".into()
                        } else {
                            "Связка доступна и разблокирована. Ключи не проверялись.".into()
                        };
                        self.api.reveal_notice = true;
                    }
                    Err(e) => self.api.storage_failure(e),
                }
            }
            Ok(Update::Loaded(saved, outcome)) => {
                if !activate
                    || !same_destination(&saved.provider, &self.provider)
                    || self.api.saved.as_ref().map(SavedConnection::account)
                        != Some(saved.account())
                {
                    return;
                }
                match outcome {
                    Ok(Some(key)) => self.activate_api_key(ctx, &saved, key),
                    Ok(None) => {
                        self.api.vault = VaultState::Missing;
                        self.api.failure("Для этого адреса нет ключа в хранилище. Введите ключ или измените адрес.".into());
                    }
                    Err(e) => self.api.storage_failure(e),
                }
            }
            Ok(Update::Bound {
                requested,
                key,
                outcome,
            }) => {
                let current = activate && same_destination(&requested.provider, &self.provider);
                if matches!(outcome, SaveOutcome::Stored) {
                    self.api.vault = VaultState::Present;
                    self.api.saved = Some(requested.clone());
                    if current {
                        self.provider.clone_from(&requested.provider);
                        self.activate_api_key(ctx, &requested, key);
                    }
                    return;
                }
                let (message, storage_failure) = match outcome {
                    SaveOutcome::Unchanged(e) => (format!("Ключ не сохранён. {e}"), false),
                    SaveOutcome::VaultFailure(e) => (format!("Ключ не сохранён. {e}"), true),
                    SaveOutcome::Unconfirmed(e) => {
                        self.api.saved = Some(requested);
                        self.api.vault = VaultState::Unverified;
                        (format!("Запись ключа не подтверждена. {e}"), true)
                    }
                    SaveOutcome::Stored => unreachable!(),
                };
                if current {
                    if storage_failure {
                        self.api.storage_failure(message);
                    } else {
                        self.api.failure(message);
                    }
                    // Only retain a masked draft for an explicit retry in the
                    // same visible form. It can never authorize model traffic.
                    if self.page == Page::Settings {
                        self.api.input = key.into_zeroizing();
                        self.api.editing_key = true;
                        self.api.retry = true;
                    }
                }
            }
            Ok(Update::Forgotten(outcome, deleted)) => {
                if deleted {
                    self.secret.zeroize();
                    self.api.active_account = None;
                    self.api.vault = VaultState::Missing;
                }
                match outcome {
                    Ok(existed) => {
                        self.api.saved = None;
                        self.api.notice = if existed {
                            "Ключ удалён из системного хранилища.".into()
                        } else {
                            "В хранилище ключа не было. Привязка адреса удалена.".into()
                        };
                    }
                    Err(e) if deleted => self.api.failure(format!("В хранилище ключа нет. {e}")),
                    Err(e) => self.api.storage_failure(e),
                }
            }
        }
    }

    pub(super) fn poll_api(&mut self, ctx: &Context) {
        if self.page != Page::Settings {
            self.api.discard_input();
            self.api.confirm_forget = false;
        }
        let raw = self.api.work.as_ref().map(|r| r.try_recv());
        if let Some(Ok(outcome)) = raw {
            self.api.work = None;
            self.apply_vault_result(ctx, outcome);
        } else if matches!(raw, Some(Err(TryRecvError::Disconnected))) {
            self.api.work = None;
            self.api.activate_on_return = false;
            self.api
                .failure("Хранилище не вернуло результат. Проверьте подключение.".into());
        }

        let Some(catalog) = &self.api.catalog else {
            return;
        };
        if !self.accepts_vault_result(ctx)
            || self.api.active_account.as_ref() != Some(&catalog.account)
            || !self.api.matches(&self.provider)
        {
            self.api.cancel_catalog();
            return;
        }
        let result = match catalog.response.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Не удалось получить список моделей.".into()),
            Ok(Ok(list)) if list.is_empty() => {
                Err("Провайдер вернул пустой список моделей.".into())
            }
            Ok(r) => r,
        };
        self.api.catalog = None;
        self.api.catalog_error = result.is_err();
        self.api.reveal_catalog_error = result.is_err() && self.page == Page::Settings;
        match result {
            Ok(list) => {
                self.api.models_notice.clear();
                self.api.models = list;
                self.api.filter.clear();
                self.api.cursor = 0;
            }
            Err(e) => self.api.models_notice = e,
        }
    }
}

#[cfg(test)]
mod tests;
