use std::collections::HashMap;
use crate::types::Order;
use crate::types::enums::{OrderSide, OrderStatus, Side};
use crate::strategy::{ExitOrder, EntryOrder};

pub type OrderEventCallback = Box<dyn Fn(&Order) + Send + Sync>;

/// Per-entry runner-side metadata kept alongside the raw `Order` in the tracker.
/// This is what was previously fragmented across `entry_exits`, `entry_prices`,
/// `filled_entry_cids`, and `active_entries` in the live runner.
#[derive(Clone, Debug, Default)]
pub struct EntryMetadata {
    /// Multi-slot strategy: which slot id this entry occupies
    /// (`"_"` for single-slot mode).
    pub slot: Option<String>,
    /// Exits (TP/SL) to place once the entry fills.
    pub pending_exits: Vec<ExitOrder>,
    /// Has `on_fill` already been dispatched for this entry?
    /// (Race-fill guard.)
    pub fire_once_fill: bool,
    /// Cumulative filled quantity reported by the exchange; used to derive
    /// per-event fill delta against amendment echoes.
    pub cum_filled_qty: f64,
    /// Entry price recorded at placement time (used by chase-edit logic).
    pub entry_price: f64,
    /// Quantity currently resting — the twin of `entry_price`, maintained
    /// across chase edits for the same reason. On inverse this changes on
    /// *every* chase: quantity there is contracts, `size * price /
    /// contract_size`. `0.0` means "not known", never a real size.
    pub entry_qty: f64,
    /// The order as it stood before the last chase edit. A venue that answers
    /// an edit before it applies it (Bybit) can still fill the order at that
    /// price, with these exits and ML sizes.
    pub previous: Option<BeforeEdit>,
    /// The ML size the order as the venue took it carries (its quantity over
    /// the one without the model), set when a place or a chase edit is acked.
    /// `None`: the model did not size it (×1).
    pub ml_applied: Option<f64>,
    /// The model's own size for the order when it was sized (the coin's cell
    /// at the send or the chase, before a raise hold and `maxOrderUsd`), set
    /// with `ml_applied`. `None`: the model did not size it.
    pub ml_model: Option<f64>,
    /// The order's worth in USD before the Free cap shrank it, set when a
    /// place or a chase edit the cap shrank is acked (`None`: not shrunk).
    /// The ML sizer's shadow mode needs it to book what on mode would send.
    pub pre_cap_usd: Option<f64>,
}

/// An entry as it stood before its last chase edit ([`EntryMetadata::previous`]).
#[derive(Clone, Debug, Default)]
pub struct BeforeEdit {
    pub price: f64,
    pub exits: Vec<ExitOrder>,
    pub ml_applied: Option<f64>,
    pub ml_model: Option<f64>,
    pub pre_cap_usd: Option<f64>,
}

impl EntryMetadata {
    /// The venue took a chase edit to `price` (its new ML sizes and worth
    /// before the cap are set after this).
    pub fn moved(&mut self, price: f64, exits: Vec<ExitOrder>) {
        let was = std::mem::replace(&mut self.pending_exits, exits);
        if !same_price(price, self.entry_price) {
            self.previous = Some(BeforeEdit {
                price: self.entry_price,
                exits: was,
                ml_applied: self.ml_applied,
                ml_model: self.ml_model,
                pre_cap_usd: self.pre_cap_usd,
            });
        }
        self.entry_price = price;
    }

    /// The order as it stood before the last edit, when a fill at
    /// `order_price` is a fill at that price.
    fn before_edit(&self, order_price: f64) -> Option<&BeforeEdit> {
        self.previous.as_ref().filter(|b| self.filled_before_edit(order_price, b.price))
    }

    /// The ML size a fill of the order while it stood at `order_price`
    /// carried: the one from before the last edit when it filled at that price.
    pub fn ml_applied_at(&self, order_price: f64) -> Option<f64> {
        self.before_edit(order_price).map_or(self.ml_applied, |b| b.ml_applied)
    }

    /// The model's own size at the sizing of the order a fill at
    /// `order_price` filled, as [`Self::ml_applied_at`].
    pub fn ml_model_at(&self, order_price: f64) -> Option<f64> {
        self.before_edit(order_price).map_or(self.ml_model, |b| b.ml_model)
    }

    /// The worth before the Free cap of the order a fill at `order_price`
    /// filled, as [`Self::ml_applied_at`].
    pub fn pre_cap_at(&self, order_price: f64) -> Option<f64> {
        self.before_edit(order_price).map_or(self.pre_cap_usd, |b| b.pre_cap_usd)
    }

    fn filled_before_edit(&self, order_price: f64, previous: f64) -> bool {
        same_price(order_price, previous) && !same_price(order_price, self.entry_price)
    }

    /// The exits for a fill of the order while it stood at `order_price`: the
    /// ones from before the last edit when it filled at that price.
    pub fn take_exits(&mut self, order_price: f64) -> Vec<ExitOrder> {
        let now = std::mem::take(&mut self.pending_exits);
        match self.previous.take() {
            Some(b) if self.filled_before_edit(order_price, b.price) => b.exits,
            _ => now,
        }
    }
}

fn same_price(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

/// In-memory order state manager. Tracks orders across all trading pairs.
/// Exchange-specific fill detection is handled by the exchange implementation,
/// which calls the mutation and emit methods on this store.
pub struct OrderTracker {
    orders: HashMap<String, HashMap<String, Order>>,
    entry_metadata: HashMap<String, EntryMetadata>,
    fill_callbacks: Vec<OrderEventCallback>,
    complete_callbacks: Vec<OrderEventCallback>,
    partial_fill_callbacks: Vec<OrderEventCallback>,
}

impl OrderTracker {
    pub fn new() -> Self {
        Self {
            orders: HashMap::new(),
            entry_metadata: HashMap::new(),
            fill_callbacks: Vec::new(),
            complete_callbacks: Vec::new(),
            partial_fill_callbacks: Vec::new(),
        }
    }

    // ── Query ────────────────────────────────────────────────────

    pub fn get_order(&self, symbol: &str, client_order_id: &str) -> Option<&Order> {
        self.orders.get(symbol)?.get(client_order_id)
    }

    // No `get_order_mut`. A tracked `Order` is the placement record and is
    // never written back; everything that changes across a chase lives in
    // `EntryMetadata` (`entry_price`, `entry_qty`). Handing out `&mut Order`
    // would make that a convention instead of a property.

    pub fn get_orders_by_symbol(&self, symbol: &str) -> Option<&HashMap<String, Order>> {
        self.orders.get(symbol)
    }

    pub fn get_all_orders(&self) -> &HashMap<String, HashMap<String, Order>> {
        &self.orders
    }

    pub fn has_open_orders(&self, symbol: &str) -> bool {
        self.orders
            .get(symbol)
            .is_some_and(|m| !m.is_empty())
    }

    // ── Mutation ─────────────────────────────────────────────────

    pub fn track_order(&mut self, order: Order) {
        let key = order
            .client_order_id
            .clone()
            .unwrap_or_else(|| order.order_id.clone());
        self.orders
            .entry(order.symbol.clone())
            .or_default()
            .insert(key, order);
    }

    pub fn remove_order(&mut self, symbol: &str, client_order_id: &str) -> bool {
        let Some(symbol_map) = self.orders.get_mut(symbol) else {
            return false;
        };
        let deleted = symbol_map.remove(client_order_id).is_some();
        if symbol_map.is_empty() {
            self.orders.remove(symbol);
        }
        deleted
    }

    pub fn clear(&mut self) {
        self.orders.clear();
        self.entry_metadata.clear();
    }

    // ── Entry tracking (runner-side) ─────────────────────────────

    /// Track an entry order with its runner-side metadata.
    pub fn track_entry(&mut self, order: Order, metadata: EntryMetadata) {
        let cid = order
            .client_order_id
            .clone()
            .unwrap_or_else(|| order.order_id.clone());
        self.entry_metadata.insert(cid.clone(), metadata);
        self.orders
            .entry(order.symbol.clone())
            .or_default()
            .insert(cid, order);
    }

    /// Is this cid known as a tracked entry (regardless of fill status)?
    pub fn contains_entry(&self, client_order_id: &str) -> bool {
        self.entry_metadata.contains_key(client_order_id)
    }

    /// Read-only access to entry metadata.
    pub fn get_entry_metadata(&self, client_order_id: &str) -> Option<&EntryMetadata> {
        self.entry_metadata.get(client_order_id)
    }

    /// Mutable access to entry metadata for in-place updates
    /// (e.g. updating `cum_filled_qty`).
    pub fn get_entry_metadata_mut(&mut self, client_order_id: &str) -> Option<&mut EntryMetadata> {
        self.entry_metadata.get_mut(client_order_id)
    }

    /// Mark an entry as having dispatched `on_fill`. Returns `true` if this is
    /// the first call (i.e. the caller should run the fill handler) and
    /// `false` if `on_fill` has already been dispatched for this cid.
    pub fn mark_filled(&mut self, client_order_id: &str) -> bool {
        match self.entry_metadata.get_mut(client_order_id) {
            Some(m) if !m.fire_once_fill => {
                m.fire_once_fill = true;
                true
            }
            _ => false,
        }
    }

    /// Remove an entry and its metadata. Returns `true` when both the order
    /// and the metadata were present (the normal case for a tracked entry);
    /// `false` when neither was present. A return of `true` from only one
    /// side would indicate the two maps had drifted — they are maintained
    /// in lockstep by `track_entry`, so that should not happen in practice.
    pub fn remove_entry(&mut self, symbol: &str, client_order_id: &str) -> bool {
        let order_removed = self.remove_order(symbol, client_order_id);
        let meta_removed = self.entry_metadata.remove(client_order_id).is_some();
        debug_assert_eq!(
            order_removed, meta_removed,
            "OrderTracker entry maps drifted for cid {client_order_id}",
        );
        order_removed && meta_removed
    }

    /// Number of entries currently tracked across all symbols.
    pub fn entry_count(&self) -> usize {
        self.entry_metadata.len()
    }

    /// All tracked entry cids (for iteration / cap-check / shutdown sweeps).
    pub fn entry_cids(&self) -> impl Iterator<Item = &String> {
        self.entry_metadata.keys()
    }

    /// Find the cid of an entry by (symbol, slot). Returns `None` if no entry
    /// is currently tracked for that slot.
    pub fn entry_cid_for_slot(&self, symbol: &str, slot: &str) -> Option<String> {
        self.orders.get(symbol)?.keys()
            .find(|cid| self.entry_metadata.get(*cid).is_some_and(|m| m.slot.as_deref() == Some(slot)))
            .cloned()
    }

    /// Is the tracked entry count at or above `max`? `max == 0` means unlimited.
    pub fn is_full(&self, max: usize) -> bool {
        max != 0 && self.entry_count() >= max
    }

    /// Whether any entry is tracked for `symbol`. Allocates nothing.
    pub fn has_entry_for_symbol(&self, symbol: &str) -> bool {
        self.orders.get(symbol).is_some_and(|sm| sm.keys().any(|cid| self.entry_metadata.contains_key(cid)))
    }

    /// All cids currently tracked as entries for a given symbol (regardless of slot).
    pub fn entry_cids_for_symbol(&self, symbol: &str) -> Vec<String> {
        let Some(sm) = self.orders.get(symbol) else { return Vec::new() };
        sm.keys().filter(|cid| self.entry_metadata.contains_key(*cid)).cloned().collect()
    }

    /// The **live** (still-resting) entry orders for one symbol, projected into
    /// the strategy-facing `EntryOrder` shape exposed via
    /// `StrategyContext::entry_orders`.
    ///
    /// The tracker is shared across every symbol a strategy trades, so the
    /// `symbol` filter is what scopes the result to a single coin — this is what
    /// lets a per-symbol live task and a multi-symbol replay instance both see
    /// only the relevant coin's entries.
    ///
    /// Only orders with resting quantity (`New` / `PartiallyFilled`) are
    /// returned. A filled entry can briefly linger in the tracker between its
    /// fill and the runner's `remove_entry`; excluding it by status keeps "live"
    /// literally true, so a chasing strategy never tries to chase an order that
    /// has already filled. The `price`/`filled` reflect the *current* resting
    /// order (post-edit), which is what a chasing strategy should compare
    /// against. The `"_"` single-entry slot sentinel maps back to `None` so the
    /// strategy sees the same `entry_id` it placed with.
    pub fn entry_orders_for_symbol(&self, symbol: &str) -> Vec<EntryOrder> {
        let mut out = Vec::new();
        self.fill_entry_orders_for_symbol(symbol, &mut out);
        out
    }

    /// [`Self::entry_orders_for_symbol`] into `out` (cleared first), so a
    /// caller asking on every tick keeps one buffer.
    pub fn fill_entry_orders_for_symbol(&self, symbol: &str, out: &mut Vec<EntryOrder>) {
        out.clear();
        let Some(sm) = self.orders.get(symbol) else { return };
        out.extend(sm.iter()
            .filter_map(|(cid, order)| {
                let meta = self.entry_metadata.get(cid)?;
                if !matches!(order.status, OrderStatus::New | OrderStatus::PartiallyFilled) {
                    return None;
                }
                Some(EntryOrder {
                    slot: meta.slot.as_deref().filter(|s| *s != "_").map(str::to_string),
                    side: match order.side {
                        OrderSide::Buy => Side::Long,
                        OrderSide::Sell => Side::Short,
                    },
                    // `meta.entry_price` is the runner's canonical current resting
                    // price: it is set at placement and updated to the new price on
                    // every chase-edit (the same field the edit-dedup reads). The
                    // raw `Order.price` is frozen at placement and goes stale after
                    // the first edit, so a chasing strategy reading it would re-chase
                    // every tick.
                    price: meta.entry_price,
                    filled: order.filled_quantity,
                })
            })
            );
    }

    // ── Event Callbacks ──────────────────────────────────────────

    pub fn on_fill(&mut self, cb: OrderEventCallback) {
        self.fill_callbacks.push(cb);
    }

    pub fn on_complete(&mut self, cb: OrderEventCallback) {
        self.complete_callbacks.push(cb);
    }

    pub fn on_partial_fill(&mut self, cb: OrderEventCallback) {
        self.partial_fill_callbacks.push(cb);
    }

    pub fn emit_fill(&self, order: &Order) {
        for cb in &self.fill_callbacks {
            cb(order);
        }
    }

    pub fn emit_complete(&self, order: &Order) {
        for cb in &self.complete_callbacks {
            cb(order);
        }
    }

    pub fn emit_partial_fill(&self, order: &Order) {
        for cb in &self.partial_fill_callbacks {
            cb(order);
        }
    }
}

impl Default for OrderTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrderSide, OrderStatus, OrderType};

    fn make_order(symbol: &str, order_id: &str, client_id: Option<&str>) -> Order {
        Order {
            symbol: symbol.to_string(),
            order_id: order_id.to_string(),
            client_order_id: client_id.map(|s| s.to_string()),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            status: OrderStatus::New,
            price: 50000.0,
            execution_price: 0.0,
            exit_price: 0.0,
            quantity: 1.0,
            filled_quantity: 0.0,
            last_filled_quantity: 0.0,
            profit: 0.0,
            profit_usd: 0.0,
            take_profit_price: 0.0,
            stop_loss_price: 0.0,
            opened_at: 1000,
            closed_at: None,
            commission: 0.0,
            commission_asset: None,
            position_side: None,
        }
    }

    #[test]
    fn track_and_get() {
        let mut tracker = OrderTracker::new();
        let order = make_order("BTCUSDT", "ORD-1", Some("CLIENT-1"));
        tracker.track_order(order);

        assert!(tracker.get_order("BTCUSDT", "CLIENT-1").is_some());
        assert!(tracker.get_order("BTCUSDT", "WRONG").is_none());
    }

    #[test]
    fn track_by_order_id_when_no_client_id() {
        let mut tracker = OrderTracker::new();
        let order = make_order("BTCUSDT", "ORD-1", None);
        tracker.track_order(order);

        assert!(tracker.get_order("BTCUSDT", "ORD-1").is_some());
    }

    #[test]
    fn has_open_orders() {
        let mut tracker = OrderTracker::new();
        assert!(!tracker.has_open_orders("BTCUSDT"));

        tracker.track_order(make_order("BTCUSDT", "ORD-1", Some("C1")));
        assert!(tracker.has_open_orders("BTCUSDT"));
        assert!(!tracker.has_open_orders("ETHUSDT"));
    }

    #[test]
    fn remove_order() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_order("BTCUSDT", "ORD-1", Some("C1")));
        tracker.track_order(make_order("BTCUSDT", "ORD-2", Some("C2")));

        assert!(tracker.remove_order("BTCUSDT", "C1"));
        assert!(tracker.has_open_orders("BTCUSDT"));

        assert!(tracker.remove_order("BTCUSDT", "C2"));
        assert!(!tracker.has_open_orders("BTCUSDT"));
    }

    #[test]
    fn clear_all() {
        let mut tracker = OrderTracker::new();
        tracker.track_order(make_order("BTCUSDT", "ORD-1", Some("C1")));
        tracker.track_order(make_order("ETHUSDT", "ORD-2", Some("C2")));
        tracker.clear();
        assert!(!tracker.has_open_orders("BTCUSDT"));
        assert!(!tracker.has_open_orders("ETHUSDT"));
    }

    #[test]
    fn track_entry_stores_metadata() {
        let mut tracker = OrderTracker::new();
        let order = make_order("BTCUSDT", "ORD-1", Some("CLIENT-1"));
        let meta = EntryMetadata {
            slot: Some("_".into()),
            pending_exits: vec![],
            fire_once_fill: false,
            cum_filled_qty: 0.0,
            entry_price: 50000.0,
            entry_qty: 0.1,
            previous: None,
            ml_applied: None,
            ml_model: None,
            pre_cap_usd: None,
        };
        tracker.track_entry(order, meta);

        assert!(tracker.contains_entry("CLIENT-1"));
        let got = tracker.get_entry_metadata("CLIENT-1").expect("metadata present");
        assert_eq!(got.slot.as_deref(), Some("_"));
        assert_eq!(got.entry_price, 50000.0);
    }

    /// MUTATION: always take `pending_exits`: RED.
    #[test]
    fn a_fill_at_the_price_before_the_edit_takes_the_exits_of_that_price() {
        let exits = |id: &str| vec![ExitOrder { id: id.into(), price: 1.0, size: 1.0, kind: crate::strategy::ExitType::Limit, delay_ms: 0 }];
        let id = |e: Vec<ExitOrder>| e.first().map(|e| e.id.clone());
        let chased = || {
            let mut m = EntryMetadata { entry_price: 100.0, pending_exits: exits("at100"), ..Default::default() };
            m.moved(101.0, exits("at101"));
            m
        };
        assert_eq!(id(chased().take_exits(100.0)).as_deref(), Some("at100"));
        assert_eq!(id(chased().take_exits(101.0)).as_deref(), Some("at101"));
        assert_eq!(id(chased().take_exits(0.0)).as_deref(), Some("at101"), "no order price: the last edit");

        let mut m = chased();
        m.moved(101.0, exits("resized"));
        assert_eq!(m.previous.as_ref().map(|p| p.price), Some(100.0), "a new size at one price is no move");
        m.moved(102.0, exits("at102"));
        assert_eq!(id(m.take_exits(101.0)).as_deref(), Some("resized"));
        assert!(m.take_exits(101.0).is_empty(), "taken once");
    }

    /// A fill at the price before the edit carried the ML sizes and the worth
    /// before the cap of then.
    /// MUTATION: always read `ml_applied`, `ml_model` or `pre_cap_usd`: RED.
    #[test]
    fn a_fill_at_the_price_before_the_edit_carries_the_ml_size_of_then() {
        let mut m = EntryMetadata {
            entry_price: 100.0,
            ml_applied: Some(1.5),
            ml_model: Some(1.5),
            pre_cap_usd: Some(30.0),
            ..Default::default()
        };
        m.moved(101.0, Vec::new());
        (m.ml_applied, m.ml_model, m.pre_cap_usd) = (Some(0.5), Some(0.5), None);
        let at = |m: &EntryMetadata, p: f64| (m.ml_applied_at(p), m.ml_model_at(p), m.pre_cap_at(p));
        assert_eq!(at(&m, 100.0), (Some(1.5), Some(1.5), Some(30.0)));
        assert_eq!(at(&m, 101.0), (Some(0.5), Some(0.5), None));
        assert_eq!(at(&m, 0.0), (Some(0.5), Some(0.5), None), "no order price: the last edit");
        m.moved(101.0, Vec::new());
        (m.ml_applied, m.ml_model, m.pre_cap_usd) = (None, None, Some(40.0));
        assert_eq!(at(&m, 100.0), (Some(1.5), Some(1.5), Some(30.0)), "a new size at one price is no move");
        assert_eq!(at(&m, 101.0), (None, None, Some(40.0)));
    }

    #[test]
    fn entry_orders_for_symbol_projects_live_entries() {
        let mut tracker = OrderTracker::new();

        // Single-entry slot "_" → projected slot None. The projected price comes
        // from `meta.entry_price` (the field the runner keeps current across
        // chase-edits), NOT the frozen `Order.price` — set them to *different*
        // values so this test fails if the projection ever reads the wrong one.
        let mut o1 = make_order("BTCUSDT", "ORD-1", Some("C1"));
        o1.price = 999.0; // stale placement price — must NOT be what we read
        o1.quantity = 2.0;
        o1.filled_quantity = 0.5;
        tracker.track_entry(o1, EntryMetadata { slot: Some("_".into()), entry_price: 100.0, ..Default::default() });

        // Named slot on the same symbol, short side → Sell maps to Side::Short.
        let mut o2 = make_order("BTCUSDT", "ORD-2", Some("C2"));
        o2.side = OrderSide::Sell;
        o2.price = 999.0; // stale placement price
        tracker.track_entry(o2, EntryMetadata { slot: Some("a".into()), entry_price: 200.0, ..Default::default() });

        // A filled-but-not-yet-removed entry must be excluded — "live" means
        // still resting, so a chasing strategy never chases a filled order.
        let mut o_filled = make_order("BTCUSDT", "ORD-4", Some("C4"));
        o_filled.status = OrderStatus::Filled;
        tracker.track_entry(o_filled, EntryMetadata { slot: Some("b".into()), ..Default::default() });

        // Different symbol must not leak into BTCUSDT's projection.
        tracker.track_entry(
            make_order("ETHUSDT", "ORD-3", Some("C3")),
            EntryMetadata { slot: Some("_".into()), ..Default::default() },
        );

        let mut got = tracker.entry_orders_for_symbol("BTCUSDT");
        got.sort_by(|a, b| a.price.partial_cmp(&b.price).unwrap());
        assert_eq!(got.len(), 2);

        assert_eq!(got[0].slot, None, "single-entry \"_\" sentinel maps back to None");
        assert_eq!(got[0].side, Side::Long, "Buy → Long");
        assert_eq!(got[0].price, 100.0);
        // `filled` still comes off the raw `Order`, and correctly so — fills
        // do write `filled_quantity` back. `size` used to sit beside it
        // reading `Order.quantity`, which nothing writes back; it was removed
        // rather than fixed (ABI 11) because no strategy read it.
        assert_eq!(got[0].filled, 0.5);

        assert_eq!(got[1].slot.as_deref(), Some("a"), "named slot preserved");
        assert_eq!(got[1].side, Side::Short, "Sell → Short");
        assert_eq!(got[1].price, 200.0);

        assert_eq!(tracker.entry_orders_for_symbol("ETHUSDT").len(), 1, "symbol isolation");
        assert!(tracker.entry_orders_for_symbol("XRPUSDT").is_empty(), "no entries → empty");
    }

    #[test]
    fn remove_entry_drops_both_order_and_metadata() {
        let mut tracker = OrderTracker::new();
        tracker.track_entry(
            make_order("BTCUSDT", "ORD-1", Some("C1")),
            EntryMetadata::default(),
        );
        assert!(tracker.contains_entry("C1"));

        let removed = tracker.remove_entry("BTCUSDT", "C1");
        assert!(removed);
        assert!(!tracker.contains_entry("C1"));
        assert!(tracker.get_entry_metadata("C1").is_none());
    }

    #[test]
    fn entry_count_reflects_tracked_entries() {
        let mut tracker = OrderTracker::new();
        assert_eq!(tracker.entry_count(), 0);

        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), EntryMetadata::default());
        tracker.track_entry(make_order("ETHUSDT", "B", Some("CB")), EntryMetadata::default());
        assert_eq!(tracker.entry_count(), 2);

        tracker.remove_entry("BTCUSDT", "CA");
        assert_eq!(tracker.entry_count(), 1);
    }

    #[test]
    fn mark_filled_sets_fire_once_and_returns_prior_state() {
        let mut tracker = OrderTracker::new();
        tracker.track_entry(
            make_order("BTCUSDT", "A", Some("CA")),
            EntryMetadata::default(),
        );

        let first = tracker.mark_filled("CA");
        assert!(first, "first mark_filled should report 'was not previously filled'");
        let second = tracker.mark_filled("CA");
        assert!(!second, "second mark_filled should report 'already filled'");
    }

    #[test]
    fn clear_drops_entry_metadata() {
        let mut tracker = OrderTracker::new();
        tracker.track_entry(
            make_order("BTCUSDT", "A", Some("CA")),
            EntryMetadata::default(),
        );
        assert_eq!(tracker.entry_count(), 1);

        tracker.clear();
        assert_eq!(tracker.entry_count(), 0);
        assert!(!tracker.contains_entry("CA"));
    }

    #[test]
    fn remove_entry_returns_false_when_absent() {
        let mut tracker = OrderTracker::new();
        assert!(!tracker.remove_entry("BTCUSDT", "nonexistent"));
    }

    #[test]
    fn entry_cid_for_slot_finds_by_symbol_and_slot() {
        let mut tracker = OrderTracker::new();
        let meta = EntryMetadata { slot: Some("_".into()), ..Default::default() };
        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), meta);

        assert_eq!(tracker.entry_cid_for_slot("BTCUSDT", "_").as_deref(), Some("CA"));
        assert_eq!(tracker.entry_cid_for_slot("BTCUSDT", "other"), None);
        assert_eq!(tracker.entry_cid_for_slot("ETHUSDT", "_"), None);
    }

    #[test]
    fn entry_cids_for_symbol_returns_all_tracked_cids() {
        let mut tracker = OrderTracker::new();
        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), EntryMetadata::default());
        tracker.track_entry(make_order("BTCUSDT", "B", Some("CB")), EntryMetadata::default());
        tracker.track_entry(make_order("ETHUSDT", "C", Some("CC")), EntryMetadata::default());

        let mut got = tracker.entry_cids_for_symbol("BTCUSDT");
        got.sort();
        assert_eq!(got, vec!["CA".to_string(), "CB".to_string()]);

        assert_eq!(tracker.entry_cids_for_symbol("SOLUSDT"), Vec::<String>::new());
    }

    #[test]
    fn symbol_lookups_skip_exits_and_other_symbols() {
        let mut tracker = OrderTracker::new();
        let slot = |s: &str| EntryMetadata { slot: Some(s.into()), entry_price: 1.0, ..Default::default() };
        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), slot("s1"));
        tracker.track_order(make_order("BTCUSDT", "X", Some("EXIT")));
        tracker.track_entry(make_order("ETHUSDT", "B", Some("CB")), slot("s2"));

        assert_eq!(tracker.entry_cids_for_symbol("BTCUSDT"), vec!["CA".to_string()]);
        assert_eq!(tracker.entry_orders_for_symbol("BTCUSDT").len(), 1, "an exit is not an entry");
        assert_eq!(tracker.entry_cid_for_slot("BTCUSDT", "s2"), None, "another symbol's slot");
        assert_eq!(tracker.entry_cid_for_slot("ETHUSDT", "s2").as_deref(), Some("CB"));
    }

    #[test]
    fn has_entry_for_symbol_agrees_with_the_cid_list() {
        let mut tracker = OrderTracker::new();
        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), EntryMetadata::default());
        assert!(tracker.has_entry_for_symbol("BTCUSDT"));
        assert!(!tracker.has_entry_for_symbol("ETHUSDT"));
    }

    #[test]
    fn is_full_respects_max() {
        let mut tracker = OrderTracker::new();
        assert!(!tracker.is_full(2));

        tracker.track_entry(make_order("BTCUSDT", "A", Some("CA")), EntryMetadata::default());
        tracker.track_entry(make_order("BTCUSDT", "B", Some("CB")), EntryMetadata::default());
        assert!(tracker.is_full(2));
        assert!(!tracker.is_full(3));
        assert!(!tracker.is_full(0), "max==0 means unlimited");
    }

    #[test]
    fn emit_callbacks() {
        use std::sync::{Arc, Mutex};

        let mut tracker = OrderTracker::new();
        let fills = Arc::new(Mutex::new(Vec::new()));
        let fills_clone = fills.clone();

        tracker.on_fill(Box::new(move |order| {
            fills_clone.lock().unwrap().push(order.order_id.clone());
        }));

        let order = make_order("BTCUSDT", "ORD-1", Some("C1"));
        tracker.emit_fill(&order);

        assert_eq!(fills.lock().unwrap().len(), 1);
        assert_eq!(fills.lock().unwrap()[0], "ORD-1");
    }
}
