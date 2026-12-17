//! Compact line icons on a shared 16-point grid.
use eframe::egui::{
    emath::GuiRounding, vec2, Color32 as C, Pos2, Rect, Shape, Stroke, StrokeKind, Ui,
};

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Icon {
    Write,
    Plus,
    Down,
    Back,
    Next,
    Layers,
    Settings,
    Palette,
    Keyboard,
    UpLeft,
    Check,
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
    ChevronRight,
    Filter,
    Dots,
    SidebarRight,
    Copy,
    Trash,
    Rotate,
    Spark,
    Launch,
    History,
    Globe,
    SquareStop,
    ChevronUp,
    Corner,
    Minus,
}

pub(super) fn icon(ui: &Ui, at: Pos2, k: Icon, c: C) {
    let p = ui.painter();
    let stroke = Stroke::new(1.12_f32, c);
    let scale = p.pixels_per_point();
    // Align compound paths with egui's snapped line segments and rectangles.
    let at = if ((stroke.width * scale).round() as u32).max(1) % 2 == 1 {
        at.round_to_pixel_center(scale)
    } else {
        at.round_to_pixels(scale)
    };
    let a = |x: f32, y: f32| at + vec2(x, y);
    let line = |x, y, x1, y1| {
        p.line_segment([a(x, y), a(x1, y1)], stroke);
    };
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| a(x, y)).collect(),
            stroke,
        ));
    };
    let outline = |points: &[(f32, f32)]| {
        p.add(Shape::closed_line(
            points.iter().map(|&(x, y)| a(x, y)).collect(),
            stroke,
        ));
    };
    let frame = |x, y, x1, y1, radius: u8| {
        p.rect_stroke(
            Rect::from_min_max(a(x, y), a(x1, y1)),
            radius,
            stroke,
            StrokeKind::Middle,
        );
    };
    let ring = |x, y, r| {
        p.circle_stroke(a(x, y), r, stroke);
    };
    let dot = |x, y, r| {
        p.circle_filled(a(x, y), r, c);
    };
    match k {
        Icon::Plus => {
            line(-5.5, 0., 5.5, 0.);
            line(0., -5.5, 0., 5.5);
        }
        Icon::Minus => line(-5., 0., 5., 0.),
        Icon::Down => path(&[(-3., -1.), (0., 2.), (3., -1.)]),
        Icon::ChevronUp => path(&[(-3., 1.), (0., -2.), (3., 1.)]),
        Icon::Next | Icon::ChevronRight => path(&[(-1.5, -3.5), (2., 0.), (-1.5, 3.5)]),
        Icon::Back => {
            line(-5., 0., 5.5, 0.);
            path(&[(-1., -4.5), (-5.5, 0.), (-1., 4.5)]);
        }
        Icon::Check => path(&[(-5., 0.), (-1.5, 3.5), (5.5, -3.5)]),
        Icon::UpLeft => {
            path(&[(-4., 2.), (-4., -4.), (2., -4.)]);
            line(-3.7, -3.7, 4.5, 4.5);
        }
        Icon::Corner => {
            path(&[
                (5., -4.),
                (5., 1.),
                (4.7, 2.),
                (4., 2.7),
                (3., 3.),
                (-5., 3.),
            ]);
            path(&[(-2., -0.5), (-5.5, 3.), (-2., 6.5)]);
        }
        Icon::Keyboard => {
            frame(-7., -5., 7., 5., 2);
            for y in [-2., 0.] {
                for x in [-4.5, -1.5, 1.5, 4.5] {
                    dot(x, y, 0.65);
                }
            }
            line(-3., 2.5, 3., 2.5);
        }
        Icon::Layers => {
            outline(&[(0., -6.), (6.5, -3.), (0., 0.), (-6.5, -3.)]);
            for h in [0., 3.] {
                path(&[(-6.5, h), (0., h + 3.), (6.5, h)]);
            }
        }
        Icon::Settings => {
            // Six shallow, chamfered teeth with room around the central bore.
            let mut contour = Vec::with_capacity(36);
            for tooth in 0..6 {
                for (offset, radius) in [
                    (-0.5, 5.25),
                    (-0.24, 5.6),
                    (-0.16, 6.85),
                    (0.16, 6.85),
                    (0.24, 5.6),
                ] {
                    let phi = (tooth as f32 + offset) * std::f32::consts::FRAC_PI_3;
                    contour.push(a(phi.sin() * radius, phi.cos() * radius));
                }
            }
            p.add(Shape::closed_line(contour, stroke));
            ring(0., 0., 2.3);
        }
        Icon::Palette => {
            outline(&[
                (0., -6.5),
                (2.6, -6.),
                (4.7, -4.5),
                (6., -2.7),
                (6.5, -0.5),
                (6., 1.2),
                (4.8, 2.1),
                (3.4, 2.3),
                (1.6, 2.),
                (0.65, 2.4),
                (0.3, 3.35),
                (1., 5.),
                (0.65, 6.),
                (-0.7, 6.5),
                (-3., 5.8),
                (-4.9, 4.3),
                (-6.1, 2.3),
                (-6.5, 0.),
                (-6., -2.55),
                (-4.6, -4.6),
                (-2.6, -6.),
            ]);
            for (x, y) in [(-3.5, 1.4), (-3.2, -2.), (-0.4, -3.8), (2.9, -2.25)] {
                dot(x, y, 0.95);
            }
        }
        Icon::Write | Icon::Launch => {
            path(&[
                (0., -5.),
                (-3.8, -5.),
                (-4.9, -4.7),
                (-5.7, -3.9),
                (-6., -2.8),
                (-6., 3.8),
                (-5.7, 4.9),
                (-4.9, 5.7),
                (-3.8, 6.),
                (2.8, 6.),
                (3.9, 5.7),
                (4.7, 4.9),
                (5., 3.8),
                (5., 0.),
            ]);
            if k == Icon::Write {
                outline(&[
                    (-2., 2.),
                    (-1.5, -0.3),
                    (4.25, -6.05),
                    (4.9, -6.38),
                    (5.55, -6.15),
                    (6.15, -5.55),
                    (6.38, -4.9),
                    (6.05, -4.25),
                    (0.3, 1.5),
                ]);
            } else {
                path(&[(1.5, -6.), (6., -6.), (6., -1.5)]);
                line(-0.5, 0.5, 5.8, -5.8);
            }
        }
        Icon::Panel | Icon::SidebarRight => {
            frame(-6., -5., 6., 5., 2);
            let x = if k == Icon::Panel { -2. } else { 2. };
            line(x, -5., x, 5.);
        }
        Icon::Archive => {
            ring(0., 0., 6.);
            path(&[(0., -3.5), (0., 0.), (2.7, 1.6)]);
        }
        Icon::History | Icon::Rotate => {
            let arc = (0..=26)
                .map(|i| {
                    let phi = (205. + i as f32 * 310. / 26.).to_radians();
                    a(5.85 * phi.cos(), 5.85 * phi.sin())
                })
                .collect();
            p.add(Shape::line(arc, stroke));
            path(&[(-6., -6.), (-6., -2.), (-2., -2.)]);
            if k == Icon::History {
                path(&[(0., -3.), (0., 0.), (2.5, 1.5)]);
            }
        }
        Icon::Sliders => {
            for sign in [-1., 1.] {
                let y = 3. * sign;
                line(-6. * sign, y, -4. * sign, y);
                ring(-2. * sign, y, 2.);
                line(0., y, 6. * sign, y);
            }
        }
        Icon::Filter => {
            line(-6., -4., 6., -4.);
            line(-4., 0., 4., 0.);
            line(-2., 4., 2., 4.);
        }
        Icon::Screen => {
            frame(-7., -6., 7., 3., 2);
            line(0., 3., 0., 6.);
            line(-3., 6., 3., 6.);
        }
        Icon::Voice => {
            frame(-2., -7., 2., 1., 2);
            path(&[
                (-5., -1.),
                (-5., 0.),
                (-4.7, 1.5),
                (-3.8, 2.9),
                (-2.2, 3.8),
                (0., 4.25),
                (2.2, 3.8),
                (3.8, 2.9),
                (4.7, 1.5),
                (5., 0.),
                (5., -1.),
            ]);
            line(0., 4.25, 0., 7.);
        }
        Icon::Arrow => {
            line(0., -5., 0., 6.);
            path(&[(-5., -0.5), (0., -5.5), (5., -0.5)]);
        }
        Icon::Shield => {
            outline(&[
                (0., -7.),
                (5.7, -4.8),
                (5.5, 0.),
                (5., 2.2),
                (3.9, 4.),
                (2., 5.7),
                (0., 6.8),
                (-2., 5.7),
                (-3.9, 4.),
                (-5., 2.2),
                (-5.5, 0.),
                (-5.7, -4.8),
            ]);
            path(&[(-2.65, -0.4), (-0.85, 1.4), (2.6, -2.05)]);
        }
        Icon::Help => {
            ring(0., 0., 6.5);
            path(&[
                (-2.15, -2.),
                (-1.8, -2.85),
                (-1., -3.55),
                (0., -3.7),
                (1., -3.55),
                (1.85, -2.8),
                (2., -1.9),
                (1.6, -1.),
                (0.25, 0.),
                (0., 1.15),
            ]);
            dot(0., 3.55, 0.8);
        }
        Icon::Search => {
            ring(-1., -1., 5.);
            line(2.55, 2.55, 6., 6.);
        }
        Icon::Pointer => {
            outline(&[(-5.5, -6.), (6., -1.), (1., 0.8), (-0.8, 6.)]);
        }
        Icon::X => {
            line(-4., -4., 4., 4.);
            line(-4., 4., 4., -4.);
        }
        Icon::Dots => {
            for x in [-4.5, 0., 4.5] {
                dot(x, 0., 1.05);
            }
        }
        Icon::Copy => {
            frame(-3., -3., 6., 6., 2);
            path(&[
                (-5., 3.),
                (-5.8, 2.25),
                (-6., 1.35),
                (-6., -4.),
                (-5.7, -5.1),
                (-5., -5.8),
                (-4., -6.),
                (1.3, -6.),
                (2.3, -5.8),
                (3., -5.),
            ]);
        }
        Icon::Trash => {
            path(&[
                (-4.5, -4.),
                (-4., 4.5),
                (-3.6, 5.45),
                (-2.65, 6.),
                (2.65, 6.),
                (3.6, 5.45),
                (4., 4.5),
                (4.5, -4.),
            ]);
            path(&[
                (-2., -4.),
                (-2., -5.5),
                (-1.4, -6.),
                (1.4, -6.),
                (2., -5.5),
                (2., -4.),
            ]);
            line(-6., -4., 6., -4.);
            line(-1.5, -1.5, -1.5, 3.);
            line(1.5, -1.5, 1.5, 3.);
        }
        Icon::Spark => {
            outline(&[
                (-1.25, -5.2),
                (0., -1.5),
                (0.95, -0.5),
                (4.7, 0.8),
                (1., 2.),
                (0., 3.),
                (-1.25, 6.8),
                (-2.5, 3.),
                (-3.5, 2.),
                (-7.2, 0.8),
                (-3.5, -0.5),
                (-2.5, -1.5),
            ]);
            line(3., -5., 7., -5.);
            line(5., -7., 5., -3.);
        }
        Icon::Globe => {
            ring(0., 0., 6.5);
            line(-6., 0., 6., 0.);
            for sign in [-1., 1.] {
                path(&[
                    (0., -6.5),
                    (1.45 * sign, -5.),
                    (2.4 * sign, -2.5),
                    (2.7 * sign, 0.),
                    (2.4 * sign, 2.5),
                    (1.45 * sign, 5.),
                    (0., 6.5),
                ]);
            }
        }
        Icon::SquareStop => {
            p.rect_filled(Rect::from_center_size(at, vec2(10., 10.)), 2, c);
        }
    }
}
