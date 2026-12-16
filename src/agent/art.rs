//! Compact vector icons and the animated Skyfade mark.
use eframe::egui::{self, vec2, Color32 as C, Pos2, Rect, Stroke, Ui};
pub(super) enum Icon {
    Write,
    Sliders,
    Archive,
    Screen,
    Voice,
    Arrow,
    Shield,
    Help,
    Panel,
    Search,
    Pointer,
    X,
}
pub(super) fn icon(ui: &Ui, at: Pos2, k: Icon, c: C) {
    let p = ui.painter();
    let a = |x: f32, y: f32| at + vec2(x, y);
    let st = Stroke::new(1.5_f32, c);
    let line = |x, y, w, h| {
        p.line_segment([a(x, y), a(w, h)], st);
    };
    let frame = |x, y, w, h, r| {
        p.rect_stroke(
            Rect::from_min_size(a(x, y), vec2(w, h)),
            r,
            st,
            egui::StrokeKind::Middle,
        );
    };
    let ring = |x, y, r| {
        p.circle_stroke(a(x, y), r, st);
    };
    match k {
        Icon::Write => {
            frame(-7., -6., 13., 13., 3);
            line(-1., 1., 7., -7.);
            line(6., -8., 8., -6.);
        }
        Icon::Panel => {
            frame(-8., -7., 16., 14., 3);
            line(-3., -6., -3., 6.);
        }
        Icon::Archive => {
            ring(0., 0., 7.);
            line(0., -4., 0., 0.);
            line(0., 0., 3., 2.);
        }
        Icon::Sliders => {
            line(-8., -4., 0., -4.);
            line(5., -4., 8., -4.);
            ring(2.5, -4., 2.5);
            line(-8., 4., -5., 4.);
            ring(-2.5, 4., 2.5);
            line(0., 4., 8., 4.);
        }
        Icon::Screen => {
            frame(-8., -7., 16., 11., 3);
            line(0., 4., 0., 7.);
            line(-4., 7., 4., 7.);
        }
        Icon::Voice => {
            frame(-3., -9., 6., 11., 3);
            let points = (0..=14)
                .map(|i| {
                    let v = std::f32::consts::PI * i as f32 / 14.;
                    a(6.5 * v.cos(), 6.5 * v.sin() - 1.)
                })
                .collect();
            p.add(egui::Shape::line(points, st));
            line(0., 6., 0., 9.);
        }
        Icon::Arrow => {
            line(0., 8., 0., -7.);
            line(-6., -1., 0., -7.);
            line(6., -1., 0., -7.);
        }
        Icon::Shield => {
            p.add(egui::Shape::line(
                vec![
                    a(0., -8.),
                    a(7., -5.),
                    a(6., 3.),
                    a(0., 8.),
                    a(-6., 3.),
                    a(-7., -5.),
                    a(0., -8.),
                ],
                st,
            ));
            line(-3., -1., 0., 2.);
            line(0., 2., 3., -2.);
        }
        Icon::Help => {
            ring(0., 0., 8.);
            p.text(
                at,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(13.),
                c,
            );
        }
        Icon::Search => {
            ring(-2., -2., 5.8);
            line(2., 2., 7., 7.);
        }
        Icon::Pointer => {
            p.add(egui::Shape::line(
                vec![a(-6., -7.), a(7., -1.), a(1., 1.), a(-1., 7.), a(-6., -7.)],
                st,
            ));
        }
        Icon::X => {
            line(-5., -5., 5., 5.);
            line(-5., 5., 5., -5.);
        }
    }
}
// The cat follows the pointer with its eyes. The motion stops when unfocused.
pub(super) fn mascot(ui: &Ui, center: Pos2, mut time: f32, still: bool) {
    if still {
        time = 0.
    }
    let p = ui.painter();
    let accent = C::from_rgb(254, 73, 118);
    let at = center + vec2(0., (time * 1.7).sin() * 2.2);
    let mouse = ui.ctx().pointer_hover_pos().unwrap_or(at);
    let shift = if still {
        egui::Vec2::ZERO
    } else {
        (mouse - at).normalized() * 1.35
    };
    let pos = |x, y| at + vec2(x, y);
    for j in (1..=42).rev() {
        let v = (42 - j) as f32 / 42.;
        p.circle_filled(
            at,
            18. + j as f32 * 1.35,
            C::from_rgb(24 + (30. * v * v) as u8, 24, 28 + (8. * v) as u8),
        );
    }
    for i in 0..3 {
        let dx = if still {
            0.
        } else {
            (time * 2.8 + i as f32).sin() * 3.
        };
        p.line_segment(
            [
                pos(-34. - 7. * i as f32 + dx, -6. + i as f32 * 8.),
                pos(-27., -6. + i as f32 * 8.),
            ],
            Stroke::new(3.2_f32, accent),
        );
    }
    // A ribbon shaped like an S, ending in two ears.
    let mut pts = vec![];
    for [a, b, c, d] in [
        [pos(-18., 21.), pos(22., 25.), pos(27., 4.), pos(4., 4.)],
        [pos(4., 4.), pos(-23., 4.), pos(-20., -13.), pos(8., -13.)],
    ] {
        for tick in 0..=32 {
            let u = tick as f32 / 32.;
            let v = 1. - u;
            pts.push(
                egui::Pos2::ZERO
                    + a.to_vec2() * v.powi(3)
                    + b.to_vec2() * (3. * v * v * u)
                    + c.to_vec2() * (3. * v * u * u)
                    + d.to_vec2() * u.powi(3),
            );
        }
    }
    p.add(egui::Shape::line(pts, Stroke::new(12.0_f32, accent)));
    p.circle_filled(pos(-18., 21.), 6., accent);
    for x in [9., 29.] {
        let sign = if x < 12. { -1. } else { 1. };
        p.add(egui::Shape::convex_polygon(
            vec![
                pos(x - 7., -19.),
                pos(x + 5.5 * sign, -33.),
                pos(x + 7., -17.),
            ],
            accent,
            Stroke::NONE,
        ));
    }
    p.rect_filled(
        Rect::from_center_size(pos(19., -13.), vec2(36., 24.)),
        12,
        accent,
    );
    for x in [14., 25.] {
        let eye = pos(x, -13.) + shift;
        if !still && (time % 4.5 - 2.8).abs() < 0.09 {
            p.line_segment(
                [eye - vec2(3., 0.), eye + vec2(3., 0.)],
                Stroke::new(1.7_f32, C::BLACK),
            );
        } else {
            p.circle_filled(eye, 2.4, C::from_rgb(23, 14, 20));
        }
    }
    for (x, y, k) in [(52., 6., 0.), (-34., -23., 2.)] {
        let s = 3.5 + (time * 2. + k).sin() * 1.6;
        for v in [vec2(s, 0.), vec2(0., s)] {
            p.line_segment(
                [pos(x, y) - v, pos(x, y) + v],
                Stroke::new(1.6_f32, C::from_rgb(255, 169, 192)),
            );
        }
    }
}
