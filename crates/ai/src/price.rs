//! The cost meter: USD per million tokens by model, overridable in settings.

use crate::config::Price;
use crate::model::Usage;
use std::collections::{BTreeMap, BTreeSet};

const fn p(input: f64, output: f64, cache_read: f64) -> Price {
    Price { input_per_mtok: input, output_per_mtok: output, cache_read_per_mtok: Some(cache_read), cache_write_per_mtok: None }
}

/// Built-in list prices (USD per million tokens, first-party API rates, checked 2026-10).
pub fn builtin(model: &str) -> Option<Price> {
    let m = model.rsplit('/').next().unwrap_or(model);
    Some(match m {
        "claude-opus-5-5" => p(4.0, 20.0, 0.20),
        "claude-sonnet-5-5" => p(2.0, 10.0, 0.20),
        "claude-haiku-5-5" => p(0.10, 0.50, 0.01),
        "claude-fable-5-1" => p(10.0, 50.0, 0.25),
        "claude-opus-5" => p(5.0, 25.0, 0.50),
        "claude-sonnet-5" => p(2.0, 10.0, 0.20),
        // OpenRouter's list price (checked 2026-11-03).
        "kimi-k3.1-pro" => p(2.0, 10.0, 0.20),
        _ => return None,
    })
}

/// Cost of one turn's usage, or `None` when the price is unknown. Local models cost nothing.
pub fn cost(model: &str, usage: &Usage, overrides: &BTreeMap<String, Price>, local: bool) -> Option<f64> {
    if local {
        return Some(0.0);
    }
    let price = overrides.get(model).copied().or_else(|| builtin(model))?;
    let per = |tokens: u64, rate: f64| tokens as f64 * rate / 1_000_000.0;
    let read = price.cache_read_per_mtok.unwrap_or(price.input_per_mtok * 0.1);
    let write = price.cache_write_per_mtok.unwrap_or(price.input_per_mtok * 1.25);
    Some(
        per(usage.input_tokens, price.input_per_mtok)
            + per(usage.output_tokens, price.output_per_mtok)
            + per(usage.cache_read_tokens, read)
            + per(usage.cache_write_tokens, write),
    )
}

/// Running totals for a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetError {
    InvalidRequestId,
    InvalidBudget,
    InvalidMaximumCost,
    InvalidQuotaKey,
    DuplicateReservation,
    UnknownSpend,
    BudgetExceeded,
    MissingReservation,
    UnknownSettlement,
    SettlementExceededReservation,
}

/// Evidence behind a per-turn cost figure. Local compute cost is not represented as free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasis {
    ProviderReported,
    PriceCatalogEstimate,
    UserHosted,
    Unknown,
}

impl CostBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProviderReported => "provider_reported",
            Self::PriceCatalogEstimate => "price_catalog_estimate",
            Self::UserHosted => "user_hosted",
            Self::Unknown => "unknown",
        }
    }

    pub fn confidence(self) -> CostConfidence {
        match self {
            Self::ProviderReported => CostConfidence::Confirmed,
            Self::PriceCatalogEstimate => CostConfidence::Estimated,
            Self::UserHosted | Self::Unknown => CostConfidence::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostConfidence {
    Confirmed,
    Estimated,
    Unknown,
}

impl CostConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Estimated => "estimated",
            Self::Unknown => "unknown",
        }
    }
}

/// Classify the existing price result without claiming that user-hosted compute is free.
pub fn cost_basis(local: bool, cost: Option<f64>) -> CostBasis {
    if local {
        CostBasis::UserHosted
    } else if cost.is_some_and(|amount| amount.is_finite() && amount >= 0.0) {
        CostBasis::PriceCatalogEstimate
    } else {
        CostBasis::Unknown
    }
}

/// Existing session usage totals plus in-flight request reservations. Per-turn entries remain in
/// the engine's existing model_turn journal; this type adds no second persistence store.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meter {
    pub usage: Usage,
    /// Estimated provider charges in USD, not total local/server operating cost.
    pub cost_usd: f64,
    /// False once any turn had an unknown provider charge.
    pub cost_known: bool,
    turns: u64,
    reservations: BTreeMap<String, f64>,
    settled_requests: BTreeSet<String>,
    quota_usage: BTreeMap<(String, String), u64>,
}

/// Shared public name for the existing meter and its reservation contract.
pub type UsageLedger = Meter;

impl Meter {
    pub fn add(&mut self, usage: Usage, cost: Option<f64>) {
        if self.turns == 0 {
            self.cost_known = true;
        }
        self.turns += 1;
        self.usage.add(usage);
        match cost {
            Some(c) if c.is_finite() && c >= 0.0 => {
                self.cost_usd += c;
                if !self.cost_usd.is_finite() {
                    self.cost_known = false;
                }
            }
            _ => self.cost_known = false,
        }
    }

    /// Reserve a conservative maximum charge before sending a paid request. Concurrent callers
    /// in one budget domain must share this ledger under exclusive access.
    pub fn reserve_budget(&mut self, request_id: &str, maximum_cost_usd: f64, budget_usd: f64) -> Result<(), BudgetError> {
        if request_id.trim().is_empty() {
            return Err(BudgetError::InvalidRequestId);
        }
        if !budget_usd.is_finite() || budget_usd < 0.0 {
            return Err(BudgetError::InvalidBudget);
        }
        if !maximum_cost_usd.is_finite() || maximum_cost_usd < 0.0 {
            return Err(BudgetError::InvalidMaximumCost);
        }
        if self.reservations.contains_key(request_id) || self.settled_requests.contains(request_id) {
            return Err(BudgetError::DuplicateReservation);
        }
        if self.turns > 0 && !self.cost_known {
            return Err(BudgetError::UnknownSpend);
        }
        if !self.cost_usd.is_finite() || self.cost_usd < 0.0 {
            return Err(BudgetError::UnknownSpend);
        }
        let reserved = self.reserved_usd();
        let committed = self.cost_usd + reserved;
        if !reserved.is_finite() || !committed.is_finite() || maximum_cost_usd > budget_usd - committed {
            return Err(BudgetError::BudgetExceeded);
        }
        self.reservations.insert(request_id.to_string(), maximum_cost_usd);
        Ok(())
    }

    /// Release only if the caller knows that the request was never sent.
    pub fn release_budget(&mut self, request_id: &str) -> bool {
        self.reservations.remove(request_id).is_some()
    }

    /// Record a completed request and settle its reservation. Unknown or over-cap spend is
    /// recorded before the corresponding error is returned, so it cannot silently disappear.
    pub fn settle_reserved(
        &mut self,
        request_id: &str,
        usage: Usage,
        actual_cost_usd: Option<f64>,
    ) -> Result<(), BudgetError> {
        if self.settled_requests.contains(request_id) {
            return Err(BudgetError::DuplicateReservation);
        }
        let Some(reserved) = self.reservations.remove(request_id) else {
            return Err(BudgetError::MissingReservation);
        };
        self.settled_requests.insert(request_id.to_string());
        let valid_cost = actual_cost_usd.filter(|cost| cost.is_finite() && *cost >= 0.0);
        self.add(usage, valid_cost);
        let Some(actual) = valid_cost else {
            return Err(BudgetError::UnknownSettlement);
        };
        if actual > reserved {
            return Err(BudgetError::SettlementExceededReservation);
        }
        Ok(())
    }

    /// Add actual consumption to a capability's named quota period after a successful request.
    /// The caller chooses a stable period key (for example "2026-12-07" or a provider reset ID).
    pub fn record_quota_usage(&mut self, capability_id: &str, period_key: &str, units: u64) -> Result<(), BudgetError> {
        if capability_id.trim().is_empty() || period_key.trim().is_empty() {
            return Err(BudgetError::InvalidQuotaKey);
        }
        let used = self.quota_usage.entry((capability_id.to_string(), period_key.to_string())).or_default();
        *used = used.saturating_add(units);
        Ok(())
    }

    /// Actual recorded units for one capability and quota period.
    pub fn quota_usage(&self, capability_id: &str, period_key: &str) -> u64 {
        self.quota_usage.get(&(capability_id.to_string(), period_key.to_string())).copied().unwrap_or(0)
    }

    pub fn reserved_usd(&self) -> f64 {
        self.reservations.values().copied().sum()
    }

    pub fn reservations_len(&self) -> usize {
        self.reservations.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_basis_distinguishes_estimates_unknown_prices_and_user_hosted_compute() {
        assert_eq!(cost_basis(false, Some(0.25)), CostBasis::PriceCatalogEstimate);
        assert_eq!(cost_basis(false, None), CostBasis::Unknown);
        assert_eq!(cost_basis(false, Some(f64::NAN)), CostBasis::Unknown);
        assert_eq!(cost_basis(true, Some(0.0)), CostBasis::UserHosted);
        assert_eq!(CostBasis::ProviderReported.confidence(), CostConfidence::Confirmed);
        assert_eq!(cost_basis(false, Some(0.25)).confidence(), CostConfidence::Estimated);
        assert_eq!(cost_basis(true, Some(0.0)).confidence(), CostConfidence::Unknown);
    }

    #[test]
    fn reservations_cover_in_flight_requests_and_unknown_spend_blocks_new_paid_work() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.reserve_budget("request-a", 6.0, 10.0), Ok(()));
        assert_eq!(ledger.reserve_budget("request-b", 5.0, 10.0), Err(BudgetError::BudgetExceeded));
        assert_eq!(ledger.reserved_usd(), 6.0);
        assert_eq!(ledger.reservations_len(), 1);
        assert_eq!(
            ledger.settle_reserved("request-a", Usage { input_tokens: 10, ..Usage::default() }, Some(5.5)),
            Ok(())
        );
        assert_eq!(ledger.cost_usd, 5.5);
        assert_eq!(ledger.usage.input_tokens, 10);
        ledger.add(Usage::default(), None);
        assert_eq!(ledger.reserve_budget("request-c", 1.0, 10.0), Err(BudgetError::UnknownSpend));
    }

    #[test]
    fn a_settlement_over_the_reserved_maximum_is_recorded_and_reported() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.reserve_budget("request-a", 1.0, 2.0), Ok(()));
        assert_eq!(
            ledger.settle_reserved("request-a", Usage { output_tokens: 20, ..Usage::default() }, Some(1.2)),
            Err(BudgetError::SettlementExceededReservation)
        );
        assert_eq!(ledger.cost_usd, 1.2);
        assert_eq!(ledger.usage.output_tokens, 20);
        assert_eq!(ledger.reservations_len(), 0);
    }

    #[test]
    fn unknown_settlement_is_recorded_and_blocks_subsequent_paid_reservations() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.reserve_budget("request-a", 1.0, 2.0), Ok(()));
        assert_eq!(
            ledger.settle_reserved("request-a", Usage { input_tokens: 3, ..Usage::default() }, None),
            Err(BudgetError::UnknownSettlement)
        );
        assert_eq!(ledger.usage.input_tokens, 3);
        assert_eq!(ledger.reserve_budget("request-b", 0.1, 2.0), Err(BudgetError::UnknownSpend));
    }

    #[test]
    fn an_unambiguous_unsent_request_can_release_its_reservation() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.reserve_budget("request-a", 1.0, 2.0), Ok(()));
        assert!(ledger.release_budget("request-a"));
        assert!(!ledger.release_budget("request-a"));
        assert_eq!(ledger.reserved_usd(), 0.0);
    }

    #[test]
    fn quota_usage_is_aggregated_by_capability_and_period_without_overflow() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.record_quota_usage("free-model", "2026-12-07", 3), Ok(()));
        assert_eq!(ledger.record_quota_usage("free-model", "2026-12-07", 4), Ok(()));
        assert_eq!(ledger.record_quota_usage("free-model", "2026-12-08", 2), Ok(()));
        assert_eq!(ledger.record_quota_usage("other-model", "2026-12-07", 9), Ok(()));
        assert_eq!(ledger.quota_usage("free-model", "2026-12-07"), 7);
        assert_eq!(ledger.quota_usage("free-model", "2026-12-08"), 2);
        assert_eq!(ledger.quota_usage("other-model", "2026-12-07"), 9);
        assert_eq!(ledger.record_quota_usage("overflow", "window", u64::MAX), Ok(()));
        assert_eq!(ledger.record_quota_usage("overflow", "window", 1), Ok(()));
        assert_eq!(ledger.quota_usage("overflow", "window"), u64::MAX);
        assert_eq!(ledger.record_quota_usage("", "2026-12-07", 1), Err(BudgetError::InvalidQuotaKey));
    }

    #[test]
    fn a_settled_request_id_cannot_be_reserved_or_settled_twice() {
        let mut ledger = UsageLedger::default();
        assert_eq!(ledger.reserve_budget("request-a", 1.0, 2.0), Ok(()));
        assert_eq!(ledger.settle_reserved("request-a", Usage { input_tokens: 4, ..Usage::default() }, Some(0.5)), Ok(()));
        assert_eq!(ledger.reserve_budget("request-a", 1.0, 2.0), Err(BudgetError::DuplicateReservation));
        assert_eq!(
            ledger.settle_reserved("request-a", Usage { input_tokens: 4, ..Usage::default() }, Some(0.5)),
            Err(BudgetError::DuplicateReservation)
        );
        assert_eq!(ledger.usage.input_tokens, 4);
        assert_eq!(ledger.cost_usd, 0.5);
    }

    #[test]
    fn price_math() {
        let u = Usage { input_tokens: 1_000_000, output_tokens: 100_000, cache_read_tokens: 1_000_000, cache_write_tokens: 0 };
        let c = cost("claude-opus-5-5", &u, &BTreeMap::new(), false).unwrap();
        assert!((c - (4.0 + 2.0 + 0.2)).abs() < 1e-9, "{c}");
        assert_eq!(cost("anthropic/claude-sonnet-5-5", &Usage { output_tokens: 1_000_000, ..Default::default() }, &BTreeMap::new(), false), Some(10.0));
        assert_eq!(cost("mystery", &u, &BTreeMap::new(), false), None);
        // Kimi K3.1 Pro through OpenRouter is priced by its model id.
        let k = cost("moonshotai/kimi-k3.1-pro", &Usage { input_tokens: 1_000_000, output_tokens: 1_000_000, ..Default::default() }, &BTreeMap::new(), false)
            .unwrap();
        assert!((k - (2.0 + 10.0)).abs() < 1e-9, "{k}");
        assert_eq!(cost("mystery", &u, &BTreeMap::new(), true), Some(0.0));
        let mut o = BTreeMap::new();
        o.insert("mystery".into(), Price { input_per_mtok: 1.0, output_per_mtok: 1.0, cache_read_per_mtok: None, cache_write_per_mtok: None });
        let w = Usage { cache_write_tokens: 1_000_000, ..Default::default() };
        assert_eq!(cost("mystery", &w, &o, false), Some(1.25));
        let mut m = Meter::default();
        m.add(u, Some(1.0));
        m.add(u, None);
        assert!(!m.cost_known);
        assert_eq!(m.usage.input_tokens, 2_000_000);
    }
}
