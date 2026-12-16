//! GTK 3 native test target. No background service, files, shell, or sockets
//! other than normal GTK display and accessibility connections. This tiny binary
//! can also be built with standalone rustc for isolated backend verification.
use std::ffi::{c_char, c_int, c_ulong, c_void, CStr, CString};
use std::io::Write;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

type Widget = *mut c_void;
type SignalCallback = unsafe extern "C" fn(Widget, *mut c_void);

// Use the runtime SONAME so GTK development headers aren't required to build.
#[link(name = "libgtk-3.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn gtk_init_check(argc: *mut c_int, argv: *mut *mut *mut c_char) -> c_int;
    fn gtk_main();
    fn gtk_main_quit();
    fn gtk_window_new(kind: c_int) -> Widget;
    fn gtk_window_set_title(win: Widget, title: *const c_char);
    fn gtk_window_set_default_size(win: Widget, width: c_int, height: c_int);
    fn gtk_widget_set_name(widget: Widget, name: *const c_char);
    fn gtk_widget_get_screen(widget: Widget) -> Widget;
    fn gtk_css_provider_new() -> Widget;
    fn gtk_css_provider_load_from_data(
        provider: Widget,
        css: *const c_char,
        size: isize,
        error: *mut *mut c_void,
    ) -> c_int;
    fn gtk_style_context_add_provider_for_screen(screen: Widget, provider: Widget, priority: u32);
    fn gtk_fixed_new() -> Widget;
    fn gtk_fixed_put(layout: Widget, child: Widget, x: c_int, y: c_int);
    fn gtk_container_add(parent: Widget, child: Widget);
    fn gtk_widget_set_size_request(widget: Widget, width: c_int, height: c_int);
    fn gtk_widget_show_all(widget: Widget);
    fn gtk_widget_grab_focus(widget: Widget);
    fn gtk_entry_new() -> Widget;
    fn gtk_entry_set_placeholder_text(entry: Widget, placeholder: *const c_char);
    fn gtk_entry_set_max_length(entry: Widget, max_length: c_int);
    fn gtk_entry_get_text_length(entry: Widget) -> u16;
    fn gtk_editable_set_editable(editable: Widget, is_editable: c_int);
    fn gtk_label_new(text: *const c_char) -> Widget;
    fn gtk_label_set_markup(label: Widget, text: *const c_char);
    fn gtk_label_set_xalign(label: Widget, xalign: f32);
    fn gtk_button_new_with_label(text: *const c_char) -> Widget;
    fn gtk_button_set_label(button: Widget, text: *const c_char);
}

#[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn g_object_unref(object: Widget);
    fn g_signal_connect_data(
        widget: Widget,
        signal: *const c_char,
        callback: SignalCallback,
        user_data: *mut c_void,
        destroy_data: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        flags: c_int,
    ) -> c_ulong;
}

static CLICKS: AtomicUsize = AtomicUsize::new(0);

unsafe fn style(window: Widget) {
    // GTK themes often dim the entire button's text when controller focus
    // moves away. Give this test window consistent contrast in both states.
    // A changed button caption is still detectable by the real click guard.
    let css = cr"
        #okno-fixture, #okno-fixture:backdrop { background: #192631; }
        #okno-fixture label { color: #e5eef4; text-shadow: none; }
        #okno-fixture entry {
            background: #10191f; border: 1px solid #53697c;
            border-radius: 8px; color: #edf4f8; padding: 0 12px;
            box-shadow: none; caret-color: #9af2cf;
        }
        #okno-fixture entry:focus { border-color: #9af2cf; }
        #okno-fixture entry placeholder { color: #aabecb; }
        #okno-fixture button, #okno-fixture button:backdrop {
            background: #9af2cf; border: 1px solid #9af2cf;
            border-radius: 9px; box-shadow: none; transition: none;
        }
        #okno-fixture button label, #okno-fixture button:backdrop label {
            color: #0c2722; text-shadow: none; font-weight: bold; font-size: 16px;
        }
        #okno-fixture button:active { background: #83dcb9; }
    ";
    // SAFETY: the screen is borrowed from the live top-level widget. GTK
    // retains the provider if registered; our initial reference is released.
    unsafe {
        gtk_widget_set_name(window, c"okno-fixture".as_ptr());
        let provider = gtk_css_provider_new();
        if gtk_css_provider_load_from_data(provider, css.as_ptr(), -1, null_mut()) != 0 {
            gtk_style_context_add_provider_for_screen(gtk_widget_get_screen(window), provider, 600);
        }
        g_object_unref(provider);
    }
}

unsafe extern "C" fn clicked(button: Widget, _: *mut c_void) {
    let count = CLICKS.fetch_add(1, Ordering::Relaxed) + 1;
    if let Ok(text) = CString::new(format!("Нажатий: {count}")) {
        // SAFETY: this callback is bound only to the live GtkButton. GTK
        // copies the transient UTF-8 string before returning.
        unsafe { gtk_button_set_label(button, text.as_ptr()) };
    }
    let _ = writeln!(std::io::stdout().lock(), "CLICK {count}");
}

unsafe extern "C" fn changed(entry: Widget, _: *mut c_void) {
    // SAFETY: this callback is bound only to the live GtkEntry.
    let count = unsafe { gtk_entry_get_text_length(entry) };
    let _ = writeln!(std::io::stdout().lock(), "TEXT {count}");
}

unsafe extern "C" fn destroyed(_: Widget, _: *mut c_void) {
    // SAFETY: destroy is connected only to the top-level GTK main window.
    unsafe { gtk_main_quit() };
}

unsafe fn connect(widget: Widget, event: &CStr, callback: SignalCallback) {
    // SAFETY: each connected signal below has no payload beyond the object
    // and unused data. All GTK calls and callbacks run on the same thread.
    unsafe {
        g_signal_connect_data(widget, event.as_ptr(), callback, null_mut(), None, 0);
    }
}

unsafe fn label(layout: Widget, markup: &CStr, y: i32) {
    // SAFETY: caller provides a GtkFixed. All markup strings are constants;
    // they are never derived from a command, editor text, or the environment.
    unsafe {
        let label = gtk_label_new(null());
        gtk_label_set_markup(label, markup.as_ptr());
        gtk_label_set_xalign(label, 0.);
        gtk_widget_set_size_request(label, 400, 22);
        gtk_fixed_put(layout, label, 32, y);
    }
}

pub fn run() -> Result<(), String> {
    let second = std::env::args_os().skip(1).any(|s| s == "--second");
    let read_only = std::env::args_os().skip(1).any(|s| s == "--read-only");
    // SAFETY: initializes GTK on the main thread. All raw objects are GTK
    // children of the top-level window and are not accessed after destroy.
    unsafe {
        if gtk_init_check(null_mut(), null_mut()) == 0 {
            return Err("Не удалось открыть дисплей GTK. Запусти в графическом сеансе.".into());
        }
        let window = gtk_window_new(0);
        style(window);
        let title = if second {
            c"Okno Fixture 2"
        } else {
            c"Okno Fixture"
        };
        gtk_window_set_title(window, title.as_ptr());
        gtk_window_set_default_size(window, 480, 300);
        let layout = gtk_fixed_new();
        gtk_container_add(window, layout);
        label(
            layout,
            if second {
                c"<span size='large' weight='bold'>Второе окно</span>"
            } else {
                c"<span size='large' weight='bold'>Проверка управления</span>"
            },
            22,
        );
        label(
            layout,
            c"Только для теста. Введённый текст не сохраняется.",
            57,
        );
        let entry = gtk_entry_new();
        if read_only {
            gtk_editable_set_editable(entry, 0);
            gtk_entry_set_placeholder_text(entry, c"Только чтение".as_ptr());
        } else {
            gtk_entry_set_placeholder_text(entry, c"Место для тестовой фразы".as_ptr());
        }
        gtk_entry_set_max_length(entry, 500);
        gtk_widget_set_size_request(entry, 416, 48);
        gtk_fixed_put(layout, entry, 32, 108);
        let button = gtk_button_new_with_label(c"Нажми меня".as_ptr());
        gtk_widget_set_size_request(button, 416, 54);
        gtk_fixed_put(layout, button, 32, 191);
        label(
            layout,
            c"<small>Закрой окно, чтобы очистить всё.</small>",
            260,
        );
        connect(entry, c"changed", changed);
        connect(button, c"clicked", clicked);
        connect(window, c"destroy", destroyed);
        gtk_widget_show_all(window);
        gtk_widget_grab_focus(entry);
        let _ = writeln!(std::io::stdout().lock(), "READY");
        gtk_main();
    }
    Ok(())
}
