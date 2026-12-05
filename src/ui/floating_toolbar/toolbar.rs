//! Floating Selection Toolbar Implementation
//!
//! Floating toolbar for object customization.

use crate::drawings::DrawingToolType;
use crate::icons::icons;
use crate::localization as l10n;
use crate::model::LineStyle;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui::context_menu::drawing::{DrawingContextMenu, DrawingContextMenuAction};
use crate::ui::dialogs::templates::{TemplateMenu, drawing_template_key_prefix};
use crate::ui_kit::buttons::{ButtonSize, IconButton};
use crate::ui_kit::color_picker::keep_opacity;
use crate::ui_kit::ext::UiExt;
use crate::ui_kit::{ColorPicker, ColorPickerState};
use crate::widget::Chart;
use egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};

/// Action that can be triggered from the floating toolbar
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FloatingToolbarAction {
    /// Change a color slot (index, new color)
    ChangeColor(usize, Color32),
    /// Change the stroke width in pixels.
    ChangeWidth(f32),
    /// Change the stroke pattern.
    ChangeStyle(LineStyle),
    /// An entry from the drawing context menu.
    DrawingMenu(DrawingContextMenuAction),
    /// Open settings dialog
    OpenSettings,
    /// Add an alert on the selected object
    AddAlert,
    /// Duplicate the selected object
    Duplicate,
    /// Delete the selected object
    Delete,
    /// Toggle lock state
    ToggleLock,
    /// Toggle visibility
    ToggleVisibility,
    /// Close the toolbar
    Close,
}

/// Configuration for color slots shown in toolbar
#[derive(Clone, Debug)]
pub struct ColorSlot {
    /// Text displayed by the component.
    pub label: &'static str,
    /// Color.
    pub color: Color32,
}

/// Floating selection toolbar state
#[derive(Clone, Debug)]
pub struct FloatingSelectionToolbar {
    /// Whether toolbar is visible
    visible: bool,
    /// Current position
    position: Pos2,
    /// Color slots to display (mutable for color picker)
    color_slots: Vec<ColorSlot>,
    /// Palette state per colour slot
    pickers: Vec<ColorPickerState>,
    /// Line width of the selected drawing, when its tool draws it
    width: Option<f32>,
    /// Line style of the selected drawing, when its tool draws it
    line_style: Option<LineStyle>,
    /// Symbol and id of the drawing the toolbar follows
    selected: Option<(String, usize)>,
    /// Whether the toolbar shows only the controls a drawing tool starts from
    minimal: bool,
    /// Saved drawing templates as their stored key and display name
    templates: Vec<(String, String)>,
    /// Key prefix of the active tool's templates
    template_prefix: String,
    /// Whether the Templates menu is open
    templates_open: bool,
    /// Whether a custom colour gesture is still open as one undo step
    colour_drag: bool,
    /// The "More" menu
    menu: DrawingContextMenu,
    /// Whether object is locked
    is_locked: bool,
    /// Whether object is visible
    is_visible: bool,
    /// Whether to offer an alert on the object
    alert_available: bool,
    /// Last rendered rect (for hit testing)
    last_rect: Rect,
}

impl Default for FloatingSelectionToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl FloatingSelectionToolbar {
    /// Create a new hidden floating selection toolbar at the default position
    pub fn new() -> Self {
        Self {
            visible: false,
            position: Pos2::new(
                DESIGN_TOKENS.sizing.floating_toolbar.default_x,
                DESIGN_TOKENS.sizing.floating_toolbar.default_y,
            ),
            color_slots: Vec::new(),
            pickers: Vec::new(),
            width: None,
            line_style: None,
            selected: None,
            minimal: false,
            templates: Vec::new(),
            template_prefix: String::new(),
            templates_open: false,
            colour_drag: false,
            menu: DrawingContextMenu::new(),
            is_locked: false,
            is_visible: true,
            alert_available: false,
            last_rect: Rect::NOTHING,
        }
    }

    /// Show the toolbar at a specific position
    pub fn show_at(&mut self, position: Pos2) {
        self.visible = true;
        self.position = position;
    }

    /// Hide the toolbar
    pub fn hide(&mut self) {
        self.visible = false;
        self.selected = None;
        self.minimal = false;
        self.templates_open = false;
        self.pickers.clear();
        self.menu.close();
    }

    /// The toolbar's top-left corner, as the user last left it.
    pub fn position(&self) -> Pos2 {
        self.position
    }

    /// Put the toolbar where the user left it.
    pub fn set_position(&mut self, position: Pos2) {
        self.position = position;
    }

    /// Offer these saved templates in the quick panel, as their stored key and display name.
    pub fn set_templates(&mut self, templates: Vec<(String, String)>) {
        self.templates = templates;
    }

    /// Check if toolbar is visible
    #[allow(clippy::misnamed_getters)]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Check if a point is inside the toolbar area (for hit testing)
    pub fn contains_point(&self, point: Pos2) -> bool {
        self.visible && self.last_rect.contains(point)
    }

    /// Set the color slots to display
    pub fn set_colors(&mut self, slots: Vec<ColorSlot>) {
        self.color_slots = slots;
    }

    /// Get mutable reference to color slots (for updating from outside)
    pub fn color_slots_mut(&mut self) -> &mut Vec<ColorSlot> {
        &mut self.color_slots
    }

    /// Set locked state
    pub fn set_locked(&mut self, locked: bool) {
        self.is_locked = locked;
    }

    /// Set visibility state
    pub fn set_object_visible(&mut self, visible: bool) {
        self.is_visible = visible;
    }

    /// Show the Add alert button, for an object an alert can follow, such as a drawing with
    /// [`alert_levels`](crate::drawings::Drawing::alert_levels). Hidden by default.
    pub fn set_alert_available(&mut self, available: bool) {
        self.alert_available = available;
    }

    /// Follow the selected drawing, applying quick style edits as undoable chart actions.
    /// Returns menu actions for the host's dialogs, clipboard and drawing commands.
    /// Call each frame, including after deselection, to finish a continuous colour edit.
    pub fn show_and_apply(
        &mut self,
        ui: &mut Ui,
        chart: &mut Chart,
    ) -> Option<DrawingContextMenuAction> {
        if self.colour_drag && !ui.input(|i| i.pointer.any_down()) {
            chart.user_action(|chart| chart.drawings_mut().end_drag_handle());
            self.colour_drag = false;
        }
        let drawing = chart.drawings().sel_drawing().and_then(|id| {
            chart
                .drawings()
                .drawings
                .iter()
                .find(|d| d.id == id && d.visible && d.completed)
        });
        let Some(drawing) = drawing else {
            let Some(tool) = chart.drawings().active_tool() else {
                self.hide();
                return None;
            };
            self.minimal = true;
            self.visible = true;
            self.selected = None;
            self.menu.close();
            self.pickers.clear();
            self.template_prefix =
                drawing_template_key_prefix(tool, chart.drawings().active_custom_tool());
            let action = self.show_with_shortcuts(ui, chart.shortcuts())?;
            return match action {
                FloatingToolbarAction::DrawingMenu(action) => Some(action),
                _ => None,
            };
        };
        self.minimal = false;
        let id = drawing.id;
        self.template_prefix =
            drawing_template_key_prefix(drawing.tool_type, drawing.custom_tool.as_deref());
        let selected = (chart.symbol().to_owned(), id);
        if self.selected.as_ref() != Some(&selected) {
            self.hide();
            self.visible = true;
            self.selected = Some(selected);
        }
        self.set_locked(drawing.locked);
        self.set_object_visible(drawing.visible);
        // A sticker's art and the ghost feed's candles keep their own colours.
        self.set_colors(
            if matches!(
                drawing.tool_type,
                DrawingToolType::Sticker | DrawingToolType::GhostFeed
            ) {
                Vec::new()
            } else {
                vec![ColorSlot {
                    label: if drawing.tool_type.is_text_annotation() {
                        "Text color"
                    } else {
                        "Line color"
                    },
                    color: drawing.color32(),
                }]
            },
        );
        if drawing.tool_type.supports_fill() {
            self.color_slots.push(ColorSlot {
                label: "Fill color",
                color: drawing.fill_color32().unwrap_or(Color32::TRANSPARENT),
            });
        }
        // A line's text keeps its own colour: the quick panel offers it beside the line's.
        if !drawing.tool_type.is_text_annotation()
            && let Some([r, g, b, a]) = drawing.text_color
        {
            self.color_slots.push(ColorSlot {
                label: "Text color",
                color: Color32::from_rgba_unmultiplied(r, g, b, a),
            });
        }
        self.width = drawing
            .tool_type
            .supports_line_width()
            .then_some(drawing.stroke_width);
        self.line_style = drawing
            .tool_type
            .supports_line_style()
            .then_some(drawing.line_style);
        // Refresh context without reopening the menu or resetting its dismiss state.
        if !self.menu.is_open() {
            self.menu.open_on(ui.ctx(), chart, self.position, id);
            self.menu.close();
        }
        let action = self.show_with_shortcuts(ui, chart.shortcuts())?;
        match action {
            FloatingToolbarAction::ChangeColor(slot, color) => {
                let down = ui.input(|i| i.pointer.any_down());
                let text = slot > 0
                    && self
                        .color_slots
                        .get(slot)
                        .is_some_and(|slot| slot.label == "Text color");
                chart.user_action(|chart| {
                    let edit = |drawing: &mut crate::drawings::Drawing| {
                        if text {
                            drawing.text_color = Some(color.to_srgba_unmultiplied());
                        } else if slot == 0 {
                            drawing.recolor(color.to_srgba_unmultiplied());
                        } else {
                            drawing.fill_color = Some(color.to_srgba_unmultiplied());
                        }
                    };
                    if down {
                        chart.drawings_mut().drag_edit_drawing(id, edit);
                    } else {
                        chart.drawings_mut().edit_drawing(id, edit);
                    }
                    chart.drawings_mut().remember_current(id);
                });
                self.colour_drag = down;
            }
            FloatingToolbarAction::ChangeWidth(width) => chart.user_action(|chart| {
                chart
                    .drawings_mut()
                    .edit_drawing(id, |d| d.stroke_width = width);
                chart.drawings_mut().remember_current(id);
            }),
            FloatingToolbarAction::ChangeStyle(style) => chart.user_action(|chart| {
                chart
                    .drawings_mut()
                    .edit_drawing(id, |d| d.line_style = style);
                chart.drawings_mut().remember_current(id);
            }),
            FloatingToolbarAction::OpenSettings => return Some(DrawingContextMenuAction::Edit),
            FloatingToolbarAction::Duplicate => return Some(DrawingContextMenuAction::Clone),
            FloatingToolbarAction::ToggleLock => return Some(DrawingContextMenuAction::Lock),
            FloatingToolbarAction::ToggleVisibility => return Some(DrawingContextMenuAction::Hide),
            FloatingToolbarAction::Delete => return Some(DrawingContextMenuAction::Delete),
            FloatingToolbarAction::AddAlert => {
                return self
                    .menu
                    .alert
                    .clone()
                    .map(|alert| DrawingContextMenuAction::AddAlert(Box::new(alert)));
            }
            FloatingToolbarAction::DrawingMenu(DrawingContextMenuAction::ReversePosition) => {
                let _ = chart.reverse_position_drawing(id);
            }
            FloatingToolbarAction::DrawingMenu(action)
                if !action.apply_interval_visibility(chart, id) =>
            {
                return Some(action);
            }
            _ => {}
        }
        ui.ctx().request_repaint();
        None
    }

    /// The toolbar's measured size, or its typical size before its first frame.
    fn size(&self) -> Vec2 {
        if self.last_rect.is_finite() {
            self.last_rect.size()
        } else {
            // A line drawing's width until egui has measured the bar once.
            Vec2::new(332.0, DESIGN_TOKENS.sizing.floating_toolbar.height)
        }
    }

    /// Render the toolbar.
    pub fn show(&mut self, ui: &mut Ui) -> Option<FloatingToolbarAction> {
        self.show_with_shortcuts(ui, &crate::widget::ShortcutMap::default())
    }

    fn show_with_shortcuts(
        &mut self,
        ui: &mut Ui,
        shortcuts: &crate::widget::ShortcutMap,
    ) -> Option<FloatingToolbarAction> {
        if !self.visible {
            return None;
        }
        let bounds = ui.ctx().content_rect();
        let size = self.size();
        self.position.x = self
            .position
            .x
            .min(bounds.right() - size.x)
            .max(bounds.left());
        self.position.y = self
            .position
            .y
            .min(bounds.bottom() - size.y)
            .max(bounds.top());
        self.pickers
            .resize_with(self.color_slots.len(), ColorPickerState::default);
        let mut action = None;
        let area = egui::Area::new(egui::Id::unique("floating_selection_toolbar"))
            .fixed_pos(self.position)
            .default_size(size)
            .movable(false)
            .constrain_to(bounds)
            .order(egui::Order::Middle)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(bounds.width());
                egui::Frame::popup(ui.style())
                    .corner_radius(ui.active_theme().radius.md)
                    .inner_margin(egui::Margin::symmetric(
                        ui.active_theme().spacing.md as i8,
                        ui.active_theme().spacing.sm as i8,
                    ))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = ui.active_theme().spacing.sm;
                            let drag = Self::render_drag_handle(ui);
                            if drag.dragged() {
                                self.position += drag.drag_delta();
                            }
                            Self::render_separator(ui);
                            self.templates_button(ui, &mut action);
                            if !self.minimal {
                            ui.add_enabled_ui(!self.is_locked, |ui| {
                                ui.horizontal(|ui| {
                                    for (idx, slot) in self.color_slots.iter_mut().enumerate() {
                                        let picker = &mut self.pickers[idx];
                                        picker.sel_color = slot.color;
                                        let custom = picker.custom_mode;
                                        let text = slot.label == "Text color";
                                        let picked =
                                            ColorPicker::new(picker, ("selection_color", idx))
                                                .well_size(ButtonSize::SM.pixels())
                                                .icon(text.then_some(&icons::TEXT))
                                                .show(ui);
                                        picked
                                            .response
                                            .on_hover_text(l10n::text(ui.ctx(), slot.label));
                                        if let Some(color) = picked.inner {
                                            let color = keep_opacity(
                                                color,
                                                slot.color,
                                                custom || picker.custom_mode,
                                            );
                                            if color != slot.color {
                                                slot.color = color;
                                                action = Some(FloatingToolbarAction::ChangeColor(
                                                    idx, color,
                                                ));
                                            }
                                        }
                                    }
                                    if let Some(width) = &mut self.width
                                        && ui.combo_select_width(
                                            "selection_width",
                                            width,
                                            [1.0, 2.0, 3.0, 4.0],
                                            |v| format!("{v} px"),
                                            48.0,
                                        )
                                    {
                                        action = Some(FloatingToolbarAction::ChangeWidth(*width));
                                    }
                                    let ctx = ui.ctx().clone();
                                    if let Some(style) = &mut self.line_style
                                        && ui.combo_select_width(
                                            "selection_style",
                                            style,
                                            LineStyle::all().iter().copied(),
                                            |v| l10n::text(&ctx, v.name()),
                                            72.0,
                                        )
                                    {
                                        action = Some(FloatingToolbarAction::ChangeStyle(*style));
                                    }
                                });
                            });
                            Self::render_separator(ui);
                            if IconButton::new(&icons::SETTINGS)
                                .size(ButtonSize::SM)
                                .tooltip("Settings")
                                .show(ui)
                                .clicked()
                            {
                                action = Some(FloatingToolbarAction::OpenSettings);
                            }
                            if self.menu.position_direction_available()
                                && IconButton::new(&icons::ROTATE_CCW)
                                    .size(ButtonSize::SM)
                                    .tooltip("Reverse position")
                                    .enabled(!self.is_locked)
                                    .show(ui)
                                    .clicked()
                            {
                                action = Some(FloatingToolbarAction::DrawingMenu(
                                    DrawingContextMenuAction::ReversePosition,
                                ));
                            }
                            if self.alert_available
                                && IconButton::new(&icons::ALERTS)
                                    .size(ButtonSize::SM)
                                    .tooltip("Add alert")
                                    .show(ui)
                                    .clicked()
                            {
                                action = Some(FloatingToolbarAction::AddAlert);
                            }
                            if IconButton::new(if self.is_locked {
                                &icons::LOCK
                            } else {
                                &icons::UNLOCK
                            })
                            .size(ButtonSize::SM)
                            .tooltip(if self.is_locked { "Unlock" } else { "Lock" })
                            .show(ui)
                            .clicked()
                            {
                                action = Some(FloatingToolbarAction::ToggleLock);
                            }
                            if IconButton::new(&icons::TRASH)
                                .size(ButtonSize::SM)
                                .tooltip("Delete")
                                .enabled(!self.is_locked)
                                .show(ui)
                                .clicked()
                            {
                                action = Some(FloatingToolbarAction::Delete);
                            }
                            Self::render_separator(ui);
                            let more = IconButton::new(&icons::UI_MORE_HORIZONTAL)
                                .size(ButtonSize::SM)
                                .tooltip("More")
                                .show(ui);
                            if more.clicked() {
                                self.menu.set_context(
                                    self.menu.drawing_type.clone(),
                                    self.is_locked,
                                    self.is_visible,
                                );
                                self.menu.open(
                                    more.rect.left_bottom(),
                                    self.menu.drawing_id.unwrap_or_default(),
                                );
                            }
                            }
                        });
                    });
            });
        self.last_rect = area.response.rect;
        // Keep the next frame's anchor in step with egui's measured, constrained surface.
        if !ui.input(|i| i.pointer.any_down()) {
            self.position = self.last_rect.min;
        }
        self.menu
            .show_with_shortcuts(ui.ctx(), &ui.active_theme(), shortcuts);
        let menu_action = self.menu.take_action();
        if menu_action != DrawingContextMenuAction::None {
            action = Some(match menu_action {
                DrawingContextMenuAction::Edit => FloatingToolbarAction::OpenSettings,
                DrawingContextMenuAction::Clone => FloatingToolbarAction::Duplicate,
                DrawingContextMenuAction::Lock => FloatingToolbarAction::ToggleLock,
                DrawingContextMenuAction::Hide => FloatingToolbarAction::ToggleVisibility,
                DrawingContextMenuAction::Delete => FloatingToolbarAction::Delete,
                action => FloatingToolbarAction::DrawingMenu(action),
            });
        }
        action
    }

    /// The quick panel's Templates button and its "Apply Default Drawing Template" list.
    fn templates_button(&mut self, ui: &mut Ui, action: &mut Option<FloatingToolbarAction>) {
        let theme = ui.active_theme();
        let button = IconButton::new(&icons::TEMPLATE)
            .size(ButtonSize::SM)
            .tooltip("Templates")
            .show(ui);
        if button.clicked() {
            self.templates_open = !self.templates_open;
        }
        if !self.templates_open {
            return;
        }
        let width = DESIGN_TOKENS.sizing.settings_dialog.template_menu_width;
        let max_height = DESIGN_TOKENS
            .sizing
            .settings_dialog
            .template_menu_max_height;
        let templates: Vec<(String, String)> = self
            .templates
            .iter()
            .filter(|(key, _)| key.starts_with(&self.template_prefix))
            .cloned()
            .collect();
        let mut open = self.templates_open;
        let frame = TemplateMenu::popup_frame(ui, &theme);
        egui::Popup::menu(&button)
            .open_bool(&mut open)
            .align(egui::RectAlign::BOTTOM_START)
            .gap(theme.spacing.xs)
            .width(width)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(frame)
            .show(|ui| {
                ui.set_width(width);
                if !self.minimal
                    && let Some((_, id)) = &self.selected
                    && TemplateMenu::row(
                        ui,
                        &theme,
                        &l10n::text(ui.ctx(), "Save Drawing Template As..."),
                        false,
                        true,
                    )
                    .0
                {
                    self.templates_open = false;
                    *action = Some(FloatingToolbarAction::DrawingMenu(
                        DrawingContextMenuAction::SaveTemplate(*id),
                    ));
                }
                if TemplateMenu::row(
                    ui,
                    &theme,
                    &l10n::text(ui.ctx(), "Apply Default Drawing Template"),
                    false,
                    true,
                )
                .0
                {
                    self.templates_open = false;
                    *action = Some(FloatingToolbarAction::DrawingMenu(
                        DrawingContextMenuAction::ApplyDefaultTemplate,
                    ));
                }
                if templates.is_empty() {
                    return;
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(max_height)
                    .show(ui, |ui| {
                        for (key, name) in &templates {
                            let (load, delete) = TemplateMenu::row(ui, &theme, name, true, true);
                            if load {
                                self.templates_open = false;
                                *action = Some(FloatingToolbarAction::DrawingMenu(
                                    DrawingContextMenuAction::ApplyTemplate(key.clone()),
                                ));
                            } else if delete {
                                *action = Some(FloatingToolbarAction::DrawingMenu(
                                    DrawingContextMenuAction::DeleteTemplate(key.clone()),
                                ));
                            }
                        }
                    });
            });
        self.templates_open = open && self.templates_open;
    }

    fn render_drag_handle(ui: &mut Ui) -> egui::Response {
        let size = Vec2::new(
            ui.active_theme().spacing.lg + ui.active_theme().spacing.md,
            DESIGN_TOKENS.sizing.floating_toolbar.drag_handle_height,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::DRAG);

        let painter = ui.painter();
        let dot_color = ui.style().visuals.text_color().gamma_multiply(0.4);
        let dot_size = DESIGN_TOKENS.sizing.floating_toolbar.dot_size;
        let dot_spacing = DESIGN_TOKENS.sizing.floating_toolbar.dot_spacing;

        // Draw 6-dot drag handle pattern (2 columns, 3 rows)
        let start_x = rect.center().x - dot_spacing / 2.0;
        let start_y = rect.center().y - dot_spacing;

        for col in 0..2 {
            for row in 0..3 {
                let x = start_x + col as f32 * dot_spacing;
                let y = start_y + row as f32 * dot_spacing;
                painter.circle_filled(Pos2::new(x, y), dot_size, dot_color);
            }
        }
        response.on_hover_cursor(egui::CursorIcon::Grab)
    }

    fn render_separator(ui: &mut Ui) {
        let height = DESIGN_TOKENS.sizing.floating_toolbar.separator_height;
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(DESIGN_TOKENS.stroke.hairline, height),
            Sense::hover(),
        );
        let painter = ui.painter();
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        painter.line_segment(
            [
                Pos2::new(rect.center().x, rect.min.y),
                Pos2::new(rect.center().x, rect.max.y),
            ],
            stroke,
        );
        ui.space_xs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text a frame painted, in paint order.
    fn painted_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            collect(&clipped.shape, &mut out);
        }
        out
    }

    /// A palette swatch keeps the opacity of a translucent line, such as a highlighter's, and of
    /// a fill.
    #[test]
    fn palette_colours_keep_each_slot_opacity() {
        use crate::ui_kit::color_picker::MAIN_COLORS;
        let swatch = MAIN_COLORS[3];
        let [r, g, b, _] = swatch.to_srgba_unmultiplied();
        for slot in 0..2 {
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            let mut toolbar = FloatingSelectionToolbar::new();
            toolbar.show_at(Pos2::new(100.0, 100.0));
            toolbar.set_colors(vec![
                ColorSlot {
                    label: "Line color",
                    color: Color32::from_rgba_unmultiplied(242, 54, 69, 51),
                },
                ColorSlot {
                    label: "Fill color",
                    color: Color32::from_rgba_unmultiplied(0, 188, 212, 51),
                },
            ]);
            let mut pickers = vec![ColorPickerState::default(); 2];
            pickers[slot].is_open = true;
            toolbar.pickers = pickers;
            let mut frame = |events| {
                let mut action = None;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| action = toolbar.show(ui),
                );
                let well = output.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == swatch => Some(r.rect.center()),
                    _ => None,
                });
                output.drop_without_applying_deltas();
                (well, action)
            };
            frame(vec![]);
            let pos = frame(vec![]).0.expect("the palette shows the swatch");
            let (_, action) = frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            let Some(FloatingToolbarAction::ChangeColor(picked, color)) = action else {
                panic!("slot {slot}: {action:?}");
            };
            assert_eq!(picked, slot);
            assert_eq!(color, Color32::from_rgba_unmultiplied(r, g, b, 51));
        }
    }

    /// Keyboard navigation announces each action, including the current lock and visibility state
    /// and the alert when it is available.
    #[test]
    fn action_buttons_have_accessible_names() {
        for locked in [false, true] {
            let ctx = egui::Context::default();
            let mut toolbar = FloatingSelectionToolbar::new();
            toolbar.show_at(Pos2::new(100.0, 100.0));
            toolbar.set_locked(locked);
            toolbar.set_object_visible(!locked);
            toolbar.set_alert_available(locked);
            let mut frame = |tab| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        events: if tab {
                            vec![egui::Event::Key {
                                key: egui::Key::Tab,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            }]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    |ui| {
                        toolbar.show(ui);
                    },
                )
            };
            frame(false).drop_without_applying_deltas();
            frame(false).drop_without_applying_deltas();
            let alert = locked.then_some("Add alert");
            for label in ["Templates", "Settings"]
                .into_iter()
                .chain(alert)
                .chain([if locked { "Unlock" } else { "Lock" }])
                .chain((!locked).then_some("Delete"))
                .chain(["More"])
            {
                let mut output = frame(true);
                let events = std::mem::take(&mut output.platform_output.events);
                output.drop_without_applying_deltas();
                assert!(
                    events
                        .iter()
                        .any(|event| { event.widget_info().label.as_deref() == Some(label) }),
                    "missing accessible name: {label}"
                );
            }
        }
    }

    /// The colour of a text annotation is its text's; a label on a line does not make the line's
    /// colour a text colour, although the colour paints both. A sticker and a ghost feed keep
    /// their own colours. Width and style are offered apart, each where the tool draws it.
    #[test]
    fn colour_slot_names_what_the_colour_paints() {
        use crate::drawings::{Drawing, DrawingToolType as Tool};
        for (tool, label, offers) in [
            (Tool::TrendLine, Some("Line color"), (true, true)),
            (Tool::TextLabel, Some("Text color"), (false, false)),
            (Tool::ArrowMarkUp, Some("Line color"), (false, false)),
            (Tool::ArrowMarker, Some("Line color"), (false, false)),
            (Tool::Pitchfork, Some("Line color"), (true, false)),
            (Tool::Tweet, Some("Text color"), (false, true)),
            (Tool::Sticker, None, (false, false)),
            (Tool::GhostFeed, None, (false, false)),
        ] {
            let mut chart = Chart::new(crate::model::BarData::new());
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.points = vec![Pos2::new(100.0, 100.0)];
            chart.drawings_mut().drawings = vec![drawing];
            chart.drawings_mut().select(7);
            let mut toolbar = FloatingSelectionToolbar::new();
            egui::Context::default()
                .run_ui(Default::default(), |ui| {
                    toolbar.show_and_apply(ui, &mut chart);
                })
                .drop_without_applying_deltas();
            assert_eq!(
                toolbar.color_slots.first().map(|slot| slot.label),
                label,
                "{tool:?}"
            );
            assert_eq!(
                (toolbar.width.is_some(), toolbar.line_style.is_some()),
                offers,
                "{tool:?}"
            );
        }
    }

    /// The colour slot recolours the whole badge of a price label: the border that shares the
    /// colour follows it, where it would otherwise stay behind as an outline in the old colour.
    #[test]
    fn colour_slot_recolours_a_price_label_with_its_border() {
        use crate::drawings::{Drawing, DrawingToolType};
        use crate::ui_kit::color_picker::{MAIN_COLORS, tests::click};
        let swatch = MAIN_COLORS[3];
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut label = Drawing::new(7, DrawingToolType::PriceLabel);
        // A border kept in the label's colour, as an older save holds it.
        label.border_color = Some(label.color);
        label.completed = true;
        label.points = vec![Pos2::new(100.0, 100.0)];
        chart.drawings_mut().drawings = vec![label];
        chart.drawings_mut().select(7);
        let mut toolbar = FloatingSelectionToolbar::new();
        let mut frame = |toolbar: &mut FloatingSelectionToolbar, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    toolbar.show_and_apply(ui, &mut chart);
                },
            );
            let well = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == swatch => Some(r.rect.center()),
                _ => None,
            });
            output.drop_without_applying_deltas();
            well
        };
        frame(&mut toolbar, vec![]);
        toolbar.pickers[0].is_open = true;
        frame(&mut toolbar, vec![]);
        let pos = frame(&mut toolbar, vec![]).expect("the palette shows the swatch");
        frame(&mut toolbar, click(pos));
        let label = &chart.drawings().drawings[0];
        let green = swatch.to_srgba_unmultiplied();
        assert_eq!((label.color, label.border_color), (green, Some(green)));
    }

    /// A line's text colour slot recolours the text alone, leaving the line's own colour.
    #[test]
    fn a_text_colour_slot_recolours_the_text_alone() {
        use crate::drawings::{Drawing, DrawingToolType};
        use crate::ui_kit::color_picker::{MAIN_COLORS, tests::click};
        let swatch = MAIN_COLORS[3];
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut line = Drawing::new(7, DrawingToolType::TrendLine);
        line.completed = true;
        line.points = vec![Pos2::new(100.0, 100.0)];
        chart.drawings_mut().drawings = vec![line];
        chart.drawings_mut().select(7);
        let mut toolbar = FloatingSelectionToolbar::new();
        let mut frame = |toolbar: &mut FloatingSelectionToolbar, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    toolbar.show_and_apply(ui, &mut chart);
                },
            );
            let well = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == swatch => Some(r.rect.center()),
                _ => None,
            });
            output.drop_without_applying_deltas();
            well
        };
        frame(&mut toolbar, vec![]);
        assert_eq!(
            toolbar.color_slots.get(1).map(|slot| slot.label),
            Some("Text color")
        );
        toolbar.pickers[1].is_open = true;
        frame(&mut toolbar, vec![]);
        let pos = frame(&mut toolbar, vec![]).expect("the palette shows the swatch");
        frame(&mut toolbar, click(pos));
        let line = &chart.drawings().drawings[0];
        assert_eq!(line.text_color, Some(swatch.to_srgba_unmultiplied()));
        assert_ne!(line.color, swatch.to_srgba_unmultiplied());
    }

    /// A colour picked for a selected drawing is what its tool draws with next, as the drawing
    /// toolbar's pick is, so the next drawing of the tool keeps the choice.
    #[test]
    fn a_colour_picked_for_a_selection_is_its_tools_current_colour() {
        use crate::drawings::{Drawing, DrawingToolType};
        use crate::ui_kit::color_picker::{MAIN_COLORS, tests::click};
        let swatch = MAIN_COLORS[3];
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut line = Drawing::new(7, DrawingToolType::TrendLine);
        line.completed = true;
        line.points = vec![Pos2::new(100.0, 100.0)];
        chart.drawings_mut().drawings = vec![line];
        chart.drawings_mut().select(7);
        let mut toolbar = FloatingSelectionToolbar::new();
        let mut frame = |toolbar: &mut FloatingSelectionToolbar, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    toolbar.show_and_apply(ui, &mut chart);
                },
            );
            let well = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == swatch => Some(r.rect.center()),
                _ => None,
            });
            output.drop_without_applying_deltas();
            well
        };
        frame(&mut toolbar, vec![]);
        toolbar.pickers[0].is_open = true;
        frame(&mut toolbar, vec![]);
        let pos = frame(&mut toolbar, vec![]).expect("the palette shows the swatch");
        frame(&mut toolbar, click(pos));
        let next = chart
            .drawings()
            .new_drawing(8, DrawingToolType::TrendLine);
        assert_eq!(next.color, swatch.to_srgba_unmultiplied());
    }

    /// Floating surfaces and group rules follow each preset's popup and separator visuals.
    #[test]
    fn surface_and_separators_follow_the_popup_theme() {
        for (_, theme) in crate::theme::presets() {
            let ctx = egui::Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            let style = ctx.global_style();
            let mut toolbar = FloatingSelectionToolbar::new();
            toolbar.show_at(Pos2::new(100.0, 100.0));
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                ..Default::default()
            };
            ctx.run_ui(raw.clone(), |ui| {
                toolbar.show(ui);
            })
            .drop_without_applying_deltas();
            let mut output = ctx.run_ui(raw, |ui| {
                toolbar.show(ui);
            });
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            let shapes: Vec<_> = shapes
                .into_iter()
                .flat_map(|shape| match shape.shape {
                    egui::Shape::Vec(shapes) => shapes,
                    shape => vec![shape],
                })
                .collect();
            assert!(shapes.iter().any(|shape| matches!(shape,
                egui::Shape::Rect(rect) if rect.fill == style.visuals.window_fill()
                    && rect.stroke == style.visuals.window_stroke
            )));
            let shadow = style.visuals.popup_shadow;
            if shadow != egui::epaint::Shadow::NONE {
                assert!(shapes.iter().any(|shape| matches!(shape,
                    egui::Shape::Rect(rect) if rect.fill == shadow.color
                        && rect.blur_width == f32::from(shadow.blur)
                )));
            }
            let separators = shapes.iter().filter(|shape| matches!(shape,
                egui::Shape::LineSegment { points, stroke }
                    if points[0].x == points[1].x
                        && (points[1].y - points[0].y) == DESIGN_TOKENS.sizing.floating_toolbar.separator_height
                        && *stroke == style.visuals.widgets.noninteractive.bg_stroke
            )).count();
            assert_eq!(separators, 3);
        }
    }

    /// Tiny viewports must not panic. Position actions wrap to stay reachable in a narrow window.
    #[test]
    fn show_survives_viewport_smaller_than_toolbar() {
        for (w, h, expected) in [
            (100.0, 100.0, Pos2::new(0.0, 10.0)),
            (800.0, 20.0, Pos2::new(10.0, 0.0)),
            (100.0, 20.0, Pos2::ZERO),
        ] {
            let ctx = egui::Context::default();
            let mut toolbar = FloatingSelectionToolbar::new();
            toolbar.show_at(Pos2::new(10.0, 10.0));
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            // egui asserts that a frame's texture delta is consumed before the next frame.
            ctx.run_ui(raw.clone(), |_| {}).textures_delta.clear();
            ctx.run_ui(raw, |ui| {
                toolbar.show(ui);
            })
            .textures_delta
            .clear();
            assert_eq!(toolbar.position, expected, "viewport {w}x{h}");
        }
        for (width, dark) in [(320.0, false), (320.0, true), (800.0, false), (800.0, true)] {
            let ctx = egui::Context::default();
            crate::theme::apply_to_egui(
                &ctx,
                &if dark {
                    crate::theme::Theme::dark()
                } else {
                    crate::theme::Theme::light()
                },
            );
            let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 600.0));
            let mut toolbar = FloatingSelectionToolbar::new();
            toolbar.show_at(Pos2::new(100.0, 100.0));
            toolbar.menu.set_context(
                crate::drawings::DrawingToolType::LongPos.as_str(),
                false,
                true,
            );
            toolbar.width = Some(2.0);
            toolbar.line_style = Some(LineStyle::Solid);
            toolbar.set_colors(vec![ColorSlot {
                label: "Line color",
                color: Color32::BLUE,
            }]);
            for _ in 0..3 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ui| {
                        toolbar.show(ui);
                    },
                )
                .drop_without_applying_deltas();
            }
            assert!(
                bounds.contains_rect(toolbar.last_rect),
                "{width}, dark {dark}: {:?}",
                toolbar.last_rect
            );
            let mut chart = Chart::new(crate::model::BarData::new());
            chart
                .drawings_mut()
                .drawings
                .push(crate::drawings::Drawing::new(
                    7,
                    crate::drawings::DrawingToolType::LongPos,
                ));
            let mut dialog = crate::ui::dialogs::DrawingPropertiesDialog::new();
            dialog.open_for_chart(&chart, crate::ui::dialogs::DrawingId(7));
            toolbar.position = bounds.center() - toolbar.last_rect.size() * 0.5;
            for _ in 0..3 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ui| {
                        toolbar.show(ui);
                        dialog.show(ui.ctx());
                    },
                )
                .drop_without_applying_deltas();
            }
            let overlap = bounds.center();
            assert!(toolbar.last_rect.contains(overlap));
            assert_ne!(
                ctx.layer_id_at(overlap).unwrap().id,
                egui::Id::unique("floating_selection_toolbar"),
                "the settings dialog must receive clicks where it covers the toolbar"
            );
        }
    }

    /// A drawing tool alone shows the quick panel; leaving the tool hides it again.
    #[test]
    fn a_drawing_tool_shows_the_quick_panel_until_it_is_left() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut toolbar = FloatingSelectionToolbar::new();
        let mut frame = |toolbar: &mut FloatingSelectionToolbar, chart: &mut Chart| {
            ctx.run_ui(raw.clone(), |ui| {
                toolbar.show_and_apply(ui, chart);
            })
            .drop_without_applying_deltas();
        };
        frame(&mut toolbar, &mut chart);
        assert!(!toolbar.is_visible());
        chart
            .drawings_mut()
            .set_active_tool(Some(DrawingToolType::TrendLine));
        frame(&mut toolbar, &mut chart);
        assert!(toolbar.is_visible());
        assert!(toolbar.minimal);
        chart.drawings_mut().set_active_tool(None);
        frame(&mut toolbar, &mut chart);
        assert!(!toolbar.is_visible());
    }

    /// The quick panel's template list offers only the active tool's templates.
    #[test]
    fn the_quick_panel_lists_only_the_active_tools_templates() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut chart = Chart::new(crate::model::BarData::new());
        chart
            .drawings_mut()
            .set_active_tool(Some(DrawingToolType::TrendLine));
        let mut toolbar = FloatingSelectionToolbar::new();
        toolbar.set_templates(vec![
            ("Trend Line / Mine".into(), "Mine".into()),
            ("Rectangle / Other".into(), "Other".into()),
        ]);
        let mut shown = Vec::new();
        for _ in 0..3 {
            toolbar.templates_open = true;
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                toolbar.show_and_apply(ui, &mut chart);
            });
            shown = painted_texts(&output.shapes);
            output.drop_without_applying_deltas();
        }
        assert!(shown.iter().any(|text| text == "Mine"), "{shown:?}");
        assert!(!shown.iter().any(|text| text == "Other"), "{shown:?}");
    }

    /// Without saved templates the quick panel offers only the default-template row, without a
    /// save row or an empty list.
    #[test]
    fn the_quick_panel_offers_only_the_default_template_without_saved_templates() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut chart = Chart::new(crate::model::BarData::new());
        chart
            .drawings_mut()
            .set_active_tool(Some(DrawingToolType::TrendLine));
        let mut toolbar = FloatingSelectionToolbar::new();
        let mut shown = Vec::new();
        for _ in 0..3 {
            toolbar.templates_open = true;
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                toolbar.show_and_apply(ui, &mut chart);
            });
            shown = painted_texts(&output.shapes);
            output.drop_without_applying_deltas();
        }
        assert!(
            shown
                .iter()
                .any(|text| text == "Apply Default Drawing Template"),
            "{shown:?}"
        );
        assert!(
            !shown
                .iter()
                .any(|text| text == "Save Drawing Template As..."),
            "{shown:?}"
        );
        assert!(
            !shown.iter().any(|text| text == "No saved templates"),
            "{shown:?}"
        );
    }

    /// Clicking the save row reports the save action, so the host can open its save form.
    #[test]
    fn clicking_the_save_template_row_reports_the_save_action() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut drawing = crate::drawings::Drawing::new(7, DrawingToolType::TrendLine);
        drawing.completed = true;
        drawing.points = vec![Pos2::new(100.0, 100.0)];
        chart.drawings_mut().drawings.push(drawing);
        chart.drawings_mut().select(7);
        let mut toolbar = FloatingSelectionToolbar::new();
        ctx.run_ui(raw.clone(), |ui| {
            toolbar.show_and_apply(ui, &mut chart);
        })
        .drop_without_applying_deltas();
        let mut row = None;
        for _ in 0..3 {
            toolbar.templates_open = true;
            let output = ctx.run_ui(raw.clone(), |ui| {
                toolbar.show_and_apply(ui, &mut chart);
            });
            row = output.shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "Save Drawing Template As..." => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
        }
        let pos = row.expect("the save row is painted").center();
        toolbar.templates_open = true;
        let events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut action = None;
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..raw.clone()
            },
            |ui| action = toolbar.show_and_apply(ui, &mut chart),
        );
        output.drop_without_applying_deltas();
        assert!(
            matches!(
                action,
                Some(DrawingContextMenuAction::SaveTemplate(7))
            ),
            "{action:?}"
        );
    }

    /// A completed drawing's expanded panel offers saving a template as well as applying the
    /// default one.
    #[test]
    fn the_expanded_panel_offers_saving_and_applying_a_template() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut chart = Chart::new(crate::model::BarData::new());
        let mut drawing = crate::drawings::Drawing::new(7, DrawingToolType::TrendLine);
        drawing.completed = true;
        chart.drawings_mut().drawings.push(drawing);
        chart.drawings_mut().select(7);
        let mut toolbar = FloatingSelectionToolbar::new();
        // The first frame selects the drawing and hides the menu.
        ctx.run_ui(raw.clone(), |ui| {
            toolbar.show_and_apply(ui, &mut chart);
        })
        .drop_without_applying_deltas();
        assert!(!toolbar.minimal);
        let mut shown = Vec::new();
        for _ in 0..3 {
            toolbar.templates_open = true;
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                toolbar.show_and_apply(ui, &mut chart);
            });
            shown = painted_texts(&output.shapes);
            output.drop_without_applying_deltas();
        }
        assert!(
            shown
                .iter()
                .any(|text| text == "Save Drawing Template As..."),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|text| text == "Apply Default Drawing Template"),
            "{shown:?}"
        );
    }
}
