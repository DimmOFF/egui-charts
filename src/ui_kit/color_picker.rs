//! Color picker popup
//!
//! The palette popup: the default colours, the user's saved ones behind a separator and the
//! opacity slider. The "+" cell opens the custom colour window, which edits a hex value on a
//! saturation/value square and a hue bar, and adds the colour to the saved palette.

use crate::icons::Icon;
use crate::localization as l10n;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui_kit::buttons::Button;
use egui::ecolor::Hsva;
use egui::epaint::Mesh;
use egui::{
    Align2, Color32, Id, Pos2, Rect, Role, Sense, Stroke, TextEdit, TextStyle, Ui, Vec2, WidgetInfo,
    epaint::StrokeKind,
};

/// How many rows of ten saved colours the palette holds, their last cell taken by "+".
const SAVED_COLOR_ROWS: usize = 3;
/// The saturation/value square of the custom colour window.
const SV_WIDTH: f32 = 200.0;
const SV_HEIGHT: f32 = 140.0;
/// The hue bar beside the square.
const HUE_WIDTH: f32 = 14.0;

// ============================================================================
// COLOR PALETTE - exact colors
// ============================================================================

/// Grayscale colors (row 1)
pub const GRAYSCALE: [Color32; 10] = [
    Color32::from_rgb(255, 255, 255), // white
    Color32::from_rgb(219, 219, 219),
    Color32::from_rgb(184, 184, 184),
    Color32::from_rgb(156, 156, 156),
    Color32::from_rgb(128, 128, 128),
    Color32::from_rgb(99, 99, 99),
    Color32::from_rgb(74, 74, 74),
    Color32::from_rgb(46, 46, 46),
    Color32::from_rgb(15, 15, 15),
    Color32::from_rgb(0, 0, 0), // black
];

/// Main colors (row 2)
pub const MAIN_COLORS: [Color32; 10] = [
    Color32::from_rgb(242, 54, 69),  // red
    Color32::from_rgb(255, 152, 0),  // orange
    Color32::from_rgb(255, 235, 59), // yellow
    Color32::from_rgb(76, 175, 80),  // green
    Color32::from_rgb(8, 153, 129),  // teal
    Color32::from_rgb(0, 188, 212),  // cyan
    Color32::from_rgb(41, 98, 255),  // blue
    Color32::from_rgb(103, 58, 183), // purple
    Color32::from_rgb(156, 39, 176), // magenta
    Color32::from_rgb(233, 30, 99),  // pink
];

/// Color variations - 6 rows from light to dark for each main color
pub const COLOR_VARIATIONS: [[Color32; 10]; 6] = [
    // Row 1 - Lightest
    [
        Color32::from_rgb(252, 203, 205),
        Color32::from_rgb(255, 224, 178),
        Color32::from_rgb(255, 249, 196),
        Color32::from_rgb(200, 230, 201),
        Color32::from_rgb(172, 229, 220),
        Color32::from_rgb(178, 235, 242),
        Color32::from_rgb(187, 217, 251),
        Color32::from_rgb(209, 196, 233),
        Color32::from_rgb(225, 190, 231),
        Color32::from_rgb(248, 187, 208),
    ],
    // Row 2
    [
        Color32::from_rgb(250, 161, 164),
        Color32::from_rgb(255, 204, 128),
        Color32::from_rgb(255, 245, 157),
        Color32::from_rgb(165, 214, 167),
        Color32::from_rgb(112, 204, 189),
        Color32::from_rgb(128, 222, 234),
        Color32::from_rgb(144, 191, 249),
        Color32::from_rgb(179, 157, 219),
        Color32::from_rgb(206, 147, 216),
        Color32::from_rgb(244, 143, 177),
    ],
    // Row 3
    [
        Color32::from_rgb(247, 124, 128),
        Color32::from_rgb(255, 183, 77),
        Color32::from_rgb(255, 241, 118),
        Color32::from_rgb(129, 199, 132),
        Color32::from_rgb(66, 189, 168),
        Color32::from_rgb(77, 208, 225),
        Color32::from_rgb(91, 156, 246),
        Color32::from_rgb(149, 117, 205),
        Color32::from_rgb(186, 104, 200),
        Color32::from_rgb(240, 98, 146),
    ],
    // Row 4
    [
        Color32::from_rgb(247, 82, 95),
        Color32::from_rgb(255, 167, 38),
        Color32::from_rgb(255, 238, 88),
        Color32::from_rgb(102, 187, 106),
        Color32::from_rgb(34, 171, 148),
        Color32::from_rgb(38, 198, 218),
        Color32::from_rgb(49, 121, 245),
        Color32::from_rgb(126, 87, 194),
        Color32::from_rgb(171, 71, 188),
        Color32::from_rgb(236, 64, 122),
    ],
    // Row 5
    [
        Color32::from_rgb(178, 40, 51),
        Color32::from_rgb(245, 124, 0),
        Color32::from_rgb(251, 192, 45),
        Color32::from_rgb(56, 142, 60),
        Color32::from_rgb(5, 102, 86),
        Color32::from_rgb(0, 151, 167),
        Color32::from_rgb(24, 72, 204),
        Color32::from_rgb(81, 45, 168),
        Color32::from_rgb(123, 31, 162),
        Color32::from_rgb(194, 24, 91),
    ],
    // Row 6 - Darkest
    [
        Color32::from_rgb(128, 25, 34),
        Color32::from_rgb(230, 81, 0),
        Color32::from_rgb(245, 127, 23),
        Color32::from_rgb(27, 94, 32),
        Color32::from_rgb(0, 51, 42),
        Color32::from_rgb(0, 96, 100),
        Color32::from_rgb(12, 50, 153),
        Color32::from_rgb(49, 27, 146),
        Color32::from_rgb(74, 20, 140),
        Color32::from_rgb(136, 14, 79),
    ],
];

/// The two greys of the transparency checkerboard, light and dark.
const CHECKER_LIGHT: Color32 = Color32::from_rgb(200, 200, 200);
const CHECKER_DARK: Color32 = Color32::from_rgb(150, 150, 150);

/// `picked`, at the opacity of `current` unless the custom editor set it or `current` is invisible:
/// palette swatches are opaque, and a highlighter or fill stays translucent when recoloured.
pub(crate) fn keep_opacity(picked: Color32, current: Color32, custom: bool) -> Color32 {
    let [r, g, b, a] = picked.to_srgba_unmultiplied();
    let a = if custom || current.a() == 0 {
        a
    } else {
        current.a()
    };
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// The usual light/dark backing that shows a colour's transparency instead of a flat panel.
fn paint_checkerboard(painter: &egui::Painter, rect: Rect, rounding: f32) {
    const CELL: f32 = 4.0;
    painter.rect_filled(rect, rounding, CHECKER_LIGHT);
    for row in 0..(rect.height() / CELL).ceil() as i32 {
        for col in 0..(rect.width() / CELL).ceil() as i32 {
            if (row + col) % 2 == 0 {
                let cell = Rect::from_min_size(
                    rect.min + Vec2::new(col as f32 * CELL, row as f32 * CELL),
                    Vec2::splat(CELL),
                )
                .intersect(rect);
                painter.rect_filled(cell, 0.0, CHECKER_DARK);
            }
        }
    }
}

/// A colour well with the picker, bound to `color`. The picker's state lives in the UI data
/// under `id`, so a form that lays out its own rows gets the same picker as the dialogs.
pub(crate) fn color_well(ui: &mut Ui, id: Id, color: &mut Color32) -> egui::Response {
    let mut state = ui
        .data(|data| data.get_temp::<ColorPickerState>(id))
        .unwrap_or_else(|| ColorPickerState::new(*color));
    if !state.is_open {
        state.sel_color = *color;
    }
    let custom = state.custom_mode;
    let shown = ColorPicker::new(&mut state, id).show(ui);
    if let Some(picked) = shown.inner {
        *color = keep_opacity(picked, *color, custom || state.custom_mode);
    }
    ui.data_mut(|data| data.insert_temp(id, state));
    shown.response
}

// ============================================================================
// COLOR PICKER CONFIG
// ============================================================================

/// Configuration for the color picker
#[derive(Clone, Debug)]
pub struct ColorPickerConfig {
    /// Size of each color swatch
    pub swatch_size: f32,
    /// Spacing between swatches
    pub swatch_spacing: f32,
    /// Spacing between rows
    pub row_spacing: f32,
    /// Corner radius for swatches
    pub swatch_rounding: f32,
    /// Popup background color
    pub bg_color: Color32,
    /// Border color for popup
    pub border_color: Color32,
    /// Border color for selected swatch
    pub sel_border_color: Color32,
    /// Popup padding
    pub padding: f32,
}

impl Default for ColorPickerConfig {
    fn default() -> Self {
        // Colors are TRANSPARENT to signal that colors should be fetched from
        // ui.style().visuals at render time for proper theme support.
        Self {
            swatch_size: 20.0,
            swatch_spacing: crate::theme::Spacing::default().sm,
            row_spacing: crate::theme::Spacing::default().sm,
            swatch_rounding: crate::theme::Radii::default().sm,
            bg_color: Color32::TRANSPARENT,
            border_color: Color32::TRANSPARENT,
            sel_border_color: Color32::TRANSPARENT,
            padding: crate::theme::Spacing::default().xl,
        }
    }
}

// ============================================================================
// COLOR PICKER STATE
// ============================================================================

/// State for a color picker popup
#[derive(Clone, Debug, Default)]
pub struct ColorPickerState {
    /// Whether the popup is open
    pub is_open: bool,
    /// Pos of the popup
    pub popup_pos: Option<Pos2>,
    /// Currently selected color
    pub sel_color: Color32,
    /// Whether the opacity slider set the alpha of the colour picked this frame, which the host
    /// applies in place of the colour's own.
    pub custom_mode: bool,
    /// Custom color being edited in the second window
    pub custom_color: Color32,
    /// Whether the custom colour window is open
    pub advanced_open: bool,
    /// Whether popup was just opened this frame (skip close detection)
    pub just_opened: bool,
}

impl ColorPickerState {
    /// Create a closed picker with `initial_color` selected.
    pub fn new(initial_color: Color32) -> Self {
        Self {
            is_open: false,
            popup_pos: None,
            sel_color: initial_color,
            custom_mode: false,
            custom_color: initial_color,
            advanced_open: false,
            just_opened: false,
        }
    }
}

// ============================================================================
// COLOR PICKER WIDGET
// ============================================================================

/// Color swatch picker
#[derive(Debug)]
pub struct ColorPicker<'a> {
    config: ColorPickerConfig,
    state: &'a mut ColorPickerState,
    id: Id,
    well_size: Option<f32>,
    icon: Option<&'static Icon>,
}

impl<'a> ColorPicker<'a> {
    /// Bind a color picker to persistent state and an egui identity.
    pub fn new(
        state: &'a mut ColorPickerState,
        id_src: impl std::hash::Hash + std::fmt::Debug,
    ) -> Self {
        Self {
            config: ColorPickerConfig::default(),
            state,
            id: Id::unique(id_src),
            well_size: None,
            icon: None,
        }
    }

    /// Draw the well at `size` square instead of the theme's default.
    #[must_use]
    pub fn well_size(mut self, size: f32) -> Self {
        self.well_size = Some(size);
        self
    }

    /// Draw `icon` in place of the colour swatch, keeping the colour as an underline.
    #[must_use]
    pub fn icon(mut self, icon: Option<&'static Icon>) -> Self {
        self.icon = icon;
        self
    }

    /// Use the supplied display and layout options.
    pub fn with_config(mut self, config: ColorPickerConfig) -> Self {
        self.config = config;
        self
    }

    /// Show a color swatch button that opens the picker when clicked
    /// Returns the picked colour, if changed, and the colour well's response.
    pub fn show(self, ui: &mut Ui) -> egui::InnerResponse<Option<Color32>> {
        let color = |[r, g, b, a]: [u8; 4]| Color32::from_rgba_unmultiplied(r, g, b, a);
        // A translucent `sel_color` holds a rounded hue: the picker's own colour is the exact
        // one for as long as it paints the same.
        let rgba = ui
            .data(|d| d.get_temp::<Hsva>(self.id.with("custom")))
            .map(|custom| custom.to_srgba_unmultiplied())
            .filter(|&rgba| color(rgba) == self.state.sel_color)
            .unwrap_or_else(|| self.state.sel_color.to_srgba_unmultiplied());
        let shown = self.show_unmultiplied(ui, rgba);
        egui::InnerResponse::new(shown.inner.map(color), shown.response)
    }

    /// [`Self::show`] for a colour kept as unmultiplied sRGBA bytes: `rgba` is the exact colour
    /// that `sel_color` paints. The picker's own edits, the opacity slider among them, are made
    /// on such bytes, so a translucent hue is never rounded through its premultiplied form.
    pub(crate) fn show_unmultiplied(
        mut self,
        ui: &mut Ui,
        rgba: [u8; 4],
    ) -> egui::InnerResponse<Option<[u8; 4]>> {
        let theme = ui.active_theme();
        let defaults = ColorPickerConfig::default();
        for (value, default, themed) in [
            (
                &mut self.config.swatch_spacing,
                defaults.swatch_spacing,
                theme.spacing.sm,
            ),
            (
                &mut self.config.row_spacing,
                defaults.row_spacing,
                theme.spacing.sm,
            ),
            (
                &mut self.config.swatch_rounding,
                defaults.swatch_rounding,
                theme.radius.sm,
            ),
            (&mut self.config.padding, defaults.padding, theme.spacing.xl),
        ] {
            if *value == default {
                *value = themed;
            }
        }

        let mut color_changed = None;

        // Get colors from theme
        let visuals = ui.style().visuals.clone();
        let bg_color = visuals.faint_bg_color;

        let btn_size = Vec2::splat(
            self.well_size
                .unwrap_or_else(|| ui.spacing().interact_size.y.max(DESIGN_TOKENS.sizing.button_md)),
        );
        let (btn_rect, mut btn_res) = ui.allocate_exact_size(btn_size, Sense::click());
        let translated_label = l10n::text(ui.ctx(), hex(rgba));
        btn_res.widget_info(|| {
            WidgetInfo::labeled(Role::ColorWell, ui.is_enabled(), &translated_label)
        });

        if let Some(icon) = self.icon {
            let theme = ui.active_theme();
            let bg = if btn_res.hovered() || self.state.is_open {
                theme.ui.btn_bg_hover
            } else {
                theme.ui.panel_bg_floating
            };
            ui.painter().rect_filled(btn_rect, theme.radius.md, bg);
            let tint = ui.style().interact(&btn_res).fg_stroke.color;
            let icon_size = Vec2::splat(DESIGN_TOKENS.sizing.icon_sm);
            icon.as_image_tinted(icon_size, tint).paint_at(
                ui,
                Rect::from_center_size(btn_rect.center() - Vec2::new(0.0, 2.0), icon_size),
            );
            let half = (btn_rect.width() - 10.0).max(0.0) * 0.5;
            let y = btn_rect.bottom() - 5.0;
            ui.painter().line_segment(
                [
                    Pos2::new(btn_rect.center().x - half, y),
                    Pos2::new(btn_rect.center().x + half, y),
                ],
                Stroke::new(2.0, self.state.sel_color),
            );
        } else {
            // The well's backing, with a checkerboard under a translucent colour so its opacity
            // reads instead of blending into a flat panel.
            ui.painter()
                .rect_filled(btn_rect, ui.active_theme().radius.md, bg_color);
            if self.state.sel_color.a() < 255 {
                paint_checkerboard(ui.painter(), btn_rect.shrink(4.0), 2.0);
            }

            // Keep the surface border separate from the colour, including white and black.
            ui.painter()
                .rect_filled(btn_rect.shrink(4.0), 2.0, self.state.sel_color);
        }

        // The inset leaves the control border visible beside any swatch colour.
        let border_color = if self.state.is_open {
            ui.active_theme().ui.accent
        } else if btn_res.hovered() {
            visuals.widgets.hovered.fg_stroke.color
        } else {
            ui.active_theme().ui.border_control
        };
        ui.painter().rect_stroke(
            btn_rect,
            ui.active_theme().radius.md,
            Stroke::new(DESIGN_TOKENS.stroke.hairline, border_color),
            StrokeKind::Inside,
        );

        crate::styles::focus::draw_focus_ring(ui, &btn_res, ui.active_theme().radius.md);

        if btn_res.clicked() {
            self.state.is_open = !self.state.is_open;
            self.state.popup_pos = Some(btn_rect.left_bottom() + Vec2::new(0.0, 4.0));
            self.state.just_opened = self.state.is_open;
            self.state.custom_mode = false;
            self.state.advanced_open = false;
            self.state.custom_color = self.state.sel_color;
            self.seed_custom(ui);
        }
        if self.state.is_open
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.state.is_open = false;
            self.state.advanced_open = false;
        }
        if self.state.is_open {
            color_changed = self.show_popup(ui, rgba);
        }
        if !self.state.is_open {
            self.state.custom_mode = false;
            self.state.advanced_open = false;
            self.state.just_opened = false;
        }
        if color_changed.is_some() {
            btn_res.mark_changed();
        }
        egui::InnerResponse::new(color_changed, btn_res)
    }

    fn show_popup(&mut self, ui: &mut Ui, rgba: [u8; 4]) -> Option<[u8; 4]> {
        let mut color_changed = None;
        // The opacity slider's alpha holds for the frame it moves in; a pick is the host's to
        // apply at the colour's own opacity.
        self.state.custom_mode = false;
        // The colour the popup shows, which a pick recolours and the slider fades.
        let mut current = rgba;
        let popup_pos = self.state.popup_pos.unwrap_or(ui.cursor().min);

        // Get colors from theme (fall back to config if set, otherwise use visuals)
        let visuals = ui.style().visuals.clone();
        let popup_bg = if self.config.bg_color == Color32::TRANSPARENT {
            visuals.window_fill
        } else {
            self.config.bg_color
        };
        // The floating border, which dialogs that restyle their widgets leave alone.
        let popup_border = if self.config.border_color == Color32::TRANSPARENT {
            visuals.window_stroke.color
        } else {
            self.config.border_color
        };
        let separator_color = popup_border;

        // Calculate popup size
        let cols = 10;
        let popup_width = self.config.padding * 2.0
            + (self.config.swatch_size * cols as f32)
            + (self.config.swatch_spacing * (cols - 1) as f32);
        // Draw popup using an egui Area
        let nested_popup_open = egui::Popup::is_any_open(ui.ctx());
        let area = egui::Area::new(self.id.with("popup"))
            .fixed_pos(popup_pos)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(popup_bg)
                    .stroke(Stroke::new(DESIGN_TOKENS.stroke.hairline, popup_border))
                    .inner_margin(self.config.padding)
                    .show(ui, |ui| {
                        ui.set_width(popup_width - self.config.padding * 2.0);
                        // The default palette: the greys, the main colours and their shades.
                        for row in [&GRAYSCALE, &MAIN_COLORS]
                            .into_iter()
                            .chain(COLOR_VARIATIONS.iter())
                        {
                            if let Some(picked) = self.draw_color_row(ui, row) {
                                color_changed = Some(picked);
                            }
                        }
                        self.draw_separator(ui, separator_color);
                        if let Some(picked) = self.draw_saved_colors(ui) {
                            color_changed = Some(picked);
                        }
                        self.draw_separator(ui, separator_color);
                        if let Some(alpha) = self.draw_opacity(ui, current) {
                            current[3] = alpha;
                            self.state.custom_mode = true;
                            color_changed = Some(current);
                        }
                    });
            });

        let mut advanced_rect = Rect::NOTHING;
        if self.state.advanced_open {
            let width = SV_WIDTH + self.config.swatch_spacing + HUE_WIDTH + self.config.padding * 2.0;
            let x = (area.response.rect.right() + self.config.swatch_spacing)
                .min(ui.ctx().content_rect().right() - width);
            let advanced = egui::Area::new(self.id.with("advanced"))
                .fixed_pos(egui::pos2(x, area.response.rect.top()))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(popup_bg)
                        .stroke(Stroke::new(DESIGN_TOKENS.stroke.hairline, popup_border))
                        .inner_margin(self.config.padding)
                        .show(ui, |ui| {
                            // The window's width is its final one from the first frame: the hex
                            // field fills it, and nothing reads the screen's width.
                            ui.set_width(SV_WIDTH + self.config.swatch_spacing + HUE_WIDTH);
                            if let Some(picked) = self.draw_custom_colour(ui, current) {
                                color_changed = Some(picked);
                            }
                        });
                });
            advanced_rect = advanced.response.rect;
        }

        if self.state.just_opened {
            self.state.just_opened = false;
        } else if !nested_popup_open
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input(|i| i.pointer.any_released())
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| {
                !area.response.rect.contains(pos) && !advanced_rect.contains(pos)
            })
        {
            self.state.is_open = false;
        }

        // A pick applies the colour and leaves the palette open, so several swatches can be
        // tried in a row; Escape or a click outside closes it.
        if let Some([r, g, b, a]) = color_changed {
            self.state.sel_color = Color32::from_rgba_unmultiplied(r, g, b, a);
            // The exact hue of a translucent colour, which its premultiplied form rounds.
            ui.data_mut(|d| {
                d.insert_temp(
                    self.id.with("custom"),
                    Hsva {
                        a: f32::from(a) / 255.0,
                        ..Hsva::from_srgb([r, g, b])
                    },
                );
            });
        }

        color_changed
    }

    /// One row of palette swatches, spaced as the grid is.
    fn draw_color_row(&self, ui: &mut Ui, colors: &[Color32]) -> Option<[u8; 4]> {
        let mut selected = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = self.config.swatch_spacing;
            for color in colors {
                if let Some(picked) = self.draw_swatch(ui, *color) {
                    selected = Some(picked);
                }
            }
        });
        ui.add_space(self.config.row_spacing);
        selected
    }

    /// One swatch, which returns the colour clicked.
    fn draw_swatch(&self, ui: &mut Ui, color: Color32) -> Option<[u8; 4]> {
        // Get colors from theme
        let visuals = ui.style().visuals.clone();
        let sel_border = if self.config.sel_border_color == Color32::TRANSPARENT {
            ui.active_theme().ui.accent
        } else {
            self.config.sel_border_color
        };
        let popup_bg = if self.config.bg_color == Color32::TRANSPARENT {
            visuals.window_fill
        } else {
            self.config.bg_color
        };
        let hover_border = visuals.widgets.hovered.fg_stroke.color;
        let size = Vec2::splat(self.config.swatch_size);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());

        // Draw swatch
        let rounding = self.config.swatch_rounding;
        // A saved colour can be translucent; an opaque one hides the checkers anyway.
        if color.a() < 255 {
            paint_checkerboard(ui.painter(), rect, rounding);
        }
        ui.painter().rect_filled(rect, rounding, color);

        if crate::theme::contrast(color, popup_bg) < 1.5 {
            ui.painter()
                .rect_stroke(rect, rounding, visuals.window_stroke, StrokeKind::Inside);
        }
        let border = if color == self.state.sel_color {
            Some(sel_border)
        } else if response.hovered() {
            Some(hover_border)
        } else {
            None
        };
        if let Some(border) = border {
            ui.painter().rect_stroke(
                rect.expand(1.0),
                rounding + 1.0,
                Stroke::new(DESIGN_TOKENS.stroke.thick, border),
                StrokeKind::Outside,
            );
        }
        crate::styles::focus::draw_focus_ring(ui, &response, rounding);
        let translated_label = l10n::text(ui.ctx(), hex(color.to_srgba_unmultiplied()));
        response.widget_info(|| {
            WidgetInfo::selected(
                Role::ColorWell,
                ui.is_enabled(),
                color == self.state.sel_color,
                &translated_label,
            )
        });

        response.clicked().then(|| color.to_srgba_unmultiplied())
    }

    /// A hairline between the sections of the popup.
    fn draw_separator(&self, ui: &mut Ui, color: Color32) {
        ui.add_space(ui.active_theme().spacing.lg);
        let rect = ui.available_rect_before_wrap();
        ui.painter().hline(
            rect.x_range(),
            rect.min.y,
            Stroke::new(DESIGN_TOKENS.stroke.hairline, color),
        );
        ui.add_space(ui.active_theme().spacing.lg);
    }

    /// The colours the user saved, shared by every picker, with the "+" cell that opens the
    /// custom colour window at their end.
    fn draw_saved_colors(&mut self, ui: &mut Ui) -> Option<[u8; 4]> {
        let mut picked = None;
        let saved = saved_colors(ui.ctx());
        for row in 0..(saved.len() + 1).div_ceil(10) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = self.config.swatch_spacing;
                for index in row * 10..((row + 1) * 10).min(saved.len() + 1) {
                    if let Some(color) = saved.get(index) {
                        if let Some(rgba) = self.draw_swatch(ui, *color) {
                            picked = Some(rgba);
                        }
                    } else if self.draw_add_cell(ui) {
                        self.open_custom(ui);
                    }
                }
            });
            ui.add_space(self.config.row_spacing);
        }
        picked
    }

    /// The "+" cell that opens the custom colour window.
    fn draw_add_cell(&self, ui: &mut Ui) -> bool {
        let visuals = ui.style().visuals.clone();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(self.config.swatch_size), Sense::click());
        let rounding = self.config.swatch_rounding;
        let border = if response.hovered() {
            visuals.widgets.hovered.fg_stroke.color
        } else {
            visuals.window_stroke.color
        };
        ui.painter().rect_stroke(
            rect,
            rounding,
            Stroke::new(DESIGN_TOKENS.stroke.hairline, border),
            StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "+",
            TextStyle::Body.resolve(ui.style()),
            visuals.widgets.noninteractive.fg_stroke.color,
        );
        crate::styles::focus::draw_focus_ring(ui, &response, rounding);
        let label = l10n::text(ui.ctx(), "Add colour");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
        response.clicked()
    }

    /// Starts the custom colour window from the colour the picker shows.
    fn seed_custom(&self, ui: &Ui) {
        let [r, g, b, _] = self.state.sel_color.to_srgba_unmultiplied();
        ui.data_mut(|d| {
            d.insert_temp(
                self.id.with("draft"),
                Hsva {
                    a: 1.0,
                    ..Hsva::from_srgb([r, g, b])
                },
            );
            // The field fills itself from the draft.
            d.insert_temp(self.id.with("hex"), String::new());
        });
    }

    fn open_custom(&mut self, ui: &Ui) {
        self.state.custom_color = self.state.sel_color;
        self.seed_custom(ui);
        self.state.advanced_open = true;
    }

    /// The opacity row: a slider from transparent to the colour and a percentage box.
    fn draw_opacity(&mut self, ui: &mut Ui, current: [u8; 4]) -> Option<u8> {
        let mut changed = None;
        let gap = ui.active_theme().spacing.sm;
        let [r, g, b, a] = current;
        ui.horizontal(|ui| {
            ui.label(l10n::text(ui.ctx(), "Opacity"));
            let width = (ui.available_width() - 52.0 - gap).max(60.0);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::click_and_drag());
            let mut mesh = Mesh::default();
            for (pos, alpha) in [
                (rect.left_top(), 0),
                (rect.right_top(), 255),
                (rect.left_bottom(), 0),
                (rect.right_bottom(), 255),
            ] {
                mesh.colored_vertex(pos, Color32::from_rgba_unmultiplied(r, g, b, alpha));
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 3, 2);
            ui.painter().add(egui::Shape::mesh(mesh));
            ui.painter().rect_stroke(
                rect,
                ui.active_theme().radius.sm,
                Stroke::new(
                    DESIGN_TOKENS.stroke.hairline,
                    ui.style().visuals.window_stroke.color,
                ),
                StrokeKind::Inside,
            );
            crate::styles::focus::draw_focus_ring(ui, &response, ui.active_theme().radius.sm);
            let handle = Rect::from_center_size(
                egui::pos2(rect.left() + rect.width() * f32::from(a) / 255.0, rect.center().y),
                Vec2::new(4.0, rect.height()),
            );
            ui.painter().rect_filled(handle, 1.0, Color32::WHITE);
            ui.painter().rect_stroke(
                handle,
                1.0,
                Stroke::new(1.0, Color32::BLACK),
                StrokeKind::Inside,
            );
            if response.is_pointer_button_down_on()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let t = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                changed = Some((t * 255.0).round() as u8);
            }
            let mut percent = (f32::from(a) / 2.55).round() as u8;
            if ui
                .add(egui::DragValue::new(&mut percent).range(0..=100).suffix("%"))
                .changed()
            {
                changed = Some((f32::from(percent) * 2.55).round() as u8);
            }
        });
        changed
    }

    /// The custom colour window: the colour and its hex, the saturation/value square and the hue
    /// bar. The colour follows the edits at once; "Add" saves it to the palette, which stays
    /// open for the pick that applies a colour.
    fn draw_custom_colour(&mut self, ui: &mut Ui, current: [u8; 4]) -> Option<[u8; 4]> {
        let mut picked = None;
        let mut draft = self.draft_hsva(ui);
        let gap = ui.active_theme().spacing.sm;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let [r, g, b, _] = draft.to_srgba_unmultiplied();
            let (preview, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            let rounding = ui.active_theme().radius.sm;
            ui.painter().rect_filled(preview, rounding, Color32::from_rgb(r, g, b));
            ui.painter().rect_stroke(
                preview,
                rounding,
                ui.style().visuals.window_stroke,
                StrokeKind::Inside,
            );

            let id = self.id.with("hex");
            let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
            if text.is_empty() {
                text = hex([r, g, b, 255]);
            }
            // "Add" sits at the right, so the field fills what the window leaves it.
            let mut typed = false;
            let mut add = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = Button::new("Add").small().show(ui).clicked();
                let edit = ui.add(
                    TextEdit::singleline(&mut text).desired_width(ui.available_width()),
                );
                typed = edit.changed();
                if !typed && !edit.has_focus() {
                    text = hex([r, g, b, 255]);
                }
            });
            if typed && let Some([r, g, b]) = parse_hex(&text) {
                draft = Hsva {
                    a: 1.0,
                    ..Hsva::from_srgb([r, g, b])
                };
            }
            ui.data_mut(|d| d.insert_temp(id, text));

            if add {
                let [r, g, b, _] = draft.to_srgba_unmultiplied();
                add_saved_color(ui.ctx(), Color32::from_rgb(r, g, b));
                // The palette shows the new swatch, and its next pick applies a colour.
                self.state.advanced_open = false;
            }
        });
        ui.add_space(gap);
        let mut edited = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            edited |= self.draw_sv_square(ui, &mut draft);
            edited |= self.draw_hue_bar(ui, &mut draft);
        });
        if edited {
            let [r, g, b, _] = draft.to_srgba_unmultiplied();
            picked = Some([r, g, b, current[3]]);
        }
        let [r, g, b, _] = draft.to_srgba_unmultiplied();
        self.state.custom_color = Color32::from_rgb(r, g, b);
        ui.data_mut(|d| d.insert_temp(self.id.with("draft"), draft));
        picked
    }

    /// The saturation/value square of the custom colour window.
    fn draw_sv_square(&self, ui: &mut Ui, hsva: &mut Hsva) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(SV_WIDTH, SV_HEIGHT), Sense::click_and_drag());
        let [r, g, b, _] = Hsva {
            s: 1.0,
            v: 1.0,
            a: 1.0,
            h: hsva.h,
        }
        .to_srgba_unmultiplied();
        let mut mesh = Mesh::default();
        mesh.colored_vertex(rect.left_top(), Color32::WHITE);
        mesh.colored_vertex(rect.right_top(), Color32::from_rgb(r, g, b));
        mesh.colored_vertex(rect.left_bottom(), Color32::BLACK);
        mesh.colored_vertex(rect.right_bottom(), Color32::BLACK);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        ui.painter().add(egui::Shape::mesh(mesh));
        crate::styles::focus::draw_focus_ring(ui, &response, ui.active_theme().radius.sm);

        let mut changed = false;
        if response.is_pointer_button_down_on()
            && let Some(pos) = response.interact_pointer_pos()
        {
            hsva.s = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            hsva.v = 1.0 - ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            changed = true;
        }
        let cursor = egui::pos2(
            rect.left() + rect.width() * hsva.s,
            rect.top() + rect.height() * (1.0 - hsva.v),
        );
        ui.painter()
            .circle_stroke(cursor, 6.0, Stroke::new(1.0, Color32::BLACK));
        ui.painter()
            .circle_stroke(cursor, 5.0, Stroke::new(2.0, Color32::WHITE));
        changed
    }

    /// The hue bar beside the square.
    fn draw_hue_bar(&self, ui: &mut Ui, hsva: &mut Hsva) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(HUE_WIDTH, SV_HEIGHT), Sense::click_and_drag());
        let mut mesh = Mesh::default();
        for stop in 0..6 {
            let (t0, t1) = (stop as f32 / 6.0, (stop + 1) as f32 / 6.0);
            let (c0, c1) = (hue_color(t0 * 360.0), hue_color(t1 * 360.0));
            let base = mesh.vertices.len() as u32;
            let (y0, y1) = (rect.top() + rect.height() * t0, rect.top() + rect.height() * t1);
            mesh.colored_vertex(egui::pos2(rect.left(), y0), c0);
            mesh.colored_vertex(egui::pos2(rect.right(), y0), c0);
            mesh.colored_vertex(egui::pos2(rect.left(), y1), c1);
            mesh.colored_vertex(egui::pos2(rect.right(), y1), c1);
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        crate::styles::focus::draw_focus_ring(ui, &response, ui.active_theme().radius.sm);

        let mut changed = false;
        if response.is_pointer_button_down_on()
            && let Some(pos) = response.interact_pointer_pos()
        {
            hsva.h = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            changed = true;
        }
        let handle = Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + rect.height() * hsva.h),
            Vec2::new(rect.width() + 2.0, 4.0),
        );
        ui.painter().rect_filled(handle, 1.0, Color32::WHITE);
        ui.painter().rect_stroke(
            handle,
            1.0,
            Stroke::new(1.0, Color32::BLACK),
            StrokeKind::Inside,
        );
        changed
    }

    /// The colour the custom window edits: it keeps the hue of a grey and of a transparent one.
    fn draft_hsva(&self, ui: &Ui) -> Hsva {
        let id = self.id.with("draft");
        ui.data(|d| d.get_temp::<Hsva>(id)).unwrap_or_else(|| {
            let [r, g, b, _] = self.state.custom_color.to_srgba_unmultiplied();
            Hsva {
                a: 1.0,
                ..Hsva::from_srgb([r, g, b])
            }
        })
    }
}

/// `#RRGGBB` for the colour without its alpha.
fn hex([r, g, b, _]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// The RGB of a `#RRGGBB` or `RRGGBB` field, once it holds all six digits.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some([
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ])
}

/// The full-saturation, full-value colour at `degrees` of the hue bar.
fn hue_color(degrees: f32) -> Color32 {
    let [r, g, b, _] = Hsva {
        h: degrees / 360.0,
        s: 1.0,
        v: 1.0,
        a: 1.0,
    }
    .to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

/// The colours the user saved: one palette for every picker of the session. Hosts keep them in
/// their settings and give them back with [`set_saved_colors`] on start.
pub fn saved_colors(ctx: &egui::Context) -> Vec<Color32> {
    ctx.data(|d| d.get_temp::<Vec<Color32>>(Id::unique("egui_charts_saved_colours")))
        .unwrap_or_default()
}

/// Replaces the palette every picker shows, such as with the colours read from storage.
pub fn set_saved_colors(ctx: &egui::Context, colors: &[Color32]) {
    ctx.data_mut(|d| {
        d.insert_temp(Id::unique("egui_charts_saved_colours"), colors.to_vec());
    });
}

/// Saves `color` at the end of the palette, dropping the oldest beyond its cells.
fn add_saved_color(ctx: &egui::Context, color: Color32) {
    let mut saved = saved_colors(ctx);
    saved.retain(|saved| *saved != color);
    saved.push(color);
    let limit = SAVED_COLOR_ROWS * 10 - 1;
    if saved.len() > limit {
        saved.drain(..saved.len() - limit);
    }
    set_saved_colors(ctx, &saved);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use egui::{Context, Event, Key, Modifiers, PointerButton, RawInput, Rect, Shape};

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// A click at `pos`, within one frame.
    pub(crate) fn click(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ]
    }

    /// The centre of the first text that starts with `prefix`.
    pub(crate) fn text_pos(shapes: &[Shape], prefix: &str) -> Pos2 {
        shapes
            .iter()
            .find_map(|s| match s {
                Shape::Text(t) if t.galley.job.text.starts_with(prefix) => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text starts with {prefix:?}"))
    }

    /// Opens the custom colour window of the open popup through its "+" cell.
    pub(crate) fn open_custom_window(
        frame: &mut impl FnMut(Vec<Event>) -> Vec<Shape>,
    ) -> Vec<Shape> {
        // A dialog places itself on its first frames; the popup follows it.
        frame(vec![]);
        let shapes = frame(vec![]);
        frame(click(text_pos(&shapes, "+")));
        frame(vec![])
    }

    /// Opens the custom colour window, types `hex` into its field, adds it to the palette and
    /// picks it from there, which applies the colour and leaves the palette open.
    pub(crate) fn add_custom_colour(
        frame: &mut impl FnMut(Vec<Event>) -> Vec<Shape>,
        hex: &str,
    ) {
        // The palette keeps the colour the draft holds, which the hue round trip may round.
        let added = parse_hex(hex).map(|[r, g, b]| {
            let [r, g, b, _] = Hsva::from_srgb([r, g, b]).to_srgba_unmultiplied();
            Color32::from_rgb(r, g, b)
        });
        let added = added.expect("a six-digit hex");
        let shapes = open_custom_window(frame);
        frame(click(text_pos(&shapes, "#")));
        frame(vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        frame(vec![Event::Text(hex.to_owned())]);
        let shapes = frame(vec![]);
        frame(click(text_pos(&shapes, "Add")));
        // The palette keeps the new colour for the pick that applies it.
        let shapes = frame(vec![]);
        let pos = shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == added => Some(rect.rect.center()),
                _ => None,
            })
            .expect("the palette shows the added colour");
        frame(click(pos));
    }

    /// Drags the opacity slider of the open popup through `path`, one frame for each opacity,
    /// from a press on the first to a release on the last.
    pub(crate) fn drag_alpha(
        frame: &mut impl FnMut(Vec<Event>) -> Vec<Shape>,
        path: &[u8],
    ) {
        // The opacity slider is the wide, short gradient the popup paints.
        let slider = |shapes: &[Shape]| {
            shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                    _ => None,
                })
                .find(|rect| rect.width() > 100.0 && rect.height() < 40.0)
                .expect("the popup shows an opacity slider")
        };
        let at = |slider: Rect, alpha: u8| {
            Pos2::new(
                slider.left() + slider.width() * f32::from(alpha) / 255.0,
                slider.center().y,
            )
        };
        // A dialog places itself on its first frames; the popup follows it.
        frame(vec![]);
        let mut shapes = frame(vec![]);
        let first = at(slider(&shapes), path[0]);
        shapes = frame(vec![Event::PointerMoved(first), button(first, true)]);
        for &alpha in &path[1..] {
            let at = at(slider(&shapes), alpha);
            shapes = frame(vec![Event::PointerMoved(at)]);
        }
        let last = at(slider(&shapes), path[path.len() - 1]);
        frame(vec![button(last, false)]);
    }

    /// A host that keeps the premultiplied colour gets its hue back after the opacity was
    /// dragged close to zero, where the colour itself holds almost none of it.
    #[test]
    fn opacity_dragged_near_zero_and_back_restores_a_premultiplied_colour() {
        let ctx = Context::default();
        // A popup that fades in tints what it paints.
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let colour = Color32::from_rgba_unmultiplied(242, 54, 69, 51);
        let mut state = ColorPickerState {
            sel_color: colour,
            is_open: true,
            ..Default::default()
        };
        let mut frame = |events| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ColorPicker::new(&mut state, "picker-test").show(ui);
                },
            );
            let shapes: Vec<_> = output.shapes.iter().map(|s| s.shape.clone()).collect();
            output.drop_without_applying_deltas();
            shapes
        };
        frame(vec![]);
        drag_alpha(&mut frame, &[51, 20, 2, 20, 51]);
        assert_eq!(state.sel_color, colour);
    }

    #[test]
    fn the_plus_opens_the_custom_colour_window_and_escape_closes_both() {
        for default_state in [false, true] {
            let ctx = Context::default();
            let current = Color32::from_rgb(12, 34, 56);
            let mut state = if default_state {
                ColorPickerState {
                    sel_color: current,
                    ..Default::default()
                }
            } else {
                ColorPickerState::new(current)
            };
            let mut frame = |events: Vec<Event>| {
                let mut well = Rect::NOTHING;
                let output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(1440.0, 900.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        well = Rect::from_min_size(ui.cursor().min, Vec2::splat(28.0));
                        ColorPicker::new(&mut state, "picker-test").show(ui);
                    },
                );
                let shapes: Vec<_> = output.shapes.iter().map(|s| s.shape.clone()).collect();
                output.drop_without_applying_deltas();
                (well, shapes, state.clone())
            };
            let (well, _, _) = frame(vec![]);
            frame(click(well.center()));
            let (_, shapes, _) = frame(vec![]);
            frame(click(text_pos(&shapes, "+")));
            let (_, shapes, state) = frame(vec![]);
            assert!(state.is_open && state.advanced_open, "+ closed the popup");
            assert_eq!(state.custom_color, current);
            assert!(
                shapes
                    .iter()
                    .any(|s| matches!(s, Shape::Text(t) if t.galley.job.text.starts_with('#'))),
                "the custom window shows the colour's hex"
            );

            let (_, _, state) = frame(vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            assert!(!state.is_open && !state.advanced_open);
            assert!(!ctx.input(|i| i.key_pressed(Key::Escape)), "Escape must be consumed");
            let (_, _, state) = frame(click(well.center()));
            assert!(state.is_open && !state.advanced_open);
        }
    }

    /// The custom colour window opens at its final width: the hex field does not stretch it for
    /// a frame and let it shrink afterwards.
    #[test]
    fn the_custom_colour_window_opens_at_its_final_width() {
        let ctx = Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut state = ColorPickerState {
            sel_color: Color32::from_rgb(12, 34, 56),
            is_open: true,
            ..Default::default()
        };
        let mut frame = |events: Vec<Event>| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ColorPicker::new(&mut state, "picker-width").show(ui);
                },
            );
            let shapes: Vec<_> = output.shapes.iter().map(|s| s.shape.clone()).collect();
            output.drop_without_applying_deltas();
            shapes
        };
        frame(vec![]);
        let shapes = frame(vec![]);
        frame(click(text_pos(&shapes, "+")));
        let widths: Vec<f32> = (0..3)
            .map(|_| {
                let shapes = frame(vec![]);
                shapes
                    .iter()
                    .map(|shape| shape.visual_bounding_rect().right())
                    .fold(f32::MIN, f32::max)
            })
            .collect();
        assert!(
            widths.iter().all(|width| *width == widths[0]),
            "the custom window changed width: {widths:?}"
        );
    }

    /// "Add" saves the colour and leaves the palette open with it, and a pick applies the colour
    /// without closing the palette.
    #[test]
    fn add_keeps_the_palette_open_and_a_pick_applies_the_colour() {
        let ctx = Context::default();
        // A popup that fades in tints what it paints.
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let current = Color32::from_rgb(12, 34, 56);
        let added = {
            let [r, g, b, _] = Hsva::from_srgb([0x12, 0xAB, 0x34]).to_srgba_unmultiplied();
            Color32::from_rgb(r, g, b)
        };
        let mut state = ColorPickerState {
            sel_color: current,
            is_open: true,
            ..Default::default()
        };
        let mut frame = |events: Vec<Event>| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ColorPicker::new(&mut state, "picker-add").show(ui);
                },
            );
            let shapes: Vec<_> = output.shapes.iter().map(|s| s.shape.clone()).collect();
            output.drop_without_applying_deltas();
            (shapes, state.clone())
        };
        frame(vec![]);
        let (shapes, _) = frame(vec![]);
        frame(click(text_pos(&shapes, "+")));
        let (shapes, _) = frame(vec![]);
        frame(click(text_pos(&shapes, "#")));
        frame(vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        frame(vec![Event::Text("#12AB34".to_owned())]);
        let (shapes, _) = frame(vec![]);
        frame(click(text_pos(&shapes, "Add")));
        let (shapes, state) = frame(vec![]);
        assert!(
            state.is_open && !state.advanced_open,
            "Add closed the palette"
        );
        assert_eq!(state.sel_color, current, "Add applied the colour");
        let swatch = shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == added => Some(rect.rect.center()),
                _ => None,
            })
            .expect("the palette shows the added colour");
        let (_, state) = frame(click(swatch));
        assert!(state.is_open && state.sel_color == added);
    }

    /// A colour added in the custom window joins the palette every picker of the session shows.
    #[test]
    fn a_custom_colour_joins_the_saved_palette_of_every_picker() {
        let ctx = Context::default();
        let colour = Color32::from_rgb(229, 112, 126);
        add_saved_color(&ctx, colour);
        assert_eq!(saved_colors(&ctx), vec![colour]);

        let mut state = ColorPickerState::new(Color32::BLACK);
        let output = ctx.run_ui(Default::default(), |ui| {
            ColorPicker::new(&mut state, "other").draw_saved_colors(ui);
        });
        let shown = output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == colour));
        output.drop_without_applying_deltas();
        assert!(shown, "another picker is missing the saved colour");
    }

    #[test]
    fn swatches_only_ring_selection_and_edge_low_contrast_colours() {
        for (name, theme) in crate::theme::presets() {
            let ctx = Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            let colours = [
                Color32::WHITE,
                Color32::from_gray(46),
                Color32::from_gray(15),
                Color32::BLACK,
                COLOR_VARIATIONS[0][0],
            ];
            for selected in [
                Color32::from_rgb(12, 34, 56),
                Color32::BLACK,
                Color32::WHITE,
            ] {
                let mut state = ColorPickerState::new(selected);
                let output = ctx.run_ui(Default::default(), |ui| {
                    ColorPicker::new(&mut state, "row").draw_color_row(ui, &colours);
                });
                let rects: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Rect(r) => Some(r.clone()),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                let rings: Vec<_> = rects.iter().filter(|r| r.stroke.width == 2.0).collect();
                assert_eq!(
                    rings.len(),
                    usize::from(colours.contains(&selected)),
                    "{name}: {selected:?}"
                );
                if let Some(ring) = rings.first() {
                    assert_eq!(ring.stroke.color, theme.ui.accent);
                }
                for colour in colours {
                    if crate::theme::contrast(colour, theme.ui.panel_bg_floating) < 1.5 {
                        let swatch = rects.iter().find(|r| r.fill == colour).unwrap();
                        assert!(
                            rects.iter().any(|r| r.rect == swatch.rect
                                && r.stroke.width == 1.0
                                && r.stroke_kind == StrokeKind::Inside),
                            "{name}: {colour:?}"
                        );
                    }
                }
            }
        }
    }

    /// The first window shows the whole default palette, the shades included.
    #[test]
    fn the_palette_shows_every_default_colour() {
        let ctx = Context::default();
        // A popup that fades in tints what it paints.
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut state = ColorPickerState {
            is_open: true,
            ..Default::default()
        };
        let mut frame = || {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
                    ..Default::default()
                },
                |ui| {
                    ColorPicker::new(&mut state, "palette").show(ui);
                },
            );
            let fills: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Rect(r) => Some(r.fill),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            fills
        };
        // A popup draws on the frame after it opens.
        frame();
        let fills = frame();
        for colour in GRAYSCALE
            .iter()
            .chain(&MAIN_COLORS)
            .chain(COLOR_VARIATIONS.iter().flatten())
        {
            assert!(fills.contains(colour), "{colour:?} is missing");
        }
    }

    /// A translucent well shows the checkerboard; an opaque one keeps the flat backing.
    #[test]
    fn the_colour_well_shows_a_checkerboard_under_a_translucent_colour() {
        let ctx = Context::default();
        let mut well = |color: &mut Color32| {
            let output = ctx.run_ui(Default::default(), |ui| {
                color_well(ui, Id::new("well"), color);
            });
            let fills: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Rect(r) => Some(r.fill),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            fills
        };
        let mut translucent = Color32::from_rgba_unmultiplied(255, 0, 0, 64);
        let fills = well(&mut translucent);
        assert!(fills.contains(&CHECKER_LIGHT), "{fills:?}");
        assert!(fills.contains(&CHECKER_DARK), "{fills:?}");
        let mut opaque = Color32::from_rgb(255, 0, 0);
        let fills = well(&mut opaque);
        assert!(!fills.contains(&CHECKER_DARK), "{fills:?}");
    }
}
