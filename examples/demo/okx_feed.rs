//! OKX's v5 public market data as an egui-charts feed: REST candles, the public trades channel
//! and watchlist tickers. Spot and swap instruments keep the exchange's own ids, which already
//! differ, under one `OKX:` prefix.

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

/// The prefix that keeps an OKX instrument apart from another venue's symbol.
pub const PREFIX: &str = "OKX:";

/// The public WebSocket of both spot and swap channels.
const STREAM: &str = "wss://ws.okx.com:8443/ws/v5/public";

/// OKX serves at most this many candles per request.
const HISTORY_COUNT: usize = 300;

/// How long a closed live stream waits before it connects again.
const LIVE_RETRY: Duration = Duration::from_secs(5);

/// How often the public stream expects a ping.
const PING_EVERY: Duration = Duration::from_secs(25);

/// Whether `symbol` names an OKX instrument.
pub fn is_okx(symbol: &str) -> bool {
    symbol
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// The exchange's own spelling of `symbol`.
fn api_symbol(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, name)| name)
}

/// The exchange's type of `symbol`, as its catalogue names it.
fn inst_type(symbol: &str) -> &'static str {
    if api_symbol(symbol).to_uppercase().ends_with("-SWAP") {
        "SWAP"
    } else {
        "SPOT"
    }
}

/// Candle history and live trades of OKX's public endpoints.
pub struct OkxFeed {
    symbols: Symbols,
}

impl OkxFeed {
    pub fn new(symbols: Symbols) -> Self {
        Self { symbols }
    }

    /// The interval OKX serves for `timeframe`, and the interval those candles actually are.
    /// OKX has no 2m or 10m candles, so those ask for a finer interval and are folded into the
    /// chart's own bars.
    fn resolution(timeframe: Timeframe) -> (&'static str, Timeframe) {
        match timeframe {
            Timeframe::Min1 => ("1m", Timeframe::Min1),
            Timeframe::Min5 => ("5m", Timeframe::Min5),
            Timeframe::Min15 => ("15m", Timeframe::Min15),
            Timeframe::Min30 => ("30m", Timeframe::Min30),
            Timeframe::Hour1 => ("1H", Timeframe::Hour1),
            Timeframe::Hour4 => ("4H", Timeframe::Hour4),
            Timeframe::Day1 => ("1D", Timeframe::Day1),
            Timeframe::Week1 => ("1W", Timeframe::Week1),
            Timeframe::Month1 | Timeframe::Months(_) => ("1M", Timeframe::Month1),
            Timeframe::Weeks(_) => ("1W", Timeframe::Week1),
            Timeframe::Custom(seconds) => match seconds.get() {
                180 => ("3m", Timeframe::Custom(seconds)),
                7200 => ("2H", Timeframe::Custom(seconds)),
                600 => ("5m", Timeframe::Min5),
                _ => ("1m", Timeframe::Min1),
            },
            _ => ("1m", Timeframe::Min1),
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
        if value.get("code").and_then(|code| code.as_str()) != Some("0") {
            return Err(FeedError::Other(format!(
                "OKX: {}",
                value
                    .get("msg")
                    .and_then(|message| message.as_str())
                    .unwrap_or("unexpected reply")
            )));
        }
        let rows = value
            .get("data")
            .and_then(|data| data.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected candles reply".to_owned()))?;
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
        // OKX lists the newest candle first.
        bars.reverse();
        Ok(bars)
    }

    fn history_page(request: &HistoryRequest) -> Result<HistoryPage, FeedError> {
        let (bar, source) = Self::resolution(request.timeframe);
        let count = request.count.clamp(1, HISTORY_COUNT);
        let ratio = (request.timeframe.duration_ms() / source.duration_ms()).max(1);
        let source_count = count
            .saturating_mul(usize::try_from(ratio).unwrap_or(HISTORY_COUNT))
            .clamp(1, HISTORY_COUNT);
        let mut url = format!(
            "https://www.okx.com/api/v5/market/candles?instId={}&bar={bar}&limit={source_count}",
            api_symbol(&request.symbol)
        );
        if let Some(before) = request.before {
            // `after` pages to records earlier than the given time, which is what the chart wants.
            url.push_str(&format!("&after={}", before.timestamp_millis()));
        }
        let body = ureq::get(&url)
            .timeout(Duration::from_secs(20))
            .call()
            .map_err(|error| FeedError::Network(error.to_string()))?
            .into_string()
            .map_err(|error| FeedError::Network(error.to_string()))?;
        let bars = Self::parse_candles(&body)?;
        let end_of_history = bars.len() < source_count;
        let bars = if request.timeframe == source {
            bars
        } else {
            egui_charts::data::resample(&bars, source, request.clock.clone()).ok_or_else(|| {
                FeedError::InvalidData(format!(
                    "OKX {} bars do not fold into {}",
                    source.as_str(),
                    request.timeframe.as_str()
                ))
            })?
        };
        Ok(HistoryPage::new(bars, end_of_history))
    }

    /// Every tick of a `trades` message.
    fn trades(value: &serde_json::Value) -> Vec<Tick> {
        if value
            .get("arg")
            .and_then(|arg| arg.get("channel"))
            .and_then(|channel| channel.as_str())
            != Some("trades")
        {
            return Vec::new();
        }
        value
            .get("data")
            .and_then(|data| data.as_array())
            .into_iter()
            .flatten()
            .filter_map(|trade| {
                let price = trade.get("px").and_then(Self::number)?;
                let size = trade.get("sz").and_then(Self::number).unwrap_or(0.0);
                let time = trade
                    .get("ts")
                    .and_then(|value| value.as_i64())
                    .and_then(|ms| Utc.timestamp_millis_opt(ms).single())?;
                if !price.is_finite() || price <= 0.0 {
                    return None;
                }
                let side = match trade.get("side").and_then(|value| value.as_str()) {
                    Some("buy") => Some(OrderSide::Buy),
                    Some("sell") => Some(OrderSide::Sell),
                    _ => None,
                };
                Some(Tick::new(time, price, size, side))
            })
            .collect()
    }

    /// A market's ticker, as the watchlist quote it carries.
    fn ticker(value: &serde_json::Value) -> Option<(String, Quote)> {
        if value
            .get("arg")
            .and_then(|arg| arg.get("channel"))
            .and_then(|channel| channel.as_str())
            != Some("tickers")
        {
            return None;
        }
        let data = value.get("data")?.as_array()?.first()?;
        let api = data.get("instId")?.as_str()?;
        let price = data.get("last").and_then(Self::number)?;
        if !price.is_finite() || price <= 0.0 {
            return None;
        }
        let reference = data
            .get("open24h")
            .and_then(Self::number)
            .filter(|reference| reference.is_finite() && *reference > 0.0)
            .unwrap_or(price);
        let time = data
            .get("ts")
            .and_then(|value| value.as_i64())
            .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
            .unwrap_or_else(Utc::now);
        Some((api.to_owned(), Quote::new(price, reference, time)))
    }
}

impl Datafeed for OkxFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["OKX".to_owned(), "OKX Swap".to_owned()])
            .with_symbol_types([SymbolType::Crypto])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange(if inst_type(symbol) == "SWAP" {
                    "OKX Swap"
                } else {
                    "OKX"
                })
                .with_symbol_type(SymbolType::Crypto)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let symbol = request.symbol.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("okx-history-{}", api_symbol(&symbol)))
            .spawn(move || match Self::history_page(&request) {
                Ok(page) => {
                    eprintln!("OKX history returned {} candles", page.bars.len());
                    let _ = reply.send(Ok(page));
                }
                Err(error) => {
                    eprintln!("OKX history error: {error}");
                    let _ = reply.send(Err(error));
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start OKX history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let api = api_symbol(&subscription.symbol).to_owned();
        let sink = subscription.sink;
        let spawn = std::thread::Builder::new()
            .name(format!("okx-stream-{api}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("OKX stream runtime error: {error}");
                        sink.set_status(FeedStatus::Disconnected);
                        return;
                    }
                };
                runtime.block_on(async {
                    while sink.is_active() {
                        sink.set_status(FeedStatus::Connecting);
                        let (mut ws, _) = match connect_async(STREAM).await {
                            Ok(pair) => pair,
                            Err(error) => {
                                eprintln!("OKX live connection error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        let subscribe = serde_json::json!({
                            "op": "subscribe",
                            "args": [{"channel": "trades", "instId": api}],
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
                        eprintln!("OKX live stream subscribed: {api}");
                        sink.set_status(FeedStatus::Live);
                        let mut ping = tokio::time::interval(PING_EVERY);
                        ping.tick().await;
                        while sink.is_active() {
                            tokio::select! {
                                frame = ws.next() => match frame {
                                    Some(Ok(Message::Text(text))) => {
                                        let Ok(value) =
                                            serde_json::from_str::<serde_json::Value>(&text)
                                        else {
                                            continue;
                                        };
                                        for tick in OkxFeed::trades(&value) {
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
                                        eprintln!("OKX live WebSocket error: {error}");
                                        break;
                                    }
                                },
                                _ = ping.tick() => {
                                    if ws.send(Message::Text("ping".into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        sink.set_status(FeedStatus::Disconnected);
                        eprintln!("OKX live stream ended: {api}");
                        tokio::time::sleep(LIVE_RETRY).await;
                    }
                });
            });
        if let Err(error) = spawn {
            eprintln!("Could not start OKX stream worker: {error}");
        }
    }
}

/// Watchlist quotes from OKX's ticker channel, whose reference is the 24-hour open.
pub struct OkxQuotes;

impl Quotes for OkxQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        if symbols.is_empty() {
            return;
        }
        let symbols = symbols.to_vec();
        std::thread::spawn(move || {
            let mut by_api = HashMap::new();
            let mut args = Vec::new();
            for symbol in &symbols {
                let api = api_symbol(symbol).to_owned();
                args.push(serde_json::json!({"channel": "tickers", "instId": api}));
                by_api.insert(api, symbol.clone());
            }
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("OKX quotes runtime error: {error}");
                    return;
                }
            };
            runtime.block_on(async {
                while events.is_active() {
                    let (mut ws, _) = match connect_async(STREAM).await {
                        Ok(pair) => pair,
                        Err(error) => {
                            eprintln!("OKX quotes connection error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    let subscribe = serde_json::json!({"op": "subscribe", "args": args});
                    if ws
                        .send(Message::Text(subscribe.to_string().into()))
                        .await
                        .is_err()
                    {
                        tokio::time::sleep(LIVE_RETRY).await;
                        continue;
                    }
                    eprintln!("OKX quotes subscribed: {} instruments", args.len());
                    let mut ping = tokio::time::interval(PING_EVERY);
                    ping.tick().await;
                    while events.is_active() {
                        tokio::select! {
                            frame = ws.next() => match frame {
                                Some(Ok(Message::Text(text))) => {
                                    let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&text)
                                    else {
                                        continue;
                                    };
                                    let Some((api, quote)) = OkxFeed::ticker(&value) else {
                                        continue;
                                    };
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
                                    eprintln!("OKX quotes WebSocket error: {error}");
                                    break;
                                }
                            },
                            _ = ping.tick() => {
                                if ws.send(Message::Text("ping".into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    eprintln!("OKX quotes stream ended");
                    tokio::time::sleep(LIVE_RETRY).await;
                }
            });
        });
    }
}

/// Every listed spot and swap instrument, for the catalogue.
pub fn catalogue() -> Vec<Instrument> {
    let mut symbols = Vec::new();
    for (kind, exchange, source) in [
        ("SPOT", "OKX", DATA_PROVIDERS[6]),
        ("SWAP", "OKX Swap", DATA_PROVIDERS[6]),
    ] {
        match instruments(kind, exchange, source) {
            Ok(found) => symbols.extend(found),
            Err(error) => eprintln!("OKX {kind} catalogue error: {error}"),
        }
    }
    symbols
}

fn instruments(kind: &str, exchange: &str, source: &str) -> Result<Vec<Instrument>, String> {
    let body = ureq::get(&format!(
        "https://www.okx.com/api/v5/public/instruments?instType={kind}"
    ))
    .timeout(Duration::from_secs(20))
    .call()
    .map_err(|error| error.to_string())?
    .into_string()
    .map_err(|error| error.to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|error| error.to_string())?;
    let rows = value
        .get("data")
        .and_then(|data| data.as_array())
        .ok_or("unexpected instruments reply")?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let inst = row.get("instId")?.as_str()?;
            let description = match (
                row.get("baseCcy")
                    .or_else(|| row.get("ctValCcy"))
                    .and_then(|value| value.as_str()),
                row.get("quoteCcy")
                    .or_else(|| row.get("settleCcy"))
                    .and_then(|value| value.as_str()),
            ) {
                (Some(base), Some(quote)) => format!("{base} / {quote}"),
                _ => inst.to_owned(),
            };
            Some(
                Instrument::new(format!("{PREFIX}{inst}"))
                    .with_description(description)
                    .with_exchange(exchange)
                    .with_source(source)
                    .with_symbol_type(SymbolType::Crypto),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{OkxFeed, inst_type, is_okx};
    use egui_charts::model::Timeframe;
    use std::num::NonZeroU64;

    fn custom(seconds: u64) -> Timeframe {
        Timeframe::Custom(NonZeroU64::new(seconds).unwrap())
    }

    #[test]
    fn the_venue_prefix_is_stripped_for_the_api() {
        assert!(is_okx("OKX:BTC-USDT"));
        assert!(is_okx("okx:btc-usdt"));
        assert!(!is_okx("BTC-USDT"));
        assert_eq!(inst_type("OKX:BTC-USDT"), "SPOT");
        assert_eq!(inst_type("OKX:BTC-USDT-SWAP"), "SWAP");
    }

    #[test]
    fn the_interval_and_its_source_are_reported_together() {
        assert_eq!(OkxFeed::resolution(custom(180)).0, "3m");
        assert_eq!(OkxFeed::resolution(custom(7200)).0, "2H");
        // OKX has no 2m or 10m candles, so those are built from a finer interval.
        assert_eq!(OkxFeed::resolution(custom(120)), ("1m", Timeframe::Min1));
        assert_eq!(
            OkxFeed::resolution(custom(600)),
            ("5m", Timeframe::Min5)
        );
        assert_eq!(OkxFeed::resolution(Timeframe::Day1), ("1D", Timeframe::Day1));
    }

    #[test]
    fn candles_are_read_oldest_first() {
        let body = r#"{"code":"0","data":[
            ["1700000300000","3","4","2","3.5","10","0","0","1"],
            ["1700000000000","1","2","0.5","2","8","0","0","1"]
        ]}"#;
        let bars = OkxFeed::parse_candles(body).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].close, 2.0, "the older candle comes first");
        assert_eq!(bars[1].close, 3.5);
    }

    #[test]
    fn a_ticker_carries_the_24_hour_open_as_the_reference() {
        let message = serde_json::json!({
            "arg": {"channel": "tickers", "instId": "BTC-USDT"},
            "data": [{"instId": "BTC-USDT", "last": "42000.5", "open24h": "41000.0",
                      "ts": "1700000000000"}],
        });
        let (api, quote) = OkxFeed::ticker(&message).unwrap();
        assert_eq!(api, "BTC-USDT");
        assert_eq!((quote.last, quote.prev_close), (42000.5, 41000.0));
    }
}
