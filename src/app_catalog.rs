//! First-stage app navigation: open one built-in editor or activate one
//! already verified editor window. No capture, input, launch paths, document
//! arguments, shell, text parser, or provider commands. This module owns only
//! local consent and app identities; the OS adapter owns native provenance.
//! One foreground UI gesture may confirm exactly one reviewed request.
use crate::{core::check_target, types::Target};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

const TTL: Duration = Duration::from_secs(15);
const UNSUPPORTED: &str = "Приложение не поддерживается в этом сеансе.";
const CHANGED: &str = "Приложение или окно изменилось. Выберите его заново.";
const EXPIRED: &str = "Подтверждение устарело. Повторите выбор.";
const NO_PENDING: &str = "Нет действия для подтверждения.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Host {
    Linux,
    Windows,
}

impl Host {
    pub(crate) const fn current() -> Self {
        match (cfg!(target_os = "linux"), cfg!(target_os = "windows")) {
            (true, false) => Self::Linux,
            (false, true) => Self::Windows,
            _ => panic!("unsupported desktop host"),
        }
    }
}

/// Stable source-level identities. No conversion from chat text, paths,
/// display titles, API responses, command lines or persistent permissions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AppId {
    Xed,
    KWrite,
    Notepad,
}

impl AppId {
    /// This is a fixed allowlist, NOT a report of installed applications.
    /// The caller must filter through its verified OS adapter.
    pub(crate) const fn for_host(host: Host) -> &'static [Self] {
        match host {
            Host::Linux => &[Self::Xed, Self::KWrite],
            Host::Windows => &[Self::Notepad],
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Xed => "Xed",
            Self::KWrite => "KWrite",
            Self::Notepad => "Блокнот",
        }
    }
}

/// No mutable references to the observed window are exposed. A title alone
/// is never an identifier. A native adapter must establish app ownership and
/// a same-user, non-protected top-level window BEFORE creating this value.
/// This constructor checks shape only; it is not itself a native proof.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct AppWindow {
    app: AppId,
    target: Target,
}

impl AppWindow {
    pub(crate) fn new(app: AppId, verified_target: Target) -> Result<Self, String> {
        check_target(&verified_target)?;
        Ok(Self {
            app,
            target: verified_target,
        })
    }

    pub(crate) fn app(&self) -> AppId {
        self.app
    }

    /// The native adapter rechecks this exact identity, generation, title
    /// and dimensions. Never look up another window by title as a fallback.
    pub(crate) fn target(&self) -> &Target {
        &self.target
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum Request {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Open(AppId),
    Switch(AppWindow),
}

impl Request {
    pub(crate) fn app(&self) -> AppId {
        match self {
            Self::Open(app) => *app,
            Self::Switch(window) => window.app(),
        }
    }

    /// Show the exact app to approve; for Switch also display the verified
    /// window title separately using AppWindow::target(). UI may also show
    /// a non-sensitive discriminator when there are two identical titles.
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Open(app) => format!("Открыть {}", app.label()),
            Self::Switch(window) => format!("Переключиться в {}", window.app().label()),
        }
    }
}

#[derive(Clone, Copy)]
struct Stamp {
    monotonic: Instant,
    wall: SystemTime,
}

impl Stamp {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn fresh_at(self, now: Self) -> bool {
        // Clock rewinds invalidate, and on platforms where monotonic time
        // pauses during suspend a wall-clock jump still invalidates.
        matches!(now.monotonic.checked_duration_since(self.monotonic), Some(d) if d < TTL)
            && matches!(now.wall.duration_since(self.wall), Ok(d) if d < TTL)
    }
}

struct Pending {
    id: u64,
    request: Request,
    issued: Stamp,
}

fn next_id() -> Result<u64, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut id = NEXT.load(Ordering::Relaxed);
    loop {
        let next = id
            .checked_add(1)
            .ok_or("Перезапустите приложение, чтобы продолжить.")?;
        match NEXT.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Ok(id),
            Err(current) => id = current,
        }
    }
}

/// No permission carries into another UI launch, mode or selection. The
/// owner calls stop on cancel, loss of the control context, or app changes.
/// The Rc marker has no runtime allocation and rules out transferring this
/// session, or a grant derived from it, to a background worker.
pub(crate) struct Session {
    host: Host,
    pending: Option<Pending>,
    foreground_only: PhantomData<Rc<()>>,
}

impl Session {
    pub(crate) fn new(host: Host) -> Self {
        Self {
            host,
            pending: None,
            foreground_only: PhantomData,
        }
    }

    /// UI-only, with an explicit human choice from the verified catalogue.
    /// Preparing or replacing a request has no native side effects.
    pub(crate) fn propose(&mut self, request: Request) -> Result<u64, String> {
        self.propose_at(request, Stamp::now())
    }

    fn propose_at(&mut self, request: Request, issued: Stamp) -> Result<u64, String> {
        self.stop();
        if !AppId::for_host(self.host).contains(&request.app()) {
            return Err(UNSUPPORTED.into());
        }
        let id = next_id()?;
        self.pending = Some(Pending {
            id,
            request,
            issued,
        });
        Ok(id)
    }

    /// Display only. The caller must not perform an app operation from this
    /// view. Displaying an expired ticket cannot revive it.
    pub(crate) fn pending(&self) -> Option<(u64, &Request)> {
        let p = self.pending.as_ref()?;
        p.issued
            .fresh_at(Stamp::now())
            .then_some((p.id, &p.request))
    }

    pub(crate) fn stop(&mut self) {
        self.pending = None;
    }

    /// Consume first, even on failure. Only call from a human confirmation.
    /// The recheck callback must do read-only native verification. Return the
    /// fresh exact same allowlisted app/request; missing, different, protected,
    /// or ambiguous targets return an error. Recheck is not itself permission
    /// to launch or change focus.
    pub(crate) fn confirm(
        &mut self,
        id: u64,
        recheck: impl FnOnce(&Request) -> Result<Request, String>,
    ) -> Result<Grant<'_>, String> {
        self.confirm_at(id, Stamp::now, recheck)
    }

    fn confirm_at(
        &mut self,
        id: u64,
        mut clock: impl FnMut() -> Stamp,
        recheck: impl FnOnce(&Request) -> Result<Request, String>,
    ) -> Result<Grant<'_>, String> {
        let pending = self.pending.take().ok_or(NO_PENDING)?;
        if id != pending.id {
            return Err(CHANGED.into());
        }
        if !pending.issued.fresh_at(clock()) {
            return Err(EXPIRED.into());
        }
        if recheck(&pending.request)? != pending.request {
            return Err(CHANGED.into());
        }
        if !pending.issued.fresh_at(clock()) {
            return Err(EXPIRED.into());
        }
        Ok(Grant {
            request: pending.request,
            issued: pending.issued,
            _session: PhantomData,
        })
    }
}

/// Kept only on the originating UI call stack, never stored or queued. No
/// Clone, serde, conversion to action approval or direct native dispatch.
#[must_use]
pub(crate) struct Grant<'a> {
    request: Request,
    issued: Stamp,
    _session: PhantomData<&'a mut Session>,
}

impl Grant<'_> {
    /// Immediately call the native adapter once; it must verify the exact
    /// same app/target at the point of use and honor the window manager's
    /// policy. No fallback launch, input, auto-capture or automatic retries.
    pub(crate) fn dispatch<T>(
        self,
        perform: impl FnOnce(&Request) -> Result<T, String>,
    ) -> Result<T, String> {
        self.dispatch_at(Stamp::now(), perform)
    }

    fn dispatch_at<T>(
        self,
        now: Stamp,
        perform: impl FnOnce(&Request) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.issued.fresh_at(now) {
            return Err(EXPIRED.into());
        }
        perform(&self.request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_target() -> Target {
        Target {
            id: 700,
            pid: 88,
            generation: 998,
            title: "Тестовое окно".into(),
            width: 800,
            height: 600,
        }
    }

    fn stationary() -> Request {
        Request::Switch(AppWindow::new(AppId::Xed, synthetic_target()).unwrap())
    }

    fn verified(request: &Request) -> Result<Request, String> {
        // The only mock native adapter: it touches no OS windows or processes.
        Ok(request.clone())
    }

    fn unavailable(_: &Request) -> Result<Request, String> {
        Err("Нативная проверка не подтвердила окно.".into())
    }

    fn do_not_verify(_: &Request) -> Result<Request, String> {
        panic!("no native operation should be reached here")
    }

    fn shifted(base: Stamp, monotonic_ms: i32, wall_ms: i32) -> Stamp {
        let a = Duration::from_millis(u64::from(monotonic_ms.unsigned_abs()));
        let b = Duration::from_millis(u64::from(wall_ms.unsigned_abs()));
        Stamp {
            monotonic: if monotonic_ms < 0 {
                base.monotonic - a
            } else {
                base.monotonic + a
            },
            wall: if wall_ms < 0 {
                base.wall - b
            } else {
                base.wall + b
            },
        }
    }

    #[test]
    fn exact_os_specific_catalogue_is_small() {
        assert_eq!(AppId::for_host(Host::Linux), [AppId::Xed, AppId::KWrite]);
        assert_eq!(AppId::for_host(Host::Windows), [AppId::Notepad]);
        assert_eq!(AppId::Xed.label(), "Xed");
        assert_eq!(AppId::KWrite.label(), "KWrite");
        assert_eq!(AppId::Notepad.label(), "Блокнот");
        assert!(AppId::for_host(Host::current()).len() <= 2);
    }

    #[test]
    fn invalid_native_identity_never_becomes_a_candidate() {
        let mut target = synthetic_target();
        target.generation = 0;
        assert!(AppWindow::new(AppId::Xed, target).is_err());
        let mut target = synthetic_target();
        target.id = 0;
        assert!(AppWindow::new(AppId::Xed, target).is_err());
        let mut target = synthetic_target();
        target.pid = 0;
        assert!(AppWindow::new(AppId::Xed, target).is_err());
        let mut target = synthetic_target();
        target.title = "Broken\u{202e}name".into();
        assert!(AppWindow::new(AppId::Xed, target).is_err());
        let mut target = synthetic_target();
        target.height = 0;
        assert!(AppWindow::new(AppId::Xed, target).is_err());
    }

    #[test]
    fn platform_mismatch_revokes_even_a_previous_valid_proposal() {
        let mut s = Session::new(Host::Windows);
        let id = s.propose(Request::Open(AppId::Notepad)).unwrap();
        assert!(s.propose(Request::Open(AppId::KWrite)).is_err());
        assert!(s.pending().is_none());
        assert_eq!(s.confirm(id, do_not_verify).err().unwrap(), NO_PENDING);
        assert!(s.propose(stationary()).is_err());
    }

    #[test]
    fn explicit_labelled_open_dispatches_once_only_after_verification() {
        let mut s = Session::new(Host::Linux);
        let request = Request::Open(AppId::KWrite);
        let id = s.propose(request.clone()).unwrap();
        let (shown, reviewed) = s.pending().unwrap();
        assert_eq!(shown, id);
        assert!(reviewed == &request);
        assert_eq!(reviewed.label(), "Открыть KWrite");
        let dispatched = s
            .confirm(id, |approved| {
                assert!(approved == &request);
                verified(approved)
            })
            .unwrap()
            .dispatch(|approved| {
                assert!(matches!(approved, Request::Open(AppId::KWrite)));
                Ok(7)
            })
            .unwrap();
        assert_eq!(dispatched, 7);
        assert!(s.pending().is_none());
        assert_eq!(s.confirm(id, do_not_verify).err().unwrap(), NO_PENDING);
    }

    #[test]
    fn switch_carries_the_exact_immutable_target() {
        let mut s = Session::new(Host::Linux);
        let request = stationary();
        let id = s.propose(request.clone()).unwrap();
        assert_eq!(s.pending().unwrap().1.label(), "Переключиться в Xed");
        s.confirm(id, verified)
            .unwrap()
            .dispatch(|approved| {
                let Request::Switch(window) = approved else {
                    panic!("switch cannot silently turn into opening");
                };
                assert_eq!(window.app(), AppId::Xed);
                assert_eq!(window.target(), &synthetic_target());
                Ok(())
            })
            .unwrap();
        assert!(s.pending().is_none());
    }

    #[test]
    fn swap_application_verb_process_generation_and_window_shape_are_refused() {
        let mut variants = vec![Request::Open(AppId::Xed)];
        variants.push(Request::Switch(
            AppWindow::new(AppId::KWrite, synthetic_target()).unwrap(),
        ));
        let edits: [fn(&mut Target); 6] = [
            |t| t.pid += 1,
            |t| t.id += 1,
            |t| t.generation += 1,
            |t| t.width += 1,
            |t| t.height += 1,
            |t| t.title.push('!'),
        ];
        for edit in edits {
            let mut fresh = synthetic_target();
            edit(&mut fresh);
            variants.push(Request::Switch(AppWindow::new(AppId::Xed, fresh).unwrap()));
        }
        let mut s = Session::new(Host::Linux);
        for fresh in variants {
            let id = s.propose(stationary()).unwrap();
            assert_eq!(s.confirm(id, |_| Ok(fresh)).err().unwrap(), CHANGED);
            assert!(s.pending().is_none());
            assert!(s.confirm(id, do_not_verify).is_err());
        }
    }

    #[test]
    fn stop_and_mismatched_ticket_disarm_before_touching_native() {
        let mut a = Session::new(Host::Linux);
        let mut b = Session::new(Host::Linux);
        let a_id = a.propose(stationary()).unwrap();
        let b_id = b.propose(stationary()).unwrap();
        assert_ne!(a_id, b_id);
        assert_eq!(b.confirm(a_id, do_not_verify).err().unwrap(), CHANGED);
        assert_eq!(b.confirm(b_id, do_not_verify).err().unwrap(), NO_PENDING);
        assert!(a.pending().is_some());
        a.stop();
        a.stop();
        assert_eq!(a.confirm(a_id, do_not_verify).err().unwrap(), NO_PENDING);
    }

    #[test]
    fn backend_denial_or_os_activation_refusal_never_retries() {
        let mut s = Session::new(Host::Linux);
        let first = s.propose(stationary()).unwrap();
        assert!(s.confirm(first, unavailable).is_err());
        assert!(s.confirm(first, do_not_verify).is_err());
        let second = s.propose(stationary()).unwrap();
        let result = s.confirm(second, verified).unwrap().dispatch(|r| {
            assert!(matches!(r, Request::Switch(_)));
            Err::<(), _>("Операционная система запретила переключение.".into())
        });
        assert!(result.unwrap_err().contains("запретила"));
        assert!(s.confirm(second, do_not_verify).is_err());
    }

    #[test]
    fn both_clocks_and_each_bound_are_enforced_before_and_after_recheck() {
        let base = Stamp::now();
        let mut s = Session::new(Host::Linux);
        for (monotonic, wall) in [(15_000, 1), (12, 15_000), (-1, 200), (200, -1)] {
            let id = s.propose_at(stationary(), base).unwrap();
            assert_eq!(
                s.confirm_at(id, || shifted(base, monotonic, wall), do_not_verify)
                    .err()
                    .unwrap(),
                EXPIRED
            );
        }
        let id = s.propose_at(stationary(), base).unwrap();
        let mut ticks = [shifted(base, 14_999, 14_999), shifted(base, 14_999, 15_000)].into_iter();
        assert_eq!(
            s.confirm_at(id, || ticks.next().unwrap(), verified)
                .err()
                .unwrap(),
            EXPIRED
        );
    }

    #[test]
    fn grant_cannot_be_used_after_expiry_or_after_it_is_dropped() {
        let base = Stamp::now();
        let mut s = Session::new(Host::Linux);
        let id = s.propose_at(stationary(), base).unwrap();
        let grant = s.confirm_at(id, || base, verified).unwrap();
        assert_eq!(
            grant
                .dispatch_at(shifted(base, 15_000, 15_000), do_not_verify)
                .err()
                .unwrap(),
            EXPIRED
        );
        assert!(s.confirm(id, do_not_verify).is_err());

        let id = s.propose(Request::Open(AppId::Xed)).unwrap();
        drop(s.confirm(id, verified).unwrap());
        assert!(s.confirm(id, do_not_verify).is_err());
    }
}
