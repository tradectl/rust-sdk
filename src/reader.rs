//! Read-only abstractions over a running bot's historical and live state.
//!
//! `TradeReader` and `PositionReader` decouple any read-only consumer (the
//! `tradectl-bot-api` HTTP crate, MCP tools, future exporters) from the
//! concrete data sources behind them: `TradeDBReader` over rusqlite, which
//! lives in `tradectl-trade-db`, and `BotState` over `RwLock`, which lives in
//! this crate (`bot_state.rs` — it implements `PositionReader` directly). A
//! consumer depending on these traits never touches `rusqlite` or any
//! exchange adapter.
//!
//! ## Type-movement note (v0.1.14)
//!
//! The concrete trade types (`TradeRow`, `TradeFilter`, `TradePage`,
//! `CloseReason`) currently live in `tradectl-trade-db`, right next
//! to the rusqlite reader that produces them. Hoisting them into the core
//! SDK would drag a SQLite-shaped API into a crate that has no business
//! knowing about SQLite, and would churn every existing consumer of those
//! types in `tradectl-trade-db`. That is the higher-risk option.
//!
//! So instead this module defines **wire-shape mirror structs** with fields
//! identical to the `tradectl-trade-db` originals. `tradectl-trade-db` owns the
//! `From` conversions at the boundary (see `trade-db/src/lib.rs`). The mirrors
//! derive `serde` so an HTTP layer can serialize them straight onto the
//! wire as the REST response body without inventing a third parallel type.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Locked enum for UI display of why a trade closed. Mirrors
/// `tradectl_trade_db::CloseReason`. The raw exchange/bot string is
/// preserved separately in [`TradeRow::close_reason_raw`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Tp,
    Sl,
    Manual,
    ForceClose,
    Liquidated,
    Canceled,
    Unknown,
}

impl CloseReason {
    /// Map a raw `close_reason` string onto the locked enum, case-insensitively.
    /// Mirrors `tradectl_trade_db::CloseReason::from_raw` exactly so the
    /// HTTP `reason=` query filter and the SQLite reader agree.
    pub fn from_raw(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "tp" => Self::Tp,
            "sl" => Self::Sl,
            "manual" => Self::Manual,
            "forceclose" | "force_close" | "force-close" => Self::ForceClose,
            "liquidated" | "liquidation" | "adl" => Self::Liquidated,
            "canceled" | "cancelled" => Self::Canceled,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tp => "TP",
            Self::Sl => "SL",
            Self::Manual => "Manual",
            Self::ForceClose => "ForceClose",
            Self::Liquidated => "Liquidated",
            Self::Canceled => "Canceled",
            Self::Unknown => "Unknown",
        }
    }
}

/// One closed-trade row. Field-for-field mirror of
/// `tradectl_trade_db::TradeRow`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeRow {
    pub id: i64,
    pub strategy: String,
    pub symbol: String,
    pub side: String,
    pub entry_price: f64,
    pub exit_price: f64,
    pub quantity: f64,
    pub profit_usd: f64,
    pub profit_pct: f64,
    pub profit_pct_raw: f64,
    pub close_reason_raw: String,
    pub reason: CloseReason,
    pub opened_at: i64,
    pub closed_at: i64,
    pub entry_order_id: String,
    pub exit_order_id: String,
    pub mode: String,
    /// `"auto"` for strategy-driven trades, `"manual"` for human-placed.
    pub source: String,
    /// Lowercased market type: "linear" | "inverse" | "spot". `""` for
    /// legacy rows / bots predating the column (serde-default keeps old
    /// bots' JSON decodable).
    #[serde(default)]
    pub market_type: String,
    /// Lowercased exchange identity: "binance" | "bybit" | … `""` for
    /// legacy rows / older bots.
    #[serde(default)]
    pub exchange: String,
    /// Config-version id (`cfg-…`) active when the trade closed — ties the
    /// trade to the exact config that produced it. `""` for legacy rows /
    /// bots predating config versioning.
    #[serde(default)]
    pub config_version: String,
    /// Part of the position is still open: a fill closed some of it, the
    /// rest is on the venue. `false` on an older bot.
    #[serde(default)]
    pub open: bool,
    /// The exit fills this row sums, oldest first, when there is more than
    /// one. Empty for a one-fill trade and on an older bot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fills: Vec<TradeFill>,
    /// The ML sizer's record of this entry, when its strategy has an `ml`
    /// block. `None` on an older bot or without ML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ml: Option<TradeMl>,
}

/// What the ML sizer decided for one entry fill.
///
/// Every field has a default, so a later bot that drops or adds one never
/// breaks the decode of a whole `/v1/trades` page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeMl {
    /// `"shadow"` (orders were not changed) or `"on"` (the order was sized).
    #[serde(default)]
    pub mode: String,
    /// Model id (first 12 hex digits of the file's SHA-256).
    #[serde(default)]
    pub model: String,
    /// Rank-sum score at the fill (0..number of targets); `None` when unscored.
    #[serde(default)]
    pub score: Option<f64>,
    /// The size booked for this fill; 1 when unscored. On mode: the model's
    /// size for the score at the fill (the order was sized earlier and may
    /// carry more or less, see `model_mult` and `applied`). Shadow: the size
    /// on mode would have sent, after `maxOrderUsd`, the Free cap and the
    /// venue's minimum, so `pnl_with_ml` uses it.
    #[serde(default = "one")]
    pub mult: f64,
    /// The model's own size for this trade (e.g. 0.5, 1 or 1.5), before any
    /// cap or raise hold. On mode: the size the model gave the order when it
    /// was sized (the coin's cell at the send or the last chase; 1 while the
    /// cell was stale, unscored or waiting for the bot's own scores), or the
    /// size for the score at the fill when the model did not size the order
    /// (an adopted entry). Shadow: the size for the score at the fill (1 when
    /// unscored). `None` from a bot before it was recorded: read it with
    /// [`TradeMl::model_size`], which falls back to `mult`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_mult: Option<f64>,
    /// The multiplier the order actually carried: always 1 in shadow mode.
    #[serde(default = "one")]
    pub applied: f64,
    /// Why there is no score (`warmup`, `late`, `no_prints`, …); empty when scored.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

fn one() -> f64 {
    1.0
}

impl TradeMl {
    pub fn is_on(&self) -> bool {
        self.mode == "on"
    }

    /// The model's own size ([`TradeMl::model_mult`]), or `mult` for a record
    /// that has none.
    pub fn model_size(&self) -> f64 {
        self.model_mult.unwrap_or(self.mult)
    }

    /// The trade's P&L with the model's size: in on mode the real P&L (the order carried it), in
    /// shadow mode the real P&L times the booked size (`mult`: what on mode would have sent).
    pub fn pnl_with_ml(&self, pnl: f64) -> f64 {
        if self.is_on() { pnl } else { pnl * self.mult }
    }

    /// The trade's P&L without the model: in on mode the real P&L divided by the multiplier the
    /// order carried, in shadow mode the real P&L.
    pub fn pnl_without_ml(&self, pnl: f64) -> f64 {
        if self.is_on() && self.applied > 0.0 { pnl / self.applied } else { pnl }
    }
}

/// One exit fill of a [`TradeRow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeFill {
    pub id: i64,
    pub exit_price: f64,
    pub quantity: f64,
    pub profit_usd: f64,
    pub close_reason_raw: String,
    pub closed_at: i64,
}

/// Optional filters for [`TradeReader::list_trades`]. Empty-string / `None`
/// means "no filter". Mirror of `tradectl_trade_db::TradeFilter`.
#[derive(Debug, Default, Clone)]
pub struct TradeFilter {
    pub strategy: Option<String>,
    pub symbol: Option<String>,
    pub mode: Option<String>,
    pub side: Option<String>,
    pub reason: Option<CloseReason>,
    /// Bot config name (analytics cell identity).
    pub config_name: Option<String>,
    /// Inclusive lower bound on `closed_at` (epoch millis).
    pub from_ms: Option<i64>,
    /// Exclusive upper bound on `closed_at` (epoch millis).
    pub to_ms: Option<i64>,
}

/// One page of rows from [`TradeReader::list_trades`]. Mirror of
/// `tradectl_trade_db::TradePage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradePage {
    pub rows: Vec<TradeRow>,
    /// When `Some`, pass this back as the `cursor` arg to fetch the next page.
    /// Encoded as `closed_at_ms:id` so ties on `closed_at` break deterministically.
    pub next_cursor: Option<String>,
    /// Total rows matching the filter before pagination (for "showing X of Y").
    pub total: i64,
}

/// Error returned by [`TradeReader`] methods. Deliberately opaque — it
/// carries a human-readable message produced by the concrete backend
/// (e.g. a stringified `rusqlite::Error`) so this crate stays free of any
/// storage-engine dependency.
#[derive(Debug, Clone)]
pub struct TradeReaderError {
    message: String,
}

impl TradeReaderError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TradeReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "trade reader error: {}", self.message)
    }
}

impl std::error::Error for TradeReaderError {}

/// Read-only access to a bot's persisted, closed-trade history.
///
/// Implemented in `tradectl-trade-db` for `TradeDBReader` (rusqlite, WAL-mode
/// read connection). The implementation converts its native row/filter/page
/// types into the wire mirrors defined above at the call boundary.
pub trait TradeReader: Send + Sync {
    /// Paginate closed trades matching `filter`, newest-first. `limit` is
    /// clamped by the implementation. `cursor`, when set, is a previous
    /// call's `TradePage::next_cursor`.
    fn list_trades(
        &self,
        filter: &TradeFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<TradePage, TradeReaderError>;

    /// Fetch a single trade by id. `Ok(None)` if no row matches.
    fn get_trade(&self, id: i64) -> Result<Option<TradeRow>, TradeReaderError>;
}

/// Read-only access to a bot's current open positions.
///
/// Implemented for [`crate::bot_state::BotState`] (see `bot_state.rs`), so a
/// runner can pass its `Arc<BotState>` straight in. Returns the SDK's
/// existing [`crate::bot_state::PositionSnapshot`] so no new position type
/// is invented here; HTTP consumers map it onto their own wire DTO.
pub trait PositionReader: Send + Sync {
    fn positions(&self) -> Vec<crate::bot_state::PositionSnapshot>;
}

/// Lightweight, allocation-cheap status fields for a `/status`-style
/// endpoint. Deliberately decoupled from any wire crate: an HTTP layer
/// maps this onto its own response DTO (e.g.
/// `tradectl_control_proto::StatusResponse`). Identity fields the core
/// state doesn't track (`name`, `version`) are supplied by whoever
/// constructs the reader — typically the runner, which knows both.
#[derive(Debug, Clone, Default)]
pub struct StatusInfo {
    pub name: String,
    pub version: String,
    pub mode: String,
    pub exchange: String,
    /// The bot's market (`"binance-coinm"` / `"binance-usdm"` / …), so a
    /// watchdog can learn which account it guards from the bot. Empty if
    /// unknown (older bot).
    pub market: String,
    pub uptime_secs: u64,
    pub symbol_count: u32,
    pub position_count: u32,
    /// What the host-resource guard is actually armed at, and the disk guard
    /// beside it — the effective levels, not the configured ones.
    ///
    /// **The guard's evidence must not live only in a log file that is itself
    /// failing to write.** That is the whole reason these travel: a bot whose
    /// disk is full is a bot whose log is being dropped, so the one place an
    /// operator can still read what the guard sees is the control port. A bot
    /// configured `stop` and running `halt` — because its machine is too small
    /// to flatten safely, or because it closed out for a full disk within the
    /// cooldown — reads as fully armed without them.
    ///
    /// Empty on an older bot, which is why both are `#[serde(default)]` on the
    /// wire side.
    pub resources: String,
    /// The disk guard's line: its effective level, every watched volume with
    /// its free space and share, and `parked at halt` where a stop could not be
    /// recorded. Newline-separated; one line per volume after the first.
    pub disk: String,
    /// The configured-leverage line (`api.leverage`): what was set, and which
    /// symbols are deferred, refused, have no cap yet, were clamped by the
    /// venue or were moved by another process. Empty when the key is absent.
    pub leverage: String,
}

/// Read-only access to a bot's identity + uptime + counts.
///
/// Not implemented for `BotState` directly, because `name`/`version` are
/// owned by the runner rather than the shared state. `tradectl-core`
/// (`bot_state_api.rs`) provides a thin wrapper that pairs an `Arc<BotState>` with those two
/// strings.
pub trait StatusReader: Send + Sync {
    fn status_info(&self) -> StatusInfo;
}

/// Overall summary for a stats window. `win_rate` is a percentage in
/// `0.0..=100.0`, computed from `wins / (wins + losses)` and guarded
/// against division by zero (yields `0.0` when there are no decided trades).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsSummary {
    pub trade_count: usize,
    pub net_pnl_usd: f64,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    /// Funding the ACCOUNT paid (negative) or received over the window, in
    /// USD: every payment on the key, so also positions of other bots and
    /// manual trades on it. Bots on one key report the same figure; count it
    /// once per account. Not part of `net_pnl_usd`, the trade count or the win
    /// rate. `None` when nothing in USD is on record (paper, a venue the bot
    /// cannot read funding from, coin-only funding, a `side` filter) and on an
    /// older bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub funding_usd: Option<f64>,
    /// `net_pnl_usd + funding_usd`: this bot's trades plus the account's
    /// funding. Matches the exchange when this bot is all that trades the key.
    /// `None` exactly when `funding_usd` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_usd: Option<f64>,
}

/// One day's aggregated P&L within a stats window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyStat {
    /// `YYYY-MM-DD` (UTC) as produced by SQLite `date()`.
    pub date: String,
    pub pnl_usd: f64,
    pub trade_count: usize,
    pub wins: usize,
}

/// Per-symbol aggregated P&L within a stats window (daily rows rolled up to
/// per-symbol totals for the whole window).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoinStat {
    pub symbol: String,
    pub pnl_usd: f64,
    pub trade_count: usize,
    pub wins: usize,
}

/// The account's funding for one UTC day within a stats window. Separate from
/// [`DailyStat`]: a day can carry funding and no trade.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyFunding {
    /// `YYYY-MM-DD` (UTC).
    pub date: String,
    pub usd: f64,
}

/// Server-side, time-windowed trade statistics. The body of `GET /v1/stats`.
/// Computed entirely in SQLite by the concrete backend — no row pulling.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsResponse {
    pub summary: StatsSummary,
    pub daily: Vec<DailyStat>,
    pub by_coin: Vec<CoinStat>,
    /// Funding by UTC day, only days with funding on record. Empty under the
    /// same conditions [`StatsSummary::funding_usd`] is `None`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub daily_funding: Vec<DailyFunding>,
}

impl Default for StatsResponse {
    fn default() -> Self {
        Self {
            summary: StatsSummary {
                trade_count: 0,
                net_pnl_usd: 0.0,
                wins: 0,
                losses: 0,
                win_rate: 0.0,
                funding_usd: None,
                net_usd: None,
            },
            daily: Vec::new(),
            by_coin: Vec::new(),
            daily_funding: Vec::new(),
        }
    }
}

/// Read-only access to server-side aggregated trade statistics over a time
/// window. Implemented in `tradectl-trade-db` over the same `TradeDBReader` that
/// backs [`TradeReader`]; the aggregation runs in SQLite. `mode` filters by
/// `paper`/`live`; `None` aggregates across all modes (matching `/v1/trades`).
/// `side` filters by trade direction (`LONG`/`SHORT`); `None` aggregates both.
pub trait StatsReader: Send + Sync {
    fn stats(
        &self,
        from_ms: i64,
        until_ms: i64,
        mode: Option<&str>,
        side: Option<&str>,
    ) -> Result<StatsResponse, TradeReaderError>;
}

/// The ML sizer's results over the trades a [`TradeFilter`] selects. The body of
/// `GET /v1/ml/summary`. Only trades with an ML record count in the P&L figures.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlSummary {
    /// Trades the filter selects.
    pub trades: usize,
    /// Of them, trades the ML sizer recorded (its strategy had an enabled `ml` block).
    pub recorded: usize,
    /// Of those, trades with a score (the rest were warming up or had no data).
    pub scored: usize,
    /// Recorded trades in shadow mode and in on mode.
    pub shadow: usize,
    pub on: usize,
    /// Real P&L of the recorded trades.
    pub pnl_real: f64,
    /// Their P&L without the model (on mode: real ÷ multiplier).
    pub pnl_without: f64,
    /// Their P&L with the model's sizes (shadow mode: real × the booked size).
    pub pnl_with: f64,
    /// By the model's own size (`TradeMl::model_size`), smallest first: on
    /// mode the size the model gave the order at its sizing, shadow the size
    /// for the score at the fill. A bucket is the trades the model put in one
    /// group, and its P&L is the sum of their own with and without figures
    /// (what a cap, a raise hold or the venue let an order carry included).
    /// Shadow trades with no score are left out (they are in `unscored`).
    pub buckets: Vec<MlBucket>,
    /// By UTC day of the close, oldest first.
    pub daily: Vec<MlDay>,
    /// By strategy (its id: names are not unique).
    pub by_strategy: Vec<MlStrategySum>,
    /// Why trades have no score, with counts (`warmup`, `late`, …).
    pub unscored: Vec<MlReason>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlBucket {
    /// The model's own size ([`TradeMl::model_size`]): on mode at the order's
    /// sizing, shadow at the fill.
    pub mult: f64,
    pub trades: usize,
    pub wins: usize,
    /// P&L without the model, so buckets compare like with like.
    pub pnl_without: f64,
    pub pnl_with: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlDay {
    /// `YYYY-MM-DD` (UTC).
    pub date: String,
    pub trades: usize,
    pub pnl_without: f64,
    pub pnl_with: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlStrategySum {
    /// The strategy's id (the group), and its name for display.
    pub strategy_id: String,
    pub strategy: String,
    pub trades: usize,
    pub pnl_without: f64,
    pub pnl_with: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlReason {
    pub note: String,
    pub trades: usize,
}

/// Read access to the ML sizer's records. Implemented in `tradectl-trade-db`.
pub trait MlReader: Send + Sync {
    fn ml_summary(&self, filter: &TradeFilter) -> Result<MlSummary, TradeReaderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_pnl_with_and_without_the_model() {
        let shadow = TradeMl { mode: "shadow".into(), model: "m".into(), score: Some(1.2), mult: 1.5, model_mult: None, applied: 1.0, note: String::new() };
        assert_eq!(shadow.pnl_with_ml(2.0), 3.0);
        assert_eq!(shadow.pnl_without_ml(2.0), 2.0);
        let on = TradeMl { mode: "on".into(), applied: 0.5, mult: 0.5, ..shadow.clone() };
        assert_eq!(on.pnl_with_ml(2.0), 2.0);
        assert_eq!(on.pnl_without_ml(2.0), 4.0);
        // The model's own size: its field, else `mult` (a bot before it).
        assert_eq!(shadow.model_size(), 1.5);
        assert_eq!(TradeMl { model_mult: Some(1.5), mult: 1.0, ..shadow }.model_size(), 1.5);
        let old: TradeMl = serde_json::from_str(r#"{"mode":"shadow","mult":0.5}"#).unwrap();
        assert_eq!((old.model_mult, old.model_size()), (None, 0.5));
    }

    #[test]
    fn close_reason_from_raw_matches_live_semantics() {
        assert_eq!(CloseReason::from_raw("tp"), CloseReason::Tp);
        assert_eq!(CloseReason::from_raw("SL"), CloseReason::Sl);
        assert_eq!(CloseReason::from_raw("force_close"), CloseReason::ForceClose);
        assert_eq!(CloseReason::from_raw("force-close"), CloseReason::ForceClose);
        assert_eq!(CloseReason::from_raw("liquidation"), CloseReason::Liquidated);
        assert_eq!(CloseReason::from_raw("ADL"), CloseReason::Liquidated);
        assert_eq!(CloseReason::from_raw("cancelled"), CloseReason::Canceled);
        assert_eq!(CloseReason::from_raw("???"), CloseReason::Unknown);
    }

    #[test]
    fn close_reason_serializes_snake_case() {
        let j = serde_json::to_string(&CloseReason::ForceClose).unwrap();
        assert_eq!(j, "\"force_close\"");
        let back: CloseReason = serde_json::from_str("\"tp\"").unwrap();
        assert_eq!(back, CloseReason::Tp);
    }

    #[test]
    fn trade_page_round_trips_json() {
        let page = TradePage {
            rows: vec![TradeRow {
                id: 7,
                strategy: "shot".into(),
                symbol: "BTCUSDT".into(),
                side: "LONG".into(),
                entry_price: 100.0,
                exit_price: 101.0,
                quantity: 1.0,
                profit_usd: 1.0,
                profit_pct: 1.0,
                profit_pct_raw: 0.01,
                close_reason_raw: "tp".into(),
                reason: CloseReason::Tp,
                opened_at: 1,
                closed_at: 2,
                entry_order_id: "e".into(),
                exit_order_id: "x".into(),
                mode: "live".into(),
                source: "auto".into(),
                market_type: "linear".into(),
                exchange: "binance".into(),
                config_version: "cfg-test".into(),
                open: true,
                ml: None,
                fills: vec![TradeFill {
                    id: 6,
                    exit_price: 101.0,
                    quantity: 0.5,
                    profit_usd: 0.5,
                    close_reason_raw: "tp".into(),
                    closed_at: 2,
                }],
            }],
            next_cursor: Some("2:7".into()),
            total: 1,
        };
        let s = serde_json::to_string(&page).unwrap();
        let back: TradePage = serde_json::from_str(&s).unwrap();
        assert_eq!(back.rows.len(), 1);
        assert_eq!(back.rows[0].id, 7);
        assert_eq!(back.next_cursor.as_deref(), Some("2:7"));
        assert_eq!(back.total, 1);
        assert!(back.rows[0].open);
        assert_eq!(back.rows[0].fills.len(), 1);
    }

    // An older bot's row has neither field: closed, no fill list.
    #[test]
    fn an_older_trade_row_is_closed_with_no_fills() {
        let mut v = serde_json::to_value(TradePage { rows: Vec::new(), next_cursor: None, total: 0 }).unwrap();
        v["rows"] = serde_json::json!([{
            "id": 1, "strategy": "s", "symbol": "X", "side": "LONG", "entry_price": 1.0,
            "exit_price": 1.0, "quantity": 1.0, "profit_usd": 0.0, "profit_pct": 0.0,
            "profit_pct_raw": 0.0, "close_reason_raw": "tp", "reason": "tp", "opened_at": 0,
            "closed_at": 0, "entry_order_id": "e", "exit_order_id": "x", "mode": "live",
            "source": "auto"
        }]);
        let back: TradePage = serde_json::from_value(v).unwrap();
        assert!(!back.rows[0].open && back.rows[0].fills.is_empty());
    }

    // Funding fields are optional both ways: an older bot's body (no fields)
    // still decodes, and a body without funding sends no fields to an older Lab.
    #[test]
    fn stats_summary_funding_fields_are_optional_on_the_wire() {
        let old = r#"{"trade_count":2,"net_pnl_usd":3.5,"wins":1,"losses":1,"win_rate":50.0}"#;
        let s: StatsSummary = serde_json::from_str(old).unwrap();
        assert_eq!(s.funding_usd, None);
        assert_eq!(s.net_usd, None);
        assert!(!serde_json::to_string(&s).unwrap().contains("funding_usd"));

        let with = StatsSummary { funding_usd: Some(-1.25), net_usd: Some(2.25), ..s };
        let back: StatsSummary =
            serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.funding_usd, Some(-1.25));
        assert_eq!(back.net_usd, Some(2.25));

        let r: StatsResponse = serde_json::from_str(&format!(
            r#"{{"summary":{old},"daily":[],"by_coin":[]}}"#
        ))
        .unwrap();
        assert!(r.daily_funding.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("daily_funding"));
    }
}
