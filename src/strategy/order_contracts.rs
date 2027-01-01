//! `orderContracts`: an integer strategy param that sizes INVERSE entries in
//! contracts instead of coins. One rule for the live runner, the backtest and
//! shadow.

use crate::types::{MarketType, Params};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrderContracts {
    contracts: f64,
    /// The base `orderSize`, when the params carry one.
    order_size: Option<f64>,
}

impl OrderContracts {
    /// `None` when the param is absent or under one contract: coins then.
    pub fn from_params(params: &Params) -> Option<Self> {
        if !params.contains("orderContracts") {
            return None;
        }
        let contracts = params.get("orderContracts", 0.0).round();
        if !contracts.is_finite() {
            return None;
        }
        let order_size = params.get("orderSize", 0.0);
        let order_size = if order_size.is_finite() { order_size } else { 0.0 };
        (contracts >= 1.0).then_some(Self { contracts, order_size: (order_size > 0.0).then_some(order_size) })
    }

    /// The configured count, for an engine with no session multiplier.
    pub fn count(&self) -> f64 {
        self.contracts
    }

    /// The one count all `variants` of a batch trade, which sizes all its
    /// trials alike ([`BatchExchange::size_in_contracts`](super::BatchExchange::size_in_contracts)).
    /// `Ok(None)`: coins, or not inverse. `Err`: the variants differ, so each
    /// needs an engine of its own.
    pub fn common<P: std::borrow::Borrow<Params>>(
        variants: impl IntoIterator<Item = P>,
        market_type: MarketType,
    ) -> Result<Option<f64>, &'static str> {
        if market_type != MarketType::Inverse {
            return Ok(None);
        }
        let mut counts = variants.into_iter().map(|p| Self::from_params(p.borrow()).map(|c| c.contracts));
        let first = counts.next().flatten();
        if counts.all(|c| c == first) { Ok(first) } else { Err("the variants differ in orderContracts") }
    }

    /// The contracts for a strategy `size`, or `None` off inverse. `size`
    /// carries the session multiplier, so its ratio to `orderSize` scales the
    /// count; without `orderSize` the count is as configured.
    pub fn qty(&self, size: f64, market_type: MarketType, contract_size: f64) -> Option<f64> {
        if market_type != MarketType::Inverse || contract_size <= 0.0 {
            return None;
        }
        Some(match self.order_size {
            Some(base) => (self.contracts * size / base).round().max(1.0),
            None => self.contracts,
        })
    }
}
