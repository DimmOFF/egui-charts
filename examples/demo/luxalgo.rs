//! The LuxAlgo Library: search the public catalog and add a fetched Pine script to the chart.
//!
//! The sources are cached in `config/luxalgo/scripts/`, apart from the user's own
//! `config/pinescript/` store, so clearing the cache never touches a user script.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui_charts::ui::dialogs::indicator_dialog::{IndicatorLibrary, LibraryEntry};

const QUERY: &str = "https://app.luxalgo.com/api/library/indicators/query";
const SCRIPT: &str = "https://app.luxalgo.com/api/library/pinescript";
const PAGE_QUANTITY: &str = "50";
const DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Clone)]
struct Entry {
    code_id: String,
    name: String,
    family: String,
    description: String,
    image: Option<String>,
}

enum Reply {
    Search {
        query: String,
        result: Result<Vec<Entry>, String>,
    },
    Source {
        name: String,
        result: Result<String, String>,
    },
}

pub struct LuxAlgo {
    /// The trimmed query the dialog last typed.
    query: String,
    debounce_at: Option<Instant>,
    results: Vec<Entry>,
    search_rx: Option<Receiver<Reply>>,
    source_rx: Option<Receiver<Reply>>,
    /// The source is fetched and waits for the next frame to compile into the chart.
    ready: Option<(String, String)>,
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
            query: String::new(),
            debounce_at: None,
            results: Vec::new(),
            search_rx: None,
            source_rx: None,
            ready: None,
            error: None,
            cache,
        }
    }

    /// Starts a search, waiting out the debounce before the request leaves.
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_owned();
        if query == self.query {
            return;
        }
        self.query = query;
        self.error = None;
        self.results.clear();
        if self.query.is_empty() {
            self.debounce_at = None;
        } else {
            self.debounce_at = Some(Instant::now() + DEBOUNCE);
        }
    }

    /// Polls the network replies and asks the table to run the debounce and the spinner.
    pub fn update(&mut self, ctx: &egui::Context) {
        self.poll();
        if self
            .debounce_at
            .is_some_and(|at| Instant::now() >= at && self.search_rx.is_none())
        {
            self.debounce_at = None;
            self.spawn_search();
        }
        if self.debounce_at.is_some() || self.search_rx.is_some() || self.source_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// The dialog's Vela page: the results of the last query and whether a request is running.
    pub fn library(&self) -> IndicatorLibrary {
        IndicatorLibrary {
            entries: self
                .results
                .iter()
                .map(|entry| LibraryEntry {
                    id: entry.code_id.clone(),
                    name: entry.name.clone(),
                    family: entry.family.clone(),
                    description: entry.description.clone(),
                    image: entry.image.clone(),
                })
                .collect(),
            loading: self.debounce_at.is_some()
                || self.search_rx.is_some()
                || self.source_rx.is_some(),
            error: self.error.clone(),
        }
    }

    /// Fetches the source of the entry the user added, from the cache when it is there.
    pub fn add(&mut self, code_id: &str, name: &str) {
        if self.source_rx.is_some() {
            return;
        }
        self.error = None;
        match self.cached(code_id) {
            Some(code) => self.ready = Some((name.to_owned(), code)),
            None => self.request_source(code_id, name),
        }
    }

    /// The fetched script waiting to be stored and pushed to the chart.
    pub fn take_ready(&mut self) -> Option<(String, String)> {
        self.ready.take()
    }

    /// Reports a fetched script this engine cannot run.
    pub fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    fn spawn_search(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.search_rx = Some(rx);
        let query = self.query.clone();
        std::thread::spawn(move || {
            let result = fetch_search(&query);
            let _ = tx.send(Reply::Search { query, result });
        });
    }

    fn request_source(&mut self, code_id: &str, name: &str) {
        let (tx, rx) = mpsc::channel();
        self.source_rx = Some(rx);
        let name = name.to_owned();
        let code_id = code_id.to_owned();
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            let result = fetch_source(&code_id, &cache);
            let _ = tx.send(Reply::Source { name, result });
        });
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.search_rx {
            match rx.try_recv() {
                Ok(Reply::Search { query, result }) => {
                    self.search_rx = None;
                    if query == self.query {
                        match result {
                            Ok(items) => {
                                self.results = items;
                                self.error = None;
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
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
                    match result {
                        Ok(code) => self.ready = Some((name, code)),
                        Err(error) => self.error = Some(error),
                    }
                }
                Ok(Reply::Search { .. }) => {}
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.source_rx = None,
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
        image: item["imageUrl"].as_str().map(encode_image_url),
    })
}

/// Older catalog images carry raw spaces and parentheses, as in `image (39).png`; the HTTP
/// loader sends the URI as written, so encode what a request cannot carry.
fn encode_image_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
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
    fn the_catalog_json_yields_the_cards_the_dialog_draws() {
        let text = r#"{"data":{"indicators":[
            {"name":"ZLEMA","pineScriptCodeId":"abc","family":"trend","description":"d","imageUrl":"https://cdn/image (39).png"},
            {"slug":"without-a-source"}
        ]}}"#;
        let items = parse_results(text).expect("parsed");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "ZLEMA");
        assert_eq!(items[0].code_id, "abc");
        assert_eq!(items[0].family, "trend");
        assert_eq!(
            items[0].image.as_deref(),
            Some("https://cdn/image%20%2839%29.png")
        );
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
