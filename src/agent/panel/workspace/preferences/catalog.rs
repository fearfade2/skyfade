//! A single-line, virtualized model picker. Server-supplied IDs are never
//! used as egui keys or allowed to resize the popup.
use super::*;

const LINE: f32 = 30.;

impl Pilot {
    pub(super) fn catalog_picker(&mut self, ui: &mut Ui, at: Rect) -> Option<String> {
        let id = ui.id().with("choose-model");
        let popup = id.with("catalog");
        let button = ui
            .interact(at, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let label = "Выбрать модель";
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), label)
        });
        if button.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let open = ui.memory(|m| m.is_popup_open(popup));
        let hot = motion(ui, id.with("hover"), open || button.hovered(), 0.14);
        ui.painter()
            .rect_filled(at, 8, FIELD.lerp_to_gamma(CARD, hot));
        let edge = if button.has_focus() || open {
            self.accent
        } else {
            OUTLINE
        };
        ui.painter()
            .rect_stroke(at, 8, (1., edge), StrokeKind::Inside);
        left(
            ui,
            at.with_min_x(at.left() + 10.).with_max_x(at.right() - 23.),
            label,
            13.,
            WHITE,
        );
        icon(
            ui,
            at.right_center() - vec2(13., 0.),
            if open { Icon::ChevronUp } else { Icon::Down },
            INK,
        );
        if !open {
            return None;
        }
        if !ui.is_rect_visible(at) || !ui.is_enabled() {
            ui.memory_mut(|m| m.close_popup());
            return None;
        }
        let screen = ui.ctx().screen_rect();
        let bottom = screen.bottom() - at.bottom();
        let top = at.top() - screen.top();
        let above = bottom < 300. && top > bottom;
        let side = if above {
            egui::AboveOrBelow::Above
        } else {
            egui::AboveOrBelow::Below
        };
        let height = ((if above { top } else { bottom }) - 73.).clamp(64., 226.);
        let width = ui.available_width().clamp(240., 393.);
        let mut anchor = button.clone();
        let right = (at.right() + 107.).min(ui.clip_rect().right() - 3.);
        anchor.rect = Rect::from_min_size(
            pos2((right - width).max(5.), at.top()),
            vec2(width, at.height()),
        );
        let mut menu = region(ui, at, "catalog-style");
        menu.spacing_mut().menu_margin = 7.into();
        menu.visuals_mut().menu_corner_radius = 12.into();
        menu.visuals_mut().window_fill = Color::from_rgb(27, 27, 30);
        menu.visuals_mut().window_stroke = Stroke::new(1_f32, STROKE);
        let mut selected = None;
        egui::popup::popup_above_or_below_widget(
            &menu,
            popup,
            &anchor,
            side,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.set_width(width - 16.);
                let search_id = ui.id().with("catalog-query");
                if button.clicked() {
                    // Enter/Space can synthesize a click. Do not feed that
                    // same activation to the search box or the first option.
                    ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Space);
                    });
                    self.api.filter.clear();
                    self.api.cursor = self
                        .api
                        .models
                        .iter()
                        .position(|v| v == &self.provider.model)
                        .unwrap_or(0);
                    // The initial popup can be a hidden sizing pass; the
                    // opening click also steals focus from text widgets.
                    ui.data_mut(|d| d.insert_temp(search_id.with("opening"), true));
                    ui.ctx().request_repaint();
                }
                let refocus = !button.clicked()
                    && !ui.is_sizing_pass()
                    && ui
                        .data_mut(|d| d.remove_temp::<bool>(search_id.with("opening")))
                        .unwrap_or_default();
                if refocus {
                    ui.memory_mut(|m| m.request_focus(search_id));
                }
                let keys = !button.clicked() && ui.memory(|m| m.has_focus(search_id));
                let pressed =
                    |key| keys && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
                let up = pressed(egui::Key::ArrowUp);
                let down = pressed(egui::Key::ArrowDown);
                let submit = pressed(egui::Key::Enter);
                let row = strip(ui, 32.);
                ui.painter().rect_filled(row, 7, BG);
                icon(ui, row.left_center() + vec2(16., 0.), Icon::Search, DIM);
                let box_rect = row.with_min_x(row.left() + 25.);
                let mut editor = region(ui, box_rect, "query-editor");
                let search = editor.put(
                    box_rect,
                    egui::TextEdit::singleline(&mut self.api.filter)
                        .id(search_id)
                        .frame(false)
                        .vertical_align(Align::Center)
                        .font(font(13., false))
                        .text_color(WHITE)
                        .char_limit(160)
                        .hint_text(Text::new("Найти по ID").size(13.).color(DIM))
                        .margin(egui::Margin::symmetric(6, 4))
                        .desired_width(box_rect.width() - 12.),
                );
                ui.add_space(6.);
                let query = self.api.filter.trim().to_ascii_lowercase();
                let choices: Vec<_> = self
                    .api
                    .models
                    .iter()
                    .filter(|s| query.is_empty() || s.to_ascii_lowercase().contains(&query))
                    .collect();
                if search.changed() {
                    self.api.cursor = 0;
                }
                if up {
                    self.api.cursor = self.api.cursor.saturating_sub(1);
                }
                if down {
                    self.api.cursor += 1;
                }
                self.api.cursor = self.api.cursor.min(choices.len().saturating_sub(1));
                if submit {
                    selected = choices.get(self.api.cursor).map(|id| (*id).clone());
                }
                if choices.is_empty() {
                    let body = strip(ui, height);
                    text(
                        ui,
                        body.center(),
                        Align2::CENTER_CENTER,
                        "Нет совпадений",
                        13.,
                        CAPTION,
                        false,
                    );
                } else {
                    let mut area = egui::ScrollArea::vertical()
                        .id_salt("catalog-items")
                        .auto_shrink([false, false])
                        .max_height(height);
                    if up || down || search.changed() || button.clicked() {
                        let top = ((self.api.cursor as f32 + 0.5) * LINE - height * 0.5).max(0.);
                        area = area.vertical_scroll_offset(top);
                    }
                    area.show_rows(ui, LINE, choices.len(), |ui, range| {
                        for i in range {
                            let name = choices[i];
                            let slot = strip(ui, LINE);
                            let current = self.provider.model == *name;
                            let option = ui
                                .interact(slot, ui.id().with(("model", i)), Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(name);
                            option.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    current,
                                    name,
                                )
                            });
                            if option.hovered()
                                || option.has_focus()
                                || (keys && self.api.cursor == i)
                            {
                                ui.painter().rect_filled(slot, 7, STROKE);
                            }
                            left(
                                ui,
                                slot.with_min_x(slot.left() + 9.)
                                    .with_max_x(slot.right() - 29.),
                                name,
                                13.,
                                WHITE,
                            );
                            if current {
                                icon(
                                    ui,
                                    slot.right_center() - vec2(16., 0.),
                                    Icon::Check,
                                    self.accent,
                                );
                            }
                            if option.clicked() {
                                selected = Some(name.clone());
                            }
                        }
                    });
                }
            },
        );
        if selected.is_some() {
            ui.memory_mut(|m| {
                m.close_popup();
                m.request_focus(id);
            });
        }
        selected
    }
}
