use super::*;
use crate::theme::{Choice, CustomTheme, Rgb};

pub(super) fn preset(choice: Choice, system: Option<egui::Theme>) -> CustomTheme {
    let (background, surface, text, accent) = match (choice, choice.resolve(system)) {
        (Choice::Contrast, _) => ([0, 0, 0], [16, 16, 16], [255, 255, 255], [240, 251, 119]),
        (_, egui::Theme::Light) => (
            [249, 249, 250],
            [255, 255, 255],
            [33, 35, 40],
            [65, 77, 170],
        ),
        _ => ([24, 25, 28], [36, 38, 42], [239, 240, 243], [174, 184, 250]),
    };
    CustomTheme {
        name: "Моя тема".into(),
        background,
        surface,
        text,
        accent,
    }
}

pub(super) struct Appearance {
    bank: ThemeBank,
    applied: Option<(Skin, bool)>,
    pub editing: Option<Editor>,
}
impl Appearance {
    pub fn new(bank: ThemeBank) -> Self {
        Self {
            bank,
            applied: None,
            editing: None,
        }
    }
    fn current(&self, ctx: &Context) -> CustomTheme {
        self.bank
            .active()
            .cloned()
            .unwrap_or_else(|| preset(self.bank.choice, ctx.system_theme()))
    }
    pub fn open(&mut self, ctx: &Context) {
        let choice = self.bank.active().is_none().then_some(self.bank.choice);
        let mut editor = Editor::new(self.current(ctx), choice, self.bank.reduced_motion);
        editor.source = self.bank.active().map(|t| t.name.clone());
        self.editing = Some(editor);
    }
    pub(super) fn reduced(&self) -> bool {
        self.editing
            .as_ref()
            .map_or(self.bank.reduced_motion, |e| e.reduced)
    }
    pub fn apply(&mut self, ctx: &Context) -> Skin {
        let selected = self
            .editing
            .as_ref()
            .map(|e| e.draft.clone())
            .unwrap_or_else(|| self.current(ctx));
        let t = if selected.contrast() >= 3. {
            selected
        } else {
            self.current(ctx)
        };
        let skin = Skin::from_theme(&t);
        let reduced = self.reduced();
        if self.applied == Some((skin, reduced)) {
            return skin;
        }
        let dark = luminance(skin.bg) < luminance(skin.text);
        let pref = if self.editing.is_none() && self.bank.active().is_none() {
            self.bank.choice.preference()
        } else if dark {
            egui::ThemePreference::Dark
        } else {
            egui::ThemePreference::Light
        };
        ctx.set_theme(pref);
        let mut visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = skin.bg;
        visuals.override_text_color = Some(skin.text);
        visuals.selection.bg_fill = skin.tint;
        visuals.selection.stroke = Stroke::new(1.0_f32, skin.key);
        visuals.window_fill = skin.surface;
        visuals.window_stroke = Stroke::new(1.0_f32, skin.line);
        visuals.faint_bg_color = skin.hover;
        visuals.extreme_bg_color = skin.nav;
        visuals.text_cursor.blink = !reduced;
        ctx.set_visuals(visuals);
        ctx.style_mut(|s| {
            s.animation_time = if reduced { 0. } else { 0.13 };
            s.spacing.item_spacing = vec2(8., 7.);
            s.text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(15.));
            s.text_styles
                .insert(egui::TextStyle::Button, FontId::proportional(14.));
        });
        self.applied = Some((skin, reduced));
        skin
    }
}
fn to_hex(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}
fn from_hex(text: &str) -> Option<Rgb> {
    let s = text.strip_prefix('#').unwrap_or(text);
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    Some([
        u8::from_str_radix(&s[..2], 16).ok()?,
        u8::from_str_radix(&s[2..4], 16).ok()?,
        u8::from_str_radix(&s[4..], 16).ok()?,
    ])
}
fn samples() -> [CustomTheme; 3] {
    [
        CustomTheme {
            name: "Вереск".into(),
            background: [30, 27, 42],
            surface: [46, 42, 60],
            text: [245, 240, 251],
            accent: [217, 180, 254],
        },
        CustomTheme {
            name: "Шалфей".into(),
            background: [231, 240, 231],
            surface: [250, 253, 248],
            text: [26, 46, 39],
            accent: [25, 107, 79],
        },
        CustomTheme {
            name: "Терракота".into(),
            background: [40, 30, 29],
            surface: [62, 43, 40],
            text: [254, 236, 215],
            accent: [252, 156, 111],
        },
    ]
}
pub(super) struct Editor {
    draft: CustomTheme,
    choice: Option<Choice>,
    source: Option<String>,
    colors: [String; 4],
    reduced: bool,
    deletion: bool,
    paste: Option<String>,
    feedback: Option<String>,
    epoch: u64,
}
impl Editor {
    fn new(draft: CustomTheme, choice: Option<Choice>, reduced: bool) -> Self {
        let colors = [draft.background, draft.surface, draft.text, draft.accent].map(to_hex);
        Self {
            draft,
            choice,
            colors,
            reduced,
            source: None,
            deletion: false,
            paste: None,
            feedback: None,
            epoch: 0,
        }
    }
    fn choose(&mut self, theme: CustomTheme, choice: Option<Choice>, saved: bool) {
        let epoch = self.epoch.wrapping_add(1);
        *self = Self::new(theme, choice, self.reduced);
        self.epoch = epoch;
        if saved {
            self.source = Some(self.draft.name.clone());
        }
    }
    fn dirty(&mut self) {
        self.choice = None;
        self.feedback = None;
        self.deletion = false;
    }
    fn invalid(&self, bank: &ThemeBank) -> Option<&'static str> {
        if self.colors.iter().any(|v| from_hex(v).is_none()) {
            Some("Укажите 6 цифр HEX.")
        } else if self.draft.name.trim().is_empty() {
            Some("Введите название темы.")
        } else if self.choice.is_none()
            && bank.themes().iter().any(|t| {
                t.name == self.draft.name.trim() && self.source.as_deref() != Some(&t.name)
            })
        {
            Some("Имя уже занято. Выберите другое.")
        } else if self.draft.contrast() < 3. {
            Some("Слишком низкий контраст текста.")
        } else if self.paste.is_some() {
            Some("Загрузите или закройте код темы.")
        } else {
            None
        }
    }
    fn edit_colors(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let p = ui.painter().clone();
        let gap = (r.height() - 39.) / 4.;
        let name = area(r.left(), r.top(), r.width(), 39.);
        p.rect_filled(name, 9, s.surface);
        let mut u = child(ui, name.shrink2(vec2(12., 4.)), "name");
        let text = egui::TextEdit::singleline(&mut self.draft.name)
            .id(Id::new(("theme-name", self.epoch)))
            .font(FontId::proportional(14.))
            .vertical_align(Align::Center)
            .hint_text("Название темы")
            .char_limit(30)
            .frame(false);
        let hit = u.add_sized(u.available_size(), text);
        if hit.has_focus() {
            p.rect_stroke(name, 9, Stroke::new(1.0_f32, s.key), StrokeKind::Inside);
        }
        if hit.changed() {
            self.dirty();
        }
        for (i, key) in ["Фон", "Панели", "Текст", "Акцент"].iter().enumerate()
        {
            let cy = name.bottom() + gap * (i as f32 + 0.5);
            label(&p, pos2(r.left() + 2., cy), key, 14., s.text);
            let field = area(r.right() - 137., cy - 16., 94., 32.);
            let mut u = child(ui, field.shrink2(vec2(5., 1.)), key);
            let input = egui::TextEdit::singleline(&mut self.colors[i])
                .id(Id::new(("theme-hex", i, self.epoch)))
                .font(FontId::monospace(14.))
                .vertical_align(Align::Center)
                .char_limit(7)
                .frame(false);
            let edit = u.add_sized(u.available_size(), input);
            let current = from_hex(&self.colors[i]);
            if current.is_none() || edit.has_focus() {
                p.rect_stroke(
                    field,
                    7,
                    Stroke::new(1.0_f32, if current.is_some() { s.key } else { s.alert }),
                    StrokeKind::Inside,
                );
            }
            if edit.changed() {
                self.dirty();
            }
            let color = match i {
                0 => &mut self.draft.background,
                1 => &mut self.draft.surface,
                2 => &mut self.draft.text,
                _ => &mut self.draft.accent,
            };
            if let Some(rgb) = current {
                *color = rgb;
            }
            let swatch = centered(pos2(r.right() - 17., cy), 32., 27.);
            let mut u = child(ui, swatch, &format!("swatch-{i}"));
            u.spacing_mut().interact_size = swatch.size();
            let pick = u
                .color_edit_button_srgb(color)
                .on_hover_text(format!("Изменить цвет: {key}"));
            if pick.changed() {
                self.colors[i] = to_hex(*color);
                self.dirty();
            }
        }
    }
    fn graphic(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let p = ui.painter().clone();
        let preview = area(r.left(), r.top(), r.width(), r.height() - 47.);
        if let Some(input) = &mut self.paste {
            p.rect_filled(preview, 13, s.surface);
            let mut u = child(ui, preview.shrink(12.), "profile-in");
            egui::ScrollArea::vertical().show(&mut u, |ui| {
                ui.add(
                    egui::TextEdit::multiline(input)
                        .frame(false)
                        .char_limit(2048)
                        .desired_rows(9)
                        .desired_width(ui.available_width())
                        .hint_text("Вставьте код темы skyfade")
                        .font(FontId::monospace(13.)),
                );
            });
            let row = area(r.left(), preview.bottom() + 9., (r.width() - 9.) / 2., 35.);
            if s.button(ui, row, "load-style", "Загрузить", Tone::Plain, true)
                .clicked()
            {
                match CustomTheme::from_profile_json(input) {
                    Ok(t) => self.choose(t, None, false),
                    Err(e) => self.feedback = Some(e),
                }
            }
            if s.button(
                ui,
                row.translate(vec2(row.width() + 9., 0.)),
                "close-paste",
                "Отмена",
                Tone::Quiet,
                true,
            )
            .clicked()
            {
                self.paste = None;
                self.feedback = None;
            }
            return;
        }
        let color = Skin::from_theme(&self.draft);
        let art = preview.shrink(1.);
        box_at(&p, art, 10, color.bg, color.line);
        let inset = art.shrink(2.);
        let rail_w = (inset.width() * 0.19).min(60.);
        let rail = area(inset.left(), inset.top(), rail_w, inset.height());
        p.rect_filled(rail, 5, color.nav);
        p.vline(
            rail.right(),
            rail.y_range(),
            Stroke::new(1.0_f32, color.line),
        );
        aperture(&p, rail.center_top() + vec2(0., 21.), 15., color.key);
        for i in 0..3 {
            let top = rail.top() + 39. + i as f32 * 15.;
            p.rect_filled(
                area(rail.left() + 8., top, rail.width() - 16., 5.),
                2,
                color.hover,
            );
        }
        let right = area(
            rail.right(),
            inset.top(),
            inset.width() - rail.width(),
            inset.height(),
        );
        p.hline(
            right.x_range(),
            right.top() + 27.,
            Stroke::new(1.0_f32, color.line),
        );
        let c = right.center();
        let w = right.width() * 0.83;
        p.text(
            c,
            Align2::CENTER_CENTER,
            "С чего начнём?",
            bold(16.),
            color.text,
        );
        let field = centered(
            c + vec2(0., preview.height() * 0.265),
            w,
            (preview.height() * 0.25).clamp(34., 52.),
        );
        box_at(&p, field, 8, color.surface, color.line);
        label(
            &p,
            field.left_center() + vec2(13., 0.),
            "Сообщение",
            13.,
            color.muted,
        );
        let send = centered(field.right_center() - vec2(21., 0.), 22., 22.);
        p.rect_filled(send, 5, color.key);
        Symbol::Send.draw(&p, send.center(), 13., color.key_on);
        let chips = samples();
        let w = (r.width() - 8.) / 3.;
        for (i, t) in chips.into_iter().enumerate() {
            let item = area(r.left() + i as f32 * (w + 4.), r.bottom() - 34., w, 33.);
            let hit = touch(ui, item, ("inspiration", i), &t.name, true);
            let hover = tween(ui, &hit, hit.hovered());
            if hover > 0. {
                p.rect_filled(item, 7, mix(s.bg, s.hover, hover));
            }
            let c = Skin::from_theme(&t);
            let x = item.left() + if w > 98. { 12. } else { 7. };
            p.circle(
                pos2(x, item.center().y),
                6.,
                c.accent,
                Stroke::new(0.7_f32, c.nav),
            );
            label(
                &p,
                pos2(x + 11., item.center().y),
                &t.name,
                if w > 100. { 12.5 } else { 11. },
                s.muted,
            );
            if hit.on_hover_text("Попробовать эту палитру").clicked() {
                self.choose(t, None, false);
            }
        }
    }
}
impl Desk {
    pub(super) fn themes(&mut self, ui: &mut Ui, r: Rect, s: Skin) {
        let Some(editor) = &mut self.appearance.editing else {
            return;
        };
        let bank = &mut self.appearance.bank;
        let p = ui.painter().clone();
        let short_screen = r.height() < 600.;
        let b = centered(
            r.center(),
            (r.width() - 54.).min(758.),
            r.height().min(668.) - 32.,
        );
        let y = b.top();
        p.text(
            b.left_top() + vec2(0., 13.),
            Align2::LEFT_CENTER,
            "Оформление",
            bold(25.),
            s.text,
        );
        let reduced = area(b.right() - 204., b.top() - 3., 204., 34.);
        let toggle = touch(ui, reduced, "reduce", "Меньше движения", true);
        label(
            &p,
            reduced.left_center() + vec2(14., 0.),
            "Меньше движения",
            13.,
            s.muted,
        );
        let c = reduced.right_center() - vec2(21., 0.);
        let track = centered(c, 35., 21.);
        let phase = tween(ui, &toggle, editor.reduced);
        p.rect_filled(track, 11, mix(s.line, s.key, phase));
        p.circle_filled(
            c + vec2(14. * phase - 7., 0.),
            7.,
            mix(s.muted, s.key_on, phase),
        );
        if toggle.clicked() {
            editor.reduced = !editor.reduced;
        }
        s.ring(ui, reduced, &toggle);
        let by = y + if short_screen { 43. } else { 55. };
        let widths = (b.width() - 26.) * 0.25;
        for (i, choice) in Choice::ALL.iter().copied().enumerate() {
            let cell = area(b.left() + i as f32 * (widths + 8.5), by, widths, 38.);
            if s.button(
                ui,
                cell,
                choice.label(),
                choice.label(),
                if editor.choice == Some(choice) {
                    Tone::Selected
                } else {
                    Tone::Plain
                },
                true,
            )
            .clicked()
            {
                editor.choose(preset(choice, ui.ctx().system_theme()), Some(choice), false);
            }
        }
        let split = (b.width() * 0.435).clamp(273., 328.);
        let controls_y = by + if short_screen { 97. } else { 116. };
        let buttons = area(b.left(), b.bottom() - 39., b.width(), 39.);
        let area_h = buttons.top() - controls_y - if short_screen { 48. } else { 68. };
        let left = area(b.left(), controls_y, split, area_h);
        let right = area(
            left.right() + 30.,
            controls_y,
            b.width() - split - 30.,
            area_h,
        );
        let row = controls_y - 29.;
        p.text(
            pos2(b.left(), row),
            Align2::LEFT_CENTER,
            "Своя тема",
            bold(15.),
            s.text,
        );
        if !bank.themes().is_empty() {
            let choose = area(left.right() - 152., row - 16., 152., 32.);
            let response = s.button(ui, choose, "saved", "Мои темы", Tone::Quiet, true);
            let popup = ui.make_persistent_id("my-themes");
            if response.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            Symbol::Down.draw(&p, choose.right_center() - vec2(17., 0.), 15., s.faint);
            egui::popup_below_widget(
                ui,
                popup,
                &response,
                egui::PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(197.);
                    egui::ScrollArea::vertical()
                        .max_height(225.)
                        .show(ui, |ui| {
                            for t in bank.themes() {
                                let (_, r) = ui.allocate_space(vec2(197., 29.));
                                let hit = touch(ui, r, ("profile", &t.name), &t.name, true);
                                if hit.hovered() {
                                    ui.painter().rect_filled(r, 6, s.hover);
                                }
                                ui.painter().circle_filled(
                                    r.left_center() + vec2(12., 0.),
                                    6.,
                                    Skin::from_theme(t).accent,
                                );
                                short(
                                    ui.painter(),
                                    area(r.left() + 27., r.top(), r.width() - 32., r.height()),
                                    &t.name,
                                    13.,
                                    s.text,
                                );
                                if hit.clicked() {
                                    editor.choose(t.clone(), None, true);
                                }
                            }
                        });
                },
            );
        }
        let invalid = editor.invalid(bank);
        let copy = centered(pos2(right.right() - 17., row), 32., 32.);
        if s.icon_button(
            ui,
            copy,
            "copy-theme",
            Symbol::Copy,
            "Скопировать код темы без чатов и снимков",
            invalid.is_none(),
        )
        .clicked()
        {
            match editor.draft.to_profile_json() {
                Ok(json) => {
                    ui.ctx().copy_text(json);
                    editor.feedback = Some("Код темы скопирован.".into());
                }
                Err(e) => editor.feedback = Some(e),
            }
        }
        if s.button(
            ui,
            area(copy.left() - 132., row - 16., 124., 32.),
            "import",
            "Вставить код",
            Tone::Quiet,
            true,
        )
        .clicked()
        {
            editor.paste = Some(String::new());
            editor.feedback = None;
        }
        editor.edit_colors(ui, left, s);
        editor.graphic(ui, right, s);
        let invalid = editor.invalid(bank);
        let ratio = editor.draft.contrast();
        let contrast = if ratio < 4.5 {
            format!("Контраст {ratio:.1}:1. Рекомендуется не меньше 4,5:1.")
        } else {
            format!("Контраст текста  {ratio:.1}:1")
        };
        let note = editor.feedback.as_deref().or(invalid).unwrap_or(&contrast);
        let feedback = area(
            b.left(),
            left.bottom() + 3.,
            b.width(),
            buttons.top() - left.bottom() - 6.,
        );
        prose(
            &p,
            feedback,
            note,
            13.,
            if invalid.is_some() || ratio < 4.5 {
                s.warning
            } else {
                s.muted
            },
        );
        let reset = area(b.left(), buttons.top(), 107., buttons.height());
        let reset_clicked = s
            .button(ui, reset, "revert", "Сбросить", Tone::Quiet, true)
            .clicked();
        let mut delete = false;
        if editor.source.is_some() {
            let text = if editor.deletion {
                "Точно удалить?"
            } else {
                "Удалить"
            };
            if s.button(
                ui,
                reset.translate(vec2(113., 0.)).expand2(vec2(7., 0.)),
                "delete-style",
                text,
                Tone::Danger,
                true,
            )
            .clicked()
            {
                if editor.deletion {
                    delete = true;
                } else {
                    editor.deletion = true;
                }
            }
        }
        let apply = area(b.right() - 175., buttons.top(), 175., buttons.height());
        let cancel = area(apply.left() - 112., buttons.top(), 102., buttons.height());
        let dismiss = s
            .button(ui, cancel, "leave-theme", "Отмена", Tone::Plain, true)
            .clicked();
        let saved = editor.source.as_deref() == Some(editor.draft.name.trim());
        let save_label = if editor.choice.is_some() {
            "Применить"
        } else if saved {
            "Обновить тему"
        } else {
            "Сохранить тему"
        };
        let save = s
            .button(
                ui,
                apply,
                "apply-theme",
                save_label,
                Tone::Primary,
                invalid.is_none(),
            )
            .clicked();
        if reset_clicked {
            self.appearance.open(ui.ctx());
        } else if dismiss {
            self.appearance.editing = None;
        } else if delete || (save && invalid.is_none()) {
            let mut next = bank.clone();
            if delete {
                if let Some(source) = &editor.source {
                    next.remove(source);
                }
            } else if let Some(choice) = editor.choice {
                next.select_preset(choice);
            } else if saved && bank.themes().contains(&editor.draft) {
                next.select_custom(&editor.draft.name);
            } else if let Err(e) = next.upsert(editor.draft.clone()) {
                editor.feedback = Some(e);
                return;
            }
            next.reduced_motion = editor.reduced;
            let stored = if cfg!(test) { Ok(()) } else { next.save() };
            self.appearance.bank = next;
            self.appearance.editing = None;
            self.appearance.applied = None;
            match stored {
                Ok(()) => self.note(
                    if delete {
                        "Тема удалена."
                    } else {
                        "Оформление сохранено."
                    },
                    Signal::Success,
                ),
                Err(e) => self.note(e, Signal::Warn),
            }
        }
    }
}
