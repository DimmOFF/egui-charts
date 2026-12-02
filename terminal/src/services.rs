//! The host's services and outputs, and their wiring into the chart slots.

use super::Terminal;
use egui_charts::services::{
    Alerts, Broker, Chats, Marks, Notifications, Quotes, Signals, Storage, SymbolSearch,
};
use egui_charts::ui::export::ExportFormat;
use egui_charts::ui::trading::BrokerTile;
use std::path::PathBuf;
use std::sync::Arc;

/// A Capital.com login entered in App Settings.
#[derive(Clone, Debug, Default)]
pub struct CapitalLogin {
    pub api_key: String,
    pub identifier: String,
    pub password: String,
}

/// Validates a Capital.com login and switches the feed to it. Called off the UI thread.
pub trait CapitalConnect: Send + Sync {
    /// Saves and applies `login`, or returns why it was rejected.
    fn connect(&self, login: CapitalLogin) -> Result<(), String>;

    /// Whether a saved login is already in use, so the dialog opens as connected.
    fn connected(&self) -> bool {
        false
    }
}

/// A finished export, for the host to save. The library writes no files.
#[derive(Clone, Debug)]
pub struct ExportFile {
    /// Suggested file name, with its extension.
    pub name: String,
    /// The destination entered in the export dialog, if any.
    pub path: Option<PathBuf>,
    /// What to write.
    pub contents: ExportContents,
    /// Whether the host should open the saved image in a viewer or browser tab.
    pub open: bool,
}

/// The contents of an [`ExportFile`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ExportContents {
    /// An encoded PNG image.
    Png(Vec<u8>),
    /// Text, such as CSV.
    Text(String),
}

type Save = Box<dyn FnMut(ExportFile) -> Result<(), String>>;
type Play = Box<dyn FnMut(&str, f32)>;

/// What the host supplied. Each service is handed to the components that consume it.
#[derive(Default)]
pub(super) struct Services {
    pub(super) symbol_search: Option<Arc<dyn SymbolSearch>>,
    pub(super) storage: Option<Arc<dyn Storage>>,
    pub(super) alerts: Option<Arc<dyn Alerts>>,
    pub(super) brokers: Vec<(BrokerTile, Arc<dyn Broker>)>,
    pub(super) signals: Vec<Arc<dyn Signals>>,
    pub(super) marks: Option<Arc<dyn Marks>>,
    pub(super) quotes: Option<Arc<dyn Quotes>>,
    pub(super) notifications: Option<Arc<dyn Notifications>>,
    pub(super) chats: Option<Arc<dyn Chats>>,
    pub(super) capital_connect: Option<Arc<dyn CapitalConnect>>,
    pub(super) export_formats: &'static [ExportFormat],
    pub(super) save: Option<Save>,
    pub(super) sounds: Vec<String>,
    pub(super) play: Option<Play>,
}

impl Terminal {
    /// Connects chart slot `index` to the services the chart consumes.
    pub(super) fn wire_slot(&mut self, index: usize) {
        let services = &self.services;
        let values_tooltip = self.values_tooltip_on();
        let chart = &mut self.charts[index];
        chart.config_mut().skip_background = true;
        // A chart the library hands over with the readout on must follow the toolbar switch.
        chart.set_tooltip_enabled(values_tooltip);
        chart.set_tooltip_on_long_press(values_tooltip);
        if let Some(storage) = &services.storage {
            chart.set_storage(storage.clone());
        }
        chart.set_mark_source(services.marks.clone());
        chart.set_signal_sources(services.signals.clone());
    }
}
