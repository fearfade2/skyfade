//! Native Linux tray with a dedicated GTK/GLib event thread. The tray never captures a window,
//! keeps an assistant request running, edits credentials, or auto-starts.
use super::TrayEvent;
#[path = "tray_asset.rs"]
mod tray_asset;
use libloading::Library;
use std::cell::Cell;
use std::ffi::{c_char, c_int, c_ulong, c_void, CStr};
use std::os::unix::ffi::OsStrExt;
use std::ptr::{null_mut, NonNull};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

type Ptr = *mut c_void;
type Widget = NonNull<c_void>;
type Callback = unsafe extern "C" fn();
type DestroyClosure = unsafe extern "C" fn(Ptr, Ptr);
type MenuPosition = unsafe extern "C" fn(Ptr, *mut c_int, *mut c_int, *mut c_int, Ptr);

const UNAVAILABLE: &str =
    "Панель задач не поддерживает значки skyfade. Приложение останется открытым.";
const APP_ID: &CStr = c"skyfade";
const FALLBACK_ICON: &CStr = c"applications-accessories";
const LABEL: &CStr = c"skyfade";

macro_rules! bind {
    ($name:ident, $soname:literal, {$($fn:ident : $signature:ty),* $(,)?}) => {
        struct $name {
            $($fn: $signature,)*
            _library: Library,
        }

        impl $name {
            fn open() -> Option<Self> {
                // SAFETY: resolve only known functions from the named system
                // SONAME, with signatures from the installed stable C API.
                // Keep the handle for the entire process (GTypes can cache pointers).
                unsafe {
                    let library = Library::new($soname).ok()?;
                    Some(Self {
                        $($fn: *library.get::<$signature>(
                            concat!(stringify!($fn), "\0").as_bytes(),
                        ).ok()?,)*
                        _library: library,
                    })
                }
            }

            fn get() -> Option<&'static Self> {
                static LIB: OnceLock<Option<$name>> = OnceLock::new();
                LIB.get_or_init(Self::open).as_ref()
            }
        }
    };
}

bind!(Gtk, "libgtk-3.so.0", {
    gtk_init_check: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int,
    gtk_menu_new: unsafe extern "C" fn() -> Ptr,
    gtk_menu_item_new_with_label: unsafe extern "C" fn(*const c_char) -> Ptr,
    gtk_menu_shell_append: unsafe extern "C" fn(Ptr, Ptr),
    gtk_menu_popdown: unsafe extern "C" fn(Ptr),
    gtk_widget_show_all: unsafe extern "C" fn(Ptr),
    gtk_widget_destroy: unsafe extern "C" fn(Ptr),
    gtk_status_icon_new_from_file: unsafe extern "C" fn(*const c_char) -> Ptr,
    gtk_status_icon_new_from_icon_name: unsafe extern "C" fn(*const c_char) -> Ptr,
    gtk_status_icon_set_name: unsafe extern "C" fn(Ptr, *const c_char),
    gtk_status_icon_set_title: unsafe extern "C" fn(Ptr, *const c_char),
    gtk_status_icon_set_tooltip_text: unsafe extern "C" fn(Ptr, *const c_char),
    gtk_status_icon_set_visible: unsafe extern "C" fn(Ptr, c_int),
    gtk_status_icon_is_embedded: unsafe extern "C" fn(Ptr) -> c_int,
    gtk_menu_popup: unsafe extern "C" fn(Ptr, Ptr, Ptr, Option<MenuPosition>, Ptr, u32, u32),
    gtk_status_icon_position_menu: MenuPosition,
    gdk_display_get_default: unsafe extern "C" fn() -> Ptr,
    gdk_x11_display_get_type: unsafe extern "C" fn() -> usize,
    g_type_check_instance_is_a: unsafe extern "C" fn(Ptr, usize) -> c_int,
    g_object_ref_sink: unsafe extern "C" fn(Ptr) -> Ptr,
    g_object_ref: unsafe extern "C" fn(Ptr) -> Ptr,
    g_object_unref: unsafe extern "C" fn(Ptr),
    g_signal_connect_data: unsafe extern "C" fn(Ptr, *const c_char, Callback, Ptr, DestroyClosure, c_int) -> c_ulong,
    g_main_context_iteration: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    g_main_context_default: unsafe extern "C" fn() -> Ptr,
    g_main_context_wakeup: unsafe extern "C" fn(Ptr),
    g_main_context_acquire: unsafe extern "C" fn(Ptr) -> c_int,
    g_main_context_release: unsafe extern "C" fn(Ptr),
});

bind!(XApp, "libxapp.so.1", {
    xapp_status_icon_new_with_name: unsafe extern "C" fn(*const c_char) -> Ptr,
    xapp_status_icon_set_icon_name: unsafe extern "C" fn(Ptr, *const c_char),
    xapp_status_icon_set_tooltip_text: unsafe extern "C" fn(Ptr, *const c_char),
    xapp_status_icon_set_visible: unsafe extern "C" fn(Ptr, c_int),
    xapp_status_icon_set_secondary_menu: unsafe extern "C" fn(Ptr, Ptr),
    xapp_status_icon_get_state: unsafe extern "C" fn(Ptr) -> c_int,
});

fn unix_bus(v: &[u8]) -> bool {
    (v.starts_with(b"unix:path=/")
        || v.strip_prefix(b"unix:abstract=")
            .is_some_and(|s| !s.is_empty()))
        && !v.iter().any(|b| *b == b';' || b.is_ascii_control())
}

fn local_bus() -> bool {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| unix_bus(v.as_bytes()))
}

/// Exactly one GTK / GLib event owner; winit never calls GTK.
static TRAY_LIVE: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Lease {
    fn take() -> Option<Self> {
        TRAY_LIVE
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        Some(Self)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        TRAY_LIVE.store(false, Ordering::Release);
    }
}

struct Object {
    gtk: &'static Gtk,
    ptr: Widget,
}
impl Object {
    fn take(gtk: &'static Gtk, raw: Ptr) -> Result<Self, String> {
        Ok(Self {
            gtk,
            ptr: NonNull::new(raw).ok_or(UNAVAILABLE)?,
        })
    }

    fn ptr(&self) -> Ptr {
        self.ptr.as_ptr()
    }
}
impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: exactly one owned GObject reference.
        unsafe { (self.gtk.g_object_unref)(self.ptr()) }
    }
}

struct Sink {
    running: Cell<bool>,
    send: Box<dyn Fn(TrayEvent) + Send>,
}
impl Sink {
    fn dispatch(&self, action: TrayEvent) {
        if self.running.get() {
            // Callers post winit events; never allow a Rust panic across GTK ABI.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.send)(action)));
        }
    }
}

struct Click {
    sink: Rc<Sink>,
    event: fn() -> TrayEvent,
}

struct Popup {
    menu: Object,
    sink: Rc<Sink>,
}

unsafe extern "C" fn menu_click(_: Ptr, data: Ptr) {
    // SAFETY: connect() installs a live Click object, released by its signal closure.
    let click = unsafe { &*data.cast::<Click>() };
    click.sink.dispatch((click.event)());
}

unsafe extern "C" fn xapp_click(_: Ptr, button: u32, _: u32, data: Ptr) {
    if button == 1 {
        // SAFETY: the documented XAppStatusIcon::activate ABI carries button/time.
        unsafe { menu_click(null_mut(), data) };
    }
}

unsafe extern "C" fn gtk_popup(icon: Ptr, button: u32, time: u32, data: Ptr) {
    // SAFETY: connect() owns Popup and a reference to its GTK3 menu.
    let ctx = unsafe { &*data.cast::<Popup>() };
    if ctx.sink.running.get() {
        let api = ctx.menu.gtk;
        // SAFETY: GtkStatusIcon and GtkMenu outlive this dispatch.
        unsafe {
            (api.gtk_menu_popup)(
                ctx.menu.ptr(),
                null_mut(),
                null_mut(),
                Some(api.gtk_status_icon_position_menu),
                icon,
                button,
                time,
            )
        }
    }
}

unsafe extern "C" fn free_userdata<T>(data: Ptr, _: Ptr) {
    // SAFETY: this is the unique owner transferred to a GTK signal closure.
    unsafe {
        drop(Box::from_raw(data.cast::<T>()));
    }
}

fn connect<T>(
    gtk: &'static Gtk,
    emitter: Widget,
    signal: &CStr,
    callback: Callback,
    data: T,
) -> Result<(), String> {
    let owned = Box::into_raw(Box::new(data));
    // SAFETY: emitters and callbacks are explicitly paired to GTK's documented
    // signal ABI. GLib owns userdata once it creates the closure.
    let handle = unsafe {
        (gtk.g_signal_connect_data)(
            emitter.as_ptr(),
            signal.as_ptr(),
            callback,
            owned.cast(),
            free_userdata::<T>,
            0,
        )
    };
    if handle == 0 {
        // SAFETY: an invalid signal created no closure.
        unsafe {
            drop(Box::from_raw(owned));
        }
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

struct Menu(Object);
impl Menu {
    fn new(gtk: &'static Gtk, sink: &Rc<Sink>) -> Result<Self, String> {
        // SAFETY: all GTK calls are on the GTK worker after gtk_init_check.
        let menu = unsafe {
            let raw = (gtk.gtk_menu_new)();
            if raw.is_null() {
                return Err(UNAVAILABLE.into());
            }
            Self(Object::take(gtk, (gtk.g_object_ref_sink)(raw))?)
        };
        type MenuEntry = (&'static CStr, fn() -> TrayEvent);
        let entries: [MenuEntry; 5] = [
            (c"Открыть skyfade", || TrayEvent::Show),
            (c"Быстрая сессия", || TrayEvent::QuickSession),
            (c"Остановить текущую работу", || {
                TrayEvent::Stop
            }),
            (c"Настроить API-ключи", || TrayEvent::OpenKeys),
            (c"Выйти", || TrayEvent::Exit),
        ];
        for (label, event) in entries {
            // SAFETY: menu is a GtkMenuShell; appending sinks each child's
            // floating ref. The signal userdata belongs to that GtkMenuItem.
            let item = unsafe {
                let item = NonNull::new((gtk.gtk_menu_item_new_with_label)(label.as_ptr()))
                    .ok_or(UNAVAILABLE)?;
                (gtk.gtk_menu_shell_append)(menu.0.ptr(), item.as_ptr());
                item
            };
            // SAFETY: GtkMenuItem::activate has instance and userdata only.
            let cb = unsafe {
                std::mem::transmute::<unsafe extern "C" fn(Ptr, Ptr), Callback>(menu_click)
            };
            connect(
                gtk,
                item,
                c"activate",
                cb,
                Click {
                    sink: Rc::clone(sink),
                    event,
                },
            )?;
        }
        // SAFETY: show menu contents, not a standalone window.
        unsafe { (gtk.gtk_widget_show_all)(menu.0.ptr()) };
        Ok(menu)
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: popup is withdrawn and its children destroyed before our
        // owning GObject reference drops. This runs on the same thread.
        unsafe {
            (self.0.gtk.gtk_menu_popdown)(self.0.ptr());
            (self.0.gtk.gtk_widget_destroy)(self.0.ptr());
        }
    }
}

enum Icon {
    Cinnamon(&'static XApp, Object),
    XEmbed(Object),
}
impl Icon {
    fn xapp(
        gtk: &'static Gtk,
        menu: &Menu,
        sink: &Rc<Sink>,
        asset: Option<&CStr>,
    ) -> Result<Self, String> {
        let api = XApp::get().ok_or(UNAVAILABLE)?;
        // SAFETY: XApp constructor returns a full GObject reference.
        let object = Object::take(gtk, unsafe {
            (api.xapp_status_icon_new_with_name)(APP_ID.as_ptr())
        })?;
        let icon = Self::Cinnamon(api, object);
        let Self::Cinnamon(_, object) = &icon else {
            unreachable!()
        };
        // SAFETY: XAppStatusIcon::activate has instance, guint, guint32, userdata.
        let cb = unsafe {
            std::mem::transmute::<unsafe extern "C" fn(Ptr, u32, u32, Ptr), Callback>(xapp_click)
        };
        connect(
            gtk,
            object.ptr,
            c"activate",
            cb,
            Click {
                sink: Rc::clone(sink),
                event: || TrayEvent::Show,
            },
        )?;
        // SAFETY: valid XAppStatusIcon and GtkMenu. The secondary menu takes
        // an additional reference, removed before shutdown; no primary menu
        // means a left click emits activate.
        unsafe {
            (api.xapp_status_icon_set_icon_name)(
                object.ptr(),
                asset.unwrap_or(FALLBACK_ICON).as_ptr(),
            );
            (api.xapp_status_icon_set_tooltip_text)(object.ptr(), LABEL.as_ptr());
            (api.xapp_status_icon_set_secondary_menu)(object.ptr(), menu.0.ptr());
            (api.xapp_status_icon_set_visible)(object.ptr(), 1);
        }
        Ok(icon)
    }

    fn legacy(
        gtk: &'static Gtk,
        menu: &Menu,
        sink: &Rc<Sink>,
        asset: Option<&CStr>,
    ) -> Result<Self, String> {
        // SAFETY: GtkStatusIcon constructor returns a full GObject reference.
        let object = Object::take(gtk, unsafe {
            match asset {
                Some(path) => (gtk.gtk_status_icon_new_from_file)(path.as_ptr()),
                None => (gtk.gtk_status_icon_new_from_icon_name)(FALLBACK_ICON.as_ptr()),
            }
        })?;
        let icon = Self::XEmbed(object);
        let Self::XEmbed(object) = &icon else {
            unreachable!()
        };
        // SAFETY: these are the exact GtkStatusIcon::activate/popup-menu ABIs.
        let click =
            unsafe { std::mem::transmute::<unsafe extern "C" fn(Ptr, Ptr), Callback>(menu_click) };
        let popup = unsafe {
            std::mem::transmute::<unsafe extern "C" fn(Ptr, u32, u32, Ptr), Callback>(gtk_popup)
        };
        connect(
            gtk,
            object.ptr,
            c"activate",
            click,
            Click {
                sink: Rc::clone(sink),
                event: || TrayEvent::Show,
            },
        )?;
        // SAFETY: create one menu ref for as long as Gtk owns popup callback.
        let popup_menu = Object::take(gtk, unsafe { (gtk.g_object_ref)(menu.0.ptr()) })?;
        connect(
            gtk,
            object.ptr,
            c"popup-menu",
            popup,
            Popup {
                menu: popup_menu,
                sink: Rc::clone(sink),
            },
        )?;
        // SAFETY: GtkStatusIcon property setters copy the static strings.
        unsafe {
            (gtk.gtk_status_icon_set_name)(object.ptr(), APP_ID.as_ptr());
            (gtk.gtk_status_icon_set_title)(object.ptr(), LABEL.as_ptr());
            (gtk.gtk_status_icon_set_tooltip_text)(object.ptr(), LABEL.as_ptr());
            (gtk.gtk_status_icon_set_visible)(object.ptr(), 1);
        }
        Ok(icon)
    }

    fn available(&self) -> bool {
        // SAFETY: getters on live main-thread tray objects.
        unsafe {
            match self {
                // In libxapp, native=0, fallback=1 only if an actual tray
                // embeds it, no_support=2. Leave window visible otherwise.
                Self::Cinnamon(api, icon) => {
                    matches!((api.xapp_status_icon_get_state)(icon.ptr()), 0 | 1)
                }
                Self::XEmbed(icon) => (icon.gtk.gtk_status_icon_is_embedded)(icon.ptr()) != 0,
            }
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: stop exposing live status/menu objects before unref. The
        // signal sink is disabled by LinuxTray first; pending callbacks no-op.
        unsafe {
            match self {
                Self::Cinnamon(api, icon) => {
                    (api.xapp_status_icon_set_visible)(icon.ptr(), 0);
                    (api.xapp_status_icon_set_secondary_menu)(icon.ptr(), null_mut());
                }
                Self::XEmbed(icon) => (icon.gtk.gtk_status_icon_set_visible)(icon.ptr(), 0),
            }
        }
    }
}

#[derive(Default)]
struct State {
    available: AtomicBool,
    stop: AtomicBool,
}

fn update_available(state: &State, sink: &Sink, available: bool) {
    let previous = state.available.swap(available, Ordering::AcqRel);
    if previous && !available && !state.stop.load(Ordering::Acquire) {
        // A removed/crashed panel must not strand the application.
        sink.dispatch(TrayEvent::Show);
    }
}

struct ContextLock {
    gtk: &'static Gtk,
    ptr: Widget,
}
impl ContextLock {
    fn new(gtk: &'static Gtk) -> Option<Self> {
        // SAFETY: GMainContext default is process-global and never freed.
        unsafe {
            let ptr = NonNull::new((gtk.g_main_context_default)())?;
            if (gtk.g_main_context_acquire)(ptr.as_ptr()) == 0 {
                return None;
            }
            Some(Self { gtk, ptr })
        }
    }
}
impl Drop for ContextLock {
    fn drop(&mut self) {
        // SAFETY: released on the same thread exactly once.
        unsafe { (self.gtk.g_main_context_release)(self.ptr.as_ptr()) };
    }
}

fn run(
    gtk: &'static Gtk,
    state: &State,
    on_event: Box<dyn Fn(TrayEvent) + Send>,
    started: std::sync::mpsc::SyncSender<Result<(), String>>,
) {
    let init = || -> Result<(ContextLock, Rc<Sink>, Menu, Icon), String> {
        let context = ContextLock::new(gtk).ok_or(UNAVAILABLE)?;
        // SAFETY: this worker owns all GTK calls and registered callbacks.
        // No app window opens, only desktop menu/status objects.
        unsafe {
            if (gtk.gtk_init_check)(null_mut(), null_mut()) == 0 {
                return Err(UNAVAILABLE.into());
            }
            let display = (gtk.gdk_display_get_default)();
            if display.is_null()
                || (gtk.g_type_check_instance_is_a)(display, (gtk.gdk_x11_display_get_type)()) == 0
            {
                return Err(UNAVAILABLE.into());
            }
        }
        let sink = Rc::new(Sink {
            running: Cell::new(true),
            send: on_event,
        });
        let menu = Menu::new(gtk, &sink)?;
        let image = tray_asset::resolve();
        let asset = image.as_deref();
        let icon = if local_bus() {
            Icon::xapp(gtk, &menu, &sink, asset)
                .or_else(|_| Icon::legacy(gtk, &menu, &sink, asset))?
        } else {
            Icon::legacy(gtk, &menu, &sink, asset)?
        };
        Ok((context, sink, menu, icon))
    };
    let (context, sink, menu, icon) = match init() {
        Ok(v) => v,
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    let _ = started.send(Ok(()));
    while !state.stop.load(Ordering::Acquire) {
        update_available(state, &sink, icon.available());
        // SAFETY: this worker owns the context. Block only this thread
        // until a panel/GTK callback or Drop's cross-thread wakeup.
        unsafe { (gtk.g_main_context_iteration)(context.ptr.as_ptr(), 1) };
    }
    update_available(state, &sink, false);
    sink.running.set(false);
    drop(icon);
    drop(menu);
    drop(context);
}

/// Linux GTK tray with native XApp and XEmbed fallback. The app event
/// loop may be completely idle/unmapped; menu activation still comes through.
pub(crate) struct LinuxTray {
    state: Arc<State>,
    gtk: &'static Gtk,
}
impl LinuxTray {
    pub(crate) fn new(on_event: impl Fn(TrayEvent) + Send + 'static) -> Result<Self, String> {
        let lease = Lease::take().ok_or(UNAVAILABLE)?;
        let gtk = Gtk::get().ok_or(UNAVAILABLE)?;
        let state = Arc::new(State::default());
        let thread_state = Arc::clone(&state);
        let (ready, receive) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("skyfade-tray".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let _lease = lease;
                run(gtk, &thread_state, Box::new(on_event), ready);
            })
            .map_err(|_| UNAVAILABLE)?;
        // Never block the GUI waiting for a slow or absent panel. The explicit
        // available() getter remains false until the worker has a real host.
        match receive.recv_timeout(std::time::Duration::from_millis(120)) {
            Ok(Err(reason)) => Err(reason),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(UNAVAILABLE.into()),
            Ok(Ok(())) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(Self { state, gtk }),
        }
    }

    /// The dedicated GTK worker receives events without an eframe repaint.
    pub(crate) fn pump(&mut self) {}

    pub(crate) fn available(&self) -> bool {
        self.state.available.load(Ordering::Acquire)
    }
}
impl Drop for LinuxTray {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        // SAFETY: these two GLib functions explicitly allow calling from
        // another thread. Never join a possibly stalled GTK initialization.
        unsafe { (self.gtk.g_main_context_wakeup)((self.gtk.g_main_context_default)()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_local_bus_is_accepted() {
        assert!(unix_bus(b"unix:path=/run/user/1000/bus"));
        assert!(unix_bus(b"unix:abstract=/tmp/dbus-abc,guid=42"));
        assert!(!unix_bus(b""));
        assert!(!unix_bus(b"tcp:host=localhost,port=42"));
        assert!(!unix_bus(b"unix:abstract="));
        assert!(!unix_bus(b"unix:path=/tmp/dbus;tcp:host=other"));
        assert!(!unix_bus(b"unix:path=/tmp/dbus\0suffix"));
    }

    #[test]
    fn only_one_main_thread_tray_can_be_active() {
        let slot = Lease::take().unwrap();
        assert!(Lease::take().is_none());
        drop(slot);
        assert!(Lease::take().is_some());
    }
}
