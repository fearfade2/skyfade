//! Explicit text-only provider selection. Profiles contain no plaintext
//! secrets; only the OS credential store persists API keys. Entering this page
//! does not load keys or initiate a request to a provider.
use super::*;
use crate::{
    provider_store::ProviderStore,
    providers::{self, Kind, Provider},
};
use std::collections::{HashMap, HashSet};
use zeroize::Zeroizing;

type Secret = Arc<Zeroizing<String>>;
const LOCAL: &str = "Локальная модель";
const LIMIT: usize = 80;

fn preset(kind: Kind) -> Provider {
    Provider {
        id: 0,
        kind,
        name: if kind == Kind::Custom {
            String::new()
        } else {
            kind.label().into()
        },
        endpoint: kind.endpoint().into(),
        model: String::new(),
    }
}
fn display_kind(kind: Kind) -> &'static str {
    if kind == Kind::Custom {
        "Свой API"
    } else {
        kind.label()
    }
}
fn host(profile: &Provider) -> Result<String, String> {
    let name = profile.host()?;
    // Require a destination short enough to disclose in full even on the
    // smallest supported control window, never a clipped or elided hostname.
    if name.len() > LIMIT {
        return Err("Для проверки адреса укажите имя сервера до 80 символов.".into());
    }
    Ok(name)
}
struct Form {
    profile: Provider,
    key: Zeroizing<String>,
    previous: Option<Secret>,
    models: Vec<String>,
    filter: String,
    deleting: bool,
    forgetting: bool,
    version: u64,
}
impl Form {
    fn new(profile: Provider, previous: Option<Secret>, version: u64) -> Self {
        Self {
            profile,
            key: Zeroizing::new(String::new()),
            previous,
            models: Vec::new(),
            filter: String::new(),
            deleting: false,
            forgetting: false,
            version,
        }
    }
    fn reset_key(&mut self) {
        self.key = Zeroizing::new(String::new());
        self.previous = None;
        self.reset_models();
        self.version = self.version.wrapping_add(1);
    }
    fn reset_models(&mut self) {
        self.models.clear();
        self.filter.clear();
        self.deleting = false;
        self.forgetting = false;
    }
    fn choose(&mut self, kind: Kind) {
        if kind == self.profile.kind {
            return;
        }
        let id = self.profile.id;
        self.profile = preset(kind);
        self.profile.id = id;
        self.reset_key();
    }
    fn key(&self) -> Result<Secret, String> {
        if self.key.is_empty() {
            if let Some(key) = &self.previous {
                return Ok(key.clone());
            }
        }
        providers::validate_key(&self.key)?;
        Ok(Arc::new(self.key.clone()))
    }
    fn check(&self, models_only: bool) -> Result<(Provider, Secret), String> {
        let mut p = self.profile.clone();
        p.name = p.name.trim().to_owned();
        p.model = p.model.trim().to_owned();
        p.endpoint = providers::validate_base(p.kind, &p.endpoint)?;
        host(&p)?;
        let key = self.key()?;
        if [&p.name, &p.model, &p.endpoint]
            .iter()
            .any(|field| field.contains(key.as_str()))
        {
            return Err(
                "Поле профиля содержит API-ключ. Оставьте ключ только в защищённом поле.".into(),
            );
        }
        if !models_only {
            p.validate()?;
        }
        Ok((p, key))
    }
}
#[derive(Clone, Copy)]
enum CredentialOp {
    Load { select: bool },
    Save,
    Forget { remove: bool },
}
#[derive(Clone, Copy)]
struct CredentialTag {
    id: u64,
    view: u64,
    form: Option<u64>,
    op: CredentialOp,
}
type CredentialResult = Result<Option<Secret>, String>;

struct CredentialWork {
    tag: CredentialTag,
    rx: Receiver<CredentialResult>,
}

#[cfg(not(test))]
fn run_credential(op: CredentialOp, account: &str, key: Option<Secret>) -> CredentialResult {
    use crate::keyring;
    match op {
        CredentialOp::Load { .. } => keyring::load(account)
            .map(|value| value.map(|key| Arc::new(key.into_zeroizing())))
            .map_err(|e| e.to_string()),
        CredentialOp::Save => {
            let key = key.ok_or("Введите API-ключ.")?;
            let sealed =
                keyring::Secret::from_zeroizing((*key).clone()).map_err(|e| e.to_string())?;
            keyring::save(account, &sealed).map_err(|e| e.to_string())?;
            Ok(Some(key))
        }
        CredentialOp::Forget { .. } => {
            keyring::delete(account).map_err(|e| e.to_string())?;
            Ok(None)
        }
    }
}

pub(super) struct Profiles {
    store: ProviderStore,
    keys: HashMap<u64, Secret>,
    missing: HashSet<u64>,
    credential_work: Option<CredentialWork>,
    credential_wake: Option<Context>,
    ready_selection: Option<u64>,
    #[cfg(test)]
    vault: HashMap<String, Secret>,
    #[cfg(test)]
    vault_next_error: Option<String>,
    selected: Option<u64>,
    form: Option<Form>,
    version: u64,
    pub open: bool,
    feedback: Option<(String, Signal)>,
}
impl Profiles {
    pub fn new() -> Self {
        Self {
            store: if cfg!(test) {
                ProviderStore::default()
            } else {
                ProviderStore::load()
            },
            keys: HashMap::new(),
            missing: HashSet::new(),
            credential_work: None,
            credential_wake: None,
            ready_selection: None,
            #[cfg(test)]
            vault: HashMap::new(),
            #[cfg(test)]
            vault_next_error: None,
            selected: None,
            form: None,
            version: 0,
            open: false,
            feedback: None,
        }
    }
    pub fn close(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.open = false;
        self.form = None;
        self.feedback = None;
        self.ready_selection = None;
    }
    pub fn local(&mut self) {
        self.selected = None;
    }
    pub fn selected(&self) -> Option<&Provider> {
        self.store
            .profiles()
            .iter()
            .find(|p| Some(p.id) == self.selected)
    }
    pub fn error(&mut self, e: String) {
        self.feedback = Some((e, Signal::Error));
    }
    fn notify(&mut self, text: &str) {
        self.feedback = Some((text.into(), Signal::Info));
    }
    pub fn credentials_pending(&self) -> bool {
        self.credential_work.is_some()
    }
    fn profile(&self, id: u64) -> Option<&Provider> {
        self.store.profiles().iter().find(|p| p.id == id)
    }
    fn tag(&self, id: u64, op: CredentialOp) -> CredentialTag {
        CredentialTag {
            id,
            view: self.version,
            form: self.form.as_ref().map(|form| form.version),
            op,
        }
    }
    fn start_credential(
        &mut self,
        tag: CredentialTag,
        account: String,
        key: Option<Secret>,
    ) -> Result<(), String> {
        if self.credentials_pending() {
            return Err("Дождитесь системного хранилища.".into());
        }
        #[cfg(not(test))]
        {
            let wake = self.credential_wake.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            thread::Builder::new()
                .name("skyfade-keyring".into())
                .spawn(move || {
                    let result = run_credential(tag.op, &account, key);
                    let _ = tx.send(result);
                    if let Some(wake) = wake {
                        wake.request_repaint();
                    }
                })
                .map_err(|_| "Не удалось открыть системное хранилище.".to_owned())?;
            self.credential_work = Some(CredentialWork { tag, rx });
        }
        #[cfg(test)]
        {
            let result = if let Some(error) = self.vault_next_error.take() {
                Err(error)
            } else {
                Ok(match tag.op {
                    CredentialOp::Load { .. } => self.vault.get(&account).cloned(),
                    CredentialOp::Save => {
                        let key = key.expect("a save always has a candidate key");
                        self.vault.insert(account, key.clone());
                        Some(key)
                    }
                    CredentialOp::Forget { .. } => {
                        self.vault.remove(&account);
                        None
                    }
                })
            };
            self.finish_credential(tag, result);
        }
        Ok(())
    }
    fn poll_credentials(&mut self, ctx: &Context) -> Option<u64> {
        if self.credential_wake.is_none() {
            self.credential_wake = Some(ctx.clone());
        }
        if let Some(work) = &self.credential_work {
            let result = match work.rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => {
                    Err("Не удалось завершить операцию системного хранилища.".into())
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(90));
                    return None;
                }
            };
            let tag = work.tag;
            self.credential_work = None;
            self.finish_credential(tag, result);
        }
        self.ready_selection.take()
    }
    fn finish_credential(&mut self, tag: CredentialTag, result: CredentialResult) {
        let current_view = self.open && tag.view == self.version;
        if matches!(tag.op, CredentialOp::Load { .. }) && !current_view {
            return;
        }
        let same_form = current_view
            && self
                .form
                .as_ref()
                .is_some_and(|form| form.profile.id == tag.id && Some(form.version) == tag.form);
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                let context = match tag.op {
                    CredentialOp::Load { .. } => "Не удалось прочитать ключ",
                    CredentialOp::Save => {
                        "Профиль сохранён; сохранение нового ключа не подтверждено"
                    }
                    CredentialOp::Forget { .. } => "Удаление ключа не подтверждено",
                };
                self.error(format!("{context}. {error}"));
                return;
            }
        };
        match tag.op {
            CredentialOp::Load { select } => {
                if let Some(key) = value {
                    self.missing.remove(&tag.id);
                    self.keys.insert(tag.id, key.clone());
                    if same_form {
                        if let Some(form) = &mut self.form {
                            form.previous = Some(key);
                        }
                    }
                    if select && current_view && self.form.is_none() {
                        self.ready_selection = Some(tag.id);
                    }
                    self.notify("Ключ доступен в системном хранилище.");
                } else {
                    self.keys.remove(&tag.id);
                    self.missing.insert(tag.id);
                    if select && current_view && self.form.is_none() {
                        self.edit(Some(tag.id));
                    }
                    self.notify("Для этого профиля нет ключа. Укажите API-ключ.");
                }
            }
            CredentialOp::Save => {
                if let Some(key) = value {
                    self.keys.insert(tag.id, key);
                    self.missing.remove(&tag.id);
                    if same_form {
                        self.form = None;
                    }
                    self.notify("Профиль и ключ сохранены. Нажмите «Выбрать», чтобы использовать их в чате.");
                }
            }
            CredentialOp::Forget { remove } => {
                self.keys.remove(&tag.id);
                self.missing.insert(tag.id);
                if self.selected == Some(tag.id) {
                    self.local();
                }
                if same_form {
                    if let Some(form) = &mut self.form {
                        form.reset_key();
                    }
                }
                if remove {
                    let mut next = self.store.clone();
                    if !next.remove(tag.id) {
                        self.error("Ключ удалён, но профиль уже недоступен.".into());
                        return;
                    }
                    if !cfg!(test) && next.save().is_err() {
                        self.error(
                            "Ключ удалён, но профиль не удалось удалить из настроек.".into(),
                        );
                        return;
                    }
                    self.store = next;
                    self.missing.remove(&tag.id);
                    if same_form {
                        self.form = None;
                    }
                    self.notify("Профиль и ключ удалены.");
                } else {
                    self.notify("Ключ удалён из системного хранилища и памяти.");
                }
            }
        }
    }
    fn load_credential(&mut self, id: u64, select: bool) {
        if self.profile(id).is_none() || self.credentials_pending() {
            return;
        }
        let account = if self.missing.contains(&id) {
            None
        } else {
            self.store.credential_id(id)
        };
        let tag = self.tag(id, CredentialOp::Load { select });
        if let Some(account) = account {
            self.notify("Читаю ключ из системного хранилища…");
            if let Err(e) = self.start_credential(tag, account, None) {
                self.error(e);
            }
        } else if self.missing.insert(id) || select {
            self.finish_credential(tag, Ok(None));
        }
    }
    fn destination_locked(&self, id: u64) -> bool {
        id != 0 && !self.missing.contains(&id) && self.store.credential_id(id).is_some()
    }
    fn edit(&mut self, id: Option<u64>) {
        if self.credentials_pending() {
            return;
        }
        let Some(profile) = id.map_or_else(
            || Some(preset(Kind::OpenAi)),
            |id| self.store.profiles().iter().find(|p| p.id == id).cloned(),
        ) else {
            self.error("Профиль больше не доступен.".into());
            return;
        };
        let key = self.keys.get(&profile.id).cloned();
        self.version = self.version.wrapping_add(1);
        self.form = Some(Form::new(profile, key, self.version));
        self.feedback = None;
        if let Some(id) = id {
            if !self.keys.contains_key(&id) {
                self.load_credential(id, false);
            }
        }
    }
    fn commit(&mut self) -> Result<(), String> {
        if self.credentials_pending() {
            return Err("Дождитесь системного хранилища.".into());
        }
        let form = self.form.as_ref().ok_or("Сначала откройте профиль.")?;
        let (p, key) = form.check(false)?;
        let same_destination = self
            .profile(p.id)
            .is_some_and(|old| (old.kind, old.endpoint.as_str()) == (p.kind, p.endpoint.as_str()));
        if p.id != 0 && !same_destination && self.destination_locked(p.id) {
            return Err("Сначала забудьте ключ прежнего адреса.".into());
        }
        let retain_key = same_destination && form.key.is_empty() && form.previous.is_some();
        // A pasted key for a *different* profile is not public metadata either.
        if self.keys.values().any(|session| {
            [&p.name, &p.model, &form.profile.endpoint]
                .iter()
                .any(|value| value.contains(session.as_str()))
        }) {
            return Err("Поле профиля содержит ключ из этого сеанса.".into());
        }
        let mut next = self.store.clone();
        let id = next.upsert(p)?;
        let account = next
            .credential_id(id)
            .ok_or("Не удалось создать запись системного хранилища.")?;
        if !cfg!(test) {
            next.save()?;
        }
        self.store = next;
        if self.selected == Some(id) {
            self.local();
        }
        if retain_key {
            self.form = None;
            self.notify("Профиль сохранён. Ключ не изменён.");
            return Ok(());
        }
        // A failed secure write leaves a safe, editable profile, never a
        // plaintext fallback. Its id also stays stable across a retry.
        if let Some(form) = &mut self.form {
            form.profile.id = id;
        }
        self.keys.remove(&id);
        self.missing.remove(&id);
        self.notify("Сохраняю ключ в системном хранилище…");
        if let Err(e) = self.start_credential(self.tag(id, CredentialOp::Save), account, Some(key))
        {
            return Err(format!("Профиль сохранён; новый ключ не сохранён. {e}"));
        }
        Ok(())
    }
    fn forget(&mut self, remove: bool) -> Result<(), String> {
        if self.credentials_pending() {
            return Err("Дождитесь системного хранилища.".into());
        }
        let form = self.form.as_ref().ok_or("Профиль не найден.")?;
        if !(if remove {
            form.deleting
        } else {
            form.forgetting
        }) {
            return Err("Подтвердите удаление.".into());
        }
        let id = form.profile.id;
        // A timeout may happen after the vault accepted the deletion. Do
        // not continue using a cached key while its status is uncertain.
        self.keys.remove(&id);
        self.missing.remove(&id);
        if self.selected == Some(id) {
            self.local();
        }
        if let Some(form) = &mut self.form {
            form.reset_key();
            form.forgetting = !remove;
            form.deleting = remove;
        }
        let tag = self.tag(id, CredentialOp::Forget { remove });
        if let Some(account) = self.store.credential_id(id) {
            self.notify("Удаляю ключ из системного хранилища…");
            self.start_credential(tag, account, None)?;
        } else {
            self.finish_credential(tag, Ok(None));
        }
        Ok(())
    }
    fn credentials(&self, id: u64) -> Result<(Provider, Secret), String> {
        let p = self
            .store
            .profiles()
            .iter()
            .find(|p| p.id == id)
            .ok_or("Профиль недоступен.")?;
        p.validate()?;
        host(p)?;
        let key = self
            .keys
            .get(&id)
            .ok_or("Укажите API-ключ для этого профиля.")?;
        Ok((p.clone(), key.clone()))
    }
    pub fn catalog(&mut self, list: Vec<String>) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let count = list.len();
        form.models = list;
        self.feedback = Some((
            if count == 0 {
                "Провайдер не вернул модели. Введите ID вручную.".into()
            } else {
                format!("Найдено моделей: {count}. Откройте список или укажите ID вручную.")
            },
            Signal::Info,
        ));
    }
}

impl Desk {
    pub(super) fn poll_credentials(&mut self, ctx: &Context) {
        if let Some(id) = self.connections.poll_credentials(ctx) {
            self.select_connection(id);
        }
    }

    pub(super) fn provider_page(&mut self, show: bool) {
        if !show {
            if self
                .work
                .as_ref()
                .is_some_and(|job| job.kind == Job::Models)
            {
                self.work = None;
            }
            self.connections.close();
        } else if !self.demo
            && self.work.is_none()
            && self.appearance.editing.is_none()
            && self.review.is_none()
        {
            self.connections.open = true;
        }
    }
    pub(super) fn remote_talk(&mut self, ctx: &Context, text: String) {
        if self.demo
            || self.mode != Mode::Talk
            || self.settings_open()
            || self.work.is_some()
            || self.review.is_some()
            || self.connections.credentials_pending()
        {
            return;
        }
        let Some(id) = self.connections.selected else {
            return;
        };
        let (profile, key) = match self.connections.credentials(id) {
            Ok(pair) => pair,
            Err(e) => {
                self.note(e, Signal::Error);
                return;
            }
        };
        let thread_id = self.chat.active().id;
        if let Err(e) = self.chat.push(Role::User, text.clone()) {
            self.note(e, Signal::Warn);
            return;
        }
        self.reset_edit();
        self.share_context = false;
        self.note(format!("Жду ответ: {}.", profile.name), Signal::Info);
        // Intentionally only a single text string, never chat history, images,
        // voice files, selected window metadata, a tool list or desktop actions.
        self.start(ctx, Job::Chat, move |flag| {
            providers::chat(&profile, &key, &text, flag)
                .map(|reply| Observation::Remote(thread_id, id, reply))
        });
    }
    pub(super) fn remote_reply(&mut self, thread: u64, id: u64, text: String) {
        if !self.demo
            && self.mode == Mode::Talk
            && !self.settings_open()
            && self.chat.active().id == thread
            && self.connections.selected == Some(id)
        {
            self.record(Role::Assistant, text);
            self.note(
                "Ответ провайдера. Действия не выполнялись.",
                Signal::Success,
            );
        }
    }
    fn fetch_models(&mut self, ctx: &Context) {
        if self.demo
            || !self.connections.open
            || self.work.is_some()
            || self.review.is_some()
            || self.connections.credentials_pending()
        {
            return;
        }
        let Some(form) = self.connections.form.as_ref() else {
            return;
        };
        let (profile, key) = match form.check(true) {
            Ok(data) => data,
            Err(e) => {
                self.connections.error(e);
                return;
            }
        };
        self.connections.notify("Запрашиваю список моделей…");
        self.start(ctx, Job::Models, move |flag| {
            providers::models(&profile, &key, flag).map(Observation::Models)
        });
        if self.work.is_none() {
            self.connections
                .error("Не удалось запустить запрос.".into());
        }
    }
    pub(super) fn provider_chip(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let active = self.connections.selected();
        let local = active.is_none();
        let label = active.map_or("Локально", |p| p.name.as_str());
        let hit = touch(
            ui,
            r,
            "provider-chip",
            "Провайдер чата",
            self.work.is_none(),
        );
        let p = ui.painter();
        if hit.hovered() {
            p.rect_filled(r, 9, s.hover);
        }
        let fg = if local { s.muted } else { s.key };
        let left = r.left() + if local { 38. } else { 6. };
        let icon = if local {
            Symbol::Lock
        } else {
            Symbol::Providers
        };
        icon.draw(p, pos2(left + 10., r.center().y), 16., fg);
        short(
            p,
            area(left + 24., r.top(), r.right() - left - 49., r.height()),
            label,
            13.,
            fg,
        );
        Symbol::Down.draw(p, r.right_center() - vec2(12., 0.), 13., fg);
        s.ring(ui, r, &hit);
        if hit
            .on_hover_text("Выбрать провайдера текстового чата")
            .clicked()
        {
            self.provider_page(true);
        }
    }

    pub(super) fn providers_ui(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let b = centered(
            r.center(),
            (r.width() - 54.).min(758.),
            r.height().min(668.) - 32.,
        );
        if self.connections.form.is_some() {
            self.provider_form(ui, b, s);
        } else {
            self.provider_list(ui, b, s);
        }
    }
    fn provider_list(&mut self, ui: &mut Ui, b: Rect, s: Skin) {
        let p = ui.painter().clone();
        let busy = self.connections.credentials_pending();
        p.text(
            b.left_top() + vec2(0., 19.),
            Align2::LEFT_CENTER,
            "Провайдеры",
            bold(25.),
            s.text,
        );
        let add = area(b.right() - 145., b.top(), 145., 39.);
        if s.button(
            ui,
            add,
            "create-provider",
            "+   Добавить",
            Tone::Primary,
            !busy,
        )
        .clicked()
        {
            self.connections.edit(None);
            return;
        }
        prose(&p,area(b.left(),b.top()+49.,b.width(),41.),"Выберите модель для текстового чата. Команды, снимки и звук не передаются провайдерам.",14.,s.muted);
        let body = area(b.left(), b.top() + 117., b.width(), b.height() - 201.);
        let mut u = child(ui, body, "providers");
        let mut choose = None;
        let mut edit = None;
        let profiles = self.connections.store.profiles();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut u, |ui| {
                for entry in std::iter::once(None).chain(profiles.iter().map(Some)) {
                    let (id, name, meta) = match entry {
                        Some(t) => (
                            t.id,
                            t.name.as_str(),
                            format!(
                                "{}   ·   {}",
                                t.host().unwrap_or_else(|_| "Проверьте адрес".into()),
                                t.model
                            ),
                        ),
                        None => (0, LOCAL, "llama.cpp   ·   127.0.0.1:8080".to_owned()),
                    };
                    let selected = self.connections.selected.unwrap_or(0) == id;
                    let needs_key = id != 0 && self.connections.missing.contains(&id);
                    let (_, r) = ui.allocate_space(vec2(ui.available_width() - 12., 78.));
                    let p = ui.painter().clone();
                    let c = r.left_center() + vec2(20., 0.);
                    let fg = if selected { s.key } else { s.muted };
                    p.circle_filled(c, 19., if selected { s.tint } else { s.hover });
                    if id == 0 {
                        Symbol::Lock.draw(&p, c, 18., fg);
                    } else {
                        let initial = entry
                            .map(|t| t.kind.label())
                            .unwrap_or("A")
                            .chars()
                            .next()
                            .unwrap_or('A');
                        p.text(c, Align2::CENTER_CENTER, initial, bold(14.), fg);
                    }
                    let space = r.width() - 235.;
                    let name_r = area(r.left() + 55., r.top() + 11., space, 26.);
                    let note_r = area(r.left() + 55., r.top() + 39., space, 26.);
                    short(&p, name_r, name, 16., s.text);
                    short(&p, note_r, &meta, 13., s.muted);
                    ui.interact(
                        note_r,
                        ui.make_persistent_id(("endpoint", id)),
                        Sense::hover(),
                    )
                    .on_hover_text(&meta);
                    let select = area(r.right() - 122., r.center().y - 18., 122., 36.);
                    if selected {
                        Symbol::Tick.draw(&p, select.left_center() + vec2(18., 0.), 16., s.key);
                        label(
                            &p,
                            select.left_center() + vec2(34., 0.),
                            "Выбрано",
                            13.,
                            s.key,
                        );
                    } else if s
                        .button(
                            ui,
                            select,
                            &format!("select-{id}"),
                            if needs_key {
                                "Указать ключ"
                            } else {
                                "Выбрать"
                            },
                            Tone::Plain,
                            !busy,
                        )
                        .clicked()
                    {
                        if needs_key {
                            edit = Some(id);
                        } else {
                            choose = Some(id);
                        }
                    }
                    if id != 0
                        && s.icon_button(
                            ui,
                            centered(select.left_center() - vec2(25., 0.), 32., 32.),
                            &format!("edit-{id}"),
                            Symbol::New,
                            "Изменить профиль или ключ",
                            !busy,
                        )
                        .clicked()
                    {
                        edit = Some(id);
                    }
                    p.line_segment(
                        [r.left_bottom(), r.right_bottom()],
                        Stroke::new(1.0_f32, s.line),
                    );
                }
            });
        let (text, color) = if let Some((note, signal)) = &self.connections.feedback {
            (note.as_str(), s.signal(*signal))
        } else {
            (
                "Ключи хранятся в системном хранилище. При запуске выбран локальный чат.",
                s.faint,
            )
        };
        prose(
            &p,
            area(b.left(), b.bottom() - 63., b.width(), 58.),
            text,
            13.,
            color,
        );
        if let Some(id) = edit {
            self.connections.edit(Some(id));
        }
        if let Some(id) = choose {
            self.select_connection(id);
        }
    }
    fn select_connection(&mut self, id: u64) {
        if self.demo
            || !self.connections.open
            || self.review.is_some()
            || self.work.is_some()
            || self.connections.credentials_pending()
        {
            return;
        }
        if id == 0 {
            self.connections.local();
        } else {
            if !self.connections.keys.contains_key(&id) {
                self.connections.load_credential(id, true);
                return;
            }
            if let Err(e) = self.connections.credentials(id) {
                self.connections.error(e);
                return;
            }
            self.connections.selected = Some(id);
        }
        self.share_context = false;
        self.forget_frame();
        self.target = None;
        self.picker = None;
        self.inspector = false;
        self.connections.close();
        // The profile is usable for Talk only. Never reinterpret an editor
        // command, a transcript or screenshot request as outgoing chat.
        if self.mode != Mode::Talk {
            self.switch_mode(Mode::Talk);
        }
        self.note(
            if id == 0 {
                "Выбрана локальная модель."
            } else {
                "Провайдер выбран. Ничего не отправлено."
            },
            Signal::Info,
        );
    }
    fn provider_form(&mut self, ui: &mut Ui, b: Rect, s: Skin) {
        let group = self
            .connections
            .form
            .as_ref()
            .map_or(0, |form| form.profile.id);
        let destination_locked = self.connections.destination_locked(group);
        let credential_busy = self.connections.credentials_pending();
        let network_busy = self.work.is_some();
        let Some(form) = self.connections.form.as_mut() else {
            return;
        };
        let running = credential_busy || network_busy;
        let p = ui.painter().clone();
        let pending = form.profile.id == 0;
        p.text(
            b.left_top() + vec2(0., 18.),
            Align2::LEFT_CENTER,
            if pending {
                "Новый провайдер"
            } else {
                "Изменить профиль"
            },
            bold(25.),
            s.text,
        );
        let y = b.top() + 58.;
        let w = (b.width() - 24.) / 4.;
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let slot = area(b.left() + i as f32 * (w + 8.), y, w, 37.);
            let style = if form.profile.kind == kind {
                Tone::Selected
            } else {
                Tone::Plain
            };
            let hit = s.button(
                ui,
                slot,
                kind.key(),
                display_kind(kind),
                style,
                !running && !destination_locked,
            );
            let hit = if destination_locked {
                hit.on_hover_text("Сначала забудьте ключ прежнего адреса")
            } else {
                hit
            };
            if hit.clicked() && kind != form.profile.kind {
                form.choose(kind);
                self.connections.feedback = None;
            }
        }
        let rows_y = y + 65.;
        let row_h = ((b.height() - 285.) / 4.).clamp(54., 70.);
        let gutter = if b.width() > 680. { 163. } else { 133. };
        let row = |i: f32, label_text: &str| {
            let cy = rows_y + i * row_h + 21.;
            label(&p, pos2(b.left() + 1., cy), label_text, 14., s.text);
            area(b.left() + gutter, cy - 21., b.width() - gutter, 42.)
        };
        let mut dirty = false;
        let name = row(0., "Название");
        dirty |= field(
            ui,
            s,
            name,
            ("profile-name", form.version),
            &mut form.profile.name,
            "Например, Рабочий",
            !running,
        );
        let endpoint = row(1., "Базовый URL");
        if form.profile.kind == Kind::Custom && !destination_locked {
            if field(
                ui,
                s,
                endpoint,
                ("endpoint", form.version),
                &mut form.profile.endpoint,
                "https://api.example.com/v1",
                !running,
            ) {
                // Editing even a single character revokes reuse for this draft.
                form.key = Zeroizing::new(String::new());
                form.previous = None;
                form.reset_models();
                dirty = true;
            }
        } else {
            p.rect_filled(endpoint, 9, s.hover);
            short(
                &p,
                endpoint.shrink2(vec2(12., 2.)),
                &form.profile.endpoint,
                13.,
                s.muted,
            );
            ui.interact(
                endpoint,
                ui.make_persistent_id("url-readonly"),
                Sense::hover(),
            )
            .on_hover_text(
                if destination_locked && form.profile.kind == Kind::Custom {
                    "Сначала забудьте ключ прежнего адреса"
                } else {
                    &form.profile.endpoint
                },
            );
        }
        let key_row = row(2., "API-ключ");
        let key_area = area(
            key_row.left(),
            key_row.top(),
            key_row.width() - 106.,
            key_row.height(),
        );
        let id = Id::new(("provider-key", form.version));
        let hint = if form.previous.is_some() {
            "Ключ сохранён"
        } else {
            "Введите API-ключ"
        };
        let mut u = child(ui, key_area.shrink2(vec2(12., 5.)), "provider-secret");
        let focused = ui.memory(|m| m.has_focus(id));
        box_at(
            &p,
            key_area,
            9,
            s.surface,
            if focused { s.key } else { s.line },
        );
        let key = egui::TextEdit::singleline(&mut *form.key)
            .id(id)
            .password(true)
            .interactive(!running)
            .char_limit(1025)
            .font(FontId::proportional(14.))
            .vertical_align(Align::Center)
            .frame(false)
            .hint_text(egui::RichText::new(hint).color(s.faint).size(13.));
        let key_edit = u.add_sized(u.available_size(), key);
        // Password mode masks copy/accessibility but the widget's undo buffer
        // normally still keeps plaintext edits. Clear it every frame.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state.clear_undoer();
            egui::TextEdit::store_state(ui.ctx(), id, state);
        }
        if key_edit.changed() {
            form.previous = None;
            form.reset_models();
            dirty = true;
        }
        let forget = area(key_row.right() - 99., key_row.top(), 99., 42.);
        let mut forget_key = false;
        if s.button(
            ui,
            forget,
            "forget-key",
            if form.forgetting {
                "Удалить ключ?"
            } else {
                "Забыть"
            },
            if form.forgetting {
                Tone::Danger
            } else {
                Tone::Quiet
            },
            !running && (!pending || !form.key.is_empty()),
        )
        .on_hover_text("Удалить ключ этого профиля из системного хранилища и памяти")
        .clicked()
        {
            if form.forgetting {
                forget_key = true;
            } else {
                form.forgetting = true;
                form.deleting = false;
            }
        }
        let model_row = row(3., "ID модели");
        let model_input = area(
            model_row.left(),
            model_row.top(),
            model_row.width() - 151.,
            42.,
        );
        dirty |= field(
            ui,
            s,
            model_input,
            ("model", form.version),
            &mut form.profile.model,
            "Введите ID или выберите",
            !running,
        );
        let catalog = area(model_row.right() - 143., model_row.top(), 143., 42.);
        let mut fetch = false;
        if network_busy {
            if s.button(ui, catalog, "cancel-list", "Остановить", Tone::Danger, true)
                .clicked()
            {
                self.work = None;
                self.connections.feedback = Some(("Запрос остановлен.".into(), Signal::Info));
            }
        } else if credential_busy {
            s.button(
                ui,
                catalog,
                "vault-running",
                "Получить список",
                Tone::Plain,
                false,
            );
        } else if form.models.is_empty() {
            fetch = s
                .button(
                    ui,
                    catalog,
                    "fetch-list",
                    "Получить список",
                    Tone::Plain,
                    true,
                )
                .on_hover_text("Запросить список моделей у этого провайдера с указанным ключом")
                .clicked();
        } else {
            let popup = ui.make_persistent_id(("model-popup", form.version));
            let hit = s.button(
                ui,
                catalog,
                "pick-model",
                &format!("Модели · {}", form.models.len()),
                Tone::Plain,
                true,
            );
            if hit.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_above_or_below_widget(
                ui,
                popup,
                &hit,
                egui::AboveOrBelow::Above,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_min_width(327.);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut form.filter)
                                .char_limit(160)
                                .hint_text("Найти модель")
                                .desired_width(218.),
                        );
                        if ui.button("Обновить").clicked() {
                            fetch = true;
                            ui.memory_mut(|m| m.close_popup());
                        }
                    });
                    let filter = form.filter.to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(207.)
                        .show(ui, |ui| {
                            let mut count = 0;
                            for name in form
                                .models
                                .iter()
                                .filter(|n| n.to_lowercase().contains(&filter))
                            {
                                count += 1;
                                let (_, row) = ui.allocate_space(vec2(321., 30.));
                                let hit = touch(ui, row, ("model", name), name, true);
                                if hit.hovered() {
                                    ui.painter().rect_filled(row, 6, s.hover);
                                }
                                short(
                                    ui.painter(),
                                    row.shrink2(vec2(9., 0.)),
                                    name,
                                    13.,
                                    if form.profile.model == *name {
                                        s.key
                                    } else {
                                        s.text
                                    },
                                );
                                if hit.on_hover_text(name).clicked() {
                                    form.profile.model = name.clone();
                                    dirty = true;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                            if count == 0 {
                                ui.label("Нет совпадений");
                            }
                        });
                },
            );
        }
        if dirty {
            self.connections.feedback = None;
            form.deleting = false;
            form.forgetting = false;
        }
        let buttons = area(b.left(), b.bottom() - 40., b.width(), 40.);
        let help_top = model_row.bottom() + 8.;
        let help = area(b.left(), help_top, b.width(), buttons.top() - help_top - 6.);
        let destination = host(&form.profile).unwrap_or_else(|_| "указанному HTTPS-серверу".into());
        let base=format!("Ключ сохраняется в системном хранилище. «Получить список» отправит его на {destination}.");
        prose(
            &p,
            area(help.left(), help.top(), help.width(), 40.),
            &base,
            13.,
            s.muted,
        );
        if let Some((text, signal)) = &self.connections.feedback {
            prose(
                &p,
                area(
                    help.left(),
                    help.top() + 42.,
                    help.width(),
                    (help.height() - 42.).max(40.),
                ),
                text,
                13.,
                s.signal(*signal),
            );
        }
        let mut remove = false;
        if !pending
            && s.button(
                ui,
                area(b.left(), buttons.top(), 142., 40.),
                "remove-profile",
                if form.deleting {
                    "Точно удалить?"
                } else {
                    "Удалить"
                },
                Tone::Danger,
                !running,
            )
            .clicked()
        {
            if form.deleting {
                remove = true;
            } else {
                form.deleting = true;
                form.forgetting = false;
            }
        }
        let save = area(b.right() - 161., buttons.top(), 161., 40.);
        let cancel = area(save.left() - 117., save.top(), 106., 40.);
        if s.button(
            ui,
            cancel,
            "leave-profile",
            "Отмена",
            Tone::Quiet,
            !credential_busy,
        )
        .clicked()
        {
            self.work = None;
            self.connections.form = None;
            self.connections.feedback = None;
        } else if fetch {
            self.fetch_models(ui.ctx());
        } else if remove || forget_key {
            if let Err(e) = self.connections.forget(remove) {
                self.connections.error(e);
            }
        } else if s
            .button(
                ui,
                save,
                "save-profile",
                "Сохранить",
                Tone::Primary,
                !running,
            )
            .clicked()
        {
            if let Err(e) = self.connections.commit() {
                self.connections.error(e);
            }
        }
    }
}

fn field(
    ui: &mut Ui,
    s: Skin,
    r: Rect,
    key: (&str, u64),
    value: &mut String,
    hint: &str,
    enabled: bool,
) -> bool {
    let id = Id::new(key);
    let focused = ui.memory(|m| m.has_focus(id));
    box_at(
        ui.painter(),
        r,
        9,
        s.surface,
        if focused { s.key } else { s.line },
    );
    let mut u = child(ui, r.shrink2(vec2(12., 4.)), key.0);
    let edit = egui::TextEdit::singleline(value)
        .id(id)
        .interactive(enabled)
        .char_limit(1025)
        .font(FontId::proportional(14.))
        .vertical_align(Align::Center)
        .frame(false)
        .hint_text(egui::RichText::new(hint).size(13.).color(s.faint));
    u.add_sized(u.available_size(), edit).changed()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_preset_forgets_pending_secret_catalog_and_selection() {
        let mut f = Form::new(
            preset(Kind::OpenAi),
            Some(Arc::new(Zeroizing::new("LOCAL_TEST_123".into()))),
            1,
        );
        f.models = vec!["old-model".into()];
        f.deleting = true;
        f.choose(Kind::OpenRouter);
        assert!(f.key().is_err() && f.models.is_empty() && !f.deleting);
        assert_eq!(f.profile.endpoint, Kind::OpenRouter.endpoint());
        let signed = Zeroizing::new("LOCAL_TEST_456".into());
        f.key = signed;
        f.choose(Kind::Custom);
        assert!(f.key.is_empty() && f.profile.endpoint.is_empty());
        assert!(f.check(true).is_err());
    }
    #[test]
    fn plaintext_key_in_saved_metadata_is_refused() {
        let mut f = Form::new(preset(Kind::OpenAi), None, 5);
        let fake = "TEST_ONLY_KEY";
        f.key = Zeroizing::new(fake.to_string());
        f.profile.model = "dummy-model".into();
        assert!(f.check(false).is_ok());
        f.profile.name = format!("prefix {fake}");
        assert!(f.check(false).is_err());
        f.profile.name = "public".into();
        f.profile.model = format!("fake-{fake}");
        assert!(f.check(false).is_err());
    }

    fn secure_profile() -> (Profiles, u64) {
        let mut profiles = Profiles::new();
        profiles.open = true;
        profiles.edit(None);
        let form = profiles.form.as_mut().unwrap();
        form.choose(Kind::Custom);
        form.profile.name = "Тестовый профиль".into();
        form.profile.endpoint = "https://fixture.example/v1".into();
        form.profile.model = "test-dummy".into();
        form.key = Zeroizing::new("FAKE_KEY_01234".into());
        profiles.commit().unwrap();
        let id = profiles.store.profiles()[0].id;
        (profiles, id)
    }

    #[test]
    fn encrypted_key_is_resolved_on_demand_and_forgotten_explicitly() {
        let (initial, id) = secure_profile();
        let account = initial.store.credential_id(id).unwrap();
        let mut reopened = Profiles::new();
        // The metadata and credential vault are independent stores.
        reopened.store = initial.store;
        reopened.vault = initial.vault;
        reopened.open = true;
        assert!(reopened.selected().is_none() && reopened.keys.is_empty());
        assert!(reopened.credentials(id).is_err());
        reopened.load_credential(id, true);
        assert_eq!(reopened.poll_credentials(&Context::default()), Some(id));
        assert_eq!(
            reopened.credentials(id).unwrap().1.as_str(),
            "FAKE_KEY_01234"
        );
        reopened.selected = Some(id);
        reopened.edit(Some(id));
        assert!(reopened.form.as_ref().unwrap().key.is_empty());
        assert!(reopened.forget(false).is_err());
        reopened.form.as_mut().unwrap().forgetting = true;
        reopened.forget(false).unwrap();
        assert!(!reopened.vault.contains_key(&account));
        assert!(reopened.selected().is_none() && reopened.credentials(id).is_err());
        assert!(reopened.profile(id).is_some());
        assert!(!reopened.destination_locked(id));
    }

    #[test]
    fn destination_change_never_reuses_old_secure_account() {
        let (mut profiles, id) = secure_profile();
        let old_account = profiles.store.credential_id(id).unwrap();
        profiles.edit(Some(id));
        let form = profiles.form.as_mut().unwrap();
        form.profile.endpoint = "https://other.example/v1".into();
        assert!(profiles.commit().unwrap_err().contains("прежнего адреса"));
        assert_eq!(
            profiles.store.credential_id(id).as_deref(),
            Some(old_account.as_str())
        );
        assert!(profiles.vault.contains_key(&old_account));
        profiles.form.as_mut().unwrap().forgetting = true;
        profiles.forget(false).unwrap();
        assert!(!profiles.vault.contains_key(&old_account));
        profiles.form.as_mut().unwrap().key = Zeroizing::new("NEW_FAKE_KEY_01234".into());
        profiles.commit().unwrap();
        let new_account = profiles.store.credential_id(id).unwrap();
        assert_ne!(new_account, old_account);
        assert!(profiles.vault.contains_key(&new_account));
        profiles.edit(Some(id));
        profiles.form.as_mut().unwrap().deleting = true;
        profiles.forget(true).unwrap();
        assert!(profiles.profile(id).is_none());
        assert!(profiles.vault.is_empty());
    }

    #[test]
    fn failed_replacement_keeps_editable_draft_without_a_cached_fallback() {
        let (mut profiles, id) = secure_profile();
        let account = profiles.store.credential_id(id).unwrap();
        profiles.selected = Some(id);
        profiles.edit(Some(id));
        let draft = "NEW_FAKE_KEY_98765";
        profiles.form.as_mut().unwrap().key = Zeroizing::new(draft.into());
        profiles.vault_next_error = Some("Хранилище недоступно.".into());
        profiles.commit().unwrap();
        assert!(profiles.selected().is_none() && profiles.credentials(id).is_err());
        let form = profiles.form.as_ref().unwrap();
        assert_eq!(form.profile.id, id);
        assert_eq!(form.key.as_str(), draft);
        assert_eq!(profiles.vault[&account].as_str(), "FAKE_KEY_01234");
        let (note, signal) = profiles.feedback.as_ref().unwrap();
        assert_eq!(*signal, Signal::Error);
        assert!(note.contains("не подтверждено"));
        assert!(!note.contains(draft));
    }

    #[test]
    fn a_read_completed_after_settings_close_is_discarded() {
        let (mut profiles, id) = secure_profile();
        let tag = profiles.tag(id, CredentialOp::Load { select: true });
        profiles.keys.clear();
        profiles.close();
        profiles.open = true;
        let key = Arc::new(Zeroizing::new("FAKE_KEY_FOR_LATE_REPLY".into()));
        profiles.finish_credential(tag, Ok(Some(key)));
        assert!(profiles.ready_selection.is_none());
        assert!(profiles.credentials(id).is_err() && profiles.feedback.is_none());
    }

    #[test]
    fn provider_switch_discards_local_snapshot_and_training_deselects_remote() {
        let mut d = Desk::new(false);
        d.chat.push_dialogue(Role::User, "local question").unwrap();
        d.chat
            .push_dialogue(Role::Assistant, "private answer")
            .unwrap();
        d.share_context = true;
        d.mode = Mode::See;
        d.command = "private screenshot question".into();
        let (target, frame) = Sandbox::surface();
        d.target = Some(target);
        d.frame = Some(Arc::new(frame));
        d.inspector = true;
        d.provider_page(true);
        d.connections.edit(None);
        let f = d.connections.form.as_mut().unwrap();
        f.profile.model = "dummy-model".into();
        f.key = Zeroizing::new("FAKE_TEST_123".into());
        d.connections.commit().unwrap();
        let id = d.connections.store.profiles()[0].id;
        d.select_connection(id);
        assert!(d.remote_destination().is_some() && d.work.is_none());
        assert!(
            !d.share_context
                && d.command.is_empty()
                && d.frame.is_none()
                && d.target.is_none()
                && !d.inspector
        );
        d.reset(true);
        d.provider_page(true);
        assert!(
            d.connections.selected.is_none()
                && d.remote_destination().is_none()
                && !d.connections.open
        );
        assert!(d.demo && d.frame.is_some() && d.work.is_none() && d.review.is_none());
        d.reset(false);
        assert!(d.remote_destination().is_none());
    }
}
