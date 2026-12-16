//! Shared immediate-mode drawing primitives. No webview or image downloads.
use super::*;

pub(super) fn fonts(ctx: &Context) {
    let mut defs = egui::FontDefinitions::default();
    for (name, data) in [
        (
            "inter",
            include_bytes!("fonts/Inter_400Regular.ttf").as_slice(),
        ),
        (
            "inter-bold",
            include_bytes!("fonts/Inter_700Bold.ttf").as_slice(),
        ),
    ] {
        defs.font_data
            .insert(name.into(), egui::FontData::from_static(data).into());
    }
    let body = defs
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    body.insert(0, "inter".into());
    let mut strong = body.clone();
    strong.insert(0, "inter-bold".into());
    defs.families
        .insert(egui::FontFamily::Name("strong".into()), strong);
    ctx.set_fonts(defs);
}
pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("strong".into()))
}
pub(super) fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub(super) fn centered(c: Pos2, w: f32, h: f32) -> Rect {
    Rect::from_center_size(c, vec2(w, h))
}
pub(super) fn box_at(p: &Painter, r: Rect, radius: u8, fill: C, edge: C) {
    p.rect(
        r,
        radius,
        fill,
        Stroke::new(1.0_f32, edge),
        StrokeKind::Inside,
    );
}
pub(super) fn label(p: &Painter, at: Pos2, s: &str, size: f32, c: C) {
    p.text(at, Align2::LEFT_CENTER, s, FontId::proportional(size), c);
}
pub(super) fn middle(p: &Painter, at: Pos2, s: &str, size: f32, c: C) {
    p.text(at, Align2::CENTER_CENTER, s, FontId::proportional(size), c);
}
pub(super) fn short(p: &Painter, r: Rect, s: &str, size: f32, c: C) {
    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), FontId::proportional(size), c);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.with_clip_rect(r)
        .galley(r.left_center() - vec2(0., galley.size().y * 0.5), galley, c);
}
pub(super) fn prose(p: &Painter, r: Rect, s: &str, size: f32, c: C) {
    let g = p.layout(s.into(), FontId::proportional(size), c, r.width());
    let top = (r.center().y - g.size().y * 0.5).max(r.top());
    p.with_clip_rect(r).galley(pos2(r.left(), top), g, c);
}
pub(super) fn child(ui: &mut Ui, r: Rect, salt: &str) -> Ui {
    let mut u = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    u.set_clip_rect(r.intersect(ui.clip_rect()));
    u
}
pub(super) fn touch(
    ui: &mut Ui,
    r: Rect,
    id: impl std::hash::Hash,
    text: &str,
    enabled: bool,
) -> Response {
    let response = ui.interact(
        r,
        ui.make_persistent_id(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}
pub(super) fn tween(ui: &Ui, r: &Response, active: bool) -> f32 {
    if ui.style().animation_time <= 0. {
        return if active { 1. } else { 0. };
    }
    ui.ctx().animate_bool_responsive(r.id.with("hover"), active)
}
pub(super) fn mix(a: C, b: C, f: f32) -> C {
    let v = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    C::from_rgb(v(a.r(), b.r()), v(a.g(), b.g()), v(a.b(), b.b()))
}
pub(super) fn luminance(c: C) -> f32 {
    let linear = |x: u8| {
        let v = x as f32 / 255.;
        if v < 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}
pub(super) fn ratio(a: C, b: C) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn readable(background: C) -> C {
    if luminance(background) > 0.179 {
        C::BLACK
    } else {
        C::WHITE
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Skin {
    pub bg: C,
    pub nav: C,
    pub surface: C,
    pub hover: C,
    pub line: C,
    pub muted: C,
    pub faint: C,
    pub text: C,
    pub accent: C,
    pub tint: C,
    pub key: C,
    pub key_on: C,
    pub alert: C,
    pub warning: C,
}
impl Skin {
    pub fn from_theme(t: &crate::theme::CustomTheme) -> Self {
        let rgb = |v: [u8; 3]| C::from_rgb(v[0], v[1], v[2]);
        let bg = rgb(t.background);
        let surface = rgb(t.surface);
        let text = rgb(t.text);
        let accent = rgb(t.accent);
        let dark = luminance(bg) < luminance(text);
        // Additional colors are derived, not stored. Even if a user makes the
        // accent match the background, primary buttons and labels stay visible.
        let visible = |v: C| {
            if ratio(v, bg) >= 3. && ratio(v, surface) >= 3. {
                v
            } else {
                text
            }
        };
        let nav = if dark {
            mix(bg, C::BLACK, 0.18)
        } else {
            mix(bg, text, 0.035)
        };
        let strong = t.contrast() > 18.;
        let key = visible(accent);
        Self {
            bg,
            nav,
            surface,
            text,
            accent,
            key,
            key_on: readable(key),
            hover: mix(bg, text, if strong { 0.17 } else { 0.086 }),
            line: mix(bg, text, if strong { 0.45 } else { 0.15 }),
            muted: visible(mix(bg, text, if strong { 0.85 } else { 0.7 })),
            faint: visible(mix(bg, text, if strong { 0.75 } else { 0.56 })),
            tint: mix(bg, key, 0.095),
            alert: visible(if dark {
                C::from_rgb(255, 154, 144)
            } else {
                C::from_rgb(163, 48, 53)
            }),
            warning: visible(if dark {
                C::from_rgb(246, 199, 125)
            } else {
                C::from_rgb(139, 76, 15)
            }),
        }
    }
    pub fn signal(self, s: Signal) -> C {
        match s {
            Signal::Info => self.muted,
            Signal::Success => self.key,
            Signal::Warn => self.warning,
            Signal::Error => self.alert,
        }
    }
    pub fn primary_face(self, hover: f32) -> C {
        let toward = if self.key_on == C::BLACK {
            C::WHITE
        } else {
            C::BLACK
        };
        mix(self.key, toward, 0.12 * hover)
    }
    pub fn ring(self, ui: &Ui, r: Rect, response: &Response) {
        if response.has_focus() {
            ui.painter().rect_stroke(
                r.expand(1.),
                7,
                Stroke::new(1.35_f32, self.key),
                StrokeKind::Inside,
            );
        }
    }
    pub fn button(
        self,
        ui: &mut Ui,
        r: Rect,
        id: &str,
        text: &str,
        tone: Tone,
        enabled: bool,
    ) -> Response {
        let response = touch(ui, r, id, text, enabled);
        let (mut bg, mut fg) = match tone {
            Tone::Primary => (self.key, self.key_on),
            Tone::Quiet => (C::TRANSPARENT, self.muted),
            Tone::Plain => (self.hover, self.text),
            Tone::Selected => (self.tint, self.key),
            Tone::Danger => (mix(self.bg, self.alert, 0.11), self.alert),
        };
        let hover = tween(ui, &response, response.hovered() && enabled);
        if !enabled {
            bg = self.hover;
            fg = self.faint;
        } else if hover > 0. {
            bg = match tone {
                Tone::Quiet => self.hover.gamma_multiply(hover),
                Tone::Primary => self.primary_face(hover),
                _ => mix(bg, fg, 0.09 * hover),
            };
            if tone == Tone::Quiet {
                fg = mix(fg, self.text, hover);
            }
        }
        let p = ui.painter();
        if bg != C::TRANSPARENT {
            p.rect_filled(r, 7, bg);
        }
        middle(p, r.center(), text, 14., fg);
        if enabled {
            self.ring(ui, r, &response);
        }
        response
    }
    pub fn icon_button(
        self,
        ui: &mut Ui,
        r: Rect,
        key: &str,
        symbol: Symbol,
        hint: &str,
        enabled: bool,
    ) -> Response {
        let response = touch(ui, r, key, hint, enabled);
        let hover = response.hovered() && enabled;
        let p = ui.painter();
        let amount = tween(ui, &response, hover);
        if amount > 0. {
            p.rect_filled(r, 7, mix(self.bg, self.text, 0.12).gamma_multiply(amount));
        }
        symbol.draw(
            p,
            r.center(),
            19.,
            if enabled {
                mix(self.muted, self.text, amount)
            } else {
                self.faint
            },
        );
        if enabled {
            self.ring(ui, r, &response);
        }
        response.on_hover_text(hint)
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tone {
    Primary,
    Quiet,
    Plain,
    Selected,
    Danger,
}
#[derive(Clone, Copy)]
pub(super) enum Symbol {
    Panel,
    New,
    Chat,
    Screen,
    Voice,
    Send,
    Stop,
    Plus,
    Down,
    Back,
    Clear,
    Theme,
    Help,
    Demo,
    Refresh,
    Dismiss,
    Tick,
    Copy,
    Camera,
    #[cfg(feature = "remote-providers")]
    Providers,
    Lock,
    Action,
    Eye,
    Arrow,
}
impl Symbol {
    pub fn draw(self, p: &Painter, c: Pos2, size: f32, color: C) {
        let s = size / 24.;
        let at = |x: f32, y: f32| c + vec2(x - 12., y - 12.) * s;
        let pen = Stroke::new((1.85 * s).max(1.2), color);
        let path = |pts: &[(f32, f32)]| {
            p.line(pts.iter().map(|(x, y)| at(*x, *y)).collect(), pen);
        };
        let rect = |x: f32, y: f32, w: f32, h: f32, r: u8| {
            p.rect_stroke(
                Rect::from_min_max(at(x, y), at(x + w, y + h)),
                r,
                pen,
                StrokeKind::Middle,
            );
        };
        let circle = |x: f32, y: f32, r: f32| {
            p.circle_stroke(at(x, y), r * s, pen);
        };
        let dot = |x: f32, y: f32, r: f32| {
            p.circle_filled(at(x, y), r * s, color);
        };
        match self {
            Self::Panel => {
                rect(2., 4., 20., 16., 3);
                path(&[(9., 4.), (9., 20.)]);
            }
            Self::New => {
                path(&[
                    (12., 4.),
                    (5., 4.),
                    (3., 6.),
                    (3., 19.),
                    (5., 21.),
                    (18., 21.),
                    (20., 19.),
                    (20., 12.),
                ]);
                path(&[
                    (9., 15.),
                    (10., 11.),
                    (18., 3.),
                    (20., 3.),
                    (21., 5.),
                    (13., 14.),
                    (9., 15.),
                ]);
            }
            Self::Chat => {
                path(&[
                    (7., 19.),
                    (4., 21.),
                    (4., 16.),
                    (2.8, 13.),
                    (3., 8.),
                    (6., 4.),
                    (12., 2.8),
                    (18., 4.),
                    (21., 8.),
                    (21., 14.),
                    (18., 18.),
                    (13., 20.),
                    (7., 19.),
                ]);
            }
            Self::Screen => {
                rect(2.5, 4., 19., 14., 3);
                path(&[(8., 21.), (16., 21.)]);
            }
            Self::Voice => {
                rect(8.5, 2., 7., 13., 3);
                path(&[
                    (5., 11.),
                    (5., 14.),
                    (7., 17.),
                    (10., 18.),
                    (14., 18.),
                    (17., 17.),
                    (19., 14.),
                    (19., 11.),
                ]);
                path(&[(12., 18.), (12., 22.)]);
            }
            Self::Send => {
                path(&[(5., 12.), (12., 5.), (19., 12.)]);
                path(&[(12., 5.), (12., 20.)]);
            }
            Self::Stop => {
                p.rect_filled(centered(c, 13. * s, 13. * s), 2, color);
            }
            Self::Plus => {
                path(&[(4., 12.), (20., 12.)]);
                path(&[(12., 4.), (12., 20.)]);
            }
            Self::Down => path(&[(6., 9.), (12., 15.), (18., 9.)]),
            Self::Back => {
                path(&[(10., 5.), (3., 12.), (10., 19.)]);
                path(&[(3., 12.), (21., 12.)]);
            }
            Self::Clear => {
                path(&[(3., 6.), (21., 6.)]);
                path(&[(6., 6.), (7., 21.), (17., 21.), (18., 6.)]);
                path(&[(9., 6.), (9., 3.), (15., 3.), (15., 6.)]);
                path(&[(10., 10.), (10., 17.)]);
                path(&[(14., 10.), (14., 17.)]);
            }
            Self::Theme => {
                circle(12., 12., 9.2);
                let points = (0..=20)
                    .map(|i| {
                        let a = std::f32::consts::PI * (0.5 + i as f32 / 20.);
                        at(12. + 8.9 * a.cos(), 12. + 8.9 * a.sin())
                    })
                    .collect();
                p.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
            }
            Self::Help => {
                circle(12., 12., 9.2);
                path(&[
                    (9., 9.),
                    (10., 7.5),
                    (13., 7.),
                    (15., 8.5),
                    (15., 10.5),
                    (12., 13.),
                    (12., 14.),
                ]);
                dot(12., 17., 1.1);
            }
            Self::Demo => {
                path(&[(8., 3.), (16., 3.)]);
                path(&[
                    (10., 3.),
                    (10., 9.),
                    (4., 19.),
                    (5., 21.),
                    (19., 21.),
                    (20., 19.),
                    (14., 9.),
                    (14., 3.),
                ]);
                path(&[(8., 14.), (16., 14.)]);
            }
            Self::Refresh => {
                path(&[
                    (20., 10.),
                    (18., 6.),
                    (14., 4.),
                    (9., 4.),
                    (5., 7.),
                    (4., 12.),
                    (5., 16.),
                    (9., 20.),
                    (15., 20.),
                    (19., 17.),
                ]);
                path(&[(20., 4.), (20., 10.), (14., 10.)]);
            }
            Self::Dismiss => {
                path(&[(5., 5.), (19., 19.)]);
                path(&[(5., 19.), (19., 5.)]);
            }
            Self::Tick => path(&[(4., 12.), (9., 17.), (20., 6.)]),
            Self::Copy => {
                rect(8., 8., 13., 13., 2);
                path(&[
                    (5., 16.),
                    (3., 15.),
                    (3., 5.),
                    (5., 3.),
                    (15., 3.),
                    (16., 5.),
                ]);
            }
            Self::Camera => {
                rect(2., 6., 20., 14., 3);
                circle(12., 13., 4.);
                path(&[(8., 6.), (9., 3.), (15., 3.), (16., 6.)]);
            }
            #[cfg(feature = "remote-providers")]
            Self::Providers => {
                rect(3., 4., 18., 6., 2);
                rect(3., 14., 18., 6., 2);
                dot(7., 7., 1.);
                dot(7., 17., 1.);
            }
            Self::Lock => {
                rect(5., 10., 14., 11., 2);
                path(&[
                    (8., 10.),
                    (8., 6.),
                    (10., 3.),
                    (14., 3.),
                    (16., 6.),
                    (16., 10.),
                ]);
                dot(12., 15., 1.);
            }
            Self::Action => {
                path(&[(5., 3.), (19., 13.), (13., 14.), (10., 20.), (5., 3.)]);
                path(&[(13., 14.), (19., 21.)]);
            }
            Self::Eye => {
                let points = (0..=30)
                    .map(|i| {
                        let a = std::f32::consts::TAU * i as f32 / 30.;
                        at(12. + 10. * a.cos(), 12. + 6. * a.sin())
                    })
                    .collect();
                p.line(points, pen);
                circle(12., 12., 3.);
            }
            Self::Arrow => {
                path(&[(13., 5.), (20., 12.), (13., 19.)]);
                path(&[(4., 12.), (20., 12.)]);
            }
        }
    }
}

/// The supplied brand image is cached as one GPU texture per GUI context.
/// Entrance motion only changes scale/opacity; custom themes never tint it.
pub(super) fn aperture(p: &Painter, c: Pos2, width: f32, color: C) {
    ribbon(p, c, width, color, 1.);
}
pub(super) fn ribbon(p: &Painter, c: Pos2, width: f32, _color: C, progress: f32) {
    let ctx = p.ctx();
    let id = Id::new("skyfade.brand.cat");
    let known = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id));
    let texture = if let Some(texture) = known {
        texture
    } else {
        let Ok(icon) = super::icon() else { return };
        let rgba = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let texture = ctx.load_texture("skyfade-logo", rgba, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    };
    let extent = width * (0.90 + 0.10 * progress);
    p.image(
        texture.id(),
        Rect::from_center_size(c, vec2(extent, extent)),
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        C::WHITE.gamma_multiply(0.35 + 0.65 * progress),
    );
}
