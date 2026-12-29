# Work Plan

Backlog snapshot from current GitHub label state, maintained by the Guide role.
Direction lives in the hand-written roadmap: `ROADMAP.md`.

The body below is a snapshot of GitHub label state as of the last merged docs-maintenance PR — it may lag live labels until the next one merges. The `_Generated:` stamp at the top of the generated region dates the snapshot; `git log -1 -- WORK_PLAN.md` finds the merge that wrote it.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

<!-- guide:plan-body:start -->
_Generated: 2026-12-29T10:36:35Z (snapshot; compare against live labels)_
## Operator Attention: Merge-Risk-Hold Pileup

Judge-approved PRs under a hold (`loom:blocked` or `loom:operator`) — a human merge decision, or the prerequisite shown, is missing.

_None._

## Very Important

`loom:very-important` (one counts per workspace); every stage takes these first.

_None._

## Important

`loom:important`; taken before unlabelled work.

- **#61**: Draw the five-transistor OTA with the planner's own routes on sky130 and pass DRC and LVS

## Ready

Human-approved issues (`loom:issue`) ready for implementation — excluding held (`loom:blocked`/`loom:operator`/`loom:frozen`), `loom:building`, and issues with an open linked PR (native admission `OPEN_PR`; listed under Issues with Open PRs).

_None._

## Issues with Open PRs (Not Dispatchable)

`loom:issue` issues an open linked PR already holds — native admission would refuse them (`OPEN_PR`); listed with the PR and its stage, not counted above.

_None._

## In Progress

Issues currently being built (`loom:building`).

- **#61**: Draw the five-transistor OTA with the planner's own routes on sky130 and pass DRC and LVS
- **#62**: Place matched groups inside a guard ring: support encloses in the checker and the placer

## PRs Awaiting Review

PRs waiting on Judge (`loom:review-requested`).

_None._

## Approved (Awaiting Merge)

PRs that passed review (`loom:pr`); unmarked PRs are queued for Champion auto-merge, PRs marked `*(held …)*` are not (the hold decides), and PRs marked `*(draft: not queued)*` are drafts the Champion queue skips.

_None._

## Proposed

Issues carrying `loom:curated`.

- **#61**: Draw the five-transistor OTA with the planner's own routes on sky130 and pass DRC and LVS *(curated)*
- **#62**: Place matched groups inside a guard ring: support encloses in the checker and the placer *(curated)*
- **#63**: Route and independently check wires through guard-ring openings *(curated)* *(held)*

## Proposed (Architect / Hermit)

- **#36**: Remove the unread footprint record from the hand-placed OTA case *(hermit)* *(held)*
- **#41**: Derive the router’s failure history from completed routes *(hermit)*
- **#46**: Return a Connection from the emit path planner and remove the duplicate Planned struct *(hermit)*
- **#50**: Compute constructive pair quotas directly from the original counts *(hermit)*
- **#51**: Borrow pin records and variant IDs in the placer *(hermit)*
- **#60**: Remove the duplicated pattern example from the crate documentation *(hermit)*

## Epics

_None._

## Backlog Balance

| Bucket | Count |
|------|-------|
| Operator merge-risk holds | 0 |
| Very important | 0 |
| Important | 1 |
| Ready (`loom:issue`, net of holds/building/open-linked-PRs) | 0 |
| In Progress (`loom:building`) | 2 |
| Held, no other bucket | 0 |
| PRs awaiting review | 0 |
| Approved PRs awaiting merge | 0 |
| Curated | 3 |
| Architect / Hermit proposals | 6 |
| Active epics | 0 |
<!-- guide:plan-body:end -->
