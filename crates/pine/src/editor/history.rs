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
/// The width of the diff's scrollbar, wide enough to carry the change marks.
const BAR_WIDTH: f32 = 12.0;
/// The gap between the content and the scrollbar; the marks start here.
const BAR_INNER: f32 = 2.0;
/// The width of one mark stripe; red and green sit side by side on the bar.
const MARK_WIDTH: f32 = 5.0;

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
    /// The runs of changed rows, for the scrollbar marks.
    marks: Vec<Mark>,
    /// The row to scroll to, from a click or a step; centred on the next frame.
    jump: Option<usize>,
    /// The mark the user jumped to last, so a step continues from it.
    cursor: Option<usize>,
    /// A step asked for by the toolbar or the arrow keys: `true` goes down.
    step: Option<bool>,
    /// Where the window was left; `None` until it is first shown, which centres it.
    pos: Option<egui::Pos2>,
    /// The window's last rect, so the arrow keys only work while the pointer is over it.
    rect: Option<egui::Rect>,
}

/// A run of changed rows, for the marks on the diff's scrollbar.
struct Mark {
    from: usize,
    to: usize,
    removed: bool,
    added: bool,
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
            marks: Vec::new(),
            jump: None,
            cursor: None,
            step: None,
            pos: None,
            rect: None,
        }
    }

    /// Reads the two sources the panes show, and the rows that align them.
    fn load(&mut self, store: &dyn ScriptStore) {
        self.left.clear();
        self.right.clear();
        self.rows.clear();
        self.marks.clear();
        self.jump = None;
        self.cursor = None;
        self.step = None;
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
        self.marks = marks(&self.rows);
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
        // The arrows step between the changes while the pointer is over the window and no text
        // field has the keyboard, so typing in the editor is never hijacked.
        let over = window.rect.is_some_and(|rect| {
            ctx.input(|input| input.pointer.hover_pos().is_some_and(|pos| rect.contains(pos)))
        });
        if over && !ctx.egui_wants_keyboard_input() {
            if ctx.input(|input| input.key_pressed(egui::Key::ArrowRight)) {
                window.step = Some(true);
            } else if ctx.input(|input| input.key_pressed(egui::Key::ArrowLeft)) {
                window.step = Some(false);
            }
        }
        let mut keep = !ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let mut pick = None;
        let mut restore = false;
        let mut drag = egui::Vec2::ZERO;
        let pos = window.pos;
        let chrome = Chrome::new(ctx.global_style().visuals.dark_mode);
        let mut builder = egui::Window::new("Version history")
            .title_bar(false)
            .collapsible(false)
            // Without a title bar egui would drag the window from anywhere; the heading is the
            // only handle, so a drag in the diff never moves it.
            .movable(false)
            .resizable(true)
            .default_size([1000.0, 640.0])
            .min_size([560.0, 320.0]);
        builder = match pos {
            Some(pos) => builder.current_pos(pos),
            // The first frame centres the window; the title then moves it.
            None => builder.anchor(Align2::CENTER_CENTER, [0.0, 0.0]),
        };
        let shown = builder
            .frame(
                egui::Frame::new()
                    .fill(chrome.code_bg)
                    .stroke(egui::Stroke::new(1.0, chrome.border))
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let title = ui.add(
                        egui::Label::new(egui::RichText::new("Version history").heading())
                            .sense(Sense::drag()),
                    );
                    if title.dragged() {
                        drag = title.drag_delta();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if IconButton::new(&icons::CLOSE)
                            .size(ButtonSize::SM)
                            .tooltip("Close")
                            .show(ui)
                            .clicked()
                        {
                            keep = false;
                        }
                        if IconButton::new(&icons::CHEVRON_RIGHT)
                            .size(ButtonSize::SM)
                            .tooltip("Next change (\u{2192})")
                            .show(ui)
                            .clicked()
                        {
                            window.step = Some(true);
                        }
                        if IconButton::new(&icons::CHEVRON_LEFT)
                            .size(ButtonSize::SM)
                            .tooltip("Previous change (\u{2190})")
                            .show(ui)
                            .clicked()
                        {
                            window.step = Some(false);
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
                            diff_area(ui, &mut window, &chrome);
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
        if let Some(shown) = shown {
            let rect = shown.response.rect;
            window.rect = Some(rect);
            // Following the rect keeps a resize from the left or top edge, where the window's own
            // minimum moves, in step with the drag on the heading.
            window.pos = Some(match pos {
                Some(pos) if drag != egui::Vec2::ZERO => pos + drag,
                _ => rect.min,
            });
        }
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
fn diff_area(ui: &mut egui::Ui, window: &mut HistoryWindow, chrome: &Chrome) {
    let font = TextStyle::Monospace.resolve(ui.style());
    let row_height = ui.text_style_height(&TextStyle::Monospace);
    let palette = if ui.visuals().dark_mode {
        &syntax::DARK
    } else {
        &syntax::LIGHT
    };
    let pane = ((ui.available_width() - GAP) / 2.0).max(60.0);
    // A solid bar wide enough for the marks, instead of the thin floating one the rest of the
    // app uses.
    let outer = ui.available_rect_before_wrap();
    let style = &mut ui.spacing_mut().scroll;
    style.floating = false;
    style.bar_width = BAR_WIDTH;
    style.bar_inner_margin = BAR_INNER;
    style.bar_outer_margin = 0.0;
    let scroll = egui::ScrollArea::vertical()
        .id_salt("pine-history-diff")
        .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .auto_shrink([false, false]);
    let output = scroll.show_rows(ui, row_height, window.rows.len(), |ui, range| {
        if let Some(forward) = window.step.take() {
            if let Some(at) = nav(&window.marks, window.cursor, range.clone(), forward) {
                window.cursor = Some(at);
                window.jump = Some(window.marks[at].from);
            }
        }
        if let Some(row) = window.jump.take() {
            // The animated form of `scroll_to_rect`: the default speed reads as a wait on a long
            // script, so a jump slides about four times faster.
            let pitch = row_height + ui.spacing().item_spacing.y;
            let top = ui.max_rect().top() - range.start as f32 * pitch;
            let rect = Rect::from_min_max(
                pos2(ui.max_rect().left(), top + row as f32 * pitch),
                pos2(ui.max_rect().right(), top + (row + 1) as f32 * pitch),
            );
            ui.scroll_to_rect_animation(
                rect,
                Some(Align::Center),
                egui::style::ScrollAnimation::new(4000.0, egui::Rangef::new(0.05, 0.15)),
            );
        }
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
    // The bar starts where the content ends, so the marks never cover a line of code.
    let bar = Rect::from_min_max(
        pos2(output.inner_rect.right(), output.inner_rect.top()),
        pos2(outer.right(), output.inner_rect.bottom()),
    );
    if let Some(at) = paint_marks(ui, bar, &window.marks, window.rows.len()) {
        window.cursor = Some(at);
        window.jump = Some(window.marks[at].from);
    }
}

/// The mark a step lands on: from the one last jumped to while it is on screen, otherwise from
/// the visible rows. Clamps at the first and the last change instead of wrapping.
fn nav(
    marks: &[Mark],
    cursor: Option<usize>,
    range: std::ops::Range<usize>,
    forward: bool,
) -> Option<usize> {
    let last = marks.len().checked_sub(1)?;
    if let Some(at) = cursor.filter(|&at| marks[at].from < range.end && marks[at].to > range.start) {
        return Some(if forward {
            (at + 1).min(last)
        } else {
            at.saturating_sub(1)
        });
    }
    Some(if forward {
        marks
            .iter()
            .position(|mark| mark.from >= range.end)
            .unwrap_or(last)
    } else {
        marks
            .iter()
            .rposition(|mark| mark.to <= range.start)
            .unwrap_or(0)
    })
}

/// The runs of changed rows, adjacent rows merged.
fn marks(rows: &[diff::Row]) -> Vec<Mark> {
    let mut runs: Vec<(usize, usize, bool, bool)> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let removed = matches!(row.kind, Kind::Changed | Kind::Removed);
        let added = matches!(row.kind, Kind::Changed | Kind::Added);
        if !removed && !added {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.1 == at => {
                run.1 = at + 1;
                run.2 |= removed;
                run.3 |= added;
            }
            _ => runs.push((at, at + 1, removed, added)),
        }
    }
    runs.into_iter()
        .map(|(from, to, removed, added)| Mark {
            from,
            to,
            removed,
            added,
        })
        .collect()
}

/// Red for what the older source had, green for what the newer one adds, as on the rows.
///
/// Returns the mark a click landed on, so the diff can scroll to it.
fn paint_marks(ui: &egui::Ui, bar: Rect, marks: &[Mark], rows: usize) -> Option<usize> {
    let painter = ui.painter();
    let pointer = ui.input(|input| input.pointer.interact_pos());
    let clicked = ui.input(|input| input.pointer.primary_clicked());
    let left = bar.left() + BAR_INNER;
    let total = rows.max(1) as f32;
    let mut hit = None;
    for (at, mark) in marks.iter().enumerate() {
        let top = bar.top() + bar.height() * (mark.from as f32 / total);
        let bottom = (bar.top() + bar.height() * (mark.to as f32 / total)).max(top + 3.0);
        let removed = Rect::from_min_max(pos2(left, top), pos2(left + MARK_WIDTH, bottom));
        let added = Rect::from_min_max(
            pos2(removed.right() + 1.0, top),
            pos2(removed.right() + 1.0 + MARK_WIDTH, bottom),
        );
        if mark.removed {
            painter.rect_filled(removed, 1.0, REMOVED);
        }
        if mark.added {
            painter.rect_filled(added, 1.0, ADDED);
        }
        if let Some(pos) = pointer {
            // A little slack on each side, so a mark one row tall is still easy to hit.
            let target = Rect::from_min_max(
                pos2(removed.left() - 1.0, top - 2.0),
                pos2(added.right() + 1.0, bottom + 2.0),
            );
            if target.contains(pos) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if clicked {
                    hit = Some(at);
                }
            }
        }
    }
    hit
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: Kind) -> diff::Row {
        diff::Row {
            left: None,
            right: None,
            kind,
        }
    }

    #[test]
    fn marks_merge_neighbouring_changes() {
        let rows = [
            row(Kind::Same),
            row(Kind::Changed),
            row(Kind::Removed),
            row(Kind::Same),
            row(Kind::Added),
            row(Kind::Added),
        ];
        let marks = marks(&rows);
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[0].from, marks[0].to), (1, 3));
        assert!(marks[0].removed && marks[0].added);
        assert_eq!((marks[1].from, marks[1].to), (4, 6));
        assert!(!marks[1].removed && marks[1].added);
    }

    fn mark(from: usize, to: usize) -> Mark {
        Mark {
            from,
            to,
            removed: true,
            added: false,
        }
    }

    #[test]
    fn a_step_walks_the_changes_and_stops_at_the_ends() {
        let marks = [mark(2, 4), mark(10, 12), mark(20, 21)];
        // From the mark last jumped to.
        assert_eq!(nav(&marks, Some(1), 10..13, true), Some(2));
        assert_eq!(nav(&marks, Some(1), 10..13, false), Some(0));
        // At the last change there is nowhere further down.
        assert_eq!(nav(&marks, Some(2), 20..22, true), Some(2));
        // After scrolling away, the step starts from the visible rows.
        assert_eq!(nav(&marks, Some(0), 10..13, true), Some(2));
        assert_eq!(nav(&marks, None, 10..13, false), Some(0));
        assert_eq!(nav(&marks, None, 0..5, false), Some(0));
        // Nothing to step through.
        assert_eq!(nav(&[], None, 0..5, true), None);
    }
}