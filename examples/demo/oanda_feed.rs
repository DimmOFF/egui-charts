//! OANDA's v20 API as an egui-charts feed: instrument catalogue, mid-price candles and the
//! pricing stream.
//!
//! Credentials come from `OANDA_API_TOKEN`, `OANDA_ACCOUNT_ID` and `OANDA_ENV` (or
//! `oanda.json` beside the settings in `config/`). Without them the symbol list is the usual
//! instruments and any request says the login is missing.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, FeedStatus, HistoryPage, HistoryRequest, Reply,
    Subscription,
};
use egui_charts::model::{Bar, Instrument, Quote, SymbolType, Tick, Timeframe};
use egui_charts::services::{Events, Quotes};
use egui_charts_terminal::DATA_PROVIDERS;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::catalog::Symbols;
use super::deriv_feed::TIMEFRAMES;

/// The prefix that keeps an OANDA instrument apart from another venue's symbol.
pub const PREFIX: &str = "OANDA:";

/// Whether `symbol` names an OANDA instrument.
pub fn is_oanda(symbol: &str) -> bool {
    symbol
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// The instrument name of a chart symbol, which carries the venue prefix.
fn instrument(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, name)| name)
}

/// How long a closed live stream waits before it connects again.
const LIVE_RETRY: Duration = Duration::from_secs(5);

/// OANDA serves at most this many candles per request.
const HISTORY_COUNT: usize = 5000;

/// The usual instruments, shown before a login loads the account's own list.
const SYMBOLS: &[(&str, &str, SymbolType)] = &[
    ("EUR_USD", "EUR/USD", SymbolType::Forex),
    ("GBP_USD", "GBP/USD", SymbolType::Forex),
    ("USD_JPY", "USD/JPY", SymbolType::Forex),
    ("AUD_USD", "AUD/USD", SymbolType::Forex),
    ("USD_CAD", "USD/CAD", SymbolType::Forex),
    ("USD_CHF", "USD/CHF", SymbolType::Forex),
    ("NZD_USD", "NZD/USD", SymbolType::Forex),
    ("EUR_GBP", "EUR/GBP", SymbolType::Forex),
    ("EUR_JPY", "EUR/JPY", SymbolType::Forex),
    ("GBP_JPY", "GBP/JPY", SymbolType::Forex),
    ("XAU_USD", "Gold/USD", SymbolType::Commodity),
    ("XAG_USD", "Silver/USD", SymbolType::Commodity),
    ("WTICO_USD", "WTI/USD", SymbolType::Commodity),
    ("BCO_USD", "Brent/USD", SymbolType::Commodity),
    ("NATGAS_USD", "Natural Gas/USD", SymbolType::Commodity),
    ("US30_USD", "US 30", SymbolType::Index),
    ("SPX500_USD", "S&P 500", SymbolType::Index),
    ("NAS100_USD", "Nasdaq 100", SymbolType::Index),
    ("UK100_USD", "UK 100", SymbolType::Index),
    ("DE30_USD", "Germany 30", SymbolType::Index),
    ("JP225_USD", "Japan 225", SymbolType::Index),
    ("BTC_USD", "Bitcoin/USD", SymbolType::Crypto),
    ("ETH_USD", "Ethereum/USD", SymbolType::Crypto),
];

/// The login an OANDA session needs.
#[derive(Clone)]
pub struct Credentials {
    token: String,
    account: String,
    practice: bool,
}

impl Credentials {
    fn host(&self) -> &'static str {
        if self.practice {
            "https://api-fxpractice.oanda.com"
        } else {
            "https://api-fxtrade.oanda.com"
        }
    }

    fn stream_host(&self) -> &'static str {
        if self.practice {
            "https://stream-fxpractice.oanda.com"
        } else {
            "https://stream-fxtrade.oanda.com"
        }
    }

    /// Reads the environment first, then `oanda.json` beside the settings.
    pub fn load() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        let practice = |value: Option<String>| {
            !value.is_some_and(|value| value.eq_ignore_ascii_case("live"))
        };
        if let (Some(token), Some(account)) = (var("OANDA_API_TOKEN"), var("OANDA_ACCOUNT_ID")) {
            return Some(Self {
                token,
                account,
                practice: practice(var("OANDA_ENV")),
            });
        }
        let path = super::deriv_services::default_path()
            .parent()?
            .join("oanda.json");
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
            token: field("token")?,
            account: field("account_id")?,
            practice: !file
                .get("practice")
                .and_then(|value| value.as_bool())
                .is_some_and(|practice| !practice),
        })
    }
}

/// The REST client shared by the catalogue and the history requests.
pub struct OandaApi {
    credentials: Option<Credentials>,
    agent: ureq::Agent,
}

impl OandaApi {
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
            .ok_or_else(|| FeedError::Other("OANDA credentials are not set".to_owned()))?;
        self.agent
            .get(url)
            .set("Authorization", &format!("Bearer {}", credentials.token))
            .set("Accept", "application/json")
            .call()
            .map_err(status_error)?
            .into_string()
            .map_err(|error| FeedError::Network(error.to_string()))
    }

    /// Every instrument the account can see, as chart instruments.
    pub fn instruments(&self) -> Result<Vec<Instrument>, FeedError> {
        let credentials = self
            .credentials
            .as_ref()
            .ok_or_else(|| FeedError::Other("OANDA credentials are not set".to_owned()))?;
        let body = self.get(&format!(
            "{}/v3/accounts/{}/instruments",
            credentials.host(),
            credentials.account
        ))?;
        let value: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        let rows = value
            .get("instruments")
            .and_then(|value| value.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected instruments reply".to_owned()))?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                let name = row.get("name")?.as_str()?;
                let description = row
                    .get("displayName")
                    .and_then(|value| value.as_str())
                    .unwrap_or(name);
                Some(
                    Instrument::new(format!("{PREFIX}{name}"))
                        .with_description(description)
                        .with_exchange("OANDA")
                        .with_source(DATA_PROVIDERS[4])
                        .with_symbol_type(symbol_type(
                            name,
                            row.get("type").and_then(|value| value.as_str()),
                        )),
                )
            })
            .collect())
    }

    /// One page of mid-price candles.
    pub fn candles(&self, request: &HistoryRequest) -> Result<Vec<Bar>, FeedError> {
        let credentials = self
            .credentials
            .as_ref()
            .ok_or_else(|| FeedError::Other("OANDA credentials are not set".to_owned()))?;
        let count = request.count.clamp(1, HISTORY_COUNT);
        let mut url = format!(
            "{}/v3/instruments/{}/candles?granularity={}&count={count}&price=M",
            credentials.host(),
            instrument(&request.symbol),
            Self::granularity(request.timeframe),
        );
        if let Some(before) = request.before {
            url.push_str(&format!(
                "&before={}",
                before.to_rfc3339_opts(SecondsFormat::Secs, true)
            ));
        }
        if let Some(since) = request.since {
            url.push_str(&format!(
                "&from={}",
                since.to_rfc3339_opts(SecondsFormat::Secs, true)
            ));
        }
        let body = self.get(&url)?;
        Self::parse_candles(&body)
    }

    /// The interval OANDA serves: its own, so bars come already bucketed.
    fn granularity(timeframe: Timeframe) -> &'static str {
        match timeframe {
            Timeframe::Min1 => "M1",
            Timeframe::Min5 => "M5",
            Timeframe::Min15 => "M15",
            Timeframe::Min30 => "M30",
            Timeframe::Hour1 => "H1",
            Timeframe::Hour4 => "H4",
            Timeframe::Day1 => "D",
            Timeframe::Week1 => "W",
            Timeframe::Month1 => "M",
            Timeframe::Custom(seconds) => match seconds.get() {
                120 => "M2",
                180 => "M3",
                600 => "M10",
                7200 => "H2",
                _ => "M1",
            },
            _ => "M1",
        }
    }

    fn number(value: &serde_json::Value) -> Option<f64> {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    }

    fn parse_candles(body: &str) -> Result<Vec<Bar>, FeedError> {
        let value: serde_json::Value = serde_json::from_str(body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        let rows = value
            .get("candles")
            .and_then(|value| value.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected candles reply".to_owned()))?;
        Ok(rows
            .iter()
            .filter(|row| row.get("complete").and_then(|value| value.as_bool()) != Some(false))
            .filter_map(|row| {
                let time = row.get("time")?.as_str()?.parse().ok()?;
                let mid = row.get("mid")?;
                let open = Self::number(mid.get("o")?)?;
                let high = Self::number(mid.get("h")?)?;
                let low = Self::number(mid.get("l")?)?;
                let close = Self::number(mid.get("c")?)?;
                if ![open, high, low, close]
                    .iter()
                    .all(|price| price.is_finite())
                {
                    return None;
                }
                let volume = row.get("volume").and_then(Self::number).unwrap_or(0.0);
                Some(Bar::new(time, open, high, low, close, volume))
            })
            .collect())
    }

    /// A price message's middle of the best bid and ask, with its time.
    fn price(value: &serde_json::Value) -> Option<(f64, DateTime<Utc>)> {
        if value.get("type")?.as_str()? != "PRICE" {
            return None;
        }
        let best = |side: &str| {
            value
                .get(side)?
                .as_array()?
                .first()?
                .get("price")
                .and_then(Self::number)
        };
        let (bid, ask) = (best("bids")?, best("asks")?);
        let price = (bid + ask) / 2.0;
        if bid <= 0.0 || ask <= 0.0 || !price.is_finite() {
            return None;
        }
        let time = value.get("time")?.as_str()?.parse().ok()?;
        Some((price, time))
    }
}

fn status_error(error: ureq::Error) -> FeedError {
    match error {
        ureq::Error::Status(429, _) => FeedError::RateLimited { retry_after: None },
        ureq::Error::Status(401, _) => {
            FeedError::Other("OANDA rejected the API token (HTTP 401)".to_owned())
        }
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            FeedError::Other(format!("OANDA HTTP {code}: {body}"))
        }
        ureq::Error::Transport(error) => FeedError::Network(error.to_string()),
    }
}

fn symbol_type(name: &str, kind: Option<&str>) -> SymbolType {
    if name.starts_with("BTC_") || name.starts_with("ETH_") {
        return SymbolType::Crypto;
    }
    match kind {
        Some("CURRENCY") => SymbolType::Forex,
        Some("METAL" | "COMMODITY") => SymbolType::Commodity,
        Some("CFD") => SymbolType::Index,
        _ => SymbolType::Cfd,
    }
}

/// Candle history and the live pricing stream of OANDA.
pub struct OandaFeed {
    symbols: Symbols,
    api: Arc<OandaApi>,
}

impl OandaFeed {
    pub fn new(symbols: Symbols, api: Arc<OandaApi>) -> Self {
        Self { symbols, api }
    }

    fn subscribe_with(api: Arc<OandaApi>, symbol: &str, sink: egui_charts::data::Sink) {
        let name = instrument(symbol).to_owned();
        let spawn = std::thread::Builder::new()
            .name(format!("oanda-stream-{name}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("OANDA stream runtime error: {error}");
                        sink.set_status(FeedStatus::Disconnected);
                        return;
                    }
                };
                runtime.block_on(async {
                    while sink.is_active() {
                        sink.set_status(FeedStatus::Connecting);
                        let Some(credentials) = api.credentials.clone() else {
                            eprintln!("OANDA credentials are not set");
                            sink.set_status(FeedStatus::Disconnected);
                            return;
                        };
                        let url = format!(
                            "{}/v3/accounts/{}/pricing/stream?instruments={name}",
                            credentials.stream_host(),
                            credentials.account
                        );
                        let mut request = match url.as_str().into_client_request() {
                            Ok(request) => request,
                            Err(error) => {
                                eprintln!("OANDA stream request error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                return;
                            }
                        };
                        match format!("Bearer {}", credentials.token).parse() {
                            Ok(token) => {
                                request.headers_mut().insert("Authorization", token);
                            }
                            Err(error) => {
                                eprintln!("OANDA token header error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                return;
                            }
                        }
                        let (mut ws, _) = match connect_async(request).await {
                            Ok(pair) => pair,
                            Err(error) => {
                                eprintln!("OANDA live connection error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        eprintln!("OANDA live stream subscribed: {name}");
                        sink.set_status(FeedStatus::Live);
                        while sink.is_active() {
                            match ws.next().await {
                                Some(Ok(Message::Text(text))) => {
                                    let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&text)
                                    else {
                                        continue;
                                    };
                                    let Some((price, time)) = OandaApi::price(&value) else {
                                        continue;
                                    };
                                    sink.push_tick(Tick::new(time, price, 0.0, None));
                                }
                                Some(Ok(Message::Ping(payload))) => {
                                    if ws.send(Message::Pong(payload)).await.is_err() {
                                        break;
                                    }
                                }
                                Some(Ok(Message::Close(_))) | None => break,
                                Some(Ok(_)) => {}
                                Some(Err(error)) => {
                                    eprintln!("OANDA live WebSocket error: {error}");
                                    break;
                                }
                            }
                        }
                        sink.set_status(FeedStatus::Disconnected);
                        eprintln!("OANDA live stream ended: {name}");
                        tokio::time::sleep(LIVE_RETRY).await;
                    }
                });
            });
        if let Err(error) = spawn {
            eprintln!("Could not start OANDA stream worker: {error}");
        }
    }
}

impl Datafeed for OandaFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["OANDA".to_owned()])
            .with_symbol_types([
                SymbolType::Forex,
                SymbolType::Commodity,
                SymbolType::Index,
                SymbolType::Crypto,
                SymbolType::Cfd,
            ])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let found = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange("OANDA")
                .with_symbol_type(SymbolType::Forex)
        });
        reply.send(Ok(found));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let api = Arc::clone(&self.api);
        let symbol = request.symbol.clone();
        let count = request.count.clamp(1, HISTORY_COUNT);
        let spawn = std::thread::Builder::new()
            .name(format!("oanda-history-{symbol}"))
            .spawn(move || match api.candles(&request) {
                Ok(bars) => {
                    eprintln!("OANDA history returned {} candles", bars.len());
                    let end_of_history = bars.len() < count;
                    let _ = reply.send(Ok(HistoryPage::new(bars, end_of_history)));
                }
                Err(error) => {
                    eprintln!("OANDA history error: {error}");
                    let _ = reply.send(Err(error));
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start OANDA history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        Self::subscribe_with(
            Arc::clone(&self.api),
            &subscription.symbol,
            subscription.sink,
        );
    }
}

/// Watchlist quotes from one OANDA pricing stream.
pub struct OandaQuotes {
    api: Arc<OandaApi>,
}

impl OandaQuotes {
    pub fn new(api: Arc<OandaApi>) -> Self {
        Self { api }
    }

    /// The previous daily close of `symbol`, or its first price when that is unavailable.
    fn reference(api: &OandaApi, symbol: &str) -> Option<f64> {
        // Incomplete candles are dropped, so the last bar is the previous session's close.
        let request = HistoryRequest::new(symbol, Timeframe::Day1, 2);
        api.candles(&request).ok()?.last().map(|bar| bar.close)
    }
}

impl Quotes for OandaQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        if symbols.is_empty() {
            return;
        }
        let symbols = symbols.to_vec();
        let api = Arc::clone(&self.api);
        std::thread::spawn(move || {
            let names: Vec<String> = symbols
                .iter()
                .map(|symbol| instrument(symbol).to_owned())
                .collect();
            let mut references = std::collections::HashMap::new();
            for symbol in &symbols {
                if let Some(reference) = OandaQuotes::reference(&api, symbol) {
                    references.insert(symbol.clone(), reference);
                }
            }
            let by_name: std::collections::HashMap<String, String> = symbols
                .iter()
                .map(|symbol| (instrument(symbol).to_owned(), symbol.clone()))
                .collect();
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("OANDA quotes runtime error: {error}");
                    return;
                }
            };
            runtime.block_on(async {
                while events.is_active() {
                    let Some(credentials) = api.credentials.clone() else {
                        eprintln!("OANDA credentials are not set");
                        return;
                    };
                    let url = format!(
                        "{}/v3/accounts/{}/pricing/stream?instruments={}",
                        credentials.stream_host(),
                        credentials.account,
                        names.join("%2C")
                    );
                    let mut request = match url.as_str().into_client_request() {
                        Ok(request) => request,
                        Err(error) => {
                            eprintln!("OANDA quotes request error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    match format!("Bearer {}", credentials.token).parse() {
                        Ok(token) => {
                            request.headers_mut().insert("Authorization", token);
                        }
                        Err(error) => {
                            eprintln!("OANDA token header error: {error}");
                            return;
                        }
                    }
                    let (mut ws, _) = match connect_async(request).await {
                        Ok(pair) => pair,
                        Err(error) => {
                            eprintln!("OANDA quotes connection error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    eprintln!("OANDA quotes subscribed: {}", names.join(", "));
                    while events.is_active() {
                        match ws.next().await {
                            Some(Ok(Message::Text(text))) => {
                                let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                else {
                                    continue;
                                };
                                let Some((price, time)) = OandaApi::price(&value) else {
                                    continue;
                                };
                                let Some(name) = value.get("instrument").and_then(|v| v.as_str())
                                else {
                                    continue;
                                };
                                let Some(symbol) = by_name.get(name) else {
                                    continue;
                                };
                                let reference =
                                    references.get(symbol).copied().unwrap_or(price);
                                events.push((symbol.clone(), Quote::new(price, reference, time)));
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if ws.send(Message::Pong(payload)).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Ok(_)) => {}
                            Some(Err(error)) => {
                                eprintln!("OANDA quotes WebSocket error: {error}");
                                break;
                            }
                        }
                    }
                    eprintln!("OANDA quotes stream ended");
                    tokio::time::sleep(LIVE_RETRY).await;
                }
            });
        });
    }
}

/// The instrument list the search shows before a login loads the account's own.
pub fn fallback_instruments() -> Vec<Instrument> {
    SYMBOLS
        .iter()
        .map(|(name, description, kind)| {
            Instrument::new(format!("{PREFIX}{name}"))
                .with_description(*description)
                .with_exchange("OANDA")
                .with_source(DATA_PROVIDERS[4])
                .with_symbol_type(*kind)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{OandaApi, fallback_instruments, instrument, is_oanda};
    use egui_charts::model::Timeframe;
    use std::num::NonZeroU64;

    fn custom(seconds: u64) -> Timeframe {
        Timeframe::Custom(NonZeroU64::new(seconds).unwrap())
    }

    #[test]
    fn the_venue_prefix_is_stripped_for_the_api() {
        assert!(is_oanda("OANDA:EUR_USD"));
        assert!(is_oanda("oanda:eur_usd"));
        assert!(!is_oanda("EUR_USD"));
        assert_eq!(instrument("OANDA:EUR_USD"), "EUR_USD");
    }

    #[test]
    fn native_intervals_are_requested_as_they_are() {
        assert_eq!(OandaApi::granularity(custom(120)), "M2");
        assert_eq!(OandaApi::granularity(custom(600)), "M10");
        assert_eq!(OandaApi::granularity(custom(7200)), "H2");
        assert_eq!(OandaApi::granularity(Timeframe::Min5), "M5");
        assert_eq!(OandaApi::granularity(Timeframe::Day1), "D");
        assert_eq!(OandaApi::granularity(Timeframe::Month1), "M");
    }

    #[test]
    fn only_complete_mid_candles_are_read() {
        let body = r#"{"candles":[
            {"complete":true,"volume":12,"time":"2026-01-05T10:00:00Z",
             "mid":{"o":"1.1","h":"1.2","l":"1.0","c":"1.15"}},
            {"complete":false,"time":"2026-01-05T10:05:00Z",
             "mid":{"o":"1.15","h":"1.2","l":"1.1","c":"1.2"}}
        ]}"#;
        let bars = OandaApi::parse_candles(body).unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].close, 1.15);
        assert_eq!(bars[0].volume, 12.0);
    }

    #[test]
    fn the_price_message_carries_the_mid_and_no_other_message_does() {
        let price = serde_json::json!({
            "type": "PRICE",
            "instrument": "EUR_USD",
            "time": "2026-01-05T10:00:00.123456789Z",
            "bids": [{"price": "1.1000", "liquidity": 1000000}],
            "asks": [{"price": "1.1002", "liquidity": 1000000}],
        });
        let (mid, _) = OandaApi::price(&price).unwrap();
        assert!((mid - 1.1001).abs() < 1e-9);
        let heartbeat = serde_json::json!({"type": "HEARTBEAT"});
        assert!(OandaApi::price(&heartbeat).is_none());
    }

    #[test]
    fn the_fallback_list_uses_the_venue_prefix() {
        let instruments = fallback_instruments();
        assert!(instruments.iter().all(|item| is_oanda(&item.symbol)));
        assert!(instruments.iter().any(|item| item.symbol == "OANDA:EUR_USD"));
    }
}
