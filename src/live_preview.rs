//! User-started, local-only observation of one supported editor.
//!
//! The visible UI drives every sample. No timer/thread can initiate another
//! sample without a fresh foreground UI tick, and a stopped lease cannot
//! resume. Native capture owns the app/window identity and visibility checks.
//! This module does not produce action witnesses, export frames, use a model,
//! probe audio, read the desktop/root, write files, or change global input.
use crate::{
    core::check_target,
    types::{Frame, Target},
};
use std::{
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(crate) const MAX_SOURCE_PIXELS: usize = 2_073_600;
pub(crate) const MAX_SOURCE_SIDE: u32 = 4096;
const MAX_DISPLAY_WIDTH: usize = 960;
const MAX_DISPLAY_HEIGHT: usize = 640;
const PERIOD: Duration = Duration::from_millis(250);
const SAMPLE_BUDGET: Duration = Duration::from_millis(650);
const SESSION_BUDGET: Duration = Duration::from_secs(60);
const CANCELLED: &str = "Просмотр остановлен.";
const CLOSED: &str = "Просмотр завершён. Откройте приложение заново.";
const BUSY: &str = "Предыдущий кадр ещё завершается. Запустите просмотр снова чуть позже.";
const INACTIVE: &str = "Запустите просмотр из видимой панели skyfade в фокусе.";

pub(crate) fn check_source(target: &Target) -> Result<(), String> {
    check_target(target)?;
    let pixels = u64::from(target.width) * u64::from(target.height);
    if pixels > MAX_SOURCE_PIXELS as u64 || target.width.max(target.height) > MAX_SOURCE_SIDE {
        return Err(
            "Уменьшите окно редактора для живого просмотра (до 2 073 600 пикселей).".into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StopReason {
    HiddenOrUnfocused,
    SourceChanged,
    SessionExpired,
    CaptureExpired,
    WorkerBusy,
    WorkerUnavailable,
    CaptureFailed,
    InvalidFrame,
}

impl StopReason {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::HiddenOrUnfocused => {
                "Просмотр остановлен: skyfade не в фокусе или панель скрыта."
            }
            Self::SourceChanged => "Просмотр остановлен: выбранное окно изменилось.",
            Self::SessionExpired => "Просмотр остановлен через минуту. Его можно включить снова.",
            Self::CaptureExpired => "Редактор не успел отдать кадр. Просмотр остановлен.",
            Self::WorkerBusy => BUSY,
            Self::WorkerUnavailable => "Не удалось запустить просмотр.",
            Self::CaptureFailed => {
                "Не удалось получить кадр выбранного редактора. Просмотр остановлен."
            }
            Self::InvalidFrame => "Получен неверный размер или формат кадра. Просмотр остановлен.",
        }
    }
}

#[derive(Clone, Copy)]
struct Stamp {
    mono: Instant,
    wall: SystemTime,
}

impl Stamp {
    fn now() -> Self {
        Self {
            mono: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn remaining(self, now: Self, budget: Duration) -> Option<Duration> {
        // Monotonic time is the rate clock; wall time also covers suspend.
        // A backward time step or an exactly reached expiry fails closed.
        let elapsed = now
            .mono
            .checked_duration_since(self.mono)?
            .max(now.wall.duration_since(self.wall).ok()?);
        budget.checked_sub(elapsed).filter(|left| !left.is_zero())
    }
}

/// A single sample's revocation guard. The native backend checks it before
/// handing data to any OS capture API, after the API returns, and before
/// returning the scoped image. Cloning cannot prolong this deadline.
#[derive(Clone)]
pub(crate) struct Permit {
    revoked: Arc<AtomicBool>,
    claimed: Arc<AtomicBool>,
    expected: Arc<Target>,
    sample: Stamp,
    session: Stamp,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    deadline: Instant,
}

impl Permit {
    pub(crate) fn check(&self) -> Result<(), String> {
        self.remaining().map(|_| ()).ok_or_else(|| CANCELLED.into())
    }

    /// One native entry per sample. Cloned permits share both revocation
    /// and the claim bit. A different target is never a substitute.
    pub(crate) fn begin_capture(&self, target: &Target) -> Result<(), String> {
        self.check_target(target)?;
        self.claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| CANCELLED)?;
        self.check_target(target)
    }

    pub(crate) fn check_target(&self, target: &Target) -> Result<(), String> {
        if self.expected.as_ref() != target {
            return Err(StopReason::SourceChanged.label().into());
        }
        self.check()
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.remaining_at(Stamp::now())
    }

    /// The absolute monotonic upper bound for OS helpers that require one.
    /// Always use check() as well for explicit cancel and wall-time expiry.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    fn remaining_at(&self, now: Stamp) -> Option<Duration> {
        if self.revoked.load(Ordering::Acquire) {
            return None;
        }
        let sample = self.sample.remaining(now, SAMPLE_BUDGET)?;
        let session = self.session.remaining(now, SESSION_BUDGET)?;
        Some(sample.min(session))
    }
}

/// Ephemeral texture input, deliberately distinct from types::Frame (which
/// may be used for manual action review). Not Clone, serializable or owned
/// by the transcript/network/model. Copy only into the dedicated live texture.
pub(crate) struct PreviewFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl PreviewFrame {
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

pub(crate) struct Tick {
    pub(crate) frame: Option<PreviewFrame>,
    pub(crate) wake_after: Option<Duration>,
    pub(crate) stopped: Option<StopReason>,
}

impl Tick {
    fn new(wake_after: Option<Duration>) -> Self {
        Self {
            frame: None,
            wake_after,
            stopped: None,
        }
    }
}

struct Gate(&'static AtomicBool);
impl Gate {
    fn acquire(slot: &'static AtomicBool) -> Option<Self> {
        slot.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self(slot))
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> Option<u64> {
    let mut current = NEXT_ID.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1)?;
        match NEXT_ID.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Some(id),
            Err(actual) => current = actual,
        }
    }
}

struct Active {
    epoch: u64,
    expected: Arc<Target>,
    session: Stamp,
    next_sample: Instant,
    revoked: Arc<AtomicBool>,
    _gate: Gate,
}

impl Active {
    fn scope(
        &self,
        expected: Option<&Target>,
        allowed: bool,
        now: Stamp,
    ) -> Result<Duration, StopReason> {
        if !allowed {
            return Err(StopReason::HiddenOrUnfocused);
        }
        if expected != Some(self.expected.as_ref()) {
            return Err(StopReason::SourceChanged);
        }
        self.session
            .remaining(now, SESSION_BUDGET)
            .ok_or(StopReason::SessionExpired)
    }

    fn delay(&self, now: Stamp, remaining: Duration) -> Duration {
        self.next_sample
            .saturating_duration_since(now.mono)
            .min(remaining)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.revoked.store(true, Ordering::Release);
    }
}

struct Reply {
    epoch: u64,
    started: Stamp,
    frame: Result<PreviewFrame, StopReason>,
}

struct Flight {
    permit: Permit,
    result: Receiver<Reply>,
}

/// This controller is owned by one visible UI thread. It never gives approval
/// to the native action controller. Starting or ticking it is not an implicit
/// permission to include the image in any other request.
pub(crate) struct LivePreview {
    active: Option<Active>,
    flight: Option<Flight>,
    closed: bool,
    _ui_thread: PhantomData<Rc<()>>,
}

impl Default for LivePreview {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LivePreview {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LivePreview {
    pub(crate) fn new() -> Self {
        Self {
            active: None,
            flight: None,
            closed: false,
            _ui_thread: PhantomData,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// An already-issued native operation might still be unwinding after
    /// user Stop. Refuse immediate manual capture while this is true; do not
    /// queue it to run later without another explicit click.
    pub(crate) fn is_draining(&self) -> bool {
        !self.is_active() && CAPTURING.load(Ordering::Acquire)
    }

    /// Call only from the visible "start live preview" control for a native
    /// verified editor. The existing still-shot/approval state must already
    /// have been invalidated by the UI. Never call on startup or focus regain.
    pub(crate) fn start(&mut self, target: &Target, allowed: bool) -> Result<(), String> {
        self.stop();
        if self.closed {
            return Err(CLOSED.into());
        }
        if !allowed {
            return Err(INACTIVE.into());
        }
        check_source(target)?;
        if CAPTURING.load(Ordering::Acquire) {
            return Err(BUSY.into());
        }
        let gate = Gate::acquire(&ACTIVE).ok_or(BUSY)?;
        let epoch = next_id().ok_or(CLOSED)?;
        let now = Stamp::now();
        self.active = Some(Active {
            epoch,
            expected: Arc::new(target.clone()),
            session: now,
            next_sample: now.mono,
            revoked: Arc::new(AtomicBool::new(false)),
            _gate: gate,
        });
        Ok(())
    }

    /// Atomically revoke any in-flight use first, then drop/discard its
    /// receiver including any unread frames. Clear the UI live texture in the
    /// same event/frame; this is intentionally a separate rendering surface.
    pub(crate) fn stop(&mut self) {
        self.active = None;
        self.flight = None;
    }

    pub(crate) fn shutdown(&mut self) {
        self.closed = true;
        self.stop();
    }

    fn stopped(&mut self, why: StopReason) -> Tick {
        self.stop();
        let mut tick = Tick::new(None);
        tick.stopped = Some(why);
        tick
    }

    /// Called only from the actual UI update loop. Evaluate allowed from the
    /// *current* viewport: visible, not minimized/tray/closing, focused,
    /// preview pane visible, no other job or review. Do not retain frame
    /// results or use the previous texture if this returns stopped.
    pub(crate) fn tick(
        &mut self,
        selected: Option<&Target>,
        allowed: bool,
        capture: impl FnOnce(&Target, &Permit) -> Result<Frame, String> + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> Tick {
        let now = Stamp::now();
        let Some(active) = self.active.as_mut() else {
            return Tick::new(None);
        };
        let remaining = match active.scope(selected, allowed, now) {
            Ok(left) => left,
            Err(why) => return self.stopped(why),
        };

        if let Some(flight) = self.flight.as_ref() {
            let Some(left) = flight.permit.remaining_at(now) else {
                return self.stopped(StopReason::CaptureExpired);
            };
            let reply = match flight.result.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return Tick::new(Some(left)),
                Err(TryRecvError::Disconnected) => {
                    return self.stopped(StopReason::WorkerUnavailable)
                }
            };
            self.flight = None;
            if reply.epoch != active.epoch {
                return self.stopped(StopReason::SourceChanged);
            }
            active.next_sample = next_sample(active.next_sample, reply.started.mono);
            let delay = active.delay(now, remaining);
            let mut tick = Tick::new(Some(delay));
            match reply.frame {
                Ok(frame) => tick.frame = Some(frame),
                Err(why) => return self.stopped(why),
            }
            // Return the latest completed frame; do not produce another in
            // this UI tick or stack up catch-up work after a delayed frame.
            return tick;
        }
        let delay = active.delay(now, remaining);
        if !delay.is_zero() {
            return Tick::new(Some(delay));
        }
        let Some(lease) = Gate::acquire(&CAPTURING) else {
            return self.stopped(StopReason::WorkerBusy);
        };
        let Some(deadline) = now.mono.checked_add(remaining.min(SAMPLE_BUDGET)) else {
            return self.stopped(StopReason::WorkerUnavailable);
        };
        let permit = Permit {
            revoked: active.revoked.clone(),
            claimed: Arc::new(AtomicBool::new(false)),
            expected: active.expected.clone(),
            sample: now,
            session: active.session,
            deadline,
        };
        let worker_permit = permit.clone();
        let expected = active.expected.clone();
        let epoch = active.epoch;
        active.next_sample = next_sample(active.next_sample, now.mono);
        let (sender, result) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("skyfade-local-preview".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let started = Stamp::now();
                let result = sample(expected.as_ref(), &worker_permit, capture);
                // No further native call can be issued by this worker.
                drop(lease);
                if worker_permit.check().is_ok()
                    && sender
                        .try_send(Reply {
                            epoch,
                            started,
                            frame: result,
                        })
                        .is_ok()
                {
                    wake();
                }
            });
        if worker.is_err() {
            return self.stopped(StopReason::WorkerUnavailable);
        }
        self.flight = Some(Flight { permit, result });
        // The worker requests an immediate repaint on completion. The
        // deadline repaint is only a fail-safe if OS capture hangs.
        Tick::new(Some(remaining.min(SAMPLE_BUDGET)))
    }
}

fn next_sample(scheduled: Instant, started: Instant) -> Instant {
    scheduled.max(started.checked_add(PERIOD).unwrap_or(started))
}

fn sample(
    target: &Target,
    permit: &Permit,
    capture: impl FnOnce(&Target, &Permit) -> Result<Frame, String>,
) -> Result<PreviewFrame, StopReason> {
    permit
        .check_target(target)
        .map_err(|_| StopReason::CaptureExpired)?;
    let frame = capture(target, permit).map_err(|_| StopReason::CaptureFailed)?;
    if !permit.claimed.load(Ordering::Acquire) {
        return Err(StopReason::CaptureFailed);
    }
    permit
        .check_target(target)
        .map_err(|_| StopReason::CaptureExpired)?;
    display_frame(target, frame, permit)
}

fn display_frame(
    target: &Target,
    frame: Frame,
    permit: &Permit,
) -> Result<PreviewFrame, StopReason> {
    let (width, height) = (frame.width, frame.height);
    if !frame.valid()
        || (width, height) != (target.width, target.height)
        || check_source(target).is_err()
        || frame.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
    {
        return Err(StopReason::InvalidFrame);
    }
    let (w, h) = (width as usize, height as usize);
    if w <= MAX_DISPLAY_WIDTH && h <= MAX_DISPLAY_HEIGHT {
        return Ok(PreviewFrame {
            width,
            height,
            rgba: frame.rgba,
        });
    }
    let (out_w, out_h) = if MAX_DISPLAY_WIDTH * h <= MAX_DISPLAY_HEIGHT * w {
        (MAX_DISPLAY_WIDTH, (h * MAX_DISPLAY_WIDTH / w).max(1))
    } else {
        ((w * MAX_DISPLAY_HEIGHT / h).max(1), MAX_DISPLAY_HEIGHT)
    };
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(out_w * out_h * 4)
        .map_err(|_| StopReason::InvalidFrame)?;
    for oy in 0..out_h {
        if oy % 16 == 0 {
            permit.check().map_err(|_| StopReason::CaptureExpired)?;
        }
        let y0 = oy * h / out_h;
        let y1 = (oy + 1) * h / out_h;
        for ox in 0..out_w {
            let x0 = ox * w / out_w;
            let x1 = (ox + 1) * w / out_w;
            let mut sum = [0u32; 3];
            for y in y0..y1 {
                let row = &frame.rgba[4 * (y * w + x0)..4 * (y * w + x1)];
                for p in row.as_chunks::<4>().0 {
                    for channel in 0..3 {
                        sum[channel] += u32::from(p[channel]);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            rgba.extend(sum.map(|v| ((v + n / 2) / n) as u8));
            rgba.push(255);
        }
    }
    permit.check().map_err(|_| StopReason::CaptureExpired)?;
    Ok(PreviewFrame {
        width: out_w as u32,
        height: out_h as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Mutex, thread::sleep};

    static SERIAL: Mutex<()> = Mutex::new(());

    fn reset_world() -> std::sync::MutexGuard<'static, ()> {
        let lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        wait_drained();
        assert!(!ACTIVE.load(Ordering::Acquire));
        lock
    }

    fn wait_drained() {
        let until = Instant::now() + Duration::from_secs(3);
        while CAPTURING.load(Ordering::Acquire) && Instant::now() < until {
            sleep(Duration::from_millis(5));
        }
        assert!(!CAPTURING.load(Ordering::Acquire));
    }

    fn source() -> Target {
        Target {
            id: 700,
            pid: 88,
            generation: 998,
            title: "Тестовое окно".into(),
            width: 4,
            height: 3,
        }
    }

    fn frame(target: &Target) -> Frame {
        Frame {
            width: target.width,
            height: target.height,
            rgba: [31, 127, 253, 255].repeat((target.width * target.height) as usize),
        }
    }

    fn permit(target: &Target, stamp: Stamp) -> Permit {
        Permit {
            sample: stamp,
            session: stamp,
            deadline: stamp.mono + SAMPLE_BUDGET,
            expected: Arc::new(target.clone()),
            revoked: Arc::new(AtomicBool::new(false)),
            claimed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn shot(target: &Target, by: &Permit) -> Result<Frame, String> {
        by.begin_capture(target)?;
        Ok(frame(target))
    }

    fn never_capture(_: &Target, _: &Permit) -> Result<Frame, String> {
        panic!("no native capture belongs in this test path")
    }

    fn wait_signal() -> (impl FnOnce() + Send + 'static, Receiver<()>) {
        let (send, receive) = mpsc::sync_channel(1);
        (
            move || {
                let _ = send.try_send(());
            },
            receive,
        )
    }

    fn wait(result: &Receiver<()>) {
        result.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn idle_and_denied_start_never_capture_or_schedule() {
        let _serial = reset_world();
        let mut live = LivePreview::new();
        let t = source();
        for allowed in [false, true] {
            let tick = live.tick(Some(&t), allowed, never_capture, || {});
            assert!(tick.frame.is_none() && tick.wake_after.is_none() && tick.stopped.is_none());
        }
        assert!(live.start(&t, false).is_err());
        assert!(!live.is_active());
        assert!(live.start(&t, true).is_ok());
        // start itself is inert; the actual current UI tick drives the worker.
        assert!(!CAPTURING.load(Ordering::Acquire));
        live.stop();
        assert!(!ACTIVE.load(Ordering::Acquire));
    }

    #[test]
    fn source_caps_and_opaque_preview_shape_are_enforced() {
        let mut t = source();
        t.width = 1920;
        t.height = 1080;
        assert!(check_source(&t).is_ok());
        let p = permit(&t, Stamp::now());
        let f = display_frame(&t, frame(&t), &p).unwrap();
        assert_eq!(f.dimensions(), (960, 540));
        assert_eq!(&f.rgba()[..4], &[31, 127, 253, 255]);
        assert_eq!(f.rgba().len(), 960 * 540 * 4);
        t.width = 1080;
        t.height = 1920;
        let p = permit(&t, Stamp::now());
        let f = display_frame(&t, frame(&t), &p).unwrap();
        assert_eq!(f.dimensions(), (360, 640));
        t.width = 1921;
        t.height = 1080;
        assert!(check_source(&t).is_err());
        t.width = 4097;
        t.height = 1;
        assert!(check_source(&t).is_err());
        t = source();
        let p = permit(&t, Stamp::now());
        let mut f = frame(&t);
        f.rgba[3] = 0;
        assert_eq!(
            display_frame(&t, f, &p).err(),
            Some(StopReason::InvalidFrame)
        );
        t.generation = 0;
        assert!(check_source(&t).is_err());
    }

    #[test]
    fn wrong_target_or_second_native_claim_is_never_valid() {
        let t = source();
        let p = permit(&t, Stamp::now());
        let mut replacement = t.clone();
        replacement.generation += 1;
        assert!(p.begin_capture(&replacement).is_err());
        assert!(p.begin_capture(&t).is_ok());
        assert!(p.clone().begin_capture(&t).is_err());
        assert!(p.check_target(&t).is_ok());
        assert!(p.check_target(&replacement).is_err());
        p.revoked.store(true, Ordering::Release);
        assert!(p.check_target(&t).is_err());
        assert!(p.clone().check_target(&t).is_err());
    }

    #[test]
    fn sample_and_session_deadlines_use_both_clocks() {
        let b = Stamp::now();
        let shifted = |a_ms, b_ms| Stamp {
            mono: b.mono + Duration::from_millis(a_ms),
            wall: b.wall + Duration::from_millis(b_ms),
        };
        let t = source();
        let p = permit(&t, b);
        assert_eq!(p.deadline(), b.mono + SAMPLE_BUDGET);
        assert_eq!(
            p.remaining_at(shifted(649, 0)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(
            p.remaining_at(shifted(0, 649)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(p.remaining_at(shifted(650, 0)), None);
        assert_eq!(p.remaining_at(shifted(0, 650)), None);
        assert_eq!(
            p.remaining_at(Stamp {
                mono: b.mono,
                wall: b.wall - Duration::from_millis(1)
            }),
            None
        );
        assert_eq!(
            p.remaining_at(Stamp {
                mono: b.mono - Duration::from_millis(1),
                wall: b.wall
            }),
            None
        );
        let mut near_expiry = permit(&t, shifted(59_999, 59_999));
        near_expiry.session = b;
        assert_eq!(
            near_expiry.remaining_at(shifted(59_999, 59_999)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(near_expiry.remaining_at(shifted(60_000, 59_999)), None);
        assert_eq!(near_expiry.remaining_at(shifted(59_999, 60_000)), None);
    }

    #[test]
    fn foreground_preview_produces_exactly_one_display_only_frame() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        let (wake, ready) = wait_signal();
        live.start(&t, true).unwrap();
        assert!(live.tick(Some(&t), true, shot, wake).frame.is_none());
        wait(&ready);
        let result = live.tick(Some(&t), true, never_capture, || {});
        let pixel = result.frame.unwrap();
        assert_eq!(pixel.dimensions(), (4, 3));
        assert_eq!(pixel.rgba(), frame(&t).rgba);
        assert!(result.wake_after.is_some() && result.stopped.is_none());
        assert!(live.is_active());
    }

    #[test]
    fn no_catchup_burst_even_when_worker_actually_starts_late() {
        let scheduled = Instant::now();
        let late = scheduled + Duration::from_millis(700);
        assert_eq!(next_sample(scheduled, late), late + PERIOD);
        assert_eq!(next_sample(late, scheduled), late);
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        live.start(&t, true).unwrap();
        let (wake, ready) = wait_signal();
        live.tick(Some(&t), true, shot, wake);
        wait(&ready);
        let first = live.tick(Some(&t), true, never_capture, || {});
        assert!(first.frame.is_some());
        // Use the advertised time. The UI controls cadence; a completed
        // worker cannot make another native call by itself.
        if let Some(wait) = first.wake_after {
            if wait >= Duration::from_millis(60) {
                for _ in 0..32 {
                    let idle = live.tick(Some(&t), true, never_capture, || {});
                    assert!(idle.frame.is_none() && idle.wake_after.is_some());
                }
            }
        }
        let next = live.active.as_ref().unwrap().next_sample;
        sleep(next.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
        let (wake, ready) = wait_signal();
        live.tick(Some(&t), true, shot, wake);
        wait(&ready);
        assert!(live
            .tick(Some(&t), true, never_capture, || {})
            .frame
            .is_some());
    }

    #[test]
    fn supported_window_change_discards_already_queued_old_snapshot() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        let (wake, ready) = wait_signal();
        live.start(&t, true).unwrap();
        live.tick(Some(&t), true, shot, wake);
        wait(&ready);
        let mut second = t.clone();
        second.id += 1;
        let tick = live.tick(Some(&second), true, never_capture, || {});
        assert_eq!(tick.stopped, Some(StopReason::SourceChanged));
        assert!(tick.frame.is_none() && tick.wake_after.is_none());
        assert!(!live.is_active());
        let tick = live.tick(Some(&t), true, never_capture, || {});
        assert!(tick.frame.is_none() && tick.wake_after.is_none() && tick.stopped.is_none());
    }

    #[test]
    fn stale_generation_is_not_accepted_even_with_same_exact_target_fields() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        let (wake, ready) = wait_signal();
        live.start(&t, true).unwrap();
        live.tick(Some(&t), true, shot, wake);
        wait(&ready);
        live.active.as_mut().unwrap().epoch += 1;
        let tick = live.tick(Some(&t), true, never_capture, || {});
        assert_eq!(tick.stopped, Some(StopReason::SourceChanged));
        assert!(tick.frame.is_none());
    }

    #[test]
    fn hide_revokes_inflight_guard_allows_no_background_result_or_restart() {
        let _serial = reset_world();
        let t = source();
        let mut first = LivePreview::new();
        let mut replacement = LivePreview::new();
        first.start(&t, true).unwrap();
        assert!(replacement.start(&t, true).is_err());
        let (started, inside) = mpsc::sync_channel(1);
        let (release, unblock) = mpsc::sync_channel(1);
        first.tick(
            Some(&t),
            true,
            move |scoped, guard| {
                guard.begin_capture(scoped)?;
                started.send(guard.clone()).unwrap();
                let _ = unblock.recv_timeout(Duration::from_secs(3));
                // Model a native operation that returns after cancellation.
                Ok(frame(scoped))
            },
            || panic!("a cancelled worker must not wake with pixels"),
        );
        let guard = inside.recv_timeout(Duration::from_secs(3)).unwrap();
        let ended = first.tick(Some(&t), false, never_capture, || {});
        assert_eq!(ended.stopped, Some(StopReason::HiddenOrUnfocused));
        assert!(!first.is_active() && first.is_draining());
        assert!(guard.check().is_err());
        assert!(replacement.start(&t, true).is_err());
        release.send(()).unwrap();
        wait_drained();
        assert!(!first.is_draining());
        let idle = first.tick(Some(&t), true, never_capture, || {});
        assert!(idle.frame.is_none() && idle.wake_after.is_none());
        assert!(replacement.start(&t, true).is_ok());
        assert!(replacement.is_active());
    }

    #[test]
    fn native_stall_times_out_and_never_queues_another_worker() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        live.start(&t, true).unwrap();
        let (wake, entered) = wait_signal();
        let (release, unblock) = mpsc::sync_channel(1);
        live.tick(
            Some(&t),
            true,
            move |target, permit| {
                permit.begin_capture(target)?;
                wake();
                let _ = unblock.recv_timeout(Duration::from_secs(3));
                Ok(frame(target))
            },
            || panic!("an expired capture must not produce a result"),
        );
        wait(&entered);
        let deadline = live.flight.as_ref().unwrap().permit.deadline();
        assert!(live
            .tick(Some(&t), true, never_capture, || {})
            .frame
            .is_none());
        sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(15));
        let stale = live.tick(Some(&t), true, never_capture, || {});
        assert_eq!(stale.stopped, Some(StopReason::CaptureExpired));
        assert!(stale.wake_after.is_none() && live.is_draining());
        assert!(live.start(&t, true).is_err());
        release.send(()).unwrap();
        wait_drained();
        assert!(!live.is_active());
    }

    #[test]
    fn missing_native_claim_failure_and_wrong_shape_never_reach_display() {
        let _serial = reset_world();
        let t = source();
        type Candidate = fn(&Target, &Permit) -> Result<Frame, String>;
        let cases: [(Candidate, StopReason); 3] = [
            (|t, _| Ok(frame(t)), StopReason::CaptureFailed),
            (
                |_, _| Err("service says not authorized".into()),
                StopReason::CaptureFailed,
            ),
            (
                |t, p| {
                    p.begin_capture(t)?;
                    let mut f = frame(t);
                    f.width += 1;
                    Ok(f)
                },
                StopReason::InvalidFrame,
            ),
        ];
        for (capture, reason) in cases {
            let mut live = LivePreview::new();
            live.start(&t, true).unwrap();
            let (wake, ready) = wait_signal();
            live.tick(Some(&t), true, capture, wake);
            wait(&ready);
            let fail = live.tick(Some(&t), true, never_capture, || {});
            assert_eq!(fail.stopped, Some(reason));
            assert!(fail.frame.is_none() && !live.is_active());
        }
    }

    #[test]
    fn shutdown_revokes_pending_and_is_permanent_for_controller() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        let (wake, ready) = wait_signal();
        live.start(&t, true).unwrap();
        live.tick(Some(&t), true, shot, wake);
        wait(&ready);
        let token = live.flight.as_ref().unwrap().permit.clone();
        live.shutdown();
        live.stop();
        assert!(token.check().is_err());
        assert!(!live.is_active());
        assert!(live.start(&t, true).is_err());
        assert!(live
            .tick(Some(&t), true, never_capture, || {})
            .wake_after
            .is_none());
    }

    #[test]
    fn session_age_expires_even_when_no_capture_has_started() {
        let _serial = reset_world();
        let t = source();
        let mut live = LivePreview::new();
        live.start(&t, true).unwrap();
        live.active.as_mut().unwrap().session = Stamp {
            mono: Instant::now() - SESSION_BUDGET,
            wall: SystemTime::now() - SESSION_BUDGET,
        };
        let expired = live.tick(Some(&t), true, never_capture, || {});
        assert_eq!(expired.stopped, Some(StopReason::SessionExpired));
        assert!(!live.is_active());
        assert!(live.start(&t, true).is_ok());
    }
}
