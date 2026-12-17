//! Primary monitor only. No desktop switching, elevation or background messages.
use super::*;
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
const ERR: &str = "Windows не разрешила захват или ввод. Остановите сеанс.";
pub(super) struct Desktop {
    panel: HWND,
}
fn down(k: u16) -> bool {
    // SAFETY: read the high bit for a single documented virtual key.
    unsafe { GetAsyncKeyState(i32::from(k)) < 0 }
}
fn send(events: &[INPUT]) -> Result<()> {
    // SAFETY: initialized INPUT records and matching item count.
    if unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    } == events.len() as u32
    {
        Ok(())
    } else {
        Err(ERR.into())
    }
}
fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn key(code: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn mov((x, y): Point) -> Result<()> {
    // SAFETY: coordinates come from the verified primary screen.
    if unsafe { SetCursorPos(x, y) } == 0 {
        Err(ERR.into())
    } else {
        Ok(())
    }
}
impl Desktop {
    pub fn open(handle: u64) -> Result<Self> {
        crate::windows::check_agent_desktop()?;
        Ok(Self {
            panel: handle as HWND,
        })
    }
    pub fn hotkeys(&self) -> Result<[bool; 2]> {
        Ok([down(VK_F8), down(VK_F9)])
    }
    pub fn focus(&self) -> Result<u64> {
        crate::windows::check_agent_desktop()?;
        // SAFETY: obtain a borrowed handle only.
        let w = unsafe { GetForegroundWindow() };
        if w.is_null() || w == self.panel {
            return Err("Выберите другое окно через Alt+Tab.".into());
        }
        let mut r = RECT::default();
        // Only accept foreground windows intersecting the captured primary display.
        unsafe {
            if GetWindowRect(w, &mut r) == 0
                || r.right <= 0
                || r.bottom <= 0
                || r.left >= GetSystemMetrics(SM_CXSCREEN)
                || r.top >= GetSystemMetrics(SM_CYSCREEN)
            {
                return Err(ERR.into());
            }
        }
        Ok(w as u64)
    }
    fn dock_geometry(&self, scale: f32) -> Result<DockGeometry> {
        crate::windows::check_agent_desktop()?;
        // SAFETY: read the visible controller and primary monitor bounds only.
        unsafe {
            let mut r = RECT::default();
            if IsIconic(self.panel) != 0
                || IsWindowVisible(self.panel) == 0
                || GetWindowRect(self.panel, &mut r) == 0
            {
                return Err(ERR.into());
            }
            let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            if w <= 0 || h <= 0 {
                return Err(ERR.into());
            }
            DockGeometry::checked(
                w as u32,
                h as u32,
                (r.left, r.top, r.right, r.bottom),
                scale,
            )
        }
    }
    pub fn shot(&self, observe_only: bool, scale: f32) -> Result<Shot> {
        let focus = if observe_only { 0 } else { self.focus()? };
        let geometry = self.dock_geometry(scale)?;
        let [w, h] = geometry.screen.map(|n| n as i32);
        // SAFETY: use an owned compatible DC/bitmap, restore the old object
        // before reading the bounded top-down bitmap, and release all handles.
        unsafe {
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            let dc = GetDC(null_mut());
            if dc.is_null() {
                return Err(ERR.into());
            }
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, w, h);
            let mut count = 0;
            if !mem.is_null() && !bitmap.is_null() {
                let old = SelectObject(mem, bitmap);
                if !old.is_null() {
                    let ok = BitBlt(mem, 0, 0, w, h, dc, 0, 0, SRCCOPY | CAPTUREBLT);
                    SelectObject(mem, old);
                    if ok != 0 {
                        let mut info = BITMAPINFO::default();
                        info.bmiHeader = BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w,
                            biHeight: -h,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB,
                            ..Default::default()
                        };
                        count = GetDIBits(
                            mem,
                            bitmap,
                            0,
                            h as u32,
                            rgba.as_mut_ptr().cast(),
                            &mut info,
                            DIB_RGB_COLORS,
                        );
                    }
                }
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            if !mem.is_null() {
                DeleteDC(mem);
            }
            ReleaseDC(null_mut(), dc);
            if count != h
                || self.dock_geometry(scale)? != geometry
                || (!observe_only && self.focus()? != focus)
            {
                return Err(ERR.into());
            }
            Shot::from_bgra(geometry, rgba, focus)
        }
    }
    pub fn perform(&self, action: &Action, focus: u64, stop: &AtomicBool) -> Result<()> {
        if self.focus()? != focus
            || stop.load(Ordering::Acquire)
            || [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
                VK_MBUTTON, VK_F9,
            ]
            .into_iter()
            .any(down)
        {
            return Err(STOP.into());
        }
        if let Some(p) = action.point() {
            mov(p)?;
        }
        match action {
            Action::Move(_) => Ok(()),
            Action::Click(_, b) => {
                let (press, release) = if *b == 3 {
                    (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
                } else {
                    (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
                };
                let clicks = [mouse(press, 0), mouse(release, 0)];
                if *b == 2 {
                    send(&clicks.repeat(2))
                } else {
                    send(&clicks)
                }
            }
            Action::Scroll(_, n) => send(&[mouse(MOUSEEVENTF_WHEEL, -120 * n)]),
            Action::Drag(from, to) => {
                send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0)])?;
                let result = drag(*from, *to, stop, |p| {
                    if down(VK_F9) {
                        Err(STOP.into())
                    } else {
                        mov(p)
                    }
                });
                result.and(send(&[mouse(MOUSEEVENTF_LEFTUP, 0)]))
            }
            Action::Type(text) => {
                let mut events = Vec::new();
                for unit in text.encode_utf16() {
                    events.push(key(0, unit, KEYEVENTF_UNICODE));
                    events.push(key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
                send(&events)
            }
            Action::Key(k) => {
                let mut events = Vec::new();
                for name in k.split('+') {
                    let code = match name {
                        "Tab" => VK_TAB,
                        "Shift" => VK_SHIFT,
                        "Enter" => VK_RETURN,
                        "Escape" => VK_ESCAPE,
                        "Up" => VK_UP,
                        "Down" => VK_DOWN,
                        "Left" => VK_LEFT,
                        "Right" => VK_RIGHT,
                        "Home" => VK_HOME,
                        "End" => VK_END,
                        "BackSpace" => VK_BACK,
                        "Page_Up" => VK_PRIOR,
                        "Page_Down" => VK_NEXT,
                        "Ctrl" => VK_CONTROL,
                        "Alt" => VK_MENU,
                        "a" => VK_A,
                        "f" => VK_F,
                        "z" => VK_Z,
                        _ => return Err(INVALID.into()),
                    };
                    events.push(key(code, 0, 0));
                }
                for i in (0..events.len()).rev() {
                    let mut e = events[i];
                    // SAFETY: the events above were constructed as INPUT_KEYBOARD.
                    unsafe {
                        e.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP;
                    }
                    events.push(e);
                }
                send(&events)
            }
            _ => Err(INVALID.into()),
        }
    }
}
