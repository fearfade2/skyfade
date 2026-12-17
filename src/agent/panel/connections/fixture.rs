//! Private per-workspace fixtures. Never call the OS vault or the network
//! from the agent's unit tests, including synthesized clicks and key presses.
use super::*;
use std::sync::Mutex as Lock;
#[derive(Clone, Default)]
pub(super) struct Backend(pub(super) Arc<Lock<Fixture>>);

#[derive(Default)]
pub(super) struct Fixture {
    pub(super) metadata: Option<Value>,
    pub(super) entries: std::collections::BTreeMap<String, zeroize::Zeroizing<String>>,
    pub(super) requests: Vec<Provider>,
    pub(super) catalog: Vec<String>,
    pub(super) list_error: Option<String>,
    pub(super) write_error: bool,
    pub(super) vault_error: Option<crate::keyring::Error>,
    #[cfg(target_os = "linux")]
    pub(super) status_checks: usize,
}

impl Backend {
    pub(super) fn write(&self, saved: Option<&SavedConnection>) -> Result<()> {
        let mut f = self.0.lock().unwrap();
        if f.write_error {
            return Err(IO.into());
        }
        f.metadata = Some(SavedConnection::metadata(saved));
        Ok(())
    }

    pub(super) fn load(&self, saved: &SavedConnection) -> Result<Option<Secret>> {
        let f = self.0.lock().unwrap();
        if let Some(e) = f.vault_error {
            return Err(e.to_string());
        }
        f.entries
            .get(&saved.account())
            .map(|s| Secret::new(s).map_err(|e| e.to_string()))
            .transpose()
    }

    pub(super) fn save(
        &self,
        saved: &SavedConnection,
        key: &Secret,
    ) -> std::result::Result<(), crate::keyring::Error> {
        let mut f = self.0.lock().unwrap();
        if let Some(e) = f.vault_error {
            return Err(e);
        }
        f.entries.insert(
            saved.account(),
            zeroize::Zeroizing::new(key.as_str().to_string()),
        );
        Ok(())
    }

    pub(super) fn delete(&self, saved: &SavedConnection) -> Result<bool> {
        let mut f = self.0.lock().unwrap();
        if let Some(e) = f.vault_error {
            return Err(e.to_string());
        }
        Ok(f.entries.remove(&saved.account()).is_some())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn status(&self) -> Result<()> {
        let mut f = self.0.lock().unwrap();
        f.status_checks += 1;
        if let Some(e) = f.vault_error {
            return Err(e.to_string());
        }
        Ok(())
    }

    pub(super) fn models(
        &self,
        p: &Provider,
        _key: &Secret,
        stop: &AtomicBool,
    ) -> Result<Vec<String>> {
        let mut f = self.0.lock().unwrap();
        if stop.load(Ordering::Acquire) {
            return Err("Отменено.".into());
        }
        f.requests.push(p.clone());
        if let Some(e) = &f.list_error {
            return Err(e.clone());
        }
        Ok(f.catalog.clone())
    }
}
