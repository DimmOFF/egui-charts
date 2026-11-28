//! The "Version history" window: the snapshots the store keeps of one script, side by side.
//!
//! The right pane shows the version picked in the list, the left one the version saved before it,
//! as TradingView does. The rows come from [`crate::diff`], so an edited line reads as one changed
//! row with both of its sides on it.

use egui::{Align, Align2, Color32, Layout, Rect, Sense, TextStyle, pos2, vec2};
use egui_charts::icons::icons;
use egui_charts::ui_kit::buttons::{Button, ButtonSize, IconButton};

use super::syntax::{self, Palette};
use super::{Chrome, Level, PineScripts, pine_layout_job, unix_now};
use crate::diff::{self, Kind};
use crate::store::{ScriptId, ScriptStore, VersionMeta};

/// The width of the version list and of the line-number column, in points.
const LIST_WIDTH: f32 = 190.0;
const NUMBER_WIDTH: f32 = 34.0;
/// The gap between the two panes.
const GAP: f32 = 10.0;

/// The window while it is open.
pub(super) struct HistoryWindow {
    script: ScriptId,
    /// Oldest first, as the store keeps them.
    versions: Vec<VersionMeta>,
    /// The version the right pane shows.
    selected: usize,
    left: Vec<String>,
    right: Vec<String>,
    rows: Vec<diff::Row>,
}

impl HistoryWindow {
    fn new(script: ScriptId, versions: Vec<VersionMeta>) -> Self {
        Self {
            script,
            selected: versions.len().saturating_sub(1),
            versions,
            left: Vec::new(),
            right: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Reads the two sources the panes show, and the rows that align them.
    fn load(&mut self, store: &dyn ScriptStore) {
        self.left.clear();
        self.right.clear();
        self.rows.clear();
        let Some(current) = self.versions.get(self.selected) else {
            return;
        };
        let Ok(current) = store.load_version(self.script, current.n) else {
            return;
        };
        let previous = self
            .selected
            .checked_sub(1)
            .and_then(|at| store.load_version(self.script, self.versions[at].n).ok())
            .map_or(String::new(), |source| source.source);
        self.rows = diff::rows(&previous, &current.source);
        self.left = previous.lines().map(str::to_owned).collect();
        self.right = current.source.lines().map(str::to_owned).collect();
    }

    /// The version a header names, or `None` for the oldest one, which has nothing before it.
    fn before(&self) -> Option<usize> {
        self.selected.checked_sub(1)
    }
}

impl PineScripts {
    /// Opens the window on the selected script's history.
    pub(super) fn open_history(&mut self) {
        let Some((id, name)) = self.current().map(|script| (script.id, script.name.clone())) else {
            return;
        };
        match self.store.history(id) {
            Ok(versions) if !versions.is_empty() => {
                let mut window = HistoryWindow::new(id, versions);
                window.load(&*self.store);
                self.history = Some(window);
            }
            Ok(_) => self.log(
                Level::Info,
                format!("\"{name}\" has no saved versions yet"),
            ),
            Err(error) => self.log(
                Level::Error,
                format!("Could not read the history of `{name}`: {error}"),
            ),
        }
    }

    /// Draws the window. Returns whether the restore changed the script.
    pub(super) fn history_window(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut window) = self.history.take() else {
            return false;
        };
        let mut keep = !ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let mut pick = None;
        let mut restore = false;
        let chrome = Chrome::new(ctx.global_style().visuals.dark_mode);
        egui::Window::new("Version history")
            .title_bar(false)
            .collapsible(false)
            .resizable(true)
            .default_size([1000.0, 640.0])
            .min_size([560.0, 320.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::new()
                    .fill(chrome.code_bg)
                    .stroke(egui::Stroke::new(1.0, chrome.border))
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Version history");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if IconButton::new(&icons::CLOSE)
                            .size(ButtonSize::SM)
                            .tooltip("Close")
                            .show(ui)
                            .clicked()
                        {
                            keep = false;
                        }
                    });
                });
                ui.separator();
                let body = (ui.available_height() - 40.0).max(160.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(LIST_WIDTH, body),
                        Layout::top_down(Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("pine-history-versions")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(LIST_WIDTH - 10.0);
                                    for at in (0..window.versions.len()).rev() {
                                        let version = &window.versions[at];
                                        let label =
                                            format!("{} \u{00b7} {}", version.n, when(&version.created_at));
                                        if ui
                                            .selectable_label(at == window.selected, label)
                                            .clicked()
                                        {
                                            pick = Some(at);
                                        }
                                    }
                                });
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), body),
                        Layout::top_down(Align::Min),
                        |ui| {
                            headers(ui, &window, &chrome);
                            diff_area(ui, &window, &chrome);
                        },
                    );
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::new("Restore this version")
                            .primary()
                            .show(ui)
                            .clicked()
                        {
                            restore = true;
                        }
                        if Button::new("Cancel").show(ui).clicked() {
                            keep = false;
                        }
                    });
                });
            });
        if let Some(at) = pick {
            window.selected = at;
            window.load(&*self.store);
        }
        let mut changed = false;
        if restore {
            changed = self.restore(&window);
            keep = false;
        }
        if keep {
            self.history = Some(window);
        }
        changed
    }

    /// Writes the picked version as a new one, so nothing the store holds is erased.
    fn restore(&mut self, window: &HistoryWindow) -> bool {
        let Some((id, name)) = self.current().map(|script| (script.id, script.name.clone())) else {
            return false;
        };
        let version = window.versions[window.selected].n;
        // The draft is the only copy of the edits since the last save: it becomes a version of its
        // own, so restoring cannot lose it.
        if self.is_dirty()
            && let Err(error) = self.store.save(id, &self.draft, Some("unsaved edits before a restore"))
        {
            self.log(
                Level::Error,
                format!("Could not keep the unsaved edits of `{name}`: {error}"),
            );
            return false;
        }
        let source = match self.store.load_version(id, version) {
            Ok(source) => source.source,
            Err(error) => {
                self.log(Level::Error, format!("Could not read version {version}: {error}"));
                return false;
            }
        };
        let restored = match self.store.restore_version(id, version) {
            Ok(restored) => restored,
            Err(error) => {
                self.log(Level::Error, format!("Could not restore version {version}: {error}"));
                return false;
            }
        };
        if let Some(script) = self.editing.and_then(|at| self.scripts.get_mut(at)) {
            script.source = source.clone();
            script.version = restored;
            script.updated = unix_now();
        }
        self.draft = source.clone();
        self.drafts.remove(&id);
        self.find.current = 0;
        self.refresh_problems();
        self.changed_scripts.push((name.clone(), source));
        self.log(
            Level::Info,
            format!("Version {version} of \"{name}\" restored"),
        );
        true
    }
}

/// The two pane titles: the version before the picked one, and the picked one.
fn headers(ui: &mut egui::Ui, window: &HistoryWindow, _chrome: &Chrome) {
    let pane = ((ui.available_width() - GAP) / 2.0).max(60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for at in [window.before(), Some(window.selected)] {
            ui.allocate_ui_with_layout(
                vec2(pane, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let title = at.map_or_else(
                        || "\u{2014}".to_owned(),
                        |at| {
                            let version = &window.versions[at];
                            format!("{} \u{00b7} {}", version.n, when(&version.created_at))
                        },
                    );
                    ui.label(egui::RichText::new(title).strong());
                },
            );
        }
    });
    ui.separator();
}

/// The aligned rows, drawn as two clipped columns so a long line never widens the window.
fn diff_area(ui: &mut egui::Ui, window: &HistoryWindow, chrome: &Chrome) {
    let font = TextStyle::Monospace.resolve(ui.style());
    let row_height = ui.text_style_height(&TextStyle::Monospace);
    let palette = if ui.visuals().dark_mode {
        &syntax::DARK
    } else {
        &syntax::LIGHT
    };
    let pane = ((ui.available_width() - GAP) / 2.0).max(60.0);
    egui::ScrollArea::vertical()
        .id_salt("pine-history-diff")
        .auto_shrink([false, false])
        .show_rows(ui, row_height, window.rows.len(), |ui, range| {
            for at in range {
                let row = window.rows[at];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    cell(
                        ui,
                        pane,
                        row_height,
                        row.left,
                        &window.left,
                        row.kind,
                        true,
                        &font,
                        palette,
                        chrome,
                    );
                    cell(
                        ui,
                        pane,
                        row_height,
                        row.right,
                        &window.right,
                        row.kind,
                        false,
                        &font,
                        palette,
                        chrome,
                    );
                });
            }
        });
}

/// The colour of a line the newer source does not keep, as TradingView paints it.
const REMOVED: Color32 = Color32::from_rgb(0xf2, 0x36, 0x45);
/// The colour of a line the newer source adds.
const ADDED: Color32 = Color32::from_rgb(0x26, 0xa6, 0x9a);

/// One line of one pane: the tint of its kind, the line number and the clipped, coloured text.
#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    line: Option<usize>,
    lines: &[String],
    kind: Kind,
    left_side: bool,
    font: &egui::FontId,
    palette: &Palette,
    chrome: &Chrome,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let changed = match kind {
        Kind::Changed => Some(if left_side { REMOVED } else { ADDED }),
        Kind::Removed if left_side => Some(REMOVED),
        Kind::Added if !left_side => Some(ADDED),
        _ => None,
    };
    if let Some(color) = changed {
        ui.painter().rect_filled(
            rect,
            0.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 40),
        );
        // The bar on the outer edge, as TradingView marks the line.
        let bar = Rect::from_min_max(pos2(rect.right() - 3.0, rect.top()), rect.right_bottom());
        ui.painter().rect_filled(bar, 0.0, color);
    }
    let Some(line) = line else {
        return;
    };
    let text = lines.get(line).map_or("", String::as_str);
    let painter = ui.painter().with_clip_rect(rect);
    painter.text(
        pos2(rect.left() + NUMBER_WIDTH - 6.0, rect.top()),
        Align2::RIGHT_TOP,
        line + 1,
        font.clone(),
        chrome.gutter,
    );
    let job = pine_layout_job(ui, text, &syntax::tokenize(text), palette, &[]);
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(rect.left() + NUMBER_WIDTH + 2.0, rect.top()),
        galley,
        ui.visuals().text_color(),
    );
}

/// A stored timestamp as "Sep 15, 14:32", in the local time zone.
fn when(created_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%b %d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| created_at.to_owned())
}
