//! Named layouts, kept in the host's storage when it supplies one.

use crate::config::KeyboardAction;
use crate::data::FeedError;
use crate::data::inbox::Inbox;
use crate::icons::{Icon, icons};
use crate::localization as l10n;
use crate::services::{ShareKind, Sharing, Storage, StoreKind};
use crate::theme::ThemeExt;
use crate::ui::dialogs::keyboard_shortcuts::shortcut_key_labels;
use crate::ui::share_controls::ShareControls;
use crate::ui::top_toolbar::toolbar::DOWNLOAD_ICON;
use crate::ui_kit::buttons::{ButtonSize, IconButton};
use crate::ui_kit::dialog::DialogFooter;
use crate::ui_kit::list_item::{ContentContext, ListItem, ListItemContent};
use crate::ui_kit::modal::Modal;
use crate::widget::SavedLayout;
use egui::{Rect, Role, Ui, WidgetInfo, pos2, vec2};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// Configuration for layout menu
#[derive(Debug, Clone)]
pub struct LayoutMenuConfig {
    /// Menu width, in egui logical points.
    pub menu_width: f32,
}

impl Default for LayoutMenuConfig {
    fn default() -> Self {
        Self { menu_width: 220.0 }
    }
}

/// Action from layout menu
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LayoutAction {
    /// No action requested.
    None,
    /// Select a tiled or tabbed chart arrangement.
    SelectGrid(crate::widget::ChartLayoutMode),
    /// Save the current layout under its name (Save layout, Ctrl+S).
    Save,
    /// Save the current layout under a new name, which becomes current (Save layout as).
    SaveAs(String),
    /// Export the displayed series through [`Chart::export_csv`](crate::Chart::export_csv).
    DownloadData,
    /// Open the host's saved-layout chooser.
    OpenLayout,
    /// Request a chart image download.
    DownloadImage,
    /// Request a new layout.
    CreateNew,
    /// Open the named layout.
    Open(String),
    /// Delete the named layout.
    Delete(String),
    /// Rename the current layout from the first name to the second.
    Rename(String, String),
}

#[derive(Debug)]
enum Request {
    List,
    Open(String),
    /// Reads a layout only to learn what its card on the start page shows.
    Info(String),
    /// Copies the named layout under a free name.
    Duplicate(String),
    Save(String, String),
    /// Saving under the second name, then deleting the first.
    Rename(String, String, String),
    /// Renaming the stored layout `old` to `new` as it was saved, without the chart on show.
    RenameSaved(String, String),
    Delete(String),
}

/// What a saved layout shows, for its card on the start page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutInfo {
    /// The symbol of the layout's first chart.
    pub symbol: String,
    /// The interval of that chart.
    pub interval: Option<crate::model::Timeframe>,
    /// When the layout was last saved, in Unix seconds.
    pub saved_at: Option<i64>,
}

impl From<&SavedLayout> for LayoutInfo {
    fn from(layout: &SavedLayout) -> Self {
        let chart = layout.charts.first();
        Self {
            symbol: chart.map(|chart| chart.symbol.clone()).unwrap_or_default(),
            interval: chart.and_then(|chart| chart.interval),
            saved_at: layout.saved_at,
        }
    }
}

/// Named layout menu. The host handles the returned intents, capturing a [`SavedLayout`] for
/// each save. With [`set_storage`](Self::set_storage) the menu lists the layouts of
/// [`StoreKind::Layouts`] and [`save`](Self::save), [`open`](Self::open),
/// [`rename`](Self::rename) and [`delete`](Self::delete) keep them there; without it the host
/// supplies `layouts` and keeps them itself.
pub struct LayoutMenu {
    /// Name of the current layout.
    pub curr_layout: Option<String>,
    /// The namespace the layouts are kept in.
    kind: StoreKind,
    /// The layouts available to open, sorted by name when read from storage.
    pub layouts: Vec<String>,
    /// What each saved layout shows, by name, for the start page cards.
    pub info: std::collections::HashMap<String, LayoutInfo>,
    /// Menu sizing.
    pub config: LayoutMenuConfig,
    /// Whether the current layout is saved after each change; see
    /// [`autosave_due`](Self::autosave_due).
    pub autosave: bool,
    /// Names of the starred layouts. The menu stars and unstars them, moves a name on a rename
    /// and drops it on a delete; keep it between sessions in
    /// [`UserSettings::layout_favorites`](crate::services::UserSettings::layout_favorites).
    pub favorites: Vec<String>,
    favorites_only: bool,
    editing: bool,
    new_name: String,
    /// The layout the rename dialog names: its name as stored, then the name typed so far.
    renaming: Option<(String, String)>,
    storage: Option<Arc<dyn Storage>>,
    inbox: Arc<Inbox>,
    pending: Option<Request>,
    requests: VecDeque<Request>,
    failing: bool,
    /// The edit count given to `autosave_due` last, and the one saved or opened.
    edits: u64,
    saved_edits: Option<u64>,
    observed_layout: Option<String>,
    /// A changed edit count with the input time it was first seen.
    changed: Option<(u64, f64)>,
    error: Option<String>,
    /// The context of the last poll, to translate errors of calls between frames.
    ctx: Option<egui::Context>,
    share: ShareControls,
}

impl std::fmt::Debug for LayoutMenu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutMenu")
            .field("curr_layout", &self.curr_layout)
            .field("layouts", &self.layouts)
            .field("info", &self.info)
            .field("config", &self.config)
            .field("autosave", &self.autosave)
            .field("favorites", &self.favorites)
            .field("favorites_only", &self.favorites_only)
            .field("editing", &self.editing)
            .field("new_name", &self.new_name)
            .field("renaming", &self.renaming)
            .field("failing", &self.failing)
            .field("edits", &self.edits)
            .field("saved_edits", &self.saved_edits)
            .field("observed_layout", &self.observed_layout)
            .field("changed", &self.changed)
            .field("error", &self.error)
            .field("ctx", &self.ctx)
            .finish_non_exhaustive()
    }
}

impl Default for LayoutMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutMenu {
    /// Creates an unnamed layout menu, keeping its layouts in [`StoreKind::Layouts`].
    pub fn new() -> Self {
        Self::new_in(StoreKind::Layouts)
    }

    /// Creates an unnamed menu, keeping its layouts in `kind`.
    pub fn new_in(kind: StoreKind) -> Self {
        Self {
            curr_layout: Some("Unnamed".into()),
            kind,
            layouts: Vec::new(),
            info: std::collections::HashMap::new(),
            config: LayoutMenuConfig::default(),
            autosave: false,
            favorites: Vec::new(),
            favorites_only: false,
            editing: false,
            new_name: String::new(),
            renaming: None,
            storage: None,
            inbox: Arc::default(),
            pending: None,
            requests: VecDeque::new(),
            failing: false,
            edits: 0,
            saved_edits: None,
            observed_layout: None,
            changed: None,
            error: None,
            ctx: None,
            share: ShareControls::default(),
        }
    }

    /// How long the layout stays unchanged before [`autosave_due`](Self::autosave_due) asks
    /// for a save.
    pub const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

    /// Keep layouts in `storage` and list them from it.
    pub fn set_storage(&mut self, storage: Arc<dyn Storage>) {
        self.inbox = Arc::default();
        self.requests.clear();
        self.pending = None;
        self.layouts.clear();
        self.info.clear();
        self.saved_edits = None;
        self.changed = None;
        self.storage = Some(storage);
        self.request(Request::List);
    }

    /// Offers copy-link and save-a-copy on the current stored layout, as `sharing` reports them.
    /// A saved copy is read back from the [`Storage`] given to [`set_storage`](Self::set_storage),
    /// where the host writes it.
    pub fn set_sharing(&mut self, sharing: Arc<dyn Sharing>) {
        self.share.set_service(sharing);
    }

    fn request(&mut self, request: Request) {
        self.requests.push_back(request);
        self.send_next();
    }

    fn send_next(&mut self) {
        let Some(storage) = &self.storage else { return };
        if self.pending.is_some() {
            return;
        }
        let Some(request) = self.requests.pop_front() else {
            return;
        };
        match &request {
            Request::List => storage.list(self.kind, self.inbox.reply(0)),
            Request::Open(name) | Request::Info(name) | Request::Duplicate(name) => {
                storage.load(self.kind, name, self.inbox.reply(0));
            }
            Request::RenameSaved(name, _) => {
                storage.load(self.kind, name, self.inbox.reply(0));
            }
            Request::Save(name, document) | Request::Rename(_, name, document) => {
                storage.save(self.kind, name, document.clone(), self.inbox.reply(0));
            }
            Request::Delete(name) => storage.delete(self.kind, name, self.inbox.reply(0)),
        }
        self.pending = Some(request);
    }

    /// Saves `layout` as `name`, which becomes the current layout. With a layout of that name,
    /// replaces it.
    pub fn save(&mut self, name: &str, layout: &SavedLayout) {
        if name.trim().is_empty() {
            self.error = Some("Enter a layout name".into());
            return;
        }
        self.curr_layout = Some(name.to_owned());
        self.saved_edits = Some(self.edits);
        match layout.to_json() {
            Ok(document) => {
                self.info.insert(name.to_owned(), LayoutInfo::from(layout));
                self.request(Request::Save(name.to_owned(), document));
            }
            Err(error) => {
                self.error = Some(l10n::format_text_or_english(
                    self.ctx.as_ref(),
                    "Could not save {name}: {error}",
                    &[("name", name), ("error", error.to_string().as_str())],
                ))
            }
        }
    }

    /// Reads the layout `name`; [`poll`](Self::poll) returns it to restore.
    pub fn open(&mut self, name: &str) {
        self.request(Request::Open(name.to_owned()));
    }

    /// Renames the current layout to `name` by saving `layout`, the current layout, under it
    /// and then deleting the old one.
    pub fn rename(&mut self, name: &str, layout: &SavedLayout) {
        if name.trim().is_empty() {
            self.error = Some("Enter a layout name".into());
            return;
        }
        let old = self.curr_layout.clone().unwrap_or_default();
        self.saved_edits = Some(self.edits);
        match layout.to_json() {
            Ok(document) => {
                self.info.remove(&old);
                self.info.insert(name.to_owned(), LayoutInfo::from(layout));
                self.request(Request::Rename(old, name.to_owned(), document));
            }
            Err(error) => {
                self.error = Some(l10n::format_text_or_english(
                    self.ctx.as_ref(),
                    "Could not rename to {name}: {error}",
                    &[("name", name), ("error", error.to_string().as_str())],
                ))
            }
        }
    }

    /// Deletes the layout `name`.
    pub fn delete(&mut self, name: &str) {
        self.request(Request::Delete(name.to_owned()));
    }

    /// Opens TradingView's rename dialog for the saved layout `name`, as the start page's cards
    /// do; the menu's own Rename opens it for the layout on show.
    pub fn begin_rename(&mut self, name: &str) {
        self.editing = false;
        self.renaming = Some((name.to_owned(), name.to_owned()));
    }

    /// Whether the rename dialog is open.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// Renames the saved layout `old` to `new` as it was stored, leaving the chart on show as it
    /// is: a card of the start page renames a layout no tab need show.
    pub fn rename_saved(&mut self, old: &str, new: &str) {
        if new.trim().is_empty() {
            self.error = Some("Enter a layout name".into());
            return;
        }
        self.request(Request::RenameSaved(old.to_owned(), new.to_owned()));
    }

    /// Copies the layout `name` under a free name, which the next list shows.
    pub fn duplicate(&mut self, name: &str) {
        self.request(Request::Duplicate(name.to_owned()));
    }

    /// A name no listed layout uses, for a copy of `name`.
    fn free_name(&self, name: &str) -> String {
        let base = format!("{name} copy");
        let mut copy = base.clone();
        let mut suffix = 2;
        while self.layouts.contains(&copy) {
            copy = format!("{base} {suffix}");
            suffix += 1;
        }
        copy
    }

    /// Receives storage's answers, updating the list, and wakes the UI on the next answer.
    /// Returns a layout [`open`](Self::open) read, now the current layout, for the host to
    /// restore before its next [`autosave_due`](Self::autosave_due).
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<(String, SavedLayout)> {
        self.ctx = Some(ctx.clone());
        let repaint = ctx.clone();
        self.inbox.set_waker(move || repaint.request_repaint());
        let mut opened = None;
        if self.share.poll(ctx).is_some() {
            self.request(Request::List);
        }
        loop {
            let answers = self.inbox.drain().answers;
            if answers.is_empty() {
                break;
            }
            for (_, answer) in answers {
                let Some(request) = self.pending.take() else {
                    continue;
                };
                match request {
                    Request::List => {
                        match *answer
                            .downcast::<Result<Vec<String>, FeedError>>()
                            .expect("layout list")
                        {
                            Ok(mut names) => {
                                names.sort();
                                self.info.retain(|name, _| names.contains(name));
                                // Read each layout so that its card can show what it holds.
                                self.requests
                                    .extend(names.iter().map(|name| Request::Info(name.clone())));
                                self.layouts = names;
                            }
                            Err(error) => {
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not list layouts: {error}",
                                    &[("error", error.to_string().as_str())],
                                ))
                            }
                        }
                    }
                    Request::Open(name) => {
                        let answer = *answer
                            .downcast::<Result<Option<String>, FeedError>>()
                            .expect("layout load");
                        match answer {
                            Ok(Some(document)) => match SavedLayout::from_json(&document) {
                                Ok(layout) => {
                                    self.info.insert(name.clone(), LayoutInfo::from(&layout));
                                    self.curr_layout = Some(name.clone());
                                    self.saved_edits = None;
                                    opened = Some((name, layout));
                                }
                                Err(error) => {
                                    self.error = Some(l10n::format_text(
                                        ctx,
                                        "Could not open {name}: {error}",
                                        &[
                                            ("name", name.as_str()),
                                            ("error", error.to_string().as_str()),
                                        ],
                                    ));
                                }
                            },
                            Ok(None) => {
                                self.layouts.retain(|layout| *layout != name);
                                self.favorites.retain(|layout| *layout != name);
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "{name} no longer exists",
                                    &[("name", name.as_str())],
                                ));
                            }
                            Err(error) => {
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not open {name}: {error}",
                                    &[
                                        ("name", name.as_str()),
                                        ("error", error.to_string().as_str()),
                                    ],
                                ))
                            }
                        }
                    }
                    Request::Info(name) => {
                        let answer = *answer
                            .downcast::<Result<Option<String>, FeedError>>()
                            .expect("layout load");
                        if let Ok(Some(document)) = answer
                            && let Ok(layout) = SavedLayout::from_json(&document)
                        {
                            self.info.insert(name, LayoutInfo::from(&layout));
                        }
                    }
                    Request::Duplicate(name) => {
                        let answer = *answer
                            .downcast::<Result<Option<String>, FeedError>>()
                            .expect("layout load");
                        let copied = answer
                            .ok()
                            .flatten()
                            .and_then(|document| SavedLayout::from_json(&document).ok());
                        let Some(mut layout) = copied else {
                            self.error = Some(l10n::format_text(
                                ctx,
                                "Could not copy {name}",
                                &[("name", name.as_str())],
                            ));
                            continue;
                        };
                        layout.saved_at = Some(chrono::Utc::now().timestamp());
                        let copy = self.free_name(&name);
                        self.info.insert(copy.clone(), LayoutInfo::from(&layout));
                        match layout.to_json() {
                            Ok(document) => self.requests.push_back(Request::Save(copy, document)),
                            Err(error) => {
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not copy {name}: {error}",
                                    &[
                                        ("name", name.as_str()),
                                        ("error", error.to_string().as_str()),
                                    ],
                                ));
                            }
                        }
                    }
                    Request::RenameSaved(old, name) => {
                        let answer = *answer
                            .downcast::<Result<Option<String>, FeedError>>()
                            .expect("layout load");
                        match answer {
                            // The rename write keeps the document as it was stored.
                            Ok(Some(document)) => {
                                self.requests.push_front(Request::Rename(old, name, document));
                            }
                            Ok(None) => {
                                self.layouts.retain(|layout| *layout != old);
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "{name} no longer exists",
                                    &[("name", old.as_str())],
                                ));
                            }
                            Err(error) => {
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not rename {name}: {error}",
                                    &[
                                        ("name", old.as_str()),
                                        ("error", error.to_string().as_str()),
                                    ],
                                ))
                            }
                        }
                    }
                    request => {
                        let answer = *answer
                            .downcast::<Result<(), FeedError>>()
                            .expect("layout write");
                        let report = answer.is_err() && !self.failing;
                        self.failing = answer.is_err();
                        match (request, answer) {
                            (Request::Save(name, _), Ok(())) => self.insert(name),
                            (Request::Rename(old, name, _), Ok(())) => {
                                if self.curr_layout.as_ref() == Some(&old) {
                                    self.curr_layout = Some(name.clone());
                                }
                                if old != name
                                    && let Some(starred) =
                                        self.favorites.iter_mut().find(|f| **f == old)
                                {
                                    *starred = name.clone();
                                }
                                if old != name {
                                    self.requests.push_front(Request::Delete(old));
                                }
                                self.insert(name);
                            }
                            (Request::Delete(name), Ok(())) => {
                                self.layouts.retain(|layout| *layout != name);
                                self.favorites.retain(|layout| *layout != name);
                                self.info.remove(&name);
                            }
                            (Request::Save(name, _), Err(error)) => {
                                if report {
                                    self.error = Some(l10n::format_text(
                                        ctx,
                                        "Could not save {name}: {error}",
                                        &[
                                            ("name", name.as_str()),
                                            ("error", error.to_string().as_str()),
                                        ],
                                    ));
                                }
                            }
                            (Request::Rename(old, name, _), Err(error)) => {
                                if self.curr_layout.as_ref() == Some(&name) {
                                    self.curr_layout = Some(old);
                                }
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not rename to {name}: {error}",
                                    &[
                                        ("name", name.as_str()),
                                        ("error", error.to_string().as_str()),
                                    ],
                                ));
                            }
                            (Request::Delete(name), Err(error)) => {
                                self.error = Some(l10n::format_text(
                                    ctx,
                                    "Could not delete {name}: {error}",
                                    &[
                                        ("name", name.as_str()),
                                        ("error", error.to_string().as_str()),
                                    ],
                                ));
                            }
                            (
                                Request::List
                                | Request::Open(_)
                                | Request::Info(_)
                                | Request::Duplicate(_)
                                | Request::RenameSaved(_, _),
                                _,
                            ) => unreachable!("not a write"),
                        }
                    }
                }
            }
            self.send_next();
        }
        opened
    }

    fn insert(&mut self, name: String) {
        if let Err(at) = self.layouts.binary_search(&name) {
            self.layouts.insert(at, name);
        }
    }

    /// Call every frame with a count that changes whenever the layout does, such as the sum of
    /// [`Chart::edit_count`](crate::widget::Chart::edit_count) over its charts. Returns `true`
    /// when the host should save the current layout: autosave is on and the count changed and
    /// then stayed the same for [`AUTOSAVE_DELAY`](Self::AUTOSAVE_DELAY). The first save of a
    /// layout never saved, such as the unnamed one the terminal opens with, stores it.
    pub fn autosave_due(&mut self, ctx: &egui::Context, edits: u64) -> bool {
        self.edits = edits;
        if self.observed_layout != self.curr_layout {
            self.observed_layout = self.curr_layout.clone();
            self.saved_edits = None;
            self.changed = None;
        }
        let saved = *self.saved_edits.get_or_insert(edits);
        if !self.autosave || self.storage.is_none() || edits == saved {
            self.changed = None;
            return false;
        }
        let now = ctx.input(|i| i.time);
        let since = match self.changed {
            Some((changed, since)) if changed == edits => since,
            _ => {
                self.changed = Some((edits, now));
                now
            }
        };
        let wait = Self::AUTOSAVE_DELAY.as_secs_f64() - (now - since);
        if wait > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
            return false;
        }
        self.changed = None;
        true
    }

    /// Whether autosave left `edits`, the layout's current edit count, unsaved, as a close
    /// should save them.
    pub fn unsaved_edits(&self, edits: u64) -> bool {
        self.saved_edits != Some(edits)
    }

    /// Whether storage has every request answered, so a closing host can stop waiting.
    pub fn is_idle(&self) -> bool {
        self.pending.is_none() && self.requests.is_empty()
    }

    /// The error of a failed storage request since the last call, to show to the user.
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    /// Width of the named trigger.
    pub fn width(&self, ui: &Ui) -> f32 {
        let label = l10n::text(ui.ctx(), self.curr_layout.as_deref().unwrap_or("Unnamed"));
        ui.fonts_mut(|f| {
            f.layout_no_wrap(
                label,
                egui::FontId::proportional(14.0),
                ui.visuals().text_color(),
            )
            .size()
            .x
        })
        .min(self.config.menu_width - 32.0)
            + 32.0
    }

    /// Shows the current name and an anchored menu. Actions do not mutate the host's catalog.
    pub fn show(&mut self, ui: &mut Ui) -> LayoutAction {
        let (rect, button) =
            ui.allocate_exact_size(egui::vec2(self.width(ui), 28.0), egui::Sense::click());
        if button.hovered() {
            ui.painter().rect_filled(
                rect,
                ui.active_theme().radius.sm,
                ui.visuals().widgets.hovered.bg_fill,
            );
        }
        ui.painter()
            .with_clip_rect(egui::Rect::from_min_max(
                rect.min,
                rect.max - egui::vec2(22.0, 0.0),
            ))
            .text(
                rect.left_center() + egui::vec2(4.0, 0.0),
                egui::Align2::LEFT_CENTER,
                l10n::text(ui.ctx(), self.curr_layout.as_deref().unwrap_or("Unnamed")),
                egui::FontId::proportional(14.0),
                ui.visuals().text_color(),
            );
        crate::icons::icons::CHEVRON_DOWN
            .as_image_tinted(egui::Vec2::splat(12.0), ui.visuals().text_color())
            .paint_at(
                ui,
                egui::Rect::from_center_size(
                    rect.right_center() - egui::vec2(10.0, 0.0),
                    egui::Vec2::splat(12.0),
                ),
            );
        let mut action = LayoutAction::None;
        let translated_label = l10n::text(ui.ctx(), "Named layouts");
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &translated_label)
        });
        crate::styles::focus::draw_focus_ring(ui, &button, ui.active_theme().radius.sm);
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                action = self.show_menu(ui);
            });
        match self.show_rename_dialog(ui.ctx()) {
            Some(rename) => rename,
            None => action,
        }
    }

    /// TradingView's "Rename chart layout": the name typed so far returns as the rename it asks
    /// for, and the dialog stays open until the user renames, cancels or closes it.
    fn show_rename_dialog(&mut self, ctx: &egui::Context) -> Option<LayoutAction> {
        let (old, mut name) = self.renaming.take()?;
        let taken = name.trim() != old.trim()
            && self
                .layouts
                .iter()
                .any(|layout| layout.trim() == name.trim());
        let valid = !name.trim().is_empty() && !taken;
        let mut open = true;
        let mut rename = false;
        let mut cancelled = false;
        Modal::new("rename_layout", "Rename chart layout")
            .width(400.0)
            .show(ctx, &mut open, |ui| {
                let theme = ui.active_theme();
                ui.label(
                    egui::RichText::new(l10n::text(ctx, "New layout name"))
                        .size(theme.text.small)
                        .color(theme.ui.text_muted),
                );
                ui.add_space(theme.spacing.xs);
                // TradingView puts the cursor in the field as the dialog opens.
                ui.add(
                    egui::TextEdit::singleline(&mut name)
                        .id(egui::Id::unique("rename_layout_name"))
                        .desired_width(ui.available_width()),
                )
                .request_focus();
                if taken {
                    ui.label(
                        egui::RichText::new(l10n::text(
                            ctx,
                            "A layout with this name already exists",
                        ))
                        .size(theme.text.small)
                        .color(ui.visuals().error_fg_color),
                    );
                }
                let (ok, cancel) = DialogFooter::new("Rename")
                    .secondary("Cancel")
                    .accent_primary()
                    .primary_enabled(valid)
                    .show(ui);
                rename = ok
                    || (valid && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                cancelled = cancel;
            });
        if rename {
            return Some(LayoutAction::Rename(old, name.trim().to_owned()));
        }
        if open && !cancelled {
            self.renaming = Some((old, name));
        }
        None
    }

    /// Named layout menu contents, shared with the save dropdown.
    pub fn show_menu(&mut self, ui: &mut Ui) -> LayoutAction {
        let height =
            (ui.ctx().content_rect().bottom() - ui.next_widget_position().y - 16.0).max(0.0);
        egui::ScrollArea::vertical()
            .max_height(height)
            .show(ui, |ui| self.show_contents(ui))
            .inner
    }

    fn show_contents(&mut self, ui: &mut Ui) -> LayoutAction {
        let width = self
            .config
            .menu_width
            .min(ui.ctx().content_rect().width() - 24.0);
        ui.set_width(width.max(0.0));
        let mut action = LayoutAction::None;
        let ctx = ui.ctx().clone();
        let shortcut = ctx
            .data(|data| {
                data.get_temp::<crate::widget::ShortcutMap>(egui::Id::NULL.with("chart_shortcuts"))
            })
            .map_or_else(
                || KeyboardAction::SaveLayout.shortcut(),
                |map| map.shortcut(KeyboardAction::SaveLayout),
            );
        // Keys as the toolbar's hover labels name them: "Ctrl + S".
        let shortcut = shortcut.map(|shortcut| {
            let font = egui::FontId::proportional(LABEL_SIZE);
            let keys: Vec<_> = shortcut_key_labels(&ctx, &font, &shortcut)
                .iter()
                .map(|key| l10n::text(&ctx, key))
                .collect();
            keys.join(" + ")
        });
        if menu_row(ui, None, "Save layout", shortcut.as_deref(), None).clicked() {
            action = LayoutAction::Save;
            ui.close();
        }
        for (icon, label, value) in [
            (
                &DOWNLOAD_ICON,
                "Download chart data",
                LayoutAction::DownloadData,
            ),
            (&icons::PLUS, "Create new layout", LayoutAction::CreateNew),
            (&icons::FOLDER_OPEN, "Open layout", LayoutAction::OpenLayout),
        ] {
            if menu_row(ui, Some(icon), label, None, None).clicked() {
                action = value;
                ui.close();
            }
        }
        ui.separator();
        let curr = self.curr_layout.clone().unwrap_or_default();
        let rename = menu_row(ui, None, "Rename…", None, None).clicked();
        let save_as = menu_row(ui, None, "Save layout as…", None, None).clicked();
        if rename {
            // TradingView renames in a dialog over the chart, not inside the menu.
            self.begin_rename(&curr);
            ui.close();
        }
        if save_as {
            self.editing = true;
            self.new_name.clear();
        }
        ui.separator();
        let image = menu_row(ui, Some(&icons::CAMERA), "Download chart image", None, None);
        if image.clicked() {
            action = LayoutAction::DownloadImage;
            ui.close();
        }
        if menu_row(ui, None, "Autosave", None, Some(self.autosave))
            .on_hover_text(l10n::text(ui.ctx(), "Save the layout after each change"))
            .clicked()
        {
            self.autosave = !self.autosave;
        }
        if self.editing {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.new_name).desired_width(ui.available_width()),
            );
            if save_as {
                response.request_focus();
            }
            let name = self.new_name.trim();
            let valid = !name.is_empty() && !self.layouts.iter().any(|l| l == name);
            if ui
                .add_enabled(valid, egui::Button::new(l10n::text(ui.ctx(), "Apply")))
                .clicked()
                || (valid && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                action = LayoutAction::SaveAs(name.to_owned());
                self.editing = false;
                ui.close();
            }
        }
        if let Some(name) = self.curr_layout.as_deref()
            && self.layouts.iter().any(|layout| layout == name)
        {
            self.share.show(ui, ShareKind::Layout, name);
        }
        if self.layouts.is_empty() {
            return action;
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.colored_label(
                ui.active_theme().ui.text_secondary,
                l10n::text(ui.ctx(), "Layouts"),
            );
            ui.toggle_value(&mut self.favorites_only, l10n::text(ui.ctx(), "Favorites"))
                .on_hover_text(l10n::text(ui.ctx(), "Show only favorite layouts"));
        });
        let shown: Vec<&String> = self
            .layouts
            .iter()
            .filter(|layout| !self.favorites_only || self.favorites.contains(layout))
            .collect();
        if shown.is_empty() {
            ui.colored_label(
                ui.active_theme().ui.text_secondary,
                l10n::text(ui.ctx(), "No favorite layouts"),
            );
        }
        let mut starred = None;
        // A thin, solid bar keeps the delete buttons clear of it.
        ui.spacing_mut().scroll.bar_width = 4.0;
        ui.spacing_mut().scroll.floating = false;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height().clamp(0.0, 240.0))
            .show(ui, |ui| {
                for layout in shown {
                    ui.horizontal(|ui| {
                        let favorite = self.favorites.contains(layout);
                        if IconButton::new(if favorite {
                            &icons::STAR_FILLED
                        } else {
                            &icons::STAR_EMPTY
                        })
                        .size(ButtonSize::SM)
                        .tooltip(if favorite {
                            "Remove from favorites"
                        } else {
                            "Add to favorites"
                        })
                        .show(ui)
                        .clicked()
                        {
                            starred = Some(layout.clone());
                        }
                        if ui
                            .add_sized(
                                egui::vec2(
                                    (ui.available_width() - 28.0).max(0.0),
                                    ui.spacing().interact_size.y,
                                ),
                                egui::Button::new(l10n::text(ui.ctx(), layout))
                                    .selected(self.curr_layout.as_deref() == Some(layout.as_str()))
                                    .frame(false)
                                    .truncate(),
                            )
                            .on_hover_text(l10n::text(ui.ctx(), layout))
                            .clicked()
                        {
                            action = LayoutAction::Open(layout.clone());
                            ui.close();
                        }
                        if ui
                            .small_button("×")
                            .on_hover_text(l10n::text(ui.ctx(), "Delete layout"))
                            .clicked()
                        {
                            action = LayoutAction::Delete(layout.clone());
                            ui.close();
                        }
                    });
                }
            });
        if let Some(name) = starred {
            if let Some(at) = self.favorites.iter().position(|f| *f == name) {
                self.favorites.remove(at);
            } else {
                self.favorites.push(name);
            }
        }
        action
    }
}

/// Text size of the save menu's labels and shortcut.
const LABEL_SIZE: f32 = 15.0;
/// Size of the glyphs before the save menu's labels.
const GLYPH_SIZE: f32 = 17.0;

/// A 32 px save menu entry: an optional glyph, the label after the glyph column, and at the end a
/// muted `shortcut` or, for an on and off entry, a `switch` showing its state.
fn menu_row(
    ui: &mut Ui,
    icon: Option<&Icon>,
    label: &str,
    shortcut: Option<&str>,
    switch: Option<bool>,
) -> egui::Response {
    ListItem::new().height(32.0).show(
        ui,
        MenuRow {
            icon,
            label,
            shortcut,
            switch,
        },
    )
}

struct MenuRow<'a> {
    icon: Option<&'a Icon>,
    label: &'a str,
    shortcut: Option<&'a str>,
    switch: Option<bool>,
}

impl ListItemContent for MenuRow<'_> {
    fn ui(self, ui: &mut Ui, context: &ContentContext<'_>) -> egui::Response {
        let theme = ui.active_theme();
        let rect = context.rect;
        let response = context.response;
        let label = l10n::text(ui.ctx(), self.label);
        response.widget_info(|| match self.switch {
            Some(on) => WidgetInfo::selected(Role::Switch, response.enabled(), on, &label),
            None => WidgetInfo::labeled(Role::MenuItem, response.enabled(), &label),
        });
        if let Some(icon) = self.icon {
            let glyph = Rect::from_center_size(
                pos2(rect.left() + GLYPH_SIZE / 2.0, rect.center().y),
                vec2(GLYPH_SIZE, GLYPH_SIZE),
            );
            icon.as_image_tinted(glyph.size(), context.visuals.icon_tint(ui.visuals()))
                .paint_at(ui, glyph);
        }
        let font = egui::FontId::proportional(LABEL_SIZE);
        ui.painter().text(
            pos2(rect.left() + GLYPH_SIZE + theme.spacing.lg, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            font.clone(),
            context.visuals.text_color(ui.visuals()),
        );
        if let Some(shortcut) = self.shortcut {
            ui.painter().text(
                rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                shortcut,
                font,
                theme.ui.text_muted,
            );
        }
        if let Some(on) = self.switch {
            let switch = Rect::from_min_size(
                pos2(rect.right() - 38.0, rect.center().y - 10.0),
                vec2(38.0, 20.0),
            );
            let track = if on {
                theme.ui.text
            } else {
                theme.ui.border_control
            };
            ui.painter().rect_filled(switch, 10.0, track);
            let knob = if on {
                switch.right() - 10.0
            } else {
                switch.left() + 10.0
            };
            ui.painter()
                .circle_filled(pos2(knob, switch.center().y), 7.0, theme.ui.panel_bg);
        }
        response.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Reply;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Host(Mutex<BTreeMap<String, String>>, Mutex<Option<Reply<()>>>);

    impl Storage for Host {
        fn list(&self, _: StoreKind, reply: Reply<Vec<String>>) {
            reply.send(Ok(self.0.lock().unwrap().keys().rev().cloned().collect()));
        }
        fn load(&self, _: StoreKind, name: &str, reply: Reply<Option<String>>) {
            reply.send(Ok(self.0.lock().unwrap().get(name).cloned()));
        }
        fn save(&self, _: StoreKind, name: &str, document: String, reply: Reply<()>) {
            self.0.lock().unwrap().insert(name.into(), document);
            if name == "Delayed" {
                assert!(
                    self.1.lock().unwrap().replace(reply).is_none(),
                    "writes must be serialized"
                );
            } else {
                reply.send(Ok(()));
            }
        }
        fn delete(&self, _: StoreKind, name: &str, reply: Reply<()>) {
            self.0.lock().unwrap().remove(name);
            reply.send(Ok(()));
        }
    }

    #[test]
    fn layouts_save_rename_open_and_autosave_through_storage() {
        let ctx = egui::Context::default();
        let at = |time: f64, run: &mut dyn FnMut(&egui::Context)| {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| run(ui.ctx()))
                .drop_without_applying_deltas();
        };
        let layout = SavedLayout {
            mode: crate::widget::ChartLayoutMode::TwoHorizontal,
            charts: Vec::new(),
            sync: Default::default(),
            sizing: None,
            saved_at: None,
        };
        let host = Arc::new(Host::default());
        host.0
            .lock()
            .unwrap()
            .insert("B".into(), layout.to_json().unwrap());
        let mut menu = LayoutMenu::new();
        menu.set_storage(host.clone());
        at(0.0, &mut |ctx| assert!(menu.poll(ctx).is_none()));
        assert_eq!(menu.layouts, ["B"]);
        menu.save("C", &layout);
        at(0.0, &mut |ctx| assert!(menu.poll(ctx).is_none()));
        assert_eq!(menu.layouts, ["B", "C"]);
        // A rename writes the new name before it deletes the old one, and the star follows it.
        menu.favorites = vec!["C".into(), "B".into()];
        menu.rename("A", &layout);
        at(0.0, &mut |ctx| assert!(menu.poll(ctx).is_none()));
        assert!(host.0.lock().unwrap().contains_key("A"));
        at(0.0, &mut |ctx| assert!(menu.poll(ctx).is_none()));
        assert_eq!(menu.layouts, ["A", "B"]);
        assert_eq!(
            host.0.lock().unwrap().keys().collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(menu.favorites, ["A", "B"]);
        menu.rename("A", &layout);
        at(0.0, &mut |ctx| {
            menu.poll(ctx);
        });
        assert!(
            host.0.lock().unwrap().contains_key("A"),
            "renaming to the same name must not delete it"
        );
        menu.open("B");
        at(0.0, &mut |ctx| {
            let (name, opened) = menu.poll(ctx).unwrap();
            assert_eq!((name.as_str(), opened.mode), ("B", layout.mode));
        });
        assert_eq!(menu.curr_layout.as_deref(), Some("B"));
        // Autosave waits for the layout to stay unchanged after an edit.
        menu.autosave = true;
        let mut due = Vec::new();
        for (time, edits) in [(0.0, 5), (1.0, 6), (2.5, 7), (4.0, 7), (4.6, 7), (5.0, 7)] {
            at(time, &mut |ctx| due.push(menu.autosave_due(ctx, edits)));
            if due.last() == Some(&true) {
                menu.save("B", &layout);
            }
        }
        assert_eq!(due, [false, false, false, false, true, false]);
        menu.poll(&ctx);
        menu.save("Delayed", &layout);
        let mut latest = layout.clone();
        latest.mode = crate::widget::ChartLayoutMode::Single;
        menu.save("Delayed", &latest);
        let first = host.0.lock().unwrap()["Delayed"].clone();
        assert_eq!(SavedLayout::from_json(&first).unwrap().mode, layout.mode);
        host.1.lock().unwrap().take().unwrap().send(Ok(()));
        menu.poll(&ctx);
        let last = host.0.lock().unwrap()["Delayed"].clone();
        assert_eq!(SavedLayout::from_json(&last).unwrap().mode, latest.mode);
        host.1.lock().unwrap().take().unwrap().send(Ok(()));
        menu.poll(&ctx);
        menu.delete("B");
        menu.poll(&ctx);
        assert_eq!(menu.favorites, ["A"]);
        // Changing tabs starts a new debounce, without autosaving an unchanged tab.
        menu.curr_layout = Some("A".into());
        at(10.0, &mut |ctx| assert!(!menu.autosave_due(ctx, 99)));
        at(20.0, &mut |ctx| assert!(!menu.autosave_due(ctx, 99)));
    }

    /// Making a copy saves the same layout under a free name and stamps it as saved now.
    #[test]
    fn a_copy_is_saved_under_a_free_name() {
        let ctx = egui::Context::default();
        let settle = |menu: &mut LayoutMenu| {
            for _ in 0..4 {
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    menu.poll(ui.ctx());
                })
                .drop_without_applying_deltas();
            }
        };
        let layout = SavedLayout {
            mode: crate::widget::ChartLayoutMode::Single,
            charts: Vec::new(),
            sync: Default::default(),
            sizing: None,
            saved_at: Some(1_700_000_000),
        };
        let host = Arc::new(Host::default());
        host.0
            .lock()
            .unwrap()
            .insert("A".into(), layout.to_json().unwrap());
        let mut menu = LayoutMenu::new();
        menu.set_storage(host.clone());
        settle(&mut menu);
        assert_eq!(menu.layouts, ["A"]);
        menu.duplicate("A");
        settle(&mut menu);
        assert_eq!(menu.layouts, ["A", "A copy"]);
        assert!(menu.info["A copy"].saved_at.is_some());
        // A second copy takes the next free name.
        menu.duplicate("A");
        settle(&mut menu);
        assert_eq!(menu.layouts, ["A", "A copy", "A copy 2"]);
        let copy = SavedLayout::from_json(&host.0.lock().unwrap()["A copy"]).unwrap();
        assert!(copy.saved_at > Some(1_700_000_000));
    }

    #[test]
    fn long_layout_names_keep_menu_actions_inside_both_theme_windows() {
        let entries = [
            "Save layout",
            "Download chart data",
            "Create new layout",
            "Open layout",
            "Rename…",
            "Save layout as…",
            "Download chart image",
            "Autosave",
        ];
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for size in [egui::vec2(320.0, 360.0), egui::vec2(1440.0, 900.0)] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                ctx.enable_accesskit();
                let mut menu = LayoutMenu::new();
                menu.layouts = (0..20)
                    .map(|i| format!("{i} {}", "Long layout ".repeat(30)))
                    .collect();
                menu.curr_layout = Some(menu.layouts[0].clone());
                menu.editing = true;
                menu.new_name = menu.layouts[0].clone();
                for pass in 0..2 {
                    let output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                            ..Default::default()
                        },
                        |ui| {
                            assert!(menu.width(ui) <= menu.config.menu_width);
                            egui::Area::new(egui::Id::NULL.with("layout menu"))
                                .fixed_pos(egui::pos2(8.0, 8.0))
                                .show(ui.ctx(), |ui| {
                                    menu.show_menu(ui);
                                    assert!(ui.min_rect().right() <= size.x);
                                    assert!(ui.min_rect().bottom() <= size.y);
                                });
                        },
                    );
                    if pass == 1 {
                        // Every entry is a 32 px row with its label at one indent.
                        let label_x: Vec<_> = entries
                            .iter()
                            .map(|entry| {
                                output.shapes.iter().find_map(|shape| match &shape.shape {
                                    egui::Shape::Text(text) if text.galley.text() == *entry => {
                                        Some(text.pos.x)
                                    }
                                    _ => None,
                                })
                            })
                            .collect();
                        assert!(label_x.iter().all(|x| x.is_some() && *x == label_x[0]));
                        let rows: Vec<_> = output
                            .platform_output
                            .accesskit_update
                            .iter()
                            .flat_map(|update| &update.nodes)
                            .filter(|(_, node)| node.label().is_some_and(|l| entries.contains(&l)))
                            .filter_map(|(_, node)| node.bounds())
                            .collect();
                        assert_eq!(rows.len(), entries.len());
                        assert!(rows.iter().all(|row| row.height() == 32.0), "{rows:?}");
                    }
                    output.drop_without_applying_deltas();
                }
            }
        }
    }
}
