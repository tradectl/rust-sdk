//! Runtime configuration types for bot config files (e.g. `config.json`).
//!
//! Shared across live runner, paper runner, and CLI.

use std::collections::HashMap;

fn default_true() -> bool { true }
use super::enums::Side;

/// Top-level bot configuration.
///
/// `Default` is the empty document — every block absent, no strategies. It
/// exists so a caller that wants exactly that (`tradectl auth` writing a fresh
/// config file) does not spell out a field list that goes stale every time a
/// block is added. Construction sites that make real decisions should stay
/// exhaustive literals, so a new block has to be considered there.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotConfig {
    /// Display label only. The bot's identity — settings persistence,
    /// pairing, telegram, reporting — is its run directory
    /// (`~/.tradectl/bot/<name>/`, CLI-derived); this field never moves any
    /// path and is free to say anything (e.g. survive a config copied from
    /// another bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The batch-level `strategyKey` in the trades API. Defaults to the bot
    /// name. Each trade also carries its plugin's name (`shot`), and the
    /// platform keeps statistics under that. Set this only to link trades to
    /// a strategy you registered under another key (e.g. `my-shot`): the
    /// platform links a trade to it when you own it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_key: Option<String>,
    pub telegram: Option<TelegramConfig>,
    /// Defaultable so a partial paste (e.g. a strats-only document merged
    /// via the Lab's setup panel) parses; an absent block means "no
    /// credentials yet" (provider Binance, empty keys) — awaiting-setup.
    #[serde(default)]
    pub api: ApiConfig,
    pub limits: Option<LimitsConfig>,
    pub db: Option<DbConfig>,
    pub log: Option<LogConfig>,
    pub monitor: Option<MonitorConfig>,
    pub paper: Option<PaperSettings>,
    pub strats: Vec<StratEntry>,
    /// MCP server configuration (tools-only, no LLM dependency).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpConfig>,
    /// AI / LLM configuration (Telegram agent, on-demand explanations).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiConfig>,
    /// Lab-facing API (`tradectl-bot-api`) the desktop Lab connects to.
    /// Populated from the config file's `lab` block and/or the
    /// `tradectl run --enable-api` CLI flags, which override config values.
    /// `botApi` is accepted as a deprecated alias.
    #[serde(default, alias = "botApi", skip_serializing_if = "Option::is_none")]
    pub lab: Option<LabConfig>,
    /// Optional link to an independent watchdog (watchdog SPEC §2, "Bot
    /// side"). Absent = no watchdog; the bot's own stop-loss placement and
    /// emergency-close ladder are identical either way — this toggles ONLY
    /// whether a second pair of eyes exists, never how the bot protects
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watchdog: Option<WatchdogLink>,
    /// Host-resource guard: what the bot is allowed to do when the *machine*
    /// runs low on memory. Absent means the default level (`stop`): the guard
    /// samples, warns, soft-halts, and — if the machine keeps falling — closes
    /// every position at market, cancels the book, and exits `71` without
    /// coming back. Set `level` explicitly to take less than that. See
    /// `engine/RESOURCE-GUARD-SPEC.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceConfig>,
    /// Market data kept on disk around each trade (`docs/trade-recording.md`).
    /// Absent means [`RecordingConfig::default`]: on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RecordingConfig>,
    /// Market data collector: record these symbols all the time, trading
    /// nothing. Absent or no symbols means off. Restart-tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collect: Option<CollectConfig>,
    /// Strategy documentation (loaded from STRATEGY.md by CLI, not user-edited).
    #[serde(skip)]
    pub strategy_docs: HashMap<String, String>,
}

/// The `recording` block. Every key is optional; restart-tier.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RecordingConfig {
    #[serde(default = "RecordingConfig::default_enabled")]
    pub enabled: bool,
    /// Depth levels inside a window: 20, 10, 5, or 0 for none.
    #[serde(default = "RecordingConfig::default_depth")]
    pub depth: u32,
    #[serde(default = "RecordingConfig::default_retention_days", alias = "retentionDays")]
    pub retention_days: u32,
    #[serde(default = "RecordingConfig::default_max_mb", alias = "maxMb")]
    pub max_mb: u64,
}

impl RecordingConfig {
    fn default_enabled() -> bool { true }
    fn default_depth() -> u32 { 20 }
    fn default_retention_days() -> u32 { 365 }
    fn default_max_mb() -> u64 { 8192 }
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            enabled: Self::default_enabled(),
            depth: Self::default_depth(),
            retention_days: Self::default_retention_days(),
            max_mb: Self::default_max_mb(),
        }
    }
}

/// The `collect` block: symbols recorded around the clock, with no strategy.
/// The venue is `api.provider`; only public market data is read, so no keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct CollectConfig {
    #[serde(default)]
    pub symbols: Vec<String>,
    /// Depth levels: 0 (none), 5, 10 or 20. Binance futures and Hyperliquid only.
    #[serde(default)]
    pub depth: u32,
    /// `LINEAR`, `INVERSE` or `SPOT`. Absent: the strategies' market, or
    /// `LINEAR` with none. Set and different from the strategies' market, the
    /// collector stays off and says why.
    #[serde(default, alias = "marketType", skip_serializing_if = "Option::is_none")]
    pub market_type: Option<String>,
}

impl CollectConfig {
    /// What is wrong with this block, each naming its `collect.*` key.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(bad) = self.symbols.iter().find(|s| {
            let s = s.trim();
            s.is_empty() || s.len() > 32 || !s.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-:@/".contains(&c))
        }) {
            out.push(format!("collect.symbols: '{bad}' is not a symbol (letters, digits, '_', '-', ':', '@' or '/')"));
        }
        if !matches!(self.depth, 0 | 5 | 10 | 20) {
            out.push(format!("collect.depth: {} — must be 0, 5, 10 or 20", self.depth));
        }
        if let Some(m) = self.market_type.as_deref().filter(|m| !matches!(m.to_uppercase().as_str(), "LINEAR" | "INVERSE" | "SPOT")) {
            out.push(format!("collect.marketType: '{m}' — must be LINEAR, INVERSE or SPOT"));
        }
        out
    }

    /// The symbols to collect as the venue spells them ([`crate::coin::spelled`]),
    /// empty and repeated ones dropped.
    pub fn active_symbols(&self) -> Vec<String> {
        let mut v: Vec<String> = self.symbols.iter().map(|s| crate::coin::spelled(s)).filter(|s| !s.is_empty()).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// How far the host-resource guard may go.
///
/// Ordered: each level includes everything the ones above it do. `Ord` is what
/// the runner uses to gate an action, and to cap the configured level down to
/// an effective one when the machine is too small for a close-out to be safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceLevel {
    /// Nothing at all — no sampler thread.
    Off,
    /// Sample and log. Acts nowhere.
    Observe,
    /// Also send a Telegram message on a crossing.
    Warn,
    /// Also raise the bot-wide soft halt: no new entries, everything open
    /// stays under management. It does not clear itself — the guard only
    /// raises the flag, so a halted bot waits for an operator's `/start`.
    Halt,
    /// Also close the book out and exit. The default — see
    /// [`DEFAULT_RESOURCE_LEVEL`].
    Stop,
}

/// What a config that says nothing about `resources` gets.
///
/// **`stop` — the full ladder, close-out included.** No existing config has a
/// `resources` block, so this is what almost every bot runs. The guard's whole
/// reason to exist is that the kernel's OOM killer sends SIGKILL: no cleanup, no
/// log line, every RAM-only stop-loss gone while the positions stay open on the
/// venue. Anything short of `stop` leaves that outcome reachable — a halted bot
/// still holds its positions, and the kernel can still kill it.
///
/// **The trade, stated plainly, because this default can lose money.** A false
/// stop closes real positions at market and leaves the bot off until a human
/// restarts it: bounded, visible, and it leaves nothing naked. What it prevents
/// is unbounded and silent. The residual risk is that `MIN_STOP_MARGIN` — the
/// memory a flatten needs to finish — is an unmeasured estimate; see
/// `engine/RESOURCE-GUARD-SPEC.md` §2 and §8.
///
/// `level` is how an operator takes less: `halt` stops at the soft halt, `warn`
/// at the Telegram, `observe` at the log line, `off` at nothing.
pub const DEFAULT_RESOURCE_LEVEL: ResourceLevel = ResourceLevel::Stop;

/// What a config that says nothing about `resources.disk` gets.
///
/// **`stop` — the full ladder.** A bot whose disk fills keeps trading correctly
/// and stops keeping a record: every closed trade is dropped, and the warning
/// about it is written to a log file that is also failing. Nothing today
/// watches for it.
///
/// The argument for acting rather than halting is that a halt has no exit
/// condition — a full disk does not clear itself — so the operator's remedy
/// ends in a restart, and a restarted bot starts blank: it does not adopt the
/// position and does not re-arm a stop that lived only in RAM. A stop leaves
/// the book flat and makes that restart safe. What a false stop costs is
/// realized P&L on positions closed early and a bot that is off until a human
/// starts it — bounded, visible, and it leaves nothing naked.
///
/// `disk` is how an operator takes less: `halt`, `warn`, `observe`, `off`.
pub const DEFAULT_DISK_LEVEL: ResourceLevel = ResourceLevel::Stop;

impl ResourceLevel {
    /// Parse a config value. `None` for anything unrecognised, so the caller
    /// can say what it ignored rather than failing the whole document.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "observe" => Some(Self::Observe),
            "warn" => Some(Self::Warn),
            "halt" => Some(Self::Halt),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Observe => "observe",
            Self::Warn => "warn",
            Self::Halt => "halt",
            Self::Stop => "stop",
        }
    }
}

/// The `resources` block.
///
/// `level` is a `String` rather than the enum on purpose. `BotConfig` is
/// deserialized as one document, and an unrecognised variant of a derived enum
/// is a hard serde error — so `"level": "hault"` would refuse to load the whole
/// config. For a knob whose entire purpose is caution, a typo bricking the bot
/// is the wrong failure. [`Self::resolve`] maps an unknown value to the default
/// and hands the caller a line to log.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// Legacy switch, read only when `level` is absent: `false` is `off`,
    /// `true` is the default level (`stop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<bool>,
    /// The **disk** guard's level, independent of `level` (which keeps its
    /// shipped meaning: host memory and CPU). Same five values, parsed the same
    /// forgiving way. Absent means [`DEFAULT_DISK_LEVEL`]. See
    /// `engine/DISK-GUARD-SPEC.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<String>,
}

impl ResourceConfig {
    /// The configured level, plus anything the caller should log about how it
    /// got there. `{}` is [`DEFAULT_RESOURCE_LEVEL`]; an unknown `level` is the
    /// same default rather than a parse failure; a document carrying both keys
    /// takes `level` and says so.
    pub fn resolve(&self) -> (ResourceLevel, Vec<String>) {
        let mut notes = Vec::new();
        let level = match self.level.as_deref() {
            Some(raw) => {
                if self.enable.is_some() {
                    notes.push(format!(
                        "resource guard: both `level` and `enable` are set — using \
                         level \"{raw}\" and ignoring `enable`",
                    ));
                }
                ResourceLevel::parse(raw).unwrap_or_else(|| {
                    notes.push(format!(
                        "resource guard: unknown level \"{raw}\" — using {}",
                        DEFAULT_RESOURCE_LEVEL.as_str(),
                    ));
                    DEFAULT_RESOURCE_LEVEL
                })
            }
            None => match self.enable {
                Some(false) => ResourceLevel::Off,
                Some(true) | None => DEFAULT_RESOURCE_LEVEL,
            },
        };
        (level, notes)
    }

    /// Both halves at once: `(memory, disk, notes)`.
    ///
    /// `level` and `disk` are independent knobs, and legacy `enable` is read
    /// **only when `level` is absent** — the shipped precedence, extended to
    /// the disk half so that a config written before `level` existed keeps
    /// meaning what it meant. The one case worth a note is
    /// `{"enable": false, "disk": "halt"}`, which an operator would plausibly
    /// write meaning "memory off, disk on" and which does not mean that.
    pub fn resolve_all(&self) -> (ResourceLevel, ResourceLevel, Vec<String>) {
        let (memory, mut notes) = self.resolve();
        // `enable: false` with no `level` turns the whole guard off, both
        // halves. With a `level` present it is retired and says nothing about
        // either half.
        let disabled_by_enable = self.level.is_none() && self.enable == Some(false);
        let disk = if disabled_by_enable {
            if let Some(raw) = self.disk.as_deref() {
                notes.push(format!(
                    "resource guard: \"enable\": false turns off the disk guard too — use \
                     \"level\": \"off\" with \"disk\": \"{raw}\"",
                ));
            }
            ResourceLevel::Off
        } else {
            match self.disk.as_deref() {
                Some(raw) => ResourceLevel::parse(raw).unwrap_or_else(|| {
                    notes.push(format!(
                        "resource guard: unknown disk level \"{raw}\" — using {}",
                        DEFAULT_DISK_LEVEL.as_str(),
                    ));
                    DEFAULT_DISK_LEVEL
                }),
                None => DEFAULT_DISK_LEVEL,
            }
        };
        (memory, disk, notes)
    }
}

/// The `watchdog` block: where to report, and who this bot claims to be.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchdogLink {
    /// Master switch, so a link can be turned off without losing its config.
    #[serde(default = "crate::types::config::default_true")]
    pub enable: bool,
    /// The watchdog's connection string (`tctl-link-1:…`), copied from the
    /// Lab. It carries everything at once — where the watchdog is, the
    /// certificate to pin it to, this bot's id, and its signing secret — so
    /// setting a link up is one paste rather than six fields typed by hand.
    ///
    /// A bare pair blob (`tctl-pair-1:…`) is also accepted, and then `bot_id`
    /// and `secret` below must be filled in.
    pub blob: String,
    /// This bot's id, exactly as the watchdog's `guardsBots` names it.
    /// Optional: a link blob already carries it. Set here it wins, which is
    /// the escape hatch for a bot renamed on one side only.
    #[serde(default)]
    pub bot_id: String,
    /// Shared secret for the heartbeat signature. Per tenant: a leak affects
    /// one tenant, and can only ever restore leniency — never suppress a check.
    /// Optional: a link blob already carries it.
    #[serde(default)]
    pub secret: String,
    /// Push cadence. The watchdog's ALIVE window is several times this, so a
    /// dropped message costs nothing.
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_interval_secs: u64,
    /// Hard ceiling on one heartbeat's send. Trading never waits on the
    /// watchdog whatever this is — each beat runs on its own task and the
    /// next goes out on schedule regardless — so this only bounds how long a
    /// single beat may wait for an answer before it is counted as failed.
    /// Generous because a beat carries the bot's whole claim set, and a wide
    /// book is several round trips on a cross-region path (2026-09-02: a
    /// healthy bot's recovery beats overran the old 2s and prolonged its
    /// PRESUMED_DEAD window by ~24s).
    #[serde(default = "default_send_timeout_secs")]
    pub send_timeout_secs: u64,
}

fn default_heartbeat_secs() -> u64 {
    5
}

fn default_send_timeout_secs() -> u64 {
    15
}

/// Lab-facing API settings (`tradectl-bot-api`, `:9103` by default) — the
/// `lab` block in the bot config.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabConfig {
    /// Master switch. When false, the runner never starts the API server.
    #[serde(default)]
    pub enable: bool,
    /// Listen port (default 9103).
    #[serde(default = "default_lab_port")]
    pub port: u16,
    /// Bind address (default loopback). `0.0.0.0` exposes the bot to the
    /// network so the Lab can reach it from another machine.
    #[serde(default = "default_lab_bind")]
    pub bind: String,
    /// Publish the pair blob to the platform / Telegram on startup (the
    /// onboarding "publish ladder"). Defaults to `true`. Set `false` (or pass
    /// `--no-publish`) to keep the manual paste flow with zero platform
    /// involvement.
    #[serde(default = "default_true")]
    pub publish: bool,
    /// Explicit routable host baked into the published blob (DNS name, NAT
    /// front address, or IPv6 preference). Overrides the bind address and the
    /// platform echo. Plumbed from `--public-host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_host: Option<String>,
    /// Write access for the Lab settings surface (`/v1/config*`).
    /// `"full"` (default — possession of the pair blob means you own the
    /// bot) or `"read_only"` (view-only lab: the settings routes answer 404
    /// and nothing can be changed remotely).
    #[serde(default = "default_lab_control")]
    pub control: String,
}

impl Default for LabConfig {
    fn default() -> Self {
        Self {
            enable: false,
            port: default_lab_port(),
            bind: default_lab_bind(),
            publish: true,
            public_host: None,
            control: default_lab_control(),
        }
    }
}

fn default_lab_port() -> u16 { 9103 }
fn default_lab_bind() -> String { "127.0.0.1".into() }
fn default_lab_control() -> String { "full".into() }

impl BotConfig {
    /// Returns `true` if any symbol is traded by strategies with different
    /// directions, requiring the exchange to be in hedge (dual-side) mode.
    /// Hyperliquid has no such mode, so there its live strategies alone count:
    /// a paper strategy keeps a position of its own.
    pub fn requires_hedge_mode(&self) -> bool {
        self.opposite_directions(self.strats.iter())
    }

    fn opposite_directions<'a>(&self, strats: impl Iterator<Item = &'a StratEntry>) -> bool {
        let live_only = self.api.provider == "Hyperliquid";
        opposite_directions_share_a_symbol(strats.filter(|s| !(live_only && s.is_emulator)))
    }
}

fn opposite_directions_share_a_symbol<'a>(strats: impl Iterator<Item = &'a StratEntry>) -> bool {
    let mut symbol_directions: HashMap<&str, Side> = HashMap::new();
    for strat in strats {
        for pair in &strat.pairs {
            if let Some(&existing) = symbol_directions.get(pair.as_str()) {
                if existing != strat.direction {
                    return true;
                }
            } else {
                symbol_directions.insert(pair, strat.direction);
            }
        }
    }
    false
}

/// Paper trading emulation settings.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperSettings {
    /// Base latency for order operations in milliseconds (default 0).
    #[serde(default)]
    pub latency_ms: u64,
    /// Random jitter range in milliseconds. Actual latency = `latency_ms ± rand(0, jitter_ms)`.
    #[serde(default)]
    pub jitter_ms: u64,
}

/// MCP server configuration (tools-only, no LLM dependency).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_mcp_host")]
    pub host: String,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: default_mcp_host(),
            port: default_mcp_port(),
        }
    }
}

fn default_mcp_host() -> String { "127.0.0.1".into() }
fn default_mcp_port() -> u16 { 9101 }

/// AI / LLM configuration (Telegram agent, on-demand explanations).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfig {
    /// LLM provider: "anthropic", "openai", "ollama".
    #[serde(default = "default_ai_provider")]
    pub provider: String,
    /// Environment variable name holding the API key (not the key itself).
    #[serde(default)]
    pub api_key_env: String,
    /// Model identifier (e.g. "claude-sonnet-4-20250514", "gpt-4o", "llama3").
    #[serde(default = "default_ai_model")]
    pub model: String,
    /// Max tokens for LLM responses. Default: 1024.
    #[serde(default = "default_ai_max_tokens")]
    pub max_tokens: u32,
    /// Base URL override (for Ollama or custom endpoints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Enable Telegram AI agent (free-text Q&A in chat). Default: false.
    #[serde(default)]
    pub telegram_agent: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: default_ai_provider(),
            api_key_env: String::new(),
            model: default_ai_model(),
            max_tokens: default_ai_max_tokens(),
            base_url: None,
            telegram_agent: false,
        }
    }
}

fn default_ai_provider() -> String { "anthropic".into() }
fn default_ai_model() -> String { "claude-sonnet-4-20250514".into() }
fn default_ai_max_tokens() -> u32 { 1024 }

/// Monitor WebSocket server settings.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct MonitorConfig {
    #[serde(default = "default_monitor_host")]
    pub host: String,
    #[serde(default = "default_monitor_port")]
    pub port: u16,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            host: default_monitor_host(),
            port: default_monitor_port(),
        }
    }
}

fn default_monitor_host() -> String { "0.0.0.0".into() }
fn default_monitor_port() -> u16 { 9100 }

/// Telegram notification settings.
///
/// The block is intentionally shape-tolerant so a single `telegram` key can
/// carry three modes with no breaking change to existing configs:
///
/// - **Legacy / direct** — `{"botToken": "...", "chatId": "..."}`: the bot
///   owns its own BotFather token and talks to Telegram directly. This is
///   exactly the pre-platform behavior; existing configs parse unchanged.
/// - **Off** — `{"enable": false}`: no Telegram at all (the key is `enable`,
///   the house convention, not `enabled`).
/// - **Platform** — the key is absent entirely, OR `{"enable": true}` with no
///   token: the runner defaults to the shared @tradectlbot relay when the
///   account is linked (see `docs/telegram.md`). Absence is handled at the
///   `BotConfig.telegram: Option<_>` level; this struct covers the explicit
///   `{"enable": true}` opt-in.
///
/// All fields are optional with sensible defaults so every shape above
/// deserializes. Which mode applies is decided by the runner from
/// [`TelegramConfig::is_legacy`] / [`TelegramConfig::is_disabled`].
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct TelegramConfig {
    /// BotFather token (legacy/direct mode only). Absent in platform mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_token: Option<String>,
    /// Target chat id (legacy/direct mode only). Absent in platform mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default = "default_send_interval")]
    pub send_interval: u64,
    /// Master switch. Defaults to `true` so legacy configs (which never set it)
    /// keep working; set `{"enable": false}` to turn Telegram off entirely.
    #[serde(default = "default_true")]
    pub enable: bool,
    /// Which inbound commands the bot will relay. Defaults to `all` — Telegram
    /// control is the product. Paranoid operators set `read-only` (only
    /// state-reading commands are honored) or `none` (no command polling).
    #[serde(default)]
    pub commands: TelegramCommands,
}

fn default_send_interval() -> u64 { 10 }

/// Inbound-command authorization gate for the Telegram channel.
///
/// A bot-side mitigation for the platform trust surface (a compromised
/// platform could otherwise inject `/stop`, `/promote_approve`, … into the
/// command queue). `all` is the default because Telegram control is the whole
/// point of the feature; `read-only` keeps state-changing commands on the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TelegramCommands {
    /// Every command, plus the AI free-text fallback (under the `ai` feature).
    #[default]
    All,
    /// Only state-reading commands (`/status`, `/profit`, …). State-changing
    /// commands (`/stop`, `/promote_*`, `/session_reset`, `/resume`,
    /// `/demote`, AI free-text) are refused.
    ReadOnly,
    /// No command polling at all.
    None,
}

impl TelegramConfig {
    /// True when this is a legacy/direct block carrying its own token+chat.
    /// Explicit legacy config always beats the platform default.
    pub fn is_legacy(&self) -> bool {
        self.bot_token.as_deref().is_some_and(|t| !t.is_empty())
            && self.chat_id.as_deref().is_some_and(|c| !c.is_empty())
    }

    /// True when the operator turned Telegram off with `{"enable": false}`.
    pub fn is_disabled(&self) -> bool {
        !self.enable
    }

    /// Reject a half-configured direct block: exactly one of `bot_token` /
    /// `chat_id` present is almost always a typo, and — critically — it would
    /// otherwise fall through `is_legacy()` and route the user's own fill/P&L
    /// text through the shared platform relay silently (a privacy surprise).
    /// A disabled block skips the check (it sends nothing either way).
    /// Returns the loud startup error to fail fast on, restoring the
    /// pre-platform behavior where both fields were required.
    pub fn validate(&self) -> Result<(), String> {
        if self.is_disabled() {
            return Ok(());
        }
        let has_token = self.bot_token.as_deref().is_some_and(|t| !t.is_empty());
        let has_chat = self.chat_id.as_deref().is_some_and(|c| !c.is_empty());
        if has_token != has_chat {
            return Err(
                "telegram config sets only one of bot_token / chat_id — set BOTH for your own \
                 bot (direct mode), or NEITHER to use the shared platform relay"
                    .to_string(),
            );
        }
        Ok(())
    }
}

/// Exchange API credentials.
///
/// Binance/Bybit: `key` + `secret` (standard API key pair).
/// Hyperliquid: `wallet_address` + `private_key`. The key signs every order;
/// use an API wallet's, which can trade and cannot withdraw.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiConfig {
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub secret: String,
    /// The Hyperliquid account that holds the money (0x...), not the API
    /// wallet's address. A sub-account is named here by its own address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet_address: Option<String>,
    /// The private key of that account, or of an API wallet approved for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    /// OKX / Bitget passphrase (required for these exchanges).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    /// Use WebSocket API for order operations (lower latency than REST).
    /// Supported by Binance only. Default: false.
    #[serde(default)]
    pub ws: bool,
    /// Ask for `permessage-deflate` on the public market-data connections.
    /// About 30% less data from the venue, for about 1% of a core. Binance
    /// only; other adapters ignore it. A server that declines it is used
    /// uncompressed. Read at bootstrap. Default: false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ws_compression: bool,
    /// Book an entry that filled in one trade from `TRADE_LITE`, which
    /// Binance USD-M sends ahead of `ORDER_TRADE_UPDATE`, so its take-profit
    /// goes out sooner. Other venues and markets ignore it. Read at
    /// bootstrap. Default: false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trade_lite: bool,
    /// Lower a symbol's leverage to the exchange's maximum for it: at
    /// subscribe time, and when an order is refused with -2027. Never
    /// raises it. Default: true (`false` turns it off).
    #[serde(default = "default_true")]
    pub auto_adjust_leverage: bool,
    /// Force hedge mode (dual-side position) on the exchange. `None` (the
    /// default — omit the key) means "leave it alone": the adapter detects
    /// and uses whatever mode the account is already in, without ever
    /// trying to switch it. `Some(true/false)` forces that mode at startup,
    /// which the exchange refuses if the account has any order or position
    /// open (Binance -4067) — the account-wide mode can't change while
    /// anything is resting. When enabled, every order includes
    /// `positionSide=LONG/SHORT`.
    #[serde(default)]
    pub hedge_mode: Option<bool>,
    /// Which of the venue's environments to trade against: `"live"` (the
    /// default), `"demo"` or `"testnet"`.
    ///
    /// Three-way rather than a `testnet` bool because the two rehearsal
    /// environments are not interchangeable: Bybit's demo trading carries
    /// real market data with simulated fills, while its testnet's books are
    /// empty, so a strategy rehearsed on testnet has been rehearsed against
    /// nothing. Bybit takes all three; Hyperliquid has `"live"` and
    /// `"testnet"`; other adapters ignore it. A name the venue does not have
    /// is refused at start, never read as live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// Entry order budget — how fast this bot may place and chase entries on
    /// a venue that describes its order limits (Binance USD-M today).
    /// Bot-wide, because it describes the account, not a strategy. Absent
    /// means the engine defaults; on a venue without an order budget the
    /// block is accepted and ignored. Read at bootstrap, so a change is a
    /// restart like every other `api` change. See `EntryBudgetConfig`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_budget: Option<EntryBudgetConfig>,
    /// The leverage the bot sets on each traded symbol: an integer `1..=125`,
    /// or `"max"` for the symbol's exchange maximum. Always capped at that
    /// maximum. A symbol holding a position is left alone until it is flat.
    /// Absent means the bot never chooses a leverage (the account's own
    /// setting stands). Binance, Bybit and Hyperliquid, see [`validate_leverage`]. Read at
    /// bootstrap, so a change is a restart like every other `api` change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leverage: Option<LeverageTarget>,
    /// The margin mode the bot sets on each traded symbol: `"cross"` or
    /// `"isolated"`. The exchange refuses the change while the symbol has a
    /// position or an open order, so such a symbol is retried later. Absent
    /// means the account's own setting stands. Binance futures only, see
    /// [`validate_margin_mode`]. Read at bootstrap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_mode: Option<MarginMode>,
}

/// `api.marginMode`: how a symbol's positions are backed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarginMode {
    /// The whole account balance backs the position.
    Cross,
    /// Only the margin put into the position backs it.
    Isolated,
}

impl MarginMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MarginMode::Cross => "cross",
            MarginMode::Isolated => "isolated",
        }
    }
}

impl std::fmt::Display for MarginMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for MarginMode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for MarginMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        match v.as_str() {
            Some(t) if t.eq_ignore_ascii_case("cross") => Ok(MarginMode::Cross),
            Some(t) if t.eq_ignore_ascii_case("isolated") => Ok(MarginMode::Isolated),
            _ => Err(serde::de::Error::custom(format!(
                "api.marginMode: {v} is not \"cross\" or \"isolated\""
            ))),
        }
    }
}

/// `api.leverage`: what the bot sets on the venue per symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeverageTarget {
    /// Set `min(n, the symbol's cap)`.
    Fixed(u32),
    /// Set the symbol's cap (its first leverage bracket).
    Max,
}

/// Binance's own range for `POST /leverage`. A typo guard, not a venue
/// claim: every value is capped at the symbol's bracket again at apply time.
pub const LEVERAGE_RANGE: std::ops::RangeInclusive<u32> = 1..=125;

impl LeverageTarget {
    /// The value to send for a symbol whose cap is `cap`.
    pub fn resolve(self, cap: u32) -> u32 {
        match self {
            LeverageTarget::Fixed(n) => n.min(cap),
            LeverageTarget::Max => cap,
        }
    }
}

impl std::fmt::Display for LeverageTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LeverageTarget::Fixed(n) => write!(f, "{n}x"),
            LeverageTarget::Max => f.write_str("max"),
        }
    }
}

impl serde::Serialize for LeverageTarget {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            LeverageTarget::Fixed(n) => s.serialize_u32(*n),
            LeverageTarget::Max => s.serialize_str("max"),
        }
    }
}

impl<'de> serde::Deserialize<'de> for LeverageTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = serde_json::Value::deserialize(d)?;
        match &v {
            serde_json::Value::Number(n) => match n.as_u64() {
                Some(n) if n <= u32::MAX as u64 && LEVERAGE_RANGE.contains(&(n as u32)) => {
                    Ok(LeverageTarget::Fixed(n as u32))
                }
                _ => Err(D::Error::custom(format!(
                    "api.leverage: {v} is not a whole number from 1 to 125, or \"max\""
                ))),
            },
            serde_json::Value::String(t) if t.eq_ignore_ascii_case("max") => Ok(LeverageTarget::Max),
            _ => Err(D::Error::custom(format!(
                "api.leverage: {v} is not a whole number from 1 to 125, or \"max\""
            ))),
        }
    }
}

/// The rules `api.leverage` must meet beyond its own syntax. One function so
/// the CLI (start and every post-apply reload) and the Lab import path cannot
/// disagree: a key the Lab accepts and the CLI refuses is a process exit on
/// the respawn, with the book left open.
pub fn validate_leverage(config: &BotConfig) -> Result<(), String> {
    let Some(target) = config.api.leverage else { return Ok(()) };
    if !["binance", "bybit", "hyperliquid"].iter().any(|v| config.api.provider.eq_ignore_ascii_case(v)) {
        return Err(format!(
            "api.leverage is supported on Binance, Bybit and Hyperliquid only (provider is {})",
            config.api.provider
        ));
    }
    // Over ENABLED entries: the CLI strips disabled ones before it validates,
    // and this must agree with it or a doc the Lab accepted exits the CLI on
    // the respawn. No enabled strategy at all is not "paper-only" — nothing
    // trades, and the keeper is never built.
    let mut enabled = config.strats.iter().filter(|e| !e.disable).peekable();
    let paper_only = enabled.peek().is_some() && enabled.all(|e| e.is_emulator);
    if target == LeverageTarget::Max && paper_only {
        return Err(
            "api.leverage: \"max\" needs API keys to read the exchange's caps; \
             use a number for a paper-only bot"
                .to_string(),
        );
    }
    Ok(())
}

/// The rule `api.marginMode` must meet beyond its own syntax. Shared by the
/// CLI and the Lab import, like [`validate_leverage`].
pub fn validate_margin_mode(config: &BotConfig) -> Result<(), String> {
    if config.api.margin_mode.is_some() && !config.api.provider.eq_ignore_ascii_case("binance") {
        return Err(format!(
            "api.marginMode is supported on Binance futures only (provider is {})",
            config.api.provider
        ));
    }
    Ok(())
}

/// Providers a bot runs on.
pub const VALID_PROVIDERS: &[&str] = &["Binance", "Bybit", "Hyperliquid"];
/// Market types a bot runs, in any case.
pub const VALID_MARKET_TYPES: &[&str] = &["LINEAR", "INVERSE"];

/// Names `api.env` takes on Bybit, in any case; empty is live. The adapter's
/// `BybitEnv::parse` must take the same ones.
pub const BYBIT_ENVS: &[&str] = &["live", "demo", "testnet", "test"];

/// The refusal of an `api.env` Bybit does not have.
pub fn unknown_bybit_env(name: &str) -> String {
    format!("unknown api.env '{name}' — must be one of: live, demo, testnet")
}

/// What is wrong with the strategies' `ml` blocks (ML order sizer).
///
/// Not part of [`check_run_config`]: a bad block must never stop the bot or
/// its other strategies. At run time the sizer refuses it for that one
/// strategy and leaves its orders at ×1 ([`crate::types::ml`]). Saves from the
/// Lab and the AI are refused with these words, and `tradectl config
/// validate` shows them. A switched-off block is only checked for parsing.
pub fn ml_problems(config: &BotConfig) -> Vec<String> {
    ml_problem_list(config).into_iter().map(|(i, _, p)| format!("strats[{i}].{p}")).collect()
}

/// The `ml` problems `new` has and `old` did not. A strategy is matched by its
/// id (its name when it has none), not by its index: removing an entry before
/// a strategy whose block was already bad must not read as a new problem.
pub fn ml_problems_added(old: &BotConfig, new: &BotConfig) -> Vec<String> {
    let had: std::collections::HashSet<(String, String)> =
        ml_problem_list(old).into_iter().map(|(_, k, p)| (k, p)).collect();
    ml_problem_list(new)
        .into_iter()
        .filter(|(_, k, p)| !had.contains(&(k.clone(), p.clone())))
        .map(|(i, _, p)| format!("strats[{i}].{p}"))
        .collect()
}

/// (index, strategy key, problem) for every enabled strategy's block.
fn ml_problem_list(config: &BotConfig) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    for (i, strat) in config.strats.iter().enumerate().filter(|(_, s)| !s.disable) {
        let key = match strat.id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => format!("id:{id}"),
            None => format!("name:{}", strat.name),
        };
        match strat.ml() {
            Ok(Some(ml)) if ml.enabled => out.extend(ml.problems_here().into_iter().map(|p| (i, key.clone(), p))),
            Ok(_) => {}
            Err(e) => out.push((i, key, e.to_string())),
        }
    }
    out
}

/// The rules a config must meet to run, as reasons (empty = valid). One
/// function so the CLI (start and every reload) and the bot's import path
/// cannot disagree: a config the import accepts and the CLI refuses is a
/// process exit on the respawn, with the book left open.
///
/// No strategy at all passes: a skeleton bot waits in awaiting-setup. Only
/// enabled entries are read, as the CLI strips disabled ones before it runs;
/// `strats[i]` is the entry's index in `config.strats`.
pub fn check_run_config(config: &BotConfig) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    let enabled = || config.strats.iter().enumerate().filter(|(_, s)| !s.disable);

    if !VALID_PROVIDERS.contains(&config.api.provider.as_str()) {
        errors.push(format!(
            "unknown provider '{}' — must be one of: {}",
            config.api.provider,
            VALID_PROVIDERS.join(", ")
        ));
    }

    if config.api.provider == "Bybit" {
        if let Some(name) = config.api.env.as_deref() {
            if !name.is_empty() && !BYBIT_ENVS.iter().any(|e| e.eq_ignore_ascii_case(name)) {
                errors.push(unknown_bybit_env(name));
            }
        }
    }

    // Credentials are needed for live entries only.
    let all_paper = enabled().all(|(_, s)| s.is_emulator);
    if !all_paper {
        match config.api.provider.as_str() {
            "Binance" | "Bybit" => {
                let p = config.api.provider.to_lowercase();
                if config.api.key.is_empty() {
                    errors.push(format!(
                        "api.key is required for {}. Set it in config.json or run `tradectl auth set {}`",
                        config.api.provider, p
                    ));
                }
                if config.api.secret.is_empty() {
                    errors.push(format!(
                        "api.secret is required for {}. Set it in config.json or run `tradectl auth set {}`",
                        config.api.provider, p
                    ));
                }
            }
            "Hyperliquid" => {
                if config.api.wallet_address.as_deref().unwrap_or("").is_empty() {
                    errors.push(
                        "api.walletAddress is required for Hyperliquid. \
                         Set it in config.json or run `tradectl auth set hyperliquid`".to_string()
                    );
                }
                if config.api.private_key.as_deref().unwrap_or("").is_empty() {
                    errors.push(
                        "api.privateKey is required for Hyperliquid. \
                         Set it in config.json or run `tradectl auth set hyperliquid`".to_string()
                    );
                }
            }
            _ => {} // the provider rule above already refused it
        }
    }

    for (i, strat) in enabled() {
        let prefix = format!("strats[{}]", i);

        if strat.name.trim().is_empty() {
            errors.push(format!("{prefix}.name is required"));
        }

        if strat.strategy_type.trim().is_empty() {
            errors.push(format!("{prefix}.type is required"));
        }

        // Any case, like the runner's `parse_market_type`.
        let spot = strat.market_type.eq_ignore_ascii_case("SPOT") && config.api.provider == "Hyperliquid";
        if !spot && !VALID_MARKET_TYPES.contains(&strat.market_type.to_uppercase().as_str()) {
            errors.push(format!(
                "{prefix}.marketType '{}' is invalid — must be LINEAR or INVERSE",
                strat.market_type
            ));
        }

        if strat.pairs.is_empty() && !strat.params.contains_key("pairSelector") {
            errors.push(format!("{prefix}.pairs is empty — at least one pair is required (or configure pairSelector)"));
        }

        if config.api.provider == "Hyperliquid" && strat.market_type.eq_ignore_ascii_case("INVERSE") {
            errors.push(format!("{prefix}: Hyperliquid does not support INVERSE market type"));
        }

        if spot && !strat.is_emulator {
            errors.push(format!("{prefix}: Hyperliquid spot is for paper trading only"));
        }
        if spot && strat.direction == Side::Short {
            errors.push(format!("{prefix}: a SHORT needs a perp market, spot can only be bought first"));
        }
    }

    let opposite = config.opposite_directions(enabled().map(|(_, s)| s));
    if config.api.provider == "Hyperliquid" {
        let env = config.api.env.as_deref().unwrap_or("live");
        if !["live", "testnet"].iter().any(|e| env.eq_ignore_ascii_case(e)) {
            errors.push(format!("api.env '{env}' is not a Hyperliquid environment: use \"live\" or \"testnet\""));
        }
        // One connection reads one market, the first strategy's.
        let (spot, perp): (Vec<_>, Vec<_>) =
            enabled().partition(|(_, s)| s.market_type.eq_ignore_ascii_case("SPOT"));
        if !spot.is_empty() && !perp.is_empty() {
            errors.push("Hyperliquid spot and perps need a bot each".to_string());
        }
        // The venue nets a coin's longs and shorts into one position.
        if config.api.hedge_mode == Some(true) {
            errors.push("Hyperliquid has no hedge mode: remove api.hedgeMode".to_string());
        }
        if opposite {
            errors.push(
                "strategies with opposite directions (LONG+SHORT) share a symbol, and Hyperliquid \
                 nets them into one position: run them as two bots on two sub-accounts"
                    .to_string(),
            );
        }
    } else if opposite && config.api.hedge_mode != Some(true) {
        // Unset (auto-detect) is too risky: on a one-way account every order
        // that carries positionSide fails.
        errors.push(
            "strategies with opposite directions (LONG+SHORT) share a symbol but \
             api.hedgeMode is not set to true — set \"hedgeMode\": true in the api config"
            .to_string()
        );
    }

    if let Err(e) = validate_leverage(config) {
        errors.push(e);
    }
    if let Err(e) = validate_margin_mode(config) {
        errors.push(e);
    }

    // With a strategy, a bad `collect` block only turns the collector off (the
    // bot reports why); it must never keep a trading bot from starting.
    if enabled().next().is_none() {
        if let Some(c) = &config.collect {
            errors.extend(c.problems());
        }
    }

    errors
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            provider: default_provider(),
            key: String::new(),
            secret: String::new(),
            wallet_address: None,
            private_key: None,
            passphrase: None,
            ws: false,
            ws_compression: false,
            trade_lite: false,
            auto_adjust_leverage: true,
            hedge_mode: None,
            env: None,
            entry_budget: None,
            leverage: None,
            margin_mode: None,
        }
    }
}

fn default_provider() -> String { "Binance".into() }

/// Settings for the bot-wide entry order budget (`api.entryBudget`).
///
/// Every key is optional and defaults to the engine's Binance USD-M numbers.
/// `0` **disables** the mechanism a key names rather than setting a zero
/// limit: `perOrderBurst: 0` means no per-order allowance, `perSec: 0` means no
/// shared bucket (entries are then admitted on the local send counts and the
/// venue's headers alone). Negative values clamp to `0` and therefore disable.
///
/// Carries its own `rename_all` — the attribute is not inherited from
/// `ApiConfig`, and without it every camelCase key below is an unknown field:
/// silently ignored in favour of the defaults, then dropped from the file on
/// the next Lab write (the `TelegramConfig` scar, tested at the bottom of
/// this file).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryBudgetConfig {
    /// Sends one resting entry order may make at once before it is paced —
    /// a placement, an edit, whichever; the allowance follows the order,
    /// not what the strategy is doing with it.
    #[serde(default = "default_per_order_burst")]
    pub per_order_burst: i64,
    /// Past `perOrderBurst`, one send per this many milliseconds per order.
    #[serde(default = "default_per_order_delay_ms")]
    pub per_order_delay_ms: i64,
    /// Shared refill rate of the bot-wide entry bucket, sends per second.
    #[serde(default = "default_per_sec")]
    pub per_sec: f64,
    /// Depth of the shared bucket — how many entry sends may go at once.
    #[serde(default = "default_burst")]
    pub burst: f64,
    /// Share of a short order window — 10 s or less — that entries may
    /// use. The rest is the exit reserve.
    #[serde(default = "default_line_short")]
    pub line_short: f64,
    /// The same for every longer window.
    #[serde(default = "default_line_long")]
    pub line_long: f64,
    /// A fresh placement waits at most this long for room, then is skipped.
    /// `0` is "send it now or skip it": a placement the budget cannot admit
    /// on the tick it was asked for is dropped, one that can go, goes.
    #[serde(default = "default_place_max_wait_ms")]
    pub place_max_wait_ms: i64,
}

fn default_per_order_burst() -> i64 { 20 }
fn default_per_order_delay_ms() -> i64 { 250 }
fn default_per_sec() -> f64 { 15.0 }
fn default_burst() -> f64 { 60.0 }
fn default_line_short() -> f64 { 0.70 }
fn default_line_long() -> f64 { 0.85 }
fn default_place_max_wait_ms() -> i64 { 2000 }

impl Default for EntryBudgetConfig {
    fn default() -> Self {
        Self {
            per_order_burst: default_per_order_burst(),
            per_order_delay_ms: default_per_order_delay_ms(),
            per_sec: default_per_sec(),
            burst: default_burst(),
            line_short: default_line_short(),
            line_long: default_line_long(),
            place_max_wait_ms: default_place_max_wait_ms(),
        }
    }
}

/// Global risk limits.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsConfig {
    pub max_loss_limit: f64,
}

/// Overrides where the trade database lives. Default: the bot's own
/// `~/.tradectl/bot/<bot>/trades.db`.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct DbConfig {
    pub path: String,
}

/// Logging configuration.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogConfig {
    /// Optional base directory; files land at `<base>/<bot>/<bot>.YYYY-MM-DD.log`.
    /// Default: the bot's own `~/.tradectl/bot/<bot>/logs/`.
    #[serde(default)]
    pub path: Option<String>,

    /// trace / debug / info / warn / error. Default: "info".
    #[serde(default = "default_level")]
    pub level: String,

    /// Days of history to retain (compressed + uncompressed).
    /// `0` disables file logging entirely. Default: 30.
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,

    /// Disable wall-clock timestamps in log lines (replay determinism).
    #[serde(default, alias = "no_timestamp")]
    pub no_timestamp: bool,
}

fn default_level() -> String { "info".into() }
fn default_retention_days() -> u32 { 30 }

/// A single strategy entry in the `strats` array.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StratEntry {
    /// Stable per-entry identity (`st_xxxxxxxx`), assigned by the bot at
    /// config load/import when absent and persisted back. Names are NOT
    /// unique (same-named variants are supported), so every API that
    /// modifies an entry addresses it by this id when available. Never
    /// user-edited; imports that clone an entry get a fresh id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub strategy_type: String,
    pub market_type: String,
    /// Trading direction: `LONG` or `SHORT`. Defaults to `LONG`.
    #[serde(default)]
    pub direction: Side,
    /// Skip this strategy entirely on run. Useful for keeping tuned variants
    /// in the config file without executing them. Defaults to `false`.
    #[serde(default)]
    pub disable: bool,
    /// Paper-trading mode. Defaults to `false`.
    #[serde(default)]
    pub is_emulator: bool,
    /// Maximum number of open positions + pending entries for this strategy.
    /// 0 = unlimited (default).
    #[serde(default)]
    pub max_order_count: usize,
    /// Hold the SL client-side instead of placing it as STOP_MARKET on the
    /// exchange. Avoids reduce-only-surplus auto-cancels on Binance USDM when
    /// multiple strategies share a symbol. Defaults to `false`.
    #[serde(default)]
    pub virtual_sl: bool,
    #[serde(default)]
    pub pairs: Vec<String>,
    /// Send per-trade notifications (entry fills, close summaries) for this
    /// strategy. Defaults to `true`. System alerts, errors, and status
    /// messages are always delivered regardless of this flag.
    #[serde(default = "default_true")]
    pub notify: bool,
    /// Strategy source: `"marketplace"` or `"local"` (default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Pinned marketplace version. Omitted = latest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Shadow parameter optimization config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowConfig>,
    /// Strategy-specific parameters (variable per strategy type).
    #[serde(flatten)]
    pub params: HashMap<String, serde_json::Value>,
}

impl StratEntry {
    /// The entry's `ml` block (order-size multiplier), if any. See [`crate::types::ml`].
    pub fn ml(&self) -> Result<Option<crate::types::ml::MlConfig>, String> {
        crate::types::ml::ml_from_params(&self.params)
    }
}

/// Shadow parameter optimization configuration.
///
/// Runs alternative parameter sets on paper alongside the live strategy,
/// tracking metrics and periodically reporting outperformers.
///
/// Supports two modes of variant specification:
/// - **Explicit variants**: `"variants": [{"name": "v1", "params": {...}}]`
/// - **Range-based**: Inline param ranges generate cartesian product automatically.
///   ```json
///   "shadow": {
///       "enabled": true,
///       "entryDistance": {"min": 0.20, "max": 0.40, "step": 0.02},
///       "takeProfit": {"min": 0.12, "max": 0.25, "step": 0.01}
///   }
///   ```
///   Call [`ShadowConfig::expand_ranges`] to generate variants from ranges.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub variants: Vec<ShadowVariant>,
    /// Evaluation window in seconds. Metrics reset after this period. Default: 86400 (24h).
    #[serde(default = "default_evaluation_window")]
    pub evaluation_window_secs: u64,
    /// Minimum number of trades before a variant is reported. Default: 10.
    #[serde(default = "default_min_trades")]
    pub min_trades: usize,
    /// How often to log/broadcast shadow results in seconds. Default: 60.
    #[serde(default = "default_report_interval")]
    pub report_interval_secs: u64,
    /// Shadow-only mode: suppress live entries until a promotion is applied.
    /// Shadow variants paper-trade normally; real orders only start after promotion.
    #[serde(default)]
    pub shadow_only: bool,
    /// Promotion configuration for auto/manual/agent param rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion: Option<PromotionConfig>,
    /// Constraints between range parameters (e.g. `chaseSensitivity < entryDistance`).
    /// Applied during [`expand_ranges`] to prune invalid combinations.
    #[serde(default)]
    pub constraints: Vec<ShadowConstraint>,
    /// Parameter names to collapse when variant groups are idle (zero trades).
    /// For each listed param, groups sharing all other params are collapsed to
    /// the minimum value only. Reduces active variant count at runtime.
    /// Example: `["takeProfit"]` — only test min TP when entry hasn't triggered.
    #[serde(default)]
    pub prune_when_idle: Vec<String>,
    /// Inline parameter ranges (captured via serde flatten).
    /// Keys with `{"min": f64, "max": f64, "step": f64}` values are treated as ranges.
    #[serde(flatten, default)]
    pub ranges: HashMap<String, serde_json::Value>,
    /// Staleness detection for live parameters (opt-in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staleness: Option<StalenessConfig>,
    /// Edge decay detection and kill switch (opt-in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_decay: Option<EdgeDecayConfig>,
}

/// A constraint between two range parameters.
///
/// During [`ShadowConfig::expand_ranges`], combinations where the constraint
/// is violated are pruned from the cartesian product.
///
/// ```json
/// { "left": "chaseSensitivity", "op": "<", "right": "entryDistance" }
/// ```
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ShadowConstraint {
    pub left: String,
    /// Comparison operator: `"<"`, `"<="`, `">"`, `">="`.
    pub op: String,
    pub right: String,
}

impl ShadowConfig {
    /// More than this many combinations of the ranges are refused.
    pub const MAX_RANGE_VARIANTS: usize = 10_000;

    /// Expand inline parameter ranges into explicit variants via cartesian product.
    ///
    /// Range params are objects with `min`, `max`, `step` keys:
    /// ```json
    /// "entryDistance": {"min": 0.20, "max": 0.40, "step": 0.02}
    /// ```
    ///
    /// Generates all combinations and appends them to `self.variants`.
    /// No-op if no valid ranges are found.
    pub fn expand_ranges(&mut self) {
        let mut range_params: Vec<(String, Vec<f64>)> = Vec::new();

        for (key, val) in &self.ranges {
            if let Some(obj) = val.as_object() {
                if let (Some(min), Some(max), Some(step)) = (
                    obj.get("min").and_then(|v| v.as_f64()),
                    obj.get("max").and_then(|v| v.as_f64()),
                    obj.get("step").and_then(|v| v.as_f64()),
                ) {
                    if step > 0.0 && max >= min {
                        let mut values = Vec::new();
                        let mut v = min;
                        // epsilon tolerance for float rounding at boundary
                        while v <= max + step * 0.01 && values.len() <= Self::MAX_RANGE_VARIANTS {
                            values.push((v * 1e8).round() / 1e8);
                            v += step;
                        }
                        range_params.push((key.clone(), values));
                    }
                }
            }
        }

        if range_params.is_empty() {
            return;
        }
        // A step too fine would take all the memory before anything trades.
        let count = range_params.iter().fold(1usize, |n, (_, v)| n.saturating_mul(v.len()));
        if count > Self::MAX_RANGE_VARIANTS {
            log::error!("[shadow] the ranges make {count} variants, more than {}: none is run. Use larger steps", Self::MAX_RANGE_VARIANTS);
            return;
        }

        // Sort by param name for deterministic variant ordering
        range_params.sort_by(|a, b| a.0.cmp(&b.0));

        // Cartesian product of all ranges
        let mut combos: Vec<Vec<(&str, f64)>> = vec![vec![]];
        for (param_name, values) in &range_params {
            let mut next = Vec::with_capacity(combos.len() * values.len());
            for combo in &combos {
                for &val in values {
                    let mut c = combo.clone();
                    c.push((param_name.as_str(), val));
                    next.push(c);
                }
            }
            combos = next;
        }

        // Filter combos by constraints (e.g. chaseSensitivity < entryDistance)
        let before = combos.len();
        if !self.constraints.is_empty() {
            combos.retain(|combo| {
                for c in &self.constraints {
                    let lv = combo.iter().find(|(k, _)| *k == c.left.as_str()).map(|(_, v)| *v);
                    let rv = combo.iter().find(|(k, _)| *k == c.right.as_str()).map(|(_, v)| *v);
                    if let (Some(l), Some(r)) = (lv, rv) {
                        let ok = match c.op.as_str() {
                            "<" => l < r,
                            "<=" => l <= r,
                            ">" => l > r,
                            ">=" => l >= r,
                            _ => true,
                        };
                        if !ok { return false; }
                    }
                }
                true
            });
        }
        let after = combos.len();
        if before != after {
            log::info!(
                "[shadow] constraints pruned {} → {} variants (removed {})",
                before, after, before - after,
            );
        }

        // Convert to ShadowVariant and append
        for combo in combos {
            let name = combo.iter()
                .map(|(k, v)| format!("{}={}", k, v))
                .collect::<Vec<_>>()
                .join("_");
            let params: HashMap<String, serde_json::Value> = combo.into_iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::from(v)))
                .collect();
            self.variants.push(ShadowVariant { name, params });
        }
    }
}

fn default_evaluation_window() -> u64 { 86400 }
fn default_min_trades() -> usize { 10 }
fn default_report_interval() -> u64 { 60 }

/// A named parameter variant for shadow optimization.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ShadowVariant {
    pub name: String,
    /// Parameter overrides. Merged on top of the base strategy params.
    pub params: HashMap<String, serde_json::Value>,
}

/// Promotion configuration for shadow parameter rotation.
///
/// Controls when and how a winning shadow variant's params replace the live strategy.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromotionConfig {
    /// `"off"` (default), `"auto"`, `"manual"`, or `"agent"`.
    #[serde(default = "default_promotion_mode")]
    pub mode: String,
    /// Minimum absolute score for a variant to be promotion-eligible.
    #[serde(default)]
    pub min_score: f64,
    /// Candidate score must exceed live baseline by at least this margin.
    #[serde(default = "default_min_margin")]
    pub min_margin: f64,
    /// Reject candidates whose max drawdown exceeds this percentage.
    #[serde(default = "default_max_drawdown")]
    pub max_drawdown_pct: f64,
    /// Only promote when no position is open. Default: true.
    #[serde(default = "default_true")]
    pub require_no_position: bool,
    /// Minimum seconds between promotions per symbol. Default: 3600.
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: u64,
    /// After promotion, add old live params as a shadow variant. Default: true.
    #[serde(default = "default_true")]
    pub track_live_as_variant: bool,
    /// Maximum promotions per evaluation window. Default: 1.
    #[serde(default = "default_max_promotions")]
    pub max_promotions_per_window: usize,
    /// Minimum trades specifically for promotion eligibility.
    /// When set, overrides shadow.minTrades for promotion decisions only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_trades_for_promotion: Option<usize>,
    /// Minimum Sharpe ratio (mean_return / std_dev) for promotion eligibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_sharpe: Option<f64>,
    // ── Burst mode fields ────────────────────────────────────────
    /// Completed round-trips needed to trigger burst promotion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst_trades: Option<u32>,
    /// Time window for burst detection (ms from variant's first trade in window).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst_window_ms: Option<u64>,
    /// Consecutive losses on promoted variant before demotion back to shadow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_losses: Option<u32>,
    /// Penalty duration (seconds) after demotion — variant excluded from re-promotion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_penalty_secs: Option<u64>,
    /// Max concurrent promoted variants per symbol. Default: 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_promotions: Option<usize>,
    /// Seconds without an entry fill before a burst variant is auto-demoted. 0/None = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_demote_secs: Option<u64>,
    /// Penalty duration (seconds) after idle demotion — variant excluded from re-promotion.
    /// Defaults to loss_penalty_secs if not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_penalty_secs: Option<u64>,
}

fn default_promotion_mode() -> String { "off".to_string() }
fn default_min_margin() -> f64 { 0.3 }
fn default_max_drawdown() -> f64 { 15.0 }
fn default_cooldown() -> u64 { 3600 }
fn default_max_promotions() -> usize { 1 }

impl PromotionConfig {
    pub fn is_enabled(&self) -> bool {
        self.mode != "off"
    }
}

/// A shadow variant that has been identified as a promotion candidate.
#[derive(Debug, Clone)]
pub struct PromotionCandidate {
    pub symbol: String,
    pub strategy_name: String,
    pub variant_name: String,
    pub variant_params: crate::Params,
    pub variant_score: f64,
    pub variant_pnl_pct: f64,
    pub variant_max_dd_pct: f64,
    pub variant_trade_count: usize,
    pub live_score: f64,
    pub margin: f64,
    pub timestamp_ms: u64,
    pub variant_sharpe: f64,
    pub live_params_age_secs: Option<u64>,
    pub live_score_trend: Option<Vec<f64>>,
}

/// Decision outcome for a promotion candidate.
#[derive(Debug, Clone)]
pub enum PromotionDecision {
    Approve,
    Reject { reason: String },
    /// Fall back to manual mode (ask user via Telegram).
    Defer,
}

/// Feedback from a demoted promoted variant back to the shadow engine.
#[derive(Debug, Clone)]
pub struct PromotionDemoted {
    pub symbol: String,
    pub variant_name: String,
    pub variant_params: crate::Params,
    pub reason: String,
    pub penalty_secs: u64,
}

/// Staleness detection for live parameters.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StalenessConfig {
    /// Number of recent evaluation windows to track for rolling score. Default: 3.
    #[serde(default = "default_staleness_window_count")]
    pub window_count: usize,
    /// Alert when rolling live score drops below this. Default: 0.0.
    #[serde(default)]
    pub score_threshold: f64,
    /// Alert when live score declines by this % from rolling peak. Default: 50.0.
    #[serde(default = "default_decline_pct")]
    pub decline_pct: f64,
    /// Alert when live params have been active longer than this (seconds). 0 = disabled.
    #[serde(default)]
    pub max_age_secs: u64,
}

fn default_staleness_window_count() -> usize { 3 }
fn default_decline_pct() -> f64 { 50.0 }

/// Edge decay detection and kill switch.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeDecayConfig {
    /// Score threshold: both live and best variant must be below this. Default: 0.0.
    #[serde(default)]
    pub score_threshold: f64,
    /// Consecutive evaluation windows below threshold before action. Default: 3.
    #[serde(default = "default_consecutive_windows")]
    pub consecutive_windows: usize,
    /// Action: `"pause"` (suppress entries) or `"notify"` (alert only). Default: `"pause"`.
    #[serde(default = "default_edge_action")]
    pub action: String,
}

fn default_consecutive_windows() -> usize { 3 }
fn default_edge_action() -> String { "pause".to_string() }

/// Recorded promotion event (for history / audit trail).
#[derive(Debug, Clone)]
pub struct PromotionRecord {
    pub timestamp_ms: u64,
    pub symbol: String,
    pub strategy_name: String,
    pub from_variant: String,
    pub to_variant: String,
    pub from_score: f64,
    pub to_score: f64,
    pub mode: String,
    pub approved: bool,
}

impl StratEntry {
    /// Get a float param by key.
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.params.get(key).and_then(|v| v.as_f64())
    }

    /// Get a float param with a default.
    pub fn get_f64_or(&self, key: &str, default: f64) -> f64 {
        self.get_f64(key).unwrap_or(default)
    }

    /// Get a bool param by key.
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.params.get(key).and_then(|v| v.as_bool())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lowering leverage to a symbol's maximum is on unless the config
    /// says `false`.
    #[test]
    fn auto_adjust_leverage_is_on_by_default() {
        let on: ApiConfig = serde_json::from_str(r#"{"provider":"Binance"}"#).unwrap();
        assert!(on.auto_adjust_leverage);
        assert!(ApiConfig::default().auto_adjust_leverage);
        let off: ApiConfig = serde_json::from_str(r#"{"provider":"Binance","autoAdjustLeverage":false}"#).unwrap();
        assert!(!off.auto_adjust_leverage);
    }

    #[test]
    fn parse_strat_entry() {
        let json = r#"{
            "name": "test",
            "type": "Bollinger",
            "marketType": "INVERSE",
            "isEmulator": false,
            "pairs": ["BNBUSD_PERP"],
            "SL": 0.5,
            "stopLoss": -0.5,
            "orderSize": 1.433,
            "extraFlag": true
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();

        assert_eq!(entry.name, "test");
        assert_eq!(entry.strategy_type, "Bollinger");
        assert!(!entry.is_emulator);
        assert_eq!(entry.direction, Side::Long); // default
        assert_eq!(entry.get_f64("SL"), Some(0.5));
        assert_eq!(entry.get_f64_or("stopLoss", 0.0), -0.5);
        assert_eq!(entry.get_bool("extraFlag"), Some(true));
    }

    #[test]
    fn retired_reducer_keys_still_load() {
        let json = r#"{
            "name": "old",
            "type": "Shot",
            "marketType": "LINEAR",
            "pairs": ["BTCUSDT"],
            "enablePriceReducer": true,
            "tpReducerStartDelay": 0.1,
            "tpReducerStepDelay": 0.3,
            "tpReducerWorkInterval": 1,
            "tpReducerFinishPrice": 0.2
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.name, "old");
    }

    #[test]
    fn disable_defaults_to_false() {
        let json = r#"{
            "name": "test",
            "type": "Demo",
            "marketType": "LINEAR",
            "pairs": ["BTCUSDT"]
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();
        assert!(!entry.disable);
    }

    #[test]
    fn parse_disable_true() {
        let json = r#"{
            "name": "test",
            "type": "Demo",
            "marketType": "LINEAR",
            "disable": true,
            "pairs": ["BTCUSDT"]
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();
        assert!(entry.disable);
    }

    #[test]
    fn is_emulator_defaults_to_false() {
        let json = r#"{
            "name": "test",
            "type": "Demo",
            "marketType": "LINEAR",
            "pairs": ["BTCUSDT"]
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();
        assert!(!entry.is_emulator);
        assert_eq!(entry.direction, Side::Long);
    }

    #[test]
    fn parse_direction_short() {
        let json = r#"{
            "name": "test",
            "type": "Demo",
            "marketType": "LINEAR",
            "direction": "SHORT",
            "pairs": ["BTCUSDT"]
        }"#;
        let entry: StratEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.direction, Side::Short);
    }

    #[test]
    fn parse_direction_case_insensitive() {
        for val in &["LONG", "Long", "long", "SHORT", "Short", "short"] {
            let json = format!(r#"{{
                "name": "test",
                "type": "Demo",
                "marketType": "LINEAR",
                "direction": "{}",
                "pairs": ["BTCUSDT"]
            }}"#, val);
            let entry: StratEntry = serde_json::from_str(&json).unwrap();
            if val.to_uppercase() == "LONG" {
                assert_eq!(entry.direction, Side::Long);
            } else {
                assert_eq!(entry.direction, Side::Short);
            }
        }
    }

    // ── Shadow config tests ────────────────────────────────────────

    #[test]
    fn shadow_parse_explicit_variants() {
        let json = r#"{
            "enabled": true,
            "variants": [
                {"name": "v1", "params": {"entryDistance": 0.3, "takeProfit": 0.2}},
                {"name": "v2", "params": {"entryDistance": 0.4}}
            ],
            "evaluationWindowSecs": 3600,
            "minTrades": 5,
            "reportIntervalSecs": 30
        }"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        assert!(sc.enabled);
        assert_eq!(sc.variants.len(), 2);
        assert_eq!(sc.variants[0].name, "v1");
        assert_eq!(sc.evaluation_window_secs, 3600);
        assert_eq!(sc.min_trades, 5);
        assert_eq!(sc.report_interval_secs, 30);
    }

    #[test]
    fn shadow_parse_range_config() {
        let json = r#"{
            "enabled": true,
            "entryDistance": {"min": 0.20, "max": 0.24, "step": 0.02},
            "takeProfit": {"min": 0.10, "max": 0.12, "step": 0.01}
        }"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        assert!(sc.enabled);
        assert!(sc.variants.is_empty());
        assert_eq!(sc.ranges.len(), 2);
        assert!(sc.ranges.contains_key("entryDistance"));
        assert!(sc.ranges.contains_key("takeProfit"));
    }

    #[test]
    fn shadow_expand_ranges_cartesian_product() {
        let json = r#"{
            "enabled": true,
            "entryDistance": {"min": 0.20, "max": 0.24, "step": 0.02},
            "takeProfit": {"min": 0.10, "max": 0.12, "step": 0.01}
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();

        // entryDistance: 0.20, 0.22, 0.24 = 3 values
        // takeProfit: 0.10, 0.11, 0.12 = 3 values
        // 3 × 3 = 9 variants
        assert_eq!(sc.variants.len(), 9);

        // Sorted by param name, so entryDistance comes first
        assert!(sc.variants[0].name.starts_with("entryDistance="));
        assert!(sc.variants[0].name.contains("takeProfit="));

        // Check first and last variant values
        let first = &sc.variants[0];
        assert_eq!(first.params.get("entryDistance").unwrap().as_f64().unwrap(), 0.2);
        assert_eq!(first.params.get("takeProfit").unwrap().as_f64().unwrap(), 0.1);

        let last = &sc.variants[8];
        assert_eq!(last.params.get("entryDistance").unwrap().as_f64().unwrap(), 0.24);
        assert_eq!(last.params.get("takeProfit").unwrap().as_f64().unwrap(), 0.12);
    }

    #[test]
    fn shadow_ranges_of_millions_of_steps_make_no_variant() {
        for step in ["0.00001", "1e-300"] {
            let mut sc: ShadowConfig = serde_json::from_str(&format!(
                r#"{{"enabled": true, "takeProfit": {{"min": 0.1, "max": 5, "step": {step}}}, "stopLoss": {{"min": 0.1, "max": 5, "step": {step}}}}}"#
            ))
            .unwrap();
            sc.expand_ranges();
            assert!(sc.variants.is_empty());
        }
    }

    #[test]
    fn shadow_expand_ranges_single_param() {
        let json = r#"{
            "enabled": true,
            "takeProfit": {"min": 0.10, "max": 0.13, "step": 0.01}
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();

        // 0.10, 0.11, 0.12, 0.13 = 4 variants
        assert_eq!(sc.variants.len(), 4);
        assert_eq!(sc.variants[0].name, "takeProfit=0.1");
        assert_eq!(sc.variants[3].name, "takeProfit=0.13");
    }

    #[test]
    fn shadow_expand_ranges_preserves_explicit_variants() {
        let json = r#"{
            "enabled": true,
            "variants": [{"name": "manual", "params": {"x": 1.0}}],
            "takeProfit": {"min": 0.10, "max": 0.11, "step": 0.01}
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();

        // 1 explicit + 2 from range
        assert_eq!(sc.variants.len(), 3);
        assert_eq!(sc.variants[0].name, "manual");
        assert_eq!(sc.variants[1].name, "takeProfit=0.1");
        assert_eq!(sc.variants[2].name, "takeProfit=0.11");
    }

    #[test]
    fn shadow_expand_ranges_no_ranges_is_noop() {
        let json = r#"{
            "enabled": true,
            "variants": [{"name": "v1", "params": {"x": 1.0}}]
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();
        assert_eq!(sc.variants.len(), 1);
    }

    #[test]
    fn shadow_expand_ranges_invalid_range_ignored() {
        // step = 0 and max < min should be ignored
        let json = r#"{
            "enabled": true,
            "bad1": {"min": 0.5, "max": 0.3, "step": 0.1},
            "bad2": {"min": 0.1, "max": 0.5, "step": 0.0},
            "bad3": {"min": 0.1, "max": 0.5}
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();
        assert_eq!(sc.variants.len(), 0);
    }

    #[test]
    fn shadow_defaults() {
        let json = r#"{"enabled": true}"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        assert_eq!(sc.evaluation_window_secs, 86400);
        assert_eq!(sc.min_trades, 10);
        assert_eq!(sc.report_interval_secs, 60);
        assert!(sc.variants.is_empty());
        assert!(sc.ranges.is_empty());
        assert!(sc.promotion.is_none());
        assert!(sc.constraints.is_empty());
        assert!(sc.prune_when_idle.is_empty());
    }

    #[test]
    fn shadow_constraints_prune_invalid_combos() {
        let json = r#"{
            "enabled": true,
            "entryDistance": {"min": 0.10, "max": 0.30, "step": 0.10},
            "chaseSensitivity": {"min": 0.10, "max": 0.30, "step": 0.10},
            "constraints": [{"left": "chaseSensitivity", "op": "<", "right": "entryDistance"}]
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();

        // ED: 0.10, 0.20, 0.30 (3 values)
        // CS: 0.10, 0.20, 0.30 (3 values)
        // Without constraints: 3 × 3 = 9
        // With CS < ED:
        //   ED=0.10 → no valid CS (0 combos)
        //   ED=0.20 → CS=0.10 (1 combo)
        //   ED=0.30 → CS=0.10, 0.20 (2 combos)
        // Total = 3 combos
        assert_eq!(sc.variants.len(), 3);

        // Verify the combos
        let combos: Vec<(f64, f64)> = sc.variants.iter().map(|v| {
            let cs = v.params["chaseSensitivity"].as_f64().unwrap();
            let ed = v.params["entryDistance"].as_f64().unwrap();
            (cs, ed)
        }).collect();
        assert!(combos.iter().all(|(cs, ed)| cs < ed));
    }

    #[test]
    fn shadow_constraints_multiple() {
        let json = r#"{
            "enabled": true,
            "entryDistance": {"min": 0.10, "max": 0.30, "step": 0.10},
            "chaseSensitivity": {"min": 0.10, "max": 0.30, "step": 0.10},
            "takeProfit": {"min": 0.10, "max": 0.30, "step": 0.10},
            "constraints": [
                {"left": "chaseSensitivity", "op": "<", "right": "entryDistance"},
                {"left": "takeProfit", "op": "<", "right": "entryDistance"}
            ]
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();

        // Every variant must satisfy both CS < ED and TP < ED
        for v in &sc.variants {
            let cs = v.params["chaseSensitivity"].as_f64().unwrap();
            let ed = v.params["entryDistance"].as_f64().unwrap();
            let tp = v.params["takeProfit"].as_f64().unwrap();
            assert!(cs < ed, "cs={} < ed={}", cs, ed);
            assert!(tp < ed, "tp={} < ed={}", tp, ed);
        }

        // ED=0.10 → 0 (no valid CS or TP)
        // ED=0.20 → CS=0.10, TP=0.10 → 1×1 = 1
        // ED=0.30 → CS=0.10,0.20, TP=0.10,0.20 → 2×2 = 4
        // Total = 5
        assert_eq!(sc.variants.len(), 5);
    }

    #[test]
    fn shadow_constraints_no_match_prunes_all() {
        // All combos have TP >= ED, so constraint TP < ED prunes everything
        let json = r#"{
            "enabled": true,
            "entryDistance": {"min": 0.10, "max": 0.10, "step": 0.10},
            "takeProfit": {"min": 0.10, "max": 0.20, "step": 0.10},
            "constraints": [{"left": "takeProfit", "op": "<", "right": "entryDistance"}]
        }"#;
        let mut sc: ShadowConfig = serde_json::from_str(json).unwrap();
        sc.expand_ranges();
        // ED=0.10, TP=0.10 or 0.20 — neither is < 0.10
        assert_eq!(sc.variants.len(), 0);
    }

    // ── Promotion config tests ────────────────────────────────────

    #[test]
    fn promotion_config_defaults() {
        let json = r#"{}"#;
        let pc: PromotionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(pc.mode, "off");
        assert!(!pc.is_enabled());
        assert_eq!(pc.min_score, 0.0);
        assert_eq!(pc.min_margin, 0.3);
        assert_eq!(pc.max_drawdown_pct, 15.0);
        assert!(pc.require_no_position);
        assert_eq!(pc.cooldown_secs, 3600);
        assert!(pc.track_live_as_variant);
        assert_eq!(pc.max_promotions_per_window, 1);
        assert!(pc.min_trades_for_promotion.is_none());
        assert!(pc.min_sharpe.is_none());
        assert!(pc.idle_demote_secs.is_none());
    }

    #[test]
    fn promotion_config_idle_demote() {
        let json = r#"{"idleDemoteSecs": 30}"#;
        let pc: PromotionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(pc.idle_demote_secs, Some(30));

        // Round-trip
        let serialized = serde_json::to_string(&pc).unwrap();
        let pc2: PromotionConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(pc2.idle_demote_secs, Some(30));
    }

    #[test]
    fn promotion_config_auto() {
        let json = r#"{
            "mode": "auto",
            "minScore": 1.5,
            "minMargin": 0.5,
            "maxDrawdownPct": 10.0,
            "cooldownSecs": 7200,
            "maxPromotionsPerWindow": 2
        }"#;
        let pc: PromotionConfig = serde_json::from_str(json).unwrap();
        assert!(pc.is_enabled());
        assert_eq!(pc.mode, "auto");
        assert_eq!(pc.min_score, 1.5);
        assert_eq!(pc.min_margin, 0.5);
        assert_eq!(pc.max_drawdown_pct, 10.0);
        assert_eq!(pc.cooldown_secs, 7200);
        assert_eq!(pc.max_promotions_per_window, 2);
    }

    #[test]
    fn shadow_config_with_promotion() {
        let json = r#"{
            "enabled": true,
            "evaluationWindowSecs": 3600,
            "minTrades": 5,
            "reportIntervalSecs": 30,
            "promotion": {
                "mode": "manual",
                "minScore": 2.0,
                "minMargin": 0.3
            }
        }"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        assert!(sc.promotion.is_some());
        let pc = sc.promotion.unwrap();
        assert_eq!(pc.mode, "manual");
        assert_eq!(pc.min_score, 2.0);
    }

    #[test]
    fn promotion_config_statistical_fields() {
        let json = r#"{
            "mode": "auto",
            "minScore": 0.5,
            "minTradesForPromotion": 20,
            "minSharpe": 0.5
        }"#;
        let pc: PromotionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(pc.min_trades_for_promotion, Some(20));
        assert_eq!(pc.min_sharpe, Some(0.5));
    }

    #[test]
    fn shadow_config_without_promotion() {
        let json = r#"{"enabled": true}"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        assert!(sc.promotion.is_none());
        assert!(sc.staleness.is_none());
        assert!(sc.edge_decay.is_none());
    }

    #[test]
    fn staleness_config_defaults() {
        let json = r#"{}"#;
        let sc: StalenessConfig = serde_json::from_str(json).unwrap();
        assert_eq!(sc.window_count, 3);
        assert_eq!(sc.score_threshold, 0.0);
        assert_eq!(sc.decline_pct, 50.0);
        assert_eq!(sc.max_age_secs, 0);
    }

    #[test]
    fn edge_decay_config_defaults() {
        let json = r#"{}"#;
        let ec: EdgeDecayConfig = serde_json::from_str(json).unwrap();
        assert_eq!(ec.score_threshold, 0.0);
        assert_eq!(ec.consecutive_windows, 3);
        assert_eq!(ec.action, "pause");
    }

    #[test]
    fn shadow_config_with_staleness_and_edge_decay() {
        let json = r#"{
            "enabled": true,
            "staleness": {
                "windowCount": 5,
                "scoreThreshold": 0.5,
                "declinePct": 30.0,
                "maxAgeSecs": 172800
            },
            "edgeDecay": {
                "scoreThreshold": -1.0,
                "consecutiveWindows": 4,
                "action": "notify"
            }
        }"#;
        let sc: ShadowConfig = serde_json::from_str(json).unwrap();
        let st = sc.staleness.unwrap();
        assert_eq!(st.window_count, 5);
        assert_eq!(st.score_threshold, 0.5);
        assert_eq!(st.decline_pct, 30.0);
        assert_eq!(st.max_age_secs, 172800);
        let ed = sc.edge_decay.unwrap();
        assert_eq!(ed.score_threshold, -1.0);
        assert_eq!(ed.consecutive_windows, 4);
        assert_eq!(ed.action, "notify");
    }
    // --- api.entryBudget ---

    /// Absent block: `None`, and the engine takes its defaults. Existing bot
    /// configs need no change.
    #[test]
    fn entry_budget_is_optional_and_absent_by_default() {
        let cfg: ApiConfig =
            serde_json::from_str(r#"{"provider":"Binance","key":"k","secret":"s"}"#).unwrap();
        assert!(cfg.entry_budget.is_none());
        // And it does not appear in a re-serialised config, so a Lab write
        // does not invent a block the operator never wrote.
        let out = serde_json::to_string(&cfg).unwrap();
        assert!(!out.contains("entryBudget"), "got: {out}");
    }

    /// The documented camelCase keys, parsed from JSON — never built by
    /// struct literal, which would pass with every key misspelled.
    #[test]
    fn entry_budget_parses_the_documented_camel_case_keys() {
        let cfg: ApiConfig = serde_json::from_str(
            r#"{"provider":"Binance","entryBudget":{
                "perOrderBurst":5,"perOrderDelayMs":100,"perSec":10,"burst":30,
                "lineShort":0.6,"lineLong":0.8,"placeMaxWaitMs":1500}}"#,
        )
        .unwrap();
        let b = cfg.entry_budget.expect("block present");
        assert_eq!(b.per_order_burst, 5);
        assert_eq!(b.per_order_delay_ms, 100);
        assert_eq!(b.per_sec, 10.0);
        assert_eq!(b.burst, 30.0);
        assert_eq!(b.line_short, 0.6);
        assert_eq!(b.line_long, 0.8);
        assert_eq!(b.place_max_wait_ms, 1500);
    }

    /// A partial block fills the missing keys with the defaults — and `0` is
    /// carried through as written, because `0` means "off", not "unset".
    #[test]
    fn entry_budget_fills_absent_keys_with_defaults_and_keeps_zero() {
        let cfg: ApiConfig = serde_json::from_str(
            r#"{"provider":"Binance","entryBudget":{"perSec":0}}"#,
        )
        .unwrap();
        let b = cfg.entry_budget.expect("block present");
        assert_eq!(b.per_sec, 0.0, "0 is preserved: it disables the bucket");
        assert_eq!(b, EntryBudgetConfig { per_sec: 0.0, ..Default::default() });
        assert_eq!(b.per_order_burst, 20);
        assert_eq!(b.per_order_delay_ms, 250);
        assert_eq!(b.burst, 60.0);
        assert_eq!(b.line_short, 0.70);
        assert_eq!(b.line_long, 0.85);
        assert_eq!(b.place_max_wait_ms, 2000);
    }

    /// The block survives a Lab round trip with its keys in camelCase, so a
    /// settings write neither drops it nor rewrites it in snake_case (the
    /// `TelegramConfig` scar: an un-renamed nested type parses nothing and
    /// deletes the block from the file).
    #[test]
    fn entry_budget_round_trips_in_camel_case() {
        let cfg: ApiConfig = serde_json::from_str(
            r#"{"provider":"Binance","entryBudget":{"perOrderDelayMs":300}}"#,
        )
        .unwrap();
        let out = serde_json::to_string(&cfg).unwrap();
        assert!(out.contains(r#""entryBudget":{"#), "got: {out}");
        assert!(out.contains(r#""perOrderDelayMs":300"#), "got: {out}");
        assert!(out.contains(r#""placeMaxWaitMs":2000"#), "got: {out}");
        assert!(!out.contains("per_order_delay_ms"), "snake_case leaked: {out}");
        let back: ApiConfig = serde_json::from_str(&out).unwrap();
        assert_eq!(back.entry_budget, cfg.entry_budget);
    }

}

#[cfg(test)]
mod bot_config_name_tests {
    use super::*;

    #[test]
    fn bot_config_name_defaults_to_none_when_absent() {
        let json = r#"{
            "api": { "provider": "Binance", "key": "k", "secret": "s" },
            "strats": []
        }"#;
        let cfg: BotConfig = serde_json::from_str(json).expect("parse");
        assert!(cfg.name.is_none());
    }

    #[test]
    fn bot_config_name_round_trips() {
        let json = r#"{
            "name": "bncm03L",
            "api": { "provider": "Binance", "key": "k", "secret": "s" },
            "strats": []
        }"#;
        let cfg: BotConfig = serde_json::from_str(json).expect("parse");
        assert_eq!(cfg.name.as_deref(), Some("bncm03L"));
    }
}

#[cfg(test)]
mod lab_config_tests {
    use super::{BotConfig, LabConfig};

    #[test]
    fn publish_defaults_to_true_and_public_host_none() {
        let cfg: LabConfig = serde_json::from_str(r#"{}"#).unwrap();
        assert!(cfg.publish);
        assert!(cfg.public_host.is_none());
    }

    #[test]
    fn publish_false_and_public_host_camel_case() {
        let cfg: LabConfig =
            serde_json::from_str(r#"{"publish": false, "publicHost": "bot.example.com"}"#)
                .unwrap();
        assert!(!cfg.publish);
        assert_eq!(cfg.public_host.as_deref(), Some("bot.example.com"));
    }

    #[test]
    fn default_impl_publishes() {
        assert!(LabConfig::default().publish);
        assert!(LabConfig::default().public_host.is_none());
    }

    #[test]
    fn lab_key_parses_and_bot_api_alias_still_works() {
        let base = r#"{"api":{"provider":"Binance"},"strats":[],"#;
        let with_lab: BotConfig =
            serde_json::from_str(&format!("{base}\"lab\":{{\"enable\":true,\"port\":9150}}}}"))
                .unwrap();
        assert_eq!(with_lab.lab.as_ref().unwrap().port, 9150);
        // Deprecated `botApi` alias keeps old configs working.
        let with_alias: BotConfig =
            serde_json::from_str(&format!("{base}\"botApi\":{{\"enable\":true,\"port\":9151}}}}"))
                .unwrap();
        assert_eq!(with_alias.lab.as_ref().unwrap().port, 9151);
    }
}

#[cfg(test)]
mod telegram_config_tests {
    use super::*;

    #[test]
    fn legacy_block_parses_unchanged() {
        // A pre-platform config must parse exactly as before and be treated as
        // legacy/direct mode. TelegramConfig has no rename_all, so its wire
        // keys are snake_case (bot_token / chat_id / send_interval).
        let cfg: TelegramConfig =
            serde_json::from_str(r#"{"bot_token":"123:ABC","chat_id":"999","send_interval":5}"#)
                .unwrap();
        assert_eq!(cfg.bot_token.as_deref(), Some("123:ABC"));
        assert_eq!(cfg.chat_id.as_deref(), Some("999"));
        assert_eq!(cfg.send_interval, 5);
        assert!(cfg.enable, "enable defaults to true for legacy configs");
        assert_eq!(cfg.commands, TelegramCommands::All);
        assert!(cfg.is_legacy());
        assert!(!cfg.is_disabled());
    }

    #[test]
    fn legacy_block_without_send_interval_uses_default() {
        let cfg: TelegramConfig =
            serde_json::from_str(r#"{"bot_token":"t","chat_id":"c"}"#).unwrap();
        assert_eq!(cfg.send_interval, 10);
        assert!(cfg.is_legacy());
    }

    #[test]
    fn enable_false_toggle_is_disabled() {
        // The house convention key is `enable`, not `enabled`.
        let cfg: TelegramConfig = serde_json::from_str(r#"{"enable":false}"#).unwrap();
        assert!(cfg.is_disabled());
        assert!(!cfg.is_legacy(), "no token → not legacy");
        assert!(cfg.bot_token.is_none());
    }

    #[test]
    fn enable_true_no_token_is_platform_optin() {
        // Explicit opt-in to platform mode: enabled but no own token.
        let cfg: TelegramConfig = serde_json::from_str(r#"{"enable":true}"#).unwrap();
        assert!(!cfg.is_disabled());
        assert!(!cfg.is_legacy());
    }

    #[test]
    fn commands_parses_all_variants() {
        let all: TelegramConfig = serde_json::from_str(r#"{"commands":"all"}"#).unwrap();
        assert_eq!(all.commands, TelegramCommands::All);
        let ro: TelegramConfig = serde_json::from_str(r#"{"commands":"read-only"}"#).unwrap();
        assert_eq!(ro.commands, TelegramCommands::ReadOnly);
        let none: TelegramConfig = serde_json::from_str(r#"{"commands":"none"}"#).unwrap();
        assert_eq!(none.commands, TelegramCommands::None);
    }

    #[test]
    fn commands_defaults_to_all_when_absent() {
        let cfg: TelegramConfig = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(cfg.commands, TelegramCommands::All);
        assert!(cfg.enable, "empty object → enabled by default");
    }

    #[test]
    fn round_trips_all_three_shapes() {
        for src in [
            r#"{"bot_token":"t","chat_id":"c","send_interval":7,"commands":"read-only"}"#,
            r#"{"enable":false}"#,
            r#"{"enable":true,"commands":"none"}"#,
        ] {
            let cfg: TelegramConfig = serde_json::from_str(src).unwrap();
            let out = serde_json::to_string(&cfg).unwrap();
            let back: TelegramConfig = serde_json::from_str(&out).unwrap();
            assert_eq!(back.bot_token, cfg.bot_token);
            assert_eq!(back.chat_id, cfg.chat_id);
            assert_eq!(back.send_interval, cfg.send_interval);
            assert_eq!(back.enable, cfg.enable);
            assert_eq!(back.commands, cfg.commands);
        }
    }

    #[test]
    fn platform_shape_omits_token_fields_on_serialize() {
        let cfg: TelegramConfig = serde_json::from_str(r#"{"enable":true}"#).unwrap();
        let out = serde_json::to_string(&cfg).unwrap();
        assert!(!out.contains("bot_token"), "platform shape must not emit bot_token: {out}");
        assert!(!out.contains("chat_id"), "platform shape must not emit chat_id: {out}");
    }

    #[test]
    fn bot_config_with_legacy_telegram_parses() {
        let json = r#"{
            "telegram": { "bot_token": "t", "chat_id": "c" },
            "api": { "provider": "Binance", "key": "k", "secret": "s" },
            "strats": []
        }"#;
        let cfg: BotConfig = serde_json::from_str(json).unwrap();
        let tg = cfg.telegram.unwrap();
        assert!(tg.is_legacy());
    }

    #[test]
    fn bot_config_without_telegram_is_none() {
        let json = r#"{
            "api": { "provider": "Binance", "key": "k", "secret": "s" },
            "strats": []
        }"#;
        let cfg: BotConfig = serde_json::from_str(json).unwrap();
        assert!(cfg.telegram.is_none());
    }

    #[test]
    fn validate_rejects_partial_legacy_block() {
        // token without chat, and chat without token, must both fail fast —
        // otherwise the user's own fill/P&L text silently reroutes through the
        // platform relay.
        let token_only: TelegramConfig =
            serde_json::from_str(r#"{"bot_token":"1:A"}"#).unwrap();
        assert!(token_only.validate().is_err());
        let chat_only: TelegramConfig = serde_json::from_str(r#"{"chat_id":"9"}"#).unwrap();
        assert!(chat_only.validate().is_err());
        // empty-string counts as absent.
        let empty_chat: TelegramConfig =
            serde_json::from_str(r#"{"bot_token":"1:A","chat_id":""}"#).unwrap();
        assert!(empty_chat.validate().is_err());
    }

    #[test]
    fn validate_accepts_complete_and_platform_and_disabled() {
        // Both present (direct), neither present (platform), and disabled all pass.
        let direct: TelegramConfig =
            serde_json::from_str(r#"{"bot_token":"1:A","chat_id":"9"}"#).unwrap();
        assert!(direct.validate().is_ok());
        let platform: TelegramConfig = serde_json::from_str(r#"{"enable":true}"#).unwrap();
        assert!(platform.validate().is_ok());
        // A disabled block is exempt even if half-filled — it sends nothing.
        let disabled_partial: TelegramConfig =
            serde_json::from_str(r#"{"enable":false,"bot_token":"1:A"}"#).unwrap();
        assert!(disabled_partial.validate().is_ok());
    }
}

#[cfg(test)]
mod log_config_tests {
    use super::LogConfig;

    #[test]
    fn empty_object_uses_defaults() {
        let cfg: LogConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.path, None);
        assert_eq!(cfg.level, "info");
        assert_eq!(cfg.retention_days, 30);
        assert!(!cfg.no_timestamp);
    }

    #[test]
    fn legacy_mode_field_is_ignored() {
        let cfg: LogConfig = serde_json::from_str(
            r#"{"path":"/var/log/x","mode":"console_file","level":"debug"}"#,
        )
        .unwrap();
        assert_eq!(cfg.path.as_deref(), Some("/var/log/x"));
        assert_eq!(cfg.level, "debug");
        assert_eq!(cfg.retention_days, 30);
    }

    #[test]
    fn camel_case_retention_days() {
        let cfg: LogConfig =
            serde_json::from_str(r#"{"retentionDays":7}"#).unwrap();
        assert_eq!(cfg.retention_days, 7);
    }

    #[test]
    fn retention_zero_parses() {
        let cfg: LogConfig =
            serde_json::from_str(r#"{"retentionDays":0}"#).unwrap();
        assert_eq!(cfg.retention_days, 0);
    }
}

#[cfg(test)]
mod resource_config_tests {
    use super::{BotConfig, ResourceConfig, ResourceLevel, DEFAULT_RESOURCE_LEVEL};

    /// The default is the whole ladder, close-out included. Pinned as a value
    /// rather than only through `DEFAULT_RESOURCE_LEVEL`, so moving the
    /// constant has to come with a deliberate edit here — this is the one
    /// config value that can close a book nobody asked to close.
    #[test]
    fn the_default_level_is_stop() {
        assert_eq!(DEFAULT_RESOURCE_LEVEL, ResourceLevel::Stop);
    }

    #[test]
    fn resources_empty_block_is_the_default() {
        let cfg: ResourceConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.resolve(), (DEFAULT_RESOURCE_LEVEL, Vec::new()));
    }

    /// A bad block the running doc already has is not "added" when an entry
    /// before it goes and its index moves; a new problem still is.
    #[test]
    fn ml_problems_added_match_by_strategy_id_not_index() {
        use super::{ml_problems, ml_problems_added, BotConfig};
        let doc = |strats: &str| -> BotConfig { serde_json::from_str(&format!(r#"{{"strats":[{strats}]}}"#)).unwrap() };
        let a = r#"{"id":"a","name":"A","type":"shot","marketType":"LINEAR"}"#;
        let bad = r#"{"id":"b","name":"B","type":"shot","marketType":"LINEAR","ml":{"enabled":true,"model":"m.txt","sizeHigh":5}}"#;
        let old = doc(&format!("{a},{bad}"));
        assert_eq!(ml_problems(&old).len(), 1);
        assert!(ml_problems(&old)[0].starts_with("strats[1].ml."), "{:?}", ml_problems(&old));
        assert!(ml_problems_added(&old, &doc(bad)).is_empty(), "removing A must not add B's old problem");
        let worse = r#"{"id":"b","name":"B","type":"shot","marketType":"LINEAR","ml":{"enabled":true,"model":"","sizeHigh":5}}"#;
        let added = ml_problems_added(&old, &doc(worse));
        assert_eq!(added.len(), 1, "{added:?}");
        assert!(added[0].starts_with("strats[0].ml.model"), "{added:?}");
        // Another strategy with the same bad block is new.
        let twin = r#"{"id":"c","name":"B","type":"shot","marketType":"LINEAR","ml":{"enabled":true,"model":"m.txt","sizeHigh":5}}"#;
        assert_eq!(ml_problems_added(&old, &doc(&format!("{a},{bad},{twin}"))).len(), 1);
    }

    #[test]
    fn resources_absent_block_is_the_default() {
        let cfg: BotConfig = serde_json::from_str(r#"{"strats":[]}"#).unwrap();
        assert!(cfg.resources.is_none());
        assert_eq!(
            cfg.resources.unwrap_or_default().resolve().0,
            DEFAULT_RESOURCE_LEVEL,
        );
    }

    /// A typo must not refuse the whole document. This is the failure the
    /// `String` field exists to prevent — a derived enum makes it a hard
    /// serde error on `BotConfig`, not on this one field.
    ///
    /// It falls back to the default, not to `observe`: a config that meant to
    /// name a level and misspelled it must not end up quieter than one that
    /// said nothing at all.
    #[test]
    fn resources_unknown_level_loads_as_the_default_and_says_so() {
        let cfg: BotConfig =
            serde_json::from_str(r#"{"strats":[],"resources":{"level":"hault"}}"#).unwrap();
        let (level, notes) = cfg.resources.unwrap().resolve();
        assert_eq!(level, DEFAULT_RESOURCE_LEVEL);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("hault"), "{}", notes[0]);
        assert!(notes[0].contains(DEFAULT_RESOURCE_LEVEL.as_str()), "{}", notes[0]);
    }

    #[test]
    fn resources_enable_is_read_only_when_level_is_absent() {
        let off: ResourceConfig = serde_json::from_str(r#"{"enable":false}"#).unwrap();
        assert_eq!(off.resolve().0, ResourceLevel::Off);
        let on: ResourceConfig = serde_json::from_str(r#"{"enable":true}"#).unwrap();
        assert_eq!(on.resolve().0, DEFAULT_RESOURCE_LEVEL);

        let both: ResourceConfig =
            serde_json::from_str(r#"{"level":"stop","enable":false}"#).unwrap();
        let (level, notes) = both.resolve();
        assert_eq!(level, ResourceLevel::Stop);
        assert_eq!(notes.len(), 1, "the ignored key is reported: {notes:?}");
    }

    #[test]
    fn resource_levels_are_ordered_by_how_far_they_go() {
        assert!(ResourceLevel::Off < ResourceLevel::Observe);
        assert!(ResourceLevel::Observe < ResourceLevel::Warn);
        assert!(ResourceLevel::Warn < ResourceLevel::Halt);
        assert!(ResourceLevel::Halt < ResourceLevel::Stop);
    }

    #[test]
    fn resource_level_round_trips_through_json() {
        for l in [
            ResourceLevel::Off,
            ResourceLevel::Observe,
            ResourceLevel::Warn,
            ResourceLevel::Halt,
            ResourceLevel::Stop,
        ] {
            let j = serde_json::to_string(&l).unwrap();
            assert_eq!(j, format!("\"{}\"", l.as_str()));
            assert_eq!(serde_json::from_str::<ResourceLevel>(&j).unwrap(), l);
            assert_eq!(ResourceLevel::parse(l.as_str()), Some(l));
        }
        assert_eq!(ResourceLevel::parse("nonsense"), None);
    }
}

#[cfg(test)]
mod disk_level_tests {
    use super::*;

    fn cfg(json: &str) -> ResourceConfig {
        serde_json::from_str(json).expect("the block parses")
    }

    /// The whole precedence table, because the reading decides whether a safety
    /// mechanism runs and the migration path — a config that set `enable`
    /// before `level` existed and later gained `level` — is the ordinary one.
    #[test]
    fn the_two_levels_resolve_independently() {
        let cases: [(&str, ResourceLevel, ResourceLevel); 8] = [
            ("{}", DEFAULT_RESOURCE_LEVEL, DEFAULT_DISK_LEVEL),
            (r#"{"level":"warn"}"#, ResourceLevel::Warn, DEFAULT_DISK_LEVEL),
            (r#"{"disk":"halt"}"#, DEFAULT_RESOURCE_LEVEL, ResourceLevel::Halt),
            (r#"{"enable":true,"disk":"halt"}"#, DEFAULT_RESOURCE_LEVEL, ResourceLevel::Halt),
            // Legacy `enable: false` with no `level` turns off BOTH halves.
            (r#"{"enable":false}"#, ResourceLevel::Off, ResourceLevel::Off),
            (r#"{"enable":false,"disk":"halt"}"#, ResourceLevel::Off, ResourceLevel::Off),
            // `level`'s presence retires `enable` for both halves.
            (r#"{"level":"warn","enable":false}"#, ResourceLevel::Warn, DEFAULT_DISK_LEVEL),
            (
                r#"{"level":"warn","enable":false,"disk":"halt"}"#,
                ResourceLevel::Warn,
                ResourceLevel::Halt,
            ),
        ];
        for (json, mem, disk) in cases {
            let (m, d, _) = cfg(json).resolve_all();
            assert_eq!(m, mem, "memory level for {json}");
            assert_eq!(d, disk, "disk level for {json}");
        }
    }

    /// `{"enable": false, "disk": "halt"}` is a config an operator would
    /// plausibly write meaning "memory off, disk on". It does not mean that,
    /// and the note says so rather than leaving them to find out from a full
    /// disk.
    #[test]
    fn turning_the_guard_off_the_legacy_way_says_it_took_the_disk_half_too() {
        let (_, disk, notes) = cfg(r#"{"enable":false,"disk":"halt"}"#).resolve_all();
        assert_eq!(disk, ResourceLevel::Off);
        assert!(
            notes.iter().any(|n| n.contains("turns off the disk guard too")),
            "the operator has to be told: {notes:?}",
        );
    }

    /// A typo in a caution knob must not brick the bot: `BotConfig` is parsed
    /// as one document, and an unknown variant of a derived enum is a hard
    /// serde error.
    #[test]
    fn an_unknown_disk_level_falls_back_and_says_so() {
        let (_, disk, notes) = cfg(r#"{"disk":"hault"}"#).resolve_all();
        assert_eq!(disk, DEFAULT_DISK_LEVEL);
        assert!(notes.iter().any(|n| n.contains("unknown disk level")), "{notes:?}");
    }
}

#[cfg(test)]
mod leverage_tests {
    use super::*;

    fn api(json: &str) -> Result<ApiConfig, String> {
        serde_json::from_str::<ApiConfig>(json).map_err(|e| e.to_string())
    }

    #[test]
    fn a_whole_number_or_max_parses() {
        assert_eq!(api(r#"{"leverage":10}"#).unwrap().leverage, Some(LeverageTarget::Fixed(10)));
        assert_eq!(api(r#"{"leverage":1}"#).unwrap().leverage, Some(LeverageTarget::Fixed(1)));
        assert_eq!(api(r#"{"leverage":125}"#).unwrap().leverage, Some(LeverageTarget::Fixed(125)));
        assert_eq!(api(r#"{"leverage":"max"}"#).unwrap().leverage, Some(LeverageTarget::Max));
        assert_eq!(api(r#"{"leverage":"MAX"}"#).unwrap().leverage, Some(LeverageTarget::Max));
    }

    #[test]
    fn an_absent_key_is_none_and_is_not_written_back() {
        let a = api("{}").unwrap();
        assert_eq!(a.leverage, None);
        let out = serde_json::to_value(&a).unwrap();
        assert!(out.get("leverage").is_none(), "absent must stay absent: {out}");
    }

    #[test]
    fn margin_mode_takes_two_words_and_is_absent_unless_set() {
        for (word, mode) in [("cross", MarginMode::Cross), ("Isolated", MarginMode::Isolated)] {
            let a = api(&format!(r#"{{"marginMode":"{word}"}}"#)).unwrap();
            assert_eq!(a.margin_mode, Some(mode));
            assert_eq!(serde_json::to_value(&a).unwrap()["marginMode"], mode.as_str());
        }
        let absent = serde_json::to_value(api("{}").unwrap()).unwrap();
        assert!(absent.get("marginMode").is_none(), "absent must stay absent: {absent}");
        for bad in [r#""crossed""#, "true", "null_"] {
            assert!(api(&format!(r#"{{"marginMode":{bad}}}"#)).is_err(), "{bad}");
        }
        let err = api(r#"{"marginMode":"both"}"#).unwrap_err();
        assert!(err.contains("api.marginMode") && err.contains("both"), "{err}");
    }

    #[test]
    fn margin_mode_is_refused_off_binance() {
        let mut c: BotConfig = bot("Binance", None, &[true]);
        c.api.margin_mode = Some(MarginMode::Cross);
        assert!(validate_margin_mode(&c).is_ok());
        for provider in ["bybit", "Hyperliquid"] {
            c.api.provider = provider.into();
            assert!(validate_margin_mode(&c).unwrap_err().contains(provider));
            assert!(check_run_config(&c).iter().any(|e| e.contains("api.marginMode")));
            c.api.margin_mode = None;
            assert!(validate_margin_mode(&c).is_ok());
            c.api.margin_mode = Some(MarginMode::Cross);
        }
    }

    #[test]
    fn ws_compression_is_off_unless_asked_and_written_only_when_on() {
        let a = api("{}").unwrap();
        assert!(!a.ws_compression);
        assert!(serde_json::to_value(&a).unwrap().get("wsCompression").is_none());
        let a = api(r#"{"wsCompression":true}"#).unwrap();
        assert!(a.ws_compression);
        assert_eq!(serde_json::to_value(&a).unwrap()["wsCompression"], true);
    }

    #[test]
    fn trade_lite_is_off_unless_asked_and_written_only_when_on() {
        let a = api("{}").unwrap();
        assert!(!a.trade_lite);
        assert!(serde_json::to_value(&a).unwrap().get("tradeLite").is_none());
        let a = api(r#"{"tradeLite":true}"#).unwrap();
        assert!(a.trade_lite);
        assert_eq!(serde_json::to_value(&a).unwrap()["tradeLite"], true);
    }

    #[test]
    fn it_round_trips() {
        for v in [LeverageTarget::Fixed(20), LeverageTarget::Max] {
            let a = ApiConfig { leverage: Some(v), ..Default::default() };
            let back: ApiConfig = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
            assert_eq!(back.leverage, Some(v));
        }
    }

    /// Every refusal names the value, so the operator can find it in the file.
    #[test]
    fn anything_else_is_refused_with_the_value_in_the_message() {
        for (bad, shown) in [
            ("0", "0"), ("126", "126"), ("-1", "-1"), ("10.5", "10.5"),
            (r#""maximum""#, "maximum"), ("true", "true"), ("4294967306", "4294967306"),
        ] {
            let err = api(&format!(r#"{{"leverage":{bad}}}"#)).expect_err(bad);
            assert!(err.contains(shown) && err.contains("api.leverage"), "{bad}: {err}");
        }
    }

    #[test]
    fn resolve_caps_at_the_symbol_maximum() {
        assert_eq!(LeverageTarget::Fixed(10).resolve(25), 10);
        assert_eq!(LeverageTarget::Fixed(30).resolve(25), 25);
        assert_eq!(LeverageTarget::Max.resolve(25), 25);
    }

    #[test]
    fn validation_reads_enabled_strategies_only() {
        // One enabled paper entry, one disabled live entry: the CLI strips the
        // disabled one, so this is a paper-only bot and "max" is refused.
        let mut c = bot("Binance", Some(LeverageTarget::Max), &[true, false]);
        c.strats[1].disable = true;
        assert!(validate_leverage(&c).is_err());
        // Nothing enabled: nothing trades, nothing to refuse.
        let mut c = bot("Binance", Some(LeverageTarget::Max), &[false]);
        c.strats[0].disable = true;
        assert!(validate_leverage(&c).is_ok());
    }

    fn bot(provider: &str, leverage: Option<LeverageTarget>, emulators: &[bool]) -> BotConfig {
        let mut c = BotConfig::default();
        c.api.provider = provider.to_string();
        c.api.leverage = leverage;
        for &is_emulator in emulators {
            let mut e: StratEntry = serde_json::from_value(serde_json::json!({
                "name": "s", "type": "shot", "marketType": "LINEAR", "pairs": ["BTCUSDT"]
            }))
            .unwrap();
            e.is_emulator = is_emulator;
            c.strats.push(e);
        }
        c
    }

    #[test]
    fn recording_block_defaults_on_and_reads_partial_documents() {
        let c: BotConfig = serde_json::from_value(serde_json::json!({ "strats": [] })).unwrap();
        assert!(c.recording.is_none());
        let r = c.recording.unwrap_or_default();
        assert_eq!((r.enabled, r.depth, r.retention_days, r.max_mb), (true, 20, 365, 8192));

        let c: BotConfig = serde_json::from_value(serde_json::json!({
            "strats": [], "recording": { "depth": 0, "retention_days": 30 }
        }))
        .unwrap();
        let r = c.recording.unwrap();
        assert_eq!((r.enabled, r.depth, r.retention_days, r.max_mb), (true, 0, 30, 8192));
    }

    #[test]
    fn collect_problems_name_their_keys_and_spare_a_trading_bot() {
        let k = CollectConfig { symbols: vec!["BTC USDT".into()], depth: 7, market_type: Some("PERP".into()) };
        let p = k.problems();
        assert_eq!(p.len(), 3, "{p:?}");
        assert!(p[0].starts_with("collect.symbols") && p[1].starts_with("collect.depth") && p[2].starts_with("collect.marketType"));
        assert!(CollectConfig { symbols: vec!["BTCUSDT".into()], depth: 20, market_type: Some("linear".into()) }.problems().is_empty());

        let only: BotConfig = serde_json::from_value(serde_json::json!({
            "api": { "provider": "Binance" }, "strats": [], "collect": { "symbols": ["BTC USDT"], "depth": 7 }
        }))
        .unwrap();
        let e = check_run_config(&only);
        assert!(e.iter().any(|m| m.starts_with("collect.symbols")) && e.iter().any(|m| m.starts_with("collect.depth")), "{e:?}");
    }

    #[test]
    fn collect_block_parses_with_defaults_and_camel_case() {
        let c: BotConfig = serde_json::from_value(serde_json::json!({ "strats": [] })).unwrap();
        assert!(c.collect.is_none());

        let c: BotConfig = serde_json::from_value(serde_json::json!({
            "strats": [], "collect": { "symbols": ["ethusdt", "BTCUSDT", " ", "BTCUSDT"] }
        }))
        .unwrap();
        let mut k = c.collect.unwrap();
        assert_eq!((k.depth, k.market_type.as_deref()), (0, None));
        assert_eq!(k.active_symbols(), vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()]);
        k.symbols = ["kPEPE", "kava", "btc"].map(String::from).to_vec();
        assert_eq!(k.active_symbols(), ["BTC", "KAVA", "kPEPE"]);

        let c: BotConfig = serde_json::from_value(serde_json::json!({
            "strats": [], "collect": { "symbols": ["BTCUSD_PERP"], "depth": 5, "marketType": "INVERSE" }
        }))
        .unwrap();
        let k = c.collect.clone().unwrap();
        assert_eq!((k.depth, k.market_type.as_deref()), (5, Some("INVERSE")));
        // Round trip keeps the block.
        let back: BotConfig = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(back.collect, c.collect);
    }

    #[test]
    fn validation_refuses_other_venues_and_max_without_keys() {
        assert!(validate_leverage(&bot("OKX", None, &[false])).is_ok(), "absent is always fine");
        let e = validate_leverage(&bot("OKX", Some(LeverageTarget::Fixed(10)), &[false])).unwrap_err();
        assert!(e.contains("Binance, Bybit and Hyperliquid only") && e.contains("OKX"), "{e}");
        assert!(validate_leverage(&bot("Bybit", Some(LeverageTarget::Max), &[false])).is_ok());
        assert!(validate_leverage(&bot("Hyperliquid", Some(LeverageTarget::Max), &[false])).is_ok());
        assert!(validate_leverage(&bot("Binance", Some(LeverageTarget::Fixed(10)), &[false])).is_ok());
        assert!(validate_leverage(&bot("binance", Some(LeverageTarget::Max), &[false, true])).is_ok());
        let e = validate_leverage(&bot("Binance", Some(LeverageTarget::Max), &[true, true])).unwrap_err();
        assert!(e.contains("paper-only"), "{e}");
        assert!(
            validate_leverage(&bot("Binance", Some(LeverageTarget::Fixed(10)), &[true])).is_ok(),
            "a number is fine on a paper-only bot"
        );
    }
}

#[cfg(test)]
mod run_config_tests {
    use super::*;

    fn entry(extra: serde_json::Value) -> StratEntry {
        let mut v = serde_json::json!({
            "name": "s", "type": "shot", "marketType": "LINEAR", "pairs": ["BTCUSDT"],
            "isEmulator": true
        });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    fn bot(provider: &str, strats: Vec<StratEntry>) -> BotConfig {
        let mut c = BotConfig::default();
        c.api.provider = provider.to_string();
        c.strats = strats;
        c
    }

    fn paper(extra: serde_json::Value) -> BotConfig {
        bot("Binance", vec![entry(extra)])
    }

    #[test]
    fn a_skeleton_bot_with_no_strategy_passes() {
        assert!(check_run_config(&BotConfig::default()).is_empty());
    }

    #[test]
    fn a_plain_paper_bot_passes() {
        assert!(check_run_config(&paper(serde_json::json!({}))).is_empty());
    }

    #[test]
    fn an_unknown_provider_is_refused() {
        let errors = check_run_config(&bot("OKX", vec![entry(serde_json::json!({}))]));
        assert_eq!(
            errors,
            ["unknown provider 'OKX' — must be one of: Binance, Bybit, Hyperliquid"]
        );
    }

    #[test]
    fn a_misspelled_bybit_env_is_refused() {
        let with = |provider: &str, env: Option<&str>| {
            let mut c = bot(provider, vec![entry(serde_json::json!({}))]);
            c.api.env = env.map(str::to_string);
            check_run_config(&c)
        };
        assert_eq!(
            with("Bybit", Some("dmeo")),
            ["unknown api.env 'dmeo' — must be one of: live, demo, testnet"]
        );
        for ok in [None, Some(""), Some("live"), Some("demo"), Some("Demo"), Some("TESTNET"), Some("test")] {
            assert!(with("Bybit", ok).is_empty(), "{ok:?}");
        }
        assert!(with("Binance", Some("dmeo")).is_empty(), "other venues ignore it");
    }

    #[test]
    fn a_live_binance_or_bybit_entry_needs_both_credentials() {
        for (provider, lower) in [("Binance", "binance"), ("Bybit", "bybit")] {
            let errors = check_run_config(&bot(provider, vec![entry(serde_json::json!({ "isEmulator": false }))]));
            assert_eq!(
                errors,
                [
                    format!("api.key is required for {provider}. Set it in config.json or run `tradectl auth set {lower}`"),
                    format!("api.secret is required for {provider}. Set it in config.json or run `tradectl auth set {lower}`"),
                ]
            );
        }
        let mut c = bot("Binance", vec![entry(serde_json::json!({ "isEmulator": false }))]);
        c.api.key = "k".into();
        c.api.secret = "s".into();
        assert!(check_run_config(&c).is_empty());
    }

    #[test]
    fn a_live_hyperliquid_entry_needs_wallet_and_signer() {
        let mut c = bot("Hyperliquid", vec![entry(serde_json::json!({ "isEmulator": false }))]);
        assert_eq!(
            check_run_config(&c),
            [
                "api.walletAddress is required for Hyperliquid. Set it in config.json or run `tradectl auth set hyperliquid`",
                "api.privateKey is required for Hyperliquid. Set it in config.json or run `tradectl auth set hyperliquid`",
            ]
        );
        c.api.wallet_address = Some("0xabc".into());
        c.api.private_key = Some("0xdef".into());
        assert!(check_run_config(&c).is_empty());
    }

    #[test]
    fn name_and_type_are_required() {
        let errors = check_run_config(&paper(serde_json::json!({ "name": " ", "type": "" })));
        assert_eq!(errors, ["strats[0].name is required", "strats[0].type is required"]);
    }

    #[test]
    fn spot_is_refused_and_any_case_of_linear_or_inverse_passes() {
        assert_eq!(
            check_run_config(&paper(serde_json::json!({ "marketType": "SPOT" }))),
            ["strats[0].marketType 'SPOT' is invalid — must be LINEAR or INVERSE"]
        );
        for m in ["linear", "Inverse", "INVERSE"] {
            assert!(check_run_config(&paper(serde_json::json!({ "marketType": m }))).is_empty(), "{m}");
        }
    }

    #[test]
    fn pairs_or_a_pair_selector_are_required() {
        assert_eq!(
            check_run_config(&paper(serde_json::json!({ "pairs": [] }))),
            ["strats[0].pairs is empty — at least one pair is required (or configure pairSelector)"]
        );
        let c = paper(serde_json::json!({ "pairs": [], "pairSelector": { "top": 5 } }));
        assert!(check_run_config(&c).is_empty());
    }

    #[test]
    fn hyperliquid_refuses_inverse() {
        for m in ["INVERSE", "inverse"] {
            let c = bot("Hyperliquid", vec![entry(serde_json::json!({ "marketType": m }))]);
            assert_eq!(check_run_config(&c), ["strats[0]: Hyperliquid does not support INVERSE market type"]);
        }
    }

    /// An environment read as another one trades real money on a typo.
    #[test]
    fn hyperliquid_takes_live_and_testnet_only() {
        let mut c = bot("Hyperliquid", vec![entry(serde_json::json!({}))]);
        for ok in [None, Some("live"), Some("Testnet")] {
            c.api.env = ok.map(str::to_string);
            assert!(check_run_config(&c).is_empty(), "{ok:?}");
        }
        for bad in ["demo", "tesnet"] {
            c.api.env = Some(bad.into());
            assert_eq!(
                check_run_config(&c),
                [format!("api.env '{bad}' is not a Hyperliquid environment: use \"live\" or \"testnet\"")]
            );
        }
    }

    #[test]
    fn hyperliquid_has_one_position_per_coin() {
        let mut c = bot("Hyperliquid", vec![
            entry(serde_json::json!({ "direction": "LONG", "isEmulator": false })),
            entry(serde_json::json!({ "direction": "SHORT", "isEmulator": false })),
        ]);
        c.api.wallet_address = Some("0x1".into());
        c.api.private_key = Some("k".into());
        let errors = check_run_config(&c);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("two sub-accounts"));
        c.strats.pop();
        c.api.hedge_mode = Some(true);
        assert_eq!(check_run_config(&c), ["Hyperliquid has no hedge mode: remove api.hedgeMode"]);
    }

    /// A paper strategy keeps a position of its own, on Hyperliquid too.
    #[test]
    fn paper_longs_and_shorts_share_a_coin_on_hyperliquid() {
        let side = |d: &str, paper: bool| entry(serde_json::json!({ "direction": d, "isEmulator": paper }));
        let mut c = bot("Hyperliquid", vec![side("LONG", true), side("SHORT", true)]);
        assert!(check_run_config(&c).is_empty() && !c.requires_hedge_mode());
        c.api.wallet_address = Some("0x1".into());
        c.api.private_key = Some("k".into());
        c.strats = vec![side("LONG", false), side("SHORT", true)];
        assert!(check_run_config(&c).is_empty() && !c.requires_hedge_mode());
        c.strats = vec![side("LONG", false), side("SHORT", false)];
        assert!(check_run_config(&c)[0].contains("two sub-accounts") && c.requires_hedge_mode());
    }

    #[test]
    fn hyperliquid_spot_is_for_paper_longs() {
        let spot = |v: serde_json::Value| {
            let mut e = entry(v);
            e.market_type = "spot".into();
            e
        };
        let long = || spot(serde_json::json!({ "direction": "LONG" }));
        let mut c = bot("Hyperliquid", vec![long()]);
        assert!(check_run_config(&c).is_empty(), "{:?}", check_run_config(&c));
        c.strats = vec![spot(serde_json::json!({ "direction": "SHORT" }))];
        assert_eq!(check_run_config(&c), ["strats[0]: a SHORT needs a perp market, spot can only be bought first"]);
        c.strats = vec![long(), entry(serde_json::json!({}))];
        assert_eq!(check_run_config(&c), ["Hyperliquid spot and perps need a bot each"]);
        c.strats = vec![spot(serde_json::json!({ "direction": "LONG", "isEmulator": false }))];
        assert!(check_run_config(&c).contains(&"strats[0]: Hyperliquid spot is for paper trading only".to_string()));
    }

    #[test]
    fn opposite_directions_on_one_symbol_need_hedge_mode_true() {
        let mut c = bot("Binance", vec![
            entry(serde_json::json!({ "direction": "LONG" })),
            entry(serde_json::json!({ "direction": "SHORT" })),
        ]);
        let want = "strategies with opposite directions (LONG+SHORT) share a symbol but \
                    api.hedgeMode is not set to true — set \"hedgeMode\": true in the api config";
        assert_eq!(check_run_config(&c), [want]);
        c.api.hedge_mode = Some(false);
        assert_eq!(check_run_config(&c), [want]);
        c.api.hedge_mode = Some(true);
        assert!(check_run_config(&c).is_empty());
    }

    #[test]
    fn leverage_rules_are_included() {
        let mut c = bot("OKX", vec![entry(serde_json::json!({}))]);
        c.api.leverage = Some(LeverageTarget::Fixed(10));
        let e = check_run_config(&c);
        assert!(e.iter().any(|e| e == "api.leverage is supported on Binance, Bybit and Hyperliquid only (provider is OKX)"), "{e:?}");
    }

    /// The CLI strips disabled entries before it checks, so a disabled entry
    /// can never refuse a config the CLI would run.
    #[test]
    fn disabled_entries_are_not_read() {
        let mut bad_live = entry(serde_json::json!({
            "marketType": "SPOT", "pairs": [], "isEmulator": false, "direction": "SHORT"
        }));
        bad_live.disable = true;
        let c = bot("Binance", vec![bad_live.clone(), entry(serde_json::json!({}))]);
        assert!(check_run_config(&c).is_empty(), "{:?}", check_run_config(&c));

        // An enabled entry after a disabled one is named by its own index.
        let c = bot("Binance", vec![bad_live, entry(serde_json::json!({ "marketType": "SPOT" }))]);
        assert_eq!(
            check_run_config(&c),
            ["strats[1].marketType 'SPOT' is invalid — must be LINEAR or INVERSE"]
        );
    }

    /// Same result as the CLI's own path: strip the disabled entries, then check.
    #[test]
    fn a_stripped_config_gives_the_same_reasons() {
        let mut off = entry(serde_json::json!({ "isEmulator": false }));
        off.disable = true;
        let c = bot("Binance", vec![entry(serde_json::json!({ "marketType": "SPOT" })), off]);
        let mut stripped = c.clone();
        stripped.strats.retain(|s| !s.disable);
        assert_eq!(check_run_config(&c), check_run_config(&stripped));
    }
}
