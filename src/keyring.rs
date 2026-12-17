//! OS-backed provider credentials. Call only from the serial credential worker,
//! never the UI thread. No config, file, process or environment-secret fallback.
use crate::providers::validate_key;
use std::fmt;
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
#[path = "keyring/linux.rs"]
mod backend;
#[cfg(target_os = "windows")]
#[path = "keyring/windows.rs"]
mod backend;

const MAX_SECRET: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidIdentity,
    InvalidSecret,
    Unavailable,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    NoDefault,
    Locked,
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    Conflict,
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    TimedOut,
    OperationFailed,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidIdentity => "Сначала сохраните профиль с корректным адресом провайдера.",
            Self::InvalidSecret => "Нужен корректный API-ключ: 8–1024 символа, без пробелов или префикса Bearer.",
            #[cfg(target_os = "linux")]
            Self::Unavailable => "Служба ключей недоступна. Проверьте Secret Service и libsecret в своём сеансе.",
            #[cfg(not(target_os = "linux"))]
            Self::Unavailable => "Хранилище ключей ОС недоступно. Проверьте диспетчер учётных данных.",
            Self::NoDefault => "В системе нет постоянной связки ключей по умолчанию. В KWallet Manager откройте или создайте кошелёк по умолчанию (обычно kdewallet). В GNOME назначьте постоянную связку по умолчанию. Вернитесь в Skyfade и повторите.",
            Self::Locked => "Хранилище ключей заблокировано. Разблокируйте его в настройках ОС и повторите.",
            Self::Conflict => "Для профиля найдено несколько ключей. Удалите их перед новым сохранением.",
            Self::TimedOut => "Хранилище не ответило вовремя. Проверьте состояние ключа и повторите при необходимости.",
            Self::OperationFailed => "Хранилище ключей ОС не выполнило операцию.",
        })
    }
}
impl std::error::Error for Error {}

/// Validated key bytes, deliberately non-Clone and non-serializable. Do not
/// use as a label or dialogue. Move into the worker or borrow for one request.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(key: &str) -> Result<Self, Error> {
        validate_key(key).map_err(|_| Error::InvalidSecret)?;
        Ok(Self(Zeroizing::new(key.to_owned())))
    }

    pub fn from_zeroizing(key: Zeroizing<String>) -> Result<Self, Error> {
        validate_key(&key).map_err(|_| Error::InvalidSecret)?;
        Ok(Self(key))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_zeroizing(self) -> Zeroizing<String> {
        self.0
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SECRET {
            return Err(Error::InvalidSecret);
        }
        Self::new(std::str::from_utf8(bytes).map_err(|_| Error::InvalidSecret)?)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Secret([redacted])")
    }
}

/// Opaque SHA-256 from the caller: random store namespace, persisted ID,
/// provider kind, and canonical endpoint. Labels and models are not identity.
struct Identity<'a>(&'a str);

impl<'a> Identity<'a> {
    fn parse(token: &'a str) -> Result<Self, Error> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::InvalidIdentity);
        }
        Ok(Self(token))
    }
}

/// Explicit, status-only inspection of the current desktop service.
#[cfg(target_os = "linux")]
pub(crate) fn status() -> Result<(), Error> {
    backend::status()
}

/// None means the record is absent, not merely locked or unreachable.
pub fn load(profile: &str) -> Result<Option<Secret>, Error> {
    let id = Identity::parse(profile)?;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    return backend::load(&id);
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = id;
        Err(Error::Unavailable)
    }
}

/// Saves only to the per-user persistent OS store. No session-only fallback.
pub fn save(profile: &str, secret: &Secret) -> Result<(), Error> {
    let id = Identity::parse(profile)?;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    return backend::save(&id, secret);
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (id, secret);
        Err(Error::Unavailable)
    }
}

/// Returns false when no matching credential was present.
pub fn delete(profile: &str) -> Result<bool, Error> {
    let id = Identity::parse(profile)?;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    return backend::delete(&id);
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = id;
        Err(Error::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_id_is_rejected_before_backend_access() {
        for bad in [
            "",
            "opaque-token",
            "https://vendor.example/v1",
            &"F".repeat(64),
            &"e".repeat(63),
            &"q".repeat(64),
            &"a".repeat(65),
        ] {
            assert_eq!(Identity::parse(bad).err(), Some(Error::InvalidIdentity));
            assert_eq!(load(bad).err(), Some(Error::InvalidIdentity));
            assert_eq!(delete(bad), Err(Error::InvalidIdentity));
        }
        for id in ["0".repeat(64), "a".repeat(64), "ef1234567890abfc".repeat(4)] {
            assert!(Identity::parse(&id).is_ok());
        }
    }

    #[test]
    fn key_validation_and_debug_are_secret_safe() {
        let fake = "test_fixture_QA-_1==";
        let secret = Secret::new(fake).unwrap();
        assert_eq!(format!("{secret:?}"), "Secret([redacted])");
        assert_eq!(secret.as_str(), fake);
        let moved = Secret::from_zeroizing(secret.into_zeroizing()).unwrap();
        assert_eq!(moved.as_str(), fake);
        assert_eq!(Secret::from_bytes(fake.as_bytes()).unwrap().as_str(), fake);
        for bad in [
            b"abc".as_slice(),
            b"Bearer sample-fixture",
            b"fixture\nkey",
            b"fixture\x00key",
            b"fixture\xffkey",
        ] {
            assert_eq!(Secret::from_bytes(bad).err(), Some(Error::InvalidSecret));
        }
        let too_long = Zeroizing::new("x".repeat(MAX_SECRET + 1));
        assert_eq!(
            Secret::from_zeroizing(too_long).err(),
            Some(Error::InvalidSecret)
        );
    }
}
