//! Bybit's v5 public market data as an egui-charts feed: REST klines, the public trade stream and
//! watchlist tickers. Spot pairs carry `BYBIT:` and perpetuals `BYBITF:`, so each keeps its own
//! series while both show the exchange's own ticker.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{TimeZone, Utc};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, FeedStatus, HistoryPage, HistoryRequest, Reply,
    Subscription,
};
use egui_charts::model::{Bar, Instrument, OrderSide, Quote, SymbolType, Tick, Timeframe};
use egui_charts::services::{Events, Quotes};
use egui_charts_terminal::DATA_PROVIDERS;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::catalog::Symbols;
use super::deriv_feed::TIMEFRAMES;

/// The prefix of a Bybit spot pair.
pub const PREFIX: &str = "BYBIT:";

/// The prefix of a Bybit perpetual contract.
pub const FUTURES_PREFIX: &str = "BYBITF:";

const SPOT_WS: &str = "wss://stream.bybit.com/v5/public/spot";
const FUTURES_WS: &str = "wss://stream.bybit.com/v5/public/linear";
const KLINES: &str = "https://api.bybit.com/v5/market/kline";

/// Bybit serves at most this many klines per request.
const HISTORY_COUNT: usize = 1000;

/// How long a closed live stream waits before it connects again.
const LIVE_RETRY: Duration = Duration::from_secs(5);

/// Whether `symbol` names a Bybit instrument.
pub fn is_bybit(symbol: &str) -> bool {
    has_prefix(symbol, PREFIX) || has_prefix(symbol, FUTURES_PREFIX)
}

fn has_prefix(symbol: &str, prefix: &str) -> bool {
    symbol
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// The market category of a chart symbol.
fn category(symbol: &str) -> &'static str {
    if has_prefix(symbol, FUTURES_PREFIX) {
        "linear"
    } else {
        "spot"
    }
}

/// The exchange's own spelling of `symbol`.
fn api_symbol(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, name)| name)
}

fn stream_url(symbol: &str) -> &'static str {
    if category(symbol) == "linear" {
        FUTURES_WS
    } else {
        SPOT_WS
    }
}

/// Candle history and live trades of Bybit's public endpoints.
pub struct BybitFeed {
    symbols: Symbols,
}

impl BybitFeed {
    pub fn new(symbols: Symbols) -> Self {
        Self { symbols }
    }

    /// The interval Bybit serves: its own, so bars come already bucketed.
    fn interval(timeframe: Timeframe) -> &'static str {
        match timeframe {
            Timeframe::Min1 => "1",
            Timeframe::Min5 => "5",
            Timeframe::Min15 => "15",
            Timeframe::Min30 => "30",
            Timeframe::Hour1 => "60",
            Timeframe::Hour4 => "240",
            Timeframe::Day1 => "D",
            Timeframe::Week1 => "W",
            Timeframe::Month1 => "M",
            Timeframe::Custom(seconds) => match seconds.get() {
                120 => "2",
                180 => "3",
                600 => "10",
                7200 => "120",
                _ => "1",
            },
            _ => "1",
        }
    }

    fn number(value: &serde_json::Value) -> Option<f64> {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    }

    fn parse_klines(body: &str) -> Result<Vec<Bar>, FeedError> {
        let value: serde_json::Value = serde_json::from_str(body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        if value.get("retCode").and_then(|code| code.as_i64()) != Some(0) {
            return Err(FeedError::Other(format!(
                "Bybit: {}",
                value
                    .get("retMsg")
                    .and_then(|message| message.as_str())
                    .unwrap_or("unexpected reply")
            )));
        }
        let rows = value
            .get("result")
            .and_then(|result| result.get("list"))
            .and_then(|list| list.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected kline reply".to_owned()))?;
        let mut bars: Vec<Bar> = rows
            .iter()
            .filter_map(|row| {
                let row = row.as_array()?;
                let time = row.first()?.as_str()?.parse::<i64>().ok()?;
                let open = Self::number(row.get(1)?)?;
                let high = Self::number(row.get(2)?)?;
                let low = Self::number(row.get(3)?)?;
                let close = Self::number(row.get(4)?)?;
                if ![open, high, low, close]
                    .iter()
                    .all(|price| price.is_finite())
                {
                    return None;
                }
                let volume = row.get(5).and_then(Self::number).unwrap_or(0.0);
                Some(Bar::new(
                    Utc.timestamp_millis_opt(time).single()?,
                    open,
                    high,
                    low,
                    close,
                    volume,
                ))
            })
            .collect();
        // Bybit lists the newest candle first.
        bars.reverse();
        Ok(bars)
    }

    /// Every tick of a `publicTrade` message.
    fn trades(value: &serde_json::Value) -> Vec<(String, Tick)> {
        let Some(topic) = value.get("topic").and_then(|topic| topic.as_str()) else {
            return Vec::new();
        };
        if !topic.starts_with("publicTrade.") {
            return Vec::new();
        }
        value
            .get("data")
            .and_then(|data| data.as_array())
            .into_iter()
            .flatten()
            .filter_map(|trade| {
                let api = trade.get("s")?.as_str()?;
                let price = trade.get("p").and_then(Self::number)?;
                let size = trade.get("v").and_then(Self::number).unwrap_or(0.0);
                let time = trade
                    .get("T")
                    .and_then(|value| value.as_i64())
                    .and_then(|ms| Utc.timestamp_millis_opt(ms).single())?;
                if !price.is_finite() || price <= 0.0 {
                    return None;
                }
                let side = match trade.get("S").and_then(|value| value.as_str()) {
                    Some("Buy") => Some(OrderSide::Buy),
                    Some("Sell") => Some(OrderSide::Sell),
                    _ => None,
                };
                Some((api.to_owned(), Tick::new(time, price, size, side)))
            })
            .collect()
    }

    /// A market's ticker, as the watchlist quote it carries.
    fn ticker(value: &serde_json::Value) -> Option<(String, Quote)> {
        let topic = value.get("topic")?.as_str()?;
        let api = topic.strip_prefix("tickers.")?;
        let data = value.get("data")?;
        let price = data.get("lastPrice").and_then(Self::number)?;
        if !price.is_finite() || price <= 0.0 {
            return None;
        }
        let reference = data
            .get("prevPrice24h")
            .and_then(Self::number)
            .filter(|reference| reference.is_finite() && *reference > 0.0)
            .unwrap_or(price);
        let time = value
            .get("ts")
            .and_then(|value| value.as_i64())
            .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
            .unwrap_or_else(Utc::now);
        Some((api.to_owned(), Quote::new(price, reference, time)))
    }
}

impl Datafeed for BybitFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["Bybit".to_owned(), "Bybit Futures".to_owned()])
            .with_symbol_types([SymbolType::Crypto])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange(if category(symbol) == "linear" {
                    "Bybit Futures"
                } else {
                    "Bybit"
                })
                .with_symbol_type(SymbolType::Crypto)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let symbol = request.symbol.to_uppercase();
        let count = request.count.clamp(1, HISTORY_COUNT);
        let mut url = format!(
            "{KLINES}?category={}&symbol={}&interval={}&limit={count}",
            category(&symbol),
            api_symbol(&symbol),
            Self::interval(request.timeframe),
        );
        if let Some(before) = request.before {
            url.push_str(&format!("&end={}", before.timestamp_millis() - 1));
        }
        if let Some(since) = request.since {
            url.push_str(&format!("&start={}", since.timestamp_millis()));
        }
        let spawn = std::thread::Builder::new()
            .name(format!("bybit-history-{}", api_symbol(&symbol)))
            .spawn(move || {
                let bars = ureq::get(&url)
                    .timeout(Duration::from_secs(20))
                    .call()
                    .map_err(|error| FeedError::Network(error.to_string()))
                    .and_then(|response| {
                        response
                            .into_string()
                            .map_err(|error| FeedError::Network(error.to_string()))
                    })
                    .and_then(|body| Self::parse_klines(&body));
                match bars {
                    Ok(bars) => {
                        eprintln!("Bybit history returned {} candles", bars.len());
                        let end_of_history = bars.len() < count;
                        let _ = reply.send(Ok(HistoryPage::new(bars, end_of_history)));
                    }
                    Err(error) => {
                        eprintln!("Bybit history error: {error}");
                        let _ = reply.send(Err(error));
                    }
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Bybit history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let symbol = subscription.symbol.to_uppercase();
        let stream = stream_url(&symbol);
        let api = api_symbol(&symbol).to_owned();
        let sink = subscription.sink;
        let spawn = std::thread::Builder::new()
            .name(format!("bybit-stream-{api}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("Bybit stream runtime error: {error}");
                        sink.set_status(FeedStatus::Disconnected);
                        return;
                    }
                };
                runtime.block_on(async {
                    // Bybit drops a quiet stream; the chart only asks once, so reconnect until
                    // it stops listening.
                    while sink.is_active() {
                        sink.set_status(FeedStatus::Connecting);
                        let (mut ws, _) = match connect_async(stream).await {
                            Ok(pair) => pair,
                            Err(error) => {
                                eprintln!("Bybit live connection error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        let subscribe = serde_json::json!({
                            "op": "subscribe",
                            "args": [format!("publicTrade.{api}")],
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
                        eprintln!("Bybit live trade stream subscribed: {api}");
                        sink.set_status(FeedStatus::Live);
                        while sink.is_active() {
                            match ws.next().await {
                                Some(Ok(Message::Text(text))) => {
                                    let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&text)
                                    else {
                                        continue;
                                    };
                                    if value.get("op").and_then(|op| op.as_str()) == Some("ping") {
                                        let pong = serde_json::json!({"op": "pong"});
                                        if ws
                                            .send(Message::Text(pong.to_string().into()))
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                        continue;
                                    }
                                    for (_, tick) in BybitFeed::trades(&value) {
                                        sink.push_tick(tick);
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
                                    eprintln!("Bybit live WebSocket error: {error}");
                                    break;
                                }
                            }
                        }
                        sink.set_status(FeedStatus::Disconnected);
                        eprintln!("Bybit live trade stream ended: {api}");
                        tokio::time::sleep(LIVE_RETRY).await;
                    }
                });
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Bybit stream worker: {error}");
        }
    }
}

/// Watchlist quotes from Bybit's ticker stream, whose reference is its 24-hour-ago price.
pub struct BybitQuotes;

/// The watchlist symbols split by stream, each kept as (API symbol, watchlist symbol). The
/// watchlist spelling carries the venue prefix and is the key the quotes are matched by.
fn quote_pairs(symbols: &[String]) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let mut spot = Vec::new();
    let mut linear = Vec::new();
    for symbol in symbols {
        let pair = (api_symbol(symbol).to_owned(), symbol.clone());
        if category(symbol) == "linear" {
            linear.push(pair);
        } else {
            spot.push(pair);
        }
    }
    (spot, linear)
}

impl Quotes for BybitQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        if symbols.is_empty() {
            return;
        }
        let (spot, linear) = quote_pairs(symbols);
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("Bybit quotes runtime error: {error}");
                    return;
                }
            };
            runtime.block_on(async {
                let mut workers = Vec::new();
                for (stream, names) in [(SPOT_WS, spot), (FUTURES_WS, linear)] {
                    if !names.is_empty() {
                        let events = events.clone();
                        workers.push(tokio::spawn(async move {
                            quotes_on(stream, names, events).await;
                        }));
                    }
                }
                for worker in workers {
                    let _ = worker.await;
                }
            });
        });
    }
}

/// One ticker stream for `names`, reconnecting until the watchlist stops listening.
async fn quotes_on(stream: &str, pairs: Vec<(String, String)>, events: Events<(String, Quote)>) {
    let mut by_api = HashMap::new();
    let mut names = Vec::new();
    for (api, symbol) in pairs {
        by_api.insert(api.clone(), symbol);
        names.push(api);
    }
    while events.is_active() {
        let (mut ws, _) = match connect_async(stream).await {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("Bybit quotes connection error: {error}");
                tokio::time::sleep(LIVE_RETRY).await;
                continue;
            }
        };
        let args: Vec<String> = names.iter().map(|name| format!("tickers.{name}")).collect();
        let subscribe = serde_json::json!({"op": "subscribe", "args": args});
        if ws
            .send(Message::Text(subscribe.to_string().into()))
            .await
            .is_err()
        {
            tokio::time::sleep(LIVE_RETRY).await;
            continue;
        }
        eprintln!("Bybit quotes subscribed: {}", names.join(", "));
        while events.is_active() {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                        continue;
                    };
                    if value.get("op").and_then(|op| op.as_str()) == Some("ping") {
                        let pong = serde_json::json!({"op": "pong"});
                        if ws
                            .send(Message::Text(pong.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    let Some((api, quote)) = BybitFeed::ticker(&value) else {
                        continue;
                    };
                    // The watchlist symbol keeps the prefix the chart was opened with.
                    if let Some(symbol) = by_api.get(&api) {
                        events.push((symbol.clone(), quote));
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
                    eprintln!("Bybit quotes WebSocket error: {error}");
                    break;
                }
            }
        }
        eprintln!("Bybit quotes stream ended");
        tokio::time::sleep(LIVE_RETRY).await;
    }
}

/// The exchange's own ticker of every listed symbol, for the catalogue.
pub fn instruments(
    category: &str,
    prefix: &str,
    exchange: &str,
    source: &str,
) -> Result<Vec<Instrument>, String> {
    let mut instruments = Vec::new();
    let mut cursor = String::new();
    for _ in 0..6 {
        let mut url = format!(
            "https://api.bybit.com/v5/market/instruments-info?category={category}&limit=1000"
        );
        if !cursor.is_empty() {
            url.push_str(&format!("&cursor={cursor}"));
        }
        let body = ureq::get(&url)
            .timeout(Duration::from_secs(20))
            .call()
            .map_err(|error| error.to_string())?
            .into_string()
            .map_err(|error| error.to_string())?;
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|error| error.to_string())?;
        let result = value.get("result").ok_or("unexpected instruments reply")?;
        for row in result
            .get("list")
            .and_then(|list| list.as_array())
            .into_iter()
            .flatten()
        {
            let Some(symbol) = row.get("symbol").and_then(|value| value.as_str()) else {
                continue;
            };
            let description = match (
                row.get("baseCoin").and_then(|value| value.as_str()),
                row.get("quoteCoin").and_then(|value| value.as_str()),
            ) {
                (Some(base), Some(quote)) => format!("{base} / {quote}"),
                _ => symbol.to_owned(),
            };
            instruments.push(
                Instrument::new(format!("{prefix}{symbol}"))
                    .with_description(description)
                    .with_exchange(exchange)
                    .with_source(source)
                    .with_symbol_type(SymbolType::Crypto),
            );
        }
        cursor = result
            .get("nextPageCursor")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        if cursor.is_empty() {
            break;
        }
    }
    Ok(instruments)
}

/// The spot and perpetual catalogues, as one list.
pub fn catalogue() -> Vec<Instrument> {
    let mut symbols = Vec::new();
    match instruments("spot", PREFIX, "Bybit", DATA_PROVIDERS[5]) {
        Ok(spot) => symbols.extend(spot),
        Err(error) => eprintln!("Bybit spot catalogue error: {error}"),
    }
    match instruments("linear", FUTURES_PREFIX, "Bybit Futures", DATA_PROVIDERS[5]) {
        Ok(futures) => symbols.extend(futures),
        Err(error) => eprintln!("Bybit futures catalogue error: {error}"),
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::{BybitFeed, category, is_bybit, quote_pairs};

    #[test]
    fn quotes_keep_the_watchlist_spelling_on_both_streams() {
        let symbols = vec!["BYBIT:BTCUSDT".to_owned(), "BYBITF:ETHUSDT".to_owned()];
        let (spot, linear) = quote_pairs(&symbols);
        assert_eq!(spot, vec![("BTCUSDT".to_owned(), "BYBIT:BTCUSDT".to_owned())]);
        assert_eq!(
            linear,
            vec![("ETHUSDT".to_owned(), "BYBITF:ETHUSDT".to_owned())]
        );
    }
    use egui_charts::model::Timeframe;
    use std::num::NonZeroU64;

    fn custom(seconds: u64) -> Timeframe {
        Timeframe::Custom(NonZeroU64::new(seconds).unwrap())
    }

    #[test]
    fn spot_and_futures_keep_separate_prefixes() {
        assert!(is_bybit("BYBIT:BTCUSDT"));
        assert!(is_bybit("BYBITF:BTCUSDT"));
        assert!(!is_bybit("BTCUSDT"));
        assert_eq!(category("BYBIT:BTCUSDT"), "spot");
        assert_eq!(category("BYBITF:BTCUSDT"), "linear");
    }

    #[test]
    fn native_intervals_are_requested_as_they_are() {
        assert_eq!(BybitFeed::interval(custom(120)), "2");
        assert_eq!(BybitFeed::interval(custom(600)), "10");
        assert_eq!(BybitFeed::interval(custom(7200)), "120");
        assert_eq!(BybitFeed::interval(Timeframe::Min5), "5");
        assert_eq!(BybitFeed::interval(Timeframe::Day1), "D");
    }

    #[test]
    fn klines_are_read_newest_last() {
        let body = r#"{"retCode":0,"result":{"list":[
            ["1700000300000","3","4","2","3.5","10","35"],
            ["1700000000000","1","2","0.5","2","8","16"]
        ]}}"#;
        let bars = BybitFeed::parse_klines(body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].close, 2.0, "the older candle comes first");
        assert_eq!(bars[1].close, 3.5);
    }

    #[test]
    fn a_ticker_carries_the_24_hour_price_as_the_reference() {
        let message = serde_json::json!({
            "topic": "tickers.BTCUSDT",
            "type": "snapshot",
            "ts": 1700000000000_i64,
            "data": {"lastPrice": "42000.5", "prevPrice24h": "41000.0"},
        });
        let (api, quote) = BybitFeed::ticker(&message).unwrap();
        assert_eq!(api, "BTCUSDT");
        assert_eq!((quote.last, quote.prev_close), (42000.5, 41000.0));
    }
}
