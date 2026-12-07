# AI capability registry and policy core

This is an opt-in contract in the craft-anything-ai crate. It does not change default backend selection or the existing fallback chain.

## Reuse boundaries

- CapabilityRegistry describes abilities and source/runtime facts. It is not a second provider catalog: provider adapters own registration and keep their current provider/model tables.
- CostModel is independent of SourceAvailability. An open-source model served by a paid API is still Paid. An open-source client does not prove that model weights or hosted inference are free.
- UsageLedger is a public alias for the existing price::Meter. It adds in-flight reservations to existing usage totals. Per-turn facts continue in the engine's existing model_turn journal. No second usage file, database, or project-usage store is introduced.
- Existing AiHub and BackendConfig paths remain authoritative for Legacy. The new router is not wired into current conversations by default.

## Capability registration

A provider or engine adapter registers a Capability with a stable adapter-owned ID, provider ID, optional model or engine ID, supported operations, source/license metadata, CostModel, runtime requirements, limitations, and verification date.

The verification date must use YYYY-MM-DD form. Confirmed-free and free-tier records without a date are rejected. A free tier needs a non-zero published quota, unit, and period. The registry rejects duplicate IDs rather than overwriting another adapter's entry.

Live availability and remaining quota are not guessed from metadata. A routing caller supplies them in RouteCandidate.

## Routing policy

PolicyRouter::select(registry, candidates, policy, ledger, request_id) returns one decision. It does not make a request, perform retries, or silently try another candidate after a failure.

| Mode | Rule |
|---|---|
| FreeFirst | Prefer verified free, then in-quota free-tier, then user-selected user-hosted routes. Paid is never an automatic fallback. A paid route can be selected only as a user-selected override with allow_paid, a finite budget, and a conservative request maximum. |
| FreeOnly | Only verified free, free-tier with known remaining quota, or user-selected user-hosted capability. Paid and unknown costs are never eligible, even if paid use is otherwise authorized. |
| Balanced | Select the highest caller-supplied performance score among eligible candidates; ties prefer the lower conservative maximum charge. Paid candidates require allow_paid, a finite budget, and a request maximum. |
| Legacy | Return UseLegacy; callers keep current AiHub and fallback behaviour unchanged. This is the default policy. |
| Manual | Use exactly manual_selection when the candidate is available and explicitly selected. Paid use still needs authorization and a budget; unknown cost is rejected. |

A free-tier candidate is eligible only when quota_remaining is Some(true). Unknown availability, exhausted quota, prior failure, unknown cost, or missing paid request caps do not become zero-cost candidates.

## Budget reservation and usage accounting

For a paid route, the router reserves RouteCandidate.maximum_cost_usd in the supplied UsageLedger before returning the selection. The value must be a conservative per-request ceiling, not an average or expected estimate. The same ledger must be shared under exclusive access by all concurrent requests in the same budget domain; a per-conversation ledger cannot enforce a project-wide or account-wide cap on its own.

After a completed paid request, call settle_reserved(request_id, usage, actual_cost_usd). It records usage even when actual cost is unknown or exceeds the reserved ceiling. A settled request ID cannot be reserved or settled again. Unknown settlement makes subsequent paid reservations fail closed; exceeding the reservation is reported after the actual charge is recorded. Use release_budget only when the request is known not to have been sent. For ambiguous timeouts or connection loss, keep the reservation until the outcome is reconciled; do not auto-retry a possibly billed request.

For a completed free-tier request, call record_quota_usage(capability_id, period_key, units). The same ledger aggregates consumption by capability and period; the adapter derives remaining quota using its published quota and authoritative reset information. Use a stable period key for the provider's actual quota window.

Existing model_turn journal entries now carry cost_basis, cost_confidence, and cost_scope alongside the existing token and cost_usd fields:

- price_catalog_estimate / estimated: a configured or built-in rate was applied.
- user_hosted / unknown: cost_usd represents the hosted-provider charge only; total compute, electricity, hosting, and maintenance are not claimed to be free.
- unknown / unknown: no supported price was known.
- provider_reported / confirmed is reserved for an adapter that can provide an authoritative billed amount. Current model adapters do not claim it.

The ledger does not read or store API keys, account credentials, or request headers. Its quota counters and in-flight reservations are session-memory state in this first slice; they are not yet persisted or shared across app restarts. Durable project/account quota enforcement needs an owner-approved persistence adapter and a single shared budget scope, not another parallel ledger.

## Deliberate non-goals

This change does not populate provider catalogs, discover local models, change model/agent/asset/engine adapters, select a new default, change persisted user settings, or wire the policy into the current build loop.

The separate R5.3 decision about a project-wide builder limit and its all-in-flight reservation scope remains open. This module provides a reusable reservation contract for that later integration.
