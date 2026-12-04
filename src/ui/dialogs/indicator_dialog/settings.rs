//! Settings for an existing study, staged until Ok.

use crate::localization as l10n;
use crate::model::LineStyle;
use crate::model::Timeframe;
use crate::services::StoreKind;
use crate::studies::{
    Indicator, InputKind, InputValue, PlotType, StudyInput, StudyScale, StudySettings,
    StudyTemplate,
};
use crate::theme::{Theme, ThemeExt};
use crate::ui::dialogs::templates::{TemplateMenu, TemplateMenuLeading, TemplateStore};
use crate::ui_kit::{checkbox::checkbox, dialog::DialogFooter, modal::Modal};
use crate::widget::SeriesId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Inputs,
    Style,
    Visibility,
}

/// A complete edit for the host to apply to the original study id.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StudyEdit {
    /// Stable id of the applied study.
    pub id: SeriesId,
    /// Calculation input ids and their new values.
    pub inputs: Vec<(String, InputValue)>,
    /// Per-plot styles and value tags, levels, precision and interval visibility.
    pub settings: StudySettings,
}

/// Inputs, Style and Visibility editor for an applied study. Closing or cancelling discards
/// staged values. Chart-aware previews retain an opening settings snapshot for restoration.
#[derive(Debug)]
pub struct IndicatorSettingsDialog {
    edit: Option<StudyEdit>,
    inputs: Vec<StudyInput>,
    /// The edited study's name, for the title.
    title: String,
    line_names: Vec<String>,
    levels: Vec<(f64, &'static str)>,
    gradient_names: Vec<&'static str>,
    tab: Tab,
    current_interval: Option<Timeframe>,
    sources: Vec<(crate::studies::StudySource, String)>,
    /// The chart's intervals, in its menu order; empty falls back to the built-in presets.
    intervals: Vec<Timeframe>,
    overlay: bool,
    price_scale: bool,
    /// Whether the study computes its colours, so the Style tab shows no colour pickers.
    style_colors_editable: bool,
    original: Option<crate::studies::StudySettingsSnapshot>,
    previewed: Option<StudyEdit>,
    /// The whole study as opened, the source of the parts a template does not override.
    template: Option<StudyTemplate>,
    /// Named templates of this study, kept in memory unless the host attaches its storage.
    templates: TemplateStore<StudyTemplate>,
    /// The footer's template button, menu and save form.
    template_menu: TemplateMenu,
}

impl Default for IndicatorSettingsDialog {
    fn default() -> Self {
        Self {
            edit: None,
            inputs: Vec::new(),
            title: String::new(),
            line_names: Vec::new(),
            levels: Vec::new(),
            gradient_names: Vec::new(),
            tab: Tab::default(),
            current_interval: None,
            sources: Vec::new(),
            intervals: Vec::new(),
            overlay: false,
            price_scale: false,
            style_colors_editable: true,
            original: None,
            previewed: None,
            template: None,
            templates: TemplateStore::new(StoreKind::IndicatorTemplates),
            template_menu: TemplateMenu::default(),
        }
    }
}

impl crate::ui_kit::tab_bar::TabLabel for Tab {
    fn tab_label(&self) -> &str {
        match self {
            Self::Inputs => "Inputs",
            Self::Style => "Style",
            Self::Visibility => "Visibility",
        }
    }
}

/// A line pattern picker named for screen readers.
fn pattern_combo(ui: &mut egui::Ui, pattern: &mut LineStyle) {
    egui::ComboBox::from_id_salt("pattern")
        .selected_text(l10n::text(ui.ctx(), pattern.name()))
        .show_ui(ui, |ui| {
            for choice in LineStyle::all() {
                ui.selectable_value(pattern, *choice, l10n::text(ui.ctx(), choice.name()));
            }
        })
        .response
        .accessible_name(l10n::text(ui.ctx(), "Line pattern"));
}

fn width_picker(ui: &mut egui::Ui, width: &mut f32) {
    ui.add(
        egui::DragValue::new(width)
            .range(0.5..=10.0)
            .suffix(l10n::text(ui.ctx(), " px")),
    )
    .accessible_name(l10n::text(ui.ctx(), "Line width"));
}

/// A colour well with the chart's picker, keyed by the well's place in the form.
fn colour_well(ui: &mut egui::Ui, color: &mut egui::Color32) -> egui::Response {
    let id = ui.next_auto_id();
    crate::ui_kit::color_picker::color_well(ui, id, color)
}

/// A section heading above a group of inputs, as the settings dialog of TradingView draws it.
fn section_heading(ui: &mut egui::Ui, title: &str, first: bool) {
    let theme = ui.active_theme();
    if first {
        ui.add_space(theme.spacing.lg);
    } else {
        ui.add_space(theme.spacing.xxxl - ui.spacing().item_spacing.y);
    }
    ui.add(
        egui::Label::new(
            egui::RichText::new(l10n::text(ui.ctx(), title).to_uppercase())
                .size(theme.text.small)
                .color(theme.ui.text_muted),
        )
        .truncate(),
    );
    ui.add_space(theme.spacing.md);
}

/// The circled `i` through which TradingView shows an input's tooltip.
fn tooltip_mark(ui: &mut egui::Ui, tooltip: &str) {
    let theme = ui.active_theme();
    let diameter = 14.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(diameter, diameter), egui::Sense::hover());
    let color = if response.hovered() {
        theme.ui.text
    } else {
        theme.ui.text_muted
    };
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.0, color);
    painter.circle_stroke(rect.center(), diameter / 2.0 - 0.5, stroke);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "i",
        egui::FontId::proportional(9.0),
        color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), "Info")
    });
    response.on_hover_text(l10n::text(ui.ctx(), tooltip));
}

impl IndicatorSettingsDialog {
    /// Open on the current values of the study identified by `id`.
    pub fn open(&mut self, id: SeriesId, study: &dyn Indicator, interval: Option<Timeframe>) {
        if !study.user_edit_enabled() {
            self.edit = None;
            return;
        }
        self.original = Some(study.snapshot_settings());
        self.previewed = None;
        self.edit = Some(StudyEdit {
            id,
            inputs: Vec::new(),
            settings: study.settings(),
        });
        self.inputs = study.inputs();
        self.title = study.name().to_owned();
        self.line_names = study.line_names();
        self.gradient_names = study.gradients().iter().map(|fill| fill.name).collect();
        self.levels = study
            .pane()
            .levels
            .into_iter()
            .map(|(value, _, caption)| (value, caption))
            .collect();
        self.overlay = study.is_overlay();
        self.price_scale = study.scale() == StudyScale::Main;
        self.style_colors_editable = study.style_colors_editable();
        self.current_interval = interval;
        self.template = Some(StudyTemplate::from_study(study));
        self.template_menu.close();
        self.template_menu.set_name("");
        // A template name is per study: two studies may both have a "Mine" without sharing it.
        self.template_menu.set_key_prefix(format!("{}\u{1f}", self.title));
        self.tab = Tab::Inputs;
        self.sources.clear();
    }

    /// Attach the host's storage, so saved templates outlive this session.
    pub fn set_storage(&mut self, storage: std::sync::Arc<dyn crate::services::Storage>) {
        self.templates.set_storage(storage);
    }

    /// The intervals the chart offers, such as its top toolbar menu lists, including the user's
    /// custom ones. An empty list falls back to the built-in presets.
    pub fn set_intervals(&mut self, intervals: Vec<Timeframe>) {
        self.intervals = intervals;
    }

    /// Open on a chart study and offer its other studies as source inputs, excluding cycles.
    pub fn open_for_chart(&mut self, chart: &crate::widget::Chart, id: SeriesId) -> bool {
        let Some((_, study)) = chart.indicators().find(|(candidate, _)| *candidate == id) else {
            return false;
        };
        self.open(id, study, chart.timeframe());
        if !self.is_open() {
            return false;
        }
        let studies: Vec<_> = chart.indicators().collect();
        for (candidate, study) in &studies {
            let mut next = Some(candidate.0);
            for _ in 0..=studies.len() {
                let Some(current) = next else {
                    break;
                };
                if current == id.0 {
                    break;
                }
                next = studies
                    .iter()
                    .find(|(id, _)| id.0 == current)
                    .and_then(|(_, study)| match study.source() {
                        Some(crate::studies::StudySource::Study { id, .. }) => Some(id),
                        _ => None,
                    });
            }
            if next.is_some() {
                continue;
            }
            for (plot, name) in study.line_names().into_iter().enumerate() {
                self.sources.push((
                    crate::studies::StudySource::Study {
                        id: candidate.0,
                        plot,
                    },
                    format!("{}: {name}", study.name()),
                ));
            }
        }
        true
    }

    /// Whether an edit is open.
    pub fn is_open(&self) -> bool {
        self.edit.is_some()
    }

    /// Show an edit while its study still exists and permits editing. Revoking permission
    /// discards an already open edit. The host must recheck permission before applying it.
    pub fn show_for_chart(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        chart: &crate::widget::Chart,
    ) -> Option<StudyEdit> {
        if let Some(edit) = &self.edit
            && !chart.indicator_user_edit_enabled(edit.id)
        {
            self.edit = None;
        }
        self.show(ctx, theme)
    }

    /// Preview staged values on the chart without recording history. Closing or cancelling
    /// restores the opening settings on the current bars. Ok restores them too, then returns
    /// the final edit for the host to commit in one [`Chart::user_action`](crate::widget::Chart::user_action).
    /// Call this every frame from opening until the dialog closes, using the same chart.
    pub fn show_preview_for_chart(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        chart: &mut crate::widget::Chart,
    ) -> Option<StudyEdit> {
        let id = self.edit.as_ref()?.id;
        self.current_interval = chart.timeframe();
        let result = self.show_for_chart(ctx, theme, chart);
        if self.edit.is_none() {
            if self.previewed.take().is_some()
                && let Some(original) = self.original.take()
                && let Some(study) = chart.indicator_mut(id)
            {
                // The host can revoke editing while a preview is open.
                let enabled = study.user_edit_enabled();
                study.restore_settings(&original).ok()?;
                if let Some(interval) = self.current_interval {
                    study.set_timeframe(interval);
                }
                if !enabled {
                    let mut settings = study.settings();
                    settings.user_edit_enabled = Some(false);
                    study.apply_settings(&[], settings).ok()?;
                }
                ctx.request_repaint();
            }
            return result;
        }
        // A study that draws its plots only once it has run may finish after the dialog opened,
        // and edits staged for the plot count it had then would be rejected one by one.
        let lines = chart
            .indicators()
            .find(|(candidate, _)| *candidate == id)
            .map(|(_, study)| study.line_count());
        if lines != Some(self.edit.as_ref()?.settings.plots.len())
            && let Some(study) = chart.indicator_mut(id)
        {
            self.edit.as_mut()?.settings = study.settings();
            self.line_names = study.line_names();
            self.previewed = None;
        }
        let mut pending = self.edit.as_ref()?.clone();
        pending.inputs = self
            .inputs
            .iter()
            .map(|input| (input.id.clone(), input.value.clone()))
            .collect();
        if self.previewed.as_ref() != Some(&pending)
            && let Some(study) = chart.indicator_mut(id)
            && study
                .apply_settings(&pending.inputs, pending.settings.clone())
                .is_ok()
        {
            // Inputs can change the number of plots and the declared guide values.
            pending.settings = study.settings();
            self.edit.as_mut()?.settings = pending.settings.clone();
            self.line_names = study.line_names();
            self.levels = study
                .pane()
                .levels
                .into_iter()
                .map(|(value, _, caption)| (value, caption))
                .collect();
            self.previewed = Some(pending);
            ctx.request_repaint();
        }
        None
    }

    /// Show the staged edit. Ok returns it once; the host calls
    /// [`Indicator::apply_settings`] on the original study, then lets the chart recalculate.
    pub fn show(&mut self, ctx: &egui::Context, _theme: &Theme) -> Option<StudyEdit> {
        self.templates.poll(ctx);
        let edit = self.edit.as_mut()?;
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let title = l10n::format_text(ctx, "{name} settings", &[("name", self.title.as_str())]);
        Modal::new("indicator_settings", title)
            .width(500.0)
            .min_height(400.0)
            .top(120.0)
            .draggable(true)
            .dim_background(false)
            .show(ctx, &mut open, |ui| {
                crate::ui_kit::tab_bar::TabBar::new(
                    &[Tab::Inputs, Tab::Style, Tab::Visibility],
                    &mut self.tab,
                )
                .show(ui);
                if let Some(error) = &self.templates.error {
                    ui.colored_label(ui.visuals().error_fg_color, l10n::text(ui.ctx(), error));
                }
                // TradingView's settings surface: filled rounded fields without an outline, a
                // roomier row than the panels around them, and square, small checkboxes.
                let theme = ui.active_theme();
                let field = theme.ui.panel_bg_secondary;
                let hover = field.lerp_to_gamma(theme.ui.text, 0.08);
                let corner = theme.radius.md.into();
                {
                    let widgets = &mut ui.visuals_mut().widgets;
                    for state in [&mut widgets.inactive, &mut widgets.open] {
                        state.bg_fill = field;
                        state.weak_bg_fill = field;
                        state.bg_stroke = egui::Stroke::NONE;
                        state.corner_radius = corner;
                    }
                    for state in [&mut widgets.hovered, &mut widgets.active] {
                        state.bg_fill = hover;
                        state.weak_bg_fill = hover;
                        state.bg_stroke = egui::Stroke::NONE;
                        state.corner_radius = corner;
                    }
                }
                // Text edits paint their fill from `extreme_bg_color`, not from the widgets.
                ui.visuals_mut().extreme_bg_color = field;
                ui.spacing_mut().item_spacing.y = theme.spacing.lg;
                ui.spacing_mut().interact_size.y = 26.0;
                ui.spacing_mut().button_padding = egui::vec2(theme.spacing.lg, theme.spacing.sm);
                ui.spacing_mut().icon_width = 16.0;
                ui.spacing_mut().icon_width_inner = 10.0;
                // A thin bar in its own column, so it neither covers the fields nor widens on
                // hover.
                crate::styles::menu_scroll_bar(ui);
                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 72.0).max(0.0))
                    .show(ui, |ui| match self.tab {
                        Tab::Inputs => {
                            let mut choice_labels = Vec::new();
                            if self.inputs.is_empty() {
                                ui.label(l10n::text(
                                    ui.ctx(),
                                    "This study has no editable inputs.",
                                ));
                            }
                            // A study source replaces the chart as the symbol the study
                            // calculates on, so its own symbol inputs no longer apply.
                            let study_source = self.inputs.iter().any(|input| {
                                matches!(
                                    input.value,
                                    InputValue::Source(crate::studies::StudySource::Study { .. })
                                )
                            });
                            let forced = |input: &StudyInput| {
                                study_source
                                    && matches!(
                                        input.id.as_str(),
                                        "calculation_symbol"
                                            | "calculation_timeframe"
                                            | "wait_for_close"
                                    )
                            };
                            for input in &mut self.inputs {
                                if forced(input) {
                                    input.value = input.default.clone();
                                }
                            }
                            let shown: Vec<_> = self
                                .inputs
                                .iter()
                                .map(|input| !forced(input) && input.is_shown(&self.inputs))
                                .collect();
                            // A Pine `active` input stays greyed while its boolean is off.
                            let enabled: Vec<_> = self
                                .inputs
                                .iter()
                                .map(|input| input.is_enabled(&self.inputs))
                                .collect();
                            let mut section: Option<String> = None;
                            let mut first_section = true;
                            let mut at = 0;
                            while at < shown.len() {
                                if !shown[at] {
                                    at += 1;
                                    continue;
                                }
                                let group = self.inputs[at].group.clone();
                                if first_section || group != section {
                                    if let Some(title) = &group {
                                        section_heading(ui, title, first_section);
                                    }
                                    section = group;
                                    first_section = false;
                                }
                                let inline = self.inputs[at]
                                    .inline
                                    .clone()
                                    .filter(|inline| !inline.is_empty());
                                let mut end = at + 1;
                                if let Some(inline) = &inline {
                                    while end < shown.len()
                                        && shown[end]
                                        && self.inputs[end].inline.as_deref()
                                            == Some(inline.as_str())
                                    {
                                        end += 1;
                                    }
                                }
                                if inline.is_some() {
                                    let mut tooltip = None;
                                    ui.horizontal_wrapped(|ui| {
                                        for index in at..end {
                                            let input = &mut self.inputs[index];
                                            let before = input.value.clone();
                                            tooltip = input.tooltip.clone().or(tooltip);
                                            if matches!(&input.kind, InputKind::Toggle) {
                                                let InputValue::Toggle(toggle) = &mut input.value
                                                else {
                                                    continue;
                                                };
                                                checkbox(
                                                    ui,
                                                    toggle,
                                                    l10n::text(ui.ctx(), &input.label),
                                                );
                                            } else {
                                                let enabled = enabled[index];
                                                ui.add_enabled_ui(enabled, |ui| {
                                                    let label = (!input.label.is_empty()).then(|| {
                                                        ui.label(l10n::text(ui.ctx(), &input.label)).id
                                                    });
                                                    let response =
                                                        crate::ui::strategy_report::inputs::show_input_control(
                                                            ui,
                                                            input,
                                                            &self.sources,
                                                            &self.intervals,
                                                            label,
                                                        );
                                                    if let Some(label) = label {
                                                        response.labelled_by(label);
                                                    }
                                                });
                                            }
                                            if before != input.value
                                                && let (
                                                    InputKind::Choice(choices),
                                                    InputValue::Choice(choice),
                                                ) = (&input.kind, &input.value)
                                                && let Some(label) = choices.get(*choice)
                                            {
                                                choice_labels
                                                    .push((input.id.clone(), label.clone()));
                                            }
                                        }
                                        if let Some(tooltip) = tooltip {
                                            tooltip_mark(ui, &tooltip);
                                        }
                                    });
                                } else {
                                    let input = &mut self.inputs[at];
                                    let before = input.value.clone();
                                    let enabled = enabled[at];
                                    ui.add_enabled_ui(enabled, |ui| {
                                        ui.horizontal(|ui| {
                                            if let (
                                                InputKind::Toggle,
                                                InputValue::Toggle(toggle),
                                            ) = (&input.kind, &mut input.value)
                                            {
                                                // A switch reads as its own row, not as a field.
                                                checkbox(
                                                    ui,
                                                    toggle,
                                                    l10n::text(ui.ctx(), &input.label),
                                                );
                                                if let Some(tooltip) = &input.tooltip {
                                                    tooltip_mark(ui, tooltip);
                                                }
                                                return;
                                            }
                                            // Leave the fields a fixed part of the row, so a long
                                            // title is shortened instead of pushing them out.
                                            let fields =
                                                crate::ui::strategy_report::inputs::control_width(
                                                    &input.kind,
                                                )
                                                .map_or_else(
                                                    || {
                                                        (ui.available_width() * 0.4)
                                                            .clamp(120.0, 240.0)
                                                    },
                                                    |width| width + 24.0,
                                                );
                                            // TradingView puts the tooltip mark by the label.
                                            let mark = if input.tooltip.is_some() {
                                                20.0
                                            } else {
                                                0.0
                                            };
                                            let label = ui
                                                .allocate_ui_with_layout(
                                                    egui::vec2(
                                                        (ui.available_width() - fields - mark)
                                                            .max(0.0),
                                                        ui.spacing().interact_size.y,
                                                    ),
                                                    egui::Layout::left_to_right(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.add(
                                                            egui::Label::new(l10n::text(
                                                                ui.ctx(),
                                                                &input.label,
                                                            ))
                                                            .truncate(),
                                                        )
                                                    },
                                                )
                                                .inner;
                                            if let Some(tooltip) = &input.tooltip {
                                                tooltip_mark(ui, tooltip);
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    crate::ui::strategy_report::inputs::show_input_control(
                                                        ui,
                                                        input,
                                                        &self.sources,
                                                        &self.intervals,
                                                        Some(label.id),
                                                    )
                                                    .labelled_by(label.id);
                                                },
                                            );
                                        });
                                    });
                                    if before != input.value
                                        && let (
                                            InputKind::Choice(choices),
                                            InputValue::Choice(choice),
                                        ) = (&input.kind, &input.value)
                                        && let Some(label) = choices.get(*choice)
                                    {
                                        choice_labels.push((input.id.clone(), label.clone()));
                                    }
                                }
                                at = end;
                            }
                            // A stale saved label would otherwise override the user's choice on Ok.
                            for (id, label) in choice_labels {
                                let label_id = format!("{id}_label");
                                if let Some(input) = self.inputs.iter_mut().find(|input| {
                                    input.id == label_id
                                        && matches!(input.kind, InputKind::Text)
                                        && input.shown_when.as_ref().is_some_and(
                                            |(choice, choices)| choice == &id && choices.is_empty(),
                                        )
                                }) {
                                    input.value = InputValue::Text(label);
                                }
                            }
                        }
                        Tab::Style => {
                            let theme = ui.active_theme();
                            let colors = self.style_colors_editable;
                            let mut first = true;
                            if !edit.settings.plots.is_empty() {
                                section_heading(ui, "Plots", first);
                                first = false;
                            }
                            for (line, plot) in edit.settings.plots.iter_mut().enumerate() {
                                let name = self
                                    .line_names
                                    .get(line)
                                    .map_or("Plot", String::as_str)
                                    .to_owned();
                                ui.push_id(line, |ui| {
                                    ui.horizontal(|ui| {
                                        let shown = checkbox(ui, &mut plot.visible, "");
                                        if colors {
                                            colour_well(ui, &mut plot.color).labelled_by(shown.id);
                                        }
                                        let label = ui.add(
                                            egui::Label::new(l10n::text(ui.ctx(), &name))
                                                .truncate(),
                                        );
                                        shown.labelled_by(label.id);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                width_picker(ui, &mut plot.width);
                                            },
                                        );
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_space(theme.spacing.lg);
                                        pattern_combo(ui, &mut plot.pattern);
                                        egui::ComboBox::from_id_salt("plot_type")
                                            .selected_text(l10n::text(
                                                ui.ctx(),
                                                plot.plot_type.name(),
                                            ))
                                            .show_ui(ui, |ui| {
                                                for kind in PlotType::ALL {
                                                    let label = l10n::text(ui.ctx(), kind.name());
                                                    // A saved choice stays listed and selected.
                                                    match kind
                                                        .incompatibility(
                                                            self.overlay,
                                                            self.price_scale,
                                                        )
                                                        .filter(|_| kind != plot.plot_type)
                                                    {
                                                        Some(reason) => {
                                                            ui.add_enabled(
                                                                false,
                                                                egui::Button::selectable(
                                                                    false, label,
                                                                ),
                                                            )
                                                            .on_disabled_hover_text(l10n::text(
                                                                ui.ctx(),
                                                                reason,
                                                            ));
                                                        }
                                                        None => {
                                                            ui.selectable_value(
                                                                &mut plot.plot_type,
                                                                kind,
                                                                label,
                                                            );
                                                        }
                                                    }
                                                }
                                            })
                                            .response
                                            .accessible_name(l10n::text(ui.ctx(), "Plot type"));
                                        let mut tagged =
                                            !edit.settings.untagged_plots.contains(&line);
                                        if checkbox(
                                            ui,
                                            &mut tagged,
                                            l10n::text(ui.ctx(), "Value on scale"),
                                        )
                                        .changed()
                                        {
                                            edit.settings
                                                .untagged_plots
                                                .retain(|&other| other != line);
                                            if !tagged {
                                                edit.settings.untagged_plots.push(line);
                                            }
                                        }
                                        let mut price_line =
                                            edit.settings.price_line_plots.contains(&line);
                                        if checkbox(
                                            ui,
                                            &mut price_line,
                                            l10n::text(ui.ctx(), "Latest value line"),
                                        )
                                        .changed()
                                        {
                                            edit.settings
                                                .price_line_plots
                                                .retain(|&other| other != line);
                                            if price_line {
                                                edit.settings.price_line_plots.push(line);
                                            }
                                        }
                                    });
                                    if let Some(variants) =
                                        edit.settings.plot_variants.get_mut(line)
                                    {
                                        for (index, variant) in variants.iter_mut().enumerate() {
                                            ui.push_id(("variant", index), |ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(l10n::text(ui.ctx(), &variant.name));
                                                    if colors {
                                                        colour_well(ui, &mut variant.color);
                                                    }
                                                    width_picker(ui, &mut variant.width);
                                                });
                                            });
                                        }
                                    }
                                });
                            }
                            if !edit.settings.levels.is_empty() {
                                section_heading(ui, "Levels", first);
                                first = false;
                            }
                            for (index, level) in edit.settings.levels.iter_mut().enumerate() {
                                let (drawn, caption) = self
                                    .levels
                                    .get(index)
                                    .copied()
                                    .unwrap_or((f64::NAN, "Level"));
                                ui.push_id(("level", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        let shown = checkbox(ui, &mut level.visible, "");
                                        if colors {
                                            colour_well(ui, &mut level.color)
                                                .accessible_name(l10n::text(ui.ctx(), "Level colour"));
                                        }
                                        let label = ui.label(l10n::text(ui.ctx(), caption));
                                        shown.labelled_by(label.id);
                                        let mut value = level.value.unwrap_or(drawn);
                                        if ui
                                            .add(egui::DragValue::new(&mut value).speed(0.1))
                                            .accessible_name(l10n::text(ui.ctx(), "Level value"))
                                            .changed()
                                        {
                                            level.value = Some(value);
                                        }
                                        pattern_combo(ui, &mut level.pattern);
                                        width_picker(ui, &mut level.width);
                                        checkbox(
                                            ui,
                                            &mut level.price_line,
                                            l10n::text(ui.ctx(), "Latest value line"),
                                        );
                                    });
                                });
                            }
                            if edit.settings.levels.len() >= 2 {
                                ui.horizontal_wrapped(|ui| {
                                    checkbox(
                                        ui,
                                        &mut edit.settings.fill_between_levels,
                                        l10n::text(ui.ctx(), "Fill between levels"),
                                    );
                                    if colors {
                                        colour_well(ui, &mut edit.settings.level_fill_color)
                                            .accessible_name(l10n::text(ui.ctx(), "Fill colour"));
                                    }
                                });
                            }
                            // A fill is its own style row, as TradingView lists `Bands Fill #1`.
                            if !edit.settings.fills.is_empty() {
                                section_heading(ui, "Fills", first);
                                first = false;
                            }
                            for (index, fill) in edit.settings.fills.iter_mut().enumerate() {
                                ui.push_id(("fill", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        checkbox(
                                            ui,
                                            &mut fill.visible,
                                            l10n::format_text(
                                                ui.ctx(),
                                                "Bands Fill #{number}",
                                                &[("number", (index + 1).to_string())],
                                            ),
                                        );
                                        if colors {
                                            colour_well(ui, &mut fill.color)
                                                .accessible_name(l10n::text(ui.ctx(), "Band colour"));
                                            // A two-colour fill, as Ichimoku's cloud declares, shows
                                            // its second swatch, but nothing invents one.
                                            if let Some(color) = &mut fill.inverted_color {
                                                colour_well(ui, color).accessible_name(
                                                    l10n::text(ui.ctx(), "Band colour below"),
                                                );
                                            }
                                        }
                                    });
                                });
                            }
                            let background = edit.settings.background.is_some()
                                || edit.settings.background_visible
                                || !edit.settings.gradients.is_empty();
                            if background {
                                section_heading(ui, "Background", first);
                                first = false;
                            }
                            ui.horizontal_wrapped(|ui| {
                                let mut enabled = edit.settings.background.is_some()
                                    && edit.settings.background_visible;
                                if checkbox(
                                    ui,
                                    &mut enabled,
                                    l10n::text(ui.ctx(), "Pane tint"),
                                )
                                .changed()
                                {
                                    edit.settings.background_visible = enabled;
                                    if enabled && edit.settings.background.is_none() {
                                        edit.settings.background =
                                            Some(egui::Color32::from_rgba_unmultiplied(
                                                120, 123, 134, 16,
                                            ));
                                    }
                                }
                                if colors
                                    && let Some(color) = &mut edit.settings.background
                                {
                                    colour_well(ui, color)
                                        .accessible_name(l10n::text(ui.ctx(), "Pane tint colour"));
                                }
                            });
                            for (index, fill) in edit.settings.gradients.iter_mut().enumerate() {
                                ui.push_id(("gradient", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        checkbox(
                                            ui,
                                            &mut fill.visible,
                                            l10n::text(
                                                ui.ctx(),
                                                self.gradient_names
                                                    .get(index)
                                                    .copied()
                                                    .unwrap_or("Gradient"),
                                            ),
                                        );
                                        if colors {
                                            for (end, color) in fill.colors.iter_mut().enumerate() {
                                                colour_well(ui, color).accessible_name(
                                                    l10n::text(
                                                        ui.ctx(),
                                                        if end == 0 {
                                                            "First colour"
                                                        } else {
                                                            "Second colour"
                                                        },
                                                    ),
                                                );
                                            }
                                        }
                                    });
                                });
                            }
                            section_heading(ui, "Precision", first);
                            ui.horizontal_wrapped(|ui| {
                                let mut automatic = edit.settings.precision.is_none();
                                if checkbox(
                                    ui,
                                    &mut automatic,
                                    l10n::text(ui.ctx(), "Automatic"),
                                )
                                .changed()
                                {
                                    edit.settings.precision =
                                        if automatic { None } else { Some(2) };
                                }
                                if let Some(precision) = &mut edit.settings.precision {
                                    ui.add(
                                        egui::DragValue::new(precision)
                                            .range(0..=12)
                                            .suffix(l10n::text(ui.ctx(), " decimals")),
                                    )
                                    .accessible_name(l10n::text(ui.ctx(), "Precision"));
                                }
                            });
                            checkbox(
                                ui,
                                &mut edit.settings.show_legend_values,
                                l10n::text(ui.ctx(), "Values in status line"),
                            );
                        }
                        Tab::Visibility => {
                            section_heading(ui, "Show on intervals", true);
                            let mut intervals = self.intervals.clone();
                            if intervals.is_empty() {
                                intervals = Timeframe::all();
                            }
                            for interval in self
                                .current_interval
                                .iter()
                                .chain(&edit.settings.hidden_intervals)
                            {
                                if !intervals.contains(interval) {
                                    intervals.push(*interval);
                                }
                            }
                            ui.horizontal_wrapped(|ui| {
                                for interval in intervals {
                                    let mut visible =
                                        !edit.settings.hidden_intervals.contains(&interval);
                                    if checkbox(
                                        ui,
                                        &mut visible,
                                        l10n::text(ui.ctx(), interval.to_string()),
                                    )
                                    .changed()
                                    {
                                        edit.settings.hidden_intervals.retain(|tf| *tf != interval);
                                        if !visible {
                                            edit.settings.hidden_intervals.push(interval);
                                        }
                                    }
                                }
                            });
                        }
                    });
                let valid = self.inputs.iter().all(|input| input.accepts(&input.value))
                    && edit
                        .settings
                        .levels
                        .iter()
                        .all(|level| level.value.is_none_or(f64::is_finite));
                (apply, cancel) = DialogFooter::new("Ok")
                    .accent_primary()
                    .filled_secondary()
                    .primary_enabled(valid)
                    .secondary("Cancel")
                    .show_with_left(ui, |ui| {
                        let leading =
                            [TemplateMenuLeading::new(l10n::text(ui.ctx(), "Reset inputs"))];
                        // TradingView saves a template per study, so list only this study's,
                        // as the drawing tools do per tool.
                        let title = self.title.clone();
                        let inputs = &self.inputs;
                        let opened = &self.template;
                        let current = || {
                            let mut template = opened
                                .clone()
                                .ok_or_else(|| "No study template".to_owned())?;
                            template.inputs = inputs
                                .iter()
                                .map(|input| (input.id.clone(), input.value.clone()))
                                .collect();
                            template.settings = edit.settings.clone();
                            Ok(template)
                        };
                        let outcome = self.template_menu.show(
                            ui,
                            &theme,
                            &mut self.templates,
                            &leading,
                            |_, template| template.name == title,
                            current,
                        );
                        if outcome.leading == Some(0) {
                            for input in &mut self.inputs {
                                input.value = input.default.clone();
                            }
                        }
                        if let Some(name) = outcome.load
                            && let Some(template) =
                                self.templates.entries().get(&name).cloned()
                        {
                            for input in &mut self.inputs {
                                if let Some((_, value)) =
                                    template.inputs.iter().find(|(id, _)| *id == input.id)
                                    && input.accepts(value)
                                {
                                    input.value = value.clone();
                                }
                            }
                            edit.settings = template.settings.clone();
                        }
                    });
            });
        if !open || cancel {
            self.edit = None;
            return None;
        }
        if apply {
            let mut edit = self.edit.take()?;
            edit.inputs = self
                .inputs
                .iter()
                .map(|input| (input.id.clone(), input.value.clone()))
                .collect();
            return Some(edit);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{ConfiguredStudy, SMA};

    /// A source edit must change the basis without flattening Keltner's range bars. All three
    /// band studies preview, cancel and save independent styles as one undoable edit.
    #[test]
    fn channel_sources_bands_preview_cancel_and_stream_restore() {
        use crate::model::{Bar, BarData, PriceSource};
        use crate::studies::{IndicatorFactory, StudySource, StudyTemplate};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bar = |i: i64, open, high, low, close| {
            Bar::new(
                chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                open,
                high,
                low,
                close,
                1.0,
            )
        };
        for name in ["BB", "Envelopes", "Keltner"] {
            let mut bars = vec![
                bar(0, 10.0, 14.0, 8.0, 12.0),
                bar(1, 20.0, 24.0, 18.0, 22.0),
                bar(2, 16.0, 20.0, 14.0, 18.0),
                bar(3, 24.0, 28.0, 22.0, 26.0),
            ];
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min1);
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            if name != "BB" {
                let average = study
                    .inputs()
                    .into_iter()
                    .find(|input| {
                        input.id
                            == if name == "Keltner" {
                                "average"
                            } else {
                                "ma_type"
                            }
                    })
                    .unwrap();
                assert_eq!(average.value, InputValue::Toggle(name == "Keltner"));
            }
            let before = study.snapshot_settings();
            let defaults = study.settings();
            assert!(defaults.price_line_plots.is_empty());
            assert_eq!(defaults.fills.len(), 1);
            assert!(defaults.fills[0].visible);
            let mut edited = defaults.clone();
            edited.price_line_plots = vec![0, 2];
            edited.untagged_plots = vec![0, 1, 2];
            edited.plots[1].visible = false;
            edited.plots[0].width = 3.0;
            edited.plots[0].pattern = LineStyle::Dashed;
            edited.fills[0].color = egui::Color32::from_rgba_unmultiplied(80, 120, 160, 64);
            edited.fills[0].visible = false;
            let mut dialog = IndicatorSettingsDialog::default();
            for (action, theme, size) in [
                ("Cancel", Theme::dark(), egui::vec2(1440.0, 900.0)),
                ("Ok", Theme::light(), egui::vec2(420.0, 640.0)),
            ] {
                assert!(dialog.open_for_chart(&chart, id));
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    input.value = match input.id.as_str() {
                        "period" | "ema_period" | "atr_period" => InputValue::Length(2),
                        "average" => InputValue::Toggle(false),
                        "source" => InputValue::Source(StudySource::Price(PriceSource::Open)),
                        "plot_offset" => InputValue::Integer(1),
                        _ => input.value.clone(),
                    };
                }
                let mut applied = None;
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_context_setup(egui_extras::install_image_loaders)
                    .with_size(size)
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                if name != "BB" {
                    for _ in 0..2 {
                        harness.get_by_label("Exponential basis").click();
                        harness.run();
                    }
                }
                drop(harness);
                let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
                assert_eq!(study.settings(), edited);
                assert_eq!(study.source(), Some(StudySource::Price(PriceSource::Open)));
                assert_eq!(study.plot_offset(0), 1, "{name}");
                assert!(study.fills().is_empty());
                assert!(study.plot_price_line(0));
                assert!(!study.plot_price_line(1));
                assert!(study.plot_price_line(2));
                assert!(!chart.undo(), "preview does not enter history");
                dialog.tab = Tab::Style;
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_context_setup(egui_extras::install_image_loaders)
                    .with_size(size)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                assert_eq!(harness.query_all_by_label("Latest value line").count(), 3);
                // The narrow window scrolls the tail of the Style tab out of view.
                harness.get_by_label("Bands Fill #1").scroll_to_me();
                harness.run();
                harness.get_by_label("Bands Fill #1").click();
                harness.run();
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .snapshot_settings()
                        == before
                );
                if action == "Cancel" {
                    assert!(applied.is_none());
                } else {
                    let edit = applied.unwrap();
                    edited.fills[0].visible = true;
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap();
                    });
                }
            }
            assert!(chart.undo());
            assert!(
                chart
                    .indicators()
                    .find(|(i, _)| *i == id)
                    .unwrap()
                    .1
                    .snapshot_settings()
                    == before
            );
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            // Last two opens give means 20, 22, 29 and population deviations 4, 6, 1.
            // True ranges start 6,12,8,10. Correcting the second high gives 6,18,8,10;
            // a last-bar tick changes the final TR to 14, then the appended bar has TR 7.
            for (step, middle, width) in match name {
                "BB" => [
                    (0, 20.0, 8.0),
                    (1, 20.0, 8.0),
                    (2, 22.0, 12.0),
                    (3, 29.0, 2.0),
                ],
                "Envelopes" => [
                    (0, 20.0, 2.0),
                    (1, 20.0, 2.0),
                    (2, 22.0, 2.2),
                    (3, 29.0, 2.9),
                ],
                _ => [
                    (0, 20.0, 18.5),
                    (1, 20.0, 20.0),
                    (2, 22.0, 24.0),
                    (3, 29.0, 19.0),
                ],
            } {
                match step {
                    0 => study.calculate(&bars),
                    1 => {
                        bars[1].high = 30.0;
                        study.update(&bars, 1);
                    }
                    2 => {
                        bars[3] = bar(3, 28.0, 32.0, 22.0, 30.0);
                        study.update(&bars, 3);
                    }
                    _ => {
                        bars.push(bar(4, 30.0, 35.0, 28.0, 32.0));
                        study.update(&bars, 4);
                    }
                }
                let wanted = if name == "Keltner" {
                    [middle, middle + width, middle - width]
                } else {
                    [middle + width, middle, middle - width]
                };
                for (line, want) in wanted.into_iter().enumerate() {
                    let got = study.plot_value(line, bars.len()).unwrap();
                    assert!(
                        (got - want).abs() < 1e-9,
                        "{name} step {step}, line {line}: {got} vs {want}"
                    );
                }
            }
            if name == "Keltner" {
                let mut legacy = StudyTemplate::from_study(study);
                for (id, value) in &mut legacy.inputs {
                    if id == "source" {
                        *value = InputValue::Choice(0);
                    } else if id == "average" {
                        *value = InputValue::Choice(1);
                    }
                }
                let mut legacy = legacy.create().unwrap();
                legacy.calculate(&bars);
                assert_eq!(legacy.source(), Some(StudySource::Price(PriceSource::Open)));
                for line in 0..3 {
                    for i in 0..bars.len() {
                        assert_eq!(
                            legacy.values().value(line, i),
                            study.values().value(line, i)
                        );
                    }
                }
                // RMA(2) of ranges 6,12,6,10,7 ends at 63/8; the last TR is 7.
                for (band, width) in [(1, 14.0), (2, 63.0 / 4.0)] {
                    study.set_input("band", InputValue::Choice(band)).unwrap();
                    study.calculate(&bars);
                    assert!((study.values().value(1, 4).unwrap() - (29.0 + width)).abs() < 1e-9);
                }
            }
            let saved = serde_json::to_value(StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_value::<StudyTemplate>(saved.clone())
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..3 {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            // Older styles inherit a visible band and leave latest-value lines disabled.
            let mut older = saved;
            for key in ["fills", "price_line_plots"] {
                older["settings"].as_object_mut().unwrap().remove(key);
            }
            let older = serde_json::from_value::<StudyTemplate>(older)
                .unwrap()
                .create()
                .unwrap();
            assert!(older.settings().fills[0].visible);
            assert!(older.settings().price_line_plots.is_empty());
            if name != "BB" {
                for enabled in [false, true] {
                    let mut legacy = StudyTemplate::from_study(study);
                    let field = if name == "Keltner" {
                        "average"
                    } else {
                        "ma_type"
                    };
                    for (id, value) in &mut legacy.inputs {
                        if id == field {
                            *value =
                                InputValue::Choice(usize::from(enabled != (name == "Keltner")));
                        }
                    }
                    let mut legacy = legacy.create().unwrap();
                    legacy.calculate(&bars);
                    let basis = if !enabled {
                        29.0
                    } else if name == "Keltner" {
                        755.0 / 27.0
                    } else {
                        2270.0 / 81.0
                    };
                    let line = usize::from(name == "Envelopes");
                    assert!((legacy.values().value(line, 4).unwrap() - basis).abs() < 1e-9);
                }
            }
            if name == "Keltner" {
                study.set_input("band", InputValue::Choice(0)).unwrap();
                study.update_source(&bars, 0, &[10.0, f64::NAN, 16.0, 28.0, 30.0]);
                assert!(study.values().value(0, 1).is_none());
                // A missing source leaves a basis gap; ATR still reads every original bar.
                assert!((study.values().value(1, 4).unwrap() - 48.0).abs() < 1e-9);
            }
        }
    }

    /// Channel fill styles and fork transparency preview, cancel, commit and restore on live bars.
    #[test]
    fn channel_and_fork_backgrounds_survive_preview_and_restore() {
        use crate::model::{Bar, BarData};
        use crate::studies::{IndicatorFactory, StudyTemplate};
        use egui_kittest::{Harness, kittest::Queryable};

        for name in ["Donchian", "Auto Pitchfork"] {
            let channel = name == "Donchian";
            let mut bars: Vec<_> = [
                100.0, 104.0, 107.0, 112.0, 104.0, 100.0, 106.0, 109.0, 113.0, 117.0,
            ]
            .into_iter()
            .enumerate()
            .map(|(i, low)| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    low,
                    low + 1.0,
                    low,
                    low,
                    1.0,
                )
            })
            .collect();
            let mut chart = crate::widget::Chart::new(BarData::from_bars(bars.clone()));
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let before = chart.indicator_mut(id).unwrap().snapshot_settings();
            let defaults = chart.indicator_mut(id).unwrap().settings();
            let mut edited = defaults.clone();
            if channel {
                assert_eq!(edited.fills.len(), 1);
                edited.fills[0].color = egui::Color32::from_rgba_unmultiplied(120, 40, 180, 64);
                edited.price_line_plots = vec![0, 1];
                edited.untagged_plots = vec![0, 1, 2];
            }
            let inputs: Vec<(String, InputValue)> = if channel {
                vec![
                    ("period".into(), InputValue::Length(3)),
                    ("offset".into(), InputValue::Integer(2)),
                ]
            } else {
                vec![
                    ("swing_size".into(), InputValue::Choice(1)),
                    ("depth".into(), InputValue::Length(3)),
                    ("fork_transparency".into(), InputValue::Length(75)),
                ]
            };
            for (action, theme) in [("Cancel", Theme::light()), ("Ok", Theme::dark())] {
                let mut dialog = IndicatorSettingsDialog::default();
                assert!(dialog.open_for_chart(&chart, id));
                dialog.tab = if channel { Tab::Style } else { Tab::Inputs };
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for (id, value) in &inputs {
                    dialog
                        .inputs
                        .iter_mut()
                        .find(|input| input.id == *id)
                        .unwrap()
                        .value = value.clone();
                }
                let mut applied = None;
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                if channel {
                    assert_eq!(harness.query_all_by_label("Latest value line").count(), 3);
                    // The fill switch keeps the chosen colour and opacity while hidden.
                    harness.get_by_label("Bands Fill #1").click();
                    harness.run();
                    harness.get_by_label("Bands Fill #1").click();
                    harness.run();
                } else {
                    assert!(
                        harness
                            .query_all_by_label("Background transparency")
                            .next()
                            .is_some()
                    );
                }
                drop(harness);
                let study = chart.indicator_mut(id).unwrap();
                assert_eq!(study.settings(), edited);
                if channel {
                    // At bar 9: max(110,114,118)=118, min(109,113,117)=109.
                    assert_eq!(study.plot_value(0, 11), Some(113.5));
                    assert_eq!(study.plot_value(1, 11), Some(118.0));
                    assert_eq!(study.plot_value(2, 11), Some(109.0));
                    assert_eq!(study.fills()[0].color, edited.fills[0].color);
                    assert!(study.plot_price_line(0) && study.plot_price_line(1));
                    assert!(!study.plot_price_line(2));
                } else {
                    assert_eq!(
                        study.drawings()[0]
                            .pitchfork
                            .as_ref()
                            .unwrap()
                            .background_opacity,
                        64
                    );
                }
                assert!(!chart.undo(), "previews stay outside history");
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_context_setup(egui_extras::install_image_loaders)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(chart.indicator_mut(id).unwrap().snapshot_settings() == before);
                if action == "Ok" {
                    let edit = applied.unwrap();
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap()
                    });
                } else {
                    assert!(applied.is_none());
                }
            }
            assert!(chart.undo());
            assert!(chart.indicator_mut(id).unwrap().snapshot_settings() == before);
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            study.calculate(&bars);
            bars[9].high = 122.0;
            study.update(&bars, 9);
            if channel {
                assert_eq!(study.plot_value(0, 11), Some(115.5));
            }
            for low in [95.0, 94.0, 93.0] {
                bars.push(Bar::new(
                    chrono::DateTime::from_timestamp(bars.len() as i64 * 60, 0).unwrap(),
                    low,
                    100.0,
                    low,
                    low,
                    1.0,
                ));
                study.update(&bars, bars.len() - 1);
            }
            if channel {
                assert_eq!(study.plot_value(0, 14), Some(96.5));
            } else {
                assert_eq!(
                    study.drawings()[0]
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect::<Vec<_>>(),
                    [(5.0, 100.0), (9.0, 122.0), (12.0, 93.0)]
                );
            }
            let saved = serde_json::to_string(&StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..study.line_count() {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            if channel {
                let mut hidden = loaded.settings();
                hidden.fills[0].visible = false;
                loaded.apply_settings(&[], hidden).unwrap();
                assert!(loaded.fills().is_empty());
                assert_eq!(loaded.settings().fills[0].color, edited.fills[0].color);
                // Older templates without band settings restore without the band they did not
                // draw, which keeps the declared colour for when it is shown.
                let mut old =
                    serde_json::to_value(StudyTemplate::from_study(loaded.as_ref())).unwrap();
                old["settings"].as_object_mut().unwrap().remove("fills");
                let restored = serde_json::from_value::<StudyTemplate>(old)
                    .unwrap()
                    .create()
                    .unwrap();
                assert!(restored.fills().is_empty());
                assert_eq!(restored.settings().fills[0].color, defaults.fills[0].color);
            } else {
                assert_eq!(
                    loaded.drawings()[0]
                        .pitchfork
                        .as_ref()
                        .unwrap()
                        .background_opacity,
                    64
                );
                for (transparency, alpha) in [(0, 255), (50, 128), (85, 38), (100, 0)] {
                    loaded
                        .set_input("fork_transparency", InputValue::Length(transparency))
                        .unwrap();
                    loaded.calculate(&bars);
                    assert_eq!(
                        loaded.drawings()[0]
                            .pitchfork
                            .as_ref()
                            .unwrap()
                            .background_opacity,
                        alpha
                    );
                }
                let mut old =
                    serde_json::to_value(StudyTemplate::from_study(loaded.as_ref())).unwrap();
                old["inputs"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|input| input[0] != "fork_transparency");
                let mut restored = serde_json::from_value::<StudyTemplate>(old)
                    .unwrap()
                    .create()
                    .unwrap();
                restored.calculate(&bars);
                assert_eq!(
                    restored.drawings()[0]
                        .pitchfork
                        .as_ref()
                        .unwrap()
                        .background_opacity,
                    38
                );
            }
        }
    }

    #[test]
    fn smi_value_lines_apply_cancel_save_and_restore_independently() {
        use crate::scales::{PriceMap, PriceRange, PriceTransform};
        use crate::studies::{StochasticMomentumIndex, StudyTemplate};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study = ConfiguredStudy::new(Box::new(StochasticMomentumIndex::new(5, 2, 2, 3)));
        let mut bars: Vec<_> = (0..6)
            .map(|i| {
                crate::model::Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    100.0 + i as f64,
                    102.0 + i as f64,
                    98.0 + i as f64,
                    101.0 + i as f64,
                    1000.0,
                )
            })
            .collect();
        bars[5].close = 104.0;
        study.calculate(&bars);
        let defaults = study.settings();
        let before = study.snapshot_settings();
        assert!(defaults.price_line_plots.is_empty());
        assert!(defaults.levels.iter().all(|level| {
            !serde_json::to_value(level).unwrap()["price_line"]
                .as_bool()
                .unwrap_or(false)
        }));
        assert_eq!(
            study
                .pane()
                .levels
                .iter()
                .map(|level| level.0)
                .collect::<Vec<_>>(),
            [40.0, -40.0, 0.0]
        );
        assert_eq!(study.level_fill_indices(), Some([0, 1]));
        let mut dialog = IndicatorSettingsDialog::default();
        for (action, theme, size) in [
            ("Cancel", Theme::dark(), egui::vec2(360.0, 640.0)),
            ("Cancel", Theme::light(), egui::vec2(360.0, 640.0)),
            ("Ok", Theme::light(), egui::vec2(1440.0, 900.0)),
        ] {
            dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
            dialog.tab = Tab::Style;
            let mut applied = None;
            let setup_theme = theme.clone();
            let mut harness = Harness::builder()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &setup_theme);
                })
                .with_size(size)
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &theme) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            assert_eq!(harness.query_all_by_label("Latest value line").count(), 5);
            // Main, signal, upper and lower. The middle guide keeps its default.
            for index in [0, 1, 2, 3] {
                // The narrow window scrolls the lower rows out of view; a click needs them shown.
                harness
                    .query_all_by_label("Latest value line")
                    .nth(index)
                    .unwrap()
                    .scroll_to_me();
                harness.run();
                harness
                    .query_all_by_label("Latest value line")
                    .nth(index)
                    .unwrap()
                    .click();
                harness.run();
            }
            assert!(
                egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                    .contains_rect(harness.get_by_label(action).rect())
            );
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            assert!(study.snapshot_settings() == before);
            if action == "Ok" {
                let edit = applied.unwrap();
                study.apply_settings(&edit.inputs, edit.settings).unwrap();
            } else {
                assert!(applied.is_none());
            }
        }
        study.calculate(&bars);
        let edited = study.settings();
        let json = serde_json::to_value(&edited).unwrap();
        assert_eq!(json["price_line_plots"], serde_json::json!([0, 1]));
        for (index, enabled) in [(0, true), (1, true), (2, false)] {
            assert_eq!(json["levels"][index]["price_line"], enabled);
            assert_eq!(edited.levels[index].visible, defaults.levels[index].visible);
        }
        assert_eq!(edited.untagged_plots, defaults.untagged_plots);
        let after = study.snapshot_settings();
        let saved = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        let mut loaded = serde_json::from_value::<StudyTemplate>(saved.clone())
            .unwrap()
            .create()
            .unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), edited);
        study.restore_settings(&before).unwrap();
        assert_eq!(study.settings(), defaults);
        study.restore_settings(&after).unwrap();
        assert_eq!(study.settings(), edited);
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(study.clone_box());
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .apply_settings(&[], defaults.clone())
                .unwrap();
        });
        assert!(chart.undo());
        assert_eq!(
            chart
                .indicators()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
                .settings(),
            edited
        );
        assert!(chart.redo());
        assert_eq!(
            chart
                .indicators()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
                .settings(),
            defaults
        );

        // Independent hand values at bar 5: SMI=475/9, signal=575/9.
        // A 200 px pane from -100 to 100 maps a value v to y=100-v.
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 200.0));
        for (plots, guides, expected) in [
            (vec![], vec![], vec![]),
            (vec![0], vec![], vec![475.0 / 9.0]),
            (vec![1], vec![], vec![575.0 / 9.0]),
            (vec![], vec![0], vec![40.0]),
            (vec![], vec![1], vec![-40.0]),
            (
                vec![0, 1],
                vec![0, 1],
                vec![475.0 / 9.0, 575.0 / 9.0, 40.0, -40.0],
            ),
        ] {
            for (inverted, visible) in [(false, true), (true, true), (false, false), (true, false)]
            {
                let mut settings = edited.clone();
                settings.price_line_plots = plots.clone();
                settings.untagged_plots = vec![0, 1];
                for (index, level) in settings.levels.iter_mut().enumerate() {
                    level.price_line = guides.contains(&index);
                    level.visible = visible;
                }
                study.apply_settings(&[], settings).unwrap();
                let price = PriceMap::new(
                    PriceTransform::default(),
                    PriceRange::new(-100.0, 100.0),
                    0.0,
                    200.0,
                    inverted,
                );
                let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                    crate::chart::indicators::plots::paint_price_lines(
                        &ui.painter().with_clip_rect(rect),
                        &study,
                        &price,
                    );
                });
                let mut rows: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Mesh(mesh) if !mesh.vertices.is_empty() => {
                            let bounds = mesh.calc_bounds();
                            (bounds.width() >= 200.0 && bounds.height() <= 1.0)
                                .then_some(bounds.center().y)
                        }
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                let mut wanted: Vec<_> = expected
                    .iter()
                    .map(|value| {
                        if inverted {
                            100.0 + value
                        } else {
                            100.0 - value
                        }
                    })
                    .collect();
                rows.sort_by(f32::total_cmp);
                wanted.sort_by(f64::total_cmp);
                assert_eq!(
                    rows.len(),
                    wanted.len(),
                    "plots={plots:?}, guides={guides:?}, visible={visible}"
                );
                for (got, want) in rows.iter().zip(wanted) {
                    assert!(
                        (f64::from(*got) - want).abs() <= 0.5,
                        "{rows:?} vs {expected:?}"
                    );
                }
            }
        }
        // Settings predating these switches keep every new guide line disabled.
        let mut older = saved;
        for level in older["settings"]["levels"].as_array_mut().unwrap() {
            level.as_object_mut().unwrap().remove("price_line");
        }
        let older = serde_json::from_value::<StudyTemplate>(older)
            .unwrap()
            .create()
            .unwrap();
        let json = serde_json::to_value(older.settings()).unwrap();
        assert!(
            json["levels"]
                .as_array()
                .unwrap()
                .iter()
                .all(|level| level["price_line"] == false)
        );
    }

    /// Studies preview real inputs and independent guide styles, then cancel or commit
    /// as one undoable edit. Reference values use rational EMA, SMA and Wilder calculations.
    #[test]
    fn study_preview_cancel_apply_and_stream_restore() {
        use crate::model::{Bar, BarData, PriceSource};
        use crate::studies::{IndicatorFactory, StudySource, StudyTemplate};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        // Volume cases use highs of 20, lows of zero and volumes 1..=9. At bar 7 the
        // three-bar CMF is (3 + 1.4 + 4.8)/21 = 46/105; ADL sums to 13.
        // EFI(3) seeds from forces 4, -3, 12 (mean 13/3), then uses alpha 1/2.
        let cases: [(&str, [&[f64]; 3]); 8] = [
            (
                "SMI",
                [
                    &[24300.0 / 4577.0, -90248918812.0 / 92919667995.0],
                    &[-72900.0 / 4253.0, -1376112074668.0 / 86342003055.0],
                    &[92300.0 / 4969.0, 9100832864927708.0 / 1287100239540885.0],
                ],
            ),
            (
                "Stochastic",
                [
                    &[925.0 / 21.0, 865.0 / 21.0],
                    &[100.0 / 3.0, 215.0 / 6.0],
                    &[125.0 / 2.0, 575.0 / 12.0],
                ],
            ),
            (
                "StochRSI",
                [
                    &[15370.0 / 369.0, 860855.0 / 21402.0],
                    &[38425.0 / 1269.0, 1270975.0 / 36801.0],
                    &[101875.0 / 1269.0, 70150.0 / 1269.0],
                ],
            ),
            ("A/D", [&[13.0], &[57.0 / 5.0], &[177.0 / 10.0]]),
            ("CMF", [&[46.0 / 105.0], &[38.0 / 105.0], &[109.0 / 240.0]]),
            (
                "Chaikin Oscillator",
                [
                    &[387487.0 / 279936.0],
                    &[1564187.0 / 1399680.0],
                    &[15412753.0 / 8398080.0],
                ],
            ),
            (
                "Force Index",
                [&[293.0 / 24.0], &[101.0 / 24.0], &[749.0 / 48.0]],
            ),
            (
                "VPT",
                [
                    &[36919.0 / 12012.0],
                    &[20903.0 / 12012.0],
                    &[44069.0 / 12012.0],
                ],
            ),
        ];
        for (name, expected) in cases {
            let oscillator = matches!(name, "SMI" | "Stochastic" | "StochRSI");
            let zero_guide = matches!(name, "CMF" | "Chaikin Oscillator" | "Force Index");
            let bar = |i, p| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    p + if i % 2 == 0 { 1.0 } else { -0.5 },
                    if oscillator { p + 2.0 } else { 20.0 },
                    if oscillator { p - 1.0 } else { 0.0 },
                    p,
                    if oscillator { 1.0 } else { (i + 1) as f64 },
                )
            };
            let mut bars: Vec<_> = [10.0, 12.0, 11.0, 14.0, 13.0, 15.0, 12.0, 16.0]
                .into_iter()
                .enumerate()
                .map(|(i, p)| bar(i as i64, p))
                .collect();
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min1);
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let before = chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .snapshot_settings();
            let defaults = chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .settings();
            assert_eq!(
                defaults.levels.len(),
                if oscillator {
                    3
                } else {
                    usize::from(zero_guide)
                },
                "{name}"
            );
            assert_eq!(defaults.fill_between_levels, oscillator);
            if oscillator {
                assert_eq!(defaults.precision, Some(2));
            }
            if !oscillator {
                assert_eq!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .value_format(),
                    if name == "CMF" {
                        crate::scales::StudyFormat::Fixed(2)
                    } else {
                        crate::scales::StudyFormat::Volume
                    },
                    "{name} units"
                );
            }
            if zero_guide {
                let guide = defaults.levels[0];
                assert_eq!(guide.value, None);
                assert_eq!(guide.color, crate::studies::palette::GRAY);
                assert_eq!(guide.pattern, LineStyle::Dashed);
                assert_eq!(guide.width, 1.0);
                assert!(guide.visible);
            }
            assert!(defaults.price_line_plots.is_empty());
            let mut edited = defaults.clone();
            if oscillator {
                edited.levels[0].value = Some(85.0);
                edited.levels[0].pattern = LineStyle::Solid;
                edited.levels[0].width = 3.0;
                edited.levels[0].color = egui::Color32::RED;
                edited.levels[1].value = Some(15.0);
                edited.levels[1].pattern = LineStyle::Dotted;
                edited.levels[1].width = 2.0;
                edited.levels[1].visible = false;
                edited.levels[2].value = Some(120.0);
                edited.level_fill_color = egui::Color32::from_rgba_unmultiplied(20, 120, 80, 60);
            } else if zero_guide {
                edited.levels[0].value = Some(0.25);
                edited.levels[0].pattern = LineStyle::Dotted;
                edited.levels[0].width = 3.0;
                edited.levels[0].color = egui::Color32::RED;
                edited.levels[0].visible = false;
            }
            edited.plots[0].plot_type = PlotType::StepLine;
            if name == "SMI" {
                let mut json = serde_json::to_value(&edited).unwrap();
                assert_eq!(json["gradients"].as_array().map(Vec::len), Some(2));
                assert_eq!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .inputs()
                        .iter()
                        .filter(|i| matches!(i.value, InputValue::Length(_)))
                        .count(),
                    3
                );
                json["gradients"][0]["colors"] =
                    serde_json::json!([[20, 40, 80, 100], [10, 20, 30, 50]]);
                json["gradients"][1]["colors"] =
                    serde_json::json!([[80, 20, 40, 120], [0, 0, 0, 0]]);
                json["gradients"][1]["visible"] = false.into();
                edited = serde_json::from_value(json).unwrap();
            }
            let value_line = usize::from(oscillator);
            edited.price_line_plots = vec![value_line];
            if !oscillator {
                edited.untagged_plots = vec![0];
                edited.plots[0].width = 2.0;
                edited.plots[0].color = egui::Color32::BLUE;
                edited.precision = Some(3);
            }
            let mut dialog = IndicatorSettingsDialog::default();
            for (action, theme, size) in [
                ("Cancel", Theme::light(), egui::vec2(320.0, 450.0)),
                ("Cancel", Theme::dark(), egui::vec2(320.0, 450.0)),
                ("Ok", Theme::dark(), egui::vec2(1440.0, 900.0)),
            ] {
                assert!(dialog.open_for_chart(&chart, id));
                dialog.tab = Tab::Style;
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    if matches!(input.value, InputValue::Length(_)) {
                        input.value = InputValue::Length(
                            if matches!(
                                input.id.as_str(),
                                "k_period" | "stoch_period" | "period" | "slow_length"
                            ) {
                                3
                            } else {
                                2
                            },
                        );
                    }
                }
                let mut applied = None;
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .with_size(size)
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                drop(harness);
                let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
                assert_eq!(study.settings(), edited);
                if oscillator {
                    assert_eq!(study.level_fill_indices(), Some([0, 1]));
                    assert!(!study.plot_price_line(0));
                } else {
                    assert!(!study.plot_tagged(0));
                }
                assert!(study.plot_price_line(value_line));
                if zero_guide {
                    assert_eq!(study.level_stroke(0, 0.25), (LineStyle::Dotted, 3.0));
                    assert_eq!(study.pane().levels[0].0, 0.25);
                    assert_eq!(study.pane().levels[0].1, egui::Color32::TRANSPARENT);
                }
                for (line, value) in expected[0].iter().enumerate() {
                    assert!(
                        (study.values().value(line, 7).unwrap() - value).abs() < 1e-9,
                        "{name} line {line}"
                    );
                }
                assert!(!chart.undo(), "preview must not enter history");
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .with_size(size)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                let guide_captions: &[&str] = if !oscillator {
                    if zero_guide {
                        &[
                            "Zero",
                            "Level value",
                            "Level colour",
                            "Line pattern",
                            "Line width",
                        ]
                    } else {
                        &[]
                    }
                } else {
                    &[
                        if name == "SMI" {
                            "Upper guide"
                        } else {
                            "Overbought"
                        },
                        if name == "SMI" {
                            "Lower guide"
                        } else {
                            "Oversold"
                        },
                        "Middle guide",
                        "Fill colour",
                    ]
                };
                for caption in guide_captions
                    .iter()
                    .copied()
                    .chain(["Latest value line"])
                    .chain(
                        (name == "SMI")
                            .then_some([
                                "Upper shading",
                                "Lower shading",
                                "First colour",
                                "Second colour",
                            ])
                            .into_iter()
                            .flatten(),
                    )
                {
                    assert!(
                        harness.query_all_by_label(caption).next().is_some(),
                        "{name}: {caption}"
                    );
                }
                assert!(
                    egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                        .contains_rect(harness.get_by_label(action).rect())
                );
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .snapshot_settings()
                        == before
                );
                if action == "Cancel" {
                    assert!(applied.is_none());
                } else {
                    let edit = applied.unwrap();
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap()
                    });
                }
            }
            assert!(chart.undo());
            assert!(
                chart
                    .indicators()
                    .find(|(i, _)| *i == id)
                    .unwrap()
                    .1
                    .snapshot_settings()
                    == before
            );
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            study.calculate(&bars);
            bars[7] = bar(7, 14.0);
            study.update(&bars, 7);
            for (line, value) in expected[1].iter().enumerate() {
                assert!((study.values().value(line, 7).unwrap() - value).abs() < 1e-9);
            }
            bars.push(bar(8, 17.0));
            study.update(&bars, 8);
            for (line, value) in expected[2].iter().enumerate() {
                assert!((study.values().value(line, 8).unwrap() - value).abs() < 1e-9);
            }
            let saved = serde_json::to_string(&StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..expected[2].len() {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            if matches!(name, "CMF" | "Force Index") {
                // Saved before the zero guide, with no levels: it stays hidden until shown.
                let mut older = serde_json::to_value(StudyTemplate::from_study(study)).unwrap();
                older["settings"]["levels"] = serde_json::json!([]);
                let older = serde_json::from_value::<StudyTemplate>(older)
                    .unwrap()
                    .create()
                    .unwrap();
                let mut hidden = defaults.levels.clone();
                hidden[0].visible = false;
                assert_eq!(older.settings().levels, hidden, "{name}");
                assert_eq!(older.pane().levels[0].1, egui::Color32::TRANSPARENT);
                assert_eq!(older.settings().plots, edited.plots);
            }
            if name == "StochRSI" {
                loaded
                    .set_input(
                        "source",
                        InputValue::Source(StudySource::Price(PriceSource::Open)),
                    )
                    .unwrap();
                loaded
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                loaded.calculate(&bars);
                // Alternating open/close changes give this independent Wilder/SMA result.
                assert!((loaded.plot_value(0, 10).unwrap() - 66.0).abs() < 1e-9);
            }
            if matches!(name, "Force Index" | "VPT") {
                loaded
                    .set_input(
                        "source",
                        InputValue::Source(StudySource::Price(PriceSource::Open)),
                    )
                    .unwrap();
                loaded
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                loaded.calculate(&bars);
                let want = if name == "Force Index" {
                    487.0 / 24.0
                } else {
                    66778696.0 / 18027009.0
                };
                assert!((loaded.plot_value(0, 10).unwrap() - want).abs() < 1e-9);
            }
            let mut hidden = loaded.settings();
            hidden.fill_between_levels = false;
            loaded.apply_settings(&[], hidden).unwrap();
            assert!(!loaded.pane().fill_between_levels);
            assert_eq!(loaded.level_fill_color(), edited.level_fill_color);
        }
    }

    /// CRSI declares its guides so the shared editor can stage, cancel, save and undo them.
    #[test]
    fn crsi_bands_and_calculation_survive_edits_and_restore() {
        use crate::studies::{IndicatorFactory, StudyTemplate, palette};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study =
            ConfiguredStudy::new(IndicatorFactory::new().create("Connors RSI").unwrap());
        let defaults = study.settings();
        assert_eq!(
            study.pane().levels,
            [
                (70.0, palette::MUTED, "Upper guide"),
                (50.0, palette::MUTED.gamma_multiply_u8(128), "Middle guide"),
                (30.0, palette::MUTED, "Lower guide"),
            ]
        );
        assert!(defaults.fill_between_levels);
        assert_eq!(
            defaults.level_fill_color,
            palette::LIGHT_BLUE.gamma_multiply_u8(26)
        );
        assert!(defaults.price_line_plots.is_empty());
        assert_eq!(
            (defaults.plots[0].width, defaults.plots[0].plot_type),
            (1.0, PlotType::Line)
        );
        for level in &defaults.levels {
            assert_eq!(
                (level.width, level.pattern, level.visible),
                (1.0, LineStyle::Dashed, true)
            );
        }
        let before = study.snapshot_settings();
        let mut edited = defaults.clone();
        for (level, (value, color, pattern, width, visible)) in edited.levels.iter_mut().zip([
            (80.0, egui::Color32::RED, LineStyle::Solid, 3.0, false),
            (45.0, egui::Color32::GRAY, LineStyle::Dashed, 1.5, true),
            (20.0, egui::Color32::GREEN, LineStyle::Dotted, 2.0, true),
        ]) {
            level.value = Some(value);
            level.color = color;
            level.pattern = pattern;
            level.width = width;
            level.visible = visible;
        }
        edited.level_fill_color = egui::Color32::from_rgba_unmultiplied(80, 120, 160, 64);
        edited.price_line_plots = vec![0];
        edited.precision = Some(4);
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.tab = Tab::Style;
        dialog.edit.as_mut().unwrap().settings = edited.clone();
        let mut applied = None;
        for (action, theme, size) in [
            ("Cancel", Theme::dark(), egui::vec2(360.0, 640.0)),
            ("Cancel", Theme::light(), egui::vec2(360.0, 640.0)),
            ("Ok", Theme::light(), egui::vec2(1440.0, 900.0)),
        ] {
            let setup_theme = theme.clone();
            let mut harness = Harness::builder()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &setup_theme);
                })
                .with_size(size)
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &theme) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            for caption in [
                "Upper guide",
                "Lower guide",
                "Middle guide",
                "Fill between levels",
                "Latest value line",
                "Fill colour",
            ] {
                assert!(
                    harness.query_all_by_label(caption).next().is_some(),
                    "{caption}"
                );
            }
            assert!(
                egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                    .contains_rect(harness.get_by_label(action).rect())
            );
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            assert!(!dialog.is_open());
            assert!(study.snapshot_settings() == before);
            if action == "Cancel" {
                assert!(applied.is_none());
                dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
                dialog.tab = Tab::Style;
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    if matches!(
                        input.id.as_str(),
                        "rsi_period" | "streak_period" | "rank_period"
                    ) {
                        input.value = InputValue::Length(2);
                    }
                }
            }
        }
        let applied = applied.unwrap();
        study
            .apply_settings(&applied.inputs, applied.settings)
            .unwrap();
        assert_eq!(study.settings(), edited);
        assert_eq!(study.pane().levels[0].1, egui::Color32::TRANSPARENT);
        assert_eq!(study.level_style(20.0), LineStyle::Dotted);
        assert_eq!(study.level_width(20.0), 2.0);
        assert!(study.plot_price_line(0));
        let mut bars: Vec<_> = [100.0, 101.0, 102.0, 101.0, 100.0, 100.0]
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                crate::model::Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    p,
                    p,
                    p,
                    p,
                    1.0,
                )
            })
            .collect();
        study.calculate(&bars);
        // Wilder RSI(2) price 25, streak 450/7, and return rank 100 give 1325/21.
        assert!((study.values().value(0, 5).unwrap() - 1325.0 / 21.0).abs() < 1e-9);
        bars[5].close = 101.0;
        study.update(&bars, 5);
        assert!((study.values().value(0, 5).unwrap() - 4225.0 / 54.0).abs() < 1e-9);
        bars.push(crate::model::Bar::new(
            chrono::DateTime::from_timestamp(360, 0).unwrap(),
            102.0,
            102.0,
            102.0,
            102.0,
            1.0,
        ));
        study.update(&bars, 6);
        assert!((study.values().value(0, 6).unwrap() - 3675.0 / 52.0).abs() < 1e-9);
        let saved = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
        let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
            .unwrap()
            .create()
            .unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), edited);
        for bar in 2..bars.len() {
            assert_eq!(study.values().value(0, bar), loaded.values().value(0, bar));
        }
        let after = study.snapshot_settings();
        study
            .set_input(
                "source",
                InputValue::Source(crate::studies::StudySource::Price(
                    crate::model::PriceSource::Open,
                )),
            )
            .unwrap();
        study
            .set_input("plot_offset", InputValue::Integer(2))
            .unwrap();
        study.calculate(&bars);
        assert!((study.plot_value(0, 7).unwrap() - 1325.0 / 21.0).abs() < 1e-9);
        study.restore_settings(&after).unwrap();
        let mut hidden = edited.clone();
        hidden.fill_between_levels = false;
        study.apply_settings(&[], hidden).unwrap();
        assert!(!study.pane().fill_between_levels);
        assert_eq!(study.level_fill_color(), edited.level_fill_color);
        study.restore_settings(&before).unwrap();
        assert_eq!(study.settings(), defaults);
        study.restore_settings(&after).unwrap();
        assert_eq!(study.settings(), edited);
        // A saved study without level fields restores without the guides and band it did not
        // draw; shown, they are the declared ones.
        let mut older = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        for key in ["levels", "fill_between_levels", "level_fill_color"] {
            older["settings"].as_object_mut().unwrap().remove(key);
        }
        let older = serde_json::from_value::<StudyTemplate>(older)
            .unwrap()
            .create()
            .unwrap();
        let pane = older.pane();
        assert!(
            pane.levels
                .iter()
                .all(|level| level.1 == egui::Color32::TRANSPARENT)
        );
        assert!(!pane.fill_between_levels);
        let mut shown = older.settings();
        for level in &mut shown.levels {
            level.visible = true;
        }
        shown.fill_between_levels = true;
        assert_eq!(
            (shown.levels, shown.level_fill_color),
            (defaults.levels, defaults.level_fill_color)
        );
    }

    #[test]
    fn ao_presentation_saves_cancels_and_restores_across_gaps() {
        use crate::studies::{AwesomeOscillator, StudyTemplate};
        let bars: Vec<_> = [1.0, 2.0, 4.0, f64::NAN, 3.0, 1.0, 4.0, 2.0]
            .into_iter()
            .map(|p| {
                crate::model::Bar::new("2026-01-01T00:00:00Z".parse().unwrap(), p, p, p, p, 1.0)
            })
            .collect();
        let mut study = ConfiguredStudy::new(Box::new(AwesomeOscillator::new(2, 3)));
        study.calculate(&bars);
        let before = study.snapshot_settings();
        let mut edited = serde_json::to_value(study.settings()).unwrap();
        edited["price_line_plots"] = serde_json::json!([0, 99, 0]);
        edited["untagged_plots"] = serde_json::json!([0]);
        edited["plot_variants"] = serde_json::json!([[{
            "name": "Decreasing bars", "color": [191, 71, 17, 255], "width": 5.0
        }]]);
        edited["background"] = serde_json::json!([20, 40, 60, 16]);
        edited["background_visible"] = false.into();
        edited["plots"][0]["color"] = serde_json::json!([17, 71, 191, 255]);
        edited["plots"][0]["width"] = 2.0.into();
        edited["plots"][0]["visible"] = false.into();
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.tab = Tab::Style;
        dialog.edit.as_mut().unwrap().settings = serde_json::from_value(edited.clone()).unwrap();
        let ctx = egui::Context::default();
        let mut cancel_at = None;
        for pressed in [None, None, Some(true), Some(false)] {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    events: pressed.map_or_else(Vec::new, |pressed| {
                        let pos = cancel_at.expect("Cancel button is visible");
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    }),
                    ..Default::default()
                },
                |ui| {
                    assert!(dialog.show(ui.ctx(), &Theme::dark()).is_none());
                },
            );
            cancel_at = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Cancel" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
        }
        assert!(!dialog.is_open());
        assert!(study.snapshot_settings() == before);
        study
            .apply_settings(&[], serde_json::from_value(edited).unwrap())
            .unwrap();
        study.calculate(&bars);
        let applied = study.snapshot_settings();
        let saved = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        assert_eq!(
            saved["settings"]["price_line_plots"],
            serde_json::json!([0])
        );
        assert_eq!(saved["settings"]["plot_variants"][0][0]["width"], 5.0);
        assert_eq!(saved["settings"]["background_visible"], false);
        let template: StudyTemplate = serde_json::from_value(saved).unwrap();
        let mut loaded = template.create().unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), study.settings());
        assert!(loaded.values().value(0, 3).is_none());
        assert!(loaded.values().value(0, 5).is_none());
        // At bar 7: (4 + 2)/2 - (1 + 4 + 2)/3 = 2/3, recovering after the gap.
        assert!((loaded.values().value(0, 7).unwrap() - 2.0 / 3.0).abs() < 1e-12);
        study.restore_settings(&before).unwrap();
        study.calculate(&bars);
        assert!(study.snapshot_settings() == before);
        study.restore_settings(&applied).unwrap();
        study.calculate(&bars);
        assert_eq!(study.settings(), loaded.settings());
        // Saved presentation predating these controls keeps the old widths and no new tint or line.
        let mut older = serde_json::to_value(template).unwrap();
        for key in [
            "price_line_plots",
            "plot_variants",
            "background",
            "background_visible",
            "fills",
        ] {
            older["settings"].as_object_mut().unwrap().remove(key);
        }
        let older: StudyTemplate = serde_json::from_value(older).unwrap();
        let older = older.create().unwrap();
        let older = serde_json::to_value(older.settings()).unwrap();
        assert_eq!(older["price_line_plots"], serde_json::json!([]));
        assert!(older["background"].is_null());
        assert_eq!(older["plots"][0]["width"], 2.0);
    }

    #[test]
    fn dialog_follows_the_window_when_it_shrinks() {
        for theme in [Theme::light(), Theme::dark()] {
            for (name, tab) in [
                ("MA Ribbon", None),
                ("MA Ribbon", Some(Tab::Inputs)),
                ("MA Ribbon", Some(Tab::Style)),
                ("MA Ribbon", Some(Tab::Visibility)),
                ("Vol Profile FR", Some(Tab::Inputs)),
            ] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                let study = crate::studies::IndicatorFactory::new()
                    .create(name)
                    .unwrap();
                let mut dialog = IndicatorSettingsDialog::default();
                dialog.open(SeriesId(2), study.as_ref(), Some(Timeframe::Min1));
                let mut browser = super::super::IndicatorDialog::new();
                browser.open();
                if let Some(tab) = tab {
                    dialog.tab = tab;
                }
                for size in [
                    egui::vec2(1440.0, 900.0),
                    egui::vec2(320.0, 360.0),
                    egui::vec2(600.0, 300.0),
                ] {
                    let size = if tab.is_none() {
                        egui::vec2(size.x.max(600.0), size.y.max(500.0))
                    } else {
                        size
                    };
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    for _ in 0..4 {
                        ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ui| {
                                if tab.is_some() {
                                    dialog.show(ui.ctx(), &theme);
                                } else {
                                    browser.show(ui.ctx(), &theme);
                                }
                            },
                        )
                        .drop_without_applying_deltas();
                    }
                    let shown = ctx
                        .memory(|m| {
                            m.area_rect(egui::Id::unique(if tab.is_some() {
                                "indicator_settings"
                            } else {
                                "indicator_dialog"
                            }))
                        })
                        .unwrap();
                    assert!(
                        screen.contains_rect(shown),
                        "{name} tab {}: {shown:?} outside {screen:?}",
                        tab.map(|tab| tab as u8).unwrap_or(3)
                    );
                }
            }
        }
    }

    /// Previewed smoothing keeps hidden inputs and follows the plots its type adds or removes.
    #[test]
    fn smoothing_preview_keeps_inputs_and_updates_plot_styles() {
        use crate::studies::RSI;
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study = RSI::default();
        study
            .set_input("smoothing_deviation", InputValue::Number(3.0))
            .unwrap();
        let mut dialog = IndicatorSettingsDialog::default();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(study));
        let before = chart
            .indicators()
            .find(|(i, _)| *i == id)
            .unwrap()
            .1
            .snapshot_settings();
        assert!(dialog.open_for_chart(&chart, id));
        let at = |id| {
            dialog
                .inputs
                .iter()
                .position(|input| input.id == id)
                .unwrap()
        };
        let (smoothing, deviation) = (at("smoothing"), at("smoothing_deviation"));
        for (choice, length_shown, deviation_shown, plots) in [
            (0, false, false, 1),
            (1, true, false, 2),
            (2, true, true, 4),
            (6, true, false, 2),
            (2, true, true, 4),
        ] {
            dialog.inputs[smoothing].value = InputValue::Choice(choice);
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::Vec2::new(1440.0, 900.0))
                .build_ui(|ui| {
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
                });
            harness.run();
            for (label, shown) in [
                ("Smoothing length", length_shown),
                ("Band deviation", deviation_shown),
            ] {
                let found = harness.query_all_by_label(label).next().is_some();
                assert_eq!(found, shown, "{label} under choice {choice}");
            }
            drop(harness);
            assert_eq!(dialog.inputs[deviation].value, InputValue::Number(3.0));
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            assert_eq!(study.line_count(), plots);
            assert_eq!(dialog.edit.as_ref().unwrap().settings, study.settings());
            assert_eq!(dialog.line_names.len(), plots);
        }
        let mut applied = None;
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui(|ui| {
                if let Some(edit) =
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                {
                    applied = Some(edit);
                }
            });
        harness.run();
        harness.get_by_label("Ok").click();
        harness.run();
        drop(harness);
        let study = chart.indicator_mut(id).unwrap();
        assert!(study.snapshot_settings() == before);
        let edit = applied.unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();
        assert_eq!(study.line_count(), 4);

        let id = chart.add_indicator(Box::new(crate::studies::AdxBreakout::default()));
        assert!(dialog.open_for_chart(&chart, id));
        dialog
            .inputs
            .iter_mut()
            .find(|input| input.id == "threshold")
            .unwrap()
            .value = InputValue::Length(25);
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
        })
        .drop_without_applying_deltas();
        assert_eq!(dialog.levels[0].0, 25.0);
    }

    /// A study that finds its plots after the dialog opened would reject every edit staged for
    /// the plot count it had none for; the preview adopts the study's own styles instead.
    #[test]
    fn a_preview_adopts_plots_the_study_found_after_the_dialog_opened() {
        let mut dialog = IndicatorSettingsDialog::default();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(SMA::new(20)));
        assert!(dialog.open_for_chart(&chart, id));
        // As if the study had not run yet when the dialog read its settings.
        dialog.edit.as_mut().unwrap().settings.plots.clear();
        dialog.line_names.clear();
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
        })
        .drop_without_applying_deltas();
        let edit = dialog.edit.as_ref().unwrap();
        assert_eq!(edit.settings.plots.len(), 1);
        assert_eq!(dialog.line_names, ["SMA(20)"]);
        chart
            .indicator_mut(id)
            .unwrap()
            .apply_settings(&edit.inputs, edit.settings.clone())
            .expect("the adopted plot styles apply");
    }

    #[test]
    fn escape_discards_staged_inputs_and_presentation() {
        let study = ConfiguredStudy::new(Box::new(SMA::new(20)));
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.inputs[0].value = InputValue::Length(2);
        dialog.edit.as_mut().unwrap().settings.plots[0].visible = false;
        let ctx = egui::Context::default();
        for escape in [false, true] {
            let events = if escape {
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]
            } else {
                Vec::new()
            };
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(dialog.show(ui.ctx(), &Theme::dark()).is_none());
                },
            )
            .drop_without_applying_deltas();
        }
        assert!(!dialog.is_open());
        assert_eq!(study.inputs()[0].value, InputValue::Length(20));
        assert!(study.plot_style(0).visible);

        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(SMA::new(20)));
        chart.set_timeframe(Timeframe::Min1);
        let study = chart.indicator_mut(id).unwrap();
        let mut settings = study.settings();
        settings.hidden_intervals = vec![Timeframe::Hour1];
        study.apply_settings(&[], settings).unwrap();
        assert!(dialog.open_for_chart(&chart, id));
        dialog.edit.as_mut().unwrap().settings.plots[0].visible = false;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(
                dialog
                    .show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    .is_none()
            );
        })
        .drop_without_applying_deltas();
        assert!(
            !chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .plot_style(0)
                .visible
        );
        chart.set_timeframe(Timeframe::Hour1);
        assert!(chart.set_indicator_user_edit_enabled(id, false));
        assert!(
            dialog
                .show_preview_for_chart(&ctx, &Theme::dark(), &mut chart)
                .is_none()
        );
        assert!(!dialog.is_open());
        let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
        assert!(study.plot_style(0).visible);
        assert!(!study.user_edit_enabled());
        assert!(
            !study.is_visible(),
            "restore keeps the chart's current interval"
        );
        assert!(!dialog.open_for_chart(&chart, id));
        assert!(chart.set_indicator_user_edit_enabled(id, true));
        assert!(dialog.open_for_chart(&chart, id));
    }

    /// Inputs carrying `group`, `inline` and `tooltip` draw as the script asks: one heading per
    /// group, one row per inline group, and the tooltip mark on the row it describes.
    #[test]
    fn inputs_group_inline_and_tooltip_draw_as_the_script_asks() {
        use egui_kittest::{Harness, kittest::Queryable};

        let study = ConfiguredStudy::new(Box::new(SMA::new(20)));
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.inputs = vec![
            StudyInput::new(
                "fast",
                "Fast",
                InputValue::Length(3),
                InputKind::Length(1, 1000),
            )
            .with_group("EMA")
            .with_inline("1"),
            StudyInput::new("show", "Show", InputValue::Toggle(true), InputKind::Toggle)
                .with_group("EMA")
                .with_inline("1"),
            StudyInput::new(
                "alert",
                "Enable alerts",
                InputValue::Toggle(false),
                InputKind::Toggle,
            )
            .with_group("Alerts")
            .with_tooltip("Warn me"),
        ];
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::Vec2::new(1440.0, 900.0))
            .build_ui(|ui| {
                dialog.show(ui.ctx(), &Theme::dark());
            });
        harness.run();
        for heading in ["EMA", "ALERTS"] {
            assert_eq!(harness.query_all_by_label(heading).count(), 1, "{heading}");
        }
        let fast = harness.get_by_label("Fast").rect();
        let show = harness.get_by_label("Show").rect();
        assert!(
            (fast.center().y - show.center().y).abs() < 1.0,
            "{fast:?} {show:?}"
        );
        let heading = harness.get_by_label("ALERTS").rect();
        assert!(heading.top() >= fast.bottom(), "{heading:?} {fast:?}");
        let alerts = harness.get_by_label("Enable alerts").rect();
        let mark = harness.get_by_label("Info").rect();
        assert!(
            (mark.center().y - alerts.center().y).abs() < 1.0,
            "{mark:?} {alerts:?}"
        );
        assert!(mark.left() > alerts.right(), "{mark:?} {alerts:?}");
    }
    /// "Save template" keeps the staged inputs and styles, and the saved template restages them
    /// over the edits made since.
    #[test]
    fn save_template_restages_the_staged_edit() {
        use crate::model::{Bar, BarData};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = (0..4)
            .map(|i| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    10.0,
                    12.0,
                    9.0,
                    11.0,
                    1.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_timeframe(Timeframe::Min1);
        let id = chart.add_indicator(Box::new(SMA::new(7)));
        let colour = egui::Color32::from_rgb(200, 30, 40);
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        let period = dialog
            .inputs
            .iter()
            .position(|input| input.id == "period")
            .unwrap();
        dialog.inputs[period].value = InputValue::Length(5);
        dialog.edit.as_mut().unwrap().settings.plots[0].color = colour;
        dialog.template_menu.save_name = Some("Mine".into());
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::Vec2::new(1000.0, 800.0))
            .build_ui_state(
                |ui, dialog: &mut IndicatorSettingsDialog| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                },
                dialog,
            );
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        let saved = harness
            .state()
            .templates
            .entries()
            .values()
            .next()
            .cloned()
            .expect("the name form saves the template");
        assert_eq!(
            saved
                .inputs
                .iter()
                .find(|(id, _)| id == "period")
                .map(|(_, value)| value.clone()),
            Some(InputValue::Length(5))
        );
        assert_eq!(saved.settings.plots[0].color, colour);
        harness.state_mut().inputs[period].value = InputValue::Length(9);
        // The button shows the saved template's name; its row sits in the menu above.
        harness.get_by_label("Mine").click();
        harness.run();
        harness
            .get_by_role_and_label(egui::Role::MenuItem, "Mine")
            .click();
        harness.run();
        assert_eq!(harness.state().inputs[period].value, InputValue::Length(5));
        assert_eq!(
            harness.state().edit.as_ref().unwrap().settings.plots[0].color,
            colour
        );
    }

    /// "Save template as" lists only the current study's templates, not every study's.
    #[test]
    fn save_template_as_lists_only_this_studys_templates() {
        use crate::model::{Bar, BarData};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = (0..4)
            .map(|i| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    10.0,
                    12.0,
                    9.0,
                    11.0,
                    1.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_timeframe(Timeframe::Min1);
        let id = chart.add_indicator(Box::new(SMA::new(7)));
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        let current = dialog.template.clone().expect("the study template");
        let prefix = format!("{}\u{1f}", dialog.title);
        dialog
            .templates
            .save(&format!("{prefix}Mine"), current)
            .unwrap();
        let mut foreign = dialog.template.clone().expect("the study template");
        foreign.name = "Other Study".into();
        dialog
            .templates
            .save(&format!("{prefix}Other"), foreign)
            .unwrap();
        dialog.template_menu.save_name = Some(String::new());
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::Vec2::new(1000.0, 800.0))
            .build_ui_state(
                |ui, dialog: &mut IndicatorSettingsDialog| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                },
                dialog,
            );
        harness.run();
        harness.get_by_label("Saved templates").click();
        harness.run();
        harness.run();
        assert!(
            harness.query_by_label("Mine").is_some(),
            "the study's own template is missing"
        );
        assert!(
            harness.query_by_label("Other").is_none(),
            "another study's template is listed"
        );
    }

    /// Two studies may both save a template called "Mine" without replacing each other.
    #[test]
    fn the_same_template_name_is_kept_apart_for_each_study() {
        use crate::model::{Bar, BarData};
        use crate::studies::EMA;
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = (0..4)
            .map(|i| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    10.0,
                    12.0,
                    9.0,
                    11.0,
                    1.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_timeframe(Timeframe::Min1);
        let sma = chart.add_indicator(Box::new(SMA::new(7)));
        let ema = chart.add_indicator(Box::new(EMA::new(9)));
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, sma));
        dialog.template_menu.save_name = Some("Mine".into());
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::Vec2::new(1000.0, 800.0))
            .build_ui_state(
                |ui, dialog: &mut IndicatorSettingsDialog| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                },
                dialog,
            );
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert!(harness.state_mut().open_for_chart(&chart, ema));
        harness.state_mut().template_menu.save_name = Some("Mine".into());
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        let entries = harness.state().templates.entries();
        assert_eq!(
            entries.len(),
            2,
            "the same name overwrote the other study's template"
        );
        let names: Vec<_> = entries.values().map(|t| t.name.as_str()).collect();
        assert!(
            names.contains(&"SMA") && names.contains(&"EMA"),
            "{names:?}"
        );
    }
}
