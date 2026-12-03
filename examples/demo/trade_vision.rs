//! Full egui-charts terminal on Deriv's and Binance's public endpoints, Capital.com's API and the
//! local MetaTrader 5 terminal when one runs.
//!
//! Run natively with `cargo run --release --bin TradeVision`.

// The release build is a window, not a console application. Debug keeps the console for its logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "binance_feed.rs"]
mod binance_feed;
#[path = "capital_feed.rs"]
mod capital_feed;
#[path = "catalog.rs"]
mod catalog;
#[path = "combined.rs"]
mod combined;
#[path = "deriv_feed.rs"]
mod deriv_feed;
#[path = "deriv_services.rs"]
mod deriv_services;
#[path = "luxalgo.rs"]
mod luxalgo;
#[path = "mt5_feed.rs"]
mod mt5_feed;
#[path = "providers.rs"]
mod providers;

use catalog::Catalog;
use combined::{CombinedFeed, CombinedQuotes};
use deriv_services::FileStorage;
use egui_charts::icons::icons;
use egui_charts::model::Timeframe;
use egui_charts::services::{AlertEngine, DataProviders};
use egui_charts::ui::dialogs::indicator_dialog::IndicatorDialogAction;
use egui_charts::ui::export::ExportFormat;
use egui_charts::ui::widget_bar::{WidgetBarSection, WidgetBarWidget};
use egui_charts::widget::SeriesId;
use egui_charts::widget::settings::ChartSettingsState;
use egui_charts_pine::PineScripts;
use egui_charts_terminal::{ExportContents, Terminal};
use providers::Providers;
use std::sync::Arc;

const SYMBOL: &str = "R_100";

/// The right-rail entry that opens the Pine editor; the terminal's own host widgets use ids near
/// `u64::MAX`.
const PINE_WIDGET: u64 = 1;

/// The right-rail entry that opens the strategy tester.
const TESTER_WIDGET: u64 = 2;

/// How long a closing window waits for the pending writes to land.
const FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The window and taskbar icon, from the asset the build also puts on the executable.
fn window_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("assets/icon.png"))
        .expect("assets/icon.png decodes")
        .into_rgba8();
    let (width, height) = image.dimensions();
    egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }
}

/// How long the window waits for the catalogues before it opens with what arrived.
const LOAD_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

fn main() -> eframe::Result {
    // rustls cannot pick a provider when dependency feature sets are unified; use the ring one.
    let _ = rustls::crypto::ring::default_provider().install_default();

    // The catalogues decide which venue serves a symbol. Opening the window before they arrive
    // sent a saved Binance or MT5 symbol to Deriv, which answered `InvalidSymbol`, and the chart
    // only recovered when the symbol was picked again. The settings gate every venue, so the
    // feeds, the quotes and the search share them.
    let providers = Providers::default();
    let catalog = Arc::new(Catalog::load(providers.clone()));
    // The providers the gate holds, as the terminal reported them on the last frame.
    let mut data_providers = DataProviders::default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // A valid app id gives eframe a storage folder it can actually create, so the
            // window size and position come back on the next launch.
            .with_app_id("TradeVision")
            .with_inner_size([1440.0, 900.0])
            .with_icon(Arc::new(window_icon())),
        ..Default::default()
    };
    let mut terminal: Option<Terminal> = None;
    let mut pine = PineScripts::load("TradeVision");
    let mut library = luxalgo::LuxAlgo::new();
    let started = std::time::Instant::now();
    let mut flushing = false;
    let mut deadline: Option<std::time::Instant> = None;
    let mut scale_off = false;
    eframe::run_ui_native(
        "TradeVision: Deriv + Binance + MT5 + Capital.com",
        options,
        move |ui, _frame| {
            // The factory captures the frame context when it is built, and scripts added from
            // the study list must run off the frame, before the editor was ever opened.
            pine.attach(ui.ctx());
            // Decode the Vela preview images and fetch them over HTTPS.
            egui_extras::install_image_loaders(ui.ctx());
            if terminal.is_none() {
                if !catalog.is_ready() && started.elapsed() < LOAD_LIMIT {
                    ui.centered_and_justified(|ui| {
                        ui.spinner();
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                terminal = Some(build_terminal(
                    catalog.clone(),
                    providers.clone(),
                    pine.factory(),
                ));
            }
            let terminal = terminal.as_mut().expect("the terminal was built above");
            // A provider switch gates every venue before anything asks for data again, so the
            // watchlist and the charts resubscribe under the settings the user chose.
            let providers_now = terminal.data_providers().clone();
            if providers_now != data_providers {
                data_providers = providers_now;
                providers.set(&data_providers);
                // A pinned broker clock dates every MT5 bar, so it lands before the reload.
                catalog.mt5().set_clock_offset(
                    data_providers
                        .mt5_utc_offset_minutes
                        .map(|minutes| i64::from(minutes) * 60),
                );
                terminal.reload_feeds();
            }
            // A docked editor takes its width from the window before the terminal draws its
            // frame, so the terminal's right rail ends up to its left, as in the reference.
            let on_chart = pine.on_chart(terminal.chart());
            if pine.show(ui, on_chart) {
                terminal.set_indicator_factory(pine.factory());
            }
            // The Vela page asks for a search and an add; the host answers with the fetched
            // script and feeds the results back into the dialog.
            library.update(ui.ctx());
            if let Some((name, source)) = library.take_ready() {
                if pine.add_library_script(&name, &source) {
                    terminal.set_indicator_factory(pine.factory());
                } else {
                    library.fail(format!("{name} uses Pine this engine does not run yet"));
                }
            }
            terminal.set_indicator_library(Some(library.library()));
            // A save re-applies the edited script to the studies already on the chart.
            for (name, source) in pine.take_changed_scripts() {
                terminal.reload_script(&name, &source);
            }
            // Add to chart and Update compile the script and hand it over from the editor.
            if let Some(push) = pine.take_chart_push() {
                let chart = terminal.chart_mut();
                if let Some(replace) = push.replace {
                    chart.remove_series(replace);
                }
                let id = chart.add_indicator(push.indicator);
                if let Some(caption) = push.caption {
                    chart.set_indicator_inputs(id, caption);
                }
            }
            // Actions the terminal leaves to its host: host entries and those without a default.
            for action in terminal.show(ui) {
                match &action {
                    egui_charts_terminal::Action::WidgetBar(
                        egui_charts::ui::widget_bar::WidgetBarAction::WidgetClicked(PINE_WIDGET),
                    ) => pine.open = !pine.open,
                    // The tester runs on the chart in front, so it takes the dock below it.
                    egui_charts_terminal::Action::WidgetBar(
                        egui_charts::ui::widget_bar::WidgetBarAction::WidgetClicked(TESTER_WIDGET),
                    ) => terminal.open_strategy_tester(),
                    // The Vela page of the indicator dialog searches and adds through the host.
                    egui_charts_terminal::Action::Indicators(
                        IndicatorDialogAction::SearchLibrary(query),
                    ) => library.search(query),
                    egui_charts_terminal::Action::Indicators(
                        IndicatorDialogAction::AddLibrary { id, name },
                    ) => library.add(id, name),
                    // The legend's edit button opens the script on the chart in the editor.
                    egui_charts_terminal::Action::EditScript(name) => pine.open_script(name),
                    _ => {}
                }
            }
            // The data provider switches gate every venue on its next request.
            providers.set(terminal.data_providers());
            // Charts open with a manual price scale. The empty chart has no range to freeze
            // yet, so this waits for its first bars. Once only: afterwards the user's own
            // auto-scale choice stands.
            if !scale_off && !terminal.chart().bars(SeriesId::MAIN).is_empty() {
                scale_off = true;
                let mut settings = ChartSettingsState::from_chart(terminal.chart());
                settings.scales_and_lines.auto_scale = false;
                if let Err(error) = settings.apply_to_chart(terminal.chart_mut()) {
                    eprintln!("Could not turn auto-scale off: {error}");
                }
            }
            // The rail entry stays lit exactly while its window is open, however it was closed.
            terminal.widget_bar_mut().active_widget = pine.open.then_some(PINE_WIDGET);
            // Keep the window open until the pending writes land, at most `FLUSH_TIMEOUT`.
            if ui.input(|input| input.viewport().close_requested()) && !flushing {
                flushing = true;
                deadline = Some(std::time::Instant::now() + FLUSH_TIMEOUT);
            }
            if !flushing {
                return;
            }
            let too_late = deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
            if terminal.flush_storage() || too_late {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ui.ctx().request_repaint();
            }
        },
    )
}

/// The terminal every venue serves symbols through.
fn build_terminal(
    catalog: Arc<Catalog>,
    providers: Providers,
    factory: egui_charts::studies::IndicatorFactory,
) -> Terminal {
    let binance_symbols = catalog.binance();
    let deriv_symbols = catalog.deriv();
    let capital_symbols = catalog.capital();
    let capital_api = catalog.capital_api();
    let capital_connect =
        capital_feed::Connector::new(Arc::clone(&capital_api), capital_symbols.clone());
    let mt5 = catalog.mt5();
    let mut terminal = Terminal::new(Arc::new(CombinedFeed::new(
        SYMBOL,
        deriv_symbols.clone(),
        binance_symbols.clone(),
        capital_symbols,
        Arc::clone(&capital_api),
        Arc::clone(&mt5),
        providers.clone(),
    )))
    .with_symbol(SYMBOL)
    .with_timeframe(Timeframe::Min1)
    .with_symbol_search(catalog)
    .with_symbol_recents(false)
    .with_capital_connect(capital_connect)
    .with_quotes(Arc::new(CombinedQuotes::new(
        binance_symbols,
        deriv_symbols,
        capital_api,
        mt5,
        providers,
    )))
    .with_alerts(Arc::new(AlertEngine::new()))
    .with_indicator_factory(factory)
    .with_storage(Arc::new(FileStorage::open()))
    .with_file_export(
        &[ExportFormat::Png, ExportFormat::Svg, ExportFormat::Csv],
        |file| {
            let path = file
                .path
                .unwrap_or_else(|| std::env::temp_dir().join(&file.name));
            let written = match file.contents {
                ExportContents::Png(bytes) => std::fs::write(&path, bytes),
                ExportContents::Text(text) => std::fs::write(&path, text),
                _ => return Err("Unsupported export contents".into()),
            };
            written.map_err(|error| format!("Could not save {}: {error}", path.display()))
        },
    );
    // Deriv's public candles carry no volume; Binance's do.
    terminal.chart_mut().config_mut().show_volume = false;
    // TradingView-like wheel zoom: the plain wheel keeps the right bar in place, Ctrl/Cmd zooms
    // around the pointer.
    let mut chart_options = terminal.chart().chart_options().clone();
    chart_options.time_scale.right_bar_stays_on_scroll = true;
    terminal.chart_mut().set_chart_options(chart_options);
    // The Pine editor sits on the right rail, as in the reference terminal.
    terminal.widget_bar_mut().widgets.push(
        WidgetBarWidget::new(
            PINE_WIDGET,
            icons::CODE,
            "Pine Editor",
            WidgetBarSection::Bottom,
        )
        // The code glyph is narrower than the bar's icons; size it so their widths match.
        .with_icon_size(34.0),
    );
    terminal.widget_bar_mut().widgets.push(WidgetBarWidget::new(
        TESTER_WIDGET,
        icons::CHART_LINE_MARKERS,
        "Strategy Tester",
        WidgetBarSection::Bottom,
    ));
    terminal
}
