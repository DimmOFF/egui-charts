//! Capital.com's market data as an egui-charts feed: a REST session, bid/ask candles and a live
//! quote stream.
//!
//! Credentials come from `CAPITAL_API_KEY`, `CAPITAL_IDENTIFIER` and `CAPITAL_PASSWORD`, or from
//! `capital.json` beside the settings in `config/`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, FeedStatus, HistoryPage, HistoryRequest, Reply,
    Subscription,
};
use egui_charts::model::{Bar, Instrument, Quote, SymbolType, Tick, Timeframe};
use egui_charts::services::{Events, Quotes};
use egui_charts_terminal::{CapitalConnect, CapitalLogin, DATA_PROVIDERS};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::catalog::Symbols;
use super::deriv_feed::TIMEFRAMES;

const BASE: &str = "https://demo-api-capital.backend-capital.com/api/v1";
const STREAM: &str = "wss://api-streaming-capital.backend-capital.com/connect";

/// Capital.com serves at most this many candles per history request.
const HISTORY_COUNT: usize = 1000;
/// How long a closed live stream waits before it connects again.
const LIVE_RETRY: Duration = Duration::from_secs(5);
/// A REST session lapses after ten minutes without a request; renew before that.
const SESSION_TTL: Duration = Duration::from_secs(9 * 60);
/// The WebSocket needs a ping at least once every ten minutes.
const PING_EVERY: Duration = Duration::from_secs(9 * 60);
/// One WebSocket subscription takes at most this many instruments.
const EPICS_PER_SUBSCRIPTION: usize = 40;
/// The markets lookup behind watchlist quotes takes at most this many epics per request.
const EPICS_PER_LOOKUP: usize = 50;

/// The prefix that keeps a Capital.com epic apart from another venue's symbol.
pub const PREFIX: &str = "CAPITAL:";

/// Whether `symbol` names a Capital.com instrument.
pub fn is_capital(symbol: &str) -> bool {
    symbol
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// The epic of a chart symbol, which carries the venue prefix.
fn epic(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, epic)| epic)
}

/// The login a Capital.com session needs.
#[derive(Clone)]
pub struct Credentials {
    api_key: String,
    identifier: String,
    password: String,
}

impl Credentials {
    pub fn new(api_key: String, identifier: String, password: String) -> Self {
        Self {
            api_key,
            identifier,
            password,
        }
    }

    /// Writes the login to `capital.json` beside the settings, so the next start uses it.
    pub fn save(&self) -> Result<(), String> {
        let path = super::deriv_services::default_path()
            .parent()
            .map(|dir| dir.join("capital.json"))
            .ok_or_else(|| "Cannot locate the config folder".to_owned())?;
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        let text = serde_json::json!({
            "api_key": self.api_key,
            "identifier": self.identifier,
            "password": self.password,
        });
        let bytes = serde_json::to_vec_pretty(&text).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    }

    /// Reads the environment first, then `capital.json` beside the settings. A partial set is
    /// ignored rather than half-used, so a stale variable cannot shadow the file.
    pub fn load() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        if let (Some(api_key), Some(identifier), Some(password)) = (
            var("CAPITAL_API_KEY"),
            var("CAPITAL_IDENTIFIER"),
            var("CAPITAL_PASSWORD"),
        ) {
            return Some(Self {
                api_key,
                identifier,
                password,
            });
        }
        let path = super::deriv_services::default_path()
            .parent()?
            .join("capital.json");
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
            api_key: field("api_key")?,
            identifier: field("identifier")?,
            password: field("password")?,
        })
    }
}

struct Session {
    cst: String,
    token: String,
    /// When the session was last used, which is what its ten-minute lifetime counts.
    used: Instant,
}

/// The REST session shared by the catalogue, the history and the live streams, so one login serves
/// every request and a lapsed session is renewed once.
pub struct CapitalApi {
    credentials: Mutex<Option<Credentials>>,
    session: Mutex<Option<Session>>,
    agent: ureq::Agent,
}

impl CapitalApi {
    pub fn new(credentials: Option<Credentials>) -> Arc<Self> {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        Arc::new(Self {
            credentials: Mutex::new(credentials),
            session: Mutex::new(None),
            agent,
        })
    }

    /// Switches the shared session to a login the settings dialog validated.
    pub fn set_credentials(&self, credentials: Credentials) {
        *self
            .credentials
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(credentials);
        *self
            .session
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    /// Whether a login was configured at all, so a missing catalogue is not reported as an error.
    pub fn configured(&self) -> bool {
        self.credentials
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    fn login(&self, credentials: &Credentials) -> Result<Session, FeedError> {
        let body = serde_json::json!({
            "identifier": credentials.identifier,
            "password": credentials.password,
            "encryptedPassword": false,
        });
        let response = self
            .agent
            .post(&format!("{BASE}/session"))
            .set("X-CAP-API-KEY", &credentials.api_key)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .send_string(&body.to_string())
            .map_err(status_error)?;
        let header = |name| {
            response
                .header(name)
                .ok_or_else(|| {
                    FeedError::InvalidData(format!("Capital.com sent no {name} header"))
                })
                .map(str::to_owned)
        };
        Ok(Session {
            cst: header("CST")?,
            token: header("X-SECURITY-TOKEN")?,
            used: Instant::now(),
        })
    }

    /// The session tokens, logging in when none is held or the last one lapsed.
    pub fn tokens(&self) -> Result<(String, String), FeedError> {
        // Clone before taking the session lock: `set_credentials` takes both, and nesting the
        // locks the other way round would deadlock.
        let credentials = self
            .credentials
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if session
            .as_ref()
            .is_none_or(|session| session.used.elapsed() > SESSION_TTL)
        {
            let credentials = credentials.as_ref().ok_or_else(|| {
                FeedError::Other("Capital.com credentials are not set".to_owned())
            })?;
            *session = Some(self.login(credentials)?);
        }
        let session = session.as_mut().expect("a session was ensured above");
        // A live stream hands these to the service too, so a reconnect does not log in again.
        session.used = Instant::now();
        Ok((session.cst.clone(), session.token.clone()))
    }

    /// One authenticated REST call, renewing the session once when the service rejects it.
    fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&str>,
    ) -> Result<String, FeedError> {
        let credentials = self
            .credentials
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or_else(|| FeedError::Other("Capital.com credentials are not set".to_owned()))?;
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if session
            .as_ref()
            .is_none_or(|session| session.used.elapsed() > SESSION_TTL)
        {
            *session = Some(self.login(&credentials)?);
        }
        let mut url = format!("{BASE}{path}");
        if !query.is_empty() {
            url.push('?');
            let pairs: Vec<String> = query
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            url.push_str(&pairs.join("&"));
        }
        for attempt in 0..2 {
            let (cst, token) = {
                let session = session.as_ref().expect("a session was ensured above");
                (session.cst.clone(), session.token.clone())
            };
            let request = self
                .agent
                .request(method, &url)
                .set("CST", &cst)
                .set("X-SECURITY-TOKEN", &token)
                .set("Accept", "application/json");
            let result = match body {
                Some(body) => request
                    .set("Content-Type", "application/json")
                    .send_string(body),
                None => request.call(),
            };
            match result {
                Ok(response) => {
                    session.as_mut().expect("a session was ensured above").used = Instant::now();
                    return response
                        .into_string()
                        .map_err(|error| FeedError::Network(error.to_string()));
                }
                Err(ureq::Error::Status(401, _)) if attempt == 0 => {
                    *session = Some(self.login(&credentials)?);
                }
                Err(error) => return Err(status_error(error)),
            }
        }
        Err(FeedError::Other(
            "Capital.com kept rejecting the renewed session".to_owned(),
        ))
    }

    /// Every market the account can see, as chart instruments.
    pub fn instruments(&self) -> Result<Vec<Instrument>, FeedError> {
        let body = self.request("GET", "/markets", &[], None)?;
        let value: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| FeedError::InvalidData(error.to_string()))?;
        let markets = value
            .get("markets")
            .and_then(|value| value.as_array())
            .ok_or_else(|| FeedError::InvalidData("Unexpected markets reply".to_owned()))?;
        Ok(markets
            .iter()
            .filter_map(|market| {
                let epic = market.get("epic")?.as_str()?;
                let name = market
                    .get("instrumentName")
                    .and_then(|value| value.as_str())
                    .unwrap_or(epic);
                Some(
                    Instrument::new(format!("{PREFIX}{epic}"))
                        .with_description(name)
                        .with_exchange("Capital.com")
                        .with_source(DATA_PROVIDERS[3])
                        .with_symbol_type(symbol_type(
                            market
                                .get("instrumentType")
                                .and_then(|value| value.as_str()),
                        )),
                )
            })
            .collect())
    }
}

fn status_error(error: ureq::Error) -> FeedError {
    match error {
        ureq::Error::Status(429, _) => FeedError::RateLimited { retry_after: None },
        ureq::Error::Status(401, response) => {
            let body = response.into_string().unwrap_or_default();
            FeedError::Other(format!(
                "Capital.com rejected the login (HTTP 401: {body}). Use the custom password of \
                 an API key generated on the demo account with 2FA enabled."
            ))
        }
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            FeedError::Other(format!("Capital.com HTTP {code}: {body}"))
        }
        ureq::Error::Transport(error) => FeedError::Network(error.to_string()),
    }
}

/// Validates the login the settings dialog entered, then switches the shared session and the
/// catalogue to it.
pub struct Connector {
    api: Arc<CapitalApi>,
    symbols: Symbols,
}

impl Connector {
    pub fn new(api: Arc<CapitalApi>, symbols: Symbols) -> Arc<Self> {
        Arc::new(Self { api, symbols })
    }
}

impl CapitalConnect for Connector {
    fn connect(&self, login: CapitalLogin) -> Result<(), String> {
        let credentials = Credentials::new(login.api_key, login.identifier, login.password);
        // Save before probing, so a rejected login still leaves the entered login on disk to fix
        // in place instead of reporting that the file was never written.
        credentials.save()?;
        // A throwaway session proves the login before the shared one is switched, so a typo
        // leaves the working feed alone.
        let probe = CapitalApi::new(Some(credentials.clone()));
        let instruments = probe.instruments().map_err(|error| error.to_string())?;
        self.symbols.insert(instruments);
        self.api.set_credentials(credentials);
        Ok(())
    }

    fn connected(&self) -> bool {
        self.api.configured()
    }
}

fn symbol_type(instrument_type: Option<&str>) -> SymbolType {
    match instrument_type {
        Some("CURRENCIES" | "FOREX") => SymbolType::Forex,
        Some("CRYPTOCURRENCIES") => SymbolType::Crypto,
        Some("COMMODITIES") => SymbolType::Commodity,
        Some("INDICES") => SymbolType::Index,
        Some("SHARES") => SymbolType::Stock,
        Some("BONDS") => SymbolType::Bond,
        Some("ETFS") => SymbolType::Fund,
        _ => SymbolType::Cfd,
    }
}

/// Candle history and live quotes of Capital.com.
pub struct CapitalFeed {
    symbols: Symbols,
    api: Arc<CapitalApi>,
}

impl CapitalFeed {
    /// A feed whose symbols resolve through `symbols`, the catalogue the search loaded.
    pub fn new(symbols: Symbols, api: Arc<CapitalApi>) -> Self {
        Self { symbols, api }
    }

    /// The service's resolution for `timeframe`, and the interval those candles actually are.
    /// Capital.com has no 2h, 3h, 10m or monthly candles, so those ask for a finer interval and
    /// are folded into the chart's own bars.
    fn resolution(timeframe: Timeframe) -> (&'static str, Timeframe) {
        match timeframe {
            Timeframe::Min5 => ("MINUTE_5", Timeframe::Min5),
            Timeframe::Min15 => ("MINUTE_15", Timeframe::Min15),
            Timeframe::Min30 => ("MINUTE_30", Timeframe::Min30),
            Timeframe::Hour1 => ("HOUR", Timeframe::Hour1),
            Timeframe::Hour4 => ("HOUR_4", Timeframe::Hour4),
            Timeframe::Day1 => ("DAY", Timeframe::Day1),
            Timeframe::Week1 => ("WEEK", Timeframe::Week1),
            Timeframe::Month1 | Timeframe::Months(_) => ("DAY", Timeframe::Day1),
            Timeframe::Weeks(_) => ("DAY", Timeframe::Day1),
            Timeframe::Custom(seconds) if seconds.get().is_multiple_of(86_400) => {
                ("DAY", Timeframe::Day1)
            }
            Timeframe::Custom(seconds) if seconds.get().is_multiple_of(3600) => {
                ("HOUR", Timeframe::Hour1)
            }
            _ => ("MINUTE", Timeframe::Min1),
        }
    }

    /// The middle of a bid/ask pair, which is the price a chart draws.
    fn mid(price: &serde_json::Value) -> Option<f64> {
        let bid = price.get("bid")?.as_f64()?;
        let ask = price.get("ask")?.as_f64()?;
        let mid = (bid + ask) / 2.0;
        (bid > 0.0 && ask > 0.0 && mid.is_finite()).then_some(mid)
    }

    fn bar(row: &serde_json::Value) -> Option<Bar> {
        let time = row
            .get("snapshotTimeUTC")
            .or_else(|| row.get("snapshotTime"))?
            .as_str()?;
        let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
        let open = Self::mid(row.get("openPrice")?)?;
        let high = Self::mid(row.get("highPrice")?)?;
        let low = Self::mid(row.get("lowPrice")?)?;
        let close = Self::mid(row.get("closePrice")?)?;
        let volume = row
            .get("lastTradedVolume")
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0);
        Some(Bar::new(
            Utc.from_utc_datetime(&time),
            open,
            high,
            low,
            close,
            volume,
        ))
    }

    fn parse_prices(body: &str) -> Option<Vec<Bar>> {
        let value: serde_json::Value = serde_json::from_str(body).ok()?;
        let rows = value.get("prices")?.as_array()?;
        Some(rows.iter().filter_map(Self::bar).collect())
    }

    fn history_page(
        api: &CapitalApi,
        request: &HistoryRequest,
    ) -> Result<HistoryPage, FeedError> {
        let (resolution, source) = Self::resolution(request.timeframe);
        let count = request.count.clamp(1, HISTORY_COUNT);
        let ratio = (request.timeframe.duration_ms() / source.duration_ms()).max(1);
        let source_count = count
            .saturating_mul(usize::try_from(ratio).unwrap_or(HISTORY_COUNT))
            .clamp(1, HISTORY_COUNT);
        let mut query = vec![
            ("resolution", resolution.to_owned()),
            ("max", source_count.to_string()),
        ];
        if let Some(before) = request.before {
            // `to` filters on the bar's snapshot, which is its open.
            query.push(("to", before.format("%Y-%m-%dT%H:%M:%S").to_string()));
        }
        if let Some(since) = request.since {
            query.push(("from", since.format("%Y-%m-%dT%H:%M:%S").to_string()));
        }
        let body = api.request(
            "GET",
            &format!("/prices/{}", epic(&request.symbol)),
            &query,
            None,
        )?;
        let bars = Self::parse_prices(&body)
            .ok_or_else(|| FeedError::InvalidData("Unexpected prices reply".to_owned()))?;
        // Capital.com caps a request without `to` to roughly six months of intraday candles, so
        // a page shorter than `max` is not the end of history; an empty page is.
        let end_of_history = bars.is_empty();
        let bars = if request.timeframe == source {
            bars
        } else {
            egui_charts::data::resample(&bars, source, request.clock.clone()).ok_or_else(|| {
                FeedError::InvalidData(format!(
                    "Capital.com {} bars do not fold into {}",
                    source.as_str(),
                    request.timeframe.as_str()
                ))
            })?
        };
        Ok(HistoryPage::new(bars, end_of_history))
    }
}

impl Datafeed for CapitalFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges(["Capital.com".to_owned()])
            .with_symbol_types([
                SymbolType::Forex,
                SymbolType::Crypto,
                SymbolType::Commodity,
                SymbolType::Index,
                SymbolType::Stock,
                SymbolType::Bond,
                SymbolType::Fund,
                SymbolType::Cfd,
            ])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self.symbols.get(symbol).unwrap_or_else(|| {
            Instrument::new(symbol)
                .with_exchange("Capital.com")
                .with_symbol_type(SymbolType::Cfd)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let api = Arc::clone(&self.api);
        let symbol = request.symbol.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("capital-history-{symbol}"))
            .spawn(move || match Self::history_page(&api, &request) {
                Ok(page) => {
                    eprintln!("Capital.com history returned {} candles", page.bars.len());
                    let _ = reply.send(Ok(page));
                }
                Err(error) => {
                    eprintln!("Capital.com history error: {error}");
                    let _ = reply.send(Err(error));
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Capital.com history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let api = Arc::clone(&self.api);
        let epic = epic(&subscription.symbol).to_owned();
        let sink = subscription.sink;
        let spawn = std::thread::Builder::new()
            .name(format!("capital-stream-{epic}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("Capital.com stream runtime error: {error}");
                        sink.set_status(FeedStatus::Disconnected);
                        return;
                    }
                };
                // The stream closes on a network blip and the chart only asks once, so the worker
                // reconnects until it stops listening.
                runtime.block_on(async {
                    while sink.is_active() {
                        sink.set_status(FeedStatus::Connecting);
                        let (cst, token) = match api.tokens() {
                            Ok(tokens) => tokens,
                            Err(error) => {
                                eprintln!("Capital.com login error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        let (mut ws, _) = match connect_async(STREAM).await {
                            Ok(pair) => pair,
                            Err(error) => {
                                eprintln!("Capital.com live connection error: {error}");
                                sink.set_status(FeedStatus::Disconnected);
                                tokio::time::sleep(LIVE_RETRY).await;
                                continue;
                            }
                        };
                        let subscribe = serde_json::json!({
                            "destination": "marketData.subscribe",
                            "correlationId": "1",
                            "cst": &cst,
                            "securityToken": &token,
                            "payload": { "epics": [epic] },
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
                        eprintln!("Capital.com live stream subscribed: {epic}");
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
                                        let Some((price, time)) = quote(&value) else {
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
                                        eprintln!("Capital.com live WebSocket error: {error}");
                                        break;
                                    }
                                },
                                _ = ping.tick() => {
                                    let message = serde_json::json!({
                                        "destination": "ping",
                                        "correlationId": "2",
                                        "cst": &cst,
                                        "securityToken": &token,
                                    });
                                    if ws
                                        .send(Message::Text(message.to_string().into()))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                        sink.set_status(FeedStatus::Disconnected);
                        eprintln!("Capital.com live stream ended: {epic}");
                        tokio::time::sleep(LIVE_RETRY).await;
                    }
                });
            });
        if let Err(error) = spawn {
            eprintln!("Could not start Capital.com stream worker: {error}");
        }
    }
}

/// The middle price and time of a `quote` message, or `None` for any other message.
fn quote(value: &serde_json::Value) -> Option<(f64, DateTime<Utc>)> {
    if value.get("destination")?.as_str()? != "quote" {
        return None;
    }
    let payload = value.get("payload")?;
    let bid = payload.get("bid")?.as_f64()?;
    let offer = payload.get("ofr")?.as_f64()?;
    let price = (bid + offer) / 2.0;
    if bid <= 0.0 || offer <= 0.0 || !price.is_finite() {
        return None;
    }
    let time = payload
        .get("timestamp")?
        .as_i64()
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())?;
    Some((price, time))
}

/// Watchlist quotes from one Capital.com stream, whose reference is the market's previous close.
pub struct CapitalQuotes {
    api: Arc<CapitalApi>,
}

impl CapitalQuotes {
    pub fn new(api: Arc<CapitalApi>) -> Self {
        Self { api }
    }

    /// The middle price of a market snapshot and its change from the previous close.
    fn snapshot(market: &serde_json::Value) -> Option<(String, f64, f64)> {
        let epic = market.get("epic")?.as_str()?.to_owned();
        let bid = market.get("bid")?.as_f64()?;
        let offer = market.get("offer")?.as_f64()?;
        let price = (bid + offer) / 2.0;
        if bid <= 0.0 || offer <= 0.0 || !price.is_finite() {
            return None;
        }
        let change = market
            .get("netChange")
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0);
        Some((epic, price, price - change))
    }

    /// The current price and previous close of every epic, looked up in one request per 50.
    fn references(api: &CapitalApi, epics: &[String]) -> HashMap<String, f64> {
        let mut references = HashMap::new();
        for batch in epics.chunks(EPICS_PER_LOOKUP) {
            let body = match api.request(
                "GET",
                "/markets",
                &[("epics", batch.join(","))],
                None,
            ) {
                Ok(body) => body,
                Err(error) => {
                    eprintln!("Capital.com quote snapshot error: {error}");
                    continue;
                }
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
                continue;
            };
            for market in value
                .get("markets")
                .and_then(|value| value.as_array())
                .into_iter()
                .flatten()
            {
                if let Some((epic, _, reference)) = Self::snapshot(market) {
                    references.insert(epic, reference);
                }
            }
        }
        references
    }
}

impl Quotes for CapitalQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        let symbols: Vec<String> = symbols.to_vec();
        if symbols.is_empty() {
            return;
        }
        let api = Arc::clone(&self.api);
        std::thread::spawn(move || {
            let epics: Vec<String> = symbols.iter().map(|symbol| epic(symbol).to_owned()).collect();
            let mut references = Self::references(&api, &epics);
            let by_epic: HashMap<String, String> = symbols
                .iter()
                .map(|symbol| (epic(symbol).to_owned(), symbol.clone()))
                .collect();
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("Capital.com quotes runtime error: {error}");
                    return;
                }
            };
            runtime.block_on(async {
                // The watchlist only subscribes again when its symbols change, so a stream the
                // service closes stays closed until this worker connects it again.
                while events.is_active() {
                    let (cst, token) = match api.tokens() {
                        Ok(tokens) => tokens,
                        Err(error) => {
                            eprintln!("Capital.com quotes login error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    let (mut ws, _) = match connect_async(STREAM).await {
                        Ok(pair) => pair,
                        Err(error) => {
                            eprintln!("Capital.com quotes connection error: {error}");
                            tokio::time::sleep(LIVE_RETRY).await;
                            continue;
                        }
                    };
                    for (index, batch) in epics.chunks(EPICS_PER_SUBSCRIPTION).enumerate() {
                        let subscribe = serde_json::json!({
                            "destination": "marketData.subscribe",
                            "correlationId": format!("subscribe-{index}"),
                            "cst": &cst,
                            "securityToken": &token,
                            "payload": { "epics": batch },
                        });
                        if ws
                            .send(Message::Text(subscribe.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    eprintln!("Capital.com quotes subscribed: {} epics", epics.len());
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
                                    let Some(epic) = value
                                        .get("payload")
                                        .and_then(|payload| payload.get("epic"))
                                        .and_then(|epic| epic.as_str())
                                    else {
                                        continue;
                                    };
                                    let Some((price, time)) = quote(&value) else {
                                        continue;
                                    };
                                    let Some(symbol) = by_epic.get(epic) else {
                                        continue;
                                    };
                                    let reference =
                                        *references.entry(epic.to_owned()).or_insert(price);
                                    events.push((
                                        symbol.clone(),
                                        Quote::new(price, reference, time),
                                    ));
                                }
                                Some(Ok(Message::Ping(payload))) => {
                                    if ws.send(Message::Pong(payload)).await.is_err() {
                                        break;
                                    }
                                }
                                Some(Ok(Message::Close(_))) | None => break,
                                Some(Ok(_)) => {}
                                Some(Err(error)) => {
                                    eprintln!("Capital.com quotes WebSocket error: {error}");
                                    break;
                                }
                            },
                            _ = ping.tick() => {
                                let message = serde_json::json!({
                                    "destination": "ping",
                                    "correlationId": "ping",
                                    "cst": &cst,
                                    "securityToken": &token,
                                });
                                if ws
                                    .send(Message::Text(message.to_string().into()))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    eprintln!("Capital.com quotes stream ended");
                    tokio::time::sleep(LIVE_RETRY).await;
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{CapitalFeed, epic, is_capital, quote, symbol_type};
    use egui_charts::model::{SymbolType, Timeframe};

    /// A Capital.com symbol carries its venue, so another venue's symbol of the same name cannot
    /// take its place.
    #[test]
    fn capital_symbols_keep_their_prefix() {
        assert!(is_capital("CAPITAL:EURUSD"));
        assert!(is_capital("capital:gold"));
        assert!(!is_capital("EURUSD"));
        assert_eq!(epic("CAPITAL:EURUSD"), "EURUSD");
        assert_eq!(epic("EURUSD"), "EURUSD");
    }

    /// The intervals Capital.com lacks ask for the finer one they fold from.
    #[test]
    fn unsupported_intervals_fold_from_a_native_one() {
        assert_eq!(
            CapitalFeed::resolution(Timeframe::Min5),
            ("MINUTE_5", Timeframe::Min5)
        );
        assert_eq!(
            CapitalFeed::resolution(Timeframe::Hour4),
            ("HOUR_4", Timeframe::Hour4)
        );
        assert_eq!(
            CapitalFeed::resolution(Timeframe::Month1),
            ("DAY", Timeframe::Day1)
        );
        assert_eq!(
            CapitalFeed::resolution(Timeframe::Custom(
                std::num::NonZeroU64::new(7200).unwrap()
            )),
            ("HOUR", Timeframe::Hour1)
        );
        assert_eq!(
            CapitalFeed::resolution(Timeframe::Custom(
                std::num::NonZeroU64::new(180).unwrap()
            )),
            ("MINUTE", Timeframe::Min1)
        );
    }

    /// The candles of a bid/ask pair are drawn at their middle, in UTC.
    #[test]
    fn candles_use_the_middle_of_bid_and_ask() {
        let body = r#"{"prices":[{"snapshotTimeUTC":"2026-09-18T09:00:00",
            "openPrice":{"bid":30.0,"ask":30.2},"highPrice":{"bid":30.4,"ask":30.6},
            "lowPrice":{"bid":29.8,"ask":30.0},"closePrice":{"bid":30.2,"ask":30.4},
            "lastTradedVolume":12}]}"#;
        let bars = CapitalFeed::parse_prices(body).expect("prices parse");
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].time.to_rfc3339(), "2026-09-18T09:00:00+00:00");
        assert!((bars[0].open - 30.1).abs() < 1e-9);
        assert!((bars[0].high - 30.5).abs() < 1e-9);
        assert!((bars[0].low - 29.9).abs() < 1e-9);
        assert!((bars[0].close - 30.3).abs() < 1e-9);
        assert_eq!(bars[0].volume, 12.0);
    }

    /// A live quote is the middle of its bid and offer, stamped in milliseconds.
    #[test]
    fn live_quotes_use_the_middle_price() {
        let message = serde_json::json!({
            "destination": "quote",
            "payload": {"epic": "GOLD", "bid": 2000.0, "ofr": 2002.0, "timestamp": 1_700_000_000_000i64},
        });
        let (price, time) = quote(&message).expect("a quote");
        assert!((price - 2001.0).abs() < 1e-9);
        assert_eq!(time.timestamp_millis(), 1_700_000_000_000);
        assert!(quote(&serde_json::json!({"destination": "ping"})).is_none());
    }

    #[test]
    fn instrument_types_map_to_symbol_types() {
        assert_eq!(symbol_type(Some("CURRENCIES")), SymbolType::Forex);
        assert_eq!(
            symbol_type(Some("CRYPTOCURRENCIES")),
            SymbolType::Crypto
        );
        assert_eq!(symbol_type(Some("INDICES")), SymbolType::Index);
        assert_eq!(symbol_type(None), SymbolType::Cfd);
    }
}
