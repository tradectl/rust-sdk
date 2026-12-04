//! Shared runner utilities — logging, order ID generation, position tracking.

use crate::strategy::PositionInfo;
use crate::types::Side;

// ── Logging setup ───────────────────────────────────────────────────

use once_cell::sync::OnceCell;
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::EnvFilter;
use tracing_subscriber::fmt::{self, format::Writer, FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::prelude::*;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;
use tracing_subscriber::Registry;

/// Custom formatter: `<ts> [LEVEL] <message>`. Timestamp comes from the
/// runner's WS event clock when set (replay walks historical events and
/// wall-clock would lie); falls back to wall-clock for live mode before
/// any event has arrived. One ts per line, prepended once here — call
/// sites must not re-stamp.
struct BracketedLevel;

impl<S, N> FormatEvent<S, N> for BracketedLevel
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> std::fmt::Result {
        let data_ms = DATA_TIMESTAMP_MS.load(Ordering::Relaxed);
        let ts = if data_ms > 0 {
            format_data_ts()
        } else {
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
        };
        write!(writer, "{ts} [{}] ", event.metadata().level())?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

/// Held for the lifetime of the process so the non-blocking writer's
/// background thread keeps draining log records until shutdown.
static LOG_GUARDS: OnceCell<Mutex<Vec<WorkerGuard>>> = OnceCell::new();
static JANITOR: OnceCell<crate::logging::LogJanitor> = OnceCell::new();
static LOG_INIT: std::sync::Once = std::sync::Once::new();

/// Where the file appender was actually built, set once on its success arm.
static RESOLVED_LOG_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The appender's dropped-line counter, from the same place.
static LOG_DROPPED: std::sync::OnceLock<tracing_appender::non_blocking::ErrorCounter> =
    std::sync::OnceLock::new();

/// The directory the log appender is writing to, or `None` when file logging is
/// off (`retentionDays == 0`) or the appender failed to build. The disk guard
/// watches this filesystem; a `None` means it is not watched at all, and the
/// startup line says so.
pub fn resolved_log_dir() -> Option<PathBuf> {
    RESOLVED_LOG_DIR.get().cloned()
}

/// How many log lines the appender has dropped because the filesystem could not
/// keep up. Feeds no line — a `/status` diagnostic and a log line only.
pub fn log_lines_dropped() -> Option<usize> {
    LOG_DROPPED.get().map(|c| c.dropped_lines())
}

/// Optional extra layer installed by callers (e.g. `tradectl-core` with
/// `feature="api"`) before `setup_logging` runs. Consumed once by
/// `init_inner`. Stored as a `Box<dyn Any>` so the SDK itself does not
/// depend on concrete layer types — the caller downcasts it internally.
///
/// In practice the value is a
/// `Box<dyn tracing_subscriber::Layer<Registry> + Send + Sync>`.
static EXTRA_LAYER: Mutex<Option<Box<dyn Layer<Registry> + Send + Sync>>> =
    Mutex::new(None);

/// Register an additional tracing layer to be included in the subscriber
/// built by the next `setup_logging` call. Must be called **before**
/// `setup_logging` (i.e. before the runner's `LOG_INIT` guard fires).
///
/// Idempotent in the sense that a second call overwrites the previous layer
/// (only one extra layer is supported). If `setup_logging` has already run,
/// this is a no-op — the layer will not be installed.
pub fn register_extra_layer(layer: Box<dyn Layer<Registry> + Send + Sync>) {
    if let Ok(mut guard) = EXTRA_LAYER.lock() {
        *guard = Some(layer);
    }
}

/// Initialise structured logging with both stderr and file outputs.
///
/// `name` is the per-bot identifier used in the log path:
/// files land at `<base>/<sanitized>/<sanitized>.YYYY-MM-DD.log`.
/// Pass the config-file stem (e.g. `bn-session-config`) so daemon and
/// foreground runs share the same file. The name is sanitized before use
/// as a path component — see [`sanitize_bot_name`].
///
/// This is the default for live and daemon runs. Replay paths that must
/// keep stderr quiet (so the harness can diff log files) should call
/// [`setup_logging_file_only`] instead.
pub fn setup_logging(name: &str, config: &Option<crate::types::config::LogConfig>) {
    LOG_INIT.call_once(|| init_inner(name, config, true));
}

/// Initialise structured logging with file output only — no stderr layer.
///
/// Use this for replay runs where the test harness diffs the rotating log
/// file against a baseline and any incidental stderr output would flood
/// the terminal (e.g. `make replay-check`). Live and daemon runs should
/// keep using [`setup_logging`].
///
/// Shares the same once-init guard as [`setup_logging`], so the first
/// call wins per process.
pub fn setup_logging_file_only(name: &str, config: &Option<crate::types::config::LogConfig>) {
    LOG_INIT.call_once(|| init_inner(name, config, false));
}

/// Set by [`suppress_console_logging`] on a detached child.
static CONSOLE_LOGGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Leave the stderr layer out of the logger this process is about to build.
///
/// The CLI calls it on the child it detaches, whose fd 2 is an append-only
/// file (`<bot>.stderr.log`) that nothing rotates, rather than a terminal.
/// A process-local switch and not an environment variable on purpose: that
/// is inherited, and `Environment=` in a unit file or an export in a shell
/// profile would silence the journal of a bot running in the FOREGROUND,
/// which is how systemd and `docker run` run one. Call before
/// [`setup_logging`]; after it, the logger is already built and this does
/// nothing.
pub fn suppress_console_logging() {
    CONSOLE_LOGGING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the stderr layer goes in: the caller's own choice, this process's
/// switch, and the one case that overrides both — no file layer was built, so
/// stderr is the only place a line can go. A daemon then writes to its
/// unrotated capture file, which beats writing nowhere: the states that reach
/// it (an unwritable log directory, `retentionDays: 0`) are rare and are
/// exactly when a log is wanted. `console: false` is [`setup_logging_file_only`]
/// asking for silence — replay diffs its log file — and is never overridden.
fn want_console(console: bool, suppressed: bool, has_file_layer: bool) -> bool {
    console && (!suppressed || !has_file_layer)
}

fn init_inner(name: &str, config: &Option<crate::types::config::LogConfig>, console: bool) {
    let safe_name = sanitize_bot_name(name);

    let (level, base_path, retention_days) = match config {
        Some(cfg) => (
            cfg.level.as_str(),
            cfg.path.clone(),
            cfg.retention_days,
        ),
        None => ("info", None, 30),
    };

    // EnvFilter: RUST_LOG overrides config when set.
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(level));

    // Custom event formatter: `<ts> [LEVEL] <message>`. Drops tracing's
    // default span/target prefix. See `BracketedLevel` for ts semantics.
    fn make_layer<W>(writer: W) -> Box<dyn Layer<Registry> + Send + Sync>
    where
        W: for<'a> tracing_subscriber::fmt::MakeWriter<'a> + Send + Sync + 'static,
    {
        fmt::layer()
            .with_ansi(false)
            .with_writer(writer)
            .event_format(BracketedLevel)
            .boxed()
    }

    let mut guards: Vec<WorkerGuard> = Vec::new();
    let mut layers: Vec<Box<dyn Layer<Registry> + Send + Sync>> = Vec::new();
    // The file layer goes in first, so the stderr decision below can see
    // whether anything else is carrying the log.
    let mut has_file_layer = false;

    if retention_days > 0 {
        let dir = resolve_log_dir(base_path.as_deref(), &safe_name);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("setup_logging: failed to create {}: {e}", dir.display());
        }

        // `<dir>/<safe_name>.YYYY-MM-DD.log` — explicit suffix so the janitor
        // and `tradectl logs` parsers can locate the files unambiguously.
        let appender_result = RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix(&safe_name)
            .filename_suffix("log")
            .build(&dir);

        match appender_result {
            Ok(appender) => {
                let (non_blocking, guard) = tracing_appender::non_blocking(appender);
                // The directory the appender ACTUALLY resolved, recorded on the
                // success arm where it was built.
                //
                // Not `config.log.path`, and not `current_log_file`, which is a
                // pure function of the config it is handed: `setup_logging` is a
                // process-level `call_once`, so an in-process respawn keeps the
                // path resolved on the FIRST run while anything rebuilt from the
                // current config would name a directory nothing writes to. A
                // disk guard armed against that filesystem watches the wrong
                // volume for the life of the process.
                let _ = RESOLVED_LOG_DIR.set(dir.clone());
                // The appender's own backlog counter. It does NOT see a fast
                // ENOSPC — the worker's `write_all` fails immediately and the
                // queue never backs up — it sees a slow or wedged filesystem,
                // which is the stall condition `statvfs` cannot report because
                // `statvfs` is the thing hanging. Diagnostic only: a rising
                // count also means "the bot logged more than the queue holds",
                // which is a log storm on a healthy disk.
                let _ = LOG_DROPPED.set(non_blocking.error_counter());
                guards.push(guard);
                layers.push(make_layer(non_blocking));
                has_file_layer = true;

                // Background gzip + retention sweep.
                let janitor = crate::logging::LogJanitor::spawn(
                    dir,
                    safe_name.clone(),
                    retention_days,
                );
                let _ = JANITOR.set(janitor);
            }
            Err(e) => {
                eprintln!(
                    "setup_logging: failed to build rolling appender in {}: {e}",
                    dir.display()
                );
            }
        }
    }

    // A daemon's stderr is a FILE (`<bot>.stderr.log`), opened by the CLI so
    // that a panic message or an allocator abort — written straight to fd 2 by
    // the Rust runtime — is not lost. It is not a console, and the janitor
    // does not rotate, compress or prune it: a stderr layer there wrote a
    // second, permanent copy of every line, 1.6 GB of it in under three hours
    // on 2026-09-17. Foreground runs still get their console.
    if want_console(
        console,
        !CONSOLE_LOGGING.load(std::sync::atomic::Ordering::Relaxed),
        has_file_layer,
    ) {
        layers.push(make_layer(std::io::stderr));
    }

    // Consume any extra layer registered before setup_logging was called
    // (e.g. the log-capture layer wired by tradectl-core's bot-api feature).
    if let Ok(mut guard) = EXTRA_LAYER.lock() {
        if let Some(extra) = guard.take() {
            layers.push(extra);
        }
    }

    tracing_subscriber::registry()
        .with(layers)
        .with(env_filter)
        .init();

    let _ = LOG_GUARDS.set(Mutex::new(guards));

    // Bridge `log` facade calls into tracing so existing log::info!() calls
    // route through the same subscribers.
    let _ = tracing_log::LogTracer::init();

    install_panic_hook();
}

/// Replace any character that could escape the log directory or produce a
/// confusing filename with an underscore. Keeps the result non-empty.
///
/// Path separators (`/`, `\`) and the parent reference (`..`) become `_`,
/// as do control characters and whitespace. An empty or all-rejected
/// input falls back to `"bot"`.
pub fn sanitize_bot_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "bot".to_string();
    }

    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let ok = !ch.is_control()
            && !ch.is_whitespace()
            && !matches!(ch, '/' | '\\' | ':' | '\0');
        out.push(if ok { ch } else { '_' });
    }

    // Collapse `..` runs that survived as literal dots, then collapse
    // resulting `_` runs to a single `_` so a name like `../evil` ends up
    // `_evil` rather than `__evil`.
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }

    if out.is_empty() || out == "_" {
        return "bot".to_string();
    }
    out
}

/// Path to today's log file, mirroring what `setup_logging` writes via
/// `tracing_appender::rolling::Rotation::DAILY`. Honours `LogConfig.path`,
/// falls back to `~/.tradectl/bot/<safe_name>/logs/`. Returns `None` when
/// `retention_days == 0` (file logging disabled).
///
/// Used by the CLI to point users at the actual log file on daemon start.
pub fn current_log_file(
    name: &str,
    config: &Option<crate::types::config::LogConfig>,
) -> Option<PathBuf> {
    let retention = config.as_ref().map(|c| c.retention_days).unwrap_or(30);
    if retention == 0 {
        return None;
    }
    let safe_name = sanitize_bot_name(name);
    let base = config.as_ref().and_then(|c| c.path.as_deref());
    let dir = resolve_log_dir(base, &safe_name);
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    Some(dir.join(format!("{safe_name}.{today}.log")))
}

/// An explicit `log.path` is a root shared by bots: `<path>/<bot>/`. Without
/// one, logs live in the bot's own folder: `~/.tradectl/bot/<bot>/logs/`.
fn resolve_log_dir(base: Option<&str>, sanitized_name: &str) -> PathBuf {
    match base {
        Some(p) if !p.is_empty() => PathBuf::from(p).join(sanitized_name),
        _ => crate::paths::bot_logs_dir(sanitized_name),
    }
}

/// Route panics through `tracing::error!` so they survive daemon mode
/// (where stdout is dropped and stderr is a capture file the app log does
/// not share) and end up in the rotating log file alongside the rest of the
/// bot output.
fn install_panic_hook() {
    static HOOK_INSTALLED: std::sync::Once = std::sync::Once::new();
    HOOK_INSTALLED.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            tracing::error!(target: "panic", "panic at {location}: {payload}");
            // Still call the default hook so terminal/foreground users see
            // the standard backtrace; a daemon's goes to `<bot>.stderr.log`,
            // which is the whole reason that file is opened.
            default(info);
        }));
    });
}

/// Shorthand: console-only logging at info level under the name "tradectl".
pub fn init_logging() {
    setup_logging("tradectl", &None);
}


// ── Order ID ────────────────────────────────────────────────────────

/// Generate order ID matching production format: `p{timestamp_ms}{seq:04}`.
pub fn gen_order_id(timestamp_ms: u64, seq: &mut u64) -> String {
    *seq += 1;
    format!("p{}{:04}", timestamp_ms, *seq)
}

use std::sync::atomic::{AtomicU64, Ordering};

/// Global WS event timestamp (ms). Updated by the runner on every event.
/// `log_order` reads this so order log lines carry the WS-event time
/// (deterministic in replay; falls back to wall-clock only before any
/// event has arrived in live).
static DATA_TIMESTAMP_MS: AtomicU64 = AtomicU64::new(0);

/// Set the current data timestamp (called by the runner on every event).
pub fn set_data_timestamp(ms: u64) {
    DATA_TIMESTAMP_MS.store(ms, Ordering::Relaxed);
}

/// Format the global WS-event timestamp as RFC3339 with millisecond
/// precision (e.g. `2025-01-12T10:30:45.123Z`) — matches the resolution
/// of the source data, no fake-zero padding.
pub fn format_data_ts() -> String {
    let ms = DATA_TIMESTAMP_MS.load(Ordering::Relaxed);
    if ms == 0 { return String::new(); }
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    chrono::DateTime::from_timestamp(secs, nanos)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| format!("{}ms", ms))
}

// ── Price formatting ────────────────────────────────────────────────

/// Truncate (not round) a float to 5 decimal places for display.
/// Trailing zeros stripped but keeps at least 2 decimals:
/// `108880.38000` → `108880.38`, `94151.50000` → `94151.50`.
pub fn trunc5(v: f64) -> String {
    let units = (v.abs() * 100_000.0).trunc() as u64;
    let whole = units / 100_000;
    let frac = units % 100_000;
    let raw = if v < 0.0 && units > 0 {
        format!("-{}.{:05}", whole, frac)
    } else {
        format!("{}.{:05}", whole, frac)
    };
    // Keep at least 2 decimal places (trim only positions 3-5)
    let (head, tail) = raw.split_at(raw.len() - 3);
    format!("{}{}", head, tail.trim_end_matches('0'))
}

// ── Shared log functions ────────────────────────────────────────────
//
// Both the LoggingAdapter and paper runner call these so that the
// format is defined once.

/// Core order log: `[cid][name/symbol] message`. The leading timestamp
/// is added by the global formatter (WS-event time in replay, wall-clock
/// otherwise) — emitting one here would double-stamp the line.
pub fn log_order(cid: &str, name: &str, symbol: &str, msg: impl std::fmt::Display) {
    log_order_at(log::Level::Info, cid, name, symbol, msg);
}

/// [`log_order`] at a chosen level. Paper strategies log their order lines at
/// DEBUG, so the Lab's log strip (INFO and above) shows live orders only.
pub fn log_order_at(level: log::Level, cid: &str, name: &str, symbol: &str, msg: impl std::fmt::Display) {
    log::log!(level, "[{}][{}/{}] {}", cid, name, symbol, msg);
}

/// Whether [`log_order_at`] at `level` writes anything: asked of this
/// module's target, the one its lines carry, so a per-target filter is read
/// as it applies to them. Lets a caller skip building a line nobody reads.
pub fn order_log_enabled(level: log::Level) -> bool {
    log::log_enabled!(level)
}

/// Telegram-mirror log: `[TG] message`. Strips Telegram-Markdown `\_`
/// escapes from the body — the on-wire Telegram message keeps them; only
/// the human-facing log shows the unescaped form.
pub fn log_tg(msg: impl AsRef<str>) {
    let display = msg.as_ref().replace("\\_", "_");
    log::info!("[TG] {}", display);
}

/// `[cid][name/symbol][Xms] placed SIDE TYPE qty …`
///
/// Eight arguments because the line has eight fields. Grouping them into a
/// struct would move the argument list to the call site without shortening it,
/// and this is a public helper the engine calls from ~40 places.
#[allow(clippy::too_many_arguments)]
pub fn log_placed(
    cid: &str, name: &str, symbol: &str,
    side: &str, order_type: &str,
    qty: impl std::fmt::Display, price_str: &str,
    elapsed_ms: u128,
) {
    log_placed_at(log::Level::Info, cid, name, symbol, side, order_type, qty, price_str, elapsed_ms);
}

/// [`log_placed`] at a chosen level (see [`log_order_at`]).
#[allow(clippy::too_many_arguments)]
pub fn log_placed_at(
    level: log::Level,
    cid: &str, name: &str, symbol: &str,
    side: &str, order_type: &str,
    qty: impl std::fmt::Display, price_str: &str,
    elapsed_ms: u128,
) {
    log_order_at(level, cid, name, symbol, format_args!(
        "[{}ms] placed {} {} {}{}", elapsed_ms, side, order_type, qty, price_str
    ));
}

/// `[cid][name/symbol] filled: SIDE qty @ price`
pub fn log_filled(
    cid: &str, name: &str, symbol: &str,
    side: &str, qty: impl std::fmt::Display, price: f64,
) {
    log_order(cid, name, symbol, format_args!(
        "filled: {} {} @ {}", side, qty, trunc5(price)
    ));
}

/// `[cid][name/symbol][Xms] edited: price -> X, qty Y`
///
/// Emitted at **debug** (not info) on purpose: edit confirmations fire on every
/// re-quote and flooded the Lab logs strip. bot-api captures INFO+ only, so
/// this drops out of the live feed while staying in the debug file log. It does
/// NOT route through `log_order` (which is info) for that reason.
pub fn log_edited(
    cid: &str, name: &str, symbol: &str,
    price: f64, qty_str: &str,
    elapsed_ms: u128,
) {
    log::debug!(
        "[{}][{}/{}] [{}ms] edited: price -> {}{}",
        cid, name, symbol, elapsed_ms, trunc5(price), qty_str
    );
}

/// `[cid][name/symbol][Xms] canceled`
pub fn log_canceled(cid: &str, name: &str, symbol: &str, elapsed_ms: u128) {
    log_canceled_at(log::Level::Info, cid, name, symbol, elapsed_ms);
}

/// [`log_canceled`] at a chosen level (see [`log_order_at`]).
pub fn log_canceled_at(level: log::Level, cid: &str, name: &str, symbol: &str, elapsed_ms: u128) {
    log_order_at(level, cid, name, symbol, format_args!("[{}ms] canceled", elapsed_ms));
}

/// `[cid][name/symbol] processing KIND order update: status=STATUS`
///
/// DEBUG, not INFO like the rest of this family: the venue sends one update per
/// state an order passes through, so at INFO a busy bot's log is mostly `New`
/// lines and the ones that say something *happened* are buried. Set
/// `log.level: "debug"` to get them back — note the Lab's log strip never shows
/// them, it only carries INFO and above.
pub fn log_processing(
    cid: &str, name: &str, symbol: &str,
    kind: &str, status: &str,
) {
    log::debug!(
        "[{}][{}/{}] processing {} order update: status={}",
        cid, name, symbol, kind, status
    );
}

/// `[cid][name/symbol] SL scheduled in Xs`
pub fn log_sl_scheduled(cid: &str, name: &str, symbol: &str, delay_secs: u64) {
    log_order(cid, name, symbol, format_args!("SL scheduled in {}s", delay_secs));
}

/// `[cid][name/symbol] SL placed @ price`
pub fn log_sl_placed(cid: &str, name: &str, symbol: &str, price: f64) {
    log_order(cid, name, symbol, format_args!("SL placed @ {}", trunc5(price)));
}

/// `[name] starting (mode, pairs: ...)`
pub fn log_startup(name: &str, mode: &str, pairs: &[String]) {
    log::info!("[{}] starting ({}, pairs: {})", name, mode, pairs.join(", "));
}

/// `PROVIDER ws connected, balance: X, pairs: ...`
pub fn log_connected(provider: &str, balance: f64, pairs: &str) {
    log::info!("{} ws connected, balance: {:.2}, pairs: {}", provider, balance, pairs);
}

/// `monitor WS listening on HOST:PORT`
pub fn log_monitor(host: &str, port: u16) {
    log::info!("monitor WS listening on {}:{}", host, port);
}

// ── Position tracking ───────────────────────────────────────────────

/// Build a single PositionInfo from accumulated position state.
pub fn build_position_info(
    side: Side,
    avg_entry: f64,
    quantity: f64,
    total_entered: f64,
    entry_count: usize,
    last_entry_price: f64,
) -> PositionInfo {
    PositionInfo {
        side,
        avg_entry,
        quantity,
        total_entered,
        entry_count,
        last_entry_price,
    }
}

#[cfg(test)]
mod logging_tests {
    use super::*;

    #[test]
    fn resolve_log_dir_uses_default_when_path_empty() {
        let p = resolve_log_dir(Some(""), "mybot");
        assert!(p.ends_with("bot/mybot/logs"), "got {}", p.display());
    }

    #[test]
    fn resolve_log_dir_uses_default_when_path_none() {
        let p = resolve_log_dir(None, "mybot");
        assert!(p.ends_with("bot/mybot/logs"), "got {}", p.display());
    }

    #[test]
    fn resolve_log_dir_honours_custom_base() {
        let p = resolve_log_dir(Some("/var/log/tradectl/x"), "mybot");
        assert_eq!(p, std::path::PathBuf::from("/var/log/tradectl/x/mybot"));
    }

    #[test]
    fn current_log_file_uses_custom_path_and_dated_suffix() {
        let cfg = Some(crate::types::config::LogConfig {
            path: Some("/var/log/tradectl/x".to_string()),
            level: "info".to_string(),
            retention_days: 30,
            no_timestamp: false,
        });
        let p = current_log_file("mybot", &cfg).expect("file path");
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let expected =
            std::path::PathBuf::from(format!("/var/log/tradectl/x/mybot/mybot.{today}.log"));
        assert_eq!(p, expected);
    }

    #[test]
    fn current_log_file_returns_none_when_retention_zero() {
        let cfg = Some(crate::types::config::LogConfig {
            path: None,
            level: "info".to_string(),
            retention_days: 0,
            no_timestamp: false,
        });
        assert!(current_log_file("mybot", &cfg).is_none());
    }

    #[test]
    fn current_log_file_defaults_when_config_none() {
        let p = current_log_file("mybot", &None).expect("file path");
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let leaf = format!("bot/mybot/logs/mybot.{today}.log");
        assert!(p.ends_with(&leaf), "got {}", p.display());
    }

    #[test]
    fn default_log_dir_prefers_tradectl_home_env() {
        // Save and restore HOME / TRADECTL_HOME to avoid polluting other tests.
        let prev_home = std::env::var("HOME").ok();
        let prev_th = std::env::var("TRADECTL_HOME").ok();

        std::env::set_var("HOME", "/should-be-ignored");
        std::env::set_var("TRADECTL_HOME", "/tmp/tradectl-home-test");

        let dir = resolve_log_dir(None, "mybot");
        assert_eq!(dir, std::path::PathBuf::from("/tmp/tradectl-home-test/.tradectl/bot/mybot/logs"));

        // restore
        match prev_home { Some(v) => std::env::set_var("HOME", v), None => std::env::remove_var("HOME") }
        match prev_th { Some(v) => std::env::set_var("TRADECTL_HOME", v), None => std::env::remove_var("TRADECTL_HOME") }
    }

    #[test]
    fn sanitize_passes_normal_names() {
        assert_eq!(sanitize_bot_name("bncm03L"), "bncm03L");
        assert_eq!(sanitize_bot_name("bn-session-config"), "bn-session-config");
        assert_eq!(sanitize_bot_name("bot.with.dots"), "bot.with.dots");
    }

    #[test]
    fn sanitize_rejects_path_separators() {
        assert_eq!(sanitize_bot_name("../evil"), "_evil");
        assert_eq!(sanitize_bot_name("a/b"), "a_b");
        assert_eq!(sanitize_bot_name("a\\b"), "a_b");
        assert_eq!(sanitize_bot_name(".."), "bot");
        assert_eq!(sanitize_bot_name("."), "bot");
    }

    #[test]
    fn sanitize_rejects_whitespace_and_control() {
        assert_eq!(sanitize_bot_name("my bot"), "my_bot");
        assert_eq!(sanitize_bot_name("a\tb"), "a_b");
        assert_eq!(sanitize_bot_name("a\nb"), "a_b");
        assert_eq!(sanitize_bot_name("a\0b"), "a_b");
    }

    #[test]
    fn sanitize_falls_back_to_bot_for_empty() {
        assert_eq!(sanitize_bot_name(""), "bot");
        assert_eq!(sanitize_bot_name("   "), "bot");
    }

    /// The stderr layer's three inputs. `init_inner` builds a subscriber
    /// behind a process-wide `Once`, so the decision is tested here and the
    /// wiring is tested by the CLI's daemon test.
    #[test]
    fn a_daemon_keeps_its_console_only_when_nothing_else_holds_the_log() {
        // Foreground: console, whatever the file layer did.
        assert!(want_console(true, false, true));
        assert!(want_console(true, false, false));
        // A daemon's stderr is its unrotated capture file: no second copy.
        assert!(!want_console(true, true, true));
        // …unless the file layer is missing (unwritable log dir,
        // `retentionDays: 0`), when that file is the only place left.
        assert!(want_console(true, true, false));
        // `setup_logging_file_only` asks for silence and gets it: replay
        // diffs its log file against a baseline.
        assert!(!want_console(false, false, false));
        assert!(!want_console(false, true, false));
    }
}
