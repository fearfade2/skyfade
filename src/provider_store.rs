//! Saved, nonsecret text-provider profiles. No API key, selected provider,
//! endpoint response, chat history or app token is ever part of this store.
use crate::providers::{validate_base, Kind, Provider};
use crate::theme::{read_config, settings_dir, write_config};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};

const MAX_PROFILES: usize = 32;
const MAX_BYTES: u64 = 65_536;
const INVALID_OVERWRITE: &str = "Этот профиль уже изменился или удалён. Создайте новый.";

#[derive(Clone, Debug)]
pub struct ProviderStore {
    profiles: Vec<Provider>,
    next_id: u64,
    key_namespace: Option<String>,
}

impl Default for ProviderStore {
    fn default() -> Self {
        Self {
            profiles: Vec::new(),
            next_id: 1,
            key_namespace: None,
        }
    }
}

impl ProviderStore {
    pub fn load() -> Self {
        setting_file()
            .and_then(|path| Self::read_from(&path).ok())
            .unwrap_or_default()
    }

    pub fn profiles(&self) -> &[Provider] {
        &self.profiles
    }

    pub fn upsert(&mut self, mut provider: Provider) -> Result<u64, String> {
        provider.name = provider.name.trim().to_owned();
        provider.model = provider.model.trim().to_owned();
        provider.endpoint = validate_base(provider.kind, &provider.endpoint)?;
        provider.validate()?;
        if provider.id != 0 {
            let current = self
                .profiles
                .iter_mut()
                .find(|p| p.id == provider.id)
                .ok_or(INVALID_OVERWRITE)?;
            let id = provider.id;
            let namespace = match &self.key_namespace {
                Some(_) => None,
                None => Some(new_namespace()?),
            };
            *current = provider;
            if let Some(namespace) = namespace {
                self.key_namespace = Some(namespace);
            }
            return Ok(id);
        }
        if self.profiles.len() >= MAX_PROFILES {
            return Err("Сохранено 32 профиля. Удалите один, чтобы добавить новый.".into());
        }
        if self.key_namespace.is_none() {
            self.key_namespace = Some(new_namespace()?);
        }
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or("Слишком много сохранений профилей.")?;
        provider.id = id;
        self.profiles.push(provider);
        Ok(id)
    }

    /// Private keyring binding. A reset metadata file gets a new namespace,
    /// so a newly assigned numeric ID can never adopt an older secret.
    pub fn credential_id(&self, id: u64) -> Option<String> {
        let p = self.profiles.iter().find(|p| p.id == id)?;
        let namespace = self.key_namespace.as_deref()?;
        let mut hash = Sha256::new();
        hash.update(b"skyfade/keyring-binding/v1\0");
        hash.update(namespace.as_bytes());
        hash.update(id.to_le_bytes());
        hash.update(p.kind.key().as_bytes());
        hash.update([0]);
        hash.update(p.endpoint.as_bytes());
        Some(hex(&hash.finalize()))
    }
    pub fn remove(&mut self, id: u64) -> bool {
        let length = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        self.profiles.len() != length
    }

    pub fn save(&self) -> Result<(), String> {
        let path = setting_file().ok_or("Папка пользовательских настроек недоступна.")?;
        self.write_to(&path)
            .map_err(|_| "Не удалось записать список провайдеров.".into())
    }

    fn read_from(path: &Path) -> io::Result<Self> {
        let input = read_config(path, MAX_BYTES)?;
        let value: Value = serde_json::from_slice(&input)?;
        let key_namespace = match value.get("version").and_then(Value::as_u64) {
            Some(1) => None,
            Some(2) => Some(
                value
                    .get("key_namespace")
                    .and_then(Value::as_str)
                    .filter(|s| is_namespace(s))
                    .ok_or_else(|| io::Error::other("invalid provider store namespace"))?
                    .to_owned(),
            ),
            _ => return Err(io::Error::other("unrecognized provider store")),
        };
        let mut store = Self {
            key_namespace,
            ..Self::default()
        };
        if let Some(list) = value.get("profiles").and_then(Value::as_array) {
            for item in list.iter().take(MAX_PROFILES) {
                let Some(p) = read_provider(item) else {
                    continue;
                };
                if !store.profiles.iter().any(|existing| existing.id == p.id) {
                    store.next_id = store.next_id.max(p.id + 1);
                    store.profiles.push(p);
                }
            }
        }
        if let Some(id) = value.get("next_id").and_then(Value::as_u64) {
            if id < u64::MAX {
                store.next_id = store.next_id.max(id);
            }
        }
        Ok(store)
    }

    fn write_to(&self, path: &Path) -> io::Result<()> {
        // Explicit projection is intentional: new Provider fields will never
        // silently become persisted even if the UI introduces session-only data.
        let profiles: Vec<_> = self.profiles.iter().map(|p| {
            json!({"id":p.id,"kind":p.kind.key(),"name":p.name,"endpoint":p.endpoint,"model":p.model})
        }).collect();
        let snapshot = match &self.key_namespace {
            Some(namespace) => {
                json!({"version":2,"next_id":self.next_id,"profiles":profiles,"key_namespace":namespace})
            }
            None => json!({"version":1,"next_id":self.next_id,"profiles":profiles}),
        };
        let data = serde_json::to_vec_pretty(&snapshot)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("provider store too large"));
        }
        write_config(path, &data)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
fn is_namespace(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn new_namespace() -> Result<String, String> {
    let mut nonce = [0; 32];
    getrandom::getrandom(&mut nonce)
        .map_err(|_| "Не удалось создать защищённый идентификатор профиля.".to_owned())?;
    Ok(hex(&nonce))
}
fn setting_file() -> Option<PathBuf> {
    settings_dir().map(|dir| dir.join("providers.json"))
}

fn read_provider(value: &Value) -> Option<Provider> {
    // Don't auto-import historical/malicious entries containing credentials.
    let fields = value.as_object()?;
    if fields.len() != 5
        || !fields
            .keys()
            .all(|k| matches!(k.as_str(), "id" | "kind" | "name" | "endpoint" | "model"))
    {
        return None;
    }
    let id = value.get("id")?.as_u64()?;
    if id == 0 || id == u64::MAX {
        return None;
    }
    let kind = Kind::parse(value.get("kind")?.as_str()?)?;
    let p = Provider {
        id,
        kind,
        name: value.get("name")?.as_str()?.to_owned(),
        endpoint: validate_base(kind, value.get("endpoint")?.as_str()?).ok()?,
        model: value.get("model")?.as_str()?.to_owned(),
    };
    p.validate().ok()?;
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn scratch() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("skyfade-provider-test-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    fn fixture() -> Provider {
        Provider {
            id: 0,
            kind: Kind::Custom,
            name: "Свой провайдер".into(),
            endpoint: "https://vendor.example/v1".into(),
            model: "demo-model".into(),
        }
    }

    #[test]
    fn stable_ids_when_edited_and_reopened_do_not_reuse_deleted_id() {
        let base = scratch();
        let p = base.join("settings").join("providers.json");
        let mut first = ProviderStore::default();
        let one = first.upsert(fixture()).unwrap();
        first
            .upsert(Provider {
                id: one,
                name: "Исправленное имя".into(),
                ..fixture()
            })
            .unwrap();
        first.save_for_test(&p);
        let mut reopened = ProviderStore::read_from(&p).unwrap();
        assert_eq!(reopened.profiles(), first.profiles());
        assert!(reopened.remove(one));
        reopened.save_for_test(&p);
        let mut reopened = ProviderStore::read_from(&p).unwrap();
        assert!(reopened.upsert(fixture()).unwrap() > one);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn persistence_schema_contains_only_nonsecret_profile_fields() {
        let base = scratch();
        let p = base.join("providers.json");
        let mut store = ProviderStore::default();
        store.upsert(fixture()).unwrap();
        store.save_for_test(&p);
        let txt = fs::read_to_string(&p).unwrap();
        assert!(
            !txt.contains("api_key")
                && !txt.contains("active")
                && !txt.contains("authorization")
                && !txt.contains("chat")
        );
        let mut value: Value = serde_json::from_str(&txt).unwrap();
        value["profiles"][0]["api_key"] = Value::String("fake-test-value".into());
        fs::write(&p, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(ProviderStore::read_from(&p).unwrap().profiles().is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn invalid_endpoint_never_changes_existing_saved_profile() {
        let mut store = ProviderStore::default();
        let id = store.upsert(fixture()).unwrap();
        let p = Provider {
            id,
            endpoint: "https://some:bad@vendor.example/v1?api_key=no".into(),
            ..fixture()
        };
        assert!(store.upsert(p).is_err());
        assert_eq!(store.profiles()[0].endpoint, "https://vendor.example/v1");
    }

    #[test]
    fn keyring_binding_survives_reload_but_not_endpoint_or_store_replacement() {
        let base = scratch();
        let path = base.join("settings/providers.json");
        let mut store = ProviderStore::default();
        let id = store.upsert(fixture()).unwrap();
        let key = store.credential_id(id).unwrap();
        assert!(is_namespace(&key));
        let other_id = store.upsert(fixture()).unwrap();
        assert_ne!(store.credential_id(other_id).unwrap(), key);
        store.save_for_test(&path);
        let mut reloaded = ProviderStore::read_from(&path).unwrap();
        reloaded
            .upsert(Provider {
                id,
                name: "Другой текст в названии".into(),
                model: "another-model".into(),
                ..fixture()
            })
            .unwrap();
        assert_eq!(reloaded.credential_id(id).unwrap(), key);
        reloaded
            .upsert(Provider {
                id,
                endpoint: "https://another.example/v1".into(),
                ..fixture()
            })
            .unwrap();
        assert_ne!(reloaded.credential_id(id).unwrap(), key);
        let mut independent = ProviderStore::default();
        let new_id = independent.upsert(fixture()).unwrap();
        assert_eq!(new_id, id);
        assert_ne!(independent.credential_id(id).unwrap(), key);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn legacy_store_does_not_inherit_secret_bindings() {
        let base = scratch();
        let path = base.join("providers.json");
        let p = fixture();
        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version":1,"next_id":6,"profiles":[{"id":5,"kind":"custom",
                "name":p.name,"endpoint":p.endpoint,"model":p.model}]
            }))
            .unwrap(),
        )
        .unwrap();
        let mut store = ProviderStore::read_from(&path).unwrap();
        assert_eq!(store.profiles().len(), 1);
        assert!(store.credential_id(5).is_none());
        store.upsert(Provider { id: 5, ..fixture() }).unwrap();
        assert!(store.credential_id(5).is_some());
        fs::remove_dir_all(base).unwrap();
    }

    impl ProviderStore {
        fn save_for_test(&self, path: &Path) {
            self.write_to(path).unwrap();
        }
    }
}
