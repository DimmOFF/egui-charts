//! The LuxAlgo Library: search the public catalog and add a fetched Pine script to the chart.
//!
//! The sources are cached in `config/luxalgo/scripts/`, apart from the user's own
//! `config/pinescript/` store, so clearing the cache never touches a user script.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui_charts_pine::PineScripts;

const QUERY: &str = "https://app.luxalgo.com/api/library/indicators/query";
const SCRIPT: &str = "https://app.luxalgo.com/api/library/pinescript";
const PAGE_QUANTITY: &str = "50";
const DEBOUNCE: Duration = Duration::from_millis(300);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x9a, 0x6c, 0xf6);

#[derive(Clone)]
struct Entry {
    code_id: String,
    name: String,
    family: String,
    description: String,
}

enum Reply {
    Search(Result<Vec<Entry>, String>),
    Source {
        name: String,
        result: Result<String, String>,
    },
}

pub struct LuxAlgo {
    pub open: bool,
    query: String,
    /// The trimmed query the debounce and the last request belong to.
    searched: String,
    debounce_at: Option<Instant>,
    results: Vec<Entry>,
    selected: Option<usize>,
    search_rx: Option<Receiver<Reply>>,
    source_rx: Option<Receiver<Reply>>,
    /// The source is fetched and waits for the next frame to compile into the chart.
    ready: Option<(String, String)>,
    /// The code id whose source is being fetched.
    loading: Option<String>,
    status: String,
    error: Option<String>,
    cache: Option<PathBuf>,
}

impl LuxAlgo {
    pub fn new() -> Self {
        // Beside the script store, so a portable install and a per-user one keep their own cache.
        let cache = egui_charts_pine::store::StoreConfig::resolve("TradeVision")
            .ok()
            .and_then(|config| config.dir.parent().map(|dir| dir.join("luxalgo")));
        Self {
            open: false,
            query: String::new(),
            searched: String::new(),
            debounce_at: None,
            results: Vec::new(),
            selected: None,
            search_rx: None,
            source_rx: None,
            ready: None,
            loading: None,
            status: String::new(),
            error: None,
            cache,
        }
    }

    /// Draws the window and adds the script the user picked. Returns whether a script was added,
    /// so the host rebuilds the indicator factory.
    pub fn show(&mut self, ctx: &egui::Context, pine: &mut PineScripts) -> bool {
        self.poll();
        if !self.open {
            return false;
        }
        self.debounce();
        let mut open = self.open;
        let mut added = false;
        egui::Window::new("Vela Library")
            .open(&mut open)
            .default_size([560.0, 640.0])
            .min_size([380.0, 320.0])
            .resizable(true)
            .show(ctx, |ui| {
                added = self.body(ui, pine);
            });
        self.open = open;
        added
    }

    fn body(&mut self, ui: &mut egui::Ui, pine: &mut PineScripts) -> bool {
        let mut added = false;
        if let Some((name, code)) = self.ready.take() {
            if pine.add_library_script(&name, &code) {
                self.status = format!("Added {name} to the chart");
                self.error = None;
                added = true;
            } else {
                self.error = Some(format!("{name} uses Pine this engine does not run yet"));
            }
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Vela").strong().color(ACCENT));
            ui.label(egui::RichText::new("LuxAlgo Library").small().weak());
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search indicators")
                    .desired_width(f32::INFINITY),
            );
            if self.search_rx.is_some() {
                ui.spinner();
            }
        });
        ui.add_space(4.0);
        let height = (ui.available_height() - 170.0).max(150.0);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.searched.is_empty() {
                    ui.label(
                        egui::RichText::new("Type to search the LuxAlgo library")
                            .small()
                            .weak(),
                    );
                } else if self.results.is_empty() && self.search_rx.is_none() {
                    ui.label(egui::RichText::new("No indicators found").small().weak());
                }
                for (at, entry) in self.results.iter().enumerate() {
                    let selected = self.selected == Some(at);
                    ui.horizontal(|ui| {
                        if ui.selectable_label(selected, &entry.name).clicked() {
                            self.selected = Some(at);
                        }
                        ui.label(egui::RichText::new("Vela").small().color(ACCENT));
                        ui.label(egui::RichText::new(&entry.family).small().weak());
                    });
                }
            });
        if let Some(entry) = self.selected.and_then(|at| self.results.get(at)).cloned() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&entry.name).strong());
                ui.label(egui::RichText::new("Vela").small().color(ACCENT));
            });
            ui.label(egui::RichText::new(&entry.description).small().weak());
            ui.add_space(4.0);
            let loading = self.loading.as_deref() == Some(entry.code_id.as_str());
            let can_add = !loading && self.source_rx.is_none();
            if ui
                .add_enabled(can_add, egui::Button::new(if loading { "Loading…" } else { "Add to Chart" }))
                .clicked()
            {
                match self.cached(&entry.code_id) {
                    Some(code) => self.ready = Some((entry.name.clone(), code)),
                    None => self.request_source(&entry),
                }
            }
        }
        ui.separator();
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if !self.status.is_empty() {
            ui.label(egui::RichText::new(&self.status).small().weak());
        }
        added
    }

    /// Waits out the debounce, then sends the catalog request.
    fn debounce(&mut self) {
        let query = self.query.trim().to_owned();
        if query != self.searched {
            self.searched = query;
            self.debounce_at = Some(Instant::now() + DEBOUNCE);
        }
        if self.searched.is_empty() {
            self.debounce_at = None;
            self.results.clear();
            self.selected = None;
            return;
        }
        if self.search_rx.is_some() {
            return;
        }
        let Some(at) = self.debounce_at else {
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.debounce_at = None;
        self.spawn_search();
    }

    fn spawn_search(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.search_rx = Some(rx);
        self.error = None;
        let query = self.searched.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Reply::Search(fetch_search(&query)));
        });
    }

    fn request_source(&mut self, entry: &Entry) {
        let (tx, rx) = mpsc::channel();
        self.source_rx = Some(rx);
        self.loading = Some(entry.code_id.clone());
        self.error = None;
        self.status.clear();
        let name = entry.name.clone();
        let code_id = entry.code_id.clone();
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            let result = fetch_source(&code_id, &cache);
            let _ = tx.send(Reply::Source { name, result });
        });
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.search_rx {
            match rx.try_recv() {
                Ok(Reply::Search(Ok(items))) => {
                    self.search_rx = None;
                    self.results = items;
                    self.selected = None;
                    self.error = None;
                }
                Ok(Reply::Search(Err(error))) => {
                    self.search_rx = None;
                    self.error = Some(error);
                }
                Ok(Reply::Source { .. }) => {}
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.search_rx = None,
            }
        }
        if let Some(rx) = &self.source_rx {
            match rx.try_recv() {
                Ok(Reply::Source { name, result }) => {
                    self.source_rx = None;
                    self.loading = None;
                    match result {
                        Ok(code) => self.ready = Some((name, code)),
                        Err(error) => self.error = Some(error),
                    }
                }
                Ok(Reply::Search(_)) => {}
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.source_rx = None;
                    self.loading = None;
                }
            }
        }
    }

    fn cached(&self, code_id: &str) -> Option<String> {
        let path = self.cache.as_ref()?.join("scripts").join(format!("{code_id}.pine"));
        std::fs::read_to_string(path).ok()
    }
}

fn fetch_search(query: &str) -> Result<Vec<Entry>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let text = agent
        .get(QUERY)
        .query("text", query)
        .query("pageQuantity", PAGE_QUANTITY)
        .call()
        .map_err(|error| format!("LuxAlgo search failed: {error}"))?
        .into_string()
        .map_err(|error| format!("LuxAlgo search failed: {error}"))?;
    parse_results(&text)
}

fn parse_results(text: &str) -> Result<Vec<Entry>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("LuxAlgo search failed: {error}"))?;
    let items = value
        .pointer("/data/indicators")
        .and_then(|items| items.as_array())
        .map(|items| items.iter().filter_map(entry).collect())
        .unwrap_or_default();
    Ok(items)
}

fn entry(item: &serde_json::Value) -> Option<Entry> {
    Some(Entry {
        code_id: item["pineScriptCodeId"].as_str()?.to_owned(),
        name: item["name"].as_str()?.to_owned(),
        family: item["family"].as_str().unwrap_or_default().to_owned(),
        description: item["description"].as_str().unwrap_or_default().to_owned(),
    })
}

fn fetch_source(code_id: &str, cache: &Option<PathBuf>) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let text = agent
        .get(&format!("{SCRIPT}/{code_id}"))
        .call()
        .map_err(|error| format!("LuxAlgo source failed: {error}"))?
        .into_string()
        .map_err(|error| format!("LuxAlgo source failed: {error}"))?;
    let code = parse_source(&text)?;
    if let Some(dir) = cache {
        let dir = dir.join("scripts");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("{code_id}.pine")), &code);
    }
    Ok(code)
}

fn parse_source(text: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("LuxAlgo source failed: {error}"))?;
    Ok(value
        .pointer("/data/code")
        .and_then(|code| code.as_str())
        .ok_or_else(|| "LuxAlgo returned no source".to_owned())?
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_json_yields_the_cards_the_window_draws() {
        let text = r#"{"data":{"indicators":[
            {"name":"ZLEMA","pineScriptCodeId":"abc","family":"trend","description":"d"},
            {"slug":"without-a-source"}
        ]}}"#;
        let items = parse_results(text).expect("parsed");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "ZLEMA");
        assert_eq!(items[0].code_id, "abc");
        assert_eq!(items[0].family, "trend");
    }

    #[test]
    fn the_source_json_is_the_pine_code() {
        let text = r#"{"data":{"code":"//@version=6\nindicator(\"X\")"}}"#;
        assert_eq!(
            parse_source(text).expect("parsed"),
            "//@version=6\nindicator(\"X\")"
        );
    }
}
