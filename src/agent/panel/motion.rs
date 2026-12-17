//! Timed transitions for this viewport. Use egui's monotonic clock so a long
//! pause, an interrupted animation and an extra layout pass are predictable.
use super::{egui, Context, Ui};
use egui::{emath::easing::cubic_out, Event, Id};

#[cfg(test)]
mod tests;

const CARET_SECONDS: f64 = 3.0;
const PAGE_SECONDS: f64 = 0.185;
const RESIZE_SECONDS: f64 = 0.125;

#[derive(Default)]
pub(super) struct Motion {
    page: Entrance,
    focus: Option<Id>,
    blink_until: f64,
}

#[derive(Default)]
enum Entrance {
    #[default]
    New,
    Entering(f64),
    Done,
}

impl Motion {
    /// Let the caret blink briefly after a focus change or edit, then leave
    /// it visible. The text widget schedules each blink; no idle timer here.
    pub(super) fn sync(&mut self, ctx: &Context, paused: bool) {
        let (now, active, interaction) = ctx.input(|i| {
            let active = !paused && i.focused && i.viewport().minimized != Some(true);
            let interaction = i.pointer.any_pressed()
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        Event::Key { pressed: true, .. }
                            | Event::Text(_)
                            | Event::Ime(_)
                            | Event::Cut
                            | Event::Paste(_)
                    )
                });
            (i.time, active, interaction)
        });
        if active {
            let focus = ctx.memory(|m| m.focused());
            if focus != self.focus || interaction {
                self.blink_until = now + CARET_SECONDS;
            }
            self.focus = focus;
        } else {
            self.focus = None;
            self.blink_until = 0.;
            self.page = Entrance::Done;
        }
        let blink = active && now < self.blink_until;
        let duration = if active { 0.15 } else { 0. };
        let reset = ctx.style().animation_time != duration;
        if reset || ctx.style().visuals.text_cursor.blink != blink {
            ctx.style_mut(|s| {
                s.animation_time = duration;
                s.visuals.text_cursor.blink = blink;
                s.scroll_animation = if active {
                    egui::style::ScrollAnimation::default()
                } else {
                    egui::style::ScrollAnimation::none()
                };
            });
            if reset {
                // Do not play half-finished hover/rail states on restore.
                ctx.clear_animations();
            }
        }
    }

    pub(super) fn enter(&mut self) {
        self.page = Entrance::New;
    }

    pub(super) fn page(&mut self, ui: &Ui) -> f32 {
        if ui.style().animation_time == 0. {
            self.page = Entrance::Done;
        }
        let start = match self.page {
            Entrance::Done => return 1.,
            Entrance::Entering(start) => start,
            Entrance::New => {
                let t = ui.input(|i| i.time);
                self.page = Entrance::Entering(t);
                t
            }
        };
        let t = ui.input(|i| (i.time - start) / PAGE_SECONDS);
        if t >= 1. {
            self.page = Entrance::Done;
            1.
        } else {
            ui.ctx().request_repaint();
            // The user can keep reading even when changing tabs rapidly.
            0.35 + 0.65 * cubic_out(t.max(0.) as f32)
        }
    }
}

pub(super) fn toggle(ui: &Ui, id: Id, on: bool, duration: f32) -> f32 {
    if ui.style().animation_time == 0. {
        return if on { 1. } else { 0. };
    }
    let v = ui.ctx().animate_bool_with_time(id, on, duration);
    // egui 0.31 only requests a paint for an intermediate value. A second
    // layout pass at the same timestamp may still be at the old endpoint.
    if (v == 0. && on) || (v == 1. && !on) {
        ui.ctx().request_repaint();
    }
    // Ease position rather than direction to keep reversals continuous.
    v * v * (3. - 2. * v)
}

#[derive(Clone, Copy)]
struct Extent {
    from: f32,
    to: f32,
    start: f64,
}

impl Extent {
    fn sample(&self, now: f64) -> f32 {
        let t = (now - self.start) / RESIZE_SECONDS;
        if t >= 1. {
            self.to
        } else {
            self.from + (self.to - self.from) * cubic_out(t.max(0.) as f32)
        }
    }
}

/// Follow the measured line count without overshoot, including paste/undo
/// during an existing resize. The caller keeps the bottom edge anchored.
pub(super) fn extent(ui: &Ui, id: Id, desired: f32) -> f32 {
    let now = ui.input(|i| i.time);
    let animate = ui.style().animation_time > 0.;
    let height = ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_insert_with(id, || Extent {
            from: desired,
            to: desired,
            start: now,
        });
        let value = if animate { state.sample(now) } else { desired };
        if state.to != desired || !animate {
            *state = Extent {
                from: value,
                to: desired,
                start: now,
            };
        }
        value
    });
    if height != desired {
        ui.ctx().request_repaint();
    }
    height
}

/// Only the edges of a notice animate. During a static hold, sleep until
/// fade-out (or expiry when motion is reduced) instead of polling at 10 Hz.
pub(super) fn notice(ui: &Ui, elapsed: f32) -> Option<f32> {
    const END: f32 = 1.8;
    const APPEAR: f32 = 0.105;
    const FADE: f32 = 0.185;
    if elapsed >= END {
        return None;
    }
    let moving = ui.style().animation_time > 0.;
    if moving && (elapsed < APPEAR || elapsed >= END - FADE) {
        ui.ctx().request_repaint();
        let t = (elapsed / APPEAR).min((END - elapsed) / FADE);
        return Some(cubic_out(t.clamp(0., 1.)));
    }
    let remaining = END - elapsed - if moving { FADE } else { 0. };
    ui.ctx().request_repaint_after_secs(remaining.max(0.));
    Some(1.)
}
