//! Desktop provider credentials are always delegated to the OS vault, with
//! a separate nonsecret descriptor. Unit tests use a per-workspace fake.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Backend;

impl Backend {
    pub(super) fn write(&self, saved: Option<&SavedConnection>) -> Result<()> {
        let path = path().ok_or(IO)?;
        let data = SavedConnection::metadata(saved);
        write_config(&path, &serde_json::to_vec_pretty(&data).map_err(|_| IO)?)
            .map_err(|_| IO.into())
    }

    pub(super) fn load(&self, saved: &SavedConnection) -> Result<Option<Secret>> {
        crate::keyring::load(&saved.account()).map_err(|e| e.to_string())
    }

    pub(super) fn save(
        &self,
        saved: &SavedConnection,
        key: &Secret,
    ) -> std::result::Result<(), crate::keyring::Error> {
        crate::keyring::save(&saved.account(), key)
    }

    pub(super) fn delete(&self, saved: &SavedConnection) -> Result<bool> {
        crate::keyring::delete(&saved.account()).map_err(|e| e.to_string())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn status(&self) -> Result<()> {
        crate::keyring::status().map_err(|e| e.to_string())
    }

    pub(super) fn models(
        &self,
        p: &Provider,
        key: &Secret,
        stop: &AtomicBool,
    ) -> Result<Vec<String>> {
        crate::providers::models(p, key.as_str(), stop)
    }
}
