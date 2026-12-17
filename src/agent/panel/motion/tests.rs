use super::*;
use std::time::Duration;

/// One deterministic paint, without a desktop, GPU or wall-clock sleeps.
fn frame(ctx: &Context, time: f64, mut paint: impl FnMut(&Ui)) -> Duration {
    let output = ctx.run(
        egui::RawInput {
            time: Some(time),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| paint(ui));
        },
    );
    output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

#[test]
fn same_pass_reversal_is_continuous_and_repaints_stop() {
    let ctx = Context::default();
    let sample = |time, on| {
        let mut v = 0.;
        let delay = frame(&ctx, time, |ui| v = toggle(ui, Id::new("x"), on, 0.2));
        (v, delay)
    };
    for t in [0., 0.02, 0.04] {
        assert_eq!(sample(t, false).0, 0.);
    }
    assert_eq!(sample(0.04, true), (0., Duration::ZERO));
    let middle = sample(0.11, true).0;
    assert!(middle > 0. && middle < 1.);
    // egui mirrors the fraction with 1 - (1 - v) on reversal.
    assert!((sample(0.11, false).0 - middle).abs() <= 2. * f32::EPSILON);
    assert!(sample(0.14, false).0 < middle);
    for t in [0.2, 0.25, 0.3, 0.35] {
        sample(t, false);
    }
    assert_eq!(sample(0.4, false), (0., Duration::MAX));
}

#[test]
fn paste_then_undo_retargets_from_current_height_without_overshoot() {
    let ctx = Context::default();
    let sample = |time, desired| {
        let mut h = 0.;
        frame(&ctx, time, |ui| h = extent(ui, Id::new("height"), desired));
        h
    };
    assert_eq!(sample(0., 82.), 82.);
    assert_eq!(sample(1., 194.), 82.);
    let middle = sample(1.0625, 194.);
    assert!(middle > 138. && middle < 194.);
    assert_eq!(sample(1.0625, 82.), middle);
    let shrinking = sample(1.11, 82.);
    assert!(shrinking > 82. && shrinking < middle);
    assert_eq!(sample(1.2, 82.), 82.);
    sample(1.3, 194.);
    ctx.style_mut(|s| s.animation_time = 0.);
    assert_eq!(sample(1.31, 126.), 126.);
    ctx.style_mut(|s| s.animation_time = 0.15);
    assert_eq!(sample(1.32, 126.), 126.);
}

#[test]
fn inactive_or_reduced_view_settles_without_replaying() {
    let ctx = Context::default();
    let mut state = Motion::default();
    let mut run = |t, focused, minimized, paused| {
        let mut input = egui::RawInput {
            time: Some(t),
            focused,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .minimized = Some(minimized);
        let mut p = 0.;
        let _ = ctx.run(input, |ctx| {
            state.sync(ctx, paused);
            egui::CentralPanel::default().show(ctx, |ui| p = state.page(ui));
        });
        if !focused || paused || minimized {
            assert_eq!(ctx.style().animation_time, 0.);
            assert_eq!(
                ctx.style().scroll_animation,
                egui::style::ScrollAnimation::none()
            );
            assert!(!ctx.style().visuals.text_cursor.blink);
        }
        p
    };
    assert!(run(0., true, false, false) < 1.);
    assert_eq!(run(0.04, false, false, false), 1.);
    assert_eq!(run(0.06, true, false, false), 1.);
    assert_eq!(run(0.07, true, true, false), 1.);
    assert_eq!(run(0.08, true, false, true), 1.);
    assert_eq!(run(0.09, true, false, false), 1.);
    assert!(ctx.style().animation_time > 0.);
}

#[test]
fn a_static_notice_waits_for_its_edge_not_a_poll_interval() {
    let ctx = Context::default();
    for time in [0., 0.01, 0.02] {
        frame(&ctx, time, |_| {});
    }
    let hold = frame(&ctx, 0.2, |ui| assert_eq!(notice(ui, 0.2), Some(1.)));
    assert!(hold > Duration::from_secs(1) && hold < Duration::from_secs(2));
    ctx.style_mut(|s| s.animation_time = 0.);
    let reduced = frame(&ctx, 0.3, |ui| assert_eq!(notice(ui, 0.3), Some(1.)));
    assert!(reduced > hold);
    let expired = frame(&ctx, 2., |ui| assert!(notice(ui, 2.).is_none()));
    assert_eq!(expired, Duration::MAX);
}
