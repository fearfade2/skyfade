//! Windows Credential Manager. Generic credential, per user on this machine;
//! no roaming, no DPAPI data file and no command-line invocation.
use super::{Error, Identity, Secret};
use std::{ffi::c_void, ptr, slice};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_NOT_FOUND, ERROR_NO_SUCH_LOGON_SESSION,
};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};
use zeroize::Zeroize;

// Microsoft defines CRED_MAX_CREDENTIAL_BLOB_SIZE as 5 * 512 bytes.
const OS_MAX_BYTES: u32 = 2560;

fn target(id: &Identity<'_>) -> Vec<u16> {
    "skyfade/v1/provider/"
        .encode_utf16()
        .chain(id.0.encode_utf16())
        .chain([0])
        .collect()
}

fn error(code: u32) -> Error {
    match code {
        ERROR_NO_SUCH_LOGON_SESSION => Error::Unavailable,
        ERROR_ACCESS_DENIED => Error::Locked,
        _ => Error::OperationFailed,
    }
}

struct Credential(*mut CREDENTIALW);

impl Drop for Credential {
    fn drop(&mut self) {
        // SAFETY: CredReadW returns one caller-owned contiguous allocation.
        // The blob is a mutable view into that allocation, before CredFree.
        unsafe {
            let item = &mut *self.0;
            if item.CredentialBlobSize > 0
                && item.CredentialBlobSize <= OS_MAX_BYTES
                && !item.CredentialBlob.is_null()
            {
                slice::from_raw_parts_mut(item.CredentialBlob, item.CredentialBlobSize as usize)
                    .zeroize();
            }
            CredFree(self.0.cast::<c_void>());
        }
    }
}

pub(super) fn load(id: &Identity<'_>) -> Result<Option<Secret>, Error> {
    let target = target(id);
    let mut raw = ptr::null_mut();
    // SAFETY: NUL-terminated UTF-16 target; output receives a Credential Manager allocation.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        let code = unsafe { GetLastError() };
        return if code == ERROR_NOT_FOUND {
            Ok(None)
        } else {
            Err(error(code))
        };
    }
    if raw.is_null() {
        return Err(Error::OperationFailed);
    }
    let item = Credential(raw);
    // SAFETY: item owns the live CredReadW allocation. Read the bounded blob only.
    let item_ref = unsafe { &*item.0 };
    if item_ref.Type != CRED_TYPE_GENERIC
        || item_ref.Persist != CRED_PERSIST_LOCAL_MACHINE
        || item_ref.CredentialBlobSize == 0
        || item_ref.CredentialBlobSize > OS_MAX_BYTES
        || item_ref.CredentialBlob.is_null()
    {
        return Err(Error::InvalidSecret);
    }
    let bytes = unsafe {
        slice::from_raw_parts(
            item_ref.CredentialBlob,
            item_ref.CredentialBlobSize as usize,
        )
    };
    Secret::from_bytes(bytes).map(Some)
}

pub(super) fn save(id: &Identity<'_>, secret: &Secret) -> Result<(), Error> {
    let mut target = target(id);
    let mut user: Vec<u16> = "skyfade".encode_utf16().chain([0]).collect();
    // CredWriteW's C struct uses LPBYTE, not LPCBYTE. Own a short-lived,
    // writable buffer to avoid borrowing Rust String storage as mutable.
    let mut bytes = zeroize::Zeroizing::new(secret.as_str().as_bytes().to_vec());
    let item = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlob: bytes.as_mut_ptr(),
        CredentialBlobSize: bytes.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: user.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: synchronous input, all fields point into buffers alive for this call.
    if unsafe { CredWriteW(&item, 0) } == 0 {
        return Err(error(unsafe { GetLastError() }));
    }
    Ok(())
}

pub(super) fn delete(id: &Identity<'_>) -> Result<bool, Error> {
    let target = target(id);
    // SAFETY: fixed-scoped target name, NUL-terminated UTF-16.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
        return Ok(true);
    }
    let code = unsafe { GetLastError() };
    if code == ERROR_NOT_FOUND {
        Ok(false)
    } else {
        Err(error(code))
    }
}
