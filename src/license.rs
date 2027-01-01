//! What tradectl.com knows about this bot's account, as the engine sees it.
//!
//! tradectl is free: there is no plan, no coin list and no order cap. A bot
//! trades live the same signed in or not, and whether tradectl.com answers or
//! not. Two things come from there: a block (an admin stopped this account or
//! this bot) and whether the user shares trades. The CLI's license thread keeps
//! them up to date over a `watch` channel; the engine only reads it.

use tokio::sync::watch;

/// A signed-in bot's account, as last heard. The default limits nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LicenseState {
    /// tradectl.com said this account or this bot is blocked: why, in its
    /// words. Live strategies open nothing new while it is set.
    pub blocked: Option<String>,
    /// The user shares live trades with the platform (`users.stats_opt_in`).
    /// `None`: not known (a token without the claim, or no valid claims).
    pub share_trades: Option<bool>,
    /// `share_trades` came from a platform answer in this process, not from
    /// the cached token.
    pub confirmed: bool,
}

impl LicenseState {
    /// The one sentence for a block, in the log, the Lab and Telegram;
    /// `None` while nothing is blocked.
    pub fn block_text(&self) -> Option<String> {
        self.blocked.as_ref().map(|why| format!("tradectl.com blocked new live orders of this bot: {why}"))
    }
}

/// `None` = not signed in.
pub type LicenseRx = watch::Receiver<Option<LicenseState>>;
pub type LicenseTx = watch::Sender<Option<LicenseState>>;

/// "A live strategy is running" — set by the engine as strategies start and stop,
/// read by the CLI's license thread to know when to check in.
pub type LiveTx = watch::Sender<bool>;
pub type LiveRx = watch::Receiver<bool>;

/// A fixed license for tests, replay and code-built configs: the receiver never
/// changes and the live flag goes nowhere.
pub fn fixed(state: Option<LicenseState>) -> (LicenseRx, LiveTx) {
    let (tx, rx) = watch::channel(state);
    std::mem::forget(tx);
    let (live_tx, _live_rx) = watch::channel(false);
    (rx, live_tx)
}

/// A license tests can change mid-run: the sender drives the receiver.
pub fn channel(state: Option<LicenseState>) -> (LicenseTx, LicenseRx) {
    watch::channel(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_blocks_nothing_and_shares_nothing() {
        let s = LicenseState::default();
        assert!(s.blocked.is_none() && s.share_trades.is_none() && !s.confirmed);
        assert_eq!(s.block_text(), None);
    }

    #[test]
    fn fixed_receiver_holds_its_value() {
        let (rx, live) = fixed(None);
        assert!(rx.borrow().is_none());
        live.send_replace(true); // nobody listens, must not panic
    }

    #[test]
    fn channel_carries_changes() {
        let (tx, rx) = channel(None);
        tx.send_replace(Some(LicenseState { blocked: Some("Account suspended.".into()), ..Default::default() }));
        assert_eq!(
            rx.borrow().as_ref().and_then(|s| s.block_text()).as_deref(),
            Some("tradectl.com blocked new live orders of this bot: Account suspended."),
        );
    }
}
