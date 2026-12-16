//! One opt-in live frame from one chosen X11 editor. Nothing here selects an
//! editor, grants input, touches the manual preview witness or retains pixels.
use super::{navigation_app, unprivileged_uid, window_id, x_error, Fallible, X};
use crate::{
    live_preview::{check_source, Permit},
    types::{Frame, Target},
};
use std::fs;
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, MapState,
            Window, WindowClass,
        },
        Event,
    },
};

const LOST: &str =
    "Просмотр остановлен: окно skyfade или выбранный редактор сменили фокус и рабочую область.";
const NOT_EDITOR: &str = "Живой просмотр доступен только в обычном Xed или KWrite.";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    editor: Window,
    panel: Window,
    workspace: u32,
}

impl Scope {
    fn observe(x: &X, target: &Target) -> Fallible<Self> {
        let panel = x.activation_source().map_err(|_| LOST)?;
        let editor = window_id(target.id)?;
        let clients = x
            .words(x.root, b"_NET_CLIENT_LIST", AtomEnum::WINDOW)?
            .ok_or(LOST)?;
        if panel == editor || !clients.contains(&panel) || !clients.contains(&editor) {
            return Err(LOST.into());
        }
        let workspace = x
            .workspace(x.root, b"_NET_CURRENT_DESKTOP")
            .map_err(|_| LOST)?;
        if x.workspace(panel, b"_NET_WM_DESKTOP").map_err(|_| LOST)? != workspace
            || x.workspace(editor, b"_NET_WM_DESKTOP").map_err(|_| LOST)? != workspace
        {
            return Err(LOST.into());
        }
        let state =
            x.c.get_window_attributes(panel)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?;
        if state.map_state != MapState::VIEWABLE
            || state.override_redirect
            || state.class != WindowClass::INPUT_OUTPUT
        {
            return Err(LOST.into());
        }
        if let Some(states) = x.words(panel, b"_NET_WM_STATE", AtomEnum::ATOM)? {
            if states.contains(&x.atom(b"_NET_WM_STATE_HIDDEN")?) {
                return Err(LOST.into());
            }
        }
        Ok(Self {
            editor,
            panel,
            workspace,
        })
    }
}

// One dedicated X11 connection, no standing window selection or input
// subscription. Only metadata changes during THIS capture can revoke it.
struct ReadWatch<'a> {
    x: &'a X,
    scope: Scope,
    properties: [Atom; 6],
}
impl<'a> ReadWatch<'a> {
    fn begin(x: &'a X, scope: Scope, target: &Target, permit: &Permit) -> Fallible<Self> {
        let properties = [
            x.atom(b"_NET_WM_DESKTOP")?,
            x.atom(b"_NET_WM_NAME")?,
            x.atom(b"WM_NAME")?,
            x.atom(b"_NET_WM_PID")?,
            x.atom(b"_NET_WM_STATE")?,
            x.atom(b"WM_TRANSIENT_FOR")?,
        ];
        let watch = Self {
            x,
            scope,
            properties,
        };
        watch.subscribe(
            scope.panel,
            EventMask::FOCUS_CHANGE | EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY,
        )?;

        // Subscribe ancestors before enumerating children so an embedded
        // foreign client cannot appear and disappear unnoticed during read.
        // No root subscription and no key/button/motion listeners.
        let mut pending = vec![scope.editor];
        let mut remaining = 128usize;
        while let Some(w) = pending.pop() {
            permit.check_target(target)?;
            if x.pid(w)? != target.pid {
                return Err(NOT_EDITOR.into());
            }
            let mut mask = EventMask::STRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_NOTIFY;
            if w == scope.editor {
                mask |= EventMask::PROPERTY_CHANGE;
            }
            watch.subscribe(w, mask)?;
            let nodes =
                x.c.query_tree(w)
                    .map_err(x_error)?
                    .reply()
                    .map_err(x_error)?
                    .children;
            remaining = remaining.checked_sub(nodes.len()).ok_or(NOT_EDITOR)?;
            pending.extend(nodes);
        }
        watch.check(target, permit)?;
        Ok(watch)
    }

    fn subscribe(&self, w: Window, mask: EventMask) -> Fallible<()> {
        self.x
            .c
            .change_window_attributes(w, &ChangeWindowAttributesAux::new().event_mask(mask))
            .map_err(x_error)?
            .check()
            .map_err(x_error)
    }

    fn check(&self, target: &Target, permit: &Permit) -> Fallible<()> {
        permit.check_target(target)?;
        if Scope::observe(self.x, target)? != self.scope {
            return Err(LOST.into());
        }
        // Scope::observe is a round trip, so events from before that reply
        // are now available. If activity keeps the queue busy, fail closed.
        for _ in 0..64 {
            match self.x.c.poll_for_event().map_err(x_error)? {
                None => return permit.check_target(target),
                Some(Event::PropertyNotify(e)) if !self.properties.contains(&e.atom) => {}
                _ => return Err(LOST.into()),
            }
        }
        Err(LOST.into())
    }
}

/// One memory-only raw frame for the live governor. The permit is bound to
/// this exact target and cannot be reused. The caller owns 4FPS/backpressure,
/// the visible sharing indicator and all UI-side disposal.
pub(crate) fn capture_live(target: &Target, permit: &Permit) -> Fallible<Frame> {
    permit.begin_capture(target)?;
    check_source(target)?;
    if unprivileged_uid(&fs::read_to_string("/proc/self/status").map_err(|_| NOT_EDITOR)?).is_none()
    {
        return Err(NOT_EDITOR.into());
    }
    // The test fixture and program aliases are intentionally not permitted.
    let exe = fs::read_link(format!("/proc/{}/exe", target.pid)).map_err(|_| NOT_EDITOR)?;
    if navigation_app(&exe).is_none() {
        return Err(NOT_EDITOR.into());
    }

    permit.check_target(target)?;
    let x = X::connect()?;
    let scope = Scope::observe(&x, target)?;
    x.check(target)?;
    let watch = ReadWatch::begin(&x, scope, target, permit)?;
    let frame = x.pixels_guarded(target, |around_pixel_read| {
        if around_pixel_read {
            watch.check(target, permit)
        } else {
            permit.check_target(target)
        }
    })?;
    if !frame.valid() || (frame.width, frame.height) != (target.width, target.height) {
        return Err(NOT_EDITOR.into());
    }
    watch.check(target, permit)?;
    Ok(frame)
}
