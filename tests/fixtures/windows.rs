//! Native, inert test target for the Win32 adapter. No network or files.
//! The edit field and button mirror the GTK fixture's client coordinates.
use std::{
    io::{self, Write},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("OknoFixtureV1");
const INPUT: usize = 401;
const BUTTON: usize = 402;
const HEADER: usize = 403;
const HELP: usize = 404;
const COUNT: usize = 405;
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
static CLICKS: AtomicU32 = AtomicU32::new(0);

fn report(args: std::fmt::Arguments<'_>) {
    // When launched from Explorer no console is required. Never panic on a
    // closed test pipe, particularly inside the native window callback.
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{args}");
    let _ = out.flush();
}

// AdjustWindowRectEx uses the default monitor. At 125–200% scaling or
// after crossing monitors, recompute chrome for the actual window DPI.
// The client target remains a deterministic 480 × 300 physical pixels.
unsafe fn exact_client(hwnd: HWND) -> bool {
    let mut bounds = RECT::default();
    // SAFETY: this is our own top-level fixture window. Never activate it
    // or change its position relative to other windows while adjusting size.
    unsafe {
        if GetClientRect(hwnd, &mut bounds) == 0 {
            return false;
        }
        if bounds.right == 480 && bounds.bottom == 300 {
            return true;
        }
        let dpi = GetDpiForWindow(hwnd);
        bounds.right = 480;
        bounds.bottom = 300;
        dpi != 0
            && AdjustWindowRectExForDpi(&mut bounds, STYLE, 0, WS_EX_LAYERED, dpi) != 0
            && SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOZORDER | SWP_NOMOVE | SWP_NOACTIVATE,
            ) != 0
            && GetClientRect(hwnd, &mut bounds) != 0
            && bounds.right == 480
            && bounds.bottom == 300
    }
}

unsafe fn print_client(hwnd: HWND, dc: HDC) {
    // SAFETY: the target window is ours. Paint into the PrintWindow caller's
    // drawing context, using only our own client and child controls.
    unsafe {
        let mut client = RECT::default();
        if dc.is_null() || GetClientRect(hwnd, &mut client) == 0 {
            return;
        }
        FillRect(dc, &client, GetSysColorBrush(COLOR_BTNFACE));
        for id in [HEADER, HELP, INPUT, BUTTON, COUNT] {
            let child = GetDlgItem(hwnd, id as i32);
            let mut bounds = RECT::default();
            if child.is_null() || GetWindowRect(child, &mut bounds) == 0 {
                continue;
            }
            let mut point = POINT {
                x: bounds.left,
                y: bounds.top,
            };
            if ScreenToClient(hwnd, &mut point) == 0 {
                continue;
            }
            let saved = SaveDC(dc);
            if saved == 0 {
                continue;
            }
            SetViewportOrgEx(dc, point.x, point.y, null_mut());
            IntersectClipRect(
                dc,
                0,
                0,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
            );
            SendMessageW(
                child,
                WM_PRINT,
                dc as WPARAM,
                (PRF_CLIENT | PRF_NONCLIENT | PRF_ERASEBKGND) as LPARAM,
            );
            RestoreDC(dc, saved);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: synchronous Win32 callbacks run on our UI thread. Only recognize
    // notifications from controls created under this window with the exact ID.
    unsafe {
        match msg {
            WM_DPICHANGED => {
                let _ = exact_client(hwnd);
                0
            }
            WM_SETFOCUS => {
                let edit = GetDlgItem(hwnd, INPUT as i32);
                if !edit.is_null() {
                    SetFocus(edit);
                }
                0
            }
            WM_COMMAND => {
                let id = w & 0xffff;
                let code = ((w >> 16) & 0xffff) as u32;
                let child = l as HWND;
                if !child.is_null() && GetDlgItem(hwnd, id as i32) == child {
                    match (id, code) {
                        (BUTTON, BN_CLICKED) => {
                            let n = CLICKS.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                            let label: Vec<_> =
                                format!("Нажатий: {n}").encode_utf16().chain([0]).collect();
                            SetWindowTextW(GetDlgItem(hwnd, COUNT as i32), label.as_ptr());
                            report(format_args!("CLICK {n}"));
                        }
                        (INPUT, EN_CHANGE) => {
                            let n = GetWindowTextLengthW(child);
                            report(format_args!("TEXT {n}"));
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_PRINTCLIENT => {
                print_client(hwnd, w as HDC);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

struct Fonts {
    normal: HFONT,
    heading: HFONT,
}
impl Drop for Fonts {
    fn drop(&mut self) {
        // SAFETY: our controls are destroyed before their fonts.
        unsafe {
            if !self.normal.is_null() {
                DeleteObject(self.normal);
            }
            if !self.heading.is_null() {
                DeleteObject(self.heading);
            }
        }
    }
}

unsafe fn controls(parent: HWND, instance: HINSTANCE, fonts: &Fonts) -> Result<(), String> {
    // Size and position are client pixels under per-monitor DPI awareness.
    // These are static UTF-16 strings; control IDs double as child HMENUs.
    let labels = [
        (
            HEADER,
            w!("STATIC"),
            w!("Тестовое окно"),
            (40, 26, 400, 36),
            0,
        ),
        (
            HELP,
            w!("STATIC"),
            w!("Текст остаётся здесь и не сохраняется."),
            (40, 70, 400, 26),
            0,
        ),
        (
            INPUT,
            w!("EDIT"),
            w!(""),
            (40, 114, 400, 36),
            ES_AUTOHSCROLL as u32 | WS_TABSTOP,
        ),
        (
            BUTTON,
            w!("BUTTON"),
            w!("Нажми меня"),
            (120, 194, 240, 48),
            BS_PUSHBUTTON as u32 | WS_TABSTOP,
        ),
        (
            COUNT,
            w!("STATIC"),
            w!("Нажатий: 0"),
            (160, 254, 200, 28),
            0,
        ),
    ];
    // SAFETY: parent, instance and fonts remain valid until teardown.
    unsafe {
        for (id, class, title, (x, y, width, height), extra) in labels {
            let border = if id == INPUT { WS_EX_CLIENTEDGE } else { 0 };
            let child = CreateWindowExW(
                border,
                class,
                title,
                WS_CHILD | WS_VISIBLE | extra,
                x,
                y,
                width,
                height,
                parent,
                id as HMENU,
                instance,
                null(),
            );
            if child.is_null() {
                return Err("Не удалось создать тестовое поле.".into());
            }
            let font = if id == HEADER {
                fonts.heading
            } else {
                fonts.normal
            };
            if !font.is_null() {
                SendMessageW(child, WM_SETFONT, font as WPARAM, 1);
            }
        }
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let second = std::env::args_os().nth(1).is_some_and(|s| s == "--second");
    // SAFETY: all window handles belong to this short-lived fixture process.
    // Register the callback once and retain the font resources for the event loop.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            ..Default::default()
        };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 480,
            bottom: 300,
        };
        // Layered at full opacity so GetWindowDisplayAffinity can be queried
        // normally, without changing the OS capture policy.
        if instance.is_null()
            || RegisterClassW(&class) == 0
            || AdjustWindowRectEx(&mut rect, STYLE, 0, WS_EX_LAYERED) == 0
        {
            return Err("Не удалось зарегистрировать тестовое окно.".into());
        }
        let title = if second {
            w!("Okno Fixture 2")
        } else {
            w!("Okno Fixture")
        };
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED,
            CLASS,
            title,
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err("Не удалось создать тестовое окно.".into());
        }
        let font = |height, weight| {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                w!("Segoe UI"),
            )
        };
        let fonts = Fonts {
            normal: font(-18, 400),
            heading: font(-26, 600),
        };
        if !exact_client(hwnd)
            || SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0
            || controls(hwnd, instance, &fonts).is_err()
        {
            DestroyWindow(hwnd);
            return Err("Не удалось настроить тестовое окно.".into());
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
        report(format_args!("READY"));
        let mut event = MSG::default();
        loop {
            match GetMessageW(&mut event, null_mut(), 0, 0) {
                -1 => {
                    DestroyWindow(hwnd);
                    return Err("Не удалось прочитать событие окна.".into());
                }
                0 => break,
                _ => {
                    TranslateMessage(&event);
                    DispatchMessageW(&event);
                }
            }
        }
    }
    Ok(())
}
