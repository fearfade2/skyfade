//! Local, one-shot approval for the selected editor window.
//!
//! No OS calls and no screen or microphone history. The UI owns cancellation
//! of asynchronous work. The native backend checks focus, process identity
//! and sensitive/unsupported controls immediately before dispatch.
use crate::types::{Action, Frame, Target};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

const APPROVAL_TTL: Duration = Duration::from_secs(30);
const MAX_TEXT_LEN: usize = 256;

// A rebuilt UI can receive an old queued confirmation. Do not recycle an ID
// when constructing a new session. IDs correlate local events, not secrets.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> Result<u64, String> {
    let mut id = NEXT_ID.load(Ordering::Relaxed);
    loop {
        let next = id
            .checked_add(1)
            .ok_or("Перезапустите приложение, чтобы продолжить.")?;
        match NEXT_ID.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Ok(id),
            Err(current) => id = current,
        }
    }
}

/// Monotonic time prevents clock changes extending a lease. Wall time also
/// catches suspend on systems whose monotonic clock pauses during sleep.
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
        matches!(now.monotonic.checked_duration_since(self.monotonic), Some(d) if d < APPROVAL_TTL)
            && matches!(now.wall.duration_since(self.wall), Ok(d) if d < APPROVAL_TTL)
    }
}

/// A single visible line. No NUL, control keys, explicit text-direction
/// changes or invisible separators. No trimming or rewriting after review.
pub(crate) fn is_reviewable(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

fn check_literal(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT_LEN * 4 || text.chars().count() > MAX_TEXT_LEN {
        return Err(format!("Введите не больше {MAX_TEXT_LEN} символов за раз."));
    }
    if text.trim().is_empty() {
        return Err("Нужен непустой текст.".into());
    }
    if !text.chars().all(is_reviewable) {
        return Err("Введите одну строку без управляющих и скрытых символов.".into());
    }
    Ok(())
}

pub(crate) fn check_target(target: &Target) -> Result<(), String> {
    if target.id == 0 || target.pid == 0 || target.generation == 0 {
        return Err("Не удалось подтвердить, какому приложению принадлежит окно.".into());
    }
    // X11 client coordinates are signed 16-bit. Keep the same bounds on both OSes.
    let axis = 1..=i16::MAX as u32;
    if !axis.contains(&target.width)
        || !axis.contains(&target.height)
        || u64::from(target.width) * u64::from(target.height) > Frame::MAX_PIXELS as u64
    {
        return Err("Размер окна не подходит для безопасного снимка.".into());
    }
    if target.title.len() > 4096
        || target.title.trim().is_empty()
        || !target.title.chars().all(is_reviewable)
    {
        return Err("Окно должно иметь читаемый заголовок.".into());
    }
    Ok(())
}

/// Validation alone is never permission to execute. The only approval path
/// is Session::confirm after a user has reviewed a single concrete proposal.
pub fn check_action(target: &Target, action: &Action) -> Result<(), String> {
    check_target(target)?;
    match action {
        Action::Click { x, y } if *x >= target.width || *y >= target.height => {
            Err("Точка за пределами выбранного окна.".into())
        }
        Action::Click { .. } => Ok(()),
        Action::TypeText(text) => check_literal(text),
    }
}

/// Re-check only the area about to be clicked, after manual approval.
/// The UI and native adapter must separately verify target identity/focus.
/// A small central area catches a moved target, while a wider area catches
/// changed labels. This tolerates minor rendering noise, not arbitrary drift.
pub fn check_click_fresh(approved: &Frame, current: &Frame, x: u32, y: u32) -> Result<(), String> {
    if !approved.valid()
        || !current.valid()
        || (approved.width, approved.height) != (current.width, current.height)
        || x >= approved.width
        || y >= approved.height
    {
        return Err("Не удалось сверить точку на снимке. Обновите снимок.".into());
    }
    for (radius, fraction) in [(2u32, 5u32), (24, 100)] {
        let mut count = 0u32;
        let mut changed = 0u32;
        let mut total = 0u32;
        let right = x.saturating_add(radius).min(approved.width - 1);
        let bottom = y.saturating_add(radius).min(approved.height - 1);
        for row in y.saturating_sub(radius)..=bottom {
            for col in x.saturating_sub(radius)..=right {
                // Both frame sizes were checked, including the byte count.
                let i = (row as usize * approved.width as usize + col as usize) * 4;
                let mut delta = 0;
                for k in i..i + 4 {
                    delta = delta.max(approved.rgba[k].abs_diff(current.rgba[k]));
                }
                count += 1;
                changed += u32::from(delta >= 32);
                total += u32::from(delta);
            }
        }
        // Reject a local mean > 9 levels, or at least 20% clearly changed
        // pixels within 5x5 / 1% in 49x49. Edges use actual clipped area.
        if total > 9 * count || changed * fraction >= count {
            return Err(
                "Изображение вокруг точки изменилось. Обновите снимок и выберите точку заново."
                    .into(),
            );
        }
    }
    Ok(())
}

// Neither the session nor the pending proposal can be cloned or serialized.
struct Pending {
    id: u64,
    target: Target,
    action: Action,
    issued: Stamp,
}

#[derive(Default)]
pub struct Session {
    pending: Option<Pending>,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// Does not capture, focus or operate any window. A replacement revokes
    /// the previous proposal even if validation of the replacement fails.
    /// The frame is borrowed, validated and never retained.
    pub fn propose(
        &mut self,
        target: &Target,
        frame: &Frame,
        action: Action,
    ) -> Result<u64, String> {
        self.stop();
        check_action(target, &action)?;
        if !frame.valid() || (frame.width, frame.height) != (target.width, target.height) {
            return Err("Снимок не соответствует окну. Обновите снимок.".into());
        }
        let id = next_id()?;
        self.pending = Some(Pending {
            id,
            target: target.clone(),
            action,
            issued: Stamp::now(),
        });
        Ok(id)
    }

    /// Idempotent cancellation. Call on edits, capture, target selection,
    /// cancellation of a countdown and every failed pre-dispatch probe.
    pub fn stop(&mut self) {
        self.pending = None;
    }

    /// The UI calls this after manual approval and any countdown, with
    /// freshly inspected OS data. Even an unsuccessful attempt consumes the
    /// pending action. Never accept a replacement action from a callback.
    pub fn confirm(&mut self, id: u64, current: &Target) -> Result<Action, String> {
        self.confirm_at(id, current, Stamp::now())
    }

    fn confirm_at(&mut self, id: u64, current: &Target, now: Stamp) -> Result<Action, String> {
        let p = self
            .pending
            .take()
            .ok_or("Нет действия для подтверждения.")?;
        if id != p.id {
            return Err("Предложение уже изменилось.".into());
        }
        if !p.issued.fresh_at(now) {
            return Err("Предложение устарело. Сделайте новый снимок.".into());
        }
        if current != &p.target {
            return Err("Окно изменилось. Выберите его заново.".into());
        }
        check_action(current, &p.action)?;
        Ok(p.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            id: 21,
            pid: 7,
            generation: 61,
            title: "Заметка — Окно".to_string(),
            width: 7,
            height: 4,
        }
    }

    fn frame() -> Frame {
        Frame {
            width: 7,
            height: 4,
            rgba: vec![0x5a; 7 * 4 * 4],
        }
    }

    fn click() -> Action {
        Action::Click { x: 6, y: 3 }
    }

    fn input(text: &str) -> Action {
        Action::TypeText(text.to_owned())
    }

    #[test]
    fn only_the_proposed_action_is_confirmed_and_only_once() {
        let mut session = Session::new();
        let t = target();
        assert!(session.confirm(0, &t).is_err());
        let proposed = input("  Ёж, 世界!  ");
        let id = session.propose(&t, &frame(), proposed.clone()).unwrap();
        assert_ne!(id, 0);
        assert_eq!(session.confirm(id, &t).unwrap(), proposed);
        assert!(session.confirm(id, &t).is_err());
    }

    #[test]
    fn stale_confirmation_never_acts_on_a_new_intent() {
        let mut session = Session::new();
        let t = target();
        let old = session.propose(&t, &frame(), click()).unwrap();
        let new = session.propose(&t, &frame(), input("Новый")).unwrap();
        assert_ne!(old, new);
        assert!(session.confirm(old, &t).is_err());
        assert!(session.confirm(new, &t).is_err());
    }

    #[test]
    fn replacement_session_does_not_recycle_a_confirmation() {
        let mut old = Session::new();
        let mut next = Session::new();
        let t = target();
        let a = old.propose(&t, &frame(), click()).unwrap();
        old.stop();
        let b = next.propose(&t, &frame(), click()).unwrap();
        assert_ne!(a, b);
        assert!(next.confirm(a, &t).is_err());
    }

    #[test]
    fn cancelling_is_idempotent_and_does_not_prevent_new_requests() {
        let mut session = Session::new();
        let t = target();
        let id = session.propose(&t, &frame(), click()).unwrap();
        session.stop();
        session.stop();
        assert!(session.confirm(id, &t).is_err());
        let next = session.propose(&t, &frame(), click()).unwrap();
        assert_ne!(id, next);
        assert_eq!(session.confirm(next, &t).unwrap(), click());
    }

    #[test]
    fn invalid_replacement_revokes_previous_permission_candidate() {
        let mut session = Session::new();
        let t = target();
        let id = session.propose(&t, &frame(), click()).unwrap();
        assert!(session.propose(&t, &frame(), input("two\nlines")).is_err());
        assert!(session.confirm(id, &t).is_err());
    }

    #[test]
    fn all_window_identity_fields_must_still_match() {
        let mut session = Session::new();
        let t = target();
        for change in [
            Target {
                id: 22,
                ..t.clone()
            },
            Target {
                pid: 8,
                ..t.clone()
            },
            Target {
                generation: 62,
                ..t.clone()
            },
            Target {
                title: "Другая заметка".to_owned(),
                ..t.clone()
            },
            Target {
                width: 8,
                ..t.clone()
            },
            Target {
                height: 5,
                ..t.clone()
            },
        ] {
            let id = session.propose(&t, &frame(), click()).unwrap();
            assert!(session.confirm(id, &change).is_err());
            // Restoring the original window does not re-arm an invalidated action.
            assert!(session.confirm(id, &t).is_err());
        }
    }

    #[test]
    fn invalid_identity_or_geometry_cannot_be_proposed() {
        let t = target();
        for invalid in [
            Target { id: 0, ..t.clone() },
            Target {
                pid: 0,
                ..t.clone()
            },
            Target {
                generation: 0,
                ..t.clone()
            },
            Target {
                title: " ".to_owned(),
                ..t.clone()
            },
            Target {
                title: "Заметка\u{202e}".to_owned(),
                ..t.clone()
            },
            Target {
                title: "a".repeat(4097),
                ..t.clone()
            },
            Target {
                width: 0,
                ..t.clone()
            },
            Target {
                height: 0,
                ..t.clone()
            },
            Target {
                width: 32_768,
                ..t.clone()
            },
            Target {
                width: 4097,
                height: 4096,
                ..t.clone()
            },
            Target {
                width: u32::MAX,
                height: u32::MAX,
                ..t.clone()
            },
        ] {
            assert!(check_action(&invalid, &input("ok")).is_err());
        }
        let max = Target {
            width: 4096,
            height: 4096,
            ..t
        };
        assert!(check_action(&max, &click()).is_ok());
    }

    #[test]
    fn equal_pixel_count_is_not_equal_geometry() {
        let mut session = Session::new();
        for frame in [
            Frame {
                width: 4,
                height: 7,
                ..frame()
            },
            Frame {
                width: 0,
                ..frame()
            },
            Frame {
                height: 0,
                ..frame()
            },
            Frame {
                rgba: vec![0; 7 * 4 * 4 - 1],
                ..frame()
            },
            Frame {
                rgba: vec![0; 7 * 4 * 4 + 1],
                ..frame()
            },
            Frame {
                width: u32::MAX,
                height: u32::MAX,
                ..frame()
            },
        ] {
            assert!(session.propose(&target(), &frame, click()).is_err());
        }
    }

    #[test]
    fn click_bounds_are_zero_based_half_open_in_both_axes() {
        let t = target();
        for x in [0, 1, 6, 7, 8, u32::MAX] {
            for y in [0, 1, 3, 4, 5, u32::MAX] {
                assert_eq!(
                    check_action(&t, &Action::Click { x, y }).is_ok(),
                    x < t.width && y < t.height
                );
            }
        }
    }

    #[test]
    fn literal_is_limited_by_unicode_scalars_not_bytes() {
        let t = target();
        for unit in ["x", "Я", "水", "🦊"] {
            assert!(check_action(&t, &input(&unit.repeat(256))).is_ok());
            assert!(check_action(&t, &input(&unit.repeat(257))).is_err());
        }
        for text in ["", " ", "\u{a0}", " \u{2003} "] {
            assert!(check_action(&t, &input(text)).is_err());
        }
    }

    #[test]
    fn literal_rejects_control_keys_and_misleading_review_text() {
        let t = target();
        for c in (0u8..=31).chain(127..=159) {
            assert!(check_action(&t, &input(&format!("a{}b", char::from(c)))).is_err());
        }
        for c in [
            '\u{ad}',
            '\u{61c}',
            '\u{180e}',
            '\u{200b}',
            '\u{200f}',
            '\u{2028}',
            '\u{2029}',
            '\u{202e}',
            '\u{2066}',
            '\u{2069}',
            '\u{feff}',
            '\u{e0001}',
        ] {
            assert!(check_action(&t, &input(&format!("a{c}b"))).is_err());
        }
    }

    #[test]
    fn expiration_includes_deadline_and_each_failed_attempt_is_terminal() {
        let mut session = Session::new();
        let t = target();
        for age in [
            Duration::ZERO,
            APPROVAL_TTL - Duration::from_nanos(1),
            APPROVAL_TTL,
            APPROVAL_TTL + Duration::from_secs(1),
        ] {
            let id = session.propose(&t, &frame(), click()).unwrap();
            let issued = session.pending.as_ref().unwrap().issued;
            let at = Stamp {
                monotonic: issued.monotonic + age,
                wall: issued.wall + age,
            };
            assert_eq!(session.confirm_at(id, &t, at).is_ok(), age < APPROVAL_TTL);
            assert!(session.confirm(id, &t).is_err());
        }
    }

    #[test]
    fn suspend_or_wall_clock_changes_fail_closed() {
        let mut session = Session::new();
        let t = target();
        let stamp = Stamp::now();
        for now in [
            Stamp {
                wall: stamp.wall + APPROVAL_TTL,
                ..stamp
            },
            Stamp {
                monotonic: stamp.monotonic + APPROVAL_TTL,
                ..stamp
            },
            Stamp {
                wall: stamp.wall - Duration::from_secs(2),
                ..stamp
            },
        ] {
            let id = session.propose(&t, &frame(), click()).unwrap();
            session.pending.as_mut().unwrap().issued = stamp;
            assert!(session.confirm_at(id, &t, now).is_err());
        }
    }

    #[test]
    fn click_check_rejects_mismatched_geometry_invalid_frame_and_outside() {
        let approved = frame();
        let other_shape = Frame {
            width: 4,
            height: 7,
            ..frame()
        };
        let empty = Frame {
            rgba: Vec::new(),
            ..frame()
        };
        assert!(check_click_fresh(&approved, &other_shape, 0, 0).is_err());
        assert!(check_click_fresh(&approved, &empty, 0, 0).is_err());
        assert!(check_click_fresh(&empty, &approved, 0, 0).is_err());
        for (x, y) in [(7, 0), (0, 4), (u32::MAX, u32::MAX)] {
            assert!(check_click_fresh(&approved, &approved, x, y).is_err());
        }
    }

    #[test]
    fn click_check_tolerates_noise_but_rejects_movement_at_every_edge() {
        let approved = Frame {
            width: 121,
            height: 121,
            rgba: vec![95; 121 * 121 * 4],
        };
        let mut live = Frame {
            rgba: vec![98; 121 * 121 * 4],
            ..approved.clone()
        };
        for (x, y) in [(60, 60), (0, 0), (0, 120), (120, 0), (120, 120)] {
            assert!(check_click_fresh(&approved, &live, x, y).is_ok());
            for row in y.saturating_sub(1)..=(y + 1).min(120) {
                for col in x.saturating_sub(1)..=(x + 1).min(120) {
                    live.rgba[((row * 121 + col) * 4) as usize] = 255;
                }
            }
            assert!(check_click_fresh(&approved, &live, x, y).is_err());
            live.rgba.fill(98);
        }
    }

    #[test]
    fn click_check_ignores_distant_changes_but_rejects_replaced_label() {
        let approved = Frame {
            width: 100,
            height: 100,
            rgba: vec![0; 100 * 100 * 4],
        };
        let mut live = approved.clone();
        live.rgba[..4000].fill(200);
        assert!(check_click_fresh(&approved, &live, 50, 50).is_ok());
        for row in 40..44 {
            live.rgba[(row * 100 + 36) * 4..(row * 100 + 50) * 4].fill(160);
        }
        assert!(check_click_fresh(&approved, &live, 50, 50).is_err());
    }
}
