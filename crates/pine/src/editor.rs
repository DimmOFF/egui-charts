//! The user's Pine scripts: the study factory they feed, the editor window and the store that
//! keeps them between runs.
//!
//! The editor follows TradingView's Pine Editor: a script menu with recently used scripts, an
//! "Open my script" dialog, a gutter with the current line marked, indent guides, a minimap, a
//! console and a status bar. Syntax colouring lives in `syntax.rs` (`editor/syntax.rs`).
//!
//! The scripts are the store's: the panel reads them from [`ScriptStore`] and calls it for every
//! save, rename and delete, so what the editor shows is what a restart finds.

mod assist;
mod history;
mod syntax;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use egui::{Align, Color32, Layout, Pos2, Rect, Sense, Stroke, TextStyle, UiBuilder, pos2, vec2};
use egui_charts::icons::{Icon, icons};
use egui_charts::studies::{CustomIndicator, Indicator, IndicatorFactory};
use egui_charts::ui_kit::buttons::{Button, ButtonSize, IconButton};
use egui_charts::widget::{Chart, SeriesId};

use crate::PineStudy;
use crate::store::{
    FsScriptStore, MemoryScriptStore, ScriptId, ScriptKind, ScriptMeta, ScriptStore, StoreConfig,
    VersionId,
};
use history::HistoryWindow;
use syntax::{Palette, Token};

/// What a new script starts as.
const NEW_INDICATOR: &str = "//@version=6\nindicator(\"My script\")\nplot(close)\n";
const NEW_STRATEGY: &str = "//@version=6\nstrategy(\"My strategy\", overlay = true)\n\n";
const NEW_LIBRARY: &str = "//@version=6\n// @description My library\nlibrary(\"MyLibrary\")\n";

/// How many entries "Recently used" remembers.
const RECENT: usize = 8;
/// The height of the console and the status bar, in points.
const CONSOLE_HEIGHT: f32 = 112.0;
const STATUS_HEIGHT: f32 = 24.0;
/// The minimap column, and how many points a source character takes in it.
const MINIMAP_WIDTH: f32 = 76.0;
const MINIMAP_CHAR: f32 = 0.8;

/// One script of the store, with the source the editor keeps and the facts the dialogs show.
#[derive(Clone)]
struct SavedScript {
    id: ScriptId,
    /// Where the script came from; a LuxAlgo library script is read-only in the editor.
    kind: ScriptKind,
    /// The title the script and its `.pine` file carry.
    name: String,
    source: String,
    /// The newest version of the store's history, which moves only when the source did.
    version: VersionId,
    /// Unix seconds of the last save; 0 when unknown.
    updated: i64,
    /// Whether the "Open my script" dialog keeps it at the top.
    starred: bool,
}

impl SavedScript {
    /// A script the store already holds, `name` being the title its source declares.
    fn new(meta: &ScriptMeta, name: String, source: String, version: VersionId, starred: bool) -> Self {
        Self {
            id: meta.id,
            kind: meta.kind,
            name,
            source,
            version: version.max(1),
            updated: chrono::DateTime::parse_from_rfc3339(&meta.updated_at)
                .map_or(0, |at| at.timestamp()),
            starred,
        }
    }
}

pub struct PineScripts {
    /// Where the scripts live; [`MemoryScriptStore`] when no folder could be opened.
    store: Arc<dyn ScriptStore>,
    /// Where the editor's own state, the pin and the recent list, lives.
    state_path: PathBuf,
    scripts: Vec<SavedScript>,
    /// Whether the editor window is open.
    pub open: bool,
    /// Whether the editor is docked beside the terminal's right rail instead of floating.
    pinned: bool,
    draft: String,
    /// The index of the selected script, or `None` while a new one is edited.
    editing: Option<usize>,
    /// What the editor reports, oldest first.
    console: Vec<ConsoleLine>,
    console_open: bool,
    /// The names of the scripts opened last, newest first.
    recent: Vec<String>,
    /// Typed drafts that differ from their stored source, by script.
    drafts: BTreeMap<ScriptId, String>,
    /// The frame time the drafts were last written to the state file.
    drafts_saved_at: f64,
    /// The "Open my script" dialog, while it is shown.
    dialog: Option<OpenDialog>,
    /// The "Version history" window, while it is shown.
    history: Option<HistoryWindow>,
    /// Lines (1-based) the live check reports a problem on.
    marks: Vec<usize>,
    /// What the live check reports for the draft, with the lines its marks come from.
    problems: Vec<assist::Problem>,
    /// The find bar, open or closed, with the query it last held.
    find: FindState,
    /// The completion popup, while the caret is on a word it can complete.
    completion: Option<Completion>,
    /// The range and prefix an Escape dismissed, so the popup stays closed until the word changes.
    completion_dismissed: Option<(Range<usize>, String)>,
    /// The height of the code field in the last frame, for scrolling a find match into view.
    code_view_height: f32,
    /// Where the minimap asked the code to scroll to.
    pending_scroll: Option<f32>,
    /// A line (0-based) a problem or a console entry asked the code to show and put the caret on.
    pending_line: Option<usize>,
    /// Whether the code field had the focus in the last frame.
    code_focused: bool,
    /// The caret, as a character index, in the last frame.
    cursor_char: usize,
    /// The compiled script the host should put on the chart.
    pending: Option<ChartPush>,
    /// Scripts whose source a save replaced, as the name the chart knows them by and the new
    /// source; the host reloads their studies from these.
    changed_scripts: Vec<(String, String)>,
    /// Whether the script name is being edited in place.
    renaming: bool,
    rename_draft: String,
    /// Whether the rename field still has to take the focus.
    rename_focus: bool,
    /// The frame context of the terminal, so a script's finished background run asks for a frame.
    ctx: Option<egui::Context>,
}

impl Default for PineScripts {
    fn default() -> Self {
        Self {
            store: Arc::new(MemoryScriptStore::new()),
            state_path: PathBuf::new(),
            scripts: Vec::new(),
            open: false,
            pinned: false,
            draft: String::new(),
            editing: None,
            console: Vec::new(),
            console_open: true,
            recent: Vec::new(),
            drafts: BTreeMap::new(),
            drafts_saved_at: 0.0,
            dialog: None,
            history: None,
            marks: Vec::new(),
            problems: Vec::new(),
            find: FindState::default(),
            completion: None,
            completion_dismissed: None,
            code_view_height: 0.0,
            pending_scroll: None,
            pending_line: None,
            code_focused: false,
            cursor_char: 0,
            pending: None,
            changed_scripts: Vec::new(),
            renaming: false,
            rename_draft: String::new(),
            rename_focus: false,
            ctx: None,
        }
    }
}


/// A compiled script for the host to add to the chart.
pub struct ChartPush {
    /// The series this script replaces, for an update.
    pub replace: Option<SeriesId>,
    /// The legend caption that marks where the script came from.
    pub caption: Option<String>,
    pub indicator: Box<dyn Indicator>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Info,
    Warn,
    Error,
}

struct ConsoleLine {
    time: String,
    text: String,
    level: Level,
}

/// The state of the "Open my script" dialog.
#[derive(Default)]
struct OpenDialog {
    query: String,
    /// The script whose trash button was clicked once and waits for the second click.
    confirm_delete: Option<usize>,
    /// Whether the search field has taken the focus yet.
    focused: bool,
}

/// The find bar above the code.
#[derive(Default)]
struct FindState {
    open: bool,
    query: String,
    /// Whether the query matches case.
    case: bool,
    /// The match Enter and the arrows move through.
    current: usize,
    /// Whether the query field had the focus in the last frame.
    focused: bool,
    /// Whether the field still has to take the focus.
    focus: bool,
}

/// The completion popup: the byte range the chosen label replaces and the labels it offers.
struct Completion {
    range: Range<usize>,
    items: Vec<String>,
    selected: usize,
}

/// What the top row offers besides the script menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChartAction {
    Add,
    Update,
}

/// What "Create new" starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewKind {
    Indicator,
    Strategy,
    Library,
}

impl NewKind {
    fn source(self) -> &'static str {
        match self {
            Self::Indicator => NEW_INDICATOR,
            Self::Strategy => NEW_STRATEGY,
            Self::Library => NEW_LIBRARY,
        }
    }
}

/// A script menu entry clicked in the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    New(NewKind),
    Rename,
    Save,
    Copy,
    Import,
    Export,
    Delete,
    Add,
    Update,
    Open(usize),
    OpenDialog,
    History,
}

/// The editor state kept beside the scripts.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct EditorState {
    pinned: bool,
    recent: Vec<String>,
    starred: Vec<ScriptId>,
    /// The typed drafts that differ from the stored source, so a switch of scripts or a closed
    /// app does not lose them.
    drafts: BTreeMap<ScriptId, String>,
}

/// The colours of the editor around the code. Measured from TradingView's dark theme where
/// noted; the rest are neighbours of it.
struct Chrome {
    /// Code, gutter, minimap, console: pure black in TradingView.
    code_bg: Color32,
    border: Color32,
    /// Line numbers (not sampled) and the number of the caret line (not sampled).
    gutter: Color32,
    gutter_active: Color32,
    /// The caret line's band, sampled: `#182041`.
    line_hl: Color32,
    error_hl: Color32,
    /// A find match, the one Enter is on, and the uses of the word under the caret.
    find_hl: Color32,
    find_current: Color32,
    occurrence_hl: Color32,
    guide: Color32,
    /// The minimap band over the part of the script the code field shows: light over dark code,
    /// dark over light code, as in TradingView.
    minimap_view: Color32,
    /// The minimap tick on a line the live check reports a problem on.
    minimap_problem: Color32,
    muted: Color32,
    console_text: Color32,
}

impl Chrome {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                code_bg: Color32::from_rgb(0x00, 0x00, 0x00),
                border: Color32::from_rgb(0x22, 0x22, 0x22),
                gutter: Color32::from_rgb(0x7a, 0x7a, 0x7a),
                gutter_active: Color32::from_rgb(0xdb, 0xdb, 0xdb),
                line_hl: Color32::from_rgb(0x18, 0x20, 0x41),
                error_hl: Color32::from_rgba_unmultiplied(0xf2, 0x36, 0x45, 36),
                find_hl: Color32::from_rgba_unmultiplied(0xff, 0xeb, 0x3b, 40),
                find_current: Color32::from_rgba_unmultiplied(0xff, 0xc8, 0x00, 130),
                occurrence_hl: Color32::from_rgba_unmultiplied(0x74, 0x9b, 0xf3, 110),
                guide: Color32::from_white_alpha(22),
                minimap_view: Color32::from_white_alpha(52),
                minimap_problem: Color32::from_rgb(0xf2, 0x36, 0x45),
                muted: Color32::from_rgb(0x8f, 0x8f, 0x8f),
                console_text: Color32::from_rgb(0xb8, 0xb8, 0xb8),
            }
        } else {
            Self {
                code_bg: Color32::WHITE,
                border: Color32::from_rgb(0xe0, 0xe3, 0xeb),
                gutter: Color32::from_rgb(0x9c, 0x9f, 0xa8),
                gutter_active: Color32::from_rgb(0x13, 0x17, 0x22),
                line_hl: Color32::from_rgb(0xe8, 0xee, 0xff),
                error_hl: Color32::from_rgba_unmultiplied(0xf2, 0x36, 0x45, 30),
                find_hl: Color32::from_rgba_unmultiplied(0xff, 0xeb, 0x3b, 70),
                find_current: Color32::from_rgba_unmultiplied(0xff, 0xb7, 0x00, 170),
                occurrence_hl: Color32::from_rgba_unmultiplied(0x29, 0x62, 0xff, 40),
                guide: Color32::from_black_alpha(22),
                minimap_view: Color32::from_black_alpha(32),
                minimap_problem: Color32::from_rgb(0xc6, 0x28, 0x28),
                muted: Color32::from_rgb(0x78, 0x7b, 0x86),
                console_text: Color32::from_rgb(0x43, 0x46, 0x51),
            }
        }
    }
}

/// What the code field reported in a frame.
struct Shown {
    galley: Arc<egui::Galley>,
    pos: Pos2,
    cursor_char: Option<usize>,
    /// Whether the caret has no selection, so a completion can replace its word.
    selection_empty: bool,
    focused: bool,
    scroll_y: f32,
    view_height: f32,
}

impl PineScripts {
    /// Opens the script folder `app` resolves and reads its scripts.
    ///
    /// The folder is `config/pinescript/` beside a portable executable, otherwise the per-user
    /// config folder of `app`. When no folder can be written, the editor still works in memory
    /// and says so in its console.
    pub fn load(app: &str) -> Self {
        let config = match StoreConfig::resolve(app) {
            Ok(config) => config,
            Err(error) => {
                log::error!("Pine scripts: {error}; scripts are kept for this run only");
                return Self::unpersisted(error);
            }
        };
        let state_path = config.dir.with_file_name("pine_editor.json");
        match FsScriptStore::open(config) {
            Ok(store) => Self::with_store(Arc::new(store), state_path),
            Err(error) => {
                log::error!("Pine scripts: {error}; scripts are kept for this run only");
                Self::unpersisted(error)
            }
        }
    }

    /// An editor that keeps its scripts for one run, with the reason in its console.
    fn unpersisted(error: crate::store::StoreError) -> Self {
        let mut pine = Self::default();
        pine.log(Level::Error, format!("Scripts are not saved: {error}"));
        pine
    }

    /// The editor over a store the host owns; `state_path` holds the pin, the recent list and the
    /// stars.
    pub fn with_store(store: Arc<dyn ScriptStore>, state_path: PathBuf) -> Self {
        let state: EditorState = std::fs::read(&state_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let scripts = match store.list(None) {
            Ok(metas) => metas
                .into_iter()
                .filter_map(|meta| {
                    let source = match store.load(meta.id) {
                        Ok(source) => source.source,
                        Err(error) => {
                            log::warn!("Pine scripts: {error}");
                            return None;
                        }
                    };
                    // The title in the source is what the chart lists and `on_chart` looks for;
                    // the stored title follows on the next save.
                    let name = PineStudy::new(&source)
                        .map_or_else(|_| meta.title.clone(), |study| study.name().to_owned());
                    let version = store
                        .history(meta.id)
                        .ok()
                        .and_then(|versions| versions.last().map(|version| version.n))
                        .unwrap_or(1);
                    let starred = state.starred.contains(&meta.id);
                    Some(SavedScript::new(&meta, name, source, version, starred))
                })
                .collect(),
            Err(error) => {
                log::error!("Pine scripts: {error}");
                Vec::new()
            }
        };
        let draft = scripts
            .first()
            .map(|script| script.source.clone())
            .unwrap_or_default();
        let editing = (!scripts.is_empty()).then_some(0);
        let mut pine = Self {
            store,
            state_path,
            scripts,
            draft,
            editing,
            pinned: state.pinned,
            recent: state.recent,
            drafts: state.drafts,
            ..Self::default()
        };
        // A draft typed before the last close opens with the script it belongs to.
        let draft = pine
            .current()
            .and_then(|script| pine.drafts.get(&script.id).cloned());
        if let Some(draft) = draft {
            pine.draft = draft;
        }
        pine.refresh_problems();
        pine
    }

    /// The built-in studies plus one entry per saved script, under My scripts.
    pub fn factory(&self) -> IndicatorFactory {
        let mut factory = IndicatorFactory::new();
        for script in &self.scripts {
            let source = script.source.clone();
            let fallback = script.name.clone();
            let ctx = self.ctx.clone();
            factory.register_in(IndicatorFactory::PERSONAL, script.name.clone(), move || {
                match PineStudy::new(&source) {
                    Ok(mut study) => {
                        study.set_context(ctx.clone());
                        Box::new(study)
                    }
                    // A saved script that no longer parses stays listed instead of taking the
                    // terminal down; the editor reports the syntax error when it is opened.
                    Err(_) => Box::new(CustomIndicator::new(fallback.clone(), |_| Vec::new())),
                }
            });
        }
        factory
    }

    /// Keeps the terminal's frame context before the terminal draws, so a script added from the
    /// study list runs on a thread of its own: the factory is built before the first frame.
    pub fn attach(&mut self, ctx: &egui::Context) {
        self.ctx = Some(ctx.clone());
    }

    /// Draws the editor. Returns whether the scripts changed, so the caller rebuilds its factory.
    /// A pinned editor claims its width from `ui` before the terminal draws its frame, which
    /// docks it to the right of the terminal's right rail; otherwise it floats in a window.
    /// `on_chart` is the series of the selected script the chart already carries.
    pub fn show(&mut self, ui: &mut egui::Ui, on_chart: Option<SeriesId>) -> bool {
        if !self.open {
            return false;
        }
        self.ctx = Some(ui.ctx().clone());
        // A closing app writes the drafts it holds, so the next run opens with them.
        if ui.ctx().input(|input| input.viewport().close_requested()) {
            self.keep_draft();
            self.save_state();
        }
        if self.pinned {
            self.show_docked(ui, on_chart)
        } else {
            self.show_window(ui.ctx(), on_chart)
        }
    }

    /// The series of the selected script on `chart`, if the chart carries it.
    pub fn on_chart(&self, chart: &Chart) -> Option<SeriesId> {
        let name = self.current()?.name.as_str();
        chart
            .indicators()
            .find(|(_, indicator)| indicator.name() == name)
            .map(|(id, _)| id)
    }

    /// Takes the script the editor compiled for the chart.
    pub fn take_chart_push(&mut self) -> Option<ChartPush> {
        self.pending.take()
    }

    /// Opens the editor on the stored script titled `name`, as the chart's edit button asks. A
    /// name the store no longer holds just opens the editor.
    pub fn open_script(&mut self, name: &str) {
        if let Some(at) = self.scripts.iter().position(|script| script.name == name) {
            self.select(at);
        }
        self.open = true;
    }

    /// Takes the scripts a save changed, as the name the chart knows them by and the new source.
    /// The host reloads the studies drawn from them, so an edit shows without re-adding.
    pub fn take_changed_scripts(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.changed_scripts)
    }

    fn current(&self) -> Option<&SavedScript> {
        self.editing.and_then(|at| self.scripts.get(at))
    }

    /// Whether the draft carries edits the store has not saved.
    fn is_dirty(&self) -> bool {
        self.current().is_some_and(|script| {
            script.kind != ScriptKind::LuxAlgo && script.source != self.draft
        })
    }

    /// Moves the draft into the state, so selecting another script or closing the app keeps it.
    fn keep_draft(&mut self) {
        // shortcut: a new script has no id until its first save, so its draft lives in memory only.
        let Some(script) = self.current() else {
            return;
        };
        let id = script.id;
        if script.source == self.draft {
            self.drafts.remove(&id);
        } else {
            self.drafts.insert(id, self.draft.clone());
        }
    }

    /// Keeps the draft in the state file at most once a second while typing, so an app closed by
    /// accident costs a second of work at most.
    fn remember_draft(&mut self, ctx: &egui::Context) {
        self.keep_draft();
        let now = ctx.input(|input| input.time);
        if now - self.drafts_saved_at < 1.0 {
            return;
        }
        self.drafts_saved_at = now;
        self.save_state();
    }

    fn show_window(&mut self, ctx: &egui::Context, on_chart: Option<SeriesId>) -> bool {
        let mut changed = false;
        let mut close = false;
        // The window floats over the app, whose theme need not follow the system's appearance.
        let chrome = Chrome::new(ctx.global_style().visuals.dark_mode);
        // The window's own title bar has no room for the pin, so the editor draws the row.
        egui::Window::new("Pine Editor")
            .title_bar(false)
            .default_size([860.0, 640.0])
            .min_size([420.0, 320.0])
            .max_size([1100.0, 900.0])
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(chrome.code_bg)
                    .stroke(Stroke::new(1.0, chrome.border))
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(ctx, |ui| {
                self.title_row(ui, &mut close);
                changed = self.body(ui, on_chart);
            });
        if close {
            self.open = false;
            self.history = None;
        }
        changed
    }

    fn show_docked(&mut self, ui: &mut egui::Ui, on_chart: Option<SeriesId>) -> bool {
        let mut changed = false;
        let mut close = false;
        let max_width = (ui.available_width() * 0.6).max(320.0);
        let chrome = Chrome::new(ui.visuals().dark_mode);
        egui::Panel::right("egui_charts_pine_editor")
            .resizable(true)
            .default_size(480.0)
            .min_size(320.0)
            .max_size(max_width)
            .frame(
                egui::Frame::new()
                    .fill(chrome.code_bg)
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(ui, |ui| {
                self.title_row(ui, &mut close);
                changed = self.body(ui, on_chart);
            });
        if close {
            self.open = false;
            self.history = None;
        }
        changed
    }

    /// The title row: the title, the pin that docks the editor and the close button.
    fn title_row(&mut self, ui: &mut egui::Ui, close: &mut bool) {
        // The buttons first, so a long title is elided in the width left rather than pushing
        // them out of a narrow panel.
        let row = egui::Vec2::new(ui.available_width(), ButtonSize::MD.pixels());
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                *close |= IconButton::new(&icons::CLOSE)
                    .size(ButtonSize::SM)
                    .tooltip("Close")
                    .show(ui)
                    .clicked();
                if IconButton::new(&icons::PIN)
                    .size(ButtonSize::SM)
                    .selected(self.pinned)
                    .tooltip(if self.pinned { "Undock" } else { "Dock" })
                    .show(ui)
                    .clicked()
                {
                    self.pinned = !self.pinned;
                    self.save_state();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new("Pine Editor").strong()).truncate(),
                    );
                });
            },
        );
        ui.add_space(2.0);
    }

    /// The script row, the code, the console and the status bar.
    fn body(&mut self, ui: &mut egui::Ui, on_chart: Option<SeriesId>) -> bool {
        let chrome = Chrome::new(ui.visuals().dark_mode);
        let mut changed = false;
        let mut action = None;
        self.script_row(ui, on_chart, &mut action, &mut changed);
        // Ctrl+F opens the find bar, or puts the caret back in its query, as in TradingView.
        if (self.code_focused || self.find.open || ui.ui_contains_pointer())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        {
            self.find.open = true;
            self.find.focus = true;
        }
        if self.find.open {
            self.find_bar(ui, &chrome);
        }
        if self.code_focused {
            let (save, open) = ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::S),
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::O),
                )
            });
            if save {
                action = Some(MenuAction::Save);
            }
            if open {
                action = Some(MenuAction::OpenDialog);
            }
        }
        changed |= self.run_action(action, on_chart);
        ui.add_space(4.0);
        // Without a bounded height the editor asks for every row it holds, the window grows
        // past the screen and its close button goes with it.
        let console_height = if self.console_open { CONSOLE_HEIGHT } else { 0.0 };
        let code_height = (ui.available_height() - STATUS_HEIGHT - console_height - 6.0).max(120.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.code_area(ui, &chrome, code_height);
            self.console_panel(ui, &chrome, console_height);
            self.status_bar(ui, &chrome);
        });
        changed |= self.open_dialog(ui.ctx());
        changed |= self.history_window(ui.ctx());
        changed
    }

    /// The top row: the script menu, the chart button and the more-menu at the right.
    fn script_row(
        &mut self,
        ui: &mut egui::Ui,
        on_chart: Option<SeriesId>,
        action: &mut Option<MenuAction>,
        changed: &mut bool,
    ) {
        ui.horizontal(|ui| {
            if self.renaming {
                let response =
                    ui.add(egui::TextEdit::singleline(&mut self.rename_draft).desired_width(180.0));
                if self.rename_focus {
                    response.request_focus();
                    self.rename_focus = false;
                }
                let escaped = ui.input(|input| input.key_pressed(egui::Key::Escape));
                let entered = ui.input(|input| input.key_pressed(egui::Key::Enter));
                if response.lost_focus() || (response.has_focus() && entered) {
                    if escaped {
                        self.renaming = false;
                    } else {
                        *changed |= self.commit_rename();
                    }
                }
            } else {
                self.name_menu(ui, action);
            }
            match self.chart_action(on_chart) {
                Some(ChartAction::Add) => {
                    if Button::new("\u{25B6} Add to chart")
                        .primary()
                        .show(ui)
                        .clicked()
                    {
                        *action = Some(MenuAction::Add);
                    }
                }
                Some(ChartAction::Update) => {
                    if Button::new("Update on chart").primary().show(ui).clicked() {
                        *action = Some(MenuAction::Update);
                    }
                }
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.more_menu(ui, action);
            });
        });
    }

    /// The selected script's name with the script menu under it, as in TradingView.
    fn name_menu(&self, ui: &mut egui::Ui, action: &mut Option<MenuAction>) {
        let name = self
            .current()
            .map_or("Untitled script", |script| script.name.as_str());
        let locked = self
            .current()
            .is_some_and(|script| script.kind == ScriptKind::LuxAlgo);
        let badge = if locked { "  Vela" } else { "" };
        let dirty = if self.is_dirty() { " \u{2022}" } else { "" };
        // The trailing em spaces leave room for the chevron painted over the button.
        let label = format!("~  {name}{dirty}{badge}\u{2003}\u{2003}");
        let button = egui::Button::new(egui::RichText::new(label).strong())
            .frame_when_inactive(false)
            .min_size(vec2(0.0, ButtonSize::MD.pixels()));
        let has_script = self.current().is_some();
        let can_edit = has_script && !locked;
        let recent: Vec<usize> = self
            .recent
            .iter()
            .filter_map(|name| self.scripts.iter().position(|script| &script.name == name))
            .take(5)
            .collect();
        let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            ui.set_min_width(250.0);
            if icon_item(ui, &icons::PUBLISH, "Save script", "Ctrl+S", can_edit) {
                *action = Some(MenuAction::Save);
            }
            if icon_item(ui, &icons::DUPLICATE, "Make a copy\u{2026}", "", has_script) {
                *action = Some(MenuAction::Copy);
            }
            if icon_item(ui, &icons::PENCIL, "Rename\u{2026}", "", can_edit) {
                *action = Some(MenuAction::Rename);
            }
            if icon_item(ui, &icons::ROTATE_CCW, "Version history\u{2026}", "", has_script) {
                *action = Some(MenuAction::History);
            }
            ui.separator();
            let plus = icons::PLUS.as_image_tinted(vec2(14.0, 14.0), ui.visuals().text_color());
            egui::containers::menu::MenuButton::from_button(egui::Button::image_and_text(
                plus,
                "Create new",
            ))
            .ui(ui, |ui| {
                for (label, kind) in [
                    ("Indicator", NewKind::Indicator),
                    ("Strategy", NewKind::Strategy),
                    ("Library", NewKind::Library),
                ] {
                    if menu_item(ui, label, "", true) {
                        *action = Some(MenuAction::New(kind));
                    }
                }
            });
            if !recent.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("RECENTLY USED").small().weak());
                for at in &recent {
                    let name = &self.scripts[*at].name;
                    if ui.selectable_label(self.editing == Some(*at), name).clicked() {
                        *action = Some(MenuAction::Open(*at));
                        ui.close();
                    }
                }
            }
            ui.separator();
            if icon_item(ui, &icons::FOLDER_OPEN, "Open script\u{2026}", "Ctrl+O", true) {
                *action = Some(MenuAction::OpenDialog);
            }
        });
        paint_chevron(ui, response.rect);
    }

    /// The menu at the right of the row: what does not fit the script menu.
    fn more_menu(&self, ui: &mut egui::Ui, action: &mut Option<MenuAction>) {
        let has_script = self.current().is_some();
        let (menu, _) = egui::containers::menu::MenuButton::from_button(
            icons::MENU
                .as_button_square(20.0)
                .frame_when_inactive(false)
                .min_size(egui::Vec2::splat(ButtonSize::MD.pixels())),
        )
        .ui(ui, |ui| {
            if menu_item(ui, "Import\u{2026}", "", true) {
                *action = Some(MenuAction::Import);
            }
            if menu_item(ui, "Export\u{2026}", "", true) {
                *action = Some(MenuAction::Export);
            }
            ui.separator();
            if menu_item(ui, "Delete script", "", has_script) {
                *action = Some(MenuAction::Delete);
            }
        });
        menu.on_hover_text("More");
    }

    /// Carries out the menu entry clicked in this frame.
    fn run_action(&mut self, action: Option<MenuAction>, on_chart: Option<SeriesId>) -> bool {
        let mut changed = false;
        match action {
            Some(MenuAction::New(kind)) => {
                self.keep_draft();
                self.editing = None;
                self.draft = kind.source().to_owned();
                // A new script is stored at once, as TradingView lists it, so it survives a
                // switch of scripts; a taken title gets a copy number in the source too.
                if let Ok(study) = PineStudy::new(&self.draft) {
                    let name = self.unique_name(study.name(), None);
                    if name != study.name() {
                        self.draft = script_with_title(&self.draft, &name);
                    }
                }
                self.find.current = 0;
                self.completion = None;
                self.completion_dismissed = None;
                changed |= self.apply();
            }
            Some(MenuAction::Rename) => {
                self.renaming = true;
                self.rename_draft = self.current().map_or_else(String::new, |s| s.name.clone());
                self.rename_focus = true;
            }
            Some(MenuAction::Save) => {
                let before = self
                    .current()
                    .map(|script| (script.name.clone(), script.source.clone()));
                let applied = self.apply();
                if applied
                    && let Some((name, source)) = before
                    && source != self.draft
                {
                    self.changed_scripts.push((name, self.draft.clone()));
                }
                changed |= applied;
            }
            Some(MenuAction::Copy) => changed |= self.make_copy(),
            Some(MenuAction::Import) => changed |= self.import(),
            Some(MenuAction::Export) => self.export(),
            Some(MenuAction::Delete) => {
                if let Some(at) = self.editing {
                    changed |= self.delete_script(at);
                }
            }
            Some(MenuAction::Add) => changed |= self.add_to_chart(None),
            Some(MenuAction::Update) => changed |= self.add_to_chart(on_chart),
            Some(MenuAction::Open(at)) => self.select(at),
            Some(MenuAction::OpenDialog) => self.dialog = Some(OpenDialog::default()),
            Some(MenuAction::History) => self.open_history(),
            None => {}
        }
        changed
    }

    /// The find bar above the code: query, case, counter, previous/next and close.
    fn find_bar(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let focused = self.find.focused;
        let (escape, enter, shift_enter) = ui.input_mut(|input| {
            let enter = if focused {
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            } else {
                false
            };
            let shift_enter = if focused {
                input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter)
            } else {
                false
            };
            (
                input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                enter,
                shift_enter,
            )
        });
        if escape {
            self.close_find(ui.ctx());
            return;
        }
        let mut query = None;
        let mut step = 0i32;
        let mut rescan = false;
        let mut close = false;
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find.query)
                    .id(egui::Id::unique("pine-find"))
                    .hint_text("Find")
                    .desired_width(220.0),
            );
            if self.find.focus {
                response.request_focus();
                self.find.focus = false;
            }
            rescan |= response.changed();
            if ui
                .selectable_label(self.find.case, "Aa")
                .on_hover_text("Match case")
                .clicked()
            {
                self.find.case = !self.find.case;
                rescan = true;
                response.request_focus();
            }
            let matches = assist::find_matches(&self.draft, &self.find.query, self.find.case);
            if self.find.current >= matches.len() {
                self.find.current = matches.len().saturating_sub(1);
            }
            let counter = if matches.is_empty() {
                "No results".to_owned()
            } else {
                format!("{} / {}", self.find.current + 1, matches.len())
            };
            ui.label(egui::RichText::new(counter).size(12.0).color(chrome.muted));
            if IconButton::new(&icons::CHEVRON_UP)
                .size(ButtonSize::SM)
                .tooltip("Previous match")
                .show(ui)
                .clicked()
            {
                step = -1;
                response.request_focus();
            }
            if IconButton::new(&icons::CHEVRON_DOWN)
                .size(ButtonSize::SM)
                .tooltip("Next match")
                .show(ui)
                .clicked()
            {
                step = 1;
                response.request_focus();
            }
            close |= IconButton::new(&icons::CLOSE)
                .size(ButtonSize::SM)
                .tooltip("Close find")
                .show(ui)
                .clicked();
            query = Some(response);
        });
        if close {
            self.close_find(ui.ctx());
            return;
        }
        let Some(response) = query else {
            return;
        };
        if rescan {
            self.find.current = 0;
            self.scroll_to_match(ui, 0);
        }
        self.find.focused = response.has_focus();
        // Enter moves to the next match only while the query has the focus; in the code it
        // still starts a new line.
        if focused && (enter || shift_enter) {
            step = if shift_enter { -1 } else { 1 };
            response.request_focus();
        }
        if step != 0 {
            let count = assist::find_matches(&self.draft, &self.find.query, self.find.case).len();
            if count > 0 {
                self.find.current = (self.find.current as isize + step as isize)
                    .rem_euclid(count as isize) as usize;
                self.scroll_to_match(ui, self.find.current);
            }
        }
    }

    fn close_find(&mut self, ctx: &egui::Context) {
        self.find.open = false;
        self.find.focused = false;
        self.completion = None;
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("pine-code-edit")));
    }

    /// Scrolls the current match into the middle of the code field.
    fn scroll_to_match(&mut self, ui: &egui::Ui, index: usize) {
        let Some(range) = assist::find_matches(&self.draft, &self.find.query, self.find.case)
            .get(index)
            .cloned()
        else {
            return;
        };
        let line = line_col(&self.draft, self.draft[..range.start].chars().count()).0 - 1;
        let row_height = ui.text_style_height(&TextStyle::Monospace);
        let view = if self.code_view_height > 0.0 {
            self.code_view_height
        } else {
            400.0
        };
        self.pending_scroll = Some((line as f32 * row_height - view * 0.5).max(0.0));
    }

    /// Runs the parse check on the draft and turns its lines into the editor's error marks.
    fn refresh_problems(&mut self) {
        self.problems = assist::check(&self.draft);
        self.marks.clear();
        for problem in &self.problems {
            if !self.marks.contains(&problem.line) {
                self.marks.push(problem.line);
            }
        }
    }

    /// The ranges painted behind the code: the find matches, or the uses of the word at the caret
    /// while the find bar is closed.
    fn highlights(&self, chrome: &Chrome) -> Vec<(Range<usize>, Color32)> {
        if self.find.open {
            let matches = assist::find_matches(&self.draft, &self.find.query, self.find.case);
            let current = self.find.current.min(matches.len().saturating_sub(1));
            return matches
                .into_iter()
                .enumerate()
                .map(|(at, range)| {
                    let color = if at == current {
                        chrome.find_current
                    } else {
                        chrome.find_hl
                    };
                    (range, color)
                })
                .collect();
        }
        self.occurrences()
            .into_iter()
            .map(|range| (range, chrome.occurrence_hl))
            .collect()
    }

    /// The other uses of the word at the caret, while the find bar is closed: highlighted in the
    /// code and marked on the minimap.
    fn occurrences(&self) -> Vec<Range<usize>> {
        if self.find.open {
            return Vec::new();
        }
        let Some((_, word)) = assist::word_at(&self.draft, self.cursor_char) else {
            return Vec::new();
        };
        // Keywords, types and numbers are not symbols whose uses TradingView marks.
        if word.starts_with(|c: char| c.is_ascii_digit())
            || syntax::KEYWORDS.contains(&word.as_str())
            || syntax::TYPES.contains(&word.as_str())
        {
            return Vec::new();
        }
        let found = assist::occurrences(&self.draft, &word);
        if found.len() < 2 { Vec::new() } else { found }
    }

    /// Recomputes the completion popup for the caret, keeping the selection while it stays open.
    fn update_completion(&mut self, enabled: bool, typed: bool) {
        if !enabled || self.find.open {
            self.completion = None;
            return;
        }
        // The popup opens on a typed character, not merely because the caret sits on a word.
        if !typed && self.completion.is_none() {
            return;
        }
        let Some((range, items)) = assist::completions(&self.draft, self.cursor_char) else {
            self.completion = None;
            return;
        };
        let prefix = self.draft[range.start..byte_at(&self.draft, self.cursor_char)].to_owned();
        if self
            .completion_dismissed
            .as_ref()
            .is_some_and(|(dismissed, text)| *dismissed == range && *text == prefix)
        {
            self.completion = None;
            return;
        }
        let selected = self
            .completion
            .as_ref()
            .filter(|completion| completion.range == range && completion.items == items)
            .map_or(0, |completion| {
                completion.selected.min(items.len().saturating_sub(1))
            });
        self.completion = Some(Completion {
            range,
            items,
            selected,
        });
    }

    /// The completion popup, just under the caret.
    fn completion_popup(&mut self, ui: &egui::Ui, shown: &Shown) {
        let Some(completion) = &self.completion else {
            return;
        };
        let caret = egui::text::CCursor::new(self.cursor_char.min(self.draft.chars().count()));
        let at = shown.pos + shown.galley.pos_from_cursor(caret).left_bottom().to_vec2();
        let mut clicked = None;
        egui::Area::new(egui::Id::unique("pine-completion"))
            .order(egui::Order::Foreground)
            // No fade: egui restarts it whenever the area misses a pass, and the text blinks.
            .fade_in(false)
            .fixed_pos(at + vec2(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(220.0);
                    ui.set_max_width(320.0);
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for (index, item) in completion.items.iter().enumerate() {
                                let response =
                                    ui.selectable_label(index == completion.selected, item);
                                if response.clicked() {
                                    clicked = Some(index);
                                }
                                if index == completion.selected {
                                    response.scroll_to_me(Some(Align::Center));
                                }
                            }
                        });
                });
            });
        if let Some(index) = clicked {
            self.insert_completion(ui.ctx(), index);
        }
    }

    /// Replaces the word under the caret with the chosen completion.
    fn insert_completion(&mut self, ctx: &egui::Context, index: usize) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let Some(item) = completion.items.get(index) else {
            return;
        };
        let id = egui::Id::unique("pine-code-edit");
        // A bare function is inserted as a call, with the caret between its parentheses.
        let call = assist::is_call(item);
        let insert = if call {
            format!("{item}()")
        } else {
            item.clone()
        };
        let caret_in_insert = insert.chars().count() - usize::from(call);
        let caret = self.draft[..completion.range.start].chars().count() + caret_in_insert;
        replace_range(
            ctx,
            id,
            &mut self.draft,
            completion.range,
            &insert,
            caret_in_insert,
        );
        // Keep the popup shut on the word just inserted until the next character typed.
        self.completion_dismissed = assist::completion_context(&self.draft, caret);
        ctx.memory_mut(|memory| memory.request_focus(id));
        self.refresh_problems();
    }

    /// The `ta.*` parameter hint under the caret, while the completion popup is closed.
    fn signature_popup(&self, ui: &egui::Ui, shown: &Shown) {
        if !shown.focused || self.find.open || self.completion.is_some() {
            return;
        }
        let Some(hint) = assist::signature_hint(&self.draft, self.cursor_char) else {
            return;
        };
        let caret = egui::text::CCursor::new(self.cursor_char.min(self.draft.chars().count()));
        let at = shown.pos + shown.galley.pos_from_cursor(caret).left_bottom().to_vec2();
        egui::Area::new(egui::Id::unique("pine-signature"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .fixed_pos(at + vec2(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.label(egui::RichText::new(format!("{}(", hint.name)).monospace());
                        for (index, param) in hint.params.iter().enumerate() {
                            if index > 0 {
                                ui.label(egui::RichText::new(",").monospace());
                            }
                            let text = egui::RichText::new(*param).monospace();
                            ui.label(if index == hint.active {
                                text.strong()
                            } else {
                                text.weak()
                            });
                        }
                        ui.label(egui::RichText::new(")").monospace());
                    });
                });
            });
    }

    /// The code: gutter, current-line band, indent guides, highlighted text and the minimap.
    fn code_area(&mut self, ui: &mut egui::Ui, chrome: &Chrome, height: f32) {
        let full = ui.available_rect_before_wrap();
        let rect = Rect::from_min_size(full.min, vec2(full.width(), height));
        ui.allocate_rect(rect, Sense::hover());
        ui.painter().rect_filled(rect, 0.0, chrome.code_bg);

        let font = TextStyle::Monospace.resolve(ui.style());
        let digit = ui.fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
        let row_height = ui.text_style_height(&TextStyle::Monospace);
        let total_lines = self.draft.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let gutter_width = digit * total_lines.to_string().len().max(2) as f32 + 30.0;
        let minimap_width = if rect.width() > 460.0 {
            MINIMAP_WIDTH
        } else {
            0.0
        };
        let text_rect = Rect::from_min_max(
            pos2(rect.left() + gutter_width, rect.top()),
            pos2(rect.right() - minimap_width, rect.bottom()),
        );
        // No wrapping, as in TradingView: the field is as wide as its longest line.
        let longest = self
            .draft
            .lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let content_width = (longest as f32 + 8.0) * digit;
        let rows = (height / row_height).ceil() as usize + 1;
        let id = egui::Id::unique("pine-code-edit");
        // A problem or a console entry asked for a line: show it and put the caret on it.
        if let Some(line) = self.pending_line.take() {
            self.pending_scroll = Some((line as f32 * row_height - height * 0.5).max(0.0));
            let at = self
                .draft
                .lines()
                .take(line)
                .map(|text| text.len() + 1)
                .sum::<usize>()
                .min(self.draft.len());
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(self.draft[..at].chars().count()),
                )));
            state.store(ui.ctx(), id);
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        // A LuxAlgo library script is shown as fetched; Make a copy is the way to edit it.
        let locked = self
            .current()
            .is_some_and(|script| script.kind == ScriptKind::LuxAlgo);
        if self.code_focused && !locked {
            self.edit_keys(ui.ctx(), id);
        }
        let palette = if ui.visuals().dark_mode {
            &syntax::DARK
        } else {
            &syntax::LIGHT
        };
        let marks = self.marks.clone();
        let highlights = self.highlights(chrome);
        let leading: Vec<usize> = self
            .draft
            .lines()
            .map(|line| line.chars().take_while(|c| *c == ' ').count())
            .collect();
        let pending = self.pending_scroll.take();

        let mut shown: Option<Shown> = None;
        let mut typed = false;
        ui.scope_builder(UiBuilder::new().max_rect(text_rect), |ui| {
            let mut area = egui::ScrollArea::both()
                .id_salt("pine-code")
                .auto_shrink([false, false]);
            if let Some(y) = pending {
                area = area.vertical_scroll_offset(y);
            }
            let out = area.show(ui, |ui| {
                // Painted behind the text: the shapes are filled in once the rows are known.
                let background = ui.painter().add(egui::Shape::Noop);
                let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _wrap: f32| {
                    let spans = cached_spans(ui.ctx(), buffer.as_str());
                    let job = pine_layout_job(ui, buffer.as_str(), &spans, palette, &highlights);
                    ui.fonts_mut(|fonts| fonts.layout_job(job))
                };
                let output = egui::TextEdit::multiline(&mut self.draft)
                    .id(id)
                    .code_editor()
                    .lock_focus(true)
                    .interactive(!locked)
                    .desired_rows(rows)
                    .desired_width(content_width.max(text_rect.width() - 8.0))
                    .layouter(&mut layouter)
                    .show(ui);
                if output.response.changed() {
                    typed = true;
                    self.refresh_problems();
                    self.remember_draft(ui.ctx());
                }
                if output.response.clicked() {
                    self.completion = None;
                }
                let galley = output.galley.clone();
                let pos = output.galley_pos;
                let cursor_char = output.cursor_range.map(|range| range.primary.index.into());
                let selection_empty = output.cursor_range.is_none_or(|range| range.is_empty());
                let cursor_line = cursor_char.map(|at| line_col(&self.draft, at).0 - 1);

                let clip = ui.clip_rect();
                let mut shapes = Vec::new();
                let mut line = 0usize;
                let mut first_row = true;
                for row in &galley.rows {
                    let y = pos.y + row.pos.y;
                    if y + row_height >= clip.top() && y <= clip.bottom() {
                        let band = Rect::from_min_max(
                            pos2(clip.left(), y),
                            pos2(clip.right(), y + row_height),
                        );
                        if marks.contains(&(line + 1)) {
                            shapes.push(egui::Shape::rect_filled(band, 0.0, chrome.error_hl));
                        } else if Some(line) == cursor_line {
                            shapes.push(egui::Shape::rect_filled(band, 0.0, chrome.line_hl));
                        }
                        if first_row {
                            let levels = leading.get(line).copied().unwrap_or(0) / 4;
                            for level in 0..levels {
                                let x = pos.x + (level * 4) as f32 * digit + 0.5;
                                shapes.push(egui::Shape::line_segment(
                                    [pos2(x, y), pos2(x, y + row_height)],
                                    Stroke::new(1.0, chrome.guide),
                                ));
                            }
                        }
                    }
                    if row.ends_with_newline {
                        line += 1;
                        first_row = true;
                    } else {
                        first_row = false;
                    }
                }
                ui.painter().set(background, egui::Shape::Vec(shapes));
                (
                    galley,
                    pos,
                    cursor_char,
                    selection_empty,
                    output.response.has_focus(),
                )
            });
            let (galley, pos, cursor_char, selection_empty, focused) = out.inner;
            shown = Some(Shown {
                galley,
                pos,
                cursor_char,
                selection_empty,
                focused,
                scroll_y: out.state.clamped_offset().y,
                view_height: out.inner_rect.height(),
            });
        });

        let Some(shown) = shown else {
            return;
        };
        self.code_focused = shown.focused;
        self.code_view_height = shown.view_height;
        if let Some(at) = shown.cursor_char {
            self.cursor_char = at;
        }
        self.update_completion(shown.focused && shown.selection_empty, typed);

        // The gutter stays put while the code scrolls sideways, so it is drawn on top.
        let gutter = Rect::from_min_max(rect.min, pos2(rect.left() + gutter_width, rect.bottom()));
        let painter = ui.painter_at(gutter);
        painter.rect_filled(gutter, 0.0, chrome.code_bg);
        let caret_line = line_col(&self.draft, self.cursor_char).0 - 1;
        let mut line = 0usize;
        let mut first_row = true;
        for row in &shown.galley.rows {
            let y = shown.pos.y + row.pos.y;
            if first_row && y + row_height >= gutter.top() && y <= gutter.bottom() {
                let color = if line == caret_line {
                    chrome.gutter_active
                } else {
                    chrome.gutter
                };
                painter.text(
                    pos2(gutter.right() - 10.0, y),
                    egui::Align2::RIGHT_TOP,
                    (line + 1).to_string(),
                    font.clone(),
                    color,
                );
                if self.marks.contains(&(line + 1)) {
                    painter.circle_filled(
                        pos2(gutter.left() + 9.0, y + row_height / 2.0),
                        3.0,
                        ui.visuals().error_fg_color,
                    );
                }
            }
            if row.ends_with_newline {
                line += 1;
                first_row = true;
            } else {
                first_row = false;
            }
        }

        if minimap_width > 0.0 {
            let map = Rect::from_min_max(pos2(rect.right() - minimap_width, rect.top()), rect.max);
            self.minimap(
                ui,
                map,
                chrome,
                palette,
                shown.scroll_y,
                shown.view_height,
                row_height,
            );
        }
        self.completion_popup(ui, &shown);
        self.signature_popup(ui, &shown);
    }

    /// A scaled-down picture of the whole script; a click or a drag scrolls the code.
    #[allow(clippy::too_many_arguments)]
    fn minimap(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        chrome: &Chrome,
        palette: &Palette,
        scroll_y: f32,
        view_height: f32,
        row_height: f32,
    ) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, chrome.code_bg);
        painter.line_segment(
            [rect.left_top(), rect.left_bottom()],
            Stroke::new(1.0, chrome.border),
        );
        let text = self.draft.as_str();
        let mut starts = vec![0usize];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(at, _)| at + 1),
        );
        let top = rect.top() + 4.0;
        let left = rect.left() + 6.0;
        // Two points a line like TradingView, squeezed when the script is longer than the column.
        let line_px = ((rect.height() - 8.0) / starts.len() as f32).clamp(0.2, 2.0);
        let step = ((0.9 / line_px).ceil() as usize).max(1);
        let right = rect.right() - 2.0;
        let plain = rgba(palette.plain, 70);
        for (line, start) in starts.iter().enumerate().step_by(step) {
            let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
            let content = &text[*start..end.max(*start)];
            let trimmed = content.trim();
            if trimmed.is_empty() {
                continue;
            }
            let indent = content.len() - content.trim_start().len();
            let x = left + indent as f32 * MINIMAP_CHAR;
            let width = (trimmed.chars().count() as f32 * MINIMAP_CHAR).min(right - x);
            if width > 0.0 {
                let y = top + line as f32 * line_px;
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), vec2(width, (line_px * 0.7).max(0.8))),
                    0.0,
                    plain,
                );
            }
        }
        let spans = cached_spans(ui.ctx(), text);
        for (range, token) in spans.iter() {
            let line = starts.partition_point(|start| *start <= range.start) - 1;
            if line % step != 0 {
                continue;
            }
            let x = left + (range.start - starts[line]) as f32 * MINIMAP_CHAR;
            let width = (range.len() as f32 * MINIMAP_CHAR).min(right - x);
            if width > 0.0 {
                let y = top + line as f32 * line_px;
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), vec2(width, (line_px * 0.7).max(0.8))),
                    0.0,
                    rgba(palette.of(*token), 210),
                );
            }
        }
        // The part of the script the code field shows.
        let view_top = top + scroll_y / row_height * line_px;
        let view = Rect::from_min_size(
            pos2(rect.left() + 1.0, view_top),
            vec2(rect.width() - 1.0, view_height / row_height * line_px),
        )
        .intersect(rect);
        painter.rect_filled(view, 0.0, chrome.minimap_view);

        // A square on the right edge for every use of the word at the caret, as in TradingView.
        for range in self.occurrences() {
            let line = starts.partition_point(|start| *start <= range.start) - 1;
            let y = top + line as f32 * line_px;
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(rect.right() - 7.0, y),
                    vec2(5.0, (line_px * 1.5).max(4.0)),
                ),
                0.0,
                chrome.gutter,
            );
        }
        // A red square for every line the live check reports a problem on, as TradingView does.
        for line in &self.marks {
            let y = top + (line - 1) as f32 * line_px;
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(rect.right() - 13.0, y),
                    vec2(5.0, (line_px * 1.5).max(4.0)),
                ),
                0.0,
                chrome.minimap_problem,
            );
        }

        let response = ui.interact(rect, egui::Id::unique("pine-minimap"), Sense::click_and_drag());
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let line = (pointer.y - top) / line_px;
                self.pending_scroll = Some((line * row_height - view_height / 2.0).max(0.0));
                ui.ctx().request_repaint();
            }
        }
    }

    /// Tab indents by spaces and Enter keeps the indent, which the field would not do itself.
    fn edit_keys(&mut self, ctx: &egui::Context, id: egui::Id) {
        if self.completion.is_some() {
            let (up, down, enter, tab, escape) = ctx.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            });
            if escape {
                if let Some(completion) = self.completion.take() {
                    let prefix = self
                        .draft
                        .get(completion.range.start..byte_at(&self.draft, self.cursor_char))
                        .unwrap_or_default()
                        .to_owned();
                    self.completion_dismissed = Some((completion.range, prefix));
                }
                return;
            }
            if up || down {
                if let Some(completion) = &mut self.completion {
                    let count = completion.items.len();
                    if count > 0 {
                        let step = if down { 1 } else { count - 1 };
                        completion.selected = (completion.selected + step) % count;
                    }
                }
                return;
            }
            if enter || tab {
                let index = self
                    .completion
                    .as_ref()
                    .map_or(0, |completion| completion.selected);
                self.insert_completion(ctx, index);
                return;
            }
        }
        // `consume_key` ignores an extra Shift, so Shift+Tab has to be taken before Tab.
        let (shift_tab, tab, enter, comment) = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
                input.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                input.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash),
            )
        });
        if !tab && !shift_tab && !enter && !comment {
            return;
        }
        let Some(range) = egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range())
        else {
            return;
        };
        if comment || shift_tab || (tab && !range.is_empty()) {
            let edit = if comment {
                LineEdit::Comment
            } else if shift_tab {
                LineEdit::Outdent
            } else {
                LineEdit::Indent
            };
            let mapped = edit_lines(&mut self.draft, range, edit);
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(mapped));
            state.store(ctx, id);
            self.completion = None;
            self.refresh_problems();
            self.remember_draft(ctx);
            return;
        }
        let [start, _] = range.sorted_cursors();
        if tab {
            let column = line_col(&self.draft, start.index.into()).1 - 1;
            let spaces = 4 - column % 4;
            insert_text(ctx, id, &mut self.draft, &" ".repeat(spaces));
        } else {
            let indent = auto_indent(&self.draft, start.index.into());
            insert_text(ctx, id, &mut self.draft, &format!("\n{indent}"));
        }
    }

    /// The console of what the editor did, newest at the bottom.
    fn console_panel(&mut self, ui: &mut egui::Ui, chrome: &Chrome, height: f32) {
        if height <= 0.0 {
            return;
        }
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, chrome.code_bg);
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0, chrome.border),
        );
        let mut jump = None;
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 6.0))), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("pine-console")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for line in &self.console {
                        let color = match line.level {
                            Level::Info => chrome.console_text,
                            Level::Warn => ui.visuals().warn_fg_color,
                            Level::Error => ui.visuals().error_fg_color,
                        };
                        let text = egui::RichText::new(format!("{}  {}", line.time, line.text))
                            .color(color);
                        let named = line_named(&line.text);
                        let response = ui.add(egui::Label::new(text).sense(Sense::click()));
                        if response.clicked()
                            && let Some(at) = named
                        {
                            jump = Some(at - 1);
                        }
                        if named.is_some() {
                            response.on_hover_text("Go to the line");
                        }
                    }
                });
        });
        if let Some(line) = jump {
            self.pending_line = Some(line);
        }
    }

    /// The bottom bar: the console toggle, the saved version, the caret and the Pine version.
    fn status_bar(&mut self, ui: &mut egui::Ui, chrome: &Chrome) {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), STATUS_HEIGHT), Sense::hover());
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0, chrome.border),
        );
        let (line, column) = line_col(&self.draft, self.cursor_char);
        let saved = match self.current() {
            Some(script) => format!(
                "{} \u{b7} {}",
                script.version.max(1),
                local_time(script.updated, "%b %-d, %H:%M")
            ),
            None => "Unsaved".to_owned(),
        };
        let pine = format!("Pine Script\u{ae} v{}", pine_version(&self.draft));
        let text = |value: String| egui::RichText::new(value).size(12.0).color(chrome.muted);
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let toggle = ui
                    .add(
                        egui::Button::new(egui::RichText::new(">_").monospace())
                            .frame(false)
                            .selected(self.console_open),
                    )
                    .on_hover_text("Pine console");
                if toggle.clicked() {
                    self.console_open = !self.console_open;
                }
                if self.problems.is_empty() {
                    ui.label(text("No problems".to_owned()));
                } else {
                    let count = self.problems.len();
                    let label = format!("{count} problem{}", if count == 1 { "" } else { "s" });
                    let details = self
                        .problems
                        .iter()
                        .take(8)
                        .map(|problem| format!("line {}: {}", problem.line, problem.message))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let response = ui.add(
                        egui::Label::new(
                            egui::RichText::new(label)
                                .size(12.0)
                                .color(ui.visuals().error_fg_color),
                        )
                        .sense(Sense::click()),
                    );
                    if response.clicked()
                        && let Some(first) = self.problems.first()
                    {
                        self.pending_line = Some(first.line.saturating_sub(1));
                    }
                    response.on_hover_text(details);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(text(pine));
                    ui.add_space(8.0);
                    ui.label(text(format!("Line {line}, Col {column}")));
                    ui.add_space(8.0);
                    ui.label(text(saved));
                });
            },
        );
    }

    /// The "Open my script" dialog. Returns whether a script was deleted.
    fn open_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut dialog) = self.dialog.take() else {
            return false;
        };
        let mut keep = !ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let mut pick = None;
        let mut delete = None;
        let mut star = None;
        let query = dialog.query.to_lowercase();
        let mut order: Vec<usize> = (0..self.scripts.len())
            .filter(|at| self.scripts[*at].name.to_lowercase().contains(&query))
            .collect();
        order.sort_by(|a, b| {
            let (a, b) = (&self.scripts[*a], &self.scripts[*b]);
            b.starred
                .cmp(&a.starred)
                .then(b.updated.cmp(&a.updated))
                .then(a.name.cmp(&b.name))
        });
        egui::Window::new("Open my script")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([460.0, 520.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Open my script");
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
                let search = ui.add(
                    egui::TextEdit::singleline(&mut dialog.query)
                        .hint_text("Search")
                        .desired_width(f32::INFINITY),
                );
                if !dialog.focused {
                    search.request_focus();
                    dialog.focused = true;
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("SCRIPT NAME").small().weak());
                ui.separator();
                // A thin bar in its own column, so it neither covers the rows nor widens on
                // hover.
                let scroll = &mut ui.spacing_mut().scroll;
                scroll.bar_width = 3.0;
                scroll.floating_width = 3.0;
                scroll.floating_allocated_width = 3.0 + scroll.bar_inner_margin;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for at in &order {
                            let script = &self.scripts[*at];
                            ui.horizontal(|ui| {
                                let star_color = if script.starred {
                                    Color32::from_rgb(0xff, 0xb7, 0x4d)
                                } else {
                                    ui.visuals().weak_text_color()
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("\u{2605}").color(star_color),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Favourite")
                                    .clicked()
                                {
                                    star = Some(*at);
                                }
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        let name = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&script.name).strong(),
                                            )
                                            .sense(Sense::click())
                                            .truncate(),
                                        );
                                        if script.kind == ScriptKind::LuxAlgo {
                                            ui.label(
                                                egui::RichText::new("Vela")
                                                    .small()
                                                    .color(ui.visuals().hyperlink_color),
                                            );
                                        }
                                        if name.clicked() {
                                            pick = Some(*at);
                                        }
                                    });
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Version: {}.0 ({})",
                                            script.version.max(1),
                                            local_time(script.updated, "%d.%m.%Y %H:%M")
                                        ))
                                        .small()
                                        .weak(),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if dialog.confirm_delete == Some(*at) {
                                        let sure = egui::Button::new(
                                            egui::RichText::new("Delete?")
                                                .color(ui.visuals().error_fg_color),
                                        );
                                        if ui.add(sure).clicked() {
                                            delete = Some(*at);
                                        }
                                    } else if ui
                                        .add(egui::Button::new("\u{1F5D1}").frame(false))
                                        .on_hover_text("Delete script")
                                        .clicked()
                                    {
                                        dialog.confirm_delete = Some(*at);
                                    }
                                });
                            });
                            ui.add_space(2.0);
                        }
                        if order.is_empty() {
                            ui.label(egui::RichText::new("No scripts found").weak());
                        }
                    });
            });
        let mut changed = false;
        if let Some(at) = star {
            self.scripts[at].starred = !self.scripts[at].starred;
            self.save_state();
        }
        if let Some(at) = delete {
            changed |= self.delete_script(at);
            dialog.confirm_delete = None;
        }
        if let Some(at) = pick {
            self.select(at);
            keep = false;
        }
        if keep {
            self.dialog = Some(dialog);
        }
        changed
    }

    /// What the chart button offers: Add while the script is elsewhere, Update while it differs.
    fn chart_action(&self, on_chart: Option<SeriesId>) -> Option<ChartAction> {
        match on_chart {
            None => Some(ChartAction::Add),
            Some(_) => self.is_dirty().then_some(ChartAction::Update),
        }
    }

    /// Opens the stored script `at` in the editor, with the draft typed since its last save.
    fn select(&mut self, at: usize) {
        self.keep_draft();
        self.history = None;
        let Some(script) = self.scripts.get(at) else {
            return;
        };
        let name = script.name.clone();
        self.draft = if script.kind == ScriptKind::LuxAlgo {
            self.drafts.remove(&script.id);
            script.source.clone()
        } else {
            self.drafts
                .get(&script.id)
                .cloned()
                .unwrap_or_else(|| script.source.clone())
        };
        self.editing = Some(at);
        self.find.current = 0;
        self.completion = None;
        self.completion_dismissed = None;
        self.refresh_problems();
        self.log(Level::Info, format!("\"{name}\" opened"));
        self.recent.retain(|recent| recent != &name);
        self.recent.insert(0, name);
        self.recent.truncate(RECENT);
        self.save_state();
    }

    /// Moves the stored script `at` to the trash; returns whether there was one.
    fn delete_script(&mut self, at: usize) -> bool {
        let Some(script) = self.scripts.get(at).cloned() else {
            return false;
        };
        if let Err(error) = self.store.delete(script.id) {
            self.log(
                Level::Error,
                format!("Could not delete `{}`: {error}", script.name),
            );
            return false;
        }
        self.scripts.remove(at);
        self.drafts.remove(&script.id);
        self.history = None;
        match self.editing {
            Some(editing) if editing == at => {
                self.editing = None;
                self.draft.clear();
            }
            Some(editing) if editing > at => self.editing = Some(editing - 1),
            _ => {}
        }
        self.recent.retain(|name| name != &script.name);
        self.find.current = 0;
        self.completion = None;
        self.completion_dismissed = None;
        self.refresh_problems();
        self.log(Level::Info, format!("\"{}\" deleted", script.name));
        self.save_state();
        true
    }

    /// Stores the draft as a second script named after the first.
    fn make_copy(&mut self) -> bool {
        let Some(script) = self.current() else {
            return false;
        };
        let name = self.unique_name(&format!("{} (copy)", script.name), None);
        let source = script_with_title(&self.draft, &name);
        let id = match self
            .store
            .create(ScriptKind::from_source(&source), &name, &source)
        {
            Ok(id) => id,
            Err(error) => {
                self.log(Level::Error, format!("Could not store `{name}`: {error}"));
                return false;
            }
        };
        self.scripts.push(SavedScript {
            id,
            kind: ScriptKind::from_source(&source),
            name: name.clone(),
            source: source.clone(),
            version: 1,
            updated: unix_now(),
            starred: false,
        });
        self.editing = Some(self.scripts.len() - 1);
        self.draft = source;
        self.find.current = 0;
        self.completion = None;
        self.completion_dismissed = None;
        self.refresh_problems();
        self.log(Level::Info, format!("\"{name}\" created"));
        true
    }

    /// Renames the draft's script and stores the result when it is a saved one.
    fn commit_rename(&mut self) -> bool {
        self.renaming = false;
        if self
            .current()
            .is_some_and(|script| script.kind == ScriptKind::LuxAlgo)
        {
            return false;
        }
        let name = self.rename_draft.trim().to_owned();
        if name.is_empty() {
            return false;
        }
        self.draft = script_with_title(&self.draft, &name);
        if self.current().is_some() {
            self.apply()
        } else {
            self.refresh_problems();
            false
        }
    }

    /// Compiles the draft, stores it and hands the result to the chart.
    fn add_to_chart(&mut self, replace: Option<SeriesId>) -> bool {
        if !self.apply() {
            return false;
        }
        let Some(script) = self.current() else {
            return false;
        };
        let Ok(study) = PineStudy::new(&script.source) else {
            return false;
        };
        let mut study = study;
        study.set_context(self.ctx.clone());
        self.pending = Some(ChartPush {
            replace,
            caption: (script.kind == ScriptKind::LuxAlgo).then(|| "Vela".to_owned()),
            indicator: Box::new(study),
        });
        true
    }

    /// Adds a script fetched from the LuxAlgo Library: stores it under `luxalgo/`, opens it in
    /// the read-only editor and hands it to the chart with the Vela caption. Returns whether the
    /// editor changed, so the host rebuilds its factory.
    pub fn add_library_script(&mut self, title: &str, source: &str) -> bool {
        // shortcut: a catalog title that collides with a user script gets a `(2)` suffix, so
        // adding the same colliding indicator twice stores two copies; catalog titles are unique.
        let at = match self.scripts.iter().position(|script| {
            script.kind == ScriptKind::LuxAlgo && (script.name == title || script.source == source)
        }) {
            Some(at) => at,
            None => {
                let name = self.unique_name(title, None);
                let source = if name == title {
                    source.to_owned()
                } else {
                    script_with_title(source, &name)
                };
                let id = match self.store.create(ScriptKind::LuxAlgo, &name, &source) {
                    Ok(id) => id,
                    Err(error) => {
                        self.log(Level::Error, format!("Could not store `{name}`: {error}"));
                        return false;
                    }
                };
                self.scripts.push(SavedScript {
                    id,
                    kind: ScriptKind::LuxAlgo,
                    name,
                    source,
                    version: 1,
                    updated: unix_now(),
                    starred: false,
                });
                self.scripts.len() - 1
            }
        };
        self.select(at);
        let Some(script) = self.scripts.get(at) else {
            return false;
        };
        let mut study = match PineStudy::new(&script.source) {
            Ok(study) => study,
            Err(error) => {
                self.log(Level::Error, error);
                return false;
            }
        };
        study.set_context(self.ctx.clone());
        self.pending = Some(ChartPush {
            replace: None,
            caption: Some("Vela".to_owned()),
            indicator: Box::new(study),
        });
        true
    }

    /// Compiles the draft, stores it and reports what it could not run.
    fn apply(&mut self) -> bool {
        self.refresh_problems();
        let study = match PineStudy::new(&self.draft) {
            Ok(study) => study,
            Err(error) => {
                self.log(Level::Error, error);
                return false;
            }
        };
        let name = self.unique_name(study.name(), self.editing);
        let editing = self
            .editing
            .and_then(|at| self.scripts.get(at).map(|script| (at, script.id, script.name.clone())));
        let stored;
        match editing {
            Some((at, id, old_name)) => {
                // The store snapshots only a changed source, and reports the new version.
                let version = match self.store.save(id, &self.draft, None) {
                    Ok(Some(version)) => version,
                    Ok(None) => self.scripts[at].version,
                    Err(error) => {
                        self.log(Level::Error, format!("Could not save `{name}`: {error}"));
                        return false;
                    }
                };
                // The `.pine` file is named after the script, so a new title moves it.
                if old_name != name
                    && let Err(error) = self.store.rename(id, &name)
                {
                    self.log(
                        Level::Error,
                        format!("Could not rename `{old_name}`: {error}"),
                    );
                    return false;
                }
                let previous = &mut self.scripts[at];
                let updated = if previous.version == version {
                    previous.updated
                } else {
                    unix_now()
                };
                *previous = SavedScript {
                    id,
                    kind: previous.kind,
                    name: name.clone(),
                    source: self.draft.clone(),
                    version,
                    updated,
                    starred: previous.starred,
                };
                stored = Some(id);
            }
            None => match self
                .store
                .create(ScriptKind::from_source(&self.draft), &name, &self.draft)
            {
                Ok(id) => {
                    self.scripts.push(SavedScript {
                        id,
                        kind: ScriptKind::from_source(&self.draft),
                        name: name.clone(),
                        source: self.draft.clone(),
                        version: 1,
                        updated: unix_now(),
                        starred: false,
                    });
                    self.editing = Some(self.scripts.len() - 1);
                    stored = Some(id);
                }
                Err(error) => {
                    self.log(Level::Error, format!("Could not store `{name}`: {error}"));
                    return false;
                }
            },
        }
        // The stored source now matches the draft, so it no longer needs keeping.
        if let Some(id) = stored {
            self.drafts.remove(&id);
            self.save_state();
        }
        let mut reported = false;
        for note in study.diagnostics() {
            self.log(Level::Warn, format!("line {}: {}", note.line, note.message));
            reported = true;
        }
        if !reported {
            self.log(Level::Info, format!("`{name}` compiled"));
        }
        true
    }

    /// `name` with a copy number that no script other than `keep` already uses.
    fn unique_name(&self, name: &str, keep: Option<usize>) -> String {
        let taken = |candidate: &str| {
            self.scripts
                .iter()
                .enumerate()
                .any(|(at, script)| Some(at) != keep && script.name == candidate)
        };
        let mut candidate = name.to_owned();
        let mut copy = 2;
        while taken(&candidate) {
            candidate = format!("{name} ({copy})");
            copy += 1;
        }
        candidate
    }

    /// Adds the `.pine` files the user picks.
    fn import(&mut self) -> bool {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Pine script", &["pine"])
            .pick_files()
        else {
            return false;
        };
        let mut added = 0;
        for path in paths {
            let source = match std::fs::read_to_string(&path) {
                Ok(source) => source,
                Err(error) => {
                    self.log(
                        Level::Error,
                        format!("Could not read {}: {error}", path.display()),
                    );
                    continue;
                }
            };
            // A file that does not compile yet still opens, named after the file.
            let name = PineStudy::new(&source)
                .map(|study| study.name().to_owned())
                .unwrap_or_else(|_| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Imported script")
                        .to_owned()
                });
            let name = self.unique_name(&name, None);
            match self
                .store
                .create(ScriptKind::from_source(&source), &name, &source)
            {
                Ok(id) => {
                    self.scripts.push(SavedScript {
                        id,
                        kind: ScriptKind::from_source(&source),
                        name,
                        source,
                        version: 1,
                        updated: unix_now(),
                        starred: false,
                    });
                    added += 1;
                }
                Err(error) => self.log(
                    Level::Error,
                    format!("Could not store {}: {error}", path.display()),
                ),
            }
        }
        if added > 0 {
            self.log(Level::Info, format!("Scripts imported: {added}"));
        }
        added > 0
    }

    /// Writes the draft to the `.pine` file the user picks.
    fn export(&mut self) {
        let name = self
            .current()
            .map_or("script", |script| script.name.as_str());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Pine script", &["pine"])
            .set_file_name(pine_file_name(name))
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_some() {
            path
        } else {
            path.with_extension("pine")
        };
        match std::fs::write(&path, &self.draft) {
            Ok(()) => self.log(Level::Info, format!("Exported to {}", path.display())),
            Err(error) => self.log(
                Level::Error,
                format!("Could not write {}: {error}", path.display()),
            ),
        }
    }

    fn log(&mut self, level: Level, text: impl Into<String>) {
        self.console.push(ConsoleLine {
            time: chrono::Local::now().format("%-I:%M:%S %p").to_string(),
            text: text.into(),
            level,
        });
        if self.console.len() > 300 {
            self.console.drain(..100);
        }
    }

    /// Writes the pin, the recent list and the stars, so the editor opens the way it was left.
    fn save_state(&self) {
        if self.state_path.as_os_str().is_empty() {
            return;
        }
        let state = EditorState {
            pinned: self.pinned,
            recent: self.recent.clone(),
            starred: self
                .scripts
                .iter()
                .filter(|script| script.starred)
                .map(|script| script.id)
                .collect(),
            drafts: self.drafts.clone(),
        };
        let json = match serde_json::to_vec_pretty(&state) {
            Ok(json) => json,
            Err(error) => {
                eprintln!("Pine editor state: {error}");
                return;
            }
        };
        if let Some(parent) = self
            .state_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            eprintln!("Pine editor state: {error}");
            return;
        }
        if let Err(error) = std::fs::write(&self.state_path, json) {
            eprintln!("Pine editor state: {error}");
        }
    }
}

/// A menu entry with an optional shortcut at its right; closes the menu when clicked.
fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    let clicked = ui.add_enabled(enabled, button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A menu entry with a leading icon, as TradingView's script menu.
fn icon_item(ui: &mut egui::Ui, icon: &Icon, label: &str, shortcut: &str, enabled: bool) -> bool {
    let image = icon.as_image_tinted(vec2(14.0, 14.0), ui.visuals().text_color());
    let mut button = egui::Button::image_and_text(image, label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    let clicked = ui.add_enabled(enabled, button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// The chevron at the right edge of the script name button.
fn paint_chevron(ui: &egui::Ui, rect: Rect) {
    let center = pos2(rect.right() - 12.0, rect.center().y + 0.5);
    let stroke = Stroke::new(1.4, ui.visuals().text_color());
    let painter = ui.painter();
    painter.line_segment(
        [center + vec2(-3.5, -2.0), center + vec2(0.0, 2.0)],
        stroke,
    );
    painter.line_segment([center + vec2(0.0, 2.0), center + vec2(3.5, -2.0)], stroke);
}

/// The spans of `text`, kept for as long as the text does not change.
#[derive(Clone)]
struct SpanCache {
    hash: u64,
    spans: Arc<Vec<(Range<usize>, Token)>>,
}

fn cached_spans(ctx: &egui::Context, text: &str) -> Arc<Vec<(Range<usize>, Token)>> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    let hash = hasher.finish();
    let id = egui::Id::unique("pine-span-cache");
    if let Some(cache) = ctx.data(|data| data.get_temp::<SpanCache>(id))
        && cache.hash == hash
    {
        return cache.spans;
    }
    let spans = Arc::new(syntax::tokenize(text));
    ctx.data_mut(|data| {
        data.insert_temp(
            id,
            SpanCache {
                hash,
                spans: spans.clone(),
            },
        )
    });
    spans
}

/// The highlighted layout of `text`, in TradingView's colours, with `highlights` painted behind
/// the matching pieces; it never wraps.
fn pine_layout_job(
    ui: &egui::Ui,
    text: &str,
    spans: &[(Range<usize>, Token)],
    palette: &Palette,
    highlights: &[(Range<usize>, Color32)],
) -> egui::text::LayoutJob {
    let font = TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let format = |color: [u8; 3], background: Color32| egui::TextFormat {
        font_id: font.clone(),
        color: rgba(color, 255),
        background,
        ..Default::default()
    };
    // Every token and highlight boundary is a place where the colour or the background changes.
    let mut cuts = Vec::with_capacity(spans.len() * 2 + highlights.len() * 2 + 2);
    cuts.push(0);
    cuts.push(text.len());
    for (range, _) in spans {
        cuts.push(range.start.min(text.len()));
        cuts.push(range.end.min(text.len()));
    }
    for (range, _) in highlights {
        cuts.push(range.start.min(text.len()));
        cuts.push(range.end.min(text.len()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut span_at = 0;
    let mut highlight_at = 0;
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        while span_at < spans.len() && spans[span_at].0.end <= start {
            span_at += 1;
        }
        let color = spans
            .get(span_at)
            .filter(|(range, _)| range.start <= start && end <= range.end)
            .map_or(palette.plain, |(_, token)| palette.of(*token));
        while highlight_at < highlights.len() && highlights[highlight_at].0.end <= start {
            highlight_at += 1;
        }
        let mut background = Color32::TRANSPARENT;
        let mut at = highlight_at;
        while at < highlights.len() && highlights[at].0.start < end {
            let (range, color) = &highlights[at];
            if range.start <= start && end <= range.end {
                background = *color;
            }
            at += 1;
        }
        job.append(&text[start..end], 0.0, format(color, background));
    }
    job
}

fn rgba(color: [u8; 3], alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color[0], color[1], color[2], alpha)
}

/// The byte offset of character `index` in `text`, or its length past the end.
fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// The 1-based line and column of the character `index`.
fn line_col(text: &str, index: usize) -> (usize, usize) {
    let (mut line, mut column) = (1, 1);
    for (at, character) in text.chars().enumerate() {
        if at == index {
            break;
        }
        if character == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

/// The indent a new line after character `index` starts with: the current line's, and one level
/// deeper after `=>` or a line that opens a block.
fn auto_indent(text: &str, index: usize) -> String {
    let before = &text[..byte_at(text, index)];
    let line = before.rsplit('\n').next().unwrap_or_default();
    let mut indent: String = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let trimmed = line.trim();
    let first = trimmed
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .unwrap_or_default();
    let opens = !trimmed.starts_with("//")
        && (trimmed.ends_with("=>") || matches!(first, "if" | "for" | "while" | "switch" | "else"));
    if opens {
        indent.push_str("    ");
    }
    indent
}

/// How the line keys change every line a selection touches.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEdit {
    Indent,
    Outdent,
    Comment,
}

/// Indents, outdents or toggles the comment of every line the selection touches, as TradingView
/// does, and returns the selection mapped onto the new text.
fn edit_lines(
    text: &mut String,
    range: egui::text::CCursorRange,
    edit: LineEdit,
) -> egui::text::CCursorRange {
    let [start, end] = range.sorted_cursors();
    let (start, end) = (
        byte_at(text, start.index.into()),
        byte_at(text, end.index.into()),
    );
    let first = text[..start].rfind('\n').map_or(0, |at| at + 1);
    // A selection that ends right after a newline does not reach the line below it.
    let before_end = if text[..end].ends_with('\n') {
        &text[..end - 1]
    } else {
        &text[..end]
    };
    let last = before_end.rfind('\n').map_or(0, |at| at + 1);
    let mut starts = vec![first];
    loop {
        let at = *starts.last().expect("the first line is in the list");
        if at >= last {
            break;
        }
        match text[at..].find('\n') {
            Some(next) => starts.push(at + next + 1),
            None => break,
        }
    }
    let line_of = |at: usize| text[at..].split('\n').next().unwrap_or_default();
    let commented = starts.iter().all(|at| {
        let line = line_of(*at);
        line.trim().is_empty() || line.trim_start().starts_with("//")
    });
    let mut changes: Vec<(usize, usize, &'static str)> = Vec::new();
    for at in &starts {
        let line = line_of(*at);
        match edit {
            LineEdit::Indent => changes.push((*at, 0, "    ")),
            LineEdit::Outdent => {
                let removed = if line.starts_with('\t') {
                    1
                } else {
                    line.chars().take_while(|c| *c == ' ').count().min(4)
                };
                if removed > 0 {
                    changes.push((*at, removed, ""));
                }
            }
            LineEdit::Comment => {
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                let body = &line[indent..];
                if commented {
                    let removed = if body.starts_with("// ") { 3 } else { 2 };
                    if body.starts_with("//") {
                        changes.push((*at + indent, removed, ""));
                    }
                } else {
                    changes.push((*at + indent, 0, "// "));
                }
            }
        }
    }
    let start = shift_position(start, &changes);
    let end = shift_position(end, &changes);
    for (at, removed, inserted) in changes.iter().rev() {
        text.replace_range(*at..*at + removed, inserted);
    }
    egui::text::CCursorRange::two(
        egui::text::CCursor::new(text[..start].chars().count()),
        egui::text::CCursor::new(text[..end].chars().count()),
    )
}

/// Where `position` of the old text lands once `changes` are applied: insertions push it right,
/// removals pull it left, and a position inside a removal sits at the inserted text.
fn shift_position(position: usize, changes: &[(usize, usize, &'static str)]) -> usize {
    let mut shift = 0i64;
    for (at, removed, inserted) in changes {
        if position >= at + removed {
            shift += inserted.len() as i64 - *removed as i64;
        } else if position > *at {
            return (*at as i64 + shift + inserted.len() as i64) as usize;
        } else {
            break;
        }
    }
    (position as i64 + shift) as usize
}

/// Replaces the selection of the field `id` with `insert` and puts the caret after it.
fn insert_text(ctx: &egui::Context, id: egui::Id, text: &mut String, insert: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let range = state.cursor.char_range().unwrap_or_else(|| {
        egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))
    });
    let [start, end] = range.sorted_cursors();
    text.replace_range(
        byte_at(text, start.index.into())..byte_at(text, end.index.into()),
        insert,
    );
    let caret = egui::text::CCursor::new(start.index + insert.chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(caret)));
    state.store(ctx, id);
}

/// Replaces the byte range `range` of `text` with `insert` and puts the caret `caret` characters
/// after the start of the range, so a call's parentheses can hold it.
fn replace_range(
    ctx: &egui::Context,
    id: egui::Id,
    text: &mut String,
    range: Range<usize>,
    insert: &str,
    caret: usize,
) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    text.replace_range(range.clone(), insert);
    let caret = egui::text::CCursor::new(text[..range.start].chars().count() + caret);
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(caret)));
    state.store(ctx, id);
}

/// The 1-based line a console entry names, as in `line 42: unexpected token`.
fn line_named(text: &str) -> Option<usize> {
    let rest = text.split("line ").nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|line| *line > 0)
}

/// The Pine version a script declares, or 6.
fn pine_version(source: &str) -> u32 {
    source
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("//@version=")
                .and_then(|version| version.trim().parse().ok())
        })
        .unwrap_or(6)
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `seconds` since the epoch as local time in `format`, or a dash when unknown.
fn local_time(seconds: i64, format: &str) -> String {
    if seconds == 0 {
        return "\u{2014}".to_owned();
    }
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format(format)
                .to_string()
        })
        .unwrap_or_else(|| "\u{2014}".to_owned())
}

/// `source` with the title of its `indicator`/`study` call set to `name`.
fn script_with_title(source: &str, name: &str) -> String {
    let Some(call) = TITLE.captures(source) else {
        return source.to_owned();
    };
    let prefix = call.get(1).expect("group one is the call").end();
    let end = call.get(0).expect("the whole match").end();
    let mut text = String::with_capacity(source.len() + name.len());
    text.push_str(&source[..prefix]);
    text.push('"');
    text.push_str(&name.replace('"', ""));
    text.push('"');
    text.push_str(&source[end..]);
    text
}

/// The `indicator`/`study`/`strategy` call up to its title, which group one ends before. The
/// title is either the first positional argument or a leading `title =`.
static TITLE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r#"(?m)^([ \t]*(?:indicator|study|strategy)[ \t]*\([ \t]*(?:title[ \t]*=[ \t]*)?)(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')"#,
    )
    .expect("the title pattern is valid")
});

/// `name` as a file name that ends in `.pine`.
fn pine_file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.pine", safe.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An editor over memory with the given `(name, source)` scripts, the first selected.
    fn editor(scripts: &[(&str, &str)]) -> PineScripts {
        let mut pine = PineScripts::default();
        for (name, source) in scripts {
            let id = pine
                .store
                .create(ScriptKind::from_source(source), name, source)
                .expect("stored");
            pine.scripts.push(SavedScript {
                id,
                kind: ScriptKind::from_source(source),
                name: (*name).to_owned(),
                source: (*source).to_owned(),
                version: 1,
                updated: 0,
                starred: false,
            });
        }
        pine.draft = pine
            .scripts
            .first()
            .map_or_else(String::new, |script| script.source.clone());
        pine.editing = (!pine.scripts.is_empty()).then_some(0);
        pine
    }

    /// A typed draft survives selecting another script and coming back, and the name shows it as
    /// edited until the store has it.
    #[test]
    fn switching_scripts_keeps_the_typed_draft() {
        let first = "//@version=6\nindicator(\"One\")\nplot(close)\n";
        let second = "//@version=6\nindicator(\"Two\")\nplot(open)\n";
        let mut pine = editor(&[("One", first), ("Two", second)]);
        pine.draft.push_str("plot(high)\n");
        assert!(pine.is_dirty());
        pine.select(1);
        assert!(!pine.is_dirty(), "the second script is untouched");
        pine.select(0);
        assert!(pine.draft.ends_with("plot(high)\n"));
        assert!(pine.is_dirty());
    }

    /// A library script is stored apart from the user's, opened read-only and captioned Vela.
    #[test]
    fn a_library_script_is_stored_apart_and_marked_vela() {
        let source = "//@version=6\nindicator(\"Vela Test\")\nplot(close)\n";
        let mut pine = PineScripts::default();
        assert!(pine.add_library_script("Vela Test", source));
        assert_eq!(pine.current().map(|script| script.kind), Some(ScriptKind::LuxAlgo));
        assert_eq!(
            pine.store
                .list(Some(ScriptKind::LuxAlgo))
                .expect("listed")
                .len(),
            1
        );
        let push = pine.take_chart_push().expect("pushed");
        assert_eq!(push.caption.as_deref(), Some("Vela"));
        assert_eq!(push.indicator.name(), "Vela Test");
        // Typing into a library script leaves it unchanged: Make a copy is the way to edit it.
        pine.draft.push_str("plot(high)\n");
        assert!(!pine.is_dirty());
    }

    /// The drafts the state holds survive a write and a read, and a state file from before them
    /// still loads.
    #[test]
    fn saved_drafts_come_back_with_the_state() {
        let id = ScriptId::nil();
        let mut state = EditorState::default();
        state.drafts.insert(id, "plot(close)".to_owned());
        let json = serde_json::to_string(&state).expect("written");
        let back: EditorState = serde_json::from_str(&json).expect("read");
        assert_eq!(
            back.drafts.get(&id).map(String::as_str),
            Some("plot(close)")
        );
        let old: EditorState =
            serde_json::from_str("{\"pinned\":true,\"recent\":[],\"starred\":[]}").expect("old");
        assert!(old.drafts.is_empty());
    }

    /// A docked editor takes its width before the terminal draws, a floating one takes none.
    #[test]
    fn a_pinned_editor_claims_the_width_before_the_terminal() {        for pinned in [false, true] {
            let ctx = egui::Context::default();
            let screen =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1200.0, 800.0));
            let mut pine = PineScripts {
                open: true,
                pinned,
                ..PineScripts::default()
            };
            let mut width = screen.width();
            for _ in 0..2 {
                // The test paints no glyphs to a screen, so the frame's texture deltas are dropped
                // on purpose; epaint panics at a bare drop.
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        pine.show(ui, None);
                        width = ui.available_rect_before_wrap().width();
                    },
                )
                .drop_without_applying_deltas();
            }
            if pinned {
                assert!(width < screen.width() - 300.0, "{width}");
            } else {
                assert_eq!(width, screen.width());
            }
        }
    }

    /// The floating window takes its colours from the app's theme, not from the system's
    /// appearance: a dark app on a light system gets the dark editor.
    #[test]
    fn a_floating_editor_follows_the_app_theme_not_the_system() {
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Light);
        egui_charts::theme::apply_to_egui(&ctx, &egui_charts::theme::Theme::dark());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1200.0, 800.0));
        let mut pine = PineScripts {
            open: true,
            ..PineScripts::default()
        };
        // The window's first frames fade in; the last one paints it opaque.
        let mut frames = Vec::new();
        for frame in 0..8 {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(frame as f64 * 0.25),
                    ..Default::default()
                },
                |ctx| {
                    ctx.root_ui(|ui| pine.show(ui, None));
                },
            );
            output.textures_delta.clear();
            frames = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some((rect.fill, rect.stroke.color)),
                    _ => None,
                })
                .collect();
        }
        // The code background and the window border of the editor's dark chrome.
        let (code_bg, border) = (
            egui::Color32::from_rgb(0x00, 0x00, 0x00),
            egui::Color32::from_rgb(0x22, 0x22, 0x22),
        );
        assert!(
            frames.iter().any(|frame| *frame == (code_bg, border)),
            "the floating editor paints the dark chrome, not {frames:?}"
        );
    }

    /// The chart offers Add until the script is there, and Update only while it differs.
    #[test]
    fn the_chart_button_follows_the_edited_script() {
        let mut pine = editor(&[("T", "indicator(\"T\")\nplot(close)")]);
        assert_eq!(pine.chart_action(None), Some(ChartAction::Add));
        assert_eq!(pine.chart_action(Some(SeriesId(7))), None);
        pine.draft.push_str("\nplot(open)");
        assert_eq!(
            pine.chart_action(Some(SeriesId(7))),
            Some(ChartAction::Update)
        );
    }

    /// The live check puts the parser's line among the error marks.
    #[test]
    fn the_live_check_marks_the_line_the_parser_reports() {
        let mut pine = editor(&[("T", "indicator(\"T\")\nplot(close)\n")]);
        assert!(pine.problems.is_empty());
        pine.draft = "indicator(\"T\")\nplot(close\n".to_owned();
        pine.refresh_problems();
        assert!(!pine.problems.is_empty());
        assert!(pine.marks.contains(&pine.problems[0].line));
    }

    /// The minimap band over the visible part of the script must read as a band in both themes,
    /// not vanish into the code colour as white-on-white did.
    #[test]
    fn the_minimap_band_stands_out_in_both_themes() {
        for dark in [true, false] {
            let chrome = Chrome::new(dark);
            let bg = chrome.code_bg;
            let band = chrome.minimap_view;
            // `Color32` is premultiplied, so a channel already carries its own alpha.
            let alpha = band.a() as i32;
            let blended = band.r() as i32 + bg.r() as i32 * (255 - alpha) / 255;
            let diff = (blended - bg.r() as i32).abs();
            assert!(diff >= 24, "dark={dark}: the band differs by {diff}");
        }
    }

    /// The word at the caret highlights its other uses until the find bar takes over.
    #[test]
    fn the_uses_of_the_word_at_the_caret_are_highlighted_until_find_opens() {
        let source = "indicator(\"T\")\nvalue = close + close\nplot(value)";
        let mut pine = editor(&[("T", source)]);
        pine.cursor_char = source.find("close").expect("the source holds the word");
        let chrome = Chrome::new(true);
        assert_eq!(pine.highlights(&chrome).len(), 2);
        pine.find.open = true;
        pine.find.query = "close".to_owned();
        assert_eq!(pine.highlights(&chrome).len(), 2);
    }

    /// The minimap marks every use of the word at the caret; a lone use, a keyword and an open
    /// find bar mark nothing.
    #[test]
    fn the_minimap_marks_every_use_of_the_word_at_the_caret() {
        let source = "indicator(\"T\")\nvalue = close + close\nplot(value)\nplot(value)";
        let mut pine = editor(&[("T", source)]);
        pine.cursor_char = source.find("close").expect("the source holds the word");
        assert_eq!(pine.occurrences().len(), 2);
        pine.cursor_char = source.find("indicator").expect("the source holds the call");
        assert!(pine.occurrences().is_empty(), "a single use is not marked");
        pine.cursor_char = source.find("close").expect("the source holds the word");
        pine.find.open = true;
        assert!(pine.occurrences().is_empty(), "find owns the highlights");
    }

    /// A script added from the study list runs on a thread of its own, not in the frame that
    /// adds it: the factory is built before the editor is ever opened.
    #[test]
    fn a_script_from_the_study_list_runs_off_the_frame() {
        let mut pine = editor(&[("T", "//@version=6\nindicator(\"T\")\nplot(close)\n")]);
        pine.attach(&egui::Context::default());
        let mut study = pine.factory().create("T").unwrap();
        let bars: Vec<_> = (0..1200)
            .map(|at| {
                egui_charts::model::Bar::new(
                    chrono::DateTime::UNIX_EPOCH + chrono::Duration::minutes(at),
                    1.0,
                    2.0,
                    0.5,
                    1.5,
                    10.0,
                )
            })
            .collect();
        study.update_data(&bars, 0, &[]);
        assert!(
            study.values().is_empty(),
            "the run still happens in the frame that adds the study"
        );
    }

    /// Renaming rewrites the title the indicator call gives the script.
    #[test]
    fn renaming_rewrites_the_indicator_title() {
        assert_eq!(
            script_with_title(
                "//@version=6\nindicator(\"Old\", overlay=true)\nplot(close)",
                "New"
            ),
            "//@version=6\nindicator(\"New\", overlay=true)\nplot(close)"
        );
        // A named title, as the sessions script writes it, is rewritten in place.
        assert_eq!(
            script_with_title(
                "//@version=6\nindicator(title = \"Old\", overlay=true)\nplot(close)",
                "New"
            ),
            "//@version=6\nindicator(title = \"New\", overlay=true)\nplot(close)"
        );
        assert_eq!(
            script_with_title("strategy(\"Old\", overlay = true)", "New"),
            "strategy(\"New\", overlay = true)"
        );
        // A script without an indicator call keeps its source.
        assert_eq!(script_with_title("plot(close)", "New"), "plot(close)");
    }

    /// Renaming a script whose declaration names its title stores the new name.
    #[test]
    fn renaming_a_named_title_script_stores_the_new_name() {
        let source = "//@version=6\nindicator(title = \"Old\", overlay = true)\nplot(close)";
        let mut pine = editor(&[("Old", source)]);
        pine.rename_draft = "New".to_owned();
        assert!(pine.commit_rename());
        assert_eq!(pine.scripts[0].name, "New");
        assert_eq!(pine.store.load(pine.scripts[0].id).unwrap().meta.title, "New");
        assert!(
            pine.draft
                .contains("indicator(title = \"New\", overlay = true)")
        );
    }

    /// Create new stores the script at once, under a title no other script holds.
    #[test]
    fn creating_a_script_stores_it_under_a_free_title() {
        let mut pine = editor(&[]);
        assert!(pine.run_action(Some(MenuAction::New(NewKind::Indicator)), None));
        assert_eq!(pine.scripts.len(), 1);
        assert_eq!(pine.editing, Some(0));
        assert_eq!(pine.scripts[0].name, "My script");
        assert_eq!(pine.draft, pine.scripts[0].source);
        assert_eq!(pine.store.list(None).unwrap().len(), 1);

        assert!(pine.run_action(Some(MenuAction::New(NewKind::Indicator)), None));
        assert_eq!(pine.scripts.len(), 2);
        assert_eq!(pine.scripts[1].name, "My script (2)");
        assert!(pine.draft.contains(r#"indicator("My script (2)")"#));
        assert_eq!(pine.store.list(None).unwrap().len(), 2);
    }

    /// Saving, renaming and deleting go through the store, so a restart keeps what the editor
    /// shows.
    #[test]
    fn the_editor_keeps_its_scripts_in_the_store() {
        let mut pine = editor(&[]);
        pine.draft = "indicator(\"Fresh\")\nplot(close)".to_owned();
        assert!(pine.apply());
        assert_eq!(pine.scripts.len(), 1);
        let id = pine.scripts[0].id;
        assert_eq!(pine.scripts[0].version, 1);
        assert_eq!(pine.store.load(id).unwrap().source, pine.draft);
        // An unchanged save is not a new version; an edited one is.
        assert!(pine.apply());
        assert_eq!(pine.scripts[0].version, 1);
        assert_eq!(pine.store.history(id).unwrap().len(), 1);
        pine.draft.push_str("\nplot(open)");
        assert!(pine.apply());
        assert_eq!(pine.scripts[0].version, 2);
        assert_eq!(pine.store.history(id).unwrap().len(), 2);
        assert_eq!(pine.store.load(id).unwrap().source, pine.draft);

        pine.rename_draft = "Renamed".to_owned();
        assert!(pine.commit_rename());
        assert_eq!(pine.scripts[0].name, "Renamed");
        assert_eq!(pine.store.load(id).unwrap().meta.title, "Renamed");

        assert!(pine.delete_script(0));
        assert!(pine.scripts.is_empty());
        assert!(pine.store.list(None).unwrap().is_empty());
    }

    /// The caret position the status bar shows counts lines and columns from one.
    #[test]
    fn the_caret_is_reported_from_one() {
        assert_eq!(line_col("ab\ncd", 0), (1, 1));
        assert_eq!(line_col("ab\ncd", 2), (1, 3));
        assert_eq!(line_col("ab\ncd", 4), (2, 2));
        // Characters, not bytes.
        assert_eq!(line_col("é\nx", 3), (2, 2));
    }

    /// Enter keeps the indent of its line and opens a level after `=>` and block keywords.
    #[test]
    fn enter_keeps_and_opens_the_indent() {
        assert_eq!(auto_indent("    x = 1", 9), "    ");
        assert_eq!(auto_indent("f(a) =>", 7), "    ");
        assert_eq!(auto_indent("if close > open", 15), "    ");
        assert_eq!(auto_indent("    // if x", 10), "    ");
        // The caret in the middle of a line looks at the text before it only.
        assert_eq!(auto_indent("if a\nplot(close)", 4), "    ");
    }

    /// Tab indents every line of a selection, Shift+Tab takes up to four spaces back, and Ctrl+/
    /// toggles the comment of the block, keeping the selection on the same text.
    #[test]
    fn the_line_keys_work_on_a_selection() {
        let select = |from: usize, to: usize| {
            egui::text::CCursorRange::two(
                egui::text::CCursor::new(from),
                egui::text::CCursor::new(to),
            )
        };
        let mut text = "a\n  b\n".to_owned();
        let range = edit_lines(&mut text, select(0, 5), LineEdit::Indent);
        assert_eq!(text, "    a\n      b\n");
        assert_eq!((range.secondary.index.0, range.primary.index.0), (4, 13));
        let range = edit_lines(&mut text, range, LineEdit::Outdent);
        assert_eq!(text, "a\n  b\n");
        assert_eq!((range.secondary.index.0, range.primary.index.0), (0, 5));
        // Shift+Tab stops at the start of the line, and a tab counts as one level.
        let tag = edit_lines(&mut text, select(1, 1), LineEdit::Outdent);
        assert_eq!((text.as_str(), tag.secondary.index.0), ("a\n  b\n", 1));
        text = "\tplot(close)".to_owned();
        edit_lines(&mut text, select(0, 0), LineEdit::Outdent);
        assert_eq!(text, "plot(close)");
        let mut text = "a\n  b\n".to_owned();
        let range = edit_lines(&mut text, select(0, 5), LineEdit::Comment);
        assert_eq!(text, "// a\n  // b\n");
        assert_eq!((range.secondary.index.0, range.primary.index.0), (3, 11));
        let range = edit_lines(&mut text, range, LineEdit::Comment);
        assert_eq!(text, "a\n  b\n");
        assert_eq!((range.secondary.index.0, range.primary.index.0), (0, 5));
        // A selection that ends right after a newline does not reach the line below.
        let mut text = "a\nb\n".to_owned();
        edit_lines(&mut text, select(2, 4), LineEdit::Indent);
        assert_eq!(text, "a\n    b\n");
    }

    /// A console entry or a problem that names a line can be clicked to show that line.
    #[test]
    fn a_named_line_is_read_from_a_console_entry() {
        assert_eq!(line_named("line 42: unexpected token"), Some(42));
        assert_eq!(line_named("compiled `CISD`"), None);
        assert_eq!(line_named("line 0: nothing"), None);
        assert_eq!(line_named("line x: nothing"), None);
    }

    /// The Pine version comes from the annotation, and defaults to 6.
    #[test]
    fn the_pine_version_comes_from_the_annotation() {        assert_eq!(pine_version("//@version=5\nplot(close)"), 5);
        assert_eq!(pine_version("plot(close)"), 6);
    }
}
