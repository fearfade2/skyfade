use super::Point;
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, xtest::ConnectionExt as _},
    rust_connection::RustConnection,
};
const BAD: &str = "Сеанс X11 недоступен. Проверьте XTest и используйте локальный экран X11.";
fn bad(_: impl std::fmt::Display) -> String {
    BAD.into()
}
pub(super) struct Desktop {
    conn: RustConnection,
    root: u32,
    panel: u32,
    keys: [u8; 2],
}
impl Desktop {
    pub fn open(handle: u64) -> Result<Self> {
        let display = crate::linux::session_display()?;
        crate::linux::unprivileged_uid(&std::fs::read_to_string("/proc/self/status").map_err(bad)?)
            .ok_or(BAD)?;
        let (conn, index) = x11rb::connect(Some(&display)).map_err(bad)?;
        let setup = conn.setup();
        let screen = &setup.roots[index];
        let root = screen.root;
        if screen.root_depth != 24
            || setup.image_byte_order != ImageOrder::LSB_FIRST
            || !setup
                .pixmap_formats
                .iter()
                .any(|f| f.depth == 24 && f.bits_per_pixel == 32)
            || !screen
                .allowed_depths
                .iter()
                .flat_map(|d| &d.visuals)
                .any(|v| {
                    v.visual_id == screen.root_visual
                        && v.red_mask == 0xff0000
                        && v.green_mask == 0xff00
                        && v.blue_mask == 255
                })
        {
            return Err(BAD.into());
        }
        conn.xtest_get_version(2, 2)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        let start = setup.min_keycode;
        let map = conn
            .get_keyboard_mapping(start, setup.max_keycode - start + 1)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        let code = |sym| {
            map.keysyms
                .chunks(map.keysyms_per_keycode as usize)
                .position(|k| k[0] == sym)
                .map(|i| i as u8 + start)
                .ok_or(BAD)
        };
        let keys = [code(0xffc5)?, code(0xffc6)?];
        // Claim only F8/F9 on the private connection while a task is active.
        // Lock and NumLock do not change the meaning of either shortcut.
        for key in keys {
            for modifiers in [0u16, 2, 16, 18] {
                conn.grab_key(
                    false,
                    root,
                    ModMask::from(modifiers),
                    key,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map_err(bad)?
                .check()
                .map_err(|_| {
                    "Не удалось назначить F8 и F9. Проверьте сочетания клавиш в системе."
                })?;
            }
        }
        Ok(Self {
            conn,
            root,
            panel: handle as u32,
            keys,
        })
    }
    pub fn hotkeys(&self) -> Result<[bool; 2]> {
        let keys = self
            .conn
            .query_keymap()
            .map_err(bad)?
            .reply()
            .map_err(bad)?
            .keys;
        let mut state = self
            .keys
            .map(|k| keys[k as usize / 8] & (1 << (k % 8)) != 0);
        // Even a very short stop keypress must not be lost between polls.
        while let Some(ev) = self.conn.poll_for_event().map_err(bad)? {
            if let x11rb::protocol::Event::KeyPress(e) = ev {
                if e.detail == self.keys[1] {
                    state[1] = true
                }
                if e.detail == self.keys[0] {
                    state[0] = true
                }
            }
        }
        Ok(state)
    }
    pub fn focus(&self) -> Result<u64> {
        let win = self
            .conn
            .get_input_focus()
            .map_err(bad)?
            .reply()
            .map_err(bad)?
            .focus;
        if win <= 1 || win == self.panel || win == self.root {
            return Err("Переключитесь в нужное окно с помощью Alt+Tab.".into());
        }
        Ok(win as u64)
    }
    fn dock_geometry(&self, scale: f32) -> Result<DockGeometry> {
        let root = self
            .conn
            .get_geometry(self.root)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        let attrs = self
            .conn
            .get_window_attributes(self.panel)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        if attrs.map_state != MapState::VIEWABLE {
            return Err(STOP.into());
        }
        let p = self
            .conn
            .get_geometry(self.panel)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        let pos = self
            .conn
            .translate_coordinates(self.panel, self.root, 0, 0)
            .map_err(bad)?
            .reply()
            .map_err(bad)?;
        if !pos.same_screen || p.root != self.root {
            return Err(STALE.into());
        }
        let (x, y) = (pos.dst_x as i32, pos.dst_y as i32);
        let bounds = (x, y, x + p.width as i32, y + p.height as i32);
        DockGeometry::checked(root.width.into(), root.height.into(), bounds, scale)
    }
    pub fn shot(&self, observe_only: bool, scale: f32) -> Result<Shot> {
        let focus = if observe_only { 0 } else { self.focus()? };
        let geometry = self.dock_geometry(scale)?;
        let [width, height] = geometry.screen;
        let data = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                0,
                0,
                width as u16,
                height as u16,
                u32::MAX,
            )
            .map_err(bad)?
            .reply()
            .map_err(bad)?
            .data;
        if self.dock_geometry(scale)? != geometry || (!observe_only && self.focus()? != focus) {
            return Err(STALE.into());
        }
        Shot::from_bgra(geometry, data, focus)
    }
    fn event(&self, kind: u8, key: u8, (x, y): Point) -> Result<()> {
        self.conn
            .xtest_fake_input(kind, key, 0, self.root, x as i16, y as i16, 0)
            .map_err(bad)?
            .check()
            .map_err(bad)
    }
    fn key_input(&self, action: &Action, focus: u64, stop: &AtomicBool) -> Result<()> {
        // Fixed executable and argument vocabulary. Literal text is only sent on stdin.
        let mut cmd = Command::new("/usr/bin/xdotool");
        cmd.env_clear()
            .env("DISPLAY", crate::linux::session_display()?)
            .env("LANG", "C.UTF-8");
        for name in ["HOME", "XAUTHORITY"] {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        match action {
            Action::Key(k) if KEYS.contains(&k.as_str()) => {
                cmd.args([
                    "key",
                    "--delay",
                    "12",
                    &k.replace("Ctrl+", "ctrl+")
                        .replace("Alt+", "alt+")
                        .replace("Shift+", "shift+"),
                ]);
            }
            Action::Type(_) => {
                cmd.args(["type", "--delay", "4", "--file", "-"]);
            }
            _ => return Err(INVALID.into()),
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| "Для ввода в Linux установите xdotool.")?;
        let mut run = || -> Result<()> {
            if let Action::Type(text) = action {
                child
                    .stdin
                    .take()
                    .ok_or(BAD)?
                    .write_all(text.as_bytes())
                    .map_err(bad)?
            }
            let start = Instant::now();
            loop {
                if let Some(status) = child.try_wait().map_err(bad)? {
                    return if status.success() {
                        Ok(())
                    } else {
                        Err("Не удалось выполнить ввод через xdotool.".into())
                    };
                }
                if stop.load(Ordering::Acquire)
                    || self.hotkeys()?[1]
                    || start.elapsed() > Duration::from_secs(4)
                {
                    return Err(STOP.into());
                }
                if !matches!(action, Action::Key(_)) && self.focus()? != focus {
                    return Err(STALE.into());
                }
                thread::sleep(Duration::from_millis(12));
            }
        };
        let res = run();
        if res.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        res
    }
    pub fn perform(&self, action: &Action, focus: u64, stop: &AtomicBool) -> Result<()> {
        let state = u16::from(
            self.conn
                .query_pointer(self.root)
                .map_err(bad)?
                .reply()
                .map_err(bad)?
                .mask,
        );
        if state & !0x12 != 0 {
            return Err("Отпустите кнопки мыши и клавиши-модификаторы.".into());
        }
        if self.focus()? != focus || stop.load(Ordering::Acquire) || self.hotkeys()?[1] {
            return Err(STOP.into());
        }
        if let Some(p) = action.point() {
            self.event(MOTION_NOTIFY_EVENT, 0, p)?;
        }
        match action {
            Action::Move(_) => Ok(()),
            Action::Click(_, _) | Action::Scroll(..) => {
                let (button, n) = match action {
                    Action::Click(_, 2) => (1, 2),
                    Action::Click(_, 3) => (3, 1),
                    Action::Scroll(_, n) => (if *n > 0 { 5 } else { 4 }, n.abs()),
                    _ => (1, 1),
                };
                for i in 0..n {
                    if i > 0 {
                        thread::sleep(Duration::from_millis(55))
                    }
                    if stop.load(Ordering::Acquire) || self.hotkeys()?[1] {
                        return Err(STOP.into());
                    }
                    self.event(BUTTON_PRESS_EVENT, button, (0, 0))?;
                    self.event(BUTTON_RELEASE_EVENT, button, (0, 0))?;
                }
                Ok(())
            }
            Action::Drag(from, to) => {
                self.event(BUTTON_PRESS_EVENT, 1, (0, 0))?;
                let result = drag(*from, *to, stop, |p| {
                    if self.hotkeys()?[1] {
                        return Err(STOP.into());
                    }
                    self.event(MOTION_NOTIFY_EVENT, 0, p)
                });
                result.and(self.event(BUTTON_RELEASE_EVENT, 1, (0, 0)))
            }
            Action::Type(_) | Action::Key(_) => self.key_input(action, focus, stop),
            _ => Err(INVALID.into()),
        }
    }
}
