//! Linux Secret Service over the local desktop session bus. Use libsecret's
//! explicit service / collection API, not its pluggable password backend
//! (which may choose a file backend). Never auto-unlock or write a session key.
use super::{Error, Identity, Secret, MAX_SECRET};
use libloading::Library;
use std::{
    env,
    ffi::{c_char, c_int, c_uint, c_void, CStr, CString},
    os::unix::fs::FileTypeExt,
    path::PathBuf,
    ptr::{self, NonNull},
    slice,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, OnceLock,
    },
    thread,
    time::Duration,
};

const TIME_BUDGET: Duration = Duration::from_secs(4);
const SEARCH_ALL: c_uint = 2; // deliberately no UNLOCK or LOAD_SECRETS flags
const CREATE_REPLACE: c_uint = 2;
const MAX_MATCHES: usize = 32;
const SECRET_ERROR_IS_LOCKED: c_int = 2;
type P = *mut c_void;
type GErrorOut = *mut P;
type Release = unsafe extern "C" fn(P);
type Hash = unsafe extern "C" fn(*const c_void) -> c_uint;
type Equal = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;

#[repr(C)]
struct Node {
    data: P,
    next: *mut Node,
    prev: *mut Node,
}

macro_rules! imports {
    ($( $name:ident : $kind:ty = $symbol:literal ),+ $(,)?) => {
        struct Api {
            _libsecret: Library,
            $( $name: $kind ),+
        }
        impl Api {
            fn open() -> Result<Self, Error> {
                // SAFETY: Linux's installed libsecret ABI. The handle (and
                // dependencies) stays live for the lifetime of symbols.
                let library = unsafe { Library::new("libsecret-1.so.0") }
                    .map_err(|_| Error::Unavailable)?;
                $(let $name = *unsafe { library.get::<$kind>(concat!($symbol, "\0").as_bytes()) }
                   .map_err(|_| Error::Unavailable)?;)+
                Ok(Self { _libsecret: library, $( $name ),+ })
            }
        }
    };
}

imports! {
    service_type: unsafe extern "C" fn() -> usize = "secret_service_get_type",
    service_open: unsafe extern "C" fn(usize, *const c_char, c_uint, P, GErrorOut) -> P = "secret_service_open_sync",
    read_alias: unsafe extern "C" fn(P, *const c_char, P, GErrorOut) -> *mut c_char = "secret_service_read_alias_dbus_path_sync",
    collection: unsafe extern "C" fn(P, *const c_char, c_uint, P, GErrorOut) -> P = "secret_collection_for_alias_sync",
    collection_locked: unsafe extern "C" fn(P) -> c_int = "secret_collection_get_locked",
    search: unsafe extern "C" fn(P, *const c_void, P, c_uint, P, GErrorOut) -> *mut Node = "secret_collection_search_sync",
    create: unsafe extern "C" fn(P, *const c_void, P, *const c_char, P, c_uint, P, GErrorOut) -> P = "secret_item_create_sync",
    item_locked: unsafe extern "C" fn(P) -> c_int = "secret_item_get_locked",
    item_load: unsafe extern "C" fn(P, P, GErrorOut) -> c_int = "secret_item_load_secret_sync",
    item_secret: unsafe extern "C" fn(P) -> P = "secret_item_get_secret",
    item_set: unsafe extern "C" fn(P, P, P, GErrorOut) -> c_int = "secret_item_set_secret_sync",
    item_delete: unsafe extern "C" fn(P, P, GErrorOut) -> c_int = "secret_item_delete_sync",
    value_new: unsafe extern "C" fn(*const c_char, isize, *const c_char) -> P = "secret_value_new",
    value_get: unsafe extern "C" fn(P, *mut usize) -> *const c_char = "secret_value_get",
    value_unref: Release = "secret_value_unref",
    secret_error_domain: unsafe extern "C" fn() -> c_uint = "secret_error_get_quark",
    obj_unref: Release = "g_object_unref",
    free: Release = "g_free",
    error_free: Release = "g_error_free",
    error_matches: unsafe extern "C" fn(P, c_uint, c_int) -> c_int = "g_error_matches",
    cancellable: unsafe extern "C" fn() -> P = "g_cancellable_new",
    cancel: Release = "g_cancellable_cancel",
    new_table: unsafe extern "C" fn(Hash, Equal) -> P = "g_hash_table_new",
    insert: unsafe extern "C" fn(P, P, P) -> c_int = "g_hash_table_insert",
    str_hash: Hash = "g_str_hash",
    str_equal: Equal = "g_str_equal",
    table_unref: Release = "g_hash_table_unref",
    list_free: unsafe extern "C" fn(*mut Node, Release) = "g_list_free_full",
    object_path: unsafe extern "C" fn(P) -> *const c_char = "g_dbus_proxy_get_object_path",
    bus_get: unsafe extern "C" fn(c_int, P, GErrorOut) -> P = "g_bus_get_sync",
    bus_call: unsafe extern "C" fn(P, *const c_char, *const c_char, *const c_char, *const c_char, P, *const c_void, c_uint, c_int, P, GErrorOut) -> P = "g_dbus_connection_call_sync",
    new_string: unsafe extern "C" fn(*const c_char) -> P = "g_variant_new_string",
    new_uint: unsafe extern "C" fn(c_uint) -> P = "g_variant_new_uint32",
    new_tuple: unsafe extern "C" fn(*const P, usize) -> P = "g_variant_new_tuple",
    child: unsafe extern "C" fn(P, usize) -> P = "g_variant_get_child_value",
    count: unsafe extern "C" fn(P) -> usize = "g_variant_n_children",
    variant_string: unsafe extern "C" fn(P, *mut usize) -> *const c_char = "g_variant_get_string",
    is_type: unsafe extern "C" fn(P, *const c_void) -> c_int = "g_variant_is_of_type",
    variant_bool: unsafe extern "C" fn(P) -> c_int = "g_variant_get_boolean",
    variant_unref: Release = "g_variant_unref",
}

static API: OnceLock<Api> = OnceLock::new();
fn api() -> Result<&'static Api, Error> {
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let candidate = Api::open()?;
    // Do not unload GLib, which retains registered types and worker threads.
    let _ = API.set(candidate);
    API.get().ok_or(Error::Unavailable)
}

struct Owned(NonNull<c_void>, Release);
impl Owned {
    fn new(raw: P, release: Release) -> Option<Self> {
        NonNull::new(raw).map(|p| Self(p, release))
    }
    fn as_ptr(&self) -> P {
        self.0.as_ptr()
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: allocator-specific destructor from the acquisition site.
        unsafe { (self.1)(self.as_ptr()) }
    }
}

struct List(*mut Node, &'static Api);
impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: result is an owned GList of owned SecretItem references.
        unsafe { (self.1.list_free)(self.0, self.1.obj_unref) }
    }
}
impl List {
    fn items(&self) -> Result<Vec<P>, Error> {
        let mut result = Vec::new();
        let mut head = self.0;
        while !head.is_null() {
            if result.len() >= MAX_MATCHES {
                return Err(Error::Conflict);
            }
            // SAFETY: each link belongs to this live GList until Drop.
            let node = unsafe { &*head };
            if node.data.is_null() {
                return Err(Error::OperationFailed);
            }
            result.push(node.data);
            head = node.next;
        }
        Ok(result)
    }
}

struct CancelRequest(NonNull<c_void>, Release);
// SAFETY: only g_cancellable_cancel crosses threads; GLib explicitly makes
// cancellation thread-safe. The scope joins before releasing the GObject.
unsafe impl Send for CancelRequest {}
impl CancelRequest {
    fn request(self) {
        // SAFETY: live GCancellable owned by the outer scoped operation.
        unsafe { (self.1)(self.0.as_ptr()) }
    }
}

fn bus_address_local(address: &str) -> bool {
    !address.is_empty()
        && address.len() <= 4096
        && address.split(';').all(|addr| {
            addr.strip_prefix("unix:path=")
                .is_some_and(|path| path.starts_with('/'))
                || addr
                    .strip_prefix("unix:abstract=")
                    .is_some_and(|name| !name.is_empty() && !name.starts_with(','))
        })
}

fn desktop_bus_is_local() -> bool {
    match env::var("DBUS_SESSION_BUS_ADDRESS") {
        Ok(address) => bus_address_local(&address),
        Err(env::VarError::NotPresent) => {
            // GLib falls back to $XDG_RUNTIME_DIR/bus. Do not let it invoke
            // dbus-launch or an alternative transport if no desktop bus exists.
            env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .is_some_and(|dir| {
                    dir.is_absolute()
                        && dir
                            .join("bus")
                            .metadata()
                            .is_ok_and(|m| m.file_type().is_socket())
                })
        }
        Err(env::VarError::NotUnicode(_)) => false,
    }
}

struct Session {
    api: &'static Api,
    cancel: Owned,
}

impl Session {
    fn run<T>(op: impl FnOnce(&Self) -> Result<T, Error>) -> Result<T, Error> {
        if !desktop_bus_is_local() {
            return Err(Error::Unavailable);
        }
        let api = api()?;
        let cancel =
            Owned::new(unsafe { (api.cancellable)() }, api.obj_unref).ok_or(Error::Unavailable)?;
        let signal = CancelRequest(cancel.0, api.cancel);
        let timed = AtomicBool::new(false);
        let clock = &timed;
        // A single short-lived watchdog. No operation continues on a detached
        // worker after the UI is told that the operation reached a result.
        let this = Self { api, cancel };
        let answer = thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            let _guard = thread::Builder::new()
                .name("skyfade-keyring-deadline".into())
                .spawn_scoped(scope, move || {
                    if wait.recv_timeout(TIME_BUDGET) == Err(mpsc::RecvTimeoutError::Timeout) {
                        clock.store(true, Ordering::Release);
                        signal.request();
                    }
                })
                .map_err(|_| Error::Unavailable)?;
            let answer = op(&this);
            drop(done);
            answer
        });
        if answer.is_err() && timed.load(Ordering::Acquire) {
            Err(Error::TimedOut)
        } else {
            answer
        }
    }

    fn checked(&self, err: P, otherwise: Error) -> Result<(), Error> {
        let Some(err) = Owned::new(err, self.api.error_free) else {
            return Ok(());
        };
        // Do not read, forward or log raw GError messages.
        if unsafe {
            (self.api.error_matches)(
                err.as_ptr(),
                (self.api.secret_error_domain)(),
                SECRET_ERROR_IS_LOCKED,
            )
        } != 0
        {
            Err(Error::Locked)
        } else {
            Err(otherwise)
        }
    }

    fn bus_call(
        &self,
        bus: &Owned,
        method: &CStr,
        parameters: P,
        expected: &CStr,
    ) -> Result<Owned, Error> {
        self.call_no_start(
            bus,
            (
                c"org.freedesktop.DBus",
                c"/org/freedesktop/DBus",
                c"org.freedesktop.DBus",
            ),
            method,
            parameters,
            expected,
        )
    }

    fn call_no_start(
        &self,
        bus: &Owned,
        (destination, path, interface): (&CStr, &CStr, &CStr),
        method: &CStr,
        parameters: P,
        expected: &CStr,
    ) -> Result<Owned, Error> {
        const NO_AUTO_START: c_uint = 1;
        let mut err = ptr::null_mut();
        let a = self.api;
        // SAFETY: documented GDBus ABI. `expected` contains a static valid
        // GVariantType signature. This call consumes any floating tuple.
        let raw = unsafe {
            (a.bus_call)(
                bus.as_ptr(),
                destination.as_ptr(),
                path.as_ptr(),
                interface.as_ptr(),
                method.as_ptr(),
                parameters,
                expected.as_ptr().cast(),
                NO_AUTO_START,
                3200,
                self.cancel.as_ptr(),
                &mut err,
            )
        };
        let reply = Owned::new(raw, a.variant_unref);
        self.checked(err, Error::Unavailable)?;
        reply.ok_or(Error::Unavailable)
    }

    fn variant_child(&self, parent: &Owned, i: usize) -> Result<Owned, Error> {
        // SAFETY: replies are validated against the specified tuple signatures;
        // callers use index 0 of a one-member tuple, a boxed variant, or a
        // checked array index.
        let raw = unsafe { (self.api.child)(parent.as_ptr(), i) };
        Owned::new(raw, self.api.variant_unref).ok_or(Error::Unavailable)
    }

    fn has_owner(&self, bus: &Owned, name: &CStr) -> Result<bool, Error> {
        let a = self.api;
        let parameters = unsafe { (a.new_tuple)([(a.new_string)(name.as_ptr())].as_ptr(), 1) };
        let reply = self.bus_call(bus, c"NameHasOwner", parameters, c"(b)")?;
        let value = self.variant_child(&reply, 0)?;
        Ok(unsafe { (a.variant_bool)(value.as_ptr()) } != 0)
    }

    fn session_bus(&self) -> Result<Owned, Error> {
        const BUS_SESSION: c_int = 2;
        let mut err = ptr::null_mut();
        let raw = unsafe { (self.api.bus_get)(BUS_SESSION, self.cancel.as_ptr(), &mut err) };
        let bus = Owned::new(raw, self.api.obj_unref);
        self.checked(err, Error::Unavailable)?;
        bus.ok_or(Error::Unavailable)
    }

    /// The caller obtained this field from a type-checked (s) or (o) response.
    /// Reference the variant, not the current DBus connection, for its lifetime.
    fn reply_string<'a>(&self, value: &'a Owned) -> Result<&'a CStr, Error> {
        // SAFETY: GLib guarantees NUL-terminated storage for these types until
        // the owning variant is released.
        let ptr = unsafe { (self.api.variant_string)(value.as_ptr(), ptr::null_mut()) };
        if ptr.is_null() {
            return Err(Error::Unavailable);
        }
        Ok(unsafe { CStr::from_ptr(ptr) })
    }

    /// A user-triggered readiness probe. It does NOT run the service activation
    /// path, create a libsecret session, enumerate/search for items, unlock a
    /// collection or fetch any secret. Pin calls to the current unique owner;
    /// never auto-start a daemon or follow a replacement during the check.
    fn status_only(&self) -> Result<(), Error> {
        let a = self.api;
        let bus = self.session_bus()?;
        let string_arg =
            |name: &CStr| unsafe { (a.new_tuple)([(a.new_string)(name.as_ptr())].as_ptr(), 1) };
        let reply = self.bus_call(
            &bus,
            c"GetNameOwner",
            string_arg(c"org.freedesktop.secrets"),
            c"(s)",
        )?;
        let owner = self.variant_child(&reply, 0)?;
        let dest = self.reply_string(&owner)?;
        if !dest.to_bytes().starts_with(b":") {
            return Err(Error::Unavailable);
        }
        let alias = |name: &CStr| -> Result<Owned, Error> {
            let reply = self.call_no_start(
                &bus,
                (
                    dest,
                    c"/org/freedesktop/secrets",
                    c"org.freedesktop.Secret.Service",
                ),
                c"ReadAlias",
                string_arg(name),
                c"(o)",
            )?;
            self.variant_child(&reply, 0)
        };
        let default_path = alias(c"default")?;
        let path = self.reply_string(&default_path)?;
        if path == c"/"
            || path == c"/org/freedesktop/secrets/collection/session"
            || self.reply_string(&alias(c"session")?)? == path
        {
            return Err(Error::NoDefault);
        }
        let args = unsafe {
            (a.new_tuple)(
                [
                    (a.new_string)(c"org.freedesktop.Secret.Collection".as_ptr()),
                    (a.new_string)(c"Locked".as_ptr()),
                ]
                .as_ptr(),
                2,
            )
        };
        let reply = self.call_no_start(
            &bus,
            (dest, path, c"org.freedesktop.DBus.Properties"),
            c"Get",
            args,
            c"(v)",
        )?;
        let variant = self.variant_child(&reply, 0)?;
        let locked = self.variant_child(&variant, 0)?;
        // SAFETY: (v) can wrap a value of any type, so validate before reading.
        if unsafe { (a.is_type)(locked.as_ptr(), c"b".as_ptr().cast()) } == 0 {
            return Err(Error::Unavailable);
        }
        if unsafe { (a.variant_bool)(locked.as_ptr()) } != 0 {
            return Err(Error::Locked);
        }
        Ok(())
    }

    /// Recent KDE installs activate ksecretd under a different fixed name.
    /// Existing Secret Service ownership/activation takes precedence. No
    /// credential attributes or bytes ever go to the KDE alias or bus daemon.
    fn ensure_secret_service(&self) -> Result<(), Error> {
        let a = self.api;
        let fdo = c"org.freedesktop.secrets";
        let compat = c"org.kde.secretservicecompat";
        let bus = self.session_bus()?;
        if self.has_owner(&bus, fdo)? {
            return Ok(());
        }
        let reply = self.bus_call(&bus, c"ListActivatableNames", ptr::null_mut(), c"(as)")?;
        let all = self.variant_child(&reply, 0)?;
        let count = unsafe { (a.count)(all.as_ptr()) };
        if count > 4096 {
            return Err(Error::Unavailable);
        }
        let mut compat_available = false;
        for i in 0..count {
            let item = self.variant_child(&all, i)?;
            // SAFETY: the list contains strings whose backing variant is alive.
            let raw = unsafe { (a.variant_string)(item.as_ptr(), ptr::null_mut()) };
            if raw.is_null() {
                return Err(Error::Unavailable);
            }
            let name = unsafe { CStr::from_ptr(raw) };
            if name == fdo {
                return Ok(());
            } // Normal FDO activation by libsecret.
            compat_available |= name == compat;
        }
        if !compat_available {
            return Err(Error::Unavailable);
        }
        let parameters = unsafe {
            (a.new_tuple)(
                [(a.new_string)(compat.as_ptr()), (a.new_uint)(0)].as_ptr(),
                2,
            )
        };
        self.bus_call(&bus, c"StartServiceByName", parameters, c"(u)")?;
        // The same daemon may register its two names a few ticks apart.
        for _ in 0..5 {
            if self.has_owner(&bus, fdo)? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(Error::Unavailable)
    }

    fn default_collection(&self) -> Result<Collection, Error> {
        self.ensure_secret_service()?;
        let a = self.api;
        let c = self.cancel.as_ptr();
        let mut err = ptr::null_mut();
        // SAFETY: use libsecret’s actual SecretService GType, no eager
        // collections or session negotiation. Fixed desktop service.
        let raw = unsafe {
            (a.service_open)(
                (a.service_type)(),
                c"org.freedesktop.secrets".as_ptr(),
                0,
                c,
                &mut err,
            )
        };
        let service = Owned::new(raw, a.obj_unref);
        self.checked(err, Error::Unavailable)?;
        let service = service.ok_or(Error::Unavailable)?;
        // A real persistent collection is required. Don't create collections
        // or fall back to the special session alias.
        let raw = unsafe { (a.collection)(service.as_ptr(), c"default".as_ptr(), 0, c, &mut err) };
        let default = Owned::new(raw, a.obj_unref);
        self.checked(err, Error::Unavailable)?;
        // libsecret returns NULL without GError when no alias is assigned
        // (ReadAlias returns "/"). This is not a missing or locked service.
        let default = default.ok_or(Error::NoDefault)?;
        if unsafe { (a.collection_locked)(default.as_ptr()) } != 0 {
            return Err(Error::Locked);
        }
        let path = unsafe { (a.object_path)(default.as_ptr()) };
        let raw_session_path =
            unsafe { (a.read_alias)(service.as_ptr(), c"session".as_ptr(), c, &mut err) };
        let session_path = Owned::new(raw_session_path.cast(), a.free);
        self.checked(err, Error::Unavailable)?;
        // Borrowed object's path remains valid until default is released.
        if path.is_null() {
            return Err(Error::Unavailable);
        }
        let path = unsafe { CStr::from_ptr(path) };
        if path == c"/org/freedesktop/secrets/collection/session"
            || session_path
                .as_ref()
                .is_some_and(|s| unsafe { CStr::from_ptr(s.as_ptr().cast()) } == path)
        {
            return Err(Error::NoDefault);
        }
        Ok(Collection {
            object: default,
            _service: service,
        })
    }

    fn attrs(&self, id: &Identity<'_>) -> Result<Attributes, Error> {
        // Identity is validated hex; it is not the key material. GLib owns
        // only its table; the CStrings/static C literals outlive the table.
        let token = CString::new(id.0.as_bytes()).map_err(|_| Error::InvalidIdentity)?;
        let a = self.api;
        let table = Owned::new(
            unsafe { (a.new_table)(a.str_hash, a.str_equal) },
            a.table_unref,
        )
        .ok_or(Error::Unavailable)?;
        unsafe {
            (a.insert)(
                table.as_ptr(),
                c"application".as_ptr().cast_mut().cast(),
                c"com.skyfade.ProviderCredential.v1"
                    .as_ptr()
                    .cast_mut()
                    .cast(),
            );
            (a.insert)(
                table.as_ptr(),
                c"profile".as_ptr().cast_mut().cast(),
                token.as_ptr().cast_mut().cast(),
            );
        }
        Ok(Attributes {
            table,
            _token: token,
        })
    }

    fn search(&self, collection: &Owned, attrs: &Attributes) -> Result<List, Error> {
        let mut err = ptr::null_mut();
        let all = unsafe {
            (self.api.search)(
                collection.as_ptr(),
                ptr::null(),
                attrs.table.as_ptr(),
                SEARCH_ALL,
                self.cancel.as_ptr(),
                &mut err,
            )
        };
        let list = List(all, self.api);
        self.checked(err, Error::OperationFailed)?;
        Ok(list)
    }

    fn unlocked(&self, item: P) -> Result<(), Error> {
        if unsafe { (self.api.item_locked)(item) } == 0 {
            Ok(())
        } else {
            Err(Error::Locked)
        }
    }

    fn verify_bool(&self, ok: c_int, err: P) -> Result<(), Error> {
        self.checked(err, Error::OperationFailed)?;
        if ok != 0 {
            Ok(())
        } else {
            Err(Error::OperationFailed)
        }
    }
}

/// libsecret's collection proxy references its service weakly; drop the
/// collection first and keep the service alive for every item operation.
struct Collection {
    object: Owned,
    _service: Owned,
}
impl std::ops::Deref for Collection {
    type Target = Owned;
    fn deref(&self) -> &Self::Target {
        &self.object
    }
}

struct Attributes {
    // Struct fields drop in declaration order. The table borrows token.
    table: Owned,
    _token: CString,
}

pub(super) fn status() -> Result<(), Error> {
    Session::run(Session::status_only)
}

pub(super) fn load(id: &Identity<'_>) -> Result<Option<Secret>, Error> {
    Session::run(|run| {
        let a = run.api;
        let collection = run.default_collection()?;
        let attrs = run.attrs(id)?;
        let list = run.search(&collection, &attrs)?;
        let items = list.items()?;
        let item = match items.as_slice() {
            [] => return Ok(None),
            [item] => *item,
            _ => return Err(Error::Conflict),
        };
        run.unlocked(item)?;
        let mut err = ptr::null_mut();
        let ok = unsafe { (a.item_load)(item, run.cancel.as_ptr(), &mut err) };
        run.verify_bool(ok, err)?;
        // SecretValue owns a ref-counted buffer, released with libsecret's
        // clearing allocator; Rust makes one validated zeroizing copy.
        let value = Owned::new(unsafe { (a.item_secret)(item) }, a.value_unref)
            .ok_or(Error::OperationFailed)?;
        let mut n = 0;
        let data = unsafe { (a.value_get)(value.as_ptr(), &mut n) };
        if data.is_null() || n == 0 || n > MAX_SECRET {
            return Err(Error::InvalidSecret);
        }
        // SAFETY: borrowed exactly n bytes while SecretValue is still held.
        let bytes = unsafe { slice::from_raw_parts(data.cast::<u8>(), n) };
        Secret::from_bytes(bytes).map(Some)
    })
}

pub(super) fn save(id: &Identity<'_>, secret: &Secret) -> Result<(), Error> {
    Session::run(|run| {
        let a = run.api;
        let collection = run.default_collection()?;
        let attrs = run.attrs(id)?;
        let list = run.search(&collection, &attrs)?;
        let items = list.items()?;
        if items.len() > 1 {
            return Err(Error::Conflict);
        }
        if let [item] = items.as_slice() {
            run.unlocked(*item)?;
        }
        let bytes = secret.as_str().as_bytes();
        // SAFETY: explicit byte length, libsecret takes its own secure copy.
        let value = Owned::new(
            unsafe {
                (a.value_new)(
                    bytes.as_ptr().cast(),
                    bytes.len() as isize,
                    c"text/plain".as_ptr(),
                )
            },
            a.value_unref,
        )
        .ok_or(Error::OperationFailed)?;
        let mut err = ptr::null_mut();
        if let [item] = items.as_slice() {
            let ok = unsafe { (a.item_set)(*item, value.as_ptr(), run.cancel.as_ptr(), &mut err) };
            return run.verify_bool(ok, err);
        }
        let label = c"skyfade · Ключ провайдера";
        // Replace on create prevents duplicate records from a simultaneous
        // create against the same credential identity in another process.
        let raw = unsafe {
            (a.create)(
                collection.as_ptr(),
                ptr::null(),
                attrs.table.as_ptr(),
                label.as_ptr(),
                value.as_ptr(),
                CREATE_REPLACE,
                run.cancel.as_ptr(),
                &mut err,
            )
        };
        let item = Owned::new(raw, a.obj_unref);
        run.checked(err, Error::OperationFailed)?;
        item.ok_or(Error::OperationFailed).map(|_| ())
    })
}

pub(super) fn delete(id: &Identity<'_>) -> Result<bool, Error> {
    Session::run(|run| {
        let collection = run.default_collection()?;
        let attrs = run.attrs(id)?;
        let list = run.search(&collection, &attrs)?;
        let items = list.items()?;
        // Explicit deletion targets all exact duplicates, never another
        // app, profile, collection, or provider URL. Check locks first.
        for &item in &items {
            run.unlocked(item)?;
        }
        for &item in &items {
            let mut err = ptr::null_mut();
            let ok = unsafe { (run.api.item_delete)(item, run.cancel.as_ptr(), &mut err) };
            run.verify_bool(ok, err)?;
        }
        Ok(!items.is_empty())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_desktop_unix_bus_is_accepted() {
        for local in [
            "unix:path=/run/user/1000/bus",
            "unix:abstract=/tmp/dbus-QA,guid=dead",
            "unix:path=/tmp/one;unix:path=/tmp/two",
        ] {
            assert!(super::bus_address_local(local));
        }
        for bad in [
            "",
            "tcp:host=127.0.0.1,port=2000",
            "nonce-tcp:host=127.0.0.1,port=2000",
            "autolaunch:",
            "unixexec:path=/tmp",
            "unix:path=",
            "unix:path=relative",
            "unix:path=/tmp/good;tcp:host=localhost",
            "unix:abstract=,guid=xyz",
            "unix:path=/tmp/s;",
        ] {
            assert!(!super::bus_address_local(bad));
        }
    }
}
