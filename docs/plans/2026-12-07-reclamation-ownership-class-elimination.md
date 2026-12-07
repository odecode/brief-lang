# 2026-12-07 — Eliminating the reclamation ownership-proof bug class (discussion)

**Status:** Discussion / brainstorm. **Not a plan of record.** No code accompanies
this document. Drafted for discussion with the Briev author before any work is
committed.

**Context / issues:**
https://github.com/Randozart/briev-lang/issues/223,
https://github.com/Randozart/briev-lang/issues/221,
downstream odecode/codebender#65 (TUI per-turn leak).
**Predecessor:** `docs/plans/2026-12-06-aggregate-return-escape-partition.md`.

## 1. The observation

The codebender TUI per-turn leak has been driven from ~2.7 MB/turn to ~40 KB/turn
(≈36 KB/turn after the 2026-12-07 per-site pass) through a sequence of
independent-looking fixes (#218, #221/#222, #223, #224, and
aggregate-return escape partitioning). Each one removed a distinct site from the
emitted IR's barrier set (183 → 112 → ~104 functions).

The framing "many independent leaks" is misleading. The fixes are **not**
independent bugs; they are **successive manifestations of one class**, and each
patch widens what a single conservative decision procedure can prove. The
residual, and any residual after the current per-site allocation-partitioning
pass, is expected to be the *same* class again — an allocation that cannot be
attributed a real owner.

## 2. The class, stated precisely

Reclamation decides ownership **at function granularity**, with a **boolean**
(barrier / not-a-barrier). When the escape proof **cannot prove** that a
callable's allocations do not escape, the fallback is **"no owner"**: the
allocation is emitted as plain `malloc` and is never freed. Two fundamentals:

1. **Fallback semantics** — *unproven ⇒ untracked (leak).*
2. **Decision structure** — *whole-function boolean* plus a growing pile of
   per-manifestation rules.

Observed manifestations, each of which became a separate patch:

| manifestation | nature |
|---|---|
| implicit-receiver member defns unclassified | a rule gap |
| publisher stores suspending their whole call subtree | a rule gap |
| call images barring their owners | a rule gap |
| HIR `global()` external-storage seed divergence | a walk-parity gap |
| i64 aggregate-handle stores into `%State` | a rule gap |
| loop-carried builder buffers in recursive folds | a rule gap (SCC) |

All six are "a value flows somewhere the analysis does not model" — i.e. the
same failure, different flow.

## 3. Why per-manifestation patches do not converge

The set of "things the proof cannot prove" is **open-ended**. Any new language
construct, stdlib shape, or call pattern can add a new flow that the analysis
does not model, and the failure mode is **silent and unbounded** (a leak). So
each fix closes one hole and a future change can reopen the class. The current
work (per-site allocation partitioning) moves the granularity from function →
allocation site, which is progress, but it still leaves an "escaping ⇒
untracked" bucket that relies on a *real owner elsewhere* to free the value; if
that owner is never discharged, the class recurs.

### Concrete evidence — the 2026-12-07 per-site pass

A first-class per-site allocation-partitioning pass landed on the codebender
fork (compiler `codebender` @ `49d7050a0`): it threads the `Alloc#`/`Malloc#`
`analysis_id` into the graph, records escaping sites in
`ReclamationPlan.untracked_allocations`, and emits `; briev.untracked_alloc` so
those sites stay plain `malloc` while the enclosing region owns the rest.
Measured (interleaved, 2×40 turns): **40.0 → 36.4 KB/turn**, barriers
**113 → 104**.

It did **not** close the turn path, and the reason is exactly the class: the
turn path's escaping allocations are **returned aggregates** (`TurnStep`, a
`StreamCall` copy) and **publisher/incoming stores** — **construction sites with
no `analysis_id`**, so the partition cannot mark them and the
`handle_returns`/`publish_uncovered` refusals stand. A site the decision
procedure cannot *name* falls back to a barrier (no owner) — the concrete form
of "unproven ⇒ untracked". This is the strongest argument for direction 4.2
(a closed, gated untracked set — no allocation may be unclassifiable) and 4.3
(a site identity covering *all* allocation forms, including construction).

## 4. Directions that could close the class

Ordered by leverage. These are alternatives, not a sequence.

### 4.1 Change the fallback: "unproven" must never mean "untracked"
The sound degradation is **coarser ownership**, not **no ownership**: promote a
value the proof cannot place to the coarsest owner provably safe (enclosing
iteration → turn → session). A missed escape then costs a *later* free, never a
leak. This is the highest-leverage single change: it converts a silent,
unbounded failure into a bounded one.

### 4.2 Make the untracked set closed and gated — no silent fallback
The class recurs because its failure mode is invisible: the compiler quietly
emits plain `malloc` for anything it cannot classify. If instead **every**
allocation had to be either region-owned or on an **explicit promotion list**, a
new manifestation would **fail the build** (or trip a leak counter), not leak.
This turns "endless patches" into a **completeness checklist**: the untracked
set is enumerated, finite, and enforced. (This is the leak-domain version of the
project's own "gates assert a positive floor" rule.)

### 4.3 Unify the special cases into one escape/promotion lattice
Implicit receivers, call images, globals, publishers, and loop-carried buffers
are all instances of **one** rule: *value flows to an escape root ⇒ promote*.
Define the roots once (return, incoming, global/`%State`, loop-carried), compute
per-site reachability, and — crucially — solve it as a **fixpoint over the
call-graph SCCs** so recursion/parse loops receive summaries instead of being
barred. This is essentially what the in-flight per-site pass does; the missing
piece for class closure is the interprocedural fixpoint, so there is no
"couldn't determine" bucket.

### 4.4 Arena-with-roots as the base tier
Default = owned by the **shortest enclosing region**; "escape" = membership in
the **persistent root set** (`%State`, transcript). At turn end, free everything
not rooted. This eliminates the class *by construction* — transients need no
escape proof, only a root set. Note: the collection arena was previously
**rejected as a TUI workaround**; this is a different proposal — the arena as
the *ownership model*, not a patch over a missing proof.

## 5. Tensions and soundness constraints

- **Leak → use-after-free is worse than a leak.** Inverting the default to
  "shortest enclosing region" is unsound if the escape analysis misses anything.
  Any of 4.1/4.4 requires a **sound, conservative** promotion analysis
  (over-promote rather than under-own).
- **Coarseness only helps if the promoted set is small.** In a long-lived
  process, a coarse tier that retains everything is just a slower leak. The win
  depends on the genuinely-persistent share being small.
- **Tier lifetimes must nest.** A coarse owner must provably outlive every value
  it owns (the original escape question, one level up).

## 6. Open questions / what to measure first

- What fraction of untracked bytes are **genuinely long-lived** (transcript,
  `%State`) versus **transient-but-unproven**? If transient dominates and the
  rooted set is tiny, 4.4 collapses the class; if the rooted set is large, only
  precise promotion (4.1 + 4.3) helps.
- Can the runtime free a coarse tier cheaply, and does it already have the
  primitives (`__briev_region_export` unlinks records; is there a coarse
  equivalent)?
- Can `%State` writes serve directly as the root set for a turn-scoped arena?
- Is there a natural place to assert the 4.2 invariant (a compile-time check on
  the emitted barrier/allocation set, or a runtime "untracked bytes" counter)?

## 7. Relationship to in-flight work

Per-site allocation partitioning **landed** on the codebender fork (compiler
`codebender` @ `49d7050a0`, `docs/plans/2026-12-07-per-site-allocation-partitioning.md`)
as a step of direction 4.3, and closed ~9% (40.0 → 36.4 KB/turn). It stopped at
the **construction-site identity gap** (§3.1): returned aggregates and
publisher/incoming stores carry no `analysis_id`, so they cannot be partitioned.
The pieces that would turn this from "one more patch" into class closure are:
**a site identity for construction sites** (4.3), the **interprocedural
fixpoint** (4.3), the **fallback change** (4.1), and/or the **enforcement** of a
closed untracked set (4.2).

## 8. Links

- `docs/plans/2026-12-06-aggregate-return-escape-partition.md` — the pass that
  established publisher entry exports, implicit-receiver modeling, call-image
  exclusion, and the HIR global seed.
- `BUGS.md` — 2026-12-06 entry (the residual) and the #218/#221/#223 entries.
- Issues: Randozart/briev-lang#223, #221; odecode/codebender#65.
