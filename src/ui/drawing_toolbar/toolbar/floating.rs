//! Floating strip of favourite drawing tools.

use super::super::categories::cursors::CursorType;
use super::super::{components::render_svg_at_rect_themed, icons};
use super::{DrawingToolbar, DrawingToolbarAction};
use crate::drawings::DrawingToolType;
use crate::icons::icons as embedded_icons;
use crate::localization as l10n;
use crate::styles::icons as icon_sizes;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use egui::{Color32, Id, Pos2, Rect, Sense, Ui, Vec2};

impl DrawingToolbar {
    /// Render the floating strip of favourite drawing tools and return a drawing pick.
    /// Use [`Self::show_floating_with_action`] to include cursor modes and receive their host
    /// actions.
    ///
    /// [`Self::show`] and [`Self::show_with_action`] already draw it beside the toolbar and return
    /// a tool picked on it; call this only to place the strip elsewhere, before them, as a
    /// second call in the same pass draws nothing.
    ///
    /// The strip lists [`ToolbarState::favorites`][favorites], so starring or unstarring changes it
    /// at once, and it is hidden while no visible drawing tools are starred. `position` places it
    /// until it has been moved; afterwards [`ToolbarState::floating_pos`][floating_pos] holds its position. Its grip drags it, kept
    /// on screen, and its close button clears [`ToolbarState::floating_visible`][floating_visible], as the
    /// favourites button of the toolbar does.
    ///
    /// [favorites]: super::super::state::ToolbarState::favorites
    /// [floating_pos]: super::super::state::ToolbarState::floating_pos
    /// [floating_visible]: super::super::state::ToolbarState::floating_visible
    pub fn show_floating(&mut self, ui: &mut Ui, position: Pos2) -> Option<DrawingToolType> {
        match self.draw_floating(ui, position, false) {
            Some(DrawingToolbarAction::SelectTool(tool)) => Some(tool),
            _ => None,
        }
    }

    /// Render the favourite tools and cursors, applying the pick and returning its host action.
    /// Cursor favourites alone keep this strip visible.
    /// Use this instead of [`Self::show_floating`] when placing the strip separately and handling
    /// cursor actions. The regular toolbar already calls it.
    pub fn show_floating_with_action(
        &mut self,
        ui: &mut Ui,
        position: Pos2,
    ) -> Option<DrawingToolbarAction> {
        self.draw_floating(ui, position, true)
    }

    /// Draw the strip; `cursors` adds the starred cursor modes, which only the action API reports.
    fn draw_floating(
        &mut self,
        ui: &mut Ui,
        position: Pos2,
        cursors: bool,
    ) -> Option<DrawingToolbarAction> {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.strip_pass == Some(pass) {
            return None;
        }
        let tools: Vec<_> = self
            .state
            .favorites
            .iter()
            .copied()
            .filter(|tool| self.registry.availability(*tool).visible)
            .collect();
        if !self.state.floating_visible
            || (tools.is_empty() && (!cursors || self.state.cursor_favorites.is_empty()))
        {
            return None;
        }
        self.strip_pass = Some(pass);

        let mut new_selection = None;
        let mut moved = Vec2::ZERO;
        let mut tool_rects = Vec::with_capacity(tools.len());
        let screen = ui.ctx().content_rect();
        let stored = self.state.floating_pos.unwrap_or(position);
        let anchored = self.state.floating_anchored_bottom && self.state.floating_pos.is_some();
        let area = egui::Area::new(Id::NULL.with("floating_drawing_toolbar"))
            .enabled(ui.is_enabled())
            .current_pos(placed_pos(stored, anchored, screen))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .stroke(ui.style().visuals.window_stroke)
                    .corner_radius(ui.active_theme().radius.md)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            moved = Self::strip_grip(ui);
                            for &tool in &tools {
                                let is_sel = self.state.sel_tool == Some(tool);
                                let enabled = self.registry.availability(tool).enabled;
                                let (rect, response) = ui.allocate_exact_size(
                                    Vec2::splat(DESIGN_TOKENS.sizing.button_md),
                                    Sense::click_and_drag(),
                                );
                                response.dnd_set_drag_payload(tool);
                                tool_rects.push((tool, rect));
                                let translated_label = l10n::text(ui.ctx(), tool.as_str());
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::Button,
                                        enabled,
                                        is_sel,
                                        &translated_label,
                                    )
                                });
                                crate::styles::focus::draw_focus_ring(
                                    ui,
                                    &response,
                                    ui.active_theme().radius.sm,
                                );

                                let bg = if is_sel {
                                    ui.active_theme().ui.accent
                                } else if response.hovered() {
                                    ui.visuals().widgets.hovered.bg_fill
                                } else {
                                    Color32::TRANSPARENT
                                };
                                ui.painter()
                                    .rect_filled(rect, ui.active_theme().radius.sm, bg);

                                let icon_rect = Rect::from_center_size(
                                    rect.center(),
                                    Vec2::splat(icon_sizes::MD),
                                );
                                render_svg_at_rect_themed(
                                    ui,
                                    icons::get_icon(tool),
                                    icon_rect,
                                    response.hovered(),
                                    is_sel,
                                );

                                if response.on_hover_text(translated_label).clicked() && enabled {
                                    new_selection = Some(DrawingToolbarAction::SelectTool(tool));
                                }
                            }

                            if cursors {
                                for cursor in &self.state.cursor_favorites {
                                    let selected = self.state.sel_tool.is_none()
                                        && !self.state.zoom_mode_active
                                        && if *cursor == CursorType::Eraser {
                                            self.state.eraser_mode_enabled
                                        } else {
                                            !self.state.eraser_mode_enabled
                                                && self.state.current_cursor_type == *cursor
                                        };
                                    let response =
                                        crate::ui_kit::buttons::IconButton::new(cursor.icon())
                                            .selected(selected)
                                            .tooltip(cursor.name())
                                            .show(ui);
                                    if response.clicked() {
                                        new_selection = Some(if *cursor == CursorType::Eraser {
                                            DrawingToolbarAction::ToggleEraserMode
                                        } else {
                                            DrawingToolbarAction::SetCursorType(*cursor)
                                        });
                                    }
                                }
                            }

                            ui.separator();

                            if crate::ui_kit::buttons::Button::icon(&embedded_icons::CLOSE)
                                .ghost()
                                .tooltip("Hide favorite tools")
                                .show(ui)
                                .clicked()
                            {
                                self.state.floating_visible = false;
                            }
                        });
                    });
            });
        let (pos, anchored) = anchored_pos(area.response.rect.translate(moved), screen);
        self.state.floating_pos = Some(pos);
        self.state.floating_anchored_bottom = anchored;
        if moved != Vec2::ZERO {
            ui.ctx().request_repaint();
        }

        // A favourite dragged along the strip lands where the pointer left it.
        if let Some(dragged) = egui::DragAndDrop::payload::<DrawingToolType>(ui.ctx())
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && area.response.rect.contains(pointer)
        {
            let edge = drop_edge(&tool_rects, *dragged, pointer.x, area.response.rect);
            ui.ctx()
                .layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    Id::NULL.with("favorite_drop_edge"),
                ))
                .line_segment(
                    [
                        egui::pos2(edge, area.response.rect.top() + 2.0),
                        egui::pos2(edge, area.response.rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(2.0, ui.active_theme().ui.accent),
                );
            if let Some(dropped) = area.response.dnd_release_payload::<DrawingToolType>() {
                reorder_favorites(&mut self.state.favorites, &tool_rects, *dropped, pointer.x);
            }
        }

        self.apply_pick(new_selection?)
    }

    /// The dotted grip at the strip's leading edge. Returns how far the user dragged it.
    fn strip_grip(ui: &mut Ui) -> Vec2 {
        let size = Vec2::new(icon_sizes::SM, DESIGN_TOKENS.sizing.button_md);
        let (rect, response) = ui.allocate_exact_size(size, Sense::drag());
        let label = l10n::text(ui.ctx(), "Move favorite tools");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        let response = response.on_hover_cursor(if ui.input(|i| i.pointer.any_down()) {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
        let color = if response.hovered() || response.dragged() {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        for col in [-2.0, 2.0] {
            for row in [-5.0, 0.0, 5.0] {
                ui.painter()
                    .circle_filled(rect.center() + Vec2::new(col, row), 1.0, color);
            }
        }
        response.drag_delta()
    }
}

/// Where the strip at `pos` sits: its `y` is the distance from the top of `screen`, or from its
/// bottom edge when the strip is anchored there.
fn placed_pos(pos: Pos2, anchored_bottom: bool, screen: Rect) -> Pos2 {
    if anchored_bottom {
        egui::pos2(pos.x, screen.bottom() - pos.y)
    } else {
        pos
    }
}

/// The stored position of a strip at `rect` and whether it keeps its distance to the bottom edge:
/// the strip in the lower half of `screen` stays near the bottom, the rest near the top.
fn anchored_pos(rect: Rect, screen: Rect) -> (Pos2, bool) {
    let anchored_bottom = rect.center().y > screen.center().y;
    let y = if anchored_bottom {
        screen.bottom() - rect.top()
    } else {
        rect.top()
    };
    (egui::pos2(rect.left(), y), anchored_bottom)
}

/// Where a dragged favourite would land among the visible `rects`, skipping the dragged one.
fn drop_edge(rects: &[(DrawingToolType, Rect)], dragged: DrawingToolType, x: f32, strip: Rect) -> f32 {
    let mut edge = strip.left() + 4.0;
    for (tool, rect) in rects {
        if *tool == dragged {
            continue;
        }
        if x < rect.center().x {
            return rect.left();
        }
        edge = rect.right();
    }
    edge
}

/// Moves `dragged` in `favorites` to where the pointer `x` places it among the visible tools.
fn reorder_favorites(
    favorites: &mut Vec<DrawingToolType>,
    rects: &[(DrawingToolType, Rect)],
    dragged: DrawingToolType,
    x: f32,
) {
    let Some(from) = favorites.iter().position(|tool| *tool == dragged) else {
        return;
    };
    let next = rects
        .iter()
        .filter(|(tool, _)| *tool != dragged)
        .find(|(_, rect)| x < rect.center().x)
        .map(|(tool, _)| *tool);
    favorites.remove(from);
    let at = match next {
        Some(tool) => favorites
            .iter()
            .position(|other| *other == tool)
            .unwrap_or(favorites.len()),
        None => rects
            .iter()
            .rev()
            .filter(|(tool, _)| *tool != dragged)
            .find_map(|(tool, _)| favorites.iter().position(|other| other == tool))
            .map_or(favorites.len(), |at| at + 1),
    };
    favorites.insert(at, dragged);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_favorite_moves_where_the_pointer_left_it() {
        let tools = [
            DrawingToolType::TrendLine,
            DrawingToolType::HorizontalLine,
            DrawingToolType::VerticalLine,
        ];
        let rects: Vec<_> = tools
            .iter()
            .enumerate()
            .map(|(at, tool)| {
                (
                    *tool,
                    Rect::from_min_size(egui::pos2(20.0 * at as f32, 0.0), Vec2::splat(20.0)),
                )
            })
            .collect();
        let strip = Rect::from_min_size(Pos2::ZERO, Vec2::new(60.0, 20.0));

        let mut favorites = tools.to_vec();
        // Right of the middle tool's centre: the dragged tool lands before the last one.
        reorder_favorites(&mut favorites, &rects, tools[0], 35.0);
        assert_eq!(favorites, [tools[1], tools[0], tools[2]]);
        // Left of every other centre: it lands first.
        reorder_favorites(&mut favorites, &rects, tools[2], 0.0);
        assert_eq!(favorites, [tools[1], tools[2], tools[0]]);
        assert_eq!(drop_edge(&rects, tools[2], 0.0, strip), 0.0);
    }

    /// A strip in the lower half keeps its distance to the bottom edge when the window changes
    /// height, and one above the middle keeps its distance to the top.
    #[test]
    fn a_strip_in_the_lower_half_keeps_its_gap_to_the_bottom() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let smaller = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 400.0));
        let lower = Rect::from_min_size(egui::pos2(20.0, 520.0), Vec2::new(100.0, 40.0));
        let (pos, anchored) = anchored_pos(lower, screen);
        assert!(anchored);
        assert_eq!(pos.y, 80.0, "the distance to the bottom edge");
        assert_eq!(placed_pos(pos, anchored, smaller).y, 320.0);
        assert_eq!(smaller.bottom() - placed_pos(pos, anchored, smaller).y, 80.0);

        let upper = Rect::from_min_size(egui::pos2(20.0, 30.0), Vec2::new(100.0, 40.0));
        let (pos, anchored) = anchored_pos(upper, screen);
        assert!(!anchored);
        assert_eq!(placed_pos(pos, anchored, smaller).y, 30.0, "to the top edge");
    }
}
