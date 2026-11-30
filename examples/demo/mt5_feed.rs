//! MetaTrader 5 through the terminal's local pipe: the symbol catalogue, bar history, live ticks
//! and watchlist quotes.
//!
//! MT5 has no public network API, so nothing here is remote: the `mt5-rs` crate speaks the same
//! local named-pipe protocol the official Python package uses, which needs the terminal running
//! and logged in on this machine and nothing else.

use chrono::{TimeZone, Utc};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, FeedStatus, HistoryPage, HistoryRequest, Reply,
    Subscription,
};
use egui_charts::model::{Bar, Instrument, Quote, SymbolType, Tick, Timeframe, TimezoneId};
use egui_charts::services::{Events, Quotes};
use egui_charts_terminal::DATA_PROVIDERS;
use mt5_rs::Mt5Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::catalog::Symbols;

/// How often a live stream asks the terminal for the ticks it has not seen yet.
const TICK_POLL: Duration = Duration::from_millis(250);
/// How often watchlist quotes are refreshed.
const QUOTE_POLL: Duration = Duration::from_secs(1);
/// Ticks fetched per poll; the terminal keeps a bounded tick history.
const TICK_BATCH: i32 = 1000;
/// Bars the terminal serves at most per request.
const HISTORY_COUNT: i32 = 5000;
/// Every tick its database holds, both quote and trade changes.
const TICKS_ALL: i32 = 3;
/// The reference price of a watchlist quote changes once a session.
const CLOSE_TTL: Duration = Duration::from_secs(60);
/// A terminal whose newest quote is older than this has its clock offset left alone.
const LIVE_WINDOW: i64 = 300;

/// MT5's own timeframe codes, which its protocol uses instead of names.
const TIMEFRAME_D1: i32 = 16408;

/// MT5's own timeframe codes, which its protocol uses instead of names: minute codes are plain
/// minutes, hourly ones are `16384 + hours`. The 2m, 3m, 10m and 2h presets are native too; a
/// one-minute code would make the chart keep only the last minute of each slot.
fn timeframe_code(timeframe: Timeframe) -> i32 {
    match timeframe {
        Timeframe::Min1 => 1,
        Timeframe::Min5 => 5,
        Timeframe::Min15 => 15,
        Timeframe::Min30 => 30,
        Timeframe::Hour1 => 16385,
        Timeframe::Hour4 => 16388,
        Timeframe::Day1 => TIMEFRAME_D1,
        // MT5's native weekly and monthly codes; their bars are stamped at the broker's week
        // and month open, which the chart's venue clock lines up with.
        Timeframe::Week1 => 32769,
        Timeframe::Month1 => 49153,
        Timeframe::Custom(seconds) => match seconds.get() {
            120 => 2,
            180 => 3,
            600 => 10,
            7200 => 16386,
            _ => 1,
        },
        _ => 1,
    }
}

/// The ticker of a Pine symbol id: chart ids carry their venue, as `MT5:SPX500`, and the
/// terminal knows the ticker alone.
fn ticker(symbol: &str) -> &str {
    symbol.rsplit_once(':').map_or(symbol, |(_, ticker)| ticker)
}

/// The class a symbol belongs to, as the terminal files it in its own tree.
fn symbol_type(path: &str) -> SymbolType {
    let root = path.split('\\').next().unwrap_or_default();
    match root.to_ascii_lowercase().as_str() {
        "fx" | "forex" => SymbolType::Forex,
        "crypto" => SymbolType::Crypto,
        "metals" | "energy" | "commodities" => SymbolType::Commodity,
        "indices" | "indexes" => SymbolType::Index,
        "stocks" | "shares" => SymbolType::Stock,
        _ => SymbolType::Cfd,
    }
}

/// Where the terminal listens and how far its clock runs from UTC.
#[derive(Clone)]
pub struct Connection {
    pipe: Arc<str>,
    /// Broker server time minus UTC, in seconds: MT5 stamps bars and ticks in server time.
    /// Shared, because a terminal that had not synced when this was measured is corrected by the
    /// live streams once their ticks say what its clock is. [`UNMEASURED`] until a live quote
    /// measures it.
    offset: Arc<AtomicI64>,
    /// The offset the user pinned, used while no live quote has measured the clock.
    /// [`UNMEASURED`] leaves the clock to be measured.
    pinned: Arc<AtomicI64>,
    /// The offset a live quote measured in an earlier session, kept for a terminal started while
    /// the market is closed and nothing live is there to measure.
    remembered: i64,
}

/// A clock offset no live quote has measured yet.
const UNMEASURED: i64 = i64::MIN;

impl Connection {
    /// The terminal running on this machine, or `None` when none answers.
    pub fn open() -> Option<Self> {
        Self::open_with(Arc::new(AtomicI64::new(UNMEASURED)))
    }

    /// The terminal, with `pinned` as the clock offset to use until a live quote measures it.
    pub fn open_with(pinned: Arc<AtomicI64>) -> Option<Self> {
        // A diagnostic switch: `TV_NO_MT5=1` runs the app as if no terminal were open.
        if std::env::var_os("TV_NO_MT5").is_some() {
            return None;
        }
        let pipe = discover()?;
        let measured = clock_offset(&pipe);
        if let Some(offset) = measured {
            write_offset(&clock_path(), offset);
        }
        let remembered = measured.or_else(|| read_offset(&clock_path()));
        if measured.is_none()
            && pinned.load(Ordering::Relaxed) == UNMEASURED
            && remembered.is_none()
        {
            eprintln!("MT5 clock offset unknown; bar and tick times may be shifted");
        }
        Some(Self {
            pipe: pipe.into(),
            offset: Arc::new(AtomicI64::new(measured.unwrap_or(UNMEASURED))),
            pinned,
            remembered: remembered.unwrap_or(0),
        })
    }

    /// Every symbol the terminal offers, with the class and description it gives it.
    pub fn instruments(&self) -> Vec<Instrument> {
        let Ok(client) = self.client() else {
            return Vec::new();
        };
        // Bars and ticks are stamped in server time, so the broker's midnight dates the candles.
        // shortcut: a fixed offset does not follow the broker's DST; measure the zone again at
        // open once the terminal exposes its own time zone name.
        let venue = TimezoneId::fixed_offset(self.offset().clamp(-86_399, 86_399) as i32)
            .unwrap_or_else(TimezoneId::utc);
        match client.symbols_get() {
            Ok(symbols) => symbols
                .into_iter()
                .map(|symbol| {
                    Instrument::new(&symbol.name)
                        .with_description(&symbol.description)
                        .with_exchange("MT5")
                        .with_source(DATA_PROVIDERS[2])
                        .with_symbol_type(symbol_type(&symbol.path))
                        .with_time_zone(venue.clone())
                })
                .collect(),
            Err(error) => {
                eprintln!("MT5 catalogue error: {error}");
                Vec::new()
            }
        }
    }

    /// A client of its own: the terminal accepts one pipe connection per thread.
    fn client(&self) -> Result<Mt5Client, FeedError> {
        connect(&self.pipe)
    }

    /// Broker server time minus UTC, in seconds: a measured offset, the pinned one while nothing
    /// live has measured it, the last remembered one after that, and 0 when none is known.
    fn offset(&self) -> i64 {
        let measured = self.offset.load(Ordering::Relaxed);
        if measured != UNMEASURED {
            return measured;
        }
        let pinned = self.pinned.load(Ordering::Relaxed);
        if pinned != UNMEASURED {
            return pinned;
        }
        self.remembered
    }

    /// Corrects the offset from a live server-time stamp. A connection opened while the terminal
    /// was still syncing measured 0 and would otherwise stamp bars, ticks and quotes hours off.
    fn observe(&self, server_ms: i64) {
        let Some(offset) = observed_offset(server_ms, Utc::now().timestamp_millis()) else {
            return;
        };
        if self.offset.load(Ordering::Relaxed) != offset {
            eprintln!("MT5 clock offset corrected to {offset} s");
            self.offset.store(offset, Ordering::Relaxed);
            write_offset(&clock_path(), offset);
        }
    }

    /// A server-time timestamp in milliseconds, as UTC milliseconds.
    fn utc_ms(&self, server_ms: i64) -> i64 {
        server_ms - self.offset() * 1000
    }
}

fn connect(pipe: &str) -> Result<Mt5Client, FeedError> {
    let mut client = Mt5Client::new();
    client
        .initialize(Some(pipe))
        .map_err(|error| FeedError::Network(format!("MT5 terminal: {error}")))?;
    Ok(client)
}

/// The pipe of the terminal running on this machine, or `None` when none answers.
fn discover() -> Option<String> {
    // The crate panics instead of answering nothing; keep that quiet, it is the normal no-terminal
    // case.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let found = std::panic::catch_unwind(mt5_rs::discover_mt5_pipe).ok();
    std::panic::set_hook(previous);
    found
}

/// A clock difference in seconds rounded to the quarter hours broker clocks sit on.
fn rounded_offset(delta: i64) -> i64 {
    (delta as f64 / 900.0).round() as i64 * 900
}

/// The broker offset a server-time stamp implies, or `None` when the stamp is far behind UTC: that
/// is history, and measuring the clock from it would shift every bar and quote.
fn observed_offset(server_ms: i64, now_ms: i64) -> Option<i64> {
    (server_ms > 0 && now_ms - server_ms <= LIVE_WINDOW * 1000)
        .then(|| rounded_offset((server_ms - now_ms) / 1000))
}

/// The terminal's clock offset from UTC, measured from its newest live quote, or `None` while the
/// market is closed and nothing live is there to compare.
fn clock_offset(pipe: &str) -> Option<i64> {
    let client = connect(pipe).ok()?;
    let symbols = client.symbols_get().ok()?;
    let now = Utc::now().timestamp();
    let newest = symbols.iter().map(|symbol| symbol.time).max().unwrap_or(0);
    (newest != 0 && now - newest <= LIVE_WINDOW).then(|| rounded_offset(newest - now))
}

/// The file the last measured clock offset is kept in, beside the app's settings.
fn clock_path() -> PathBuf {
    crate::deriv_services::default_path().with_file_name("mt5_clock")
}

/// The clock offset a live quote measured last, or `None` when the file holds no sane offset.
fn read_offset(path: &Path) -> Option<i64> {
    let offset = std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<i64>()
        .ok()?;
    (offset.abs() < 86_400).then_some(offset)
}

/// Keeps a measured offset for the next start, when the market may be closed.
fn write_offset(path: &Path, offset: i64) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, offset.to_string());
}

/// A tick's server time in milliseconds; older builds only fill the second field.
fn tick_ms(tick: &mt5_rs::Tick) -> i64 {
    if tick.time_msc > 0 {
        tick.time_msc
    } else {
        tick.time * 1000
    }
}

/// Where a live stream starts, in server time: a minute before the terminal's newest tick, so the
/// current bar is complete. The cursor must stay in server time; taken from the UTC clock it would
/// ask for a window the server has not reached whenever the measured offset is short, and the
/// terminal would answer with old ticks that the filter drops, silently freezing the chart.
fn tick_anchor(latest: Option<i64>, now_ms: i64, offset: i64) -> i64 {
    (match latest.filter(|ms| *ms > 0) {
        Some(ms) => ms,
        // A symbol with no tick of its own: the UTC clock and the measured offset are all there is.
        None => now_ms + offset * 1000,
    }) - 60_000
}

/// The terminal this session talks to. A terminal started after the app is used from the next
/// request on, so starting MetaTrader 5 does not need a restart.
pub struct Mt5Link {
    connection: Mutex<Option<Connection>>,
    /// The symbols the terminal lists, filled whenever a connection is made.
    symbols: Symbols,
    /// When the terminal was last looked for, so a missing one is looked for now and then
    /// rather than on every request.
    attempt: Mutex<Option<Instant>>,
    /// The clock offset the user pinned, shared with every connection this link opens.
    pinned: Arc<AtomicI64>,
}

/// How often a missing terminal is looked for again.
const RECONNECT: Duration = Duration::from_secs(5);

impl Mt5Link {
    /// A link over `symbols` that uses `connection` when one was found at startup.
    pub fn new(symbols: Symbols, connection: Option<Connection>) -> Self {
        // The chart's first symbol may be an MT5 one, so its catalogue is ready at once.
        if let Some(connection) = &connection {
            symbols.insert(connection.instruments());
        }
        let pinned = connection.as_ref().map_or_else(
            || Arc::new(AtomicI64::new(UNMEASURED)),
            |connection| Arc::clone(&connection.pinned),
        );
        Self {
            connection: Mutex::new(connection),
            symbols,
            attempt: Mutex::new(None),
            pinned,
        }
    }

    /// Pins the broker clock offset, in seconds, or leaves it to be measured. A live quote still
    /// wins, so a pinned value only bridges a closed market.
    pub fn set_clock_offset(&self, seconds: Option<i64>) {
        let offset = seconds.unwrap_or(UNMEASURED);
        if self.pinned.swap(offset, Ordering::Relaxed) == offset {
            return;
        }
        // The catalogue's time zones date the candles, so they follow the new offset.
        let held = self
            .connection
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(connection) = held.as_ref() {
            self.symbols.insert(connection.instruments());
        }
    }

    /// The terminal, looking for one that started since the last look.
    pub fn connection(&self) -> Option<Connection> {
        let mut held = self
            .connection
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if held.is_none() {
            let mut attempt = self
                .attempt
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if attempt.is_some_and(|at: Instant| at.elapsed() < RECONNECT) {
                return None;
            }
            *attempt = Some(Instant::now());
            let connection = Connection::open_with(Arc::clone(&self.pinned))?;
            self.symbols.insert(connection.instruments());
            *held = Some(connection);
        }
        held.clone()
    }

    /// The terminal's symbols, after a look for a terminal that started meanwhile.
    pub fn holds(&self, symbol: &str) -> bool {
        self.connection();
        self.symbols.contains(symbol)
    }

    /// The symbols this link has seen.
    pub fn symbols(&self) -> Symbols {
        self.symbols.clone()
    }
}

/// History and live ticks of the terminal's symbols.
pub struct Mt5Feed {
    mt5: Arc<Mt5Link>,
}

impl Mt5Feed {
    /// A feed of the terminal behind `mt5`.
    pub fn new(mt5: Arc<Mt5Link>) -> Self {
        Self { mt5 }
    }

    /// The terminal, or the reason there is none.
    fn connection(&self) -> Result<Connection, FeedError> {
        self.mt5.connection().ok_or_else(|| {
            FeedError::Network("MetaTrader 5 is not running on this machine".into())
        })
    }

    /// The name the terminal knows `symbol` by: the id as it is when the catalogue holds it,
    /// its ticker otherwise. A Pine script asks for `MT5:SPX500`, and the terminal knows `SPX500`.
    fn terminal_symbol(&self, symbol: &str) -> String {
        // The catalogue is read without reaching for a terminal, since `resolve` runs in a frame.
        if self.mt5.symbols().contains(symbol) {
            symbol.to_owned()
        } else {
            ticker(symbol).to_owned()
        }
    }

    /// One page of history, oldest first: `count` bars before `before` (UTC seconds), or the
    /// latest `count` bars when there is no `before`.
    ///
    /// The pipe dates a request in seconds and answers with the bars ending there, so asking at
    /// `before` returns the held bar too: it is dropped below. Passing the request in milliseconds
    /// reads as a future date and the terminal answers with its latest bars, which the chart then
    /// discards as not older than the ones it holds.
    fn page(
        client: &Mt5Client,
        connection: &Connection,
        symbol: &str,
        code: i32,
        count: i32,
        before: Option<i64>,
    ) -> Result<Vec<Bar>, FeedError> {
        let rows = match before {
            Some(before) => {
                let start = before + connection.offset();
                let rows = client
                    .copy_rates_from(symbol, code, start, count + 1)
                    .map_err(|error| FeedError::Network(error.to_string()))?;
                rows.into_iter()
                    .filter(|rate| connection.utc_ms(rate.time * 1000) < before * 1000)
                    .collect()
            }
            None => client
                .copy_rates_from_pos(symbol, code, 0, count)
                .map_err(|error| FeedError::Network(error.to_string()))?,
        };
        Ok(Self::bars(&rows, connection))
    }

    fn bars(rows: &[mt5_rs::Rate], connection: &Connection) -> Vec<Bar> {
        rows.iter()
            .filter_map(|rate| {
                let time = Utc
                    .timestamp_millis_opt(connection.utc_ms(rate.time * 1000))
                    .single()?;
                Some(Bar::new(
                    time,
                    rate.open,
                    rate.high,
                    rate.low,
                    rate.close,
                    rate.tick_volume as f64,
                ))
            })
            .collect()
    }
}

impl Datafeed for Mt5Feed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(
            FeedCapabilities::new().with_timeframes(super::deriv_feed::TIMEFRAMES.iter().copied())
        ));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let name = self.terminal_symbol(symbol);
        let instrument = self.mt5.symbols().get(&name).unwrap_or_else(|| {
            Instrument::new(&name)
                .with_exchange("MT5")
                .with_source(DATA_PROVIDERS[2])
                .with_symbol_type(SymbolType::Forex)
        });
        reply.send(Ok(instrument));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let connection = match self.connection() {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("MT5 history error: {error}");
                let _ = reply.send(Err(error));
                return;
            }
        };
        let symbol = self.terminal_symbol(&request.symbol);
        let code = timeframe_code(request.timeframe);
        let count = request.count.clamp(1, HISTORY_COUNT as usize) as i32;
        let before = request.before.map(|before| before.timestamp());
        let spawn = std::thread::Builder::new()
            .name(format!("mt5-history-{symbol}"))
            .spawn(move || {
                let bars = connection.client().and_then(|client| {
                    Self::page(&client, &connection, &symbol, code, count, before)
                });
                match bars {
                    Ok(bars) => {
                        eprintln!("MT5 history returned {} candles", bars.len());
                        let end_of_history = bars.len() < count as usize;
                        let _ = reply.send(Ok(HistoryPage::new(bars, end_of_history)));
                    }
                    Err(error) => {
                        eprintln!("MT5 history error: {error}");
                        let _ = reply.send(Err(error));
                    }
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start MT5 history worker: {error}");
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let mt5 = Arc::clone(&self.mt5);
        let symbol = self.terminal_symbol(&subscription.symbol);
        let sink = subscription.sink;
        let spawn = std::thread::Builder::new()
            .name(format!("mt5-stream-{symbol}"))
            .spawn(move || {
                // The cursor is server time, like the ticks it filters. Its first value comes from
                // the terminal itself, so a cached connection with no offset measured yet cannot
                // put the request window out of reach.
                let mut since: Option<i64> = None;
                while sink.is_active() {
                    // A terminal started after the chart subscribed is picked up here.
                    let Some(connection) = mt5.connection() else {
                        sink.set_status(FeedStatus::Disconnected);
                        std::thread::sleep(RECONNECT);
                        continue;
                    };
                    sink.set_status(FeedStatus::Connecting);
                    let Ok(client) = connection.client() else {
                        sink.set_status(FeedStatus::Disconnected);
                        std::thread::sleep(RECONNECT);
                        continue;
                    };
                    eprintln!("MT5 live tick stream subscribed: {symbol}");
                    sink.set_status(FeedStatus::Live);
                    let mut failures = 0;
                    while sink.is_active() && failures < 3 {
                        if since.is_none() {
                            let latest = client
                                .symbol_info_tick(&symbol)
                                .ok()
                                .flatten()
                                .map(|tick| tick_ms(&tick));
                            connection.observe(latest.unwrap_or(0));
                            since = Some(tick_anchor(
                                latest,
                                Utc::now().timestamp_millis(),
                                connection.offset(),
                            ));
                        }
                        let cursor = since.unwrap_or_default();
                        match client.copy_ticks_from(&symbol, cursor, TICK_BATCH, TICKS_ALL) {
                            Ok(ticks) => {
                                failures = 0;
                                for tick in ticks {
                                    let price = if tick.last > 0.0 {
                                        tick.last
                                    } else {
                                        (tick.bid + tick.ask) / 2.0
                                    };
                                    let server_ms = tick_ms(&tick);
                                    if !price.is_finite() || price <= 0.0 || server_ms <= cursor {
                                        continue;
                                    }
                                    since = Some(server_ms);
                                    connection.observe(server_ms);
                                    let utc_ms = connection.utc_ms(server_ms);
                                    let Some(time) = Utc.timestamp_millis_opt(utc_ms).single()
                                    else {
                                        continue;
                                    };
                                    let size = if tick.volume_real > 0.0 {
                                        tick.volume_real
                                    } else {
                                        tick.volume as f64
                                    };
                                    sink.push_tick(Tick::new(time, price, size, None));
                                }
                            }
                            Err(error) => {
                                failures += 1;
                                eprintln!("MT5 live tick error: {error}");
                            }
                        }
                        std::thread::sleep(TICK_POLL);
                    }
                    sink.set_status(FeedStatus::Disconnected);
                    eprintln!("MT5 live tick stream ended: {symbol}");
                }
            });
        if let Err(error) = spawn {
            eprintln!("Could not start MT5 stream worker: {error}");
        }
    }
}

/// Watchlist quotes of the terminal's symbols. The change is measured from the previous session's
/// close, which is what the terminal's own watchlist shows.
pub struct Mt5Quotes {
    mt5: Arc<Mt5Link>,
}

impl Mt5Quotes {
    pub fn new(mt5: Arc<Mt5Link>) -> Self {
        Self { mt5 }
    }
}

impl Quotes for Mt5Quotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        let mt5 = Arc::clone(&self.mt5);
        let symbols = symbols.to_vec();
        std::thread::spawn(move || {
            let mut closes: HashMap<String, (f64, Instant)> = HashMap::new();
            while events.is_active() {
                // A terminal started after this subscription is picked up on the next look.
                let Some(connection) = mt5.connection() else {
                    std::thread::sleep(RECONNECT);
                    continue;
                };
                let Ok(client) = connection.client() else {
                    std::thread::sleep(RECONNECT);
                    continue;
                };
                eprintln!("MT5 quotes subscribed: {} symbols", symbols.len());
                let mut failures = 0;
                while events.is_active() && failures < 3 {
                    for symbol in &symbols {
                        let tick = match client.symbol_info_tick(symbol) {
                            Ok(Some(tick)) => tick,
                            Ok(None) => continue,
                            Err(error) => {
                                failures += 1;
                                eprintln!("MT5 quote error: {error}");
                                break;
                            }
                        };
                        let price = if tick.last > 0.0 {
                            tick.last
                        } else {
                            (tick.bid + tick.ask) / 2.0
                        };
                        if !price.is_finite() || price <= 0.0 {
                            continue;
                        }
                        let reference = match closes.get(symbol) {
                            Some((close, at)) if at.elapsed() < CLOSE_TTL => *close,
                            _ => {
                                let close = client
                                    .copy_rates_from_pos(symbol, TIMEFRAME_D1, 0, 2)
                                    .ok()
                                    .and_then(|rows| match rows.len() {
                                        0 => None,
                                        1 => Some(rows[0].open),
                                        _ => Some(rows[rows.len() - 2].close),
                                    })
                                    .unwrap_or(price);
                                closes.insert(symbol.clone(), (close, Instant::now()));
                                close
                            }
                        };
                        let server_ms = tick_ms(&tick);
                        connection.observe(server_ms);
                        let time = connection.utc_ms(server_ms);
                        let time = Utc.timestamp_millis_opt(time).single().unwrap_or_default();
                        events.push((symbol.clone(), Quote::new(price, reference, time)));
                    }
                    std::thread::sleep(QUOTE_POLL);
                }
            }
            eprintln!("MT5 quotes stream ended");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Connection, Mt5Feed, Mt5Link, UNMEASURED, observed_offset, read_offset, rounded_offset,
        tick_anchor, ticker, timeframe_code, write_offset,
    };
    use super::super::catalog::Symbols;
    use egui_charts::model::Timeframe;
    use std::num::NonZeroU64;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn custom(seconds: u64) -> Timeframe {
        Timeframe::Custom(NonZeroU64::new(seconds).unwrap())
    }

    /// A study asks for the chart's ids, which carry the venue; the terminal knows the ticker.
    #[test]
    fn a_pine_symbol_id_resolves_to_the_terminal_ticker() {
        assert_eq!(ticker("MT5:SPX500"), "SPX500");
        assert_eq!(ticker("CME_MINI:ES1!"), "ES1!");
        assert_eq!(ticker("NDX100"), "NDX100");
    }

    /// The 3m preset has to be requested as 3m candles: one-minute candles leave the chart's
    /// three-minute slots empty for two of every three minutes, which draws ragged bars.
    #[test]
    fn native_intervals_are_requested_as_they_are() {
        assert_eq!(timeframe_code(custom(180)), 3);
        assert_eq!(timeframe_code(custom(120)), 2);
        assert_eq!(timeframe_code(custom(600)), 10);
        assert_eq!(timeframe_code(custom(7200)), 16386);
        assert_eq!(timeframe_code(Timeframe::Min1), 1);
        assert_eq!(timeframe_code(Timeframe::Min5), 5);
        assert_eq!(timeframe_code(Timeframe::Hour1), 16385);
        assert_eq!(timeframe_code(Timeframe::Day1), 16408);
        assert_eq!(timeframe_code(Timeframe::Week1), 32769);
        assert_eq!(timeframe_code(Timeframe::Month1), 49153);
    }

    /// The stream's cursor is server time, so its first value must come from the terminal's own
    /// clock. Taken from UTC while the measured offset was still 0, it asked for a window two hours
    /// behind the broker, got ticks it then filtered out, and the chart froze.
    #[test]
    fn the_tick_cursor_starts_from_the_terminal_clock() {
        let now = 1_700_000_000_000;
        // A broker two hours ahead of UTC whose newest tick arrived two seconds ago.
        let latest = Some(now + 7_200_000 - 2_000);
        assert_eq!(tick_anchor(latest, now, 0), now + 7_138_000);
        assert_eq!(tick_anchor(latest, now, 7_200), now + 7_138_000);
        // A symbol with no tick of its own falls back to the UTC clock and the measured offset.
        assert_eq!(tick_anchor(None, now, 7_200), now + 7_140_000);
        assert_eq!(tick_anchor(Some(0), now, 0), now - 60_000);
    }

    #[test]
    fn a_clock_offset_rounds_to_the_quarter_hours_brokers_use() {
        assert_eq!(rounded_offset(7_198), 7_200);
        assert_eq!(rounded_offset(-2), 0);
        assert_eq!(rounded_offset(12_600), 12_600);
        assert_eq!(rounded_offset(-18_002), -18_000);
    }

    /// Live: the sessions script draws again after each timeframe switch, over the terminal's
    /// own history and ticks. Run with
    /// `cargo test --bin TradeVision -- a_live_timeframe_switch --ignored`.
    #[test]
    #[ignore]
    fn a_live_timeframe_switch_draws_again() {
        use egui_charts::widget::SeriesId;
        use egui_charts_pine::PineStudy;
        use egui_charts_terminal::Terminal;

        let Some(connection) = Connection::open() else {
            println!("no MT5 terminal");
            return;
        };
        let symbols = Symbols::default();
        symbols.insert(connection.instruments());
        let link = Arc::new(Mt5Link::new(symbols, Some(connection)));
        let mut terminal = Terminal::new(Arc::new(Mt5Feed::new(Arc::clone(&link))))
            .with_symbol("EURUSD")
            .with_timeframe(Timeframe::Min15);
        let Ok(source) = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../temp/pine/Trading Toolkit X Sessions.pine"
        )) else {
            return;
        };
        let ctx = egui::Context::default();
        let mut study = PineStudy::new(&source).unwrap();
        study.set_context(Some(ctx.clone()));
        let id = terminal.chart_mut().add_indicator(Box::new(study));
        let mut time = 0.0;
        let mut frame = |terminal: &mut Terminal| {
            time += 0.02;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1600.0, 900.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let _ = terminal.show(ui);
            });
            output.drop_without_applying_deltas();
        };
        // The script draws on the last bar of the run, so its values cover exactly the bars it
        // ran on; a picture of the previous interval covers other bars and does not count.
        let drawn = |chart: &egui_charts::Chart, id| {
            let bars = chart.bars(SeriesId::MAIN).len();
            chart
                .indicators()
                .find(|(study, _)| *study == id)
                .is_some_and(|(_, study)| {
                    bars >= 600 && study.values().len() == bars && !study.drawings().is_empty()
                })
        };
        for timeframe in [
            Timeframe::Min1,
            Timeframe::Min15,
            Timeframe::Hour1,
            Timeframe::Day1,
            Timeframe::Week1,
            Timeframe::Month1,
            Timeframe::Min15,
            Timeframe::Hour1,
        ] {
            terminal.chart_mut().set_timeframe(timeframe);
            let started = Instant::now();
            let mut drew = false;
            while started.elapsed() < Duration::from_secs(30) {
                frame(&mut terminal);
                let bars = terminal.chart().bars(SeriesId::MAIN).len();
                drew = drawn(terminal.chart(), id);
                // A monthly chart hides every level of the script, so only the bars are due.
                if bars >= 600 && (drew || timeframe == Timeframe::Month1) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            println!(
                "{timeframe:?}: drew={drew} after {:?}, {} bars",
                started.elapsed(),
                terminal.chart().bars(SeriesId::MAIN).len()
            );
            assert!(drew || timeframe == Timeframe::Month1, "{timeframe:?} never drew");
        }
        // A user clicking through the interval list switches again before the previous page
        // lands. The last switch must still draw once its own bars are in.
        for timeframe in [
            Timeframe::Min1,
            Timeframe::Min5,
            Timeframe::Min15,
            Timeframe::Hour1,
            Timeframe::Day1,
            Timeframe::Min5,
            Timeframe::Min15,
        ] {
            terminal.chart_mut().set_timeframe(timeframe);
            frame(&mut terminal);
            frame(&mut terminal);
        }
        let started = Instant::now();
        let mut drew = false;
        while started.elapsed() < Duration::from_secs(30) {
            frame(&mut terminal);
            drew = drawn(terminal.chart(), id);
            if drew {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        println!(
            "rapid switches: drew={drew} after {:?}, {} bars",
            started.elapsed(),
            terminal.chart().bars(SeriesId::MAIN).len()
        );
        assert!(drew, "the last of the rapid switches never drew");
    }

    /// Live: a scroll-back page ends right before the held bar and holds a full, gap-free run.
    /// Run with `cargo test --bin TradeVision -- a_history_page_ends_at_the_held_bar --ignored`.
    #[test]
    #[ignore]
    fn a_history_page_ends_at_the_held_bar() {
        let Some(connection) = Connection::open() else {
            println!("no MT5 terminal");
            return;
        };
        let client = connection.client().unwrap();
        let latest = client.copy_rates_from_pos("EURUSD", 1, 0, 5).unwrap();
        let held = latest.last().unwrap().time - 999 * 60;
        let bars = Mt5Feed::page(&client, &connection, "EURUSD", 1, 1000, Some(held)).unwrap();
        assert_eq!(bars.len(), 1000, "a full page of bars before the held one");
        assert!(bars.last().unwrap().time.timestamp() < held);
        assert!(
            bars.windows(2)
                .all(|pair| (pair[1].time - pair[0].time).num_seconds() == 60),
            "the page is contiguous"
        );
    }

    /// A live tick re-measures the clock; a stamp days old must not, or a connection opened before
    /// the terminal synced would move the offset to whatever its stale history implies.
    #[test]
    fn only_a_live_tick_corrects_the_clock() {
        let now = 1_700_000_000_000;
        assert_eq!(observed_offset(now + 7_198_000, now), Some(7_200));
        assert_eq!(observed_offset(now - 1_000, now), Some(0));
        assert_eq!(observed_offset(now - 86_400_000, now), None);
        assert_eq!(observed_offset(0, now), None);
    }

    /// A pinned offset dates a closed market's bars, and a live measurement still wins over it.
    #[test]
    fn a_pinned_offset_stands_until_a_live_quote_measures_the_clock() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicI64, Ordering};

        let pinned = Arc::new(AtomicI64::new(UNMEASURED));
        let connection = Connection {
            pipe: "test".into(),
            offset: Arc::new(AtomicI64::new(UNMEASURED)),
            pinned: Arc::clone(&pinned),
            remembered: 3_600,
        };
        assert_eq!(connection.offset(), 3_600);
        pinned.store(7_200, Ordering::Relaxed);
        assert_eq!(connection.offset(), 7_200);
        assert_eq!(connection.utc_ms(7_200_000 + 1_000), 1_000);
        connection.offset.store(10_800, Ordering::Relaxed);
        assert_eq!(connection.offset(), 10_800);
        pinned.store(UNMEASURED, Ordering::Relaxed);
        assert_eq!(connection.offset(), 10_800);
    }

    /// The remembered offset survives a restart, and an absurd file reads as none.
    #[test]
    fn a_remembered_offset_survives_and_an_absurd_one_is_ignored() {
        let path = std::env::temp_dir().join(format!("mt5-clock-{}", std::process::id()));
        write_offset(&path, 7_200);
        assert_eq!(read_offset(&path), Some(7_200));
        std::fs::write(&path, "999999").unwrap();
        assert_eq!(read_offset(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}
