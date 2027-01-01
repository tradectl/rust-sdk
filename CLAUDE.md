# tradectl-sdk

Core SDK crate (v0.1.8) — types, traits, ABI, exchange abstractions, profit calculation, and monitor broadcasting. Every other Rust crate in the workspace depends on this.

## Crate Structure

| Module | Files | Purpose |
|--------|-------|---------|
| `strategy/` | `mod.rs`, `batch.rs` | Strategy trait, Action enum, FillEvent, StrategyPlugin ABI, BatchStrategy |
| `types/` | `enums.rs`, `types.rs`, `config.rs`, `profit.rs`, `order.rs` | All data types, enums, config structs, profit functions |
| `exchange/` | `market_adapter.rs`, `errors.rs`, `test_exchange.rs`, `callbacks.rs` | MarketAdapter trait, error classification, test exchange |
| `bot_state.rs` | — | Shared state for MCP/AI (RwLock-based) |
| `monitor.rs` | — | Monitor frames and `MonitorBroadcaster`: the v1 `legacy` channel (fed only while a v1 client is connected), the v2 `events` and `ticks` channels of `WireFrame`s, registries (tasks by slot with kept slots and book counts, series, runs, bot level) for `State`, `tick_demand` |
| `run_cli.rs` | — | CLI dispatch helpers (feature-gated) |

## Features

| Feature | Adds | Used By |
|---------|------|---------|
| `monitor` | tokio-tungstenite, futures-util, tokio/net+rt+macros | engine/core (default) |
| `testhook` | `MonitorBroadcaster::stats`, `with_lane_capacities` | tests, engine/e2e |
| `runner` | clap | CLI dispatch |
| `local-bot` | libc / windows-sys, rand | `local_bot` module: CLI, Lab, engine. Never in a strategy crate |

Default: none.

## Local bots (`local_bot`, feature `local-bot`)

One OS lock per bot (`locks/<bot>.lock`, `File::try_lock`, never deleted) plus a holder record
(`locks/<bot>.holder`, renamed to `.holder.last` before unlock). `bot_running(&Home, name)` is the
one answer to "is it running": lock held + record verified (name, boot id, PID namespace, pid +
OS start token) = `Running`; lock free + a v0.2.7 process found through `bot.pid` and its argv =
`Legacy`. `Unknown` and `Starting` never lead to a signal; `signal::{terminate, kill}` re-verify
the start token first. Also: `bot_id::check_at_start` (copy, move, other host), `status.json`
(`StatusWriter`: one writer thread, never blocks the caller; with nothing to write it refreshes
`updated_ms` once a minute until a terminal step, so a cut-off run says when it last ran), `delete::delete_stopped`,
`exit` codes 73/75/76/77/78. Every function takes a `Home`; none reads the environment for it.
Design: `docs/versions/v0.2/v0.2.8-plan.md` section 10.

`status.json` fields are additive (`#[serde(default)]`): `previous` (`PrevEnd`, a last run
that ended with no terminal step, for the cut-off alert and the Lab's banner; its `live` is that
run's `live`), `live` (this process could leave positions on an exchange; the CLI sets it), `wake`
(`WakeNote` with `gap_ms`, `slept_ms`, `ResyncNote`), `plugins` (`PluginNote`: type, name,
16-hex sha, the loaded copy). `CloseOut::Unchecked { closed, venue, market }` is a stop on a
venue with no account read: `CloseOutVerdict::Unchecked`, exit 0, word `unchecked`
(`close_out_doc` gives the venue, `venue_display` the name the CLI and the Lab show).
`#[serde(other)]` catches a newer tradectl's states: `CloseOut::Unknown` (reads as failed),
`ResyncNote::Other`, `Step::Other`, `ReasonKey::Unknown`, so one unknown value never makes
the whole file unreadable. `ReasonKey::PluginBlocked`: Windows blocked the plugin.
`exit::{encode_value, decode_value, line_value}`: `start-result:`/`stop-result:` values stay
one word (`%`, space and bytes outside `0x21..=0x7e` as `%XX`); readers ignore unknown keys.
`clock::{awake_ns, since_boot_ns}` (one clock stops in a sleep, the other does not: a sleep
vs a stall), `blocked::{blocked, blocked_in}` (Windows code integrity / Smart App Control
and antivirus error codes, pure on every OS), and Windows only `win::session` (the hidden
window for `WM_QUERYENDSESSION`), `win::stop_event` (`Local\tradectl-stop-<run_id>`) and
`win::run_key` (the autostart Run value).

## Strategy Trait

```rust
pub trait Strategy: Send {
    fn on_ticker(&mut self, ticker: &TickerEvent, ctx: &StrategyContext) -> Action { Action::Hold }
    fn on_trade(&mut self, trade: &TradeEvent, ctx: &StrategyContext) -> Action { Action::Hold }
    fn on_fill(&mut self, fill: &FillEvent, ctx: &StrategyContext) -> FillResponse {
        FillResponse { actions: vec![], notify: true }
    }
    fn name(&self) -> &str;                                    // required
    fn describe(&self) -> &str { "" }
    fn params_schema(&self) -> Vec<ParamDef> { vec![] }
    fn monitor_snapshot(&self, ctx: &StrategyContext, ticker: &TickerEvent) -> MonitorSnapshot { default }
    fn session_state(&mut self) -> Option<serde_json::Value> { None }
    fn session_reset(&mut self, _symbol: &str) {}
}
```

Only `name()` is required. All others have defaults. Strategy is `Send` but **not** `Sync` — it runs in a single-threaded per-symbol event loop.

## Action Enum

```rust
pub enum Action {
    Hold,
    PlaceEntry { side: Side, price: Option<f64>, size: f64, kind: OrderKind, exits: Vec<ExitOrder>, entry_id: Option<String> },
    EditEntry { order_id: String, price: Option<f64>, size: Option<f64> },
    CancelEntry { order_ids: Vec<String>, entry_ids: Vec<String> },
    SetExits { exits: Vec<ExitOrder> },
    AddExit { exit: ExitOrder },
    UpdateExit { exit: ExitOrder },
    RemoveExit { id: String },
    CloseAll,
}
```

Key semantics:
- **PlaceEntry**: `entry_id: None` = single-entry mode (edit-in-place if pending exists). `Some(id)` = multi-slot (each entry_id tracked independently).
- **SetExits**: Diffs by `ExitOrder.id` — adds missing, updates changed, removes absent.
- **CloseAll**: Market-closes all positions + cancels all pending orders.
- **CancelEntry**: Can cancel by `order_ids` (exchange IDs) or `entry_ids` (strategy-assigned IDs).

## Key Types

### StrategyContext
```rust
pub struct StrategyContext<'a> {
    pub timestamp_ms: u64,
    pub book: Option<&'a TickerEvent>,       // latest book ticker (None before first tick)
    pub positions: &'a [PositionInfo],        // open positions
    pub balance: f64,                         // available balance
    pub unrealized_pnl: f64,
    pub realized_pnl: f64,
    pub trade_count: usize,                   // closed trades count
    pub direction: Side,                      // Long or Short (from config)
    pub max_orders_reached: bool,             // maxOrderCount reached, no own entry resting here
    pub can_enter: bool,                      // runner will accept a fresh PlaceEntry now
    pub entry_orders: &'a [EntryOrder],       // this symbol's live entry orders (runner-tracked)
    pub indicators: &'a [IndicatorValue],     // readings for what this strategy declared, in declaration order
    pub requests: &'a [IndicatorRequest],     // the declarations those answer — read via ctx.value_for(&req)
}
```

`entry_orders` is the source of truth for "do I already have an entry resting, and at what price." Strategies read it each tick instead of caching a pending-entry latch (which silently desyncs when the runner cancels an entry out-of-band). Single-entry strategies read `entry_orders.first()`; multi-slot strategies match on `EntryOrder::slot`.

```rust
pub struct EntryOrder {
    pub slot: Option<String>,    // entry_id the strategy assigned (None = single-entry)
    pub side: Side,
    pub price: f64,              // resting limit price — CURRENT, updated on every chase-edit
    pub filled: f64,             // cumulative filled (0.0 until a partial fill)
}
```

**There is no `size`.** It reported `Order.quantity`, which is frozen at placement and never
written back, so it was correct until the first chase and wrong forever after — on inverse from
the first chase always, since contracts are derived from price. `price` beside it was current, so
one struct reported two different points in time. Removed in ABI 11 rather than fixed: no strategy
read it. If you need the live resting size, it is not available here — say so rather than reviving
a field that lies.

### FillEvent / FillResponse
```rust
pub struct FillEvent {
    pub order_id: String,
    pub symbol: String,
    pub price: f64,
    pub quantity: f64,
    pub is_entry: bool,          // true = entry fill, false = exit fill
    pub is_partial: bool,        // partial fill (position still open)
    pub exit_id: Option<String>, // which ExitOrder triggered (for exits)
    pub position_closed: bool,   // true when position fully closed
}

pub struct FillResponse {
    pub actions: Vec<Action>,    // actions to execute after fill (e.g., SetExits on entry)
    pub notify: bool,            // send Telegram notification
}
```

### PositionInfo
```rust
pub struct PositionInfo {
    pub side: Side,
    pub avg_entry: f64,          // weighted average entry price
    pub quantity: f64,           // current position size
    pub total_entered: f64,      // cumulative entered quantity
    pub entry_count: usize,      // number of entries
    pub last_entry_price: f64,
}
```

### ExitOrder
```rust
pub struct ExitOrder {
    pub id: String,              // strategy-assigned ID (matched in SetExits diff)
    pub price: f64,
    pub size: f64,
    pub kind: ExitType,          // Limit (TP) or Stop (SL)
    pub delay_ms: u64,           // delay before placing (typically 3000ms for SL)
}
```

### MonitorSnapshot / PriceLine
```rust
pub struct MonitorSnapshot {
    pub price_lines: Vec<PriceLine>,  // chart overlays
    pub state: serde_json::Value,     // arbitrary JSON for strategy state panel
}

pub struct PriceLine {
    pub label: String,
    pub price: f64,
    pub color: String,       // hex or CSS color
    pub style: String,       // "solid" | "dashed" | "dotted"
    pub line_width: u8,
    pub axis_label: bool,
}
```

### Market Data (repr(C))
```rust
pub struct TickerEvent { pub bid_price: f64, pub ask_price: f64, pub bid_qty: f64, pub ask_qty: f64, pub timestamp_ms: u64 }
pub struct TradeEvent { pub price: f64, pub quantity: f64, pub timestamp_ms: u64, pub is_buyer_maker: bool }
pub enum MarketEvent { Ticker(TickerEvent), Trade(TradeEvent) }
```

### Enums
- **Side**: `Long`, `Short` (serde: "LONG"/"SHORT")
- **MarketType**: `Linear`, `Inverse`, `Spot`
- **OrderKind**: `Market`, `Limit`
- **ExitType**: `Limit` (TP), `Stop` (SL)
- **OrderType**: `Market`, `Limit`, `StopMarket`, `StopLimit`, `TrailingStopMarket`, `Liquidation`
- **OrderStatus**: `New`, `Filled`, `PartiallyFilled`, `Canceled`, `Closed`, `Rejected`
- **OrderSide**: `Buy`, `Sell`
- **TimeInForce**: `Gtc`, `Ioc`, `Fok`, `Gtx`

## Plugin ABI

```rust
pub const STRATEGY_ABI_VERSION: u32 = 12;

#[repr(C)]
pub struct StrategyPlugin {
    pub abi_version: u32,
    pub name: *const u8,
    pub name_len: usize,
    pub factory: StrategyFactory,                    // fn(&Params) -> Box<dyn Strategy>
    pub batch_factory: Option<BatchFactory>,          // fn(&[Params], &BatchConfig, usize) -> Box<dyn BatchStrategy>
    pub abi_fingerprint: u64,                         // const layout hash of every boundary type
    pub rustc_version: *const u8,                     // diagnostics; read only after abi_version matches
    pub rustc_version_len: usize,
    pub sdk_version: *const u8,
    pub sdk_version_len: usize,
}
```

Three load gates (`strategy/abi.rs` `check_plugin_abi`), in order: `abi_version` (offset 0,
safe to read on any plugin) → `rustc_version` (the load-bearing one — Rust has no stable ABI
across compiler versions) → `abi_fingerprint`. Every refusal starts with
`PLUGIN_INCOMPATIBLE_TAG` (`[plugin-incompatible]`); match on it, not on the text. The fingerprint folds `size_of`/`align_of`/
`offset_of!` of every boundary type, **including the batch boundary** (`BatchConfig`,
`BatchResult`, `BatchDiagnostics`, `BatchExchange`) as of v9, and the indicator boundary
(`IndicatorRequest`, `IndicatorValue`) as of v10. A `BatchStrategy` *method* change
has no observable layout, so it rides on the hand-bumped `BATCH_TRAIT_REVISION`.

**Macros:**
```rust
declare_strategy!("my-strategy", MyStrategy::new);
declare_batch_strategy!("my-strategy", MyStrategy::new, MyStrategyBatch::new);
```

Both generate `#[no_mangle] pub extern "C" fn tradectl_strategy() -> StrategyPlugin`.

## BatchStrategy Trait

Structure-of-Arrays execution for ~1000x throughput in sweep/shadow.

```rust
pub trait BatchStrategy: Send {
    fn exchange(&self) -> &BatchExchange;
    fn exchange_mut(&mut self) -> &mut BatchExchange;
    fn indicators(&self) -> Vec<IndicatorRequest> { vec![] } // declared once for the whole grid
    fn process_ticker(&mut self, ticker: &TickerEvent);      // required — strategy logic
    fn check_trade(&mut self, trade: &TradeEvent) { ... }    // delegates to exchange
    fn force_close_all(&mut self, bid_price: f64, ask_price: f64) { ... }  // longs at bid, shorts at ask
    fn results(&self) -> Vec<BatchResult> { ... }
    fn trial_count(&self) -> usize { ... }
    fn reset(&mut self) { ... }
    fn diagnostics(&self) -> BatchDiagnostics { ... }
    fn estimated_ram_bytes(&self) -> usize { ... }
}
```

**BatchConfig**: `initial_balance`, `fees` (taker/maker), `slippage` (extra SL slippage, default 0), `leverage`, `latency_ms`, `jitter_ms`, `sl_delay_ms` (for trials that set none), `market_type`, `contract_size`, `price_step`. A batch strategy sets `BatchExchange::order_size[i]` and `sl_delay[i]` per trial from its params (left NaN = the old whole-margin sizing), and reads `busy_until[i]` to skip ticks while a request is in flight. The driver calls `BatchExchange::update_book` before each `process_ticker`. The rules are the scalar backtest's (see `backtest/CLAUDE.md` "Batch = scalar"). Indicators are *not* configured here — the batch declares them via `BatchStrategy::indicators()` and the driver publishes readings through `BatchExchange::set_indicators`.

**OrderContracts** (`strategy/order_contracts.rs`): the `orderContracts` param sizes INVERSE entries in contracts. One rule for the runner, the backtest and shadow; a batch gets it from the host with `BatchExchange::size_in_contracts` (one count for all trials, else the host runs each variant on its own).

**compute_score**: `pnl% * min(trade_count / min_trades, 1.0) / (1 + max_dd%)` — rewards return, penalizes drawdown, gates on minimum trade count.

## MarketAdapter Trait

Unified async interface for all exchanges and simulation. Uses `&self` (interior mutability via Mutex/RwLock internally).

```rust
#[async_trait]
pub trait MarketAdapter: Send + Sync {
    // Lifecycle
    fn market_type(&self) -> MarketType;
    async fn init(&self) -> ExchangeResult<()>;
    async fn stop(&self) -> ExchangeResult<()>;
    async fn ping(&self) -> ExchangeResult<u64>;

    // Pair Management
    fn get_pairs(&self) -> HashMap<String, PairInfo>;
    fn get_pair_info(&self, symbol: &str) -> Option<PairInfo>;
    async fn load_pair(&self, symbol: &str) -> ExchangeResult<PairInfo>;
    async fn subscribe_pairs(&self, symbols: &[String]) -> ExchangeResult<()>;

    // Market Data (Pull)
    fn get_book_ticker(&self, symbol: &str) -> Option<BookTicker>;
    async fn fetch_klines(&self, symbol: &str, interval: &str, limit: usize) -> ExchangeResult<Vec<KlineData>>;
    async fn fetch_24hr_stats(&self, symbols: Option<&[String]>) -> ExchangeResult<Vec<Ticker24hr>>;

    // Market Data (Push — callbacks)
    fn on_book_ticker(&self, symbol: &str, cb: BookTickerCallback) -> CallbackId;
    fn off_book_ticker(&self, symbol: &str, id: CallbackId);
    fn on_kline(&self, symbol: &str, interval: &str, cb: KlineCallback) -> CallbackId;
    fn off_kline(&self, symbol: &str, interval: &str, id: CallbackId);
    fn on_trade(&self, symbol: &str, cb: TradeCallback) -> CallbackId;
    fn off_trade(&self, symbol: &str, id: CallbackId);

    // Orders
    async fn place_order(&self, request: &OrderRequest) -> ExchangeResult<Order>;
    async fn cancel_order(&self, symbol: &str, order_id: &str) -> ExchangeResult<()>;
    async fn edit_order(&self, symbol: &str, order_id: &str, price: f64, quantity: Option<f64>) -> ExchangeResult<Order>;
    async fn fetch_order(&self, symbol: &str, order_id: &str) -> ExchangeResult<Option<Order>>;
    async fn fetch_open_orders(&self, symbol: &str) -> ExchangeResult<Vec<Order>>;

    // Order Tracking
    fn on_order_update(&self, cb: OrderUpdateCallback) -> CallbackId;
    fn off_order_update(&self, id: CallbackId);

    // Account
    fn get_fees(&self) -> MarketFees;
    fn fees_for(&self, symbol: &str) -> MarketFees;   // a Hyperliquid builder's coin has rates of its own
    fn get_leverage(&self, symbol: &str) -> f64;
    async fn set_leverage(&self, symbol: &str, leverage: f64) -> ExchangeResult<()>;
    async fn get_balance(&self) -> ExchangeResult<f64>;

    // Profit & IDs
    fn calculate_profit(&self, order: &Order) -> ProfitResult;
    fn generate_order_id(&self) -> String;
    fn generate_tp_id(&self, base_order_id: &str) -> String;
    fn generate_sl_id(&self, base_order_id: &str) -> String;
    fn set_log_prefix(&self, _prefix: &str) {}
}
```

## Indicators (`types/indicator.rs`)

A strategy **declares** what it needs; the engine builds, feeds and shares it. Only plain data
crosses the plugin boundary — `IndicatorRequest` in, `IndicatorValue` out — because the
implementations live in `tradectl-indicators` (engine repo) and this crate is the leaf everything
links, so it cannot depend on the engine.

```rust
fn indicators(&self) -> Vec<IndicatorRequest> {
    let fast = IndicatorRequest::new(IndicatorKind::Sma, 20, 60);   // SMA(20) on 1m bars
    vec![fast, fast.lagged(5)]                                       // …and where it was 5 bars ago
}
// then, per event:
let now = ctx.indicator(0)?;        // None while cold — never a meaningless number
let slope = now - ctx.indicator(1)?;
```

Reads come back positionally *and* by request: `ctx.indicator(i)` is the ordinal, `ctx.value_for(&req)`
looks the reading up by what was asked for. Prefer `value_for` in the scalar path — a declaration built
conditionally on params makes index 1 mean different things in different configs, and a read site that
disagrees is neither a compile error nor a panic. Ordinals belong in the batch path, where the grid is
large and the strategy builds the trial→ordinal map once.

`Atr` and `Vwap` read more than the close, so a group holding one stays cold until it has seen bars
carrying real range or volume — a close-only seed reports nothing rather than a confident zero.

Kinds: `Sma`, `Ema`, `Rsi`, `Macd`/`MacdSignal`/`MacdHistogram`,
`BollingerMid`/`Upper`/`Lower`, `Atr`, `Vwap`, `StdDev`. Outputs of one family share an instance,
so asking for a MACD line and its signal computes one MACD. `lag` is a read offset, not a second
indicator — on an SMA it is free, because the shared prefix-sum series already holds the history.

Two properties this shape buys:

- **A sweep pays once, not once per trial.** An indicator is a function of market data and never
  of params, so identical declarations across 191 trials collapse to one instance. A grid *over
  the period* is a different question: `Sma` 10…200 is one prefix-sum ring, `Ema` 10…200 is 191
  recursions. SMA is the only kind with a closed form across periods — everything else depends on
  its own previous value, so period 50 cannot be read out of state built for period 20.
- **A new kind costs no ABI change.** Kinds are values, not fields. Reordering or removing one *does*: discriminants cross the boundary and no `offset_of!` observes them, so that case rides on the hand-bumped `INDICATOR_KIND_REVISION` — the same mechanism as `BATCH_TRAIT_REVISION` for the invisible vtable.
- **A new *source* is not free.** `IndicatorSource` adds a feed method and a routing site in every driver (live, replay, scalar backtest, batch, shadow). That is the multi-repo change the design otherwise avoids.

Warmup is a property of the whole declared set: `IndicatorSet::all_ready` ANDs into the runner's
`can_enter`, gating **new entries only** — exits are never gated — and every trial in a sweep
therefore starts trading on the same bar. See `engine/indicators/` and `engine/core/GATES.md`.

`StrategyContext` implements `Default`, so a test writes
`StrategyContext { book: Some(&t), ..Default::default() }`. Build it by full literal and the next
SDK field breaks your repo — that is exactly what ABI 9's `ma` field did to four strategy repos.

## Profit Functions

Three standalone pure functions (not on a struct):

| Function | Use Case | Key Params |
|----------|----------|------------|
| `calculate_linear_profit` | USDT-margined futures | entry/exit price, qty, leverage, taker/maker fees |
| `calculate_inverse_profit` | Coin-margined futures | + contract_size |
| `calculate_spot_profit` | Spot trades | entry/exit price, qty, fees (no leverage) |

**ProfitResult**: `{ profit: f64, profit_raw: f64, profit_usd: f64, fees: f64 }` — `profit` is leveraged ROI%, `profit_raw` is unleveraged %, `profit_usd` is absolute P&L, `fees` is total fee cost.

## Error System

`ApiErrorKind` is the venue-neutral vocabulary; `Behaviour` is the closed set of
things the runner *does* about a kind. Every predicate is derived from one
exhaustive `ApiErrorKind::behaviour()` — no `_` arm — so adding a kind without
deciding its behaviour does not compile. Silence is orthogonal (a class can hold
both loud and quiet kinds) and has its own exhaustive `is_silent()`, for the same
reason. Coverage design: `engine/exchange/ERROR-COVERAGE-PLAN.md`.

| Behaviour | Kinds | Runner mechanism |
|---|---|---|
| `Success` | AlreadyApplied | the caller's goal already holds — not an error |
| `Retry` | ServerBusy, Network, RateLimited | bounded retry with backoff; same clientOrderId |
| `Reconcile` | AmbiguousOutcome, CancelReplacePartial, CancelReplaceFailed, PositionNotSufficient | read the order back before deciding |
| `Rate` | TooManyOrders, IpBanned, MaxOpenOrders | `ApiLimitTracker` / ban-duration pause. **MaxOpenOrders is the exception** — a full book has no window to wait out, so it gets a throttled alert and nothing else |
| `Amend` | ModifyLimitExceeded | cancel + place fresh |
| `Bug` | PrecisionError, QuantityExceeded, MinNotional, MaxPositionExceeded, InvalidRequest, NoDepth | 3-in-60s breaker → stop strategy |
| `Resource` | InsufficientMargin | cancel entry + 60s pause; second strike stops |
| `Gate` | AccountRestricted, SymbolRestricted, SymbolNotTrading | entries refused locally, exits keep flowing; a trading halt is a pause, not a delisting |
| `Symbol` | SymbolClosed | stop that symbol's task |
| `Account` | Unauthorized, PositionModeMismatch | stop the bot |
| `Auth` | AuthRejected | breaker → stop strategy, siblings live |
| `Benign` | OrderNotFound, TriggerImmediate, ReduceOnlyRejected, SamePrice, DuplicateOrderId | release the slot, no alert |
| `Health` | ClockSkew, ListenKeyDead, LeverageRejected | repair the subsystem; never touches order flow |
| `Unknown` | Unknown, ParseError | never retried; throttled alert + breaker credit on order paths |

Derived predicates: `is_retryable()` = `Retry`, `is_recoverable()` = `Resource`,
`is_account_fatal()` = `Account`, `is_symbol_fatal()` = `Symbol`,
`is_persistent()` = `Bug | Auth`, `is_modify_limit_exceeded()` = `Amend`.
`fatal_reason()` returns `Some` exactly for `Account | Symbol`, so it can never
disagree with `is_fatal()`.

`ExchangeApiError::unclassified(status, body, endpoint)` parses an error body from a venue whose code space is not mapped: it reports the code and message and always yields `Unknown`. Venues that know their own numbers classify beside their adapter (`binance::parse_binance_error`, `okx::parse_okx_error`, `bybit::parse_bybit_error`) — the SDK owns the kinds and predicates, never a venue's codes.

Three more constructors, for errors that never pass through a response parser:

| Constructor | For | Kind |
|---|---|---|
| `rejected(code, msg, endpoint)` | a rejection the venue reports inside an HTTP **200** — OKX `sCode`, HTX/Bitget envelope `code`, Hyperliquid `error`. The transport layer sees success, so the error parser never runs | `Unknown` |
| `local(msg, endpoint)` | the adapter could not build the request: missing `PairInfo`, unknown asset index, absent leverage bracket. No venue involved | `InvalidRequest` (persistent) |
| `network` / `parse` | transport failure, and a body that would not deserialize | `Network` / `ParseError` |

**Every error an adapter returns must be an `ExchangeApiError`.** `ExchangeError` is `Box<dyn Error>`, so `format!("...").into()` compiles — and the runner's `classify_err` is a downcast, so such an error reaches *no* mechanism: not a kind, not the `Unknown` policy, not the persistent-error breaker. `engine/exchange/tests/error_classification.rs` walks the venue tree and fails on that shape, covering new adapter directories automatically.

## Config Types

**BotConfig** (top-level, serde `camelCase`):
```rust
pub struct BotConfig {
    pub telegram: Option<TelegramConfig>,      // bot_token, chat_id, send_interval
    pub api: ApiConfig,                        // provider, key, secret, ws, wallet_address, private_key, passphrase, autoAdjustLeverage, hedgeMode, entryBudget, leverage (N | "max", Binance, Bybit and Hyperliquid — validate_leverage), marginMode ("cross" | "isolated", Binance futures — validate_margin_mode)
    pub limits: Option<LimitsConfig>,          // max_loss_limit
    pub db: Option<DbConfig>,                  // path
    pub log: Option<LogConfig>,                // path, mode, level
    pub monitor: Option<MonitorConfig>,        // host (0.0.0.0), port (9100)
    pub paper: Option<PaperSettings>,          // latency_ms, jitter_ms
    pub strats: Vec<StratEntry>,               // name, type, marketType, isEmulator, pairs, params, direction, shadow, promotion, trigger, pairSelector, ml (in params: types/ml.rs MlConfig, StratEntry::ml())
    // NOTE: autoAdjustLeverage lives on ApiConfig (api.autoAdjustLeverage), NOT here.
    pub mcp: Option<McpConfig>,                // enabled, host (127.0.0.1), port (9101)
    pub ai: Option<AiConfig>,                  // provider (anthropic/openai/ollama), model, api_key_env, telegram_agent
    pub strategy_docs: HashMap<String, String>,// loaded from STRATEGY.md files (skip serialization)
}
```

**ApiConfig.provider** values: `Binance`, `Bybit`, `OKX`, `Hyperliquid`, `HTX`, `Gate`, `Bitget`.

**`check_run_config(&BotConfig) -> Vec<String>`** (`types/config.rs`): the rules a config must meet to run (`VALID_PROVIDERS` = Binance/Bybit/Hyperliquid, `VALID_MARKET_TYPES` = LINEAR/INVERSE, on Bybit `BYBIT_ENVS` for `api.env`, live credentials, name/type, pairs, hedge mode, `validate_leverage`, and for Hyperliquid the network name, linear or paper-only spot longs, no hedge mode and one direction per coin among the live strategies). Reads enabled entries only; no strategy at all passes (skeleton bot). The CLI run/reload and the bot's import must both call it, so a config one accepts the other never refuses.
## BotState

Shared state for MCP/AI access to live runner data. RwLock-based for concurrent reads.

- **Snapshots**: PositionSnapshot, FillSnapshot, TickerSnapshot, BotMeta, OrdersSnapshot, ShadowSummarySnapshot
- **Trait APIs**: PromotionStoreApi, SessionStoreApi, StrategyControlApi
- **Computed insights**: get_performance_summary, get_risk_assessment, get_symbol_comparison

## Build & Test

```bash
cargo build                           # default (no features)
cargo build --features monitor        # with WebSocket server
cargo build --features runner         # with CLI dispatch
cargo build --features "monitor,runner"
cargo test                            # ~36 tests (profit, errors, types)
```

## Behavioral Edge Cases

### Profit Calculation

| When X happens... | Y happens | Why it matters |
|---|---|---|
| `quantity = 0.0` | Returns `ProfitResult::default()` (all zeros). Linear logs warning, others silent | Zero trades are silently skipped |
| `entry_price <= 0.0` or `exit_price <= 0.0` | Returns zeros. Inverse logs warning | Silent return hides data corruption |
| `leverage = 0.0` | Logs warning, returns zeros. Would otherwise cause `margin = notional / 0 = infinity` | Defensive guard — should never occur in live |
| Fees exceed gross profit | `net_pnl = gross - fees` goes negative. Winning trade becomes loser. No special handling | Critical for micro-edge strategies where fees dominate |
| `actual_fees = Some(0.0)` supplied | Uses exact value, ignores fee rates entirely. `total_fees = 0.0` | Allows exchange-reported fees to override estimates (rebates, VIP tiers) |

### Error Classification

| When X happens... | Y happens | Why it matters |
|---|---|---|
| Exchange returns unknown error code (e.g., -9999) | `ApiErrorKind::Unknown`, whatever the message says. The message-keyword fallback was removed — it let an unmapped code reach a kind, and the runner behaviour behind it, on a substring match | A code that needs handling gets a row in its venue's table. There is no fallback; the only message reads left are two per-code discriminators (Binance `-1003` at HTTP 418, Spot `-2010`), each confined to the row that declares it |
| HTTP 5xx without JSON body | `serde_json::from_str()` fails. Creates Unknown error with `code = -(http_status)` | Network/exchange outages don't crash the parser |
| HTTP 418 + message contains "banned" | `ApiErrorKind::IpBanned`. `is_silent()=true` (no Telegram). `is_retryable()=false` | IP bans are persistent. Retrying makes it worse |
| HTTP 429 vs HTTP 418 with same error code | 429 → `RateLimited` (retryable). 418 → `IpBanned` (not retryable). **HTTP status is the differentiator** | Same error code can mean different things depending on HTTP status |
| Message contains "balance" but code is unrecognized | `Unknown` — no cancel, no pause. Binance's balance/margin codes (-2018/-2019/-2028) are mapped explicitly instead | A venue variation that needs `InsufficientMargin` must be added to that venue's table, where it is reviewable |

### BotState

| When X happens... | Y happens | Why it matters |
|---|---|---|
| Read state before any updates (e.g., `get_positions()` at startup) | Returns empty collections. All RwLocks initialized to empty HashMap/Vec | No errors — gracefully returns empty |
| Position exists but no ticker received yet | Risk assessment uses `avg_entry` as `current_price` fallback. Distance-to-TP/SL shows nonsense values | Early in session, risk numbers are unreliable |
| `balance = 0.0` during risk calculation | `total_unrealized_pnl_pct` clamped to 0.0 (guards against `pnl / 0.0 = infinity`) | Bankruptcy state doesn't crash calculations |
| More than 200 fills recorded | Ring buffer pops oldest (FIFO). Only last 200 retained (`RECENT_FILLS_CAP`) | Memory bounded. Historical performance is partial |
| Only entry fills, no exits yet | `PerformanceSummary` filters for `position_closed && profit_usd.is_some()`. Returns all zeros | Open positions don't contribute to performance metrics |

### Params

| When X happens... | Y happens | Why it matters |
|---|---|---|
| `.get("missing_key", 5.0)` | Returns default `5.0` silently | No error. Strategy must know its defaults |
| `.require("missing_key")` | **Panics** with "missing required param: missing_key" | `.get()` is silent, `.require()` crashes. Choose carefully |
| Float used as boolean (e.g., `get("flag", 0.0) == 1.0`) | No type coercion. `0.5` is neither true nor false | Direction stored as 0.0/1.0. Ambiguous intermediate values possible |

### TestExchange

| When X happens... | Y happens | Why it matters |
|---|---|---|
| Market order placed before `set_book_ticker()` | Returns Error: "no fill price for market order on SYMBOL — call set_book_ticker first" | Helpful error, but easy to forget in tests |
| Limit order placed, price never reaches it | Status remains `New` forever. **Does NOT auto-fill** — must call `fill_order()` manually | Unlike backtest engine. TestExchange is minimal, not a simulator |
| `fetch_klines()` or `fetch_24hr_stats()` called | Returns `Ok(vec![])` — stubs with no data | TestExchange is for order lifecycle testing only |

## Gotchas

- **ABI version must match** between SDK and strategy. Bump `STRATEGY_ABI_VERSION` on any breaking change to Strategy/Action/FillEvent/StrategyPlugin — and bump `BATCH_TRAIT_REVISION` too when `BatchStrategy` gains or loses a method, defaulted or not.
- **Never add a `StrategyContext` field without checking `Default` covers it.** The struct is built by literal in strategy test fixtures; `Default` is what keeps a new field from breaking every strategy repo. **Gate-shaped fields must default to the refusing value** — `can_enter` defaults to `false`, so a field someone forgets to populate blocks entries instead of waving them through. `Default` is for test and plugin fixtures only: the engine's own construction sites stay exhaustive literals, because that is the only thing forcing the runner to consider a new field.
- **`IndicatorValue::COLD` is NaN, not zero.** A strategy that skips the `ready` check and writes `price > ma` compares against the raw value; against `0.0` every price is above a cold average and the filter admits everything. Every comparison against NaN is false, so the same bug refuses to trade instead.
- **StrategyPlugin is `#[repr(C)]`** — never add non-FFI-safe fields.
- **Strategy is `Send` but not `Sync`** — single-threaded per-symbol event loop. MarketAdapter is `Send + Sync` (shared via Arc).
- **`&self` on MarketAdapter** means implementations must use interior mutability (Mutex/RwLock) for mutable state.
- **Profit functions return zeroes** for invalid inputs (leverage <= 0, qty <= 0) — no panics, no errors.
- **TickerEvent/TradeEvent are `#[repr(C)]`** — used in zero-copy mmap binary format. Don't change field layout.
- **ExitOrder.delay_ms** — SL is typically delayed 3000ms after entry fill to avoid immediate trigger on volatile fills.
- **compute_score returns NEG_INFINITY** when trade_count == 0.
