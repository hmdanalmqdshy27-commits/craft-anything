//! Shared capability metadata and cost-policy routing for AI backends.
//!
//! Provider adapters register facts here; this module does not discover providers, start
//! processes, read credentials, or replace the existing AiHub selection path.

use crate::config::Price;
use crate::price::{BudgetError, UsageLedger};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Availability and licensing of the model or service source, independent of its usage price.
/// An open-source model served by a paid API remains a paid capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceAvailability {
    OpenSource { license: String, license_url: Option<String> },
    Community { license: Option<String> },
    Proprietary { publisher: Option<String> },
    Unknown,
}

/// Published free quota. Live remaining quota is supplied separately by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub amount: u64,
    pub unit: String,
    pub period: String,
    pub resets_at: Option<String>,
}

/// Usage billing classification. Never infer this from a source license or client code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CostModel {
    ConfirmedFree,
    FreeTier { quota: Quota },
    Paid { price: Option<Price> },
    /// A machine or server controlled by the user. Provider charges may be absent, but compute,
    /// electricity, hosting and maintenance are not asserted to be zero.
    UserHosted,
    Unknown,
}

/// Runtime prerequisites disclosed by the capability owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeRequirements {
    pub installation: Option<String>,
    pub platforms: Vec<String>,
    pub hardware: Vec<String>,
    pub minimum_memory_gb: Option<u32>,
    pub network: Option<String>,
}

/// One registered ability. The ID is stable and owned by the registering adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub id: String,
    pub provider_id: String,
    pub model_id: Option<String>,
    pub engine_id: Option<String>,
    pub operations: Vec<String>,
    pub source: SourceAvailability,
    pub cost: CostModel,
    pub runtime: RuntimeRequirements,
    pub limitations: Vec<String>,
    /// ISO date in YYYY-MM-DD form, checked by the registering adapter.
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError {
    InvalidIdentity,
    DuplicateId,
    InvalidVerificationDate,
    InvalidQuota,
    MissingLicense,
}

/// In-memory capability metadata registry. Duplicate IDs are rejected, never overwritten.
#[derive(Debug, Clone, Default)]
pub struct CapabilityRegistry {
    entries: BTreeMap<String, Capability>,
}

impl CapabilityRegistry {
    pub fn register(&mut self, capability: Capability) -> Result<(), RegistryError> {
        if capability.id.trim().is_empty()
            || capability.provider_id.trim().is_empty()
            || (capability.model_id.as_deref().is_none_or(str::is_empty)
                && capability.engine_id.as_deref().is_none_or(str::is_empty))
        {
            return Err(RegistryError::InvalidIdentity);
        }
        if matches!(&capability.source, SourceAvailability::OpenSource { license, .. } if license.trim().is_empty()) {
            return Err(RegistryError::MissingLicense);
        }
        if let Some(date) = capability.verified_at.as_deref() {
            if !valid_date_shape(date) {
                return Err(RegistryError::InvalidVerificationDate);
            }
        }
        match &capability.cost {
            CostModel::ConfirmedFree | CostModel::FreeTier { .. } if capability.verified_at.is_none() => {
                return Err(RegistryError::InvalidVerificationDate);
            }
            CostModel::FreeTier { quota } => {
                if quota.amount == 0 || quota.unit.trim().is_empty() || quota.period.trim().is_empty() {
                    return Err(RegistryError::InvalidQuota);
                }
                if quota.resets_at.as_deref().is_some_and(|date| !valid_date_shape(date)) {
                    return Err(RegistryError::InvalidVerificationDate);
                }
            }
            _ => {}
        }
        if self.entries.contains_key(&capability.id) {
            return Err(RegistryError::DuplicateId);
        }
        self.entries.insert(capability.id.clone(), capability);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Capability> {
        self.entries.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.entries.values()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Check the ISO date's lexical shape and broad month/day bounds. The provider remains responsible
/// for verifying that the date itself is authoritative.
fn valid_date_shape(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes.iter().enumerate().all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit()) {
        return false;
    }
    let year = value[0..4].parse::<u32>().unwrap_or(0);
    let month = value[5..7].parse::<u32>().unwrap_or(0);
    let day = value[8..10].parse::<u32>().unwrap_or(0);
    year > 0 && (1..=12).contains(&month) && (1..=31).contains(&day)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyMode {
    FreeFirst,
    FreeOnly,
    Balanced,
    Legacy,
    Manual,
}

/// Paid routing requires explicit authorization, a finite budget, and a conservative request cap.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePolicy {
    pub mode: PolicyMode,
    pub budget_usd: Option<f64>,
    pub allow_paid: bool,
    pub manual_selection: Option<String>,
}

impl Default for RoutePolicy {
    fn default() -> Self {
        Self { mode: PolicyMode::Legacy, budget_usd: None, allow_paid: false, manual_selection: None }
    }
}

/// Facts known when choosing a route. maximum_cost_usd is a conservative per-request ceiling,
/// not an average estimate.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteCandidate {
    pub capability_id: String,
    pub available: bool,
    pub previously_failed: bool,
    pub quota_remaining: Option<bool>,
    pub user_selected: bool,
    pub performance_score: u8,
    pub maximum_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    /// Continue through the current AiHub/backend/fallback selection path unchanged.
    UseLegacy,
    Selected { capability_id: String, reservation_id: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteError {
    NoEligibleCapability,
    ManualSelectionRequired,
    ManualSelectionUnavailable,
    PaidNotAuthorized,
    BudgetRequired,
    UnknownCost,
    InvalidBudget,
    InvalidMaximumCost,
    Budget(BudgetError),
}

struct Eligible<'a> {
    candidate: &'a RouteCandidate,
    class_rank: u8,
    paid_cap: Option<f64>,
    sort_cost: f64,
}

/// Deterministic selector. It does not perform requests, retries, or hidden fallback.
pub struct PolicyRouter;

impl PolicyRouter {
    pub fn select(
        registry: &CapabilityRegistry,
        candidates: &[RouteCandidate],
        policy: &RoutePolicy,
        ledger: &mut UsageLedger,
        request_id: &str,
    ) -> Result<RouteDecision, RouteError> {
        if policy.mode == PolicyMode::Legacy {
            return Ok(RouteDecision::UseLegacy);
        }

        if policy.mode == PolicyMode::Manual {
            let id = policy.manual_selection.as_deref().filter(|id| !id.trim().is_empty())
                .ok_or(RouteError::ManualSelectionRequired)?;
            let candidate = candidates.iter()
                .find(|candidate| candidate.capability_id == id && candidate.user_selected)
                .filter(|candidate| candidate.available && !candidate.previously_failed)
                .ok_or(RouteError::ManualSelectionUnavailable)?;
            let capability = registry.get(id).ok_or(RouteError::ManualSelectionUnavailable)?;
            let eligible = manual_eligible(capability, candidate, policy)?;
            return select_one(eligible, policy, ledger, request_id);
        }

        let mut eligible = Vec::new();
        let mut paid_not_authorized = false;
        let mut budget_required = false;
        let mut unknown_cost = false;

        for candidate in candidates {
            if !candidate.available || candidate.previously_failed {
                continue;
            }
            let Some(capability) = registry.get(&candidate.capability_id) else {
                continue;
            };
            match &capability.cost {
                CostModel::ConfirmedFree => eligible.push(Eligible {
                    candidate, class_rank: 0, paid_cap: None, sort_cost: 0.0,
                }),
                CostModel::FreeTier { .. } if candidate.quota_remaining == Some(true) => eligible.push(Eligible {
                    candidate, class_rank: 1, paid_cap: None, sort_cost: 0.0,
                }),
                CostModel::UserHosted if candidate.user_selected => eligible.push(Eligible {
                    candidate, class_rank: 2, paid_cap: None, sort_cost: f64::INFINITY,
                }),
                CostModel::Paid { .. } => {
                    let paid_is_explicit = policy.mode == PolicyMode::Balanced
                        || (policy.mode == PolicyMode::FreeFirst && candidate.user_selected);
                    if !paid_is_explicit {
                        continue;
                    }
                    if !policy.allow_paid {
                        paid_not_authorized = true;
                        continue;
                    }
                    let Some(budget) = policy.budget_usd else {
                        budget_required = true;
                        continue;
                    };
                    if !budget.is_finite() || budget < 0.0 {
                        return Err(RouteError::InvalidBudget);
                    }
                    let Some(maximum_cost) = candidate.maximum_cost_usd else {
                        unknown_cost = true;
                        continue;
                    };
                    if !maximum_cost.is_finite() || maximum_cost < 0.0 {
                        return Err(RouteError::InvalidMaximumCost);
                    }
                    eligible.push(Eligible {
                        candidate, class_rank: 3, paid_cap: Some(maximum_cost), sort_cost: maximum_cost,
                    });
                }
                CostModel::FreeTier { .. } => {}
                CostModel::Unknown => unknown_cost = true,
            }
        }

        if eligible.is_empty() {
            if budget_required {
                return Err(RouteError::BudgetRequired);
            }
            if paid_not_authorized {
                return Err(RouteError::PaidNotAuthorized);
            }
            if unknown_cost {
                return Err(RouteError::UnknownCost);
            }
            return Err(RouteError::NoEligibleCapability);
        }

        eligible.sort_by(|left, right| {
            let order = match policy.mode {
                PolicyMode::FreeFirst | PolicyMode::FreeOnly => {
                    left.class_rank.cmp(&right.class_rank)
                        .then_with(|| right.candidate.performance_score.cmp(&left.candidate.performance_score))
                }
                PolicyMode::Balanced => {
                    right.candidate.performance_score.cmp(&left.candidate.performance_score)
                        .then_with(|| left.sort_cost.total_cmp(&right.sort_cost))
                        .then_with(|| left.class_rank.cmp(&right.class_rank))
                }
                PolicyMode::Legacy | PolicyMode::Manual => std::cmp::Ordering::Equal,
            };
            order.then_with(|| left.candidate.capability_id.cmp(&right.candidate.capability_id))
        });

        let Some(selected) = eligible.into_iter().next() else {
            return Err(RouteError::NoEligibleCapability);
        };
        select_one(selected, policy, ledger, request_id)
    }
}

fn manual_eligible<'a>(
    capability: &Capability,
    candidate: &'a RouteCandidate,
    policy: &RoutePolicy,
) -> Result<Eligible<'a>, RouteError> {
    match &capability.cost {
        CostModel::ConfirmedFree => Ok(Eligible { candidate, class_rank: 0, paid_cap: None, sort_cost: 0.0 }),
        CostModel::FreeTier { .. } if candidate.quota_remaining == Some(true) => {
            Ok(Eligible { candidate, class_rank: 1, paid_cap: None, sort_cost: 0.0 })
        }
        CostModel::FreeTier { .. } => Err(RouteError::NoEligibleCapability),
        CostModel::UserHosted => Ok(Eligible { candidate, class_rank: 2, paid_cap: None, sort_cost: f64::INFINITY }),
        CostModel::Paid { .. } => {
            if !policy.allow_paid {
                return Err(RouteError::PaidNotAuthorized);
            }
            let budget = policy.budget_usd.ok_or(RouteError::BudgetRequired)?;
            if !budget.is_finite() || budget < 0.0 {
                return Err(RouteError::InvalidBudget);
            }
            let maximum_cost = candidate.maximum_cost_usd.ok_or(RouteError::UnknownCost)?;
            if !maximum_cost.is_finite() || maximum_cost < 0.0 {
                return Err(RouteError::InvalidMaximumCost);
            }
            Ok(Eligible { candidate, class_rank: 3, paid_cap: Some(maximum_cost), sort_cost: maximum_cost })
        }
        CostModel::Unknown => Err(RouteError::UnknownCost),
    }
}

fn select_one(
    eligible: Eligible<'_>,
    policy: &RoutePolicy,
    ledger: &mut UsageLedger,
    request_id: &str,
) -> Result<RouteDecision, RouteError> {
    let reservation_id = if let Some(maximum_cost) = eligible.paid_cap {
        let budget = policy.budget_usd.ok_or(RouteError::BudgetRequired)?;
        ledger.reserve_budget(request_id, maximum_cost, budget).map_err(RouteError::Budget)?;
        Some(request_id.to_string())
    } else {
        None
    };
    Ok(RouteDecision::Selected { capability_id: eligible.candidate.capability_id.clone(), reservation_id })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Usage;

    fn capability(id: &str, cost: CostModel) -> Capability {
        Capability {
            id: id.into(),
            provider_id: "provider".into(),
            model_id: Some(format!("{id}-model")),
            engine_id: None,
            operations: vec!["chat".into()],
            source: SourceAvailability::OpenSource { license: "Apache-2.0".into(), license_url: None },
            cost,
            runtime: RuntimeRequirements::default(),
            limitations: Vec::new(),
            verified_at: Some("2026-12-07".into()),
        }
    }

    fn candidate(id: &str, performance_score: u8) -> RouteCandidate {
        RouteCandidate {
            capability_id: id.into(),
            available: true,
            previously_failed: false,
            quota_remaining: None,
            user_selected: false,
            performance_score,
            maximum_cost_usd: None,
        }
    }

    fn registry(entries: Vec<Capability>) -> CapabilityRegistry {
        let mut registry = CapabilityRegistry::default();
        for entry in entries {
            assert_eq!(registry.register(entry), Ok(()));
        }
        registry
    }

    #[test]
    fn an_open_source_license_does_not_turn_paid_hosted_inference_into_free_usage() {
        let registry = registry(vec![capability("open-paid", CostModel::Paid { price: None })]);
        let mut ledger = UsageLedger::default();
        let result = PolicyRouter::select(
            &registry,
            &[candidate("open-paid", 100)],
            &RoutePolicy { mode: PolicyMode::FreeOnly, budget_usd: None, allow_paid: true, manual_selection: Some("open-paid".into()) },
            &mut ledger,
            "request",
        );
        assert_eq!(result, Err(RouteError::NoEligibleCapability));
        assert_eq!(ledger.reserved_usd(), 0.0);
    }

    #[test]
    fn free_first_prefers_verified_free_and_never_auto_falls_back_to_paid_after_failure() {
        let registry = registry(vec![
            capability("free", CostModel::ConfirmedFree),
            capability("paid", CostModel::Paid { price: None }),
        ]);
        let mut ledger = UsageLedger::default();
        let mut free = candidate("free", 10);
        let paid = candidate("paid", 100);
        let first = PolicyRouter::select(&registry, &[free.clone(), paid.clone()], &RoutePolicy {
            mode: PolicyMode::FreeFirst, budget_usd: None, allow_paid: false, manual_selection: None,
        }, &mut ledger, "first");
        assert_eq!(first, Ok(RouteDecision::Selected { capability_id: "free".into(), reservation_id: None }));

        free.previously_failed = true;
        let after_failure = PolicyRouter::select(&registry, &[free, paid], &RoutePolicy {
            mode: PolicyMode::FreeFirst, budget_usd: None, allow_paid: false, manual_selection: None,
        }, &mut ledger, "second");
        assert_eq!(after_failure, Err(RouteError::NoEligibleCapability));
        assert_eq!(ledger.reserved_usd(), 0.0);
    }

    #[test]
    fn free_first_allows_paid_only_as_an_explicit_user_selected_budgeted_override() {
        let registry = registry(vec![capability("paid", CostModel::Paid { price: None })]);
        let mut paid = candidate("paid", 100);
        paid.user_selected = true;
        paid.maximum_cost_usd = Some(0.75);
        let mut ledger = UsageLedger::default();
        let result = PolicyRouter::select(&registry, &[paid], &RoutePolicy {
            mode: PolicyMode::FreeFirst, budget_usd: Some(1.0), allow_paid: true, manual_selection: None,
        }, &mut ledger, "request-1");
        assert_eq!(result, Ok(RouteDecision::Selected { capability_id: "paid".into(), reservation_id: Some("request-1".into()) }));
        assert_eq!(ledger.reserved_usd(), 0.75);
    }

    #[test]
    fn free_only_needs_user_selection_for_user_hosted_compute() {
        let registry = registry(vec![capability("local", CostModel::UserHosted)]);
        let mut local = candidate("local", 90);
        let mut ledger = UsageLedger::default();
        let policy = RoutePolicy { mode: PolicyMode::FreeOnly, budget_usd: None, allow_paid: false, manual_selection: None };
        assert_eq!(PolicyRouter::select(&registry, &[local.clone()], &policy, &mut ledger, "request"), Err(RouteError::NoEligibleCapability));
        local.user_selected = true;
        assert_eq!(
            PolicyRouter::select(&registry, &[local], &policy, &mut ledger, "request"),
            Ok(RouteDecision::Selected { capability_id: "local".into(), reservation_id: None })
        );
    }

    #[test]
    fn a_free_tier_requires_known_remaining_quota() {
        let registry = registry(vec![capability("tier", CostModel::FreeTier {
            quota: Quota { amount: 100, unit: "requests".into(), period: "day".into(), resets_at: None },
        })]);
        let mut tier = candidate("tier", 50);
        let mut ledger = UsageLedger::default();
        let policy = RoutePolicy { mode: PolicyMode::FreeFirst, budget_usd: None, allow_paid: false, manual_selection: None };
        assert_eq!(PolicyRouter::select(&registry, &[tier.clone()], &policy, &mut ledger, "request"), Err(RouteError::NoEligibleCapability));
        tier.quota_remaining = Some(true);
        assert_eq!(PolicyRouter::select(&registry, &[tier], &policy, &mut ledger, "request"), Ok(RouteDecision::Selected {
            capability_id: "tier".into(), reservation_id: None,
        }));
    }

    #[test]
    fn balanced_requires_paid_permission_budget_and_a_conservative_request_cap() {
        let registry = registry(vec![capability("paid", CostModel::Paid { price: None })]);
        let mut paid = candidate("paid", 100);
        paid.maximum_cost_usd = Some(0.8);
        let mut ledger = UsageLedger::default();
        let no_permission = RoutePolicy { mode: PolicyMode::Balanced, budget_usd: Some(1.0), allow_paid: false, manual_selection: None };
        assert_eq!(PolicyRouter::select(&registry, &[paid.clone()], &no_permission, &mut ledger, "a"), Err(RouteError::PaidNotAuthorized));
        let no_budget = RoutePolicy { mode: PolicyMode::Balanced, budget_usd: None, allow_paid: true, manual_selection: None };
        assert_eq!(PolicyRouter::select(&registry, &[paid.clone()], &no_budget, &mut ledger, "a"), Err(RouteError::BudgetRequired));
        let insufficient = RoutePolicy { mode: PolicyMode::Balanced, budget_usd: Some(0.5), allow_paid: true, manual_selection: None };
        assert_eq!(PolicyRouter::select(&registry, &[paid], &insufficient, &mut ledger, "a"), Err(RouteError::Budget(BudgetError::BudgetExceeded)));
    }

    #[test]
    fn unknown_cost_is_not_zero_even_for_manual_selection() {
        let registry = registry(vec![capability("unknown", CostModel::Unknown)]);
        let mut selected = candidate("unknown", 100);
        selected.user_selected = true;
        let mut ledger = UsageLedger::default();
        assert_eq!(
            PolicyRouter::select(&registry, &[selected], &RoutePolicy {
                mode: PolicyMode::Manual, budget_usd: Some(100.0), allow_paid: true, manual_selection: Some("unknown".into()),
            }, &mut ledger, "request"),
            Err(RouteError::UnknownCost)
        );
        assert_eq!(ledger.reserved_usd(), 0.0);
    }

    #[test]
    fn unknown_prior_spend_blocks_new_paid_reservations() {
        let registry = registry(vec![capability("paid", CostModel::Paid { price: None })]);
        let mut paid = candidate("paid", 100);
        paid.maximum_cost_usd = Some(0.1);
        let mut ledger = UsageLedger::default();
        ledger.add(Usage::default(), None);
        let result = PolicyRouter::select(&registry, &[paid], &RoutePolicy {
            mode: PolicyMode::Balanced, budget_usd: Some(1.0), allow_paid: true, manual_selection: None,
        }, &mut ledger, "request");
        assert_eq!(result, Err(RouteError::Budget(BudgetError::UnknownSpend)));
    }

    #[test]
    fn manual_selection_is_exact_and_legacy_delegates_without_reserving() {
        let registry = registry(vec![
            capability("one", CostModel::ConfirmedFree),
            capability("two", CostModel::ConfirmedFree),
        ]);
        let mut one = candidate("one", 10);
        one.user_selected = true;
        let mut ledger = UsageLedger::default();
        assert_eq!(
            PolicyRouter::select(&registry, &[one.clone()], &RoutePolicy {
                mode: PolicyMode::Manual, budget_usd: None, allow_paid: false, manual_selection: Some("one".into()),
            }, &mut ledger, "manual"),
            Ok(RouteDecision::Selected { capability_id: "one".into(), reservation_id: None })
        );
        assert_eq!(PolicyRouter::select(&registry, &[one], &RoutePolicy::default(), &mut ledger, "legacy"), Ok(RouteDecision::UseLegacy));
        assert_eq!(ledger.reserved_usd(), 0.0);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn duplicate_registration_does_not_replace_the_existing_capability() {
        let mut registry = CapabilityRegistry::default();
        let first = capability("same", CostModel::ConfirmedFree);
        assert_eq!(registry.register(first.clone()), Ok(()));
        assert_eq!(registry.register(capability("same", CostModel::Paid { price: None })), Err(RegistryError::DuplicateId));
        assert_eq!(registry.get("same"), Some(&first));
    }

    #[test]
    fn verified_free_and_quota_records_need_a_date_and_valid_quota() {
        let mut registry = CapabilityRegistry::default();
        let mut missing_date = capability("free", CostModel::ConfirmedFree);
        missing_date.verified_at = None;
        assert_eq!(registry.register(missing_date), Err(RegistryError::InvalidVerificationDate));
        let invalid_quota = capability("tier", CostModel::FreeTier {
            quota: Quota { amount: 0, unit: "requests".into(), period: "day".into(), resets_at: None },
        });
        assert_eq!(registry.register(invalid_quota), Err(RegistryError::InvalidQuota));
    }
}
