//! One feed and one quote stream over every venue: the Binance catalogue goes to Binance, the MT5
//! catalogue to the local terminal, a prefixed symbol to the venue its prefix names and every
//! other symbol to Deriv.

use std::sync::Arc;

use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, HistoryPage, HistoryRequest, Reply, Subscription,
};
use egui_charts::model::{Instrument, Quote};
use egui_charts::services::{DataProviders, Events, Quotes};

use super::alpaca_feed::{AlpacaFeed, AlpacaQuotes, is_alpaca};
use super::binance_feed::{BinanceFeed, BinanceQuotes, is_futures};
use super::bybit_feed::{BybitFeed, BybitQuotes, is_bybit};
use super::capital_feed::{CapitalApi, CapitalFeed, CapitalQuotes, is_capital};
use super::catalog::{Catalog, Symbols};
use super::deriv_feed::{DerivFeed, TIMEFRAMES};
use super::deriv_services::DerivQuotes;
use super::fxcm_feed::{FxcmFeed, is_fxcm};
use super::mt5_feed::{Mt5Feed, Mt5Link, Mt5Quotes};
use super::oanda_feed::{OandaFeed, OandaQuotes, is_oanda};
use super::okx_feed::{OkxFeed, OkxQuotes, is_okx};
use super::providers::Providers;

/// Whether `symbol` trades on Binance: in its catalogue, or a futures pair before the catalogue
/// finishes loading.
fn on_binance(symbols: &Symbols, symbol: &str) -> bool {
    is_futures(symbol) || symbols.contains(symbol)
}

/// Where a symbol's data comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Venue {
    Binance,
    Capital,
    Mt5,
    Deriv,
    Oanda,
    Bybit,
    Okx,
    Alpaca,
    Fxcm,
}

impl Venue {
    /// The venue as the settings name it.
    fn label(self) -> &'static str {
        match self {
            Self::Binance => "Binance",
            Self::Capital => "Capital.com",
            Self::Mt5 => "MT5 Bridge",
            Self::Deriv => "Deriv",
            Self::Oanda => "OANDA",
            Self::Bybit => "Bybit",
            Self::Okx => "OKX",
            Self::Alpaca => "Alpaca",
            Self::Fxcm => "FXCM",
        }
    }
}

/// Whether the settings leave `venue` on.
fn venue_enabled(venue: Venue, providers: &DataProviders) -> bool {
    match venue {
        Venue::Binance => providers.binance,
        Venue::Capital => providers.capital,
        Venue::Mt5 => providers.mt5,
        Venue::Deriv => providers.deriv,
        Venue::Oanda => providers.oanda,
        Venue::Bybit => providers.bybit,
        Venue::Okx => providers.okx,
        Venue::Alpaca => providers.alpaca,
        Venue::Fxcm => providers.fxcm,
    }
}

/// The venue that serves a symbol. Binance wins because its catalogue is the one a saved symbol
/// usually comes from; a symbol the loaded catalogues do not know goes to MT5, which answers
/// that the terminal is off instead of Deriv's `InvalidSymbol`.
fn venue_for(on_binance: bool, on_deriv: bool, deriv_known: bool, on_mt5: bool) -> Venue {
    if on_binance {
        Venue::Binance
    } else if on_deriv {
        // A name both venues list stays with Deriv, as it always did.
        Venue::Deriv
    } else if on_mt5 || deriv_known {
        Venue::Mt5
    } else {
        Venue::Deriv
    }
}

/// The venue of `symbol`, asking the terminal only when its catalogue cannot answer.
fn venue(symbol: &str, binance: &Symbols, deriv: &Symbols, mt5: &Mt5Link) -> Venue {
    // The prefix is the whole answer, so a prefixed symbol is routed even before its catalogue
    // loads and cannot be taken for another venue's instrument of the same name.
    if is_capital(symbol) {
        return Venue::Capital;
    }
    if is_oanda(symbol) {
        return Venue::Oanda;
    }
    if is_bybit(symbol) {
        return Venue::Bybit;
    }
    if is_okx(symbol) {
        return Venue::Okx;
    }
    if is_alpaca(symbol) {
        return Venue::Alpaca;
    }
    if is_fxcm(symbol) {
        return Venue::Fxcm;
    }
    let on_binance = on_binance(binance, symbol);
    let deriv_known = !deriv.is_empty();
    let on_deriv = deriv.contains(symbol);
    let on_mt5 = !on_binance && !on_deriv && mt5.holds(symbol);
    venue_for(on_binance, on_deriv, deriv_known, on_mt5)
}

pub struct CombinedFeed {
    deriv: DerivFeed,
    binance: BinanceFeed,
    capital: CapitalFeed,
    oanda: OandaFeed,
    bybit: BybitFeed,
    okx: OkxFeed,
    alpaca: AlpacaFeed,
    fxcm: FxcmFeed,
    mt5: Mt5Feed,
    /// The Binance catalogue, filled when the symbol search loads it.
    binance_symbols: Symbols,
    /// The Deriv catalogue, filled when the symbol search loads it.
    deriv_symbols: Symbols,
    mt5_link: Arc<Mt5Link>,
    providers: Providers,
}

impl CombinedFeed {
    /// A feed whose Deriv requests default to `deriv_symbol`.
    pub fn new(deriv_symbol: impl Into<String>, catalog: &Catalog, providers: Providers) -> Self {
        let binance_symbols = catalog.binance();
        let deriv_symbols = catalog.deriv();
        let capital_api = catalog.capital_api();
        let mt5 = catalog.mt5();
        Self {
            deriv: DerivFeed::new(deriv_symbol, deriv_symbols.clone()),
            binance: BinanceFeed::new(binance_symbols.clone()),
            capital: CapitalFeed::new(catalog.capital(), Arc::clone(&capital_api)),
            oanda: OandaFeed::new(catalog.oanda(), catalog.oanda_api()),
            bybit: BybitFeed::new(catalog.bybit()),
            okx: OkxFeed::new(catalog.okx()),
            alpaca: AlpacaFeed::new(catalog.alpaca(), catalog.alpaca_api()),
            fxcm: FxcmFeed::new(catalog.fxcm(), catalog.fxcm_api()),
            mt5: Mt5Feed::new(Arc::clone(&mt5)),
            binance_symbols,
            deriv_symbols,
            mt5_link: mt5,
            providers,
        }
    }

    /// The venue of `symbol`, refused while its provider is turned off.
    fn venue(&self, symbol: &str) -> Result<Venue, FeedError> {
        // A turned-off provider keeps its symbols: a Binance symbol stays Binance, so the chart
        // says the provider is off rather than asking another venue for it.
        let venue = venue(
            symbol,
            &self.binance_symbols,
            &self.deriv_symbols,
            &self.mt5_link,
        );
        if venue_enabled(venue, &self.providers.get()) {
            Ok(venue)
        } else {
            Err(FeedError::Other(format!(
                "The {} data provider is turned off",
                venue.label()
            )))
        }
    }
}

impl Datafeed for CombinedFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()
            .with_timeframes(TIMEFRAMES.iter().copied())
            .with_exchanges([
                "Deriv".to_owned(),
                "Binance".to_owned(),
                "Binance Futures".to_owned(),
                "Capital.com".to_owned(),
                "OANDA".to_owned(),
                "Bybit".to_owned(),
                "Bybit Futures".to_owned(),
                "OKX".to_owned(),
                "OKX Swap".to_owned(),
                "Alpaca".to_owned(),
                "FXCM".to_owned(),
                "MT5".to_owned(),
            ])
            .with_symbol_types([
                egui_charts::model::SymbolType::Index,
                egui_charts::model::SymbolType::Forex,
                egui_charts::model::SymbolType::Crypto,
                egui_charts::model::SymbolType::Commodity,
                egui_charts::model::SymbolType::Stock,
                egui_charts::model::SymbolType::Fund,
            ])));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        match self.venue(symbol) {
            Ok(Venue::Binance) => self.binance.resolve(symbol, reply),
            Ok(Venue::Capital) => self.capital.resolve(symbol, reply),
            Ok(Venue::Oanda) => self.oanda.resolve(symbol, reply),
            Ok(Venue::Bybit) => self.bybit.resolve(symbol, reply),
            Ok(Venue::Okx) => self.okx.resolve(symbol, reply),
            Ok(Venue::Alpaca) => self.alpaca.resolve(symbol, reply),
            Ok(Venue::Fxcm) => self.fxcm.resolve(symbol, reply),
            Ok(Venue::Mt5) => self.mt5.resolve(symbol, reply),
            Ok(Venue::Deriv) => self.deriv.resolve(symbol, reply),
            Err(error) => {
                reply.send(Err(error));
            }
        }
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let venue = match self.venue(&request.symbol) {
            Ok(venue) => venue,
            Err(error) => {
                reply.send(Err(error));
                return;
            }
        };
        eprintln!("History for {} via {venue:?}", request.symbol);
        match venue {
            Venue::Binance => self.binance.history(request, reply),
            Venue::Capital => self.capital.history(request, reply),
            Venue::Oanda => self.oanda.history(request, reply),
            Venue::Bybit => self.bybit.history(request, reply),
            Venue::Okx => self.okx.history(request, reply),
            Venue::Alpaca => self.alpaca.history(request, reply),
            Venue::Fxcm => self.fxcm.history(request, reply),
            Venue::Mt5 => self.mt5.history(request, reply),
            Venue::Deriv => self.deriv.history(request, reply),
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        match self.venue(&subscription.symbol) {
            Ok(Venue::Binance) => self.binance.subscribe(subscription),
            Ok(Venue::Capital) => self.capital.subscribe(subscription),
            Ok(Venue::Oanda) => self.oanda.subscribe(subscription),
            Ok(Venue::Bybit) => self.bybit.subscribe(subscription),
            Ok(Venue::Okx) => self.okx.subscribe(subscription),
            Ok(Venue::Alpaca) => self.alpaca.subscribe(subscription),
            // FXCM publishes no live stream from its public files.
            Ok(Venue::Fxcm) => {}
            Ok(Venue::Mt5) => self.mt5.subscribe(subscription),
            Ok(Venue::Deriv) => self.deriv.subscribe(subscription),
            Err(error) => eprintln!("No live data for {}: {error}", subscription.symbol),
        }
    }
}

/// Watchlist quotes of every venue.
pub struct CombinedQuotes {
    deriv: DerivQuotes,
    binance: BinanceQuotes,
    capital: CapitalQuotes,
    oanda: OandaQuotes,
    bybit: BybitQuotes,
    okx: OkxQuotes,
    alpaca: AlpacaQuotes,
    mt5: Mt5Quotes,
    binance_symbols: Symbols,
    deriv_symbols: Symbols,
    mt5_link: Arc<Mt5Link>,
    providers: Providers,
}

impl CombinedQuotes {
    pub fn new(catalog: &Catalog, providers: Providers) -> Self {
        let capital_api: Arc<CapitalApi> = catalog.capital_api();
        Self {
            deriv: DerivQuotes,
            binance: BinanceQuotes,
            capital: CapitalQuotes::new(capital_api),
            oanda: OandaQuotes::new(catalog.oanda_api()),
            bybit: BybitQuotes,
            okx: OkxQuotes,
            alpaca: AlpacaQuotes::new(catalog.alpaca_api()),
            mt5: Mt5Quotes::new(catalog.mt5()),
            binance_symbols: catalog.binance(),
            deriv_symbols: catalog.deriv(),
            mt5_link: catalog.mt5(),
            providers,
        }
    }

    /// The venue of `symbol`, or `None` while its provider is turned off.
    fn venue(&self, symbol: &str) -> Option<Venue> {
        let venue = venue(
            symbol,
            &self.binance_symbols,
            &self.deriv_symbols,
            &self.mt5_link,
        );
        venue_enabled(venue, &self.providers.get()).then_some(venue)
    }
}

impl Quotes for CombinedQuotes {
    fn subscribe(&self, symbols: &[String], events: Events<(String, Quote)>) {
        let mut mt5 = Vec::new();
        let mut capital = Vec::new();
        let mut oanda = Vec::new();
        let mut bybit = Vec::new();
        let mut okx = Vec::new();
        let mut alpaca = Vec::new();
        for symbol in symbols {
            let Some(venue) = self.venue(symbol) else {
                continue;
            };
            match venue {
                Venue::Binance => self
                    .binance
                    .subscribe(std::slice::from_ref(symbol), events.clone()),
                Venue::Capital => capital.push(symbol.clone()),
                Venue::Oanda => oanda.push(symbol.clone()),
                Venue::Bybit => bybit.push(symbol.clone()),
                Venue::Okx => okx.push(symbol.clone()),
                Venue::Alpaca => alpaca.push(symbol.clone()),
                Venue::Mt5 => mt5.push(symbol.clone()),
                Venue::Deriv => self
                    .deriv
                    .subscribe(std::slice::from_ref(symbol), events.clone()),
                // FXCM publishes no live stream from its public files.
                Venue::Fxcm => {}
            }
        }
        // One stream serves every quote of a venue that batches them.
        if !capital.is_empty() {
            self.capital.subscribe(&capital, events.clone());
        }
        if !oanda.is_empty() {
            self.oanda.subscribe(&oanda, events.clone());
        }
        if !bybit.is_empty() {
            self.bybit.subscribe(&bybit, events.clone());
        }
        if !okx.is_empty() {
            self.okx.subscribe(&okx, events.clone());
        }
        if !alpaca.is_empty() {
            self.alpaca.subscribe(&alpaca, events.clone());
        }
        // One terminal connection serves every MT5 quote, so they go together.
        if !mt5.is_empty() {
            self.mt5.subscribe(&mt5, events);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Venue, venue_enabled, venue_for};
    use egui_charts::services::DataProviders;

    /// A saved MT5 symbol must keep going to the terminal when it is off, so the chart says why
    /// instead of asking Deriv for a symbol it does not list.
    #[test]
    fn an_unknown_symbol_goes_to_the_terminal() {
        assert_eq!(venue_for(true, false, true, false), Venue::Binance);
        assert_eq!(venue_for(false, true, true, false), Venue::Deriv);
        assert_eq!(venue_for(false, true, true, true), Venue::Deriv);
        assert_eq!(venue_for(false, false, true, false), Venue::Mt5);
        assert_eq!(venue_for(false, false, true, true), Venue::Mt5);
        // Before the Deriv catalogue loads, a missing symbol says nothing about its venue.
        assert_eq!(venue_for(false, false, false, false), Venue::Deriv);
        assert_eq!(venue_for(false, false, false, true), Venue::Mt5);
    }

    /// A provider the settings leave off serves no data, while the ones left on do.
    #[test]
    fn a_turned_off_provider_serves_nothing() {
        let mut providers = DataProviders::default();
        assert!(venue_enabled(Venue::Binance, &providers));
        assert!(
            !venue_enabled(Venue::Capital, &providers),
            "Capital.com starts off"
        );
        for venue in [
            Venue::Oanda,
            Venue::Bybit,
            Venue::Okx,
            Venue::Alpaca,
            Venue::Fxcm,
        ] {
            assert!(!venue_enabled(venue, &providers), "{venue:?} starts off");
        }
        providers.capital = true;
        assert!(venue_enabled(Venue::Capital, &providers));
        providers.binance = false;
        assert!(!venue_enabled(Venue::Binance, &providers));
        assert!(venue_enabled(Venue::Capital, &providers));
        providers.capital = false;
        assert!(!venue_enabled(Venue::Capital, &providers));
        assert!(venue_enabled(Venue::Deriv, &providers));
        providers.deriv = false;
        providers.mt5 = false;
        assert!(!venue_enabled(Venue::Deriv, &providers));
        assert!(!venue_enabled(Venue::Mt5, &providers));
        providers.oanda = true;
        providers.bybit = true;
        providers.okx = true;
        providers.alpaca = true;
        providers.fxcm = true;
        for venue in [
            Venue::Oanda,
            Venue::Bybit,
            Venue::Okx,
            Venue::Alpaca,
            Venue::Fxcm,
        ] {
            assert!(venue_enabled(venue, &providers), "{venue:?}");
        }
    }
}
