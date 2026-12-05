//! The template button, menu and save form shared by the settings dialogs.
//!
//! Every settings surface shows the same footer button, flat menu rows and "Save template as"
//! form, so their design and behaviour cannot drift apart.

use super::TemplateStore;
use crate::icons::icons as embedded_icons;
use crate::localization as l10n;
use crate::theme::Theme;
use crate::tokens::DESIGN_TOKENS;
use crate::ui_kit::buttons::{Button, ButtonSize, IconButton};
use crate::ui_kit::modal::Modal;
use egui::{Context, Response, RichText, Ui, Vec2};
use serde::{Serialize, de::DeserializeOwned};

/// A row above the template list, such as "Apply defaults" or "Reset inputs".
#[derive(Debug, Clone)]
pub struct TemplateMenuLeading {
    /// Row text.
    pub label: String,
    /// Whether the row can be clicked.
    pub enabled: bool,
}

impl TemplateMenuLeading {
    /// An enabled row with the supplied label.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
        }
    }
}

/// What the shared template UI did this frame.
#[derive(Debug, Default)]
pub struct TemplateMenuOutcome {
    /// Index of the leading row clicked.
    pub leading: Option<usize>,
    /// A saved template was picked; its stored key, which the menu's name shows without a prefix.
    pub load: Option<String>,
    /// A template was saved under this name.
    pub save: Option<String>,
}

/// The footer's template button, its menu and its "Save template as" form.
#[derive(Debug, Default)]
pub struct TemplateMenu {
    /// Whether the menu is open.
    pub open: bool,
    /// The name being typed for a template to save, while the form is open.
    pub save_name: Option<String>,
    name: String,
    /// Prefix of the stored keys, so studies that share a template name keep both documents.
    key_prefix: String,
}

impl TemplateMenu {
    /// The template whose name the button shows, empty for none.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Keep this menu's templates under `prefix`, apart from another study's same-named ones.
    pub fn set_key_prefix(&mut self, prefix: impl Into<String>) {
        self.key_prefix = prefix.into();
    }

    /// The stored key of a name typed in the form.
    fn key(&self, name: &str) -> String {
        format!("{}{name}", self.key_prefix)
    }

    /// The name a stored key shows, without this menu's prefix.
    fn display<'a>(&self, key: &'a str) -> &'a str {
        key.strip_prefix(self.key_prefix.as_str()).unwrap_or(key)
    }

    /// Show `name` on the button, as after loading or saving a template.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// Close the menu and the save form.
    pub fn close(&mut self) {
        self.open = false;
        self.save_name = None;
    }

    /// Whether the save form is open, so Enter must not apply the dialog behind it.
    pub fn save_dialog_open(&self) -> bool {
        self.save_name.is_some()
    }

    /// Open the "Save template as" form with an empty name, without the menu button.
    pub fn open_save(&mut self) {
        self.open = false;
        self.save_name = Some(String::new());
    }

    /// Draw the "Save template as" form if it is open; returns the name saved.
    ///
    /// `visible` filters the names offered to replace, as the menu's list does, and `current`
    /// produces the value to save.
    pub fn show_save_form<T, F, C>(
        &mut self,
        ctx: &Context,
        theme: &Theme,
        templates: &mut TemplateStore<T>,
        visible: F,
        current: C,
    ) -> Option<String>
    where
        T: Clone + Serialize + DeserializeOwned,
        F: Fn(&str, &T) -> bool,
        C: FnOnce() -> Result<T, String>,
    {
        let saved = self.draw_save_dialog(ctx, theme, templates, &visible, current)?;
        self.name = saved.clone();
        Some(saved)
    }

    /// Draw the footer button and, when open, its menu and save form.
    ///
    /// `visible` filters the templates offered, as drawing tools show only their own.
    /// `current` produces the value to save, or the reason it cannot be saved.
    pub fn show<T, F, C>(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        templates: &mut TemplateStore<T>,
        leading: &[TemplateMenuLeading],
        visible: F,
        current: C,
    ) -> TemplateMenuOutcome
    where
        T: Clone + Serialize + DeserializeOwned,
        F: Fn(&str, &T) -> bool,
        C: FnOnce() -> Result<T, String>,
    {
        let mut outcome = TemplateMenuOutcome::default();
        let button = self.draw_button(ui, theme);
        if button.clicked() {
            self.open = !self.open;
        }
        if self.open {
            outcome = self.draw_menu(ui, theme, templates, leading, &visible, &button);
        }
        if let Some(name) = self.show_save_form(ui.ctx(), theme, templates, &visible, current) {
            outcome.save = Some(name);
        }
        outcome
    }

    fn draw_button(&self, ui: &mut Ui, theme: &Theme) -> Response {
        let label = if self.name.is_empty() {
            l10n::text(ui.ctx(), "Template")
        } else {
            self.name.clone()
        };
        ui.add_sized(
            Vec2::new(
                DESIGN_TOKENS.sizing.settings_dialog.template_button_width,
                DESIGN_TOKENS.sizing.settings_dialog.button_height,
            ),
            egui::Button::new((
                RichText::new(l10n::text(ui.ctx(), &label))
                    .size(theme.text.title)
                    .color(theme.ui.text),
                embedded_icons::CHEVRON_DOWN.as_image_tinted(Vec2::splat(12.0), theme.ui.text),
            ))
            .truncate()
            .fill(theme.ui.panel_bg)
            .stroke(egui::Stroke::new(
                DESIGN_TOKENS.stroke.hairline,
                theme.ui.border_control,
            ))
            .corner_radius(theme.radius.md as u8)
            .min_size(Vec2::new(
                DESIGN_TOKENS.sizing.settings_dialog.template_button_width,
                DESIGN_TOKENS.sizing.settings_dialog.button_height,
            )),
        )
        .on_hover_text(l10n::text(ui.ctx(), &label))
    }

    /// The frame the shared template menus open in, so every surface draws the same one.
    pub(crate) fn popup_frame(ui: &Ui, theme: &Theme) -> egui::Frame {
        egui::Frame::popup(ui.style())
            .fill(theme.ui.panel_bg)
            .corner_radius(theme.radius.md as u8)
            .stroke(egui::Stroke::new(
                DESIGN_TOKENS.stroke.hairline,
                theme.ui.border_control,
            ))
    }

    fn draw_menu<T, F>(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        templates: &mut TemplateStore<T>,
        leading: &[TemplateMenuLeading],
        visible: &F,
        button: &Response,
    ) -> TemplateMenuOutcome
    where
        T: Clone + Serialize + DeserializeOwned,
        F: Fn(&str, &T) -> bool,
    {
        let mut outcome = TemplateMenuOutcome::default();
        let width = DESIGN_TOKENS.sizing.settings_dialog.template_menu_width;
        let max_height = DESIGN_TOKENS
            .sizing
            .settings_dialog
            .template_menu_max_height;
        let frame = Self::popup_frame(ui, theme);
        // The button sits in the footer, so the menu opens above it.
        let mut open = self.open;
        egui::Popup::menu(button)
            .open_bool(&mut open)
            .align(egui::RectAlign::TOP_START)
            .gap(theme.spacing.xs)
            .width(width)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(frame)
            .show(|ui| {
                ui.set_width(width);
                egui::ScrollArea::vertical()
                    .max_height(max_height)
                    .show(ui, |ui| {
                        self.draw_menu_items(ui, theme, templates, leading, visible, &mut outcome);
                    });
            });
        // A row that closed the menu and a click outside both end it here.
        self.open = open && self.open;
        outcome
    }

    fn draw_menu_items<T, F>(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        templates: &mut TemplateStore<T>,
        leading: &[TemplateMenuLeading],
        visible: &F,
        outcome: &mut TemplateMenuOutcome,
    ) where
        T: Clone + Serialize + DeserializeOwned,
        F: Fn(&str, &T) -> bool,
    {
        // TradingView's order and look: the caller's defaults, saving, a rule, then the templates.
        for (index, row) in leading.iter().enumerate() {
            if Self::row(ui, theme, &row.label, false, row.enabled).0 {
                outcome.leading = Some(index);
                self.open = false;
            }
        }
        if Self::row(
            ui,
            theme,
            &l10n::text(ui.ctx(), "Save as..."),
            false,
            templates.ready(),
        )
        .0
        {
            // The form takes over, as TradingView's does, with an empty name to type or pick.
            self.save_name = Some(String::new());
            self.open = false;
        }
        if let Some(error) = &templates.error {
            ui.colored_label(theme.ui.error, l10n::text(ui.ctx(), error));
            if !templates.ready()
                && ui
                    .button(l10n::text(ui.ctx(), "Retry loading templates"))
                    .clicked()
            {
                templates.reload();
            }
        }
        ui.separator();
        let names: Vec<String> = templates
            .entries()
            .iter()
            .filter(|(key, template)| visible(key, template))
            .map(|(key, _)| key.clone())
            .collect();
        if names.is_empty() {
            ui.label(
                RichText::new(l10n::text(ui.ctx(), "No saved templates"))
                    .size(theme.text.small)
                    .color(theme.ui.text_secondary),
            );
        } else {
            for key in names {
                let label = self.display(&key);
                let (load, delete) = Self::row(ui, theme, label, true, templates.ready());
                if load {
                    self.name = label.to_owned();
                    // The key, so the caller finds the template even under a prefix.
                    outcome.load = Some(key);
                    self.open = false;
                } else if delete {
                    match templates.delete(&key) {
                        Ok(()) if self.name == label => self.name.clear(),
                        Ok(()) => {}
                        Err(error) => templates.error = Some(error),
                    }
                }
            }
        }
    }

    /// One row of the template menu, flat as TradingView draws them: no frame, a fill only under
    /// the pointer. A template row carries its delete at the right edge. Returns whether the row
    /// or only its delete was clicked.
    pub(crate) fn row(
        ui: &mut Ui,
        theme: &Theme,
        label: &str,
        delete: bool,
        enabled: bool,
    ) -> (bool, bool) {
        let padding = DESIGN_TOKENS.sizing.context_menu.item_padding_h;
        let height = DESIGN_TOKENS.sizing.context_menu.item_height;
        // Menu rows sit flush, without the spacing between widgets.
        let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            if enabled {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        ui.spacing_mut().item_spacing.y = spacing;
        if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, theme.radius.sm as u8, theme.ui.btn_bg_hover);
        }
        let icon = 16.0;
        let icon_rect = delete.then(|| {
            egui::Rect::from_center_size(
                egui::pos2(rect.right() - padding - icon * 0.5, rect.center().y),
                Vec2::splat(icon + 8.0),
            )
        });
        let right = icon_rect.map_or(rect.right() - padding, |icon| icon.left() - 4.0);
        let text = egui::WidgetText::from(
            RichText::new(label)
                .size(theme.text.body)
                .color(theme.ui.text),
        );
        let galley = text.into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (right - rect.left() - padding).max(0.0),
            egui::TextStyle::Body,
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + padding,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            theme.ui.text,
        );
        let pointer = ui
            .ctx()
            .input(|input| input.pointer.interact_pos())
            .unwrap_or(rect.min);
        let over_icon = icon_rect.is_some_and(|icon| icon.contains(pointer));
        // The delete appears under the pointer, as in TradingView, rather than on every row.
        if let Some(icon_rect) = icon_rect.filter(|_| enabled && response.hovered()) {
            let tint = if over_icon && enabled {
                theme.ui.text
            } else {
                theme.ui.text_muted
            };
            embedded_icons::TRASH
                .as_image_tinted(Vec2::splat(icon), tint)
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(icon_rect.center(), Vec2::splat(icon)),
                );
        }
        crate::styles::focus::draw_focus_ring(ui, &response, theme.radius.sm as u8);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MenuItem, enabled, label));
        let clicked = enabled && response.clicked();
        (clicked && !over_icon, clicked && over_icon)
    }

    /// TradingView's "Save template as": type a new name, or pick one already saved to replace it.
    /// Returns the name saved, or `None` while the form stays open.
    fn draw_save_dialog<T, C, F>(
        &mut self,
        ctx: &Context,
        theme: &Theme,
        templates: &mut TemplateStore<T>,
        visible: &F,
        current: C,
    ) -> Option<String>
    where
        T: Clone + Serialize + DeserializeOwned,
        F: Fn(&str, &T) -> bool,
        C: FnOnce() -> Result<T, String>,
    {
        let mut name = self.save_name.take()?;
        // The same filter as the menu: a study offers only its own templates, not every kind's.
        let names: Vec<String> = templates
            .entries()
            .iter()
            .filter(|(key, template)| visible(key, template))
            .map(|(key, _)| self.display(key).to_owned())
            .collect();
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        Modal::new("save_template", "Save template as")
            .width(440.0)
            .show(ctx, &mut open, |ui| {
                let label = ui.label(
                    RichText::new(l10n::text(ui.ctx(), "Template name:"))
                        .size(theme.text.small)
                        .color(theme.ui.text_muted),
                );
                ui.add_space(theme.spacing.xs);
                let popup_id = ui.scope_id().with("template_names");
                let mut arrow = None;
                let field = egui::Frame::new()
                    .fill(theme.ui.panel_bg)
                    .stroke(egui::Stroke::new(
                        DESIGN_TOKENS.stroke.hairline,
                        theme.ui.border_control,
                    ))
                    .corner_radius(theme.radius.md as u8)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let edit = ui
                                .add_sized(
                                    Vec2::new((ui.available_width() - 28.0).max(0.0), 24.0),
                                    egui::TextEdit::singleline(&mut name)
                                        .frame(egui::Frame::NONE),
                                )
                                .labelled_by(label.id);
                            // TradingView puts the cursor in the name field as the form opens.
                            edit.request_focus();
                            let icon = if egui::Popup::is_id_open(ui.ctx(), popup_id) {
                                &embedded_icons::CHEVRON_UP
                            } else {
                                &embedded_icons::CHEVRON_DOWN
                            };
                            arrow = Some(
                                IconButton::new(icon)
                                    .size(ButtonSize::SM)
                                    .tooltip("Saved templates")
                                    .show(ui),
                            );
                        });
                    });
                if let Some(arrow) = arrow {
                    let rect = field.response.rect;
                    // The list hangs under the whole field and its rows fill it, as in TradingView.
                    egui::Popup::menu(&arrow)
                        .anchor(rect)
                        .id(popup_id)
                        .width(rect.width())
                        .show(|ui| {
                            egui::ScrollArea::vertical()
                                // Without this the area shrinks to the widest name, and the
                                // rows stop at the field's left edge.
                                .auto_shrink([false, true])
                                .max_height(
                                    DESIGN_TOKENS
                                        .sizing
                                        .settings_dialog
                                        .template_menu_max_height,
                                )
                                .show(ui, |ui| {
                                    if let Some(picked) = Self::name_rows(ui, &names) {
                                        name = picked;
                                    }
                                });
                        });
                }
                if let Some(error) = &templates.error {
                    ui.colored_label(theme.ui.error, l10n::text(ui.ctx(), error));
                }
                ui.add_space(theme.spacing.md);
                let can_save = templates.ready() && !name.trim().is_empty();
                // A fixed row: a plain right-to-left layout would stretch to the window height.
                ui.allocate_ui_with_layout(
                    Vec2::new(
                        ui.available_width(),
                        DESIGN_TOKENS.sizing.settings_dialog.button_height,
                    ),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        save = Button::new(l10n::text(ui.ctx(), "Save"))
                            .primary()
                            .enabled(can_save)
                            .show(ui)
                            .clicked()
                            || (can_save && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                        cancel = Button::new(l10n::text(ui.ctx(), "Cancel"))
                            .ghost()
                            .show(ui)
                            .clicked();
                    },
                );
            });

        if save {
            let name = name.trim().to_owned();
            match current() {
                Ok(template) => match templates.save(&self.key(&name), template) {
                    Ok(()) => return Some(name),
                    Err(error) => templates.error = Some(error),
                },
                Err(error) => templates.error = Some(error),
            }
            // Keep the form and the typed name, so the error above it can be read.
            self.save_name = Some(name);
        } else if open && !cancel {
            self.save_name = Some(name);
        }
        None
    }

    /// The saved names offered under the name field; returns the one clicked, if any.
    fn name_rows(ui: &mut Ui, names: &[String]) -> Option<String> {
        let mut picked = None;
        for name in names {
            if ui.selectable_label(false, name).clicked() {
                picked = Some(name.clone());
                ui.close();
            }
        }
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Rect;

    /// A template row picks the template anywhere but on its delete, which sits at the right
    /// edge as TradingView draws it.
    #[test]
    fn a_template_row_deletes_only_on_the_trash_at_its_right() {
        let theme = Theme::light();
        for delete in [false, true] {
            let ctx = Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            crate::icons::install_loader(&ctx);
            let result = std::cell::Cell::new((false, false));
            let frame = |events| {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(300.0))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            ui.set_width(260.0);
                            result.set(TemplateMenu::row(ui, &theme, "Blue", true, true));
                        });
                    },
                );
                // The trash paints as its own small rectangle; the panel behind fills the screen.
                let trash = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect.width() < 100.0 => {
                        Some(rect.rect.center())
                    }
                    _ => None,
                });
                let name = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Blue" => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                });
                output.drop_without_applying_deltas();
                (trash, name)
            };
            let (trash, name) = frame(vec![]);
            assert!(
                trash.is_none(),
                "no delete until the row is under the pointer"
            );
            let name = name.expect("the template name");
            frame(vec![egui::Event::PointerMoved(name)]);
            let trash = frame(vec![])
                .0
                .expect("the delete appears under the pointer");
            assert!(name.x < trash.x, "the delete sits right of the name");
            let pos = if delete { trash } else { name };
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                result.set((false, false));
                frame(vec![egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: Default::default(),
                }]);
            }
            assert_eq!(
                result.get(),
                if delete { (false, true) } else { (true, false) }
            );
        }
    }

    /// Picking a saved name in the form's list fills the field, so saving replaces that
    /// template rather than creating another.
    #[test]
    fn the_save_template_dialog_picks_a_saved_name_from_its_list() {
        let ctx = Context::default();
        crate::theme::apply_to_egui(&ctx, &Theme::light());
        let names = ["Black".to_owned(), "Blue".to_owned()];
        let mut picked = None;
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(400.0))),
                    events,
                    ..Default::default()
                },
                |ui| picked = TemplateMenu::name_rows(ui, &names),
            );
            let pos = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Blue" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
            pos
        };
        let pos = frame(vec![]).expect("the saved names are listed");
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: Default::default(),
            }]);
        }
        assert_eq!(picked.as_deref(), Some("Blue"));
    }
}
