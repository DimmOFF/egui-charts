//! FXCM's public candle files as an egui-charts feed. FXCM publishes one gzipped CSV per
//! instrument and week for one-minute (`m1`) and one-hour (`H1`) candles; coarser intervals are
//! folded from those two.
//!
//! FXCM publishes no live stream here, so a chart draws its history and the watchlist has no
//! FXCM quote. A token-based REST feed can be added once a token is stored.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, NaiveDateTime, TimeZone, Utc};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, HistoryPage, HistoryRequest, Reply,
};
use egui_charts::model::{Bar, Instrument, SymbolType, Timeframe};
use egui_charts_terminal::DATA_PROVIDERS;

use super::catalog::Symbols;
use super::deriv_feed::TIMEFRAMES;

/// The prefix that keeps an FXCM symbol apart from another venue's symbol.
pub const PREFIX: &str = "FXCM:";

/// FXCM's public candle files, by instrument.
const CANDLES: &str = "https://candledata.fxcorporate.com";

/// The instruments the public files carry.
const SYMBOLS: &[(&str, &str)] = &[
    ("AUDCAD", "AUD/CAD"),
    ("AUDCHF", "AUD/CHF"),
    ("AUDJPY", "AUD/JPY"),
    ("AUDNZD", "AUD/NZD"),
    ("AUDUSD", "AUD/USD"),
    ("CADCHF", "CAD/CHF"),
    ("CADJPY", "CAD/JPY"),
    ("EURAUD", "EUR/AUD"),
    ("EURCHF", "EUR/CHF"),
    ("EURGBP", "EUR/GBP"),
    ("EURJPY", "EUR/JPY"),
    ("EURNZD", "EUR/NZD"),
    ("EURUSD", "EUR/USD"),
    ("GBPAUD", "GBP/AUD"),
    ("GBPCAD", "GBP/CAD"),
    ("GBPCHF", "GBP/CHF"),
    ("GBPJPY", "GBP/JPY"),
    ("GBPNZD", "GBP/NZD"),
    ("GBPUSD", "GBP/USD"),
    ("NZDCAD", "NZD/CAD"),
    ("NZDCHF", "NZD/CHF"),
    ("NZDJPY", "NZD/JPY"),
    ("NZDUSD", "NZD/USD"),
    ("USDCAD", "USD/CAD"),
    ("USDCHF", "USD/CHF"),
    ("USDJPY", "USD/JPY"),
    ("USDTRY", "USD/TRY"),
];

/// How many weekly files one history request reads at most.
const MAX_FILES: usize = 20;

/// Whether `symbol` names an FXCM instrument.
pub fn is_fxcm(symbol: &str) -> bool {
    symbol
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// The exchange's own spelling of `symbol`.
fn api_symbol(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, name)| name)
}

/// The interval FXCM publishes for `timeframe`, and the interval those candles actually are.
fn resolution(timeframe: Timeframe) -> (&'static str, Timeframe) {
    match timeframe {
        Timeframe::Hour1 => ("H1", Timeframe::Hour1),
        Timeframe::Min5 => ("m1", Timeframe::Min1),
        Timeframe::Min15 => ("m1", Timeframe::Min1),
        Timeframe::Min30 => ("m1", Timeframe::Min1),
        Timeframe::Hour4 => ("H1", Timeframe::Hour1),
        Timeframe::Day1 => ("H1", Timeframe::Hour1),
        Timeframe::Week1 | Timeframe::Weeks(_) => ("H1", Timeframe::Hour1),
        Timeframe::Month1 | Timeframe::Months(_) => ("H1", Timeframe::Hour1),
        Timeframe::Custom(seconds) if seconds.get() >= 3600 => ("H1", Timeframe::Hour1),
        _ => ("m1", Timeframe::Min1),
    }
}

/// The weekly candle files, decoded once per process.
pub struct FxcmApi {
    cache: Mutex<HashMap<String, Arc<Vec<Bar>>>>,
    agent: ureq::Agent,
}

impl FxcmApi {
    pub fn new() -> Arc<Self> {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .build();
        Arc::new(Self {
            cache: Mutex::new(HashMap::new()),
            agent,
        })
    }

    fn week(&self, period: &str, symbol: &str, year: i32, week: u32) -> Arc<Vec<Bar>> {
        let key = format!("{period}:{symbol}:{year}:{week}");
        if let Some(bars) = self
            .cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .cloned()
        {
            return bars;
        }
        let bars = Arc::new(self.fetch(period, symbol, year, week).unwrap_or_else(|error| {
            // A week without a file is a holiday; a network error is not, but the page still
            // answers with the weeks that did load.
            eprintln!("FXCM {symbol} {period} {year}/{week} error: {error}");
            Vec::new()
        }));
        self.cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key, Arc::clone(&bars));
        bars
    }

    fn fetch(
        &self,
        period: &str,
        symbol: &str,
        year: i32,
        week: u32,
    ) -> Result<Vec<Bar>, FeedError> {
        let url = format!("{CANDLES}/{period}/{symbol}/{year}/{week}.csv.gz");
        let response = match self.agent.get(&url).call() {
            Ok(response) => response,
            // Weeks the service does not publish, such as the week in progress, have no file.
            Err(ureq::Error::Status(404, _)) => return Ok(Vec::new()),
            Err(ureq::Error::Transport(error)) => {
                return Err(FeedError::Network(error.to_string()));
            }
            Err(error) => return Err(FeedError::Other(error.to_string())),
        };
        let mut text = String::new();
        flate2::read::GzDecoder::new(response.into_reader())
            .read_to_string(&mut text)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        Ok(parse_csv(&text))
    }

    /// The source bars of `request`, read from the weeks before its end.
    pub fn history(&self, request: &HistoryRequest) -> Result<HistoryPage, FeedError> {
        let (period, source) = resolution(request.timeframe);
        let symbol = api_symbol(&request.symbol).to_uppercase();
        let count = request.count.max(1);
        let ratio = (request.timeframe.duration_ms() / source.duration_ms()).max(1);
        let wanted = count
            .saturating_mul(usize::try_from(ratio).unwrap_or(usize::MAX))
            .max(count);
        let end = request.before.unwrap_or_else(Utc::now);
        let mut date = end.date_naive();
        let mut bars: Vec<Bar> = Vec::new();
        // Read whole weeks backwards until the page is full or the files run out.
        for _ in 0..MAX_FILES {
            let iso = date.iso_week();
            let week = self.week(period, &symbol, iso.year(), iso.week());
            bars.extend(week.iter().cloned());
            if bars.len() >= wanted {
                break;
            }
            date -= chrono::TimeDelta::days(7);
        }
        bars.sort_by_key(|bar| bar.time);
        bars.dedup_by_key(|bar| bar.time);
        bars.retain(|bar| request.before.is_none_or(|before| bar.time < before));
        if let Some(since) = request.since {
            bars.retain(|bar| bar.time >= since);
        }
        // Keep the newest bars of the range, as the trait asks.
        if bars.len() > wanted {
            bars.drain(..bars.len() - wanted);
        }
        let bars = if request.timeframe == source {
            bars
        } else {
            egui_charts::data::resample(&bars, source, request.clock.clone()).ok_or_else(|| {
                FeedError::InvalidData(format!(
                    "FXCM {} bars do not fold into {}",
                    source.as_str(),
                    request.timeframe.as_str()
                ))
            })?
        };
        // Public files stop a week behind live, so this is all the history one request has; a
        // scroll back asks again at the older range instead of paging in a loop.
        Ok(HistoryPage::new(bars, true))
    }
}

/// Parses one candle file: `DateTime,BidOpen,BidHigh,BidLow,BidClose,AskOpen,AskHigh,AskLow,AskClose`.
fn parse_csv(text: &str) -> Vec<Bar> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split(',');
            let time = NaiveDateTime::parse_from_str(fields.next()?, "%m/%d/%Y %H:%M:%S%.f").ok()?;
            let bid_open: f64 = fields.next()?.parse().ok()?;
            let bid_high: f64 = fields.next()?.parse().ok()?;
            let bid_low: f64 = fields.next()?.parse().ok()?;
            let bid_close: f64 = fields.next()?.parse().ok()?;
            let ask_open: f64 = fields.next()?.parse().ok()?;
            let ask_high: f64 = fields.next()?.parse().ok()?;
            let ask_low: f64 = fields.next()?.parse().ok()?;
            let ask_close: f64 = fields.next()?.parse().ok()?;
            let mid = |bid: f64, ask: f64| {
                let price = (bid + ask) / 2.0;
                (bid > 0.0 && ask > 0.0 && price.is_finite()).then_some(price)
            };
            let open = mid(bid_open, ask_open)?;
            let high = mid(bid_high, ask_high)?;
            let low = mid(bid_low, ask_low)?;
            let close = mid(bid_close, ask_close)?;
            Some(Bar::new(Utc.from_utc_datetime(&time), open, high, low, close, 0.0))
        })
        .collect()
}

/// Candle history of FXCM's public files.
pub struct FxcmFeed {
    symbols: Symbols,
    api: Arc<FxcmApi>,
}

impl FxcmFeed {
    pub fn new(symbols: Symbols, api: Arc<FxcmApi>) -> Self {
        Self { symbols, api }
    }
}

impl Datafeed for FxcmFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["FXCM".to_owned()])
            .with_symbol_types([SymbolType::Forex])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange("FXCM")
                .with_symbol_type(SymbolType::Forex)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let api = Arc::clone(&self.api);
        let symbol = request.symbol.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("fxcm-history-{}", api_symbol(&symbol)))
            .spawn(move || match api.history(&request) {
                Ok(page) => {
                    eprintln!("FXCM history returned {} candles", page.bars.len());
                    let _ = reply.send(Ok(page));
                }
                Err(error) => {
                    eprintln!("FXCM history error: {error}");
                    let _ = reply.send(Err(error));
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start FXCM history worker: {error}");
        }
    }
}

fn instrument(symbol: &str, description: &str) -> Instrument {
    Instrument::new(format!("{PREFIX}{symbol}"))
        .with_description(description)
        .with_exchange("FXCM")
        .with_source(DATA_PROVIDERS[8])
        .with_symbol_type(SymbolType::Forex)
}

/// The instruments the public files carry, for the symbol search.
pub fn instruments() -> Vec<Instrument> {
    SYMBOLS
        .iter()
        .map(|(symbol, description)| instrument(symbol, description))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse_csv, resolution};
    use egui_charts::model::Timeframe;

    #[test]
    fn a_candle_file_yields_mid_prices() {
        let text = "DateTime,BidOpen,BidHigh,BidLow,BidClose,AskOpen,AskHigh,AskLow,AskClose\n\
                    01/04/2026 22:07:00.000,1.0,1.2,0.9,1.1,1.1,1.3,1.0,1.2\n\
                    01/04/2026 22:08:00.000,0,0,0,0,0,0,0,0\n";
        let bars = parse_csv(text);
        assert_eq!(bars.len(), 1, "a closed-market row is dropped");
        assert!((bars[0].open - 1.05).abs() < 1e-9);
        assert!((bars[0].close - 1.15).abs() < 1e-9);
    }

    #[test]
    fn intraday_bars_come_from_minute_candles() {
        assert_eq!(resolution(Timeframe::Min5), ("m1", Timeframe::Min1));
        assert_eq!(resolution(Timeframe::Hour1), ("H1", Timeframe::Hour1));
        assert_eq!(resolution(Timeframe::Hour4), ("H1", Timeframe::Hour1));
        assert_eq!(resolution(Timeframe::Day1), ("H1", Timeframe::Hour1));
    }
}
