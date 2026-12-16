//! Windows owner-launched Chromium pipe. Shell profiles, debug listeners,
//! registries and browser sessions are never edited or attached by skyfade.
//! The caller owns visible, typed consent and the CDP method allowlist.
//!
//! Chromium's Windows driver passes two inherited anonymous handles:
//! https://chromium.googlesource.com/chromium/src/+/main/chrome/test/chromedriver/net/pipe_builder.cc
//! The browser's own sandbox is not disabled.
use crate::browser_session::Transport;
use std::{
    ffi::{c_void, OsString},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    core::{w, GUID, PCWSTR},
    Win32::{
        Foundation::*,
        Security::{
            Cryptography::{
                szOID_ORGANIZATION_NAME, BCryptGenRandom, CertGetNameStringW,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG, CERT_NAME_ATTR_TYPE,
            },
            GetTokenInformation, TokenElevation, TokenSessionId, TokenUIAccess,
            WinTrust::*,
            TOKEN_ELEVATION, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            GetDriveTypeW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::{
            Com::CoTaskMemFree, JobObjects::*, Pipes::CreatePipe, Registry::*,
            StationsAndDesktops::*, Threading::*, IO::CancelSynchronousIo,
        },
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
            SHGetKnownFolderPath,
        },
    },
};

const UNAVAILABLE: &str =
    "Не найден подходящий системный Chrome или Edge с доступным отдельным профилем.";
const CLOSED: &str = "Отдельный браузер закрыт или перестал отвечать.";
const EXPIRED: &str = "Браузер не ответил вовремя. Сессия закрыта.";
const CANCELLED: &str = "Сессия браузера остановлена.";
const INVALID: &str = "Отдельный браузер вернул некорректный кадр данных.";
const MAX_OUT: usize = 64 * 1024;
const MAX_IN: usize = 256 * 1024;
const POLL: Duration = Duration::from_millis(16);
const EXIT_BUDGET: Duration = Duration::from_millis(350);
const FIXED_DRIVE: u32 = 3;
static OPEN: AtomicBool = AtomicBool::new(false);

struct BrowserLease {
    disable_on_unreaped: bool,
}
impl BrowserLease {
    fn acquire() -> Result<Self, String> {
        OPEN.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Закройте предыдущую отдельную сессию браузера.")?;
        Ok(Self {
            disable_on_unreaped: false,
        })
    }
}
impl Drop for BrowserLease {
    fn drop(&mut self) {
        if !self.disable_on_unreaped {
            OPEN.store(false, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy)]
enum Vendor {
    Chrome,
    Edge,
}
impl Vendor {
    fn relative(self) -> &'static str {
        match self {
            Self::Chrome => r"Google\Chrome\Application\chrome.exe",
            Self::Edge => r"Microsoft\Edge\Application\msedge.exe",
        }
    }

    fn policies(self) -> [PCWSTR; 3] {
        match self {
            Self::Chrome => [
                w!(r"Software\Policies\Google\Chrome"),
                w!(r"Software\Google\Enrollment"),
                w!(r"Software\Google\Chrome\Enrollment"),
            ],
            Self::Edge => [
                w!(r"Software\Policies\Microsoft\Edge"),
                w!(r"Software\Microsoft\Edge\Enrollment"),
                w!(r"Software\Microsoft\Edge\Management"),
            ],
        }
    }

    fn signer(self) -> &'static str {
        match self {
            Self::Chrome => "Google LLC",
            Self::Edge => "Microsoft Corporation",
        }
    }
}

fn checkpoint(deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else if Instant::now() >= deadline {
        Err(EXPIRED.into())
    } else {
        Ok(())
    }
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn wpath(path: &Path) -> Vec<u16> {
    wide(path.as_os_str())
}

fn local_fixed(path: &Path) -> bool {
    let v = wide(path.as_os_str());
    if !matches!(v.as_slice(), [drive, 0x3a, 0x5c, ..] if u8::try_from(*drive).is_ok_and(|x| x.is_ascii_alphabetic()))
        || v.len() > 245
        || v[..v.len() - 1]
            .iter()
            .any(|c| *c < 32 || b"\"<>|?*;/=".contains(&(*c as u8)) && *c < 128)
        || v[3..v.len() - 1].contains(&u16::from(b':'))
        || path.components().any(|p| {
            matches!(
                p,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return false;
    }
    let root = [v[0], v[1], v[2], 0];
    // SAFETY: local drive spelling is a four-unit UTF-16 buffer; no opens.
    unsafe { GetDriveTypeW(root.as_ptr()) == FIXED_DRIVE }
}

fn ordinary_path(path: &Path, directory: bool) -> bool {
    local_fixed(path)
        && path.ancestors().all(|p| {
            fs::symlink_metadata(p).is_ok_and(|m| {
                let mode = m.file_attributes();
                mode & FILE_ATTRIBUTE_REPARSE_POINT == 0
                    && (mode & FILE_ATTRIBUTE_DIRECTORY != 0) == (directory || p != path)
            })
        })
}

fn folder(id: &GUID) -> Option<PathBuf> {
    let mut name = null_mut();
    // SAFETY: known OS GUID and local pointer to an allocated result. The
    // API pairs successful allocations with CoTaskMemFree.
    unsafe {
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut name) != 0 || name.is_null() {
            if !name.is_null() {
                CoTaskMemFree(name.cast());
            }
            return None;
        }
        let count = (0..32768).find(|&i| *name.add(i) == 0);
        let path =
            count.map(|n| PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(name, n))));
        CoTaskMemFree(name.cast());
        path
    }
}

fn no_browser_policy(vendor: Vendor) -> bool {
    // UserDataDir in enterprise policy can override --user-data-dir. Rather
    // than override/administer policy, decline if policy is configured or
    // inaccessible, even if it would otherwise be compatible.
    for key_path in vendor.policies() {
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
                let mut key = null_mut();
                // SAFETY: fixed policy keys, opened read-only. No value data is
                // read and no policy, registry key or setting is changed.
                match unsafe { RegOpenKeyExW(root, key_path, 0, KEY_READ | view, &mut key) } {
                    ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {}
                    ERROR_SUCCESS => {
                        unsafe { RegCloseKey(key) };
                        return false;
                    }
                    _ => return false,
                }
            }
        }
    }
    true
}

fn candidates() -> Vec<(Vendor, PathBuf)> {
    let roots = [
        folder(&FOLDERID_ProgramFiles),
        folder(&FOLDERID_ProgramFilesX86),
    ];
    let mut found = Vec::new();
    for vendor in [Vendor::Chrome, Vendor::Edge] {
        if !no_browser_policy(vendor) {
            continue;
        }
        for root in roots.iter().flatten() {
            let executable = root.join(vendor.relative());
            if ordinary_path(&executable, false)
                && !found.iter().any(|(_, path)| *path == executable)
            {
                found.push((vendor, executable));
            }
        }
    }
    found
}

fn owned(value: HANDLE) -> Result<OwnedHandle, String> {
    if value.is_null() || value == INVALID_HANDLE_VALUE {
        return Err(UNAVAILABLE.into());
    }
    // SAFETY: all callers pass a handle they just opened exclusively.
    Ok(unsafe { OwnedHandle::from_raw_handle(value) })
}

fn ordinary_desktop() -> Result<(), String> {
    // SAFETY: use only the current process's token and thread desktop;
    // OpenInputDesktop produces an owned handle that CloseDesktop frees.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(UNAVAILABLE.into());
        }
        let token = owned(token)?;
        let info = |kind, dest, size| {
            let mut used = 0;
            GetTokenInformation(token.as_raw_handle(), kind, dest, size, &mut used) != 0
                && used == size
        };
        let mut elevate = TOKEN_ELEVATION::default();
        let mut access = 1u32;
        let mut session = 0u32;
        if !info(
            TokenElevation,
            (&raw mut elevate).cast(),
            size_of_val(&elevate) as u32,
        ) || elevate.TokenIsElevated != 0
            || !info(
                TokenUIAccess,
                (&raw mut access).cast(),
                size_of_val(&access) as u32,
            )
            || access != 0
            || !info(
                TokenSessionId,
                (&raw mut session).cast(),
                size_of_val(&session) as u32,
            )
            || session == 0
        {
            return Err("Отдельный браузер доступен только без повышения прав.".into());
        }
        let default = |desk| {
            let mut name = [0u16; 64];
            let mut needed = 0;
            GetUserObjectInformationW(
                desk,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as u32,
                &mut needed,
            ) != 0
                && matches!(name.iter().position(|&n| n == 0), Some(7))
                && name[..7]
                    .iter()
                    .zip(b"Default")
                    .all(|(&c, b)| u8::try_from(c).is_ok_and(|x| x.eq_ignore_ascii_case(b)))
        };
        let input = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if input.is_null() {
            return Err(UNAVAILABLE.into());
        }
        let valid = default(input) && default(GetThreadDesktop(GetCurrentThreadId()));
        CloseDesktop(input);
        if !valid {
            return Err("Для браузера нужен разблокированный рабочий стол.".into());
        }
    }
    Ok(())
}

pub(crate) fn available() -> bool {
    ordinary_desktop().is_ok() && !candidates().is_empty()
}

fn signature(vendor: Vendor, path: &Path) -> Result<File, String> {
    // Refuse to open image directories, reparse points or aliases and deny
    // replacing this exact image until CreateProcessW has accepted it.
    if !ordinary_path(path, false) {
        return Err(UNAVAILABLE.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| UNAVAILABLE.to_owned())?;
    if file.metadata().map_or(true, |m| {
        m.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }) {
        return Err(UNAVAILABLE.into());
    }
    let path = wpath(path);
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: structure fields point to live buffers and the known file.
    // Provider pointers are borrowed only before the matching CLOSE and
    // never propagated. Trust checks are UI-free and cache-only.
    let verified = unsafe {
        let ok = WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast()) == 0;
        let signers = if ok && !data.hWVTStateData.is_null() {
            WTHelperProvDataFromStateData(data.hWVTStateData)
        } else {
            null_mut()
        };
        let leaf = if ok && !signers.is_null() {
            let signer = WTHelperGetProvSignerFromChain(signers, 0, 0, 0);
            if signer.is_null() {
                null_mut()
            } else {
                WTHelperGetProvCertFromChain(signer, 0)
            }
        } else {
            null_mut()
        };
        let mut publisher = [0u16; 128];
        let count = if !leaf.is_null() && !(*leaf).pCert.is_null() {
            CertGetNameStringW(
                (*leaf).pCert,
                CERT_NAME_ATTR_TYPE,
                0,
                szOID_ORGANIZATION_NAME.cast(),
                publisher.as_mut_ptr(),
                publisher.len() as u32,
            )
        } else {
            0
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast());
        ok && count >= 2
            && count <= publisher.len() as u32
            && String::from_utf16(&publisher[..count as usize - 1])
                .is_ok_and(|name| name == vendor.signer())
    };
    if !verified {
        return Err("Не удалось подтвердить подпись установленного браузера.".into());
    }
    Ok(file)
}

struct Profile {
    dir: PathBuf,
    pin: Option<File>,
    keep: bool,
}
impl Profile {
    fn create() -> Result<Self, String> {
        let root = folder(&FOLDERID_LocalAppData).ok_or(UNAVAILABLE)?;
        if !ordinary_path(&root, true) {
            return Err(UNAVAILABLE.into());
        }
        let mut random = [0u8; 16];
        // SAFETY: system-preferred RNG writes exactly this fixed local array.
        if unsafe {
            BCryptGenRandom(
                null_mut(),
                random.as_mut_ptr(),
                random.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } != 0
        {
            return Err(UNAVAILABLE.into());
        }
        let suffix = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let dir = root.join(format!("skyfade-browser-{suffix}"));
        if !local_fixed(&dir) {
            return Err(UNAVAILABLE.into());
        }
        // Never reuse, replace, traverse or delete a pre-existing colliding directory.
        fs::create_dir(&dir).map_err(|_| "Не удалось создать временный профиль браузера.")?;
        let mut profile = Self {
            dir,
            pin: None,
            keep: false,
        };
        if !ordinary_path(&profile.dir, true) {
            return Err(UNAVAILABLE.into());
        }
        let pin = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&profile.dir)
            .map_err(|_| UNAVAILABLE)?;
        if pin.metadata().map_or(true, |m| {
            m.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                != FILE_ATTRIBUTE_DIRECTORY
        }) {
            return Err(UNAVAILABLE.into());
        }
        profile.pin = Some(pin);
        Ok(profile)
    }

    fn environment(&self, app_dir: &Path) -> Result<Vec<u16>, String> {
        let temp = self.dir.join("temp");
        fs::create_dir(&temp).map_err(|_| UNAVAILABLE)?;
        let win = windows_shared().ok_or(UNAVAILABLE)?;
        let system = win.join("System32");
        if !ordinary_path(&system, true) || !ordinary_path(app_dir, true) {
            return Err(UNAVAILABLE.into());
        }
        let win = win.to_str().ok_or(UNAVAILABLE)?;
        let system = system.to_str().ok_or(UNAVAILABLE)?;
        let tmp = temp.to_str().ok_or(UNAVAILABLE)?;
        let profile = self.dir.to_str().ok_or(UNAVAILABLE)?;
        let mut v = Vec::new();
        // Sorted; no inherited API keys, PATH, user startup commands or
        // standard AppData variables pointing into another browser profile.
        for value in [
            format!("APPDATA={profile}"),
            format!("LOCALAPPDATA={profile}"),
            format!("Path={system};{win}"),
            format!("SystemDrive={}", &win[..2]),
            format!("SystemRoot={win}"),
            format!("TEMP={tmp}"),
            format!("TMP={tmp}"),
            format!("windir={win}"),
        ] {
            v.extend(value.encode_utf16().chain([0]));
        }
        v.push(0);
        Ok(v)
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        drop(self.pin.take());
        if !self.keep && ordinary_path(&self.dir, true) {
            // std::fs does not follow directory symlinks/reparse children.
            // This is only this instance's fresh, random Leaf directory.
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn windows_shared() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut name = [0u16; 246];
    // SAFETY: fixed local buffer; the OS returns length in UTF-16 units.
    let count =
        unsafe { GetSystemWindowsDirectoryW(name.as_mut_ptr(), name.len() as u32) } as usize;
    (0 < count && count < name.len()).then(|| PathBuf::from(OsString::from_wide(&name[..count])))
}

fn pipe() -> Result<(OwnedHandle, OwnedHandle), String> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: valid local output pointers; default security is not
    // inheritable. Each endpoint receives exactly one OwnedHandle.
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(UNAVAILABLE.into());
    }
    Ok((owned(read)?, owned(write)?))
}

struct AttributeList {
    _buffer: Vec<usize>,
    pointer: LPPROC_THREAD_ATTRIBUTE_LIST,
}
impl AttributeList {
    fn handles(inherit: &mut [HANDLE]) -> Result<Self, String> {
        let mut bytes = 0;
        // SAFETY: the documented null first call returns required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 || bytes > 64 * 1024 {
            return Err(UNAVAILABLE.into());
        }
        let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let pointer = buffer.as_mut_ptr().cast();
        // SAFETY: allocation is pointer-aligned and at least bytes long.
        if unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut bytes) } == 0 {
            return Err(UNAVAILABLE.into());
        }
        let list = Self {
            _buffer: buffer,
            pointer,
        };
        // SAFETY: inherit stays alive through CreateProcessW and list drop.
        if unsafe {
            UpdateProcThreadAttribute(
                pointer,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherit.as_mut_ptr().cast(),
                size_of_val(inherit),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(list)
    }
}
impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: initialized once with its still-live allocation.
        unsafe { DeleteProcThreadAttributeList(self.pointer) };
    }
}

fn make_job() -> Result<OwnedHandle, String> {
    // SAFETY: unnamed, not inheritable handle; no preexisting job is opened.
    let handle = owned(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut policy = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    policy.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: matching information class and correctly sized local policy.
    if unsafe {
        SetInformationJobObject(
            handle.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const policy).cast(),
            size_of_val(&policy) as u32,
        )
    } == 0
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(handle)
}

struct Instance {
    process: OwnedHandle,
    job: OwnedHandle,
    profile: Profile,
    assigned: bool,
    lease: BrowserLease,
}
impl Drop for Instance {
    fn drop(&mut self) {
        let end = Instant::now() + EXIT_BUDGET;
        // SAFETY: handles are our exclusively created browser process/job.
        // Never signal a PID, global browser service or an existing process.
        unsafe {
            if self.assigned {
                TerminateJobObject(self.job.as_raw_handle(), 1);
            } else {
                TerminateProcess(self.process.as_raw_handle(), 1);
            }
            if WaitForSingleObject(self.process.as_raw_handle(), EXIT_BUDGET.as_millis() as u32)
                != WAIT_OBJECT_0
            {
                self.profile.keep = true;
                self.lease.disable_on_unreaped = true;
                return;
            }
            // The browser root exiting does not imply all its children did.
            if self.assigned {
                loop {
                    let mut activity = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                    if QueryInformationJobObject(
                        self.job.as_raw_handle(),
                        JobObjectBasicAccountingInformation,
                        (&raw mut activity).cast(),
                        size_of_val(&activity) as u32,
                        null_mut(),
                    ) != 0
                        && activity.ActiveProcesses == 0
                    {
                        break;
                    }
                    if Instant::now() >= end {
                        self.profile.keep = true;
                        self.lease.disable_on_unreaped = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

fn argv(path: &Path, profile: &Path, from: u32, to: u32) -> Result<Vec<u16>, String> {
    // Both paths were checked independently to be absolute, plain local
    // paths without quotes or trailing directory separators.
    if !local_fixed(path) || !local_fixed(profile) || from == 0 || to == 0 || from == to {
        return Err(UNAVAILABLE.into());
    }
    let path = path.to_str().ok_or(UNAVAILABLE)?;
    let dir = profile.to_str().ok_or(UNAVAILABLE)?;
    Ok(format!(
        "\"{path}\" \"--user-data-dir={dir}\" --remote-debugging-pipe \
         --remote-debugging-io-pipes={from},{to} --no-first-run \
         --no-default-browser-check --disable-extensions --disable-sync --disable-background-mode --new-window about:blank"
    )
    .encode_utf16()
    .chain([0])
    .collect())
}

pub(crate) fn launch(deadline: Instant, cancel: &AtomicBool) -> Result<PipeTransport, String> {
    checkpoint(deadline, cancel)?;
    ordinary_desktop()?;
    let lease = BrowserLease::acquire()?;
    let mut chosen = None;
    for (vendor, path) in candidates() {
        checkpoint(deadline, cancel)?;
        if let Ok(verified) = signature(vendor, &path) {
            chosen = Some((vendor, path, verified));
            break;
        }
    }
    let (vendor, path, _pinned_image) = chosen.ok_or(UNAVAILABLE)?;
    checkpoint(deadline, cancel)?;
    let profile = Profile::create()?;
    let directory = path.parent().ok_or(UNAVAILABLE)?;
    let mut environment = profile.environment(directory)?;
    let (child_read, writer) = pipe()?;
    let (reader, child_write) = pipe()?;
    let mut pass = [child_read.as_raw_handle(), child_write.as_raw_handle()];
    for &handle in &pass {
        // SAFETY: these are the two browser endpoints. Parent endpoints stay
        // non-inheritable and are never included in the explicit handle list.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(UNAVAILABLE.into());
        }
    }
    let mut arguments = argv(
        &path,
        &profile.dir,
        u32::try_from(pass[0] as usize).map_err(|_| UNAVAILABLE)?,
        u32::try_from(pass[1] as usize).map_err(|_| UNAVAILABLE)?,
    )?;
    let handle_list = AttributeList::handles(&mut pass)?;
    let start = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            ..Default::default()
        },
        lpAttributeList: handle_list.pointer,
    };
    let job = make_job()?;
    let mut child = PROCESS_INFORMATION::default();
    let application = wpath(&path);
    let dir = wpath(directory);
    if !no_browser_policy(vendor) {
        return Err(UNAVAILABLE.into());
    }
    ordinary_desktop()?;
    checkpoint(deadline, cancel)?;
    // SAFETY: exact verified executable, mutable fixed argv, local Unicode
    // environment, and just two explicit pipe handles in STARTUPINFOEX.
    // No ShellExecute, sockets, user profile, policy override or elevation.
    unsafe {
        if CreateProcessW(
            application.as_ptr(),
            arguments.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            environment.as_mut_ptr().cast::<c_void>(),
            dir.as_ptr(),
            &start.StartupInfo,
            &mut child,
        ) == 0
        {
            return Err(UNAVAILABLE.into());
        }
    }
    let process = owned(child.hProcess)?;
    let mut instance = Instance {
        process,
        job,
        profile,
        assigned: false,
        lease,
    };
    let child_thread = owned(child.hThread)?;
    // SAFETY: the newly created child has not executed a single instruction
    // yet. If it cannot be contained, Instance::drop terminates it unstarted.
    unsafe {
        if AssignProcessToJobObject(
            instance.job.as_raw_handle(),
            instance.process.as_raw_handle(),
        ) == 0
        {
            return Err("Не удалось изолировать процессы браузера.".into());
        }
        instance.assigned = true;
        checkpoint(deadline, cancel)?;
        if ResumeThread(child_thread.as_raw_handle()) != 1 {
            return Err(UNAVAILABLE.into());
        }
    }
    drop(handle_list);
    drop(child_read);
    drop(child_write);
    let mut transport = PipeTransport::new(instance, reader, writer)?;
    if let Err(err) = checkpoint(deadline, cancel) {
        transport.close();
        return Err(err);
    }
    Ok(transport)
}

struct SendJob {
    bytes: Vec<u8>,
    result: SyncSender<bool>,
}

pub(crate) struct PipeTransport {
    process: Option<Instance>,
    tx: Option<SyncSender<SendJob>>,
    rx: Option<Receiver<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
}

impl PipeTransport {
    fn new(process: Instance, reader: OwnedHandle, writer: OwnedHandle) -> Result<Self, String> {
        let (tx, write_jobs) = mpsc::sync_channel::<SendJob>(1);
        let (frames, rx) = mpsc::sync_channel(4);
        let mut transport = Self {
            process: Some(process),
            tx: Some(tx),
            rx: Some(rx),
            reader: None,
            writer: None,
            stopping: Arc::new(AtomicBool::new(false)),
        };
        let stopped = transport.stopping.clone();
        transport.reader = Some(
            thread::Builder::new()
                .name("skyfade-browser-rx".into())
                .spawn(move || {
                    receive_frames(File::from(reader), &frames, &stopped);
                })
                .map_err(|_| CLOSED)?,
        );
        let stopped = transport.stopping.clone();
        transport.writer = Some(
            thread::Builder::new()
                .name("skyfade-browser-tx".into())
                .spawn(move || {
                    let mut pipe = File::from(writer);
                    while let Ok(job) = write_jobs.recv() {
                        let written =
                            !stopped.load(Ordering::Acquire) && pipe.write_all(&job.bytes).is_ok();
                        let _ = job.result.send(written);
                        if !written {
                            break;
                        }
                    }
                })
                .map_err(|_| CLOSED)?,
        );
        Ok(transport)
    }

    fn close(&mut self) {
        self.stopping.store(true, Ordering::Release);
        drop(self.tx.take());
        drop(self.rx.take());
        for thread in [&self.reader, &self.writer].into_iter().flatten() {
            // SAFETY: an owned JoinHandle exposes only our corresponding
            // thread. This cancels that worker's blocking anonymous pipe I/O.
            unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
        }
        drop(self.process.take());
        for thread in [self.reader.take(), self.writer.take()]
            .into_iter()
            .flatten()
        {
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn receive_frames(mut source: impl Read, queue: &SyncSender<Vec<u8>>, stop: &AtomicBool) {
    let mut buf = [0u8; 8192];
    let mut frame = Vec::new();
    while !stop.load(Ordering::Acquire) {
        let Ok(count) = source.read(&mut buf) else {
            break;
        };
        if count == 0 {
            break;
        }
        for part in buf[..count].split_inclusive(|&byte| byte == 0) {
            let complete = part.last() == Some(&0);
            let payload = if complete {
                &part[..part.len() - 1]
            } else {
                part
            };
            if frame.len() + payload.len() > MAX_IN {
                return;
            }
            frame.extend_from_slice(payload);
            if complete && (frame.is_empty() || queue.send(std::mem::take(&mut frame)).is_err()) {
                return;
            }
        }
    }
}

fn wait<T>(rx: &Receiver<T>, deadline: Instant, cancel: &AtomicBool) -> Result<T, String> {
    loop {
        checkpoint(deadline, cancel)?;
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(POLL)) {
            Ok(value) => {
                checkpoint(deadline, cancel)?;
                return Ok(value);
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(CLOSED.into()),
        }
    }
}

impl Transport for PipeTransport {
    fn send(
        &mut self,
        request: &[u8],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let result = (|| {
            checkpoint(deadline, cancel)?;
            if request.is_empty() || request.len() > MAX_OUT || request.contains(&0) {
                return Err(INVALID.into());
            }
            let mut bytes = request.to_vec();
            bytes.push(0);
            let (done, reply) = mpsc::sync_channel(1);
            self.tx
                .as_ref()
                .ok_or(CLOSED)?
                .try_send(SendJob {
                    bytes,
                    result: done,
                })
                .map_err(|_| CLOSED)?;
            if !wait(&reply, deadline, cancel)? {
                return Err(CLOSED.into());
            }
            Ok(())
        })();
        if result.is_err() {
            self.close();
        }
        result
    }

    fn recv(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let result = self
            .rx
            .as_ref()
            .ok_or_else(|| CLOSED.to_owned())
            .and_then(|r| wait(r, deadline, cancel));
        if result.is_err() {
            self.close();
        }
        result
    }

    fn stop(&mut self) {
        self.close();
    }
}

impl Drop for PipeTransport {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn nul_frames_split_without_unbounded_buffering() {
        let stop = AtomicBool::new(false);
        let (tx, rx) = mpsc::sync_channel(3);
        receive_frames(Cursor::new(b"{}\0{\"id\":2}\0"), &tx, &stop);
        assert_eq!(rx.try_recv().unwrap(), b"{}");
        assert_eq!(rx.try_recv().unwrap(), b"{\"id\":2}");
        let mut invalid = vec![b'x'; MAX_IN + 1];
        invalid.push(0);
        receive_frames(Cursor::new(invalid), &tx, &stop);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cancellation_and_expiry_do_not_deliver_a_queued_result() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(7).unwrap();
        assert_eq!(
            wait(&rx, Instant::now(), &AtomicBool::new(false)),
            Err(EXPIRED.into())
        );
        assert_eq!(
            wait(
                &rx,
                Instant::now() + Duration::from_secs(2),
                &AtomicBool::new(true)
            ),
            Err(CANCELLED.into())
        );
        assert_eq!(
            wait(
                &rx,
                Instant::now() + Duration::from_secs(2),
                &AtomicBool::new(false)
            ),
            Ok(7)
        );
    }
}
