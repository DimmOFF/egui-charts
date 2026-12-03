//! Alpaca's market data as an egui-charts feed: the US-equity catalogue, REST bars and the
//! IEX (or SIP) trade stream.
//!
//! Credentials come from `APCA_API_KEY_ID` and `APCA_API_SECRET_KEY`, or from `alpaca.json`
//! beside the settings in `config/`. Without them the usual tickers are listed and any request
//! says the login is missing.

use std::sync::Arc;
use std::time::Duration;

use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, FeedStatus, HistoryPage, HistoryRequest, Reply,
    Subscription,
};
use egui_charts::model::{Bar, Instrument, Quote, SymbolType, Tick, Timeframe};
use egui_charts::services::{Events, Quotes};
use egui_charts_terminal::DATA_PROVIDERS;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::catalog::Symbols;
use super::deriv_feed::TIMEFRAMES;

/// The prefix that keeps an Alpaca symbol apart from another venue's symbol.
pub const PREFIX: &str = "ALPACA:";

/// The data API and the account API the assets come from.
const DATA: &str = "https://data.alpaca.markets/v2";
const ACCOUNT: &str = "https://paper-api.alpaca.markets/v2";

/// Alpaca serves at most this many bars per request.
const HISTORY_COUNT: usize = 1000;

/// How long a closed live stream waits before it connects again.
const LIVE_RETRY: Duration = Duration::from_secs(5);

/// The usual US tickers, shown before a login loads the account's own assets.
const SYMBOLS: &[(&str, &str)] = &[
    ("AAPL", "Apple Inc."),
    ("MSFT", "Microsoft Corporation"),
    ("NVDA", "NVIDIA Corporation"),
    ("AMZN", "Amazon.com, Inc."),
    ("GOOGL", "Alphabet Inc."),
    ("META", "Meta Platforms, Inc."),
    ("TSLA", "Tesla, Inc."),
    ("AMD", "Advanced Micro Devices, Inc."),
    ("NFLX", "Netflix, Inc."),
    ("SPY", "SPDR S&P 500 ETF Trust"),
    ("QQQ", "Invesco QQQ Trust"),
    ("IWM", "iShares Russell 2000 ETF"),
    ("DIA", "SPDR Dow Jones Industrial Average ETF"),
    ("JPM", "JPMorgan Chase & Co."),
    ("BAC", "Bank of America Corporation"),
    ("XOM", "Exxon Mobil Corporation"),
    ("UNH", "UnitedHealth Group Incorporated"),
    ("V", "Visa Inc."),
    ("WMT", "Walmart Inc."),
    ("DIS", "The Walt Disney Company"),
];

/// Whether `symbol` names an Alpaca instrument.
pub fn is_alpaca(symbol: &str) -> bool {
    symbol
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// The exchange's own spelling of `symbol`.
fn api_symbol(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, name)| name)
}

/// The login an Alpaca session needs.
#[derive(Clone)]
pub struct Credentials {
    key: String,
    secret: String,
    /// `iex` for the free feed, `sip` for the full one.
    feed: String,
}

impl Credentials {
    /// Reads the environment first, then `alpaca.json` beside the settings.
    pub fn load() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        let feed = || var("APCA_API_DATA_FEED").unwrap_or_else(|| "iex".to_owned());
        if let (Some(key), Some(secret)) = (var("APCA_API_KEY_ID"), var("APCA_API_SECRET_KEY")) {
            return Some(Self {
                key,
                secret,
                feed: feed(),
            });
        }
        let path = super::deriv_services::default_path()
            .parent()?
            .join("alpaca.json");
        let text = std::fs::read_to_string(path).ok()?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let file: serde_json::Value = serde_json::from_str(text).ok()?;
        let field = |name| {
            file.get(name)
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            key: field("key_id")?,
            secret: field("secret_key")?,
            feed: field("feed").unwrap_or_else(|| "iex".to_owned()),
        })
    }
}

/// The REST client shared by the catalogue, the history and the quote snapshots.
pub struct AlpacaApi {
    credentials: Option<Credentials>,
    agent: ureq::Agent,
}

impl AlpacaApi {
    pub fn new(credentials: Option<Credentials>) -> Arc<Self> {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        Arc::new(Self {
            credentials,
            agent,
        })
    }

    /// Whether a login was configured at all, so a missing catalogue is not reported as an error.
    pub fn configured(&self) -> bool {
        self.credentials.is_some()
    }

    fn get(&self, url: &str) -> Result<String, FeedError> {
        let credentials = self
            .credentials
            .as_ref()
            .ok_or_else(|| FeedError::Other("Alpaca credentials are not set".to_owned()))?;
        self.agent
            .get(url)
            .set("APCA-API-KEY-ID", &credentials.key)
            .set("APCA-API-SECRET-KEY", &credentials.secret)
            .set("Accept", "application/json")
            .call()
            .map_err(status_error)?
            .into_string()
            .map_err(|error| FeedError::Network(error.to_string()))
    }

    /// Every active US equity the account can see.
    pub fn assets(&self) -> Result<Vec<Instrument>, FeedError> {
        let body = self.get(&format!("{ACCOUNT}/assets?status=active&asset_class=us_equity"))?;
        let rows: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        let rows = rows
            .as_array()
            .ok_or_else(|| FeedError::InvalidData("Unexpected assets reply".to_owned()))?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                if row.get("tradable").and_then(|value| value.as_bool()) == Some(false) {
                    return None;
                }
                let symbol = row.get("symbol")?.as_str()?;
                let name = row
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or(symbol);
                Some(instrument(symbol, name))
            })
            .collect())
    }

    /// One page of bars for `request`.
    pub fn bars(&self, request: &HistoryRequest) -> Result<Vec<Bar>, FeedError> {
        let symbol = api_symbol(&request.symbol).to_uppercase();
        let count = request.count.clamp(1, HISTORY_COUNT);
        let mut url = format!(
            "{DATA}/stocks/{symbol}/bars?timeframe={}&limit={count}&adjustment=split",
            Self::timeframe(request.timeframe),
        );
        if let Some(credentials) = &self.credentials {
            url.push_str(&format!("&feed={}", credentials.feed));
        }
        if let Some(before) = request.before {
            url.push_str(&format!(
                "&end={}",
                before.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            ));
        }
        if let Some(since) = request.since {
            url.push_str(&format!(
                "&start={}",
                since.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            ));
        }
        let body = self.get(&url)?;
        Self::parse_bars(&body)
    }

    /// The timeframe Alpaca serves for `timeframe`.
    fn timeframe(timeframe: Timeframe) -> &'static str {
        match timeframe {
            Timeframe::Min1 => "1Min",
            Timeframe::Min5 => "5Min",
            Timeframe::Min15 => "15Min",
            Timeframe::Min30 => "30Min",
            Timeframe::Hour1 => "1Hour",
            Timeframe::Hour4 => "4Hour",
            Timeframe::Day1 => "1Day",
            Timeframe::Week1 => "1Week",
            Timeframe::Month1 | Timeframe::Months(_) => "1Month",
            Timeframe::Weeks(_) => "1Week",
            Timeframe::Custom(seconds) => match seconds.get() {
                120 => "1Min",
                180 => "1Min",
                600 => "5Min",
                7200 => "4Hour",
                _ => "1Min",
            },
            _ => "1Min",
        }
    }

    fn number(value: &serde_json::Value) -> Option<f64> {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    }

    fn bar(row: &serde_json::Value) -> Option<Bar> {
        let time = row.get("t")?.as_str()?.parse().ok()?;
        let open = Self::number(row.get("o")?)?;
        let high = Self::number(row.get("h")?)?;
        let low = Self::number(row.get("l")?)?;
        let close = Self::number(row.get("c")?)?;
        if ![open, high, low, close]
            .iter()
            .all(|price| price.is_finite())
        {
            return None;
        }
        let volume = row.get("v").and_then(Self::number).unwrap_or(0.0);
        Some(Bar::new(time, open, high, low, close, volume))
    }

    fn parse_bars(body: &str) -> Result<Vec<Bar>, FeedError> {
        let value: serde_json::Value = serde_json::from_str(body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        let rows = value
            .get("bars")
            .and_then(|bars| bars.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected bars reply".to_owned()))?;
        Ok(rows.iter().filter_map(Self::bar).collect())
    }

    /// The previous daily close and time of every symbol, in as few requests as the API allows.
    fn references(&self, symbols: &[String]) -> std::collections::HashMap<String, f64> {
        let mut references = std::collections::HashMap::new();
        for batch in symbols.chunks(100) {
            let list = batch
                .iter()
                .map(|symbol| api_symbol(symbol).to_uppercase())
                .collect::<Vec<_>>()
                .join(",");
            let feed = self
                .credentials
                .as_ref()
                .map(|credentials| format!("&feed={}", credentials.feed))
                .unwrap_or_default();
            let Ok(body) = self.get(&format!("{DATA}/stocks/snapshots?symbols={list}{feed}")) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
                continue;
            };
            let Some(map) = value.as_object() else {
                continue;
            };
            for (api, snapshot) in map {
                let close = snapshot
                    .get("prevDailyBar")
                    .and_then(|bar| bar.get("c"))
                    .and_then(Self::number)
                    .or_else(|| {
                        snapshot
                            .get("dailyBar")
                            .and_then(|bar| bar.get("o"))
                            .and_then(Self::number)
                    });
                if let Some(close) = close.filter(|close| close.is_finite() && *close > 0.0) {
                    references.insert(api.to_uppercase(), close);
                }
            }
        }
        references
    }

    /// A trade message's tick.
    fn trade(value: &serde_json::Value) -> Option<(String, Tick)> {
        if value.get("T").and_then(|kind| kind.as_str()) != Some("t") {
            return None;
        }
        let api = value.get("S")?.as_str()?;
        let price = Self::number(value.get("p")?)?;
        let size = value.get("s").and_then(Self::number).unwrap_or(0.0);
        let time = value.get("t")?.as_str()?.parse().ok()?;
        if !price.is_finite() || price <= 0.0 {
            return None;
        }
        Some((api.to_owned(), Tick::new(time, price, size, None)))
    }
}

fn status_error(error: ureq::Error) -> FeedError {
    match error {
        ureq::Error::Status(429, _) => FeedError::RateLimited { retry_after: None },
        ureq::Error::Status(401 | 403, _) => {
            FeedError::Other("Alpaca rejected the API key (HTTP 401)".to_owned())
        }
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            FeedError::Other(format!("Alpaca HTTP {code}: {body}"))
        }
        ureq::Error::Transport(error) => FeedError::Network(error.to_string()),
    }
}

/// Candle history and the live trade stream of Alpaca.
pub struct AlpacaFeed {
    symbols: Symbols,
    api: Arc<AlpacaApi>,
}

impl AlpacaFeed {
    pub fn new(symbols: Symbols, api: Arc<AlpacaApi>) -> Self {
        Self { symbols, api }
    }

    fn stream_url(api: &AlpacaApi) -> String {
        let feed = api
            .credentials
            .as_ref()
            .map(|credentials| credentials.feed.clone())
            .unwrap_or_else(|| "iex".to_owned());
        format!("wss://stream.data.alpaca.markets/v2/{feed}")
    }
}

impl Datafeed for AlpacaFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["Alpaca".to_owned()])
            .with_symbol_types([SymbolType::Stock, SymbolType::Fund])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange("Alpaca")
                .with_symbol_type(SymbolType::Stock)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let api = Arc::clone(&self.api);
        let symbol = request.symbol.clone();
        let count = request.count.clamp(1, HISTORY_COUNT);
        let spawn = std::thread::Builder::new()
            .name(format!("alpaca-history-{}", api_symbol(&symbol)))
            .spawn(move || match api.bars(&request) {
                Ok(bars) => {
                    eprintln!("Alpaca history returned {} candles", bars.len());
                    // The bars endpoint also answers with fewer bars than asked for when the
                    // range is exhausted, but without a page cursor this is the safe signal.
                    let end_of_history = bars.len() < count;
                    let _ = reply.send(Ok(HistoryPage::new(bars, end_of_history)));
                }
                Err(error) => {
                    eprintln!("Alpaca history error: {error}");
                    let _ = reply.send(Err(error));
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Alpaca history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let api = Arc::clone(&self.api);
        let api_symbol = api_symbol(&subscription.symbol).to_uppercase();
        let sink = subscription.sink;
        let spawn = std::thread::Builder::new()
            .name(format!("alpaca-stream-{api_symbol}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("Alpaca stream runtime error: {error}");
                        sink.set_status(FeedStatus::Disconnected);
                        return;
                    }
                };
                runtime.block_on(async {
                    while sink.is_active() {
                        sink.set_status(FeedStatus::Connecting);
                        let (mut ws, _) = match connect_async(AlpacaFeed::stream_url(&api)).await {
                            Ok(pair) => pair,
                            Err(error) => {
                                eprintln!("Alpaca live connection error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        if !authenticate(&mut ws, &api).await {
                            sink.set_status(FeedStatus::Disconnected);
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                        let subscribe = serde_json::json!({
                            "action": "subscribe",
                            "trades": [api_symbol],
                        });
                        if ws
                            .send(Message::Text(subscribe.to_string().into()))
                            .await
                            .is_err()
                        {
                            sink.set_status(FeedStatus::Disconnected);
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                        eprintln!("Alpaca live stream subscribed: {api_symbol}");
                        sink.set_status(FeedStatus::Live);
                        while sink.is_active() {
                            match ws.next().await {
                                Some(Ok(Message::Text(text))) => {
                                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                    else {
                                        continue;
                                    };
                                    for frame in value.as_array().into_iter().flatten() {
                                        if let Some((_, tick)) = AlpacaApi::trade(frame) {
                                            sink.push_tick(tick);
                                        }
                                    }
                                }
                                Some(Ok(Message::Ping(payload))) => {
                                    if ws.send(Message::Pong(payload)).await.is_err() {
                                        break;
                                    }
                                }
                                Some(Ok(Message::Close(_))) | None => break,
                                Some(Ok(_)) => {}
                                Some(Err(error)) => {
                                    eprintln!("Alpaca live WebSocket error: {error}");
                                    break;
                                }
                            }
                        }
                        sink.set_status(FeedStatus::Disconnected);
                        eprintln!("Alpaca live stream ended: {api_symbol}");
                        tokio::time::sleep(LIVE_RETRY).await;
                    }
                });
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Alpaca stream worker: {error}");
        }
    }
}

/// Sends the login and waits for the server to accept it.
async fn authenticate(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    api: &AlpacaApi,
) -> bool {
    let Some(credentials) = &api.credentials else {
        eprintln!("Alpaca credentials are not set");
        return false;
    };
    let auth = serde_json::json!({
        "action": "auth",
        "key": credentials.key,
        "secret": credentials.secret,
    });
    if ws
        .send(Message::Text(auth.to_string().into()))
        .await
        .is_err()
    {
        return false;
    }
    // The first frame says whether the login was accepted.
    match ws.next().await {
        Some(Ok(Message::Text(text))) => {
            let accepted = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|value| {
                    value
                        .as_array()?
                        .iter()
                        .find(|frame| frame.get("T").and_then(|kind| kind.as_str()) == Some("success"))
                        .cloned()
                })
                .is_some();
            if !accepted {
                eprintln!("Alpaca rejected the login: {text}");
            }
            accepted
        }
        _ => false,
    }
}

/// Watchlist quotes from one Alpaca trade stream, whose reference is the previous daily close.
pub struct AlpacaQuotes {
    api: Arc<AlpacaApi>,
}

impl AlpacaQuotes {
    pub fn new(api: Arc<AlpacaApi>) -> Self {
        Self { api }
    }
}

impl Quotes for AlpacaQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        if symbols.is_empty() {
            return;
        }
        let symbols = symbols.to_vec();
        let api = Arc::clone(&self.api);
        std::thread::spawn(move || {
            let by_api: std::collections::HashMap<String, String> = symbols
                .iter()
                .map(|symbol| (api_symbol(symbol).to_uppercase(), symbol.clone()))
                .collect();
            let mut references = api.references(&symbols);
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("Alpaca quotes runtime error: {error}");
                    return;
                }
            };
            runtime.block_on(async {
                while events.is_active() {
                    let (mut ws, _) = match connect_async(AlpacaFeed::stream_url(&api)).await {
                        Ok(pair) => pair,
                        Err(error) => {
                            eprintln!("Alpaca quotes connection error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    if !authenticate(&mut ws, &api).await {
                        tokio::time::sleep(LIVE_RETRY).await;
                        continue;
                    }
                    let list: Vec<&String> = by_api.keys().collect();
                    let subscribe = serde_json::json!({"action": "subscribe", "trades": list});
                    if ws
                        .send(Message::Text(subscribe.to_string().into()))
                        .await
                        .is_err()
                    {
                        tokio::time::sleep(LIVE_RETRY).await;
                        continue;
                    }
                    eprintln!("Alpaca quotes subscribed: {} symbols", by_api.len());
                    while events.is_active() {
                        match ws.next().await {
                            Some(Ok(Message::Text(text))) => {
                                let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                else {
                                    continue;
                                };
                                for frame in value.as_array().into_iter().flatten() {
                                    let Some((api_symbol, tick)) = AlpacaApi::trade(frame) else {
                                        continue;
                                    };
                                    let Some(symbol) = by_api.get(&api_symbol.to_uppercase())
                                    else {
                                        continue;
                                    };
                                    let reference = references
                                        .get(&api_symbol.to_uppercase())
                                        .copied()
                                        .unwrap_or(tick.price);
                                    events.push((
                                        symbol.clone(),
                                        Quote::new(tick.price, reference, tick.ts),
                                    ));
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if ws.send(Message::Pong(payload)).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Ok(_)) => {}
                            Some(Err(error)) => {
                                eprintln!("Alpaca quotes WebSocket error: {error}");
                                break;
                            }
                        }
                    }
                    // A reconnect reloads the references, in case a session opened.
                    references = api.references(&symbols);
                    eprintln!("Alpaca quotes stream ended");
                    tokio::time::sleep(LIVE_RETRY).await;
                }
            });
        });
    }
}

fn instrument(symbol: &str, name: &str) -> Instrument {
    Instrument::new(format!("{PREFIX}{symbol}"))
        .with_description(name)
        .with_exchange("Alpaca")
        .with_source(DATA_PROVIDERS[7])
        .with_symbol_type(SymbolType::Stock)
}

/// The instrument list the search shows before a login loads the account's own assets.
pub fn fallback_instruments() -> Vec<Instrument> {
    SYMBOLS
        .iter()
        .map(|(symbol, name)| instrument(symbol, name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{AlpacaApi, fallback_instruments, is_alpaca};
    use egui_charts::model::Timeframe;
    use std::num::NonZeroU64;

    fn custom(seconds: u64) -> Timeframe {
        Timeframe::Custom(NonZeroU64::new(seconds).unwrap())
    }

    #[test]
    fn the_venue_prefix_is_stripped_for_the_api() {
        assert!(is_alpaca("ALPACA:AAPL"));
        assert!(is_alpaca("alpaca:aapl"));
        assert!(!is_alpaca("AAPL"));
    }

    #[test]
    fn native_intervals_are_requested_as_they_are() {
        assert_eq!(AlpacaApi::timeframe(Timeframe::Min5), "5Min");
        assert_eq!(AlpacaApi::timeframe(Timeframe::Hour1), "1Hour");
        assert_eq!(AlpacaApi::timeframe(Timeframe::Day1), "1Day");
        // Alpaca has no 2m or 10m bars, so those ask for a finer interval.
        assert_eq!(AlpacaApi::timeframe(custom(120)), "1Min");
        assert_eq!(AlpacaApi::timeframe(custom(600)), "5Min");
    }

    #[test]
    fn bars_are_read_in_the_order_the_api_sends() {
        let body = r#"{"bars":[
            {"t":"2026-01-05T10:00:00Z","o":1.0,"h":2.0,"l":0.5,"c":1.5,"v":10},
            {"t":"2026-01-05T10:05:00Z","o":1.5,"h":2.5,"l":1.4,"c":2.0,"v":12}
        ],"symbol":"AAPL"}"#;
        let bars = AlpacaApi::parse_bars(body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].close, 2.0);
    }

    #[test]
    fn a_trade_frame_carries_its_symbol_and_price() {
        let frame = serde_json::json!({
            "T": "t", "S": "AAPL", "p": 190.25, "s": 10,
            "t": "2026-01-05T10:00:00.123456789Z",
        });
        let (symbol, tick) = AlpacaApi::trade(&frame).unwrap();
        assert_eq!(symbol, "AAPL");
        assert_eq!((tick.price, tick.size), (190.25, 10.0));
    }

    #[test]
    fn the_fallback_list_uses_the_venue_prefix() {
        let instruments = fallback_instruments();
        assert!(instruments.iter().all(|item| is_alpaca(&item.symbol)));
    }
}
