//! Linux adapter for a *single* selected, visible local text-editor window.
//!
//! XRes checks the client PID independently of the untrusted _NET_WM_PID.
//! Capture names only that window's XComposite pixmap, never the root pixmap.
//! Actions address a verified AT-SPI control, not the global pointer/keyboard.
//! No fallback to XWayland, XTest, shell commands or clipboard synthesis.
use crate::types::{Action, Frame, Target};
#[cfg(feature = "gui")]
#[path = "linux_live.rs"]
mod live;
#[cfg(feature = "gui")]
pub(crate) use live::capture_live;
#[cfg(feature = "gui")]
#[path = "linux_control.rs"]
mod control;
#[cfg(feature = "gui")]
pub(crate) use control::{control_available, control_open};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, GetPropertyReply,
    ImageFormat, ImageOrder, MapState, VisualClass, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

type Fallible<T> = Result<T, String>;
const CHANGED: &str = "Окно изменилось или закрыто. Выберите его заново и обновите снимок.";
const UNTRUSTED: &str = "Не удалось подтвердить, что это окно поддерживаемого редактора.";
const NOT_FOCUSED: &str = "Действие отменено: выбранный редактор не в фокусе.";
const WAYLAND: &str =
    "Wayland: управление окнами пока недоступно. Запустите демо или войдите в сеанс X11.";
const NO_DESKTOP: &str = "Нужен локальный сеанс X11. Доступно демо без захвата и ввода.";
const XRES: &str = "X11 не поддерживает проверку владельца (нужен XRes 1.2).";
const COMPOSITE: &str = "Не удалось получить отдельный снимок окна через XComposite.";
const FORMAT: &str = "Формат пикселей этого окна пока не поддерживается.";

fn x_error(_: impl std::fmt::Display) -> String {
    CHANGED.to_owned()
}

fn allow_display(display: &str, session: &str, wayland: bool) -> Fallible<()> {
    if wayland || session.eq_ignore_ascii_case("wayland") {
        return Err(WAYLAND.into());
    }
    let rest = display.strip_prefix(':').ok_or(NO_DESKTOP)?;
    let mut fields = rest.split('.');
    let digits = |v: &str| !v.is_empty() && v.len() <= 5 && v.bytes().all(|b| b.is_ascii_digit());
    if !digits(fields.next().unwrap_or(""))
        || fields.next().is_some_and(|s| !digits(s))
        || fields.next().is_some()
    {
        return Err(NO_DESKTOP.into());
    }
    Ok(())
}

pub(crate) fn session_display() -> Fallible<String> {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    allow_display(
        &display,
        &std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
        ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())),
    )?;
    Ok(display)
}

// The comm field in /proc/PID/stat can contain spaces, ')' and even newlines.
fn birth_time(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse::<u64>()
        .ok()
        .filter(|&n| n != 0)
}

pub(crate) fn unprivileged_uid(status: &str) -> Option<u32> {
    let get = |key| status.lines().find_map(|s| s.strip_prefix(key));
    let mut ids = get("Uid:")?.split_ascii_whitespace();
    let uid = ids.next()?.parse::<u32>().ok()?;
    if uid == 0 || ids.clone().count() != 3 || ids.any(|s| s.parse::<u32>() != Ok(uid)) {
        return None;
    }
    (u64::from_str_radix(get("CapEff:")?.trim(), 16).ok()? == 0).then_some(uid)
}

fn trusted_image(path: &Path, own_dir: &Path, file_uid: u32, mode: u32, user: u32) -> bool {
    if mode & 0o6022 != 0 {
        return false;
    }
    // A distribution fixture is *only* trusted adjacent to this installation.
    if path == own_dir.join("okno-fixture") {
        return file_uid == user || file_uid == 0;
    }
    if file_uid != 0 || path.parent() != Some(Path::new("/usr/bin")) {
        return false;
    }
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("xed" | "kwrite")
    )
}

fn process_generation(pid: u32) -> Option<u64> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let our_uid = unprivileged_uid(&fs::read_to_string("/proc/self/status").ok()?)?;
    let base = format!("/proc/{pid}");
    if unprivileged_uid(&fs::read_to_string(format!("{base}/status")).ok()?)? != our_uid {
        return None;
    }
    let birth = || birth_time(&fs::read_to_string(format!("{base}/stat")).ok()?);
    let first = birth()?;
    let exe = format!("{base}/exe");
    let path = fs::read_link(&exe).ok()?;
    let owner = std::env::current_exe().ok()?;
    let dir = owner.parent()?;
    #[cfg(test)]
    let dir = if dir.file_name()? == "deps" {
        dir.parent()?
    } else {
        dir
    };
    let meta = fs::metadata(&exe).ok()?;
    if !trusted_image(&path, dir, meta.uid(), meta.mode(), our_uid) {
        return None;
    }
    let disk = fs::metadata(path).ok()?;
    if !disk.is_file() || meta.dev() != disk.dev() || meta.ino() != disk.ino() {
        return None;
    }
    if birth()? != first {
        return None;
    }
    // An exec may leave the PID and /proc start tick unchanged.
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut stamp = DefaultHasher::new();
    (first, meta.dev(), meta.ino()).hash(&mut stamp);
    Some(stamp.finish().max(1))
}

fn window_id(id: u64) -> Fallible<Window> {
    u32::try_from(id)
        .ok()
        .filter(|w| *w > 1)
        .ok_or_else(|| UNTRUSTED.into())
}

fn valid_size(w: u32, h: u32) -> bool {
    let range = 1..=i16::MAX as u32;
    range.contains(&w)
        && range.contains(&h)
        && u64::from(w) * u64::from(h) <= Frame::MAX_PIXELS as u64
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Origin(i32, i32);

const LOCAL_BUS: &str = "Для ввода нужен локальный сеанс специальных возможностей (AT-SPI).";

fn local_address(address: &[u8]) -> bool {
    let address = address.strip_suffix(&[0]).unwrap_or(address);
    let valid_path = address.starts_with(b"unix:path=/");
    let valid_abstract = address
        .strip_prefix(b"unix:abstract=")
        .is_some_and(|s| !s.is_empty());
    (valid_path || valid_abstract) && !address.iter().any(|b| *b == b';' || b.is_ascii_control())
}

struct X {
    c: RustConnection,
    screen: usize,
    root: Window,
}

impl X {
    fn connect() -> Fallible<Self> {
        let display = session_display()?;
        let (c, screen) = x11rb::connect(Some(&display)).map_err(|_| NO_DESKTOP)?;
        if c.query_extension(b"XWAYLAND")
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .present
        {
            return Err(WAYLAND.into());
        }
        let root = c.setup().roots.get(screen).ok_or(NO_DESKTOP)?.root;
        let v = c
            .res_query_version(1, 2)
            .map_err(|_| XRES)?
            .reply()
            .map_err(|_| XRES)?;
        if (v.server_major, v.server_minor) < (1, 2) {
            return Err(XRES.into());
        }
        Ok(Self { c, screen, root })
    }

    fn atom(&self, name: &[u8]) -> Fallible<Atom> {
        self.c
            .intern_atom(true, name)
            .map_err(x_error)?
            .reply()
            .map(|r| r.atom)
            .map_err(x_error)
    }

    fn property(
        &self,
        window: Window,
        name: &[u8],
        ty: AtomEnum,
    ) -> Fallible<Option<GetPropertyReply>> {
        let atom = self.atom(name)?;
        if atom == 0 {
            return Ok(None);
        }
        let p = self
            .c
            .get_property(false, window, atom, ty, 0, 1024)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        if p.type_ == 0 {
            return Ok(None);
        }
        if p.bytes_after != 0 || (ty != AtomEnum::ANY && p.type_ != u32::from(ty)) {
            return Err(UNTRUSTED.into());
        }
        Ok(Some(p))
    }

    fn words(&self, window: Window, name: &[u8], ty: AtomEnum) -> Fallible<Option<Vec<u32>>> {
        self.property(window, name, ty)?
            .map(|p| {
                p.value32()
                    .map(|xs| xs.collect())
                    .ok_or_else(|| UNTRUSTED.into())
            })
            .transpose()
    }

    fn clients(&self) -> Fallible<Vec<Window>> {
        for name in [b"_NET_CLIENT_LIST_STACKING".as_slice(), b"_NET_CLIENT_LIST"] {
            if let Some(mut ids) = self.words(self.root, name, AtomEnum::WINDOW)? {
                ids.reverse();
                return Ok(ids);
            }
        }
        // Unmanaged displays (including isolated test servers) have no EWMH.
        let mut ids = self
            .c
            .query_tree(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .children;
        ids.reverse();
        ids.truncate(1024);
        Ok(ids)
    }

    fn pid(&self, w: Window) -> Fallible<u32> {
        let request = ClientIdSpec {
            client: w,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let r = self
            .c
            .res_query_client_ids(&[request])
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        let [v] = r.ids.as_slice() else {
            return Err(UNTRUSTED.into());
        };
        let [pid] = v.value.as_slice() else {
            return Err(UNTRUSTED.into());
        };
        if v.spec.mask != ClientIdMask::LOCAL_CLIENT_PID || *pid == 0 {
            return Err(UNTRUSTED.into());
        }
        Ok(*pid)
    }

    fn title(&self, w: Window) -> Fallible<String> {
        for name in [b"_NET_WM_NAME".as_slice(), b"WM_NAME"] {
            if let Some(p) = self.property(w, name, AtomEnum::ANY)? {
                if p.format != 8 {
                    return Err(UNTRUSTED.into());
                }
                return String::from_utf8(p.value).map_err(|_| UNTRUSTED.into());
            }
        }
        Err(UNTRUSTED.into())
    }

    fn target(&self, w: Window) -> Fallible<Target> {
        if w <= 1 || w == self.root {
            return Err(UNTRUSTED.into());
        }
        let a = self
            .c
            .get_window_attributes(w)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        if a.map_state != MapState::VIEWABLE
            || a.override_redirect
            || a.class != WindowClass::INPUT_OUTPUT
        {
            return Err(UNTRUSTED.into());
        }
        let advertised = self
            .words(w, b"_NET_WM_PID", AtomEnum::CARDINAL)?
            .ok_or(UNTRUSTED)?;
        let pid = self.pid(w)?;
        if advertised != [pid] {
            return Err(UNTRUSTED.into());
        }
        let generation = process_generation(pid).ok_or(UNTRUSTED)?;
        if self
            .property(w, b"WM_TRANSIENT_FOR", AtomEnum::ANY)?
            .is_some()
        {
            return Err(UNTRUSTED.into());
        }
        if let Some(kinds) = self.words(w, b"_NET_WM_WINDOW_TYPE", AtomEnum::ATOM)? {
            if kinds != [self.atom(b"_NET_WM_WINDOW_TYPE_NORMAL")?] {
                return Err(UNTRUSTED.into());
            }
        }
        if let Some(states) = self.words(w, b"_NET_WM_STATE", AtomEnum::ATOM)? {
            if states.contains(&self.atom(b"_NET_WM_STATE_HIDDEN")?)
                || states.contains(&self.atom(b"_NET_WM_STATE_MODAL")?)
            {
                return Err(UNTRUSTED.into());
            }
        }
        // Only a verified editor's own title is retrieved. Other windows'
        // text, accessibility trees and pixels never enter this adapter.
        let title = self.title(w)?;
        let g = self
            .c
            .get_geometry(w)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        let (width, height) = (u32::from(g.width), u32::from(g.height));
        if g.root != self.root || !valid_size(width, height) {
            return Err(UNTRUSTED.into());
        }
        let target = Target {
            id: w.into(),
            pid,
            generation,
            title,
            width,
            height,
        };
        crate::core::check_target(&target)?;
        Ok(target)
    }

    fn inspect(&self, id: u64) -> Fallible<Target> {
        let w = window_id(id)?;
        if !self.clients()?.contains(&w) {
            return Err(CHANGED.into());
        }
        self.target(w)
    }

    fn check(&self, target: &Target) -> Fallible<Window> {
        if self.inspect(target.id)? != *target {
            return Err(CHANGED.into());
        }
        let w = window_id(target.id)?;
        // A named window pixmap may include embedded child windows. Never
        // approve pixels or a control in an editor hosting a foreign client.
        let mut pending = vec![w];
        let mut remaining = 128usize;
        while let Some(parent) = pending.pop() {
            let children = self
                .c
                .query_tree(parent)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?
                .children;
            remaining = remaining.checked_sub(children.len()).ok_or(UNTRUSTED)?;
            for child in children {
                if self.pid(child)? != target.pid {
                    return Err(UNTRUSTED.into());
                }
                pending.push(child);
            }
        }
        Ok(w)
    }

    fn local_accessibility_bus(&self) -> Fallible<()> {
        // libatspi may use the environment, the X root's AT_SPI_BUS string
        // or the session bus. Reject remote transports and address chains.
        use std::os::unix::ffi::OsStrExt;
        let mut found = false;
        for key in ["AT_SPI_BUS_ADDRESS", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty()) {
                if !local_address(value.as_bytes()) {
                    return Err(LOCAL_BUS.into());
                }
                found = true;
            }
        }
        if let Some(p) = self.property(self.root, b"AT_SPI_BUS", AtomEnum::STRING)? {
            if p.format != 8 || !local_address(&p.value) {
                return Err(LOCAL_BUS.into());
            }
            found = true;
        }
        if !found {
            return Err(LOCAL_BUS.into());
        }
        Ok(())
    }

    fn focused(&self, target: &Target) -> Fallible<Origin> {
        let w = self.check(target)?;
        if let Some(active) = self.words(self.root, b"_NET_ACTIVE_WINDOW", AtomEnum::WINDOW)? {
            // xfwm4 can append a zero word on 64-bit systems.
            if active != [w] && active != [w, 0] {
                return Err(NOT_FOCUSED.into());
            }
        }
        let point = self
            .c
            .translate_coordinates(w, self.root, 0, 0)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        if !point.same_screen {
            return Err(CHANGED.into());
        }
        let mut focus = self
            .c
            .get_input_focus()
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .focus;
        for _ in 0..16 {
            if focus == w {
                return Ok(Origin(point.dst_x.into(), point.dst_y.into()));
            }
            if focus <= 1 || focus == self.root || self.pid(focus)? != target.pid {
                break;
            }
            focus = self
                .c
                .query_tree(focus)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?
                .parent;
        }
        Err(NOT_FOCUSED.into())
    }

    fn pixels(&self, target: &Target) -> Fallible<Frame> {
        self.pixels_guarded(target, |_| Ok(()))
    }

    /// The still preview uses no extra guard. Live capture independently
    /// gates XComposite on its foreground/same-workspace lease without
    /// borrowing or refreshing the still preview's action witness.
    fn pixels_guarded(
        &self,
        target: &Target,
        mut checkpoint: impl FnMut(bool) -> Fallible<()>,
    ) -> Fallible<Frame> {
        checkpoint(false)?;
        let w = self.check(target)?;
        let ver = self
            .c
            .composite_query_version(0, 4)
            .map_err(|_| COMPOSITE)?
            .reply()
            .map_err(|_| COMPOSITE)?;
        if (ver.major_version, ver.minor_version) < (0, 2) {
            return Err(COMPOSITE.into());
        }
        let attrs = self
            .c
            .get_window_attributes(w)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        let visual = self.c.setup().roots[self.screen]
            .allowed_depths
            .iter()
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.visual_id == attrs.visual)
            .ok_or(FORMAT)?;
        if visual.class != VisualClass::TRUE_COLOR
            || [visual.red_mask, visual.green_mask, visual.blue_mask] != [0xff0000, 0xff00, 0xff]
        {
            return Err(FORMAT.into());
        }
        // The entire connection is private to this operation and is dropped
        // on every failure, releasing server-side resources as well.
        checkpoint(false)?;
        self.c
            .composite_redirect_window(w, Redirect::AUTOMATIC)
            .map_err(|_| COMPOSITE)?
            .check()
            .map_err(|_| COMPOSITE)?;
        let pixmap = self.c.generate_id().map_err(x_error)?;
        self.c
            .composite_name_window_pixmap(w, pixmap)
            .map_err(|_| COMPOSITE)?
            .check()
            .map_err(|_| COMPOSITE)?;
        let g = self
            .c
            .get_geometry(pixmap)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        if (u32::from(g.width), u32::from(g.height)) != (target.width, target.height) {
            return Err(CHANGED.into());
        }
        if !matches!(g.depth, 24 | 32)
            || !self
                .c
                .setup()
                .pixmap_formats
                .iter()
                .any(|f| f.depth == g.depth && f.bits_per_pixel == 32)
        {
            return Err(FORMAT.into());
        }
        self.check(target)?;
        checkpoint(true)?;
        let image = self
            .c
            .get_image(
                ImageFormat::Z_PIXMAP,
                pixmap,
                0,
                0,
                g.width,
                g.height,
                u32::MAX,
            )
            .map_err(|_| COMPOSITE)?
            .reply()
            .map_err(|_| COMPOSITE)?;
        checkpoint(true)?;
        self.c
            .free_pixmap(pixmap)
            .map_err(x_error)?
            .check()
            .map_err(x_error)?;
        self.c
            .composite_unredirect_window(w, Redirect::AUTOMATIC)
            .map_err(x_error)?
            .check()
            .map_err(x_error)?;
        if image.depth != g.depth {
            return Err(FORMAT.into());
        }
        self.check(target)?;
        checkpoint(false)?;
        decode_image(
            target.width,
            target.height,
            self.c.setup().image_byte_order,
            image.depth == 32,
            image.data,
        )
    }
}

fn decode_image(
    width: u32,
    height: u32,
    order: ImageOrder,
    has_alpha: bool,
    mut data: Vec<u8>,
) -> Fallible<Frame> {
    let len = u64::from(width) * u64::from(height);
    if !valid_size(width, height) || data.len() as u64 != len * 4 {
        return Err(FORMAT.into());
    }
    if order != ImageOrder::LSB_FIRST && order != ImageOrder::MSB_FIRST {
        return Err(FORMAT.into());
    }
    for p in data.as_chunks_mut::<4>().0 {
        if order == ImageOrder::LSB_FIRST {
            p.swap(0, 2);
        } else {
            p.rotate_left(1);
        }
        if has_alpha && p[3] != 255 {
            // Composite premultiplied ARGB over a fixed matte, never the
            // desktop. Discard out-of-range / hidden RGB under transparent pixels.
            let alpha = p[3];
            let matte = (((255 - u16::from(alpha)) * 24 + 127) / 255) as u8;
            for channel in &mut p[..3] {
                *channel = (*channel).min(alpha) + matte;
            }
        }
        p[3] = 255;
    }
    Ok(Frame {
        width,
        height,
        rgba: data,
    })
}

/// Exactly the editors the Linux adapter can identify and control.
/// No user-supplied executable names, paths, files or command arguments.
#[cfg(any(feature = "gui", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditorKind {
    Xed,
    KWrite,
}

#[cfg(any(feature = "gui", test))]
impl EditorKind {
    const ALL: [Self; 2] = [Self::Xed, Self::KWrite];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Xed => "Xed",
            Self::KWrite => "KWrite",
        }
    }

    fn program(self) -> &'static Path {
        Path::new(match self {
            Self::Xed => "/usr/bin/xed",
            Self::KWrite => "/usr/bin/kwrite",
        })
    }

    fn can_launch(self) -> bool {
        trusted_launch_program(self.program())
    }
}

#[cfg(any(feature = "gui", test))]
fn trusted_launch_program(program: &Path) -> bool {
    if !program.is_absolute() || program.parent() != Some(Path::new("/usr/bin")) {
        return false;
    }
    use std::io::Read;
    // A fixed system path is not a trusted launch if any ancestor is
    // a symlink, can be replaced by an ordinary user, or the file itself
    // is not a regular, root-owned, non-privileged executable.
    fn protected(meta: &fs::Metadata) -> bool {
        meta.uid() == 0 && meta.mode() & 0o6022 == 0
    }

    if !program
        .ancestors()
        .skip(1)
        .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && protected(&m)))
    {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(program) else {
        return false;
    };
    if !meta.is_file() || !protected(&meta) || meta.mode() & 0o001 == 0 {
        return false;
    }
    // Verify the exact inode and reject interpreters or shell wrappers.
    let mut signature = [0; 4];
    fs::File::open(program).is_ok_and(|mut file| {
        file.metadata()
            .is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino() && protected(&m))
            && file.read_exact(&mut signature).is_ok()
            && signature == *b"\x7fELF"
    })
}

/// A cheap, read-only probe; the picker has already verified the X server.
/// The explicit launch action rechecks the entire desktop and executable.
#[cfg(any(feature = "gui", test))]
pub(crate) fn available_editors() -> Vec<EditorKind> {
    if session_display().is_err() || launch_uid().is_none() {
        return Vec::new();
    }
    EditorKind::ALL
        .into_iter()
        .filter(|v| v.can_launch())
        .collect()
}

#[cfg(any(feature = "gui", test))]
fn launch_uid() -> Option<u32> {
    unprivileged_uid(&fs::read_to_string("/proc/self/status").ok()?)
}

/// Caller invokes this only from the explicit "Open Xed/KWrite" action.
/// The editor process is started normally. Do not select or drive the window.
#[cfg(any(feature = "gui", test))]
pub(crate) fn launch_editor(editor: EditorKind) -> Fallible<()> {
    use std::sync::atomic::AtomicBool;
    static BUSY: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
    let slot = &BUSY[match editor {
        EditorKind::Xed => 0,
        EditorKind::KWrite => 1,
    }];
    spawn_known_program(editor.program(), editor.label(), slot, || Ok(()))
}

// Only private callers pass fixed allowlisted program paths. Never use an
// executable name from UI, model output, current directory, PATH, or files.
#[cfg(any(feature = "gui", test))]
fn spawn_known_program(
    program: &'static Path,
    label: &'static str,
    busy: &'static std::sync::atomic::AtomicBool,
    before_spawn: impl FnOnce() -> Fallible<()>,
) -> Fallible<()> {
    use std::os::unix::{ffi::OsStrExt, process::CommandExt};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::sync_channel;

    let launch_failed = || format!("Не удалось открыть «{label}».");
    if launch_uid().is_none() || !trusted_launch_program(program) {
        return Err(format!(
            "«{label}» не подтверждено как системное приложение."
        ));
    }
    let display = session_display()?;
    X::connect()?;

    // Keep only the child's usual desktop session and language settings.
    // The editor never receives model keys, assistant vars or launch paths.
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("DISPLAY", display)
        .env("GDK_BACKEND", "x11")
        .env("QT_QPA_PLATFORM", "xcb")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "XAUTHORITY",
        "XDG_DATA_DIRS",
        "XDG_CONFIG_DIRS",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "LANG",
        "LANGUAGE",
        "LC_ALL",
        "LC_CTYPE",
        "LC_MESSAGES",
        "LC_TIME",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for key in ["DBUS_SESSION_BUS_ADDRESS", "DBUS_SYSTEM_BUS_ADDRESS"] {
        if let Some(bus) = std::env::var_os(key) {
            if !local_address(bus.as_bytes()) {
                return Err(LOCAL_BUS.into());
            }
            command.env(key, bus);
        }
    }
    // Preserve this explicit local-only setting for isolated test sessions.
    if std::env::var("GIO_USE_VFS").as_deref() == Ok("local") {
        command.env("GIO_USE_VFS", "local");
    }

    // Do not let file capabilities or a privilege wrapper widen this spawn,
    // even if an administrator changed the otherwise trusted program.
    unsafe extern "C" {
        fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    // SAFETY: this pre-exec hook calls only the async-signal-safe prctl
    // syscall interface and reports errno. It does not allocate or log.
    unsafe {
        command.pre_exec(|| {
            const PR_SET_NO_NEW_PRIVS: std::ffi::c_int = 38;
            if prctl(
                PR_SET_NO_NEW_PRIVS,
                1 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
            ) == 0
            {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }

    // One instance launched here per fixed program; a small waiter reaps it.
    // Set up the waiter first so a successful spawn cannot leave a zombie.
    if busy
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err(format!("«{label}» уже запущено."));
    }
    struct Release(&'static AtomicBool);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let release = Release(busy);
    let (send, receive) = sync_channel::<Child>(1);
    std::thread::Builder::new()
        .name("skyfade-app-wait".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let _release = release;
            if let Ok(mut child) = receive.recv() {
                let _ = child.wait();
            }
        })
        .map_err(|_| launch_failed())?;
    // Root-owned program and actual foreground are rechecked near dispatch.
    if !trusted_launch_program(program) {
        return Err(launch_failed());
    }
    before_spawn()?;
    let child = command.spawn().map_err(|_| launch_failed())?;
    send.send(child).map_err(|_| launch_failed())?;
    Ok(())
}

pub fn list_targets() -> Fallible<Vec<Target>> {
    let x = X::connect()?;
    let mut seen = std::collections::BTreeSet::new();
    let targets = x
        .clients()?
        .into_iter()
        .filter(|w| seen.insert(*w))
        .filter_map(|w| x.target(w).ok())
        .collect();
    Ok(targets)
}

pub fn inspect(id: u64) -> Fallible<Target> {
    X::connect()?.inspect(id)
}

// Launch/activation only. Do not expose the sibling test fixture, and never
// accept a basename, WM_CLASS or title as the provenance for a real app.
#[cfg(feature = "gui")]
fn navigation_app(path: &Path) -> Option<crate::app_catalog::AppId> {
    use crate::app_catalog::AppId;
    if path.as_os_str() == "/usr/bin/xed" {
        Some(AppId::Xed)
    } else if path.as_os_str() == "/usr/bin/kwrite" {
        Some(AppId::KWrite)
    } else {
        None
    }
}

#[cfg(feature = "gui")]
const SWITCH_ORIGIN: &str = "Для переключения окно skyfade должно быть в фокусе.";
#[cfg(feature = "gui")]
const SWITCH_WM: &str =
    "Менеджер окон не поддерживает безопасное переключение. Переключитесь вручную.";
#[cfg(feature = "gui")]
const SWITCH_WORKSPACE: &str = "Выберите видимое окно в той же рабочей области.";

#[cfg(feature = "gui")]
impl X {
    // Identification only. This never selects an editor for a later click,
    // makes a screenshot, or grants permission to access its contents.
    fn app_window(&self, id: u64) -> Fallible<crate::app_catalog::AppWindow> {
        use crate::app_catalog::AppWindow;
        let w = window_id(id)?;
        let pid = self.pid(w)?;
        let path = || fs::read_link(format!("/proc/{pid}/exe")).map_err(|_| UNTRUSTED);
        let first = path()?;
        let app = navigation_app(&first).ok_or(UNTRUSTED)?;
        // inspect checks the managed window, title, size, XRes owner,
        // non-privileged same user and trusted executable inode/birth.
        let target = self.inspect(id)?;
        if target.pid != pid
            || path()? != first
            || process_generation(pid) != Some(target.generation)
        {
            return Err(CHANGED.into());
        }
        AppWindow::new(app, target)
    }

    fn activation_source(&self) -> Fallible<Window> {
        let own_pid = std::process::id();
        let active = self
            .words(self.root, b"_NET_ACTIVE_WINDOW", AtomEnum::WINDOW)?
            .ok_or(SWITCH_ORIGIN)?;
        let source = match active.as_slice() {
            [w] | [w, 0] if *w > 1 && *w != self.root => *w,
            _ => return Err(SWITCH_ORIGIN.into()),
        };
        // The root property alone is not evidence that skyfade is focused.
        // Confirm the actual X server focus belongs to this process and
        // reaches the source toplevel through only same-process children.
        if self.pid(source)? != own_pid {
            return Err(SWITCH_ORIGIN.into());
        }
        let mut focus = self
            .c
            .get_input_focus()
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .focus;
        for _ in 0..16 {
            if focus == source {
                return Ok(source);
            }
            if focus <= 1 || focus == self.root || self.pid(focus)? != own_pid {
                break;
            }
            focus = self
                .c
                .query_tree(focus)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?
                .parent;
        }
        Err(SWITCH_ORIGIN.into())
    }

    fn workspace(&self, w: Window, name: &[u8]) -> Fallible<u32> {
        match self.words(w, name, AtomEnum::CARDINAL)?.as_deref() {
            Some([index]) if *index != u32::MAX => Ok(*index),
            _ => Err(SWITCH_WORKSPACE.into()),
        }
    }

    fn user_time(&self, source: Window) -> Fallible<u32> {
        // Use only an existing same-process user-time property if present;
        // never manufacture a newer timestamp or pretend to be a pager.
        let time_window = match self
            .words(source, b"_NET_WM_USER_TIME_WINDOW", AtomEnum::WINDOW)?
            .as_deref()
        {
            None => source,
            Some([w]) if *w > 1 && *w != self.root && self.pid(*w)? == std::process::id() => *w,
            _ => return Err(SWITCH_ORIGIN.into()),
        };
        match self
            .words(time_window, b"_NET_WM_USER_TIME", AtomEnum::CARDINAL)?
            .as_deref()
        {
            Some([time]) => Ok(*time),
            // winit does not publish this optional property. Zero is an
            // unspecified timestamp, never a forged X input event. The WM
            // may refuse the activation rather than honoring the request.
            None => Ok(0),
            _ => Err(SWITCH_ORIGIN.into()),
        }
    }
}

/// Read-only native evidence, suitable for building and checking the one-shot
/// app proposal. This does not read an accessibility tree or any pixels.
#[cfg(feature = "gui")]
pub(crate) fn app_window(id: u64) -> Fallible<crate::app_catalog::AppWindow> {
    X::connect()?.app_window(id)
}

/// Call synchronously from a confirmed skyfade UI action only. Sends exactly
/// one conventional EWMH request; the WM can ignore it. No focus forcing,
/// event injection, geometry changes, unminimizing, capture, or fallback.
#[cfg(feature = "gui")]
pub(crate) fn activate_app_window(expected: &crate::app_catalog::AppWindow) -> Fallible<()> {
    use x11rb::protocol::xproto::ClientMessageEvent;

    // skyfade's event loop is on the Linux main thread. A detached worker,
    // even while its process has the active window, is not a UI gesture.
    let task_path = fs::read_link("/proc/thread-self").map_err(|_| SWITCH_ORIGIN)?;
    let own = std::process::id().to_string();
    if task_path != Path::new(&own).join("task").join(&own) || launch_uid().is_none() {
        return Err(SWITCH_ORIGIN.into());
    }
    let x = X::connect()?;
    let activate = x.atom(b"_NET_ACTIVE_WINDOW")?;
    let supported = x
        .words(x.root, b"_NET_SUPPORTED", AtomEnum::ATOM)?
        .ok_or(SWITCH_WM)?;
    if activate == 0 || !supported.contains(&activate) {
        return Err(SWITCH_WM.into());
    }
    let source = x.activation_source()?;
    let target = window_id(expected.target().id)?;
    let clients = x
        .words(x.root, b"_NET_CLIENT_LIST", AtomEnum::WINDOW)?
        .ok_or(SWITCH_WM)?;
    // In addition to EWMH, require both visible client toplevels, not an
    // unmanaged substitute. Window ids are not enough on their own.
    if !clients.contains(&source) || !clients.contains(&target) || target == source {
        return Err(SWITCH_WM.into());
    }
    let workspace = x.workspace(x.root, b"_NET_CURRENT_DESKTOP")?;
    if x.workspace(source, b"_NET_WM_DESKTOP")? != workspace
        || x.workspace(target, b"_NET_WM_DESKTOP")? != workspace
    {
        return Err(SWITCH_WORKSPACE.into());
    }
    let time = x.user_time(source)?;
    if x.app_window(expected.target().id)? != *expected
        || x.activation_source()? != source
        || x.workspace(x.root, b"_NET_CURRENT_DESKTOP")? != workspace
        || x.workspace(source, b"_NET_WM_DESKTOP")? != workspace
        || x.workspace(target, b"_NET_WM_DESKTOP")? != workspace
    {
        return Err(CHANGED.into());
    }

    // EWMH "_NET_ACTIVE_WINDOW" section 3.8: originating application (1),
    // optional real user time, actual originating active toplevel.
    let event = ClientMessageEvent::new(32, target, activate, [1, time, source, 0, 0]);
    x.c.send_event(
        false,
        x.root,
        EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
        event,
    )
    .map_err(x_error)?
    .check()
    .map_err(x_error)?;
    Ok(())
}

#[cfg(all(test, feature = "gui"))]
mod navigation_tests {
    use super::*;
    use crate::app_catalog::AppId;

    #[test]
    fn only_exact_installed_editors_are_candidates_for_activation() {
        assert_eq!(navigation_app(Path::new("/usr/bin/xed")), Some(AppId::Xed));
        assert_eq!(
            navigation_app(Path::new("/usr/bin/kwrite")),
            Some(AppId::KWrite)
        );
        for name in [
            "xed",
            "/tmp/xed",
            "/usr/local/bin/xed",
            "/usr//bin/xed",
            "/usr/bin/./kwrite",
            "/usr/bin/xed (deleted)",
            "/usr/bin/okno-fixture",
            "/usr/bin/sh",
            "/usr/bin/gnome-calculator",
        ] {
            assert!(navigation_app(Path::new(name)).is_none());
        }
    }

    #[test]
    fn worker_is_not_a_valid_activation_origin() {
        // Guard is before X11 access, so no actual desktop is inspected.
        let target = Target {
            id: 700,
            pid: 88,
            generation: 998,
            title: "Тестовое окно".into(),
            width: 800,
            height: 600,
        };
        let request = crate::app_catalog::AppWindow::new(AppId::Xed, target).unwrap();
        let result = std::thread::spawn(move || activate_app_window(&request)).join();
        assert_eq!(result.unwrap().unwrap_err(), SWITCH_ORIGIN);
    }
}

// Keep a single provenance witness after preview. It subscribes only to
// structure changes of the selected client, never to input events or pixels.
// Destroy/recreate and resize/restore between preview and approval must fail.
struct Witness {
    x: X,
    target: Target,
}
struct Selection {
    epoch: u64,
    witness: Option<Witness>,
}
static SELECTION: Mutex<Selection> = Mutex::new(Selection {
    epoch: 0,
    witness: None,
});

fn take_preview() -> Fallible<(u64, Option<Witness>)> {
    let mut slot = SELECTION.lock().map_err(|_| CHANGED)?;
    slot.epoch = slot.epoch.checked_add(1).ok_or(CHANGED)?;
    Ok((slot.epoch, slot.witness.take()))
}

/// Invalidates any ongoing native probe. No X11 calls execute under the lock.
pub fn release_preview() {
    drop(take_preview());
}

fn publish_preview(epoch: u64, witness: Witness) -> Fallible<()> {
    let mut slot = SELECTION.lock().map_err(|_| CHANGED)?;
    if slot.epoch != epoch {
        return Err(CHANGED.into());
    }
    slot.witness = Some(witness);
    Ok(())
}

impl Witness {
    fn stable(&self) -> Fallible<()> {
        for _ in 0..64 {
            match self.x.c.poll_for_event().map_err(x_error)? {
                None => return Ok(()),
                Some(Event::ConfigureNotify(e))
                    if u32::from(e.width) == self.target.width
                        && u32::from(e.height) == self.target.height => {}
                _ => return Err(CHANGED.into()),
            }
        }
        Err(CHANGED.into())
    }
}

pub fn capture(target: &Target) -> Fallible<Frame> {
    let (epoch, previous) = take_preview()?;
    if let Some(previous) = previous {
        if previous.target == *target {
            // The UI can request a second frame to compare the approved
            // click area. Do not lose earlier resize/destroy notifications.
            previous.stable()?;
            let frame = previous.x.pixels(target)?;
            previous.stable()?;
            publish_preview(epoch, previous)?;
            return Ok(frame);
        }
    }
    let x = X::connect()?;
    let w = x.check(target)?;
    x.c.change_window_attributes(
        w,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )
    .map_err(x_error)?
    .check()
    .map_err(x_error)?;
    let frame = x.pixels(target)?;
    let witness = Witness {
        x,
        target: target.clone(),
    };
    witness.stable()?;
    publish_preview(epoch, witness)?;
    Ok(frame)
}

/// This function is called only with the action consumed by Session::confirm.
/// A fresh, matching preview and a final native focus check are also mandatory.
pub fn execute(target: &Target, action: &Action) -> Fallible<()> {
    let (epoch, previous) = take_preview()?;
    let witness = previous.ok_or(CHANGED)?;
    crate::core::check_action(target, action)?;
    if witness.target != *target {
        return Err(CHANGED.into());
    }
    let origin = witness.x.focused(target)?;
    witness.x.local_accessibility_bus()?;
    witness.stable()?;
    accessible::perform(target, origin, action, || {
        if witness.x.focused(target)? != origin {
            return Err(CHANGED.into());
        }
        witness.stable()?;
        if SELECTION.lock().map_err(|_| CHANGED)?.epoch != epoch {
            return Err(CHANGED.into());
        }
        Ok(())
    })
}

// AT-SPI is optional and is loaded only for a locally approved action.
// No global event listener, device grab, keyboard emulation or clipboard.
mod accessible {
    use super::{Action, Fallible, Origin, Target, CHANGED};
    use libloading::Library;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr::{null_mut, NonNull};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const UNAVAILABLE: &str =
        "Управление недоступно: нужна служба специальных возможностей Linux (AT-SPI).";
    const UNSAFE: &str =
        "Не удалось подтвердить обычное поле редактора или кнопку тестового окна. Действие отменено.";
    const FAILED: &str =
        "Приложение не подтвердило действие. Перед повтором проверьте содержимое окна.";
    const BUDGET: Duration = Duration::from_secs(3);

    // Values from libatspi's public AtspiRole, AtspiStateType and AtspiCoordType ABI.
    const FRAME: i32 = 23;
    const BUTTON: i32 = 43;
    const TEXT: i32 = 61;
    const ENTRY: i32 = 79;
    const DOCUMENT_TEXT: i32 = 94;
    const DIALOG: i32 = 16;
    const PASSWORD: i32 = 40;
    const TERMINAL: i32 = 60;
    const ACTIVE: i32 = 1;
    const DEFUNCT: i32 = 6;
    const EDITABLE: i32 = 7;
    const ENABLED: i32 = 8;
    const FOCUSED: i32 = 12;
    const MODAL: i32 = 16;
    const MULTILINE: i32 = 17;
    const SENSITIVE: i32 = 24;
    const SHOWING: i32 = 25;
    const VISIBLE: i32 = 30;
    const READ_ONLY: i32 = 43;
    const SCREEN: i32 = 0;
    type Raw = *mut c_void;
    type ErrorOut = *mut Raw;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    struct Rect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    impl Rect {
        fn includes(self, x: i32, y: i32) -> bool {
            self.width > 0
                && self.height > 0
                && (self.x..self.x.saturating_add(self.width)).contains(&x)
                && (self.y..self.y.saturating_add(self.height)).contains(&y)
        }

        fn is_client(self, target: &Target, origin: Origin) -> bool {
            // Gtk's frame extents can include the window manager's top and
            // side borders. Control points themselves are always client-relative.
            let left = i64::from(origin.0) - i64::from(self.x);
            let top = i64::from(origin.1) - i64::from(self.y);
            let right = i64::from(self.width) - left - i64::from(target.width);
            let bottom = i64::from(self.height) - top - i64::from(target.height);
            (0..=96).contains(&top) && [left, right, bottom].iter().all(|n| (0..=32).contains(n))
        }
    }

    macro_rules! bindings {
        ($($name:ident : $sig:ty),* $(,)?) => {
            struct Api {
                $($name: $sig,)*
                _library: Library,
            }
            impl Api {
                fn open() -> Fallible<Self> {
                    // SAFETY: libatspi.so.0 and its GLib/GObject dependencies
                    // provide these stable C signatures. The library handle is
                    // kept alive with all its symbols until process exit.
                    unsafe {
                        let library = Library::new("libatspi.so.0").map_err(|_| UNAVAILABLE)?;
                        let api = Api {
                            $($name: *library.get::<$sig>(
                                concat!(stringify!($name), "\0").as_bytes()
                            ).map_err(|_| UNAVAILABLE)?,)*
                            _library: library,
                        };
                        if !matches!((api.atspi_init)(), 0 | 1) {
                            return Err(UNAVAILABLE.into());
                        }
                        (api.atspi_set_timeout)(600, 1500);
                        Ok(api)
                    }
                }
            }
        };
    }

    bindings! {
        atspi_init: unsafe extern "C" fn() -> i32,
        atspi_get_a11y_bus: unsafe extern "C" fn() -> Raw,
        dbus_bus_name_has_owner: unsafe extern "C" fn(Raw,*const c_char,Raw) -> u32,
        atspi_set_timeout: unsafe extern "C" fn(i32, i32),
        atspi_get_desktop: unsafe extern "C" fn(i32) -> Raw,
        atspi_accessible_get_process_id: unsafe extern "C" fn(Raw, ErrorOut) -> u32,
        atspi_accessible_get_name: unsafe extern "C" fn(Raw, ErrorOut) -> *mut c_char,
        atspi_accessible_get_child_count: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_accessible_get_child_at_index: unsafe extern "C" fn(Raw, i32, ErrorOut) -> Raw,
        atspi_accessible_get_role: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_accessible_get_state_set: unsafe extern "C" fn(Raw) -> Raw,
        atspi_state_set_contains: unsafe extern "C" fn(Raw, i32) -> i32,
        atspi_accessible_clear_cache: unsafe extern "C" fn(Raw),
        atspi_accessible_get_component_iface: unsafe extern "C" fn(Raw) -> Raw,
        atspi_accessible_get_action_iface: unsafe extern "C" fn(Raw) -> Raw,
        atspi_accessible_get_text_iface: unsafe extern "C" fn(Raw) -> Raw,
        atspi_accessible_get_editable_text_iface: unsafe extern "C" fn(Raw) -> Raw,
        atspi_component_get_extents: unsafe extern "C" fn(Raw, i32, ErrorOut) -> *mut Rect,
        atspi_component_grab_focus: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_action_get_n_actions: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_action_do_action: unsafe extern "C" fn(Raw, i32, ErrorOut) -> i32,
        atspi_text_get_caret_offset: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_text_get_character_count: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_text_get_n_selections: unsafe extern "C" fn(Raw, ErrorOut) -> i32,
        atspi_text_get_offset_at_point: unsafe extern "C" fn(Raw, i32, i32, i32, ErrorOut) -> i32,
        atspi_text_set_caret_offset: unsafe extern "C" fn(Raw, i32, ErrorOut) -> i32,
        atspi_editable_text_insert_text: unsafe extern "C" fn(Raw, i32, *const c_char, i32, ErrorOut) -> i32,
        g_free: unsafe extern "C" fn(Raw),
        g_object_unref: unsafe extern "C" fn(Raw),
    }

    struct Object<'a> {
        api: &'a Api,
        ptr: NonNull<c_void>,
    }

    impl Drop for Object<'_> {
        fn drop(&mut self) {
            // SAFETY: these are transfer-full references, owned exactly once.
            unsafe { (self.api.g_object_unref)(self.raw()) }
        }
    }

    impl<'a> Object<'a> {
        fn own(api: &'a Api, raw: Raw) -> Fallible<Self> {
            Ok(Self {
                api,
                ptr: NonNull::new(raw).ok_or(UNSAFE)?,
            })
        }

        fn raw(&self) -> Raw {
            self.ptr.as_ptr()
        }

        fn iface(&self, get: unsafe extern "C" fn(Raw) -> Raw) -> Fallible<Self> {
            // SAFETY: called only with the matching AT-SPI getter on an
            // accessible, which returns an owned reference or null.
            Self::own(self.api, unsafe { get(self.raw()) })
        }

        fn pid(&self) -> u32 {
            // SAFETY: accessible is alive and the GError out-pointer is optional.
            unsafe { (self.api.atspi_accessible_get_process_id)(self.raw(), null_mut()) }
        }

        fn role(&self) -> i32 {
            // SAFETY: same ownership as pid().
            unsafe { (self.api.atspi_accessible_get_role)(self.raw(), null_mut()) }
        }

        fn count(&self, maximum: i32) -> Fallible<i32> {
            // SAFETY: same ownership as pid().
            let n = unsafe { (self.api.atspi_accessible_get_child_count)(self.raw(), null_mut()) };
            if !(0..=maximum).contains(&n) {
                return Err(UNSAFE.into());
            }
            Ok(n)
        }

        fn child(&self, i: i32) -> Fallible<Self> {
            // SAFETY: same ownership as pid(); removed children can return null.
            Self::own(self.api, unsafe {
                (self.api.atspi_accessible_get_child_at_index)(self.raw(), i, null_mut())
            })
        }

        fn title_is(&self, name: &str) -> bool {
            // SAFETY: called only for a verified editor's frame; the returned
            // null-terminated GLib string is owned and freed here, never logged.
            unsafe {
                let p = (self.api.atspi_accessible_get_name)(self.raw(), null_mut());
                if p.is_null() {
                    return false;
                }
                let matches = CStr::from_ptr(p).to_bytes() == name.as_bytes();
                (self.api.g_free)(p.cast());
                matches
            }
        }

        fn clear(&self) {
            // SAFETY: same ownership as pid(). Force a fresh state check.
            unsafe { (self.api.atspi_accessible_clear_cache)(self.raw()) }
        }

        fn states(&self, required: &[i32], forbidden: &[i32]) -> Fallible<bool> {
            let set = self.iface(self.api.atspi_accessible_get_state_set)?;
            // SAFETY: the state set remains alive throughout these queries.
            let contains = |state: &i32| unsafe {
                (self.api.atspi_state_set_contains)(set.raw(), *state) != 0
            };
            Ok(required.iter().all(contains) && !forbidden.iter().any(contains))
        }

        fn rect(&self) -> Fallible<Rect> {
            let iface = self.iface(self.api.atspi_accessible_get_component_iface)?;
            // SAFETY: transfer-full boxed AtspiRect has four gint fields;
            // it is copied then released with g_free.
            unsafe {
                let p = (self.api.atspi_component_get_extents)(iface.raw(), SCREEN, null_mut());
                if p.is_null() {
                    return Err(UNSAFE.into());
                }
                let rect = *p;
                (self.api.g_free)(p.cast());
                if rect.width <= 0 || rect.height <= 0 {
                    return Err(UNSAFE.into());
                }
                Ok(rect)
            }
        }
    }

    struct Context<'a> {
        target: &'a Target,
        origin: Origin,
        action: &'a Action,
        fixture: bool,
        start: Instant,
    }

    impl Context<'_> {
        fn on_time(&self) -> Fallible<()> {
            if self.start.elapsed() > BUDGET {
                return Err("Проверка окна заняла слишком долго. Действие отменено.".into());
            }
            Ok(())
        }

        fn point(&self) -> Option<(i32, i32)> {
            match self.action {
                Action::Click { x, y } => {
                    Some((self.origin.0 + *x as i32, self.origin.1 + *y as i32))
                }
                Action::TypeText(_) => None,
            }
        }

        fn matches_frame(&self, frame: &Object<'_>) -> Fallible<bool> {
            frame.clear();
            Ok(frame.pid() == self.target.pid
                && frame.role() == FRAME
                && frame.states(&[ACTIVE, VISIBLE, SHOWING], &[DEFUNCT, MODAL])?
                && frame.title_is(&self.target.title)
                && frame.rect()?.is_client(self.target, self.origin))
        }

        fn frame<'a>(&self, api: &'a Api) -> Fallible<Object<'a>> {
            // SAFETY: index zero is the virtual AT-SPI desktop (a registry
            // object, not screen pixels). Only request PIDs for other apps.
            let desktop =
                Object::own(api, unsafe { (api.atspi_get_desktop)(0) }).map_err(|_| UNAVAILABLE)?;
            let mut selected = None;
            for i in 0..desktop.count(256)? {
                self.on_time()?;
                let Ok(app) = desktop.child(i) else { continue };
                if app.pid() != self.target.pid {
                    continue;
                }
                app.clear();
                for j in 0..app.count(64)? {
                    self.on_time()?;
                    let frame = app.child(j)?;
                    if self.matches_frame(&frame)? && selected.replace(frame).is_some() {
                        return Err(UNSAFE.into());
                    }
                }
            }
            selected.ok_or_else(|| {
                "AT-SPI не нашла активное окно. Проверьте фокус и доступность редактора.".into()
            })
        }

        fn matches_control(&self, node: &Object<'_>, role: i32) -> Fallible<bool> {
            if !node.states(&[SHOWING, VISIBLE, SENSITIVE, ENABLED], &[DEFUNCT, MODAL])? {
                return Ok(false);
            }
            match role {
                BUTTON if self.fixture && self.point().is_some() => {}
                TEXT | ENTRY | DOCUMENT_TEXT => {
                    if !node.states(&[EDITABLE], &[READ_ONLY])?
                        || (!self.fixture && (role == ENTRY || !node.states(&[MULTILINE], &[])?))
                    {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
            if let Some((x, y)) = self.point() {
                Ok(node.rect()?.includes(x, y))
            } else {
                node.states(&[FOCUSED], &[])
            }
        }

        fn control<'a>(&self, frame: &Object<'a>) -> Fallible<Object<'a>> {
            let mut selected = None;
            // Keep a hard cap on both IPC and allocations. Ignore text
            // contents entirely: only role, bounds, states and caret metadata.
            let mut remaining = 384;
            let mut stack = Vec::new();
            for index in 0..frame.count(remaining)? {
                self.on_time()?;
                stack.push((frame.child(index)?, 1u8));
                remaining -= 1;
            }
            while let Some((node, depth)) = stack.pop() {
                self.on_time()?;
                if depth > 24 || node.pid() != self.target.pid {
                    return Err(UNSAFE.into());
                }
                let role = node.role();
                if matches!(role, PASSWORD | TERMINAL | DIALOG | FRAME) {
                    if node.states(&[VISIBLE, SHOWING], &[DEFUNCT])? {
                        return Err(UNSAFE.into());
                    }
                    continue;
                }
                if !node.states(&[VISIBLE, SHOWING], &[DEFUNCT])? {
                    continue;
                }
                if matches!(role, BUTTON | TEXT | ENTRY | DOCUMENT_TEXT) {
                    if self.matches_control(&node, role)? && selected.replace(node).is_some() {
                        return Err(UNSAFE.into());
                    }
                    continue;
                }
                for index in 0..node.count(remaining)? {
                    self.on_time()?;
                    stack.push((node.child(index)?, depth + 1));
                    remaining -= 1;
                }
            }
            selected.ok_or_else(|| UNSAFE.into())
        }
    }

    // The AT-SPI wire string is always UTF-8. GTK consumes its *byte*
    // length; Qt's AtSpiAdaptor::InsertText resizes a QString to a number
    // of UTF-16 code units. Never send a larger count than the toolkit expects.
    // The second count is the expected delta in each toolkit's text offsets.
    fn insertion_counts(qt: bool, literal: &str) -> (i32, i32) {
        if qt {
            let units = literal.encode_utf16().count() as i32;
            (units, units)
        } else {
            (literal.len() as i32, literal.chars().count() as i32)
        }
    }

    fn result(response: i32) -> Fallible<()> {
        if response == 0 {
            Err(FAILED.into())
        } else {
            Ok(())
        }
    }

    pub(super) fn perform(
        target: &Target,
        origin: Origin,
        action: &Action,
        recheck: impl FnOnce() -> Fallible<()>,
    ) -> Fallible<()> {
        // libatspi has process-global state. Never race requests, and never
        // retain an accessible object across two approved actions.
        static LOCK: Mutex<()> = Mutex::new(());
        static API: OnceLock<Fallible<Api>> = OnceLock::new();
        let _lock = LOCK.try_lock().map_err(|_| UNAVAILABLE)?;
        let image = std::fs::read_link(format!("/proc/{}/exe", target.pid)).map_err(|_| CHANGED)?;
        let qt = image == std::path::Path::new("/usr/bin/kwrite");
        if qt && matches!(action, Action::Click { .. }) {
            return Err(
                "KWrite: доступен только ввод в активное поле. Поставьте курсор вручную.".into(),
            );
        }
        let ctx = Context {
            target,
            origin,
            action,
            start: Instant::now(),
            fixture: image.file_name().is_some_and(|s| s == "okno-fixture"),
        };
        let api = API.get_or_init(Api::open).as_ref().map_err(Clone::clone)?;
        // SAFETY: libatspi owns the already-open connection. This call
        // does not acquire a new reference or start a registry daemon.
        // Fail before requesting the desktop if no service is available.
        unsafe {
            let bus = (api.atspi_get_a11y_bus)();
            if bus.is_null()
                || (api.dbus_bus_name_has_owner)(
                    bus,
                    c"org.a11y.atspi.Registry".as_ptr(),
                    null_mut(),
                ) == 0
            {
                return Err(UNAVAILABLE.into());
            }
        }
        let frame = ctx.frame(api)?;
        let node = ctx.control(&frame)?;
        let role = node.role();
        let rect = node.rect()?;
        let verify = || -> Fallible<()> {
            if !ctx.matches_frame(&frame)?
                || node.pid() != target.pid
                || node.role() != role
                || !ctx.matches_control(&node, role)?
                || node.rect()? != rect
                || ctx.control(&frame)?.raw() != node.raw()
            {
                return Err(CHANGED.into());
            }
            ctx.on_time()
        };
        let dispatch = || -> Fallible<()> {
            recheck()?;
            ctx.on_time()
        };
        match action {
            Action::TypeText(literal) => {
                let text = node.iface(api.atspi_accessible_get_text_iface)?;
                let input = node.iface(api.atspi_accessible_get_editable_text_iface)?;
                let c = CString::new(literal.as_str()).map_err(|_| UNSAFE)?;
                let (length, expected_delta) = insertion_counts(qt, literal);
                // SAFETY: live interfaces of one editable text control only.
                // The CString outlives the one synchronous call.
                unsafe {
                    if (api.atspi_text_get_n_selections)(text.raw(), null_mut()) != 0 {
                        return Err("Сначала снимите выделение в поле редактора.".into());
                    }
                    let caret = (api.atspi_text_get_caret_offset)(text.raw(), null_mut());
                    let before = (api.atspi_text_get_character_count)(text.raw(), null_mut());
                    if !(0..=before).contains(&caret) {
                        return Err(UNSAFE.into());
                    }
                    let expected = before.checked_add(expected_delta).ok_or(UNSAFE)?;
                    verify()?;
                    if (api.atspi_text_get_n_selections)(text.raw(), null_mut()) != 0
                        || (api.atspi_text_get_caret_offset)(text.raw(), null_mut()) != caret
                        || (api.atspi_text_get_character_count)(text.raw(), null_mut()) != before
                    {
                        return Err(CHANGED.into());
                    }
                    dispatch()?;
                    result((api.atspi_editable_text_insert_text)(
                        input.raw(),
                        caret,
                        c.as_ptr(),
                        length,
                        null_mut(),
                    ))?;
                    // An editor can truncate the request. Do not retry, undo,
                    // request its contents, or report an unverified success.
                    if (api.atspi_text_get_character_count)(text.raw(), null_mut()) != expected {
                        return Err(FAILED.into());
                    }
                    Ok(())
                }
            }
            Action::Click { .. } if role == BUTTON && ctx.fixture => {
                let button = node.iface(api.atspi_accessible_get_action_iface)?;
                // SAFETY: scoped to the fixture's single-action button.
                unsafe {
                    if (api.atspi_action_get_n_actions)(button.raw(), null_mut()) != 1 {
                        return Err(UNSAFE.into());
                    }
                    verify()?;
                    dispatch()?;
                    result((api.atspi_action_do_action)(button.raw(), 0, null_mut()))
                }
            }
            Action::Click { .. } => {
                let (x, y) = ctx.point().ok_or(UNSAFE)?;
                if !node.states(&[FOCUSED], &[])? {
                    let component = node.iface(api.atspi_accessible_get_component_iface)?;
                    verify()?;
                    dispatch()?;
                    // SAFETY: only the already verified editor field receives
                    // focus. No top-level activation or global simulated click.
                    return result(unsafe {
                        (api.atspi_component_grab_focus)(component.raw(), null_mut())
                    });
                }
                let text = node.iface(api.atspi_accessible_get_text_iface)?;
                // SAFETY: the live text interface owns the point and the offset.
                unsafe {
                    let at =
                        (api.atspi_text_get_offset_at_point)(text.raw(), x, y, SCREEN, null_mut());
                    if at < 0 {
                        return Err(UNSAFE.into());
                    }
                    verify()?;
                    if !node.states(&[FOCUSED], &[])?
                        || (api.atspi_text_get_offset_at_point)(
                            text.raw(),
                            x,
                            y,
                            SCREEN,
                            null_mut(),
                        ) != at
                    {
                        return Err(CHANGED.into());
                    }
                    dispatch()?;
                    result((api.atspi_text_set_caret_offset)(
                        text.raw(),
                        at,
                        null_mut(),
                    ))
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn insertion_units_are_toolkit_specific() {
            assert_eq!(insertion_counts(false, "Яß🙂"), (8, 3));
            assert_eq!(insertion_counts(true, "Яß🙂"), (4, 4));
            assert_eq!(insertion_counts(false, "e\u{301}"), (3, 2));
            assert_eq!(insertion_counts(true, "e\u{301}"), (2, 2));
        }

        #[test]
        fn reject_ambiguous_frames_and_border_points() {
            let rect = Rect {
                x: -20,
                y: 8,
                width: 200,
                height: 84,
            };
            assert!(rect.includes(-20, 8));
            assert!(rect.includes(179, 91));
            assert!(!rect.includes(180, 8));
            assert!(!rect.includes(0, 92));
            let t = Target {
                id: 42,
                pid: 1,
                generation: 5,
                title: "test".into(),
                width: 180,
                height: 56,
            };
            assert!(rect.is_client(&t, Origin(-10, 30)));
            assert!(!rect.is_client(&t, Origin(-50, 30)));
            assert!(!rect.is_client(&t, Origin(99, 99)));
            assert!(!Rect {
                x: i32::MIN,
                y: i32::MAX,
                ..rect
            }
            .is_client(&t, Origin(0, 0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{check_click_fresh, Session};

    #[test]
    fn only_local_accessibility_addresses_are_eligible() {
        for address in [
            "unix:path=/run/user/1000/bus",
            "unix:abstract=/tmp/dbus-42,guid=16",
            "unix:path=/tmp/atspi\0",
        ] {
            assert!(local_address(address.as_bytes()));
        }
        for address in [
            "",
            "unix:path=relative",
            "tcp:host=localhost",
            "unix:path=/tmp/bus;tcp:host=other",
            "unix:path=/tmp/bus\0bad",
            "autolaunch:",
        ] {
            assert!(!local_address(address.as_bytes()));
        }
    }

    #[test]
    fn only_a_local_native_x11_display_is_eligible() {
        for display in [":0", ":1.0", ":105.3", ":99"] {
            assert_eq!(allow_display(display, "x11", false), Ok(()));
            assert_eq!(
                allow_display(display, "Wayland", false),
                Err(WAYLAND.into())
            );
            assert_eq!(allow_display(display, "x11", true), Err(WAYLAND.into()));
        }
        for display in [
            "",
            ":",
            ":1.",
            ":.1",
            ":1.2.3",
            "host:0",
            "localhost:10.0",
            "tcp/foo:0",
            ":1/2",
            ":1\n",
            ":１２",
            ":123456",
        ] {
            assert_eq!(allow_display(display, "x11", false), Err(NO_DESKTOP.into()));
        }
    }

    #[test]
    fn validate_proc_identity_without_interpreting_process_name() {
        let stat = format!(
            "99 (strange ) {}\n) S {} 8589934592 200 300",
            "x",
            "0 ".repeat(18)
        );
        assert_eq!(birth_time(&stat), Some(8589934592));
        for malformed in ["no delimiter", "(bad) Z", "()", "12 (x) 99"] {
            assert_eq!(birth_time(malformed), None);
        }
        for (credentials, cap, expected) in [
            ("900 900 900 900", "0000000000000000", Some(900)),
            ("900 900 900 900", "0000000000000001", None),
            ("900 900 900 900", "invalid", None),
            ("900 900 900", "0", None),
            ("900 901 900 900", "0", None),
            ("0 0 0 0", "0", None),
        ] {
            let status = format!("Name:\ttest\nUid:\t{credentials}\nCapEff:\t{cap}\n");
            assert_eq!(unprivileged_uid(&status), expected);
        }
        assert_eq!(process_generation(0), None);
        assert_eq!(process_generation(std::process::id()), None);
    }

    #[test]
    fn allowlist_rejects_untrusted_paths_and_permissions() {
        let verify = |p: &str, uid, mode| {
            trusted_image(Path::new(p), Path::new("/opt/okno"), uid, mode, 500)
        };
        assert!(verify("/usr/bin/xed", 0, 0o755));
        assert!(verify("/usr/bin/kwrite", 0, 0o755));
        assert!(verify("/opt/okno/okno-fixture", 500, 0o755));
        assert!(!verify("/usr/bin/xed", 500, 0o755));
        assert!(!verify("/usr/bin/kwrite", 0, 0o775));
        assert!(!verify("/usr/bin/gedit", 0, 0o4755));
        assert!(!verify("/usr/bin/bash", 0, 0o755));
        assert!(!verify("/opt/okno/okno-fixture", 501, 0o755));
        assert!(!verify("/tmp/okno-fixture", 500, 0o755));
        assert!(!verify("/opt/okno/okno-fixture-wrapper", 500, 0o755));
        assert!(!verify("/tmp/gedit", 0, 0o755));
    }

    #[test]
    fn editor_launcher_only_exposes_existing_allowlist() {
        assert_eq!(EditorKind::ALL.len(), 2);
        for (kind, path, label) in [
            (EditorKind::Xed, "/usr/bin/xed", "Xed"),
            (EditorKind::KWrite, "/usr/bin/kwrite", "KWrite"),
        ] {
            assert_eq!(kind.program(), Path::new(path));
            assert_eq!(kind.label(), label);
            assert!(trusted_image(
                kind.program(),
                Path::new("/opt/okno"),
                0,
                0o755,
                500
            ));
        }
    }

    #[test]
    fn bounds_checked_before_pixel_conversion() {
        assert!(valid_size(4096, 4096));
        assert!(!valid_size(4096, 4097));
        assert!(!valid_size(0, 200));
        assert!(!valid_size(32768, 1));
        assert!(window_id(0).is_err());
        assert!(window_id(1).is_err());
        assert!(window_id(u32::MAX as u64 + 1).is_err());
        assert_eq!(window_id(0x200042), Ok(0x200042));
        let le = decode_image(
            2,
            1,
            ImageOrder::LSB_FIRST,
            false,
            vec![8, 24, 112, 0, 9, 55, 121, 15],
        )
        .unwrap();
        let be = decode_image(
            2,
            1,
            ImageOrder::MSB_FIRST,
            false,
            vec![0, 112, 24, 8, 15, 121, 55, 9],
        )
        .unwrap();
        assert_eq!(le.rgba, [112, 24, 8, 255, 121, 55, 9, 255]);
        assert_eq!(le, be);
        assert!(le.valid());
        let alpha = decode_image(
            2,
            1,
            ImageOrder::LSB_FIRST,
            true,
            vec![110, 71, 180, 0, 20, 120, 56, 128],
        )
        .unwrap();
        assert_eq!(alpha.rgba, [24, 24, 24, 255, 68, 132, 32, 255]);
        assert!(decode_image(1, 1, ImageOrder::MSB_FIRST, false, vec![0; 3]).is_err());
        assert!(decode_image(1, 1, ImageOrder::from(2), false, vec![0; 4]).is_err());
        assert!(decode_image(u32::MAX, u32::MAX, ImageOrder::LSB_FIRST, false, vec![]).is_err());
    }

    // Only for the private GTK fixtures in a fresh Xvfb + D-Bus session.
    // The test runner must explicitly supply both isolated fixture PIDs.
    #[test]
    #[ignore = "requires two isolated okno-fixture processes on a private Xvfb display"]
    fn isolated_x11_fixture() {
        assert_eq!(std::env::var("OKNO_LINUX_FIXTURE_X11").as_deref(), Ok("1"));
        let find = |var: &str, title: &str| {
            let pid = std::env::var(var).unwrap().parse::<u32>().unwrap();
            let exe = fs::read_link(format!("/proc/{pid}/exe")).unwrap();
            assert_eq!(exe.file_name().unwrap(), "okno-fixture");
            let list = list_targets().expect("list while in Xvfb");
            let t = list
                .into_iter()
                .find(|t| t.pid == pid && t.title == title)
                .expect("verified synthetic GTK editor must be listed");
            assert_eq!(inspect(t.id).unwrap(), t);
            assert_eq!((t.width, t.height), (480, 300));
            t
        };
        let display = std::env::var("DISPLAY").unwrap();
        let display = display.strip_prefix(':').unwrap().parse::<u32>().unwrap();
        let lock = fs::read_to_string(format!("/tmp/.X{display}-lock")).unwrap();
        let server = lock.trim().parse::<u32>().unwrap();
        let server_path = fs::read_link(format!("/proc/{server}/exe")).unwrap();
        assert_eq!(server_path.file_name().unwrap(), "Xvfb");
        let first = find("OKNO_LINUX_FIXTURE_PID", "Okno Fixture");
        let second = find("OKNO_LINUX_SECOND_PID", "Okno Fixture 2");
        assert_ne!(first.id, second.id);
        assert_ne!(first.pid, second.pid);
        let x = X::connect().unwrap();
        assert!(inspect(x.root.into()).is_err());
        let mut wrong = first.clone();
        wrong.generation += 1;
        assert!(capture(&wrong).is_err());
        let mut wrong = first.clone();
        wrong.width += 1;
        assert!(capture(&wrong).is_err());

        let run = |t: &Target, action: Action| -> Fallible<()> {
            let mut session = Session::new();
            let preview = capture(t)?;
            assert!(preview.valid());
            assert!(
                preview
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] != preview.rgba[0]),
                "uniform capture is not a usable preview"
            );
            let proposal = session.propose(t, &preview, action.clone())?;
            if let Action::Click { x, y } = action {
                check_click_fresh(&preview, &capture(t)?, x, y)?;
            }
            let a = session.confirm(proposal, &inspect(t.id)?)?;
            let result = execute(t, &a);
            assert!(execute(t, &a).is_err(), "replay must be refused");
            result
        };
        let text = Action::TypeText("Привет, Окно!".into());
        let button = Action::Click { x: 240, y: 218 };
        match std::env::var("OKNO_LINUX_FIXTURE_MODE").unwrap().as_str() {
            "main" => {
                x.focused(&first).expect("first fixture focused");
                capture(&first).unwrap();
                release_preview();
                assert!(
                    execute(&first, &text).is_err(),
                    "Stop must revoke native preview"
                );
                run(&first, text).expect("Unicode literal");
                run(&first, button).expect("button action");
                assert!(run(&first, Action::Click { x: 20, y: 12 }).is_err());
                assert!(run(&first, Action::Click { x: 480, y: 50 }).is_err());
            }
            "mutations" => {
                // Only on a private, unmanaged Xvfb with our own fixture. A
                // resized-then-restored target must not reuse the old approval.
                use x11rb::protocol::xproto::{ConfigureWindowAux, CreateWindowAux};
                assert!(x
                    .words(x.root, b"_NET_CLIENT_LIST", AtomEnum::WINDOW)
                    .unwrap()
                    .is_none());
                x.focused(&first).unwrap();
                let w = window_id(first.id).unwrap();
                let _ = capture(&first).unwrap();
                for width in [first.width + 40, first.width] {
                    x.c.configure_window(w, &ConfigureWindowAux::new().width(width))
                        .unwrap()
                        .check()
                        .unwrap();
                }
                assert_eq!(inspect(first.id).unwrap(), first);
                assert!(execute(&first, &text).is_err(), "reused geometry must fail");
                let child = x.c.generate_id().unwrap();
                x.c.create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    child,
                    w,
                    1,
                    1,
                    8,
                    8,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &CreateWindowAux::new(),
                )
                .unwrap()
                .check()
                .unwrap();
                assert!(
                    capture(&first).is_err(),
                    "foreign embedded child's pixels must never be returned"
                );
                x.c.destroy_window(child).unwrap().check().unwrap();
                let _ = capture(&first).unwrap();
                let (epoch, pending) = take_preview().unwrap();
                release_preview();
                assert!(
                    publish_preview(epoch, pending.unwrap()).is_err(),
                    "Stop beats late result"
                );
                assert!(execute(&first, &text).is_err());
            }
            "readonly" => {
                x.focused(&second).expect("second fixture focused");
                assert!(
                    run(&second, text).is_err(),
                    "read-only must not be editable"
                );
            }
            "overlap" => {
                use std::hash::{DefaultHasher, Hash, Hasher};
                x.focused(&second).expect("second fixture focused");
                let frame = capture(&first).unwrap();
                let mut h = DefaultHasher::new();
                frame.rgba.hash(&mut h);
                println!("FixtureDigest {}", h.finish());
            }
            "wrongfocus" => {
                x.focused(&second).expect("second fixture focused");
                capture(&first).unwrap();
                assert_eq!(execute(&first, &text), Err(NOT_FOCUSED.into()));
            }
            "nocomposite" => assert_eq!(capture(&first), Err(COMPOSITE.into())),
            "noatspi" => {
                x.focused(&first).expect("first fixture focused");
                assert!(
                    run(&first, text).is_err(),
                    "no global fallback when AT-SPI unavailable"
                );
            }
            _ => panic!("missing isolated fixture mode"),
        }
    }
}
