pub mod abi;
pub mod batch;
pub mod batch_exchange;
pub mod order_contracts;

use crate::types::{TickerEvent, TradeEvent, Side, Params, ParamDef, IndicatorRequest, IndicatorValue, OrderBookDepth, VolumeProfile};
pub use batch::{BatchStrategy, BatchConfig, BatchResult, BatchDiagnostics, BatchFactory, compute_score};
pub use batch_exchange::BatchExchange;
pub use order_contracts::OrderContracts;

// ---------------------------------------------------------------------------
// Order / Exit types
// ---------------------------------------------------------------------------

/// Whether an entry order is market or limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderKind {
    Market,
    Limit,
}

/// How an exit order executes on the exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitType {
    /// Limit order — fills at `price` or better. Used for take-profit.
    Limit,
    /// Stop-market order — triggers at `price`, fills at market. Used for stop-loss.
    Stop,
}

/// A single exit order declared by the strategy.
///
/// The runner tracks exits by `id` (strategy-assigned). On `SetExits`, exits
/// with the same `id` are diffed: unchanged → skip, changed → edit, missing →
/// cancel, new → place. Already-filled IDs are never re-placed.
#[derive(Debug, Clone)]
pub struct ExitOrder {
    /// Strategy-assigned identifier, e.g. "tp1", "sl".
    pub id: String,
    /// Target price (limit price for Limit, trigger price for Stop).
    pub price: f64,
    /// Quantity to exit.
    pub size: f64,
    /// Execution type (limit or stop-market).
    pub kind: ExitType,
    /// Delay in milliseconds before the runner places this order.
    /// 0 = immediate. Typical SL delay: 3000.
    pub delay_ms: u64,
}

/// An entry order the strategy currently has live on the exchange for a symbol,
/// as seen through `StrategyContext::entry_orders`.
///
/// The runner is the source of truth for what entry orders exist — it tracks
/// them in its order tracker. Strategies read these each tick instead of
/// caching their own "do I already have an entry resting" state, which can
/// silently desync when the runner cancels an entry out-of-band (a gate pause,
/// rotation, etc.). With no cached copy there is nothing to desync.
#[derive(Debug, Clone)]
pub struct EntryOrder {
    /// The `entry_id` the strategy assigned when it placed this order.
    /// `None` for single-entry mode (the implicit slot).
    pub slot: Option<String>,
    /// Order side.
    pub side: Side,
    /// Limit price of the resting order. Current: the runner updates it on
    /// every chase-edit.
    ///
    /// There is deliberately no `size` here. It reported `Order.quantity`,
    /// which is frozen at placement and never written back, so it went stale
    /// on the first chase — on inverse always, since contracts are derived
    /// from price. A field that is right once and wrong forever after is worse
    /// than an absent one, and nothing read it (ABI 11).
    pub price: f64,
    /// Cumulative filled quantity. `0.0` until a (partial) fill arrives, letting
    /// partial-fill-aware strategies react without tracking it themselves.
    pub filled: f64,
}

// ---------------------------------------------------------------------------
// Action enum
// ---------------------------------------------------------------------------

/// Action returned by a strategy to the engine.
///
/// The engine (live runner or backtest) executes the action and reports fills
/// back through `Strategy::on_fill`.
pub enum Action {
    /// Do nothing.
    Hold,

    // -- Entries --

    /// Place an entry order (market or limit) with optional exit orders.
    /// Exits are placed after the entry fills (via `on_fill` response or
    /// directly if declared here).
    PlaceEntry {
        side: Side,
        /// `None` for market orders, `Some(price)` for limit orders.
        price: Option<f64>,
        size: f64,
        kind: OrderKind,
        /// Exit orders to place after this entry fills.
        exits: Vec<ExitOrder>,
        /// Named entry slot for managing multiple concurrent limit entries.
        ///
        /// - `None` (default): single-entry mode. At most one active entry per
        ///   symbol — if one already exists it is edited in-place.
        /// - `Some(id)`: named slot. Multiple slots can coexist on the same
        ///   symbol. If a slot with this ID already has an active entry it is
        ///   edited; otherwise a new order is placed.
        entry_id: Option<String>,
    },
    /// Edit a pending entry order (change price and/or size).
    EditEntry {
        order_id: String,
        price: Option<f64>,
        size: Option<f64>,
    },
    /// Cancel specific entry orders by exchange order ID or by entry slot ID.
    CancelEntry {
        /// Cancel by exchange order ID (from FillEvent.order_id).
        order_ids: Vec<String>,
        /// Cancel by entry slot ID (from PlaceEntry.entry_id).
        /// Cancels all active entries whose slot matches.
        entry_ids: Vec<String>,
    },

    // -- Exits (declarative + imperative) --

    /// Declarative: replace all exit orders with this set.
    /// The runner diffs by `ExitOrder.id` — unchanged exits are not touched,
    /// changed exits are edited, missing exits are cancelled, new exits are
    /// placed. Already-filled exit IDs are skipped.
    SetExits { exits: Vec<ExitOrder> },
    /// Imperative: add a single exit order.
    AddExit { exit: ExitOrder },
    /// Imperative: update an existing exit order (matched by `exit.id`).
    UpdateExit { exit: ExitOrder },
    /// Imperative: remove an exit order by ID.
    RemoveExit { id: String },

    // -- Position --

    /// Market-close the full position and cancel all exit orders.
    CloseAll,
}

// ---------------------------------------------------------------------------
// Position / context
// ---------------------------------------------------------------------------

/// Read-only snapshot of the current position on a symbol, provided by the engine.
///
/// Follows the Binance position model: one accumulated position per symbol with
/// weighted-average entry price.
pub struct PositionInfo {
    pub side: Side,
    /// Weighted-average entry price across all fills.
    pub avg_entry: f64,
    /// Current remaining quantity (decreases on exit fills).
    pub quantity: f64,
    /// Sum of all entry fill quantities (does not decrease on exits).
    pub total_entered: f64,
    /// Number of entry fills in this position cycle.
    pub entry_count: usize,
    /// Price of the most recent entry fill.
    pub last_entry_price: f64,
}

/// Context provided to the strategy on every event.
pub struct StrategyContext<'a> {
    pub timestamp_ms: u64,
    pub book: Option<&'a TickerEvent>,
    pub positions: &'a [PositionInfo],
    pub balance: f64,
    pub unrealized_pnl: f64,
    pub realized_pnl: f64,
    pub trade_count: usize,
    /// Configured trading direction for this strategy instance.
    pub direction: Side,
    /// `true` when the strategy has reached its `maxOrderCount` limit and has
    /// no entry of its own resting on this symbol: that one may be chased.
    /// Strategies should skip entry logic when this is set.
    pub max_orders_reached: bool,
    /// L2 order book depth snapshot. `None` when depth data is not available
    /// (backtest, no depth subscription, or before first depth update arrives).
    pub depth: Option<&'a OrderBookDepth>,
    /// Per-symbol volume profile: relative volume ratio vs baseline, buy/sell ratio.
    /// `None` when volume tracking is not available (before warmup or if disabled).
    pub volume: Option<&'a VolumeProfile>,
    /// `true` iff the runner will accept a fresh `Action::PlaceEntry` for a NEW
    /// entry slot right now. `false` when any gate suppresses new entries:
    /// trigger-bus not armed / blacklisted, penalty cooldown, session blocked,
    /// slot cap reached, shadow-only, or paused-by-edge-decay.
    ///
    /// Chase edits of already-placed entries are always allowed regardless of
    /// this flag — the runner distinguishes edits from new entries by entry_id.
    ///
    /// Strategies must check this before emitting a new `PlaceEntry`. Emitting
    /// one when `can_enter == false` is a strategy bug; the runner drops the
    /// action and logs a warning.
    pub can_enter: bool,
    /// The entry orders this strategy currently has live on the exchange for
    /// this symbol, as tracked by the runner. Read these to decide whether to
    /// place a fresh entry or adjust an existing one — do **not** cache an
    /// "I have an entry resting" flag in the strategy, or it will desync when
    /// the runner cancels an entry out-of-band (gate pause, rotation, etc.).
    /// Empty when no entry orders are live. Single-entry strategies read
    /// `entry_orders.first()`; multi-slot strategies match on `EntryOrder::slot`.
    pub entry_orders: &'a [EntryOrder],
    /// Readings for the indicators this strategy declared, in the order it
    /// declared them — `indicators()[i]` answers `indicators()[i]` of the
    /// request list. Prefer [`indicator`](Self::indicator), which hands back
    /// `None` rather than a meaningless number while one is still cold.
    ///
    /// Owned and fed by the engine, so live, replay and backtest see the same
    /// bars and one instance serves every sweep trial. Read per event; never
    /// cache a reading in strategy state.
    ///
    /// Empty when the strategy declared none, and in unit tests built from
    /// [`StrategyContext::default`].
    pub indicators: &'a [IndicatorValue],
    /// The request list these readings answer, as the engine resolved it.
    ///
    /// Lets a strategy look a reading up by what it asked for
    /// ([`value_for`](Self::value_for)) instead of by where it landed. That
    /// matters because a declaration built conditionally — one entry when a
    /// param is set, two when a second is — makes index 1 mean different things
    /// in different configurations, and a read site that disagrees with the
    /// declaration is neither a compile error nor a panic: it silently reads
    /// the wrong indicator.
    pub requests: &'a [IndicatorRequest],
}

impl Default for StrategyContext<'_> {
    /// A context with nothing in it.
    ///
    /// Exists so tests and helpers can write `StrategyContext { book: Some(&t),
    /// ..Default::default() }`. Constructing this struct by full literal makes
    /// every added field a breaking change for every strategy repo — which is
    /// exactly what happened when `ma` was added, and cost four repos a PR
    /// each for zero behaviour.
    fn default() -> Self {
        Self {
            timestamp_ms: 0,
            book: None,
            positions: &[],
            balance: 0.0,
            unrealized_pnl: 0.0,
            realized_pnl: 0.0,
            trade_count: 0,
            direction: Side::Long,
            max_orders_reached: false,
            depth: None,
            volume: None,
            // Deny by default. A gate field that someone forgets to populate
            // should refuse to trade, not wave everything through — and a test
            // that wants entries can say so in the one line it already writes.
            can_enter: false,
            entry_orders: &[],
            indicators: &[],
            requests: &[],
        }
    }
}

impl StrategyContext<'_> {
    /// The `i`th declared indicator's value, or `None` while it is cold or if
    /// the strategy never declared that many.
    #[inline]
    pub fn indicator(&self, i: usize) -> Option<f64> {
        self.indicators.get(i).and_then(IndicatorValue::get)
    }

    /// The reading for a specific request, or `None` while it is cold or if
    /// this strategy never declared it.
    ///
    /// The self-describing read: `ctx.value_for(&self.fast_ma)` cannot drift
    /// out of step with a conditional declaration the way an index can. Costs a
    /// scan of a list that is a handful of entries long in the scalar path;
    /// prefer [`indicator`](Self::indicator) in the batch path, where the grid
    /// is large and the strategy owns the ordinal bookkeeping anyway.
    #[inline]
    pub fn value_for(&self, req: &IndicatorRequest) -> Option<f64> {
        let i = self.requests.iter().position(|r| r == req)?;
        self.indicator(i)
    }

    /// True when every declared indicator has warmed up. The runner ANDs this
    /// into [`can_enter`](Self::can_enter), so a strategy does not normally
    /// need to check it — it is here for logic that wants to distinguish "cold"
    /// from "gated" itself.
    #[inline]
    pub fn indicators_ready(&self) -> bool {
        self.indicators.iter().all(|v| v.ready)
    }
}

// ---------------------------------------------------------------------------
// Fill event / response
// ---------------------------------------------------------------------------

/// Information about a filled order, passed to `Strategy::on_fill`.
///
/// Covers entry fills, partial exit fills, and full position closes.
pub struct FillEvent {
    /// Exchange order ID of the filled order.
    pub order_id: String,
    /// Symbol that was filled (e.g. "BTCUSDT").
    pub symbol: String,
    /// Fill price.
    pub price: f64,
    /// Fill quantity.
    pub quantity: f64,
    /// `true` if this fill adds to the position (entry).
    pub is_entry: bool,
    /// `true` if the order was only partially filled (more quantity pending).
    pub is_partial: bool,
    /// For exit fills: which `ExitOrder.id` triggered this fill.
    pub exit_id: Option<String>,
    /// `true` if this fill brought the net position quantity to zero.
    pub position_closed: bool,
}

/// Response from `Strategy::on_fill`.
///
/// Contains follow-up actions (e.g. `SetExits` after an entry fill) and
/// whether the runner should send a Telegram notification for this fill.
pub struct FillResponse {
    /// Follow-up actions to execute (e.g. set exits, cancel orders).
    pub actions: Vec<Action>,
    /// If `true`, the runner sends a default-formatted Telegram notification.
    pub notify: bool,
}

// ---------------------------------------------------------------------------
// Monitor
// ---------------------------------------------------------------------------

/// A price line to display on the monitor chart.
/// Strategies return these from `monitor_snapshot` — the runner passes them
/// through without interpretation.
///
/// `Default` is derived so construction sites can use `..Default::default()`
/// and skip the optional `param_*` fields (which most lines leave unset).
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PriceLine {
    pub label: String,
    pub price: f64,
    pub color: String,
    /// "solid", "dashed", or "dotted"
    pub style: String,
    pub line_width: u8,
    pub axis_label: bool,
    /// When this line visualizes a strategy *parameter* (e.g. a take-profit or
    /// stop-loss level derived from a config value), the parameter's name —
    /// surfaced verbatim in the Lab chart's hover tooltip. `None` for lines that
    /// don't map to a single parameter (corridor bounds, live entry, anchors).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param_name: Option<String>,
    /// The parameter's value paired with [`param_name`](Self::param_name), shown
    /// next to the name in the tooltip (e.g. `takeProfit = 1.5`). Units are the
    /// strategy's choice — encode them in `param_name` (e.g. `"takeProfit %"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param_value: Option<f64>,
}

impl PriceLine {
    /// Tag this line with the strategy parameter it visualizes (name + value),
    /// for the Lab chart's hover tooltip. Builder-style so a line literal can
    /// end `..Default::default()` and then `.with_param("takeProfit", 1.5)`.
    pub fn with_param(mut self, name: impl Into<String>, value: f64) -> Self {
        self.param_name = Some(name.into());
        self.param_value = Some(value);
        self
    }
}

/// Monitor snapshot returned by a strategy — generic price lines + arbitrary state.
#[derive(Default)]
pub struct MonitorSnapshot {
    /// Price lines to render on the chart (TP, SL, entry, limit, corridor, etc.).
    pub price_lines: Vec<PriceLine>,
    /// Strategy-specific state for the stats/info panel (arbitrary JSON).
    pub state: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Strategy trait
// ---------------------------------------------------------------------------

/// Core strategy trait. Strategies implement this to participate in backtesting
/// and live trading.
///
/// The engine calls `on_ticker` / `on_trade` on every market event and executes
/// the returned `Action`. When an order fills, the engine calls `on_fill` and
/// processes the returned `FillResponse` actions.
pub trait Strategy: Send {
    /// Called on every ticker event. Default: Hold.
    fn on_ticker(&mut self, ticker: &TickerEvent, ctx: &StrategyContext) -> Action {
        let _ = (ticker, ctx);
        Action::Hold
    }

    /// Called on every trade event. Default: Hold.
    fn on_trade(&mut self, trade: &TradeEvent, ctx: &StrategyContext) -> Action {
        let _ = (trade, ctx);
        Action::Hold
    }

    /// Called when an order fills (entry or exit, partial or full).
    ///
    /// Return follow-up actions (e.g. `SetExits` after entry) and whether
    /// the runner should send a Telegram notification.
    fn on_fill(&mut self, fill: &FillEvent, ctx: &StrategyContext) -> FillResponse {
        let _ = (fill, ctx);
        FillResponse { actions: vec![], notify: true }
    }

    /// Strategy name (for registry/CLI).
    fn name(&self) -> &str;

    /// Human description.
    fn describe(&self) -> &str {
        ""
    }

    /// Parameter schema for UI/validation/sweep ranges.
    /// Indicators this strategy needs, declared once at construction.
    ///
    /// The engine builds, feeds and shares exactly these; each event's readings
    /// arrive in [`StrategyContext::indicators`] in this order, and an unwarmed
    /// one suppresses new entries the same way any other gate does. A strategy
    /// that wants none overrides nothing.
    ///
    /// Declare rather than compute: an indicator depends only on market data,
    /// never on params, so identical declarations across a sweep's trials
    /// collapse to a single instance. A strategy that builds its own keeps its
    /// own copy in every trial instead.
    ///
    /// ```ignore
    /// fn indicators(&self) -> Vec<IndicatorRequest> {
    ///     let fast = IndicatorRequest::new(IndicatorKind::Sma, self.fast, 60);
    ///     // …and the same average five bars back, for its slope.
    ///     vec![fast, fast.lagged(5)]
    /// }
    /// ```
    fn indicators(&self) -> Vec<IndicatorRequest> {
        Vec::new()
    }

    fn params_schema(&self) -> Vec<ParamDef> {
        vec![]
    }

    /// Return a monitor snapshot with price lines and arbitrary state.
    /// The engine passes this through to the monitor UI without interpretation.
    fn monitor_snapshot(&self, _ctx: &StrategyContext, _ticker: &TickerEvent) -> MonitorSnapshot {
        MonitorSnapshot::default()
    }

    /// Return session state as JSON for Telegram `/session` command.
    /// Strategies with a SessionManager should override this.
    fn session_state(&mut self) -> Option<serde_json::Value> {
        None
    }

    /// Reset session state for a symbol (or all if symbol is empty).
    /// Called by the runner when the Telegram `/session_reset` command is received.
    fn session_reset(&mut self, _symbol: &str) {}
}

// ---------------------------------------------------------------------------
// Plugin ABI
// ---------------------------------------------------------------------------

/// Factory function type for creating strategy instances from parameters.
pub type StrategyFactory = fn(&Params) -> Box<dyn Strategy>;

/// ABI-stable struct returned by strategy dylibs.
///
/// The CLI loads a `.so`/`.dylib`, calls the exported `tradectl_strategy()`
/// function, and gets this struct containing the strategy name and factory.
#[repr(C)]
pub struct StrategyPlugin {
    /// ABI version — bump on breaking changes to the Strategy trait.
    pub abi_version: u32,
    /// Pointer to the strategy name (UTF-8 bytes).
    pub name: *const u8,
    /// Length of the strategy name in bytes.
    pub name_len: usize,
    /// Factory function that creates strategy instances from parameters.
    pub factory: StrategyFactory,
    /// Optional batch factory for SoA shadow/sweep execution.
    /// If `Some`, the shadow engine uses batch mode (~1000x throughput).
    /// `None` → generic per-variant mode (any strategy).
    pub batch_factory: Option<BatchFactory>,
    /// Layout fingerprint ([`abi::ABI_LAYOUT_FINGERPRINT`]) of the SDK that
    /// built this plugin. The loader ([`abi::check_plugin_abi`]) refuses the
    /// plugin when it differs from the host CLI's — the `#[repr(Rust)]` boundary
    /// types have compiler-dependent layout that `abi_version` does not capture.
    pub abi_fingerprint: u64,
    /// rustc version string that built the plugin (diagnostics only). Read only
    /// after `abi_version` is confirmed to match.
    pub rustc_version: *const u8,
    pub rustc_version_len: usize,
    /// tradectl-sdk version string that built the plugin (diagnostics only).
    pub sdk_version: *const u8,
    pub sdk_version_len: usize,
}

/// Current ABI version for strategy plugins.
///
/// Bumped 6 → 7: removed the `Strategy::on_entries_canceled` hook and added
/// `StrategyContext::entry_orders` so strategies read their live entry orders
/// from the runner instead of caching (and desyncing) their own pending-entry
/// state. Changing the trait/context layout requires rebuilding all plugins.
///
/// Bumped 7 → 8: added `abi_fingerprint` + `rustc`/`sdk` version fields to
/// [`StrategyPlugin`] so the loader can reject a plugin whose `#[repr(Rust)]`
/// boundary layout does not match the host CLI (2026-07-14 bnum/bncm incident).
/// The version bump makes old (v7, fingerprint-less) plugins fail this integer
/// check first — read at `#[repr(C)]` offset 0 — before the new tail fields are
/// ever touched, so migration is fail-closed with no UB.
///
/// Bumped 8 → 9: added `StrategyContext::ma` (moving averages), `BatchConfig`
/// MA capacity fields, and the defaulted `BatchStrategy::process_kline` hook.
/// The context change alone already shifts [`abi::ABI_LAYOUT_FINGERPRINT`], so
/// a stale plugin is refused either way — the bump is what makes the failure
/// say "rebuild" instead of printing two fingerprint hexes. The batch-boundary
/// change is the one that *needs* a gate: nothing in the loader inspected the
/// batch vtable before, so it now folds into the fingerprint too (see
/// [`batch::BATCH_TRAIT_REVISION`]).
///
/// Bumped 9 → 10: replaced `StrategyContext::ma` with the general indicator
/// boundary — `Strategy::indicators` declares [`IndicatorRequest`]s and
/// `StrategyContext::indicators` carries [`IndicatorValue`] readings. The
/// implementations moved out of this crate into `tradectl-indicators`, so v9's
/// `MaSeries`/`MaConfig`/`MaFeed`/`CandleBuilder` and the `BatchConfig` MA
/// fields are gone. Only plain data crosses the boundary now, which is what
/// makes a *new indicator kind* cost no ABI change at all: it is a variant of
/// [`IndicatorKind`] plus an implementation, not a new context field.
///
/// This is also the version that gave [`StrategyContext`] a `Default`. v9
/// forced every strategy repo to touch its test fixtures purely because the
/// context is built by literal; with `..Default::default()` available, a future
/// field costs plugins nothing.
///
/// Bumped 11 → 12: the batch engine follows the scalar engine's rules so a
/// sweep gives a backtest's numbers. `BatchConfig` gained `price_step`,
/// `BatchResult` gained `losing_trades` and `max_drawdown`, and
/// `BatchExchange` gained per-trial order size and stop delay, the order on
/// the book during an amend, exit arm times and the last book.
pub const STRATEGY_ABI_VERSION: u32 = 12;

// Safety: StrategyPlugin is constructed at load time and used from a single thread.
unsafe impl Send for StrategyPlugin {}
unsafe impl Sync for StrategyPlugin {}

/// Declare this crate as a tradectl strategy plugin.
///
/// Call once in your `lib.rs`:
/// ```rust,ignore
/// tradectl_sdk::declare_strategy!("shot", Shot::new);
/// ```
///
/// This exports a C-compatible entry point that the `tradectl` CLI loads at runtime.
/// For strategies with a SoA batch implementation, use [`declare_batch_strategy!`] instead.
#[macro_export]
macro_rules! declare_strategy {
    ($name:expr, $factory:expr) => {
        #[no_mangle]
        pub extern "C" fn tradectl_strategy() -> $crate::strategy::StrategyPlugin {
            const NAME: &[u8] = $name.as_bytes();
            $crate::strategy::StrategyPlugin {
                abi_version: $crate::strategy::STRATEGY_ABI_VERSION,
                name: NAME.as_ptr(),
                name_len: NAME.len(),
                factory: |params| ::std::boxed::Box::new($factory(params)),
                batch_factory: None,
                abi_fingerprint: $crate::strategy::abi::ABI_LAYOUT_FINGERPRINT,
                rustc_version: $crate::strategy::abi::SDK_RUSTC_VERSION.as_ptr(),
                rustc_version_len: $crate::strategy::abi::SDK_RUSTC_VERSION.len(),
                sdk_version: $crate::strategy::abi::SDK_VERSION.as_ptr(),
                sdk_version_len: $crate::strategy::abi::SDK_VERSION.len(),
            }
        }
    };
}

/// Declare a strategy plugin with both single-instance and SoA batch factories.
///
/// The batch factory enables ~1000x throughput for shadow parameter optimization.
/// ```rust,ignore
/// tradectl_sdk::declare_batch_strategy!(
///     "shot",
///     Shot::new,
///     ShotBatch::new,
/// );
/// ```
#[macro_export]
macro_rules! declare_batch_strategy {
    ($name:expr, $factory:expr, $batch_factory:expr) => {
        #[no_mangle]
        pub extern "C" fn tradectl_strategy() -> $crate::strategy::StrategyPlugin {
            const NAME: &[u8] = $name.as_bytes();
            $crate::strategy::StrategyPlugin {
                abi_version: $crate::strategy::STRATEGY_ABI_VERSION,
                name: NAME.as_ptr(),
                name_len: NAME.len(),
                factory: |params| ::std::boxed::Box::new($factory(params)),
                batch_factory: Some(|params, config, max_pos| {
                    ::std::boxed::Box::new($batch_factory(params, config, max_pos))
                }),
                abi_fingerprint: $crate::strategy::abi::ABI_LAYOUT_FINGERPRINT,
                rustc_version: $crate::strategy::abi::SDK_RUSTC_VERSION.as_ptr(),
                rustc_version_len: $crate::strategy::abi::SDK_RUSTC_VERSION.len(),
                sdk_version: $crate::strategy::abi::SDK_VERSION.as_ptr(),
                sdk_version_len: $crate::strategy::abi::SDK_VERSION.len(),
            }
        }
    };
}

#[cfg(test)]
mod context_tests {
    use super::*;
    use crate::types::{IndicatorKind, IndicatorRequest, IndicatorValue};

    /// A gate field nobody populated must refuse, not permit. `Default` exists
    /// so a new context field cannot break every strategy repo — but that same
    /// silence is why its value has to be the safe one.
    #[test]
    fn a_default_context_refuses_entries() {
        assert!(!StrategyContext::default().can_enter);
    }

    /// Reading by request survives a declaration whose shape depends on params.
    /// Here the same read site is correct for both configurations; by ordinal,
    /// index 1 would mean "the lagged average" in one and be out of range in
    /// the other.
    #[test]
    fn a_read_by_request_follows_a_conditional_declaration() {
        let fast = IndicatorRequest::new(IndicatorKind::Sma, 20, 60);
        let slow = IndicatorRequest::new(IndicatorKind::Sma, 50, 60);

        let both = [fast, slow];
        let values = [IndicatorValue::ready(1.0), IndicatorValue::ready(2.0)];
        let ctx = StrategyContext { requests: &both, indicators: &values, ..Default::default() };
        assert_eq!(ctx.value_for(&fast), Some(1.0));
        assert_eq!(ctx.value_for(&slow), Some(2.0));

        // Same read sites, a declaration that dropped the fast average.
        let only_slow = [slow];
        let one = [IndicatorValue::ready(2.0)];
        let ctx = StrategyContext { requests: &only_slow, indicators: &one, ..Default::default() };
        assert_eq!(ctx.value_for(&slow), Some(2.0), "still finds what it declared");
        assert_eq!(ctx.value_for(&fast), None, "and does not read the wrong one");
    }

    #[test]
    fn a_cold_request_reads_as_absent_not_as_a_number() {
        let req = IndicatorRequest::new(IndicatorKind::Ema, 20, 60);
        let reqs = [req];
        let cold = [IndicatorValue::COLD];
        let ctx = StrategyContext { requests: &reqs, indicators: &cold, ..Default::default() };
        assert_eq!(ctx.value_for(&req), None);
        assert!(!ctx.indicators_ready());
    }
}
