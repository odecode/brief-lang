# 2026-12-07 — Per-site allocation partitioning (untracked allocation sites)

**Status:** implementing on `fix/per-site-allocation-partition` (cut from
`codebender` @ `f93e0cd10`).
**Issues:** https://github.com/Randozart/briev-lang/issues/223 (residual).
**Downstream:** odecode/codebender#65 (TUI residual ~43 KB/turn).
**Predecessor:** `docs/plans/2026-12-06-aggregate-return-escape-partition.md`
§Residual.

## Problem

The codebender TUI still grows ~40–43 KB/turn (this machine: ~40 KB/turn on
the frozen fixture). The residual is transient storage allocated under escape
barriers: a callable that owns *any* allocation reachable from an escape root
(returned aggregate, incoming storage, global storage) is emitted as an
all-or-nothing **barrier** (`__briev_region_suspend`), so **every** allocation
below it — including callees' transfer-region results re-homed into a null
parent — is plain `malloc` with no owner and is never freed.

The classification cannot currently express "free the parts that do not
escape, keep the parts that do". `check_export_exactness` blocks the
publisher-demotion path for values that reach nested allocations, and an entry
export cannot unlink nested records.

## Baseline (Rule 12, before changes)

Scripted TUI probe (`mem_tui.py`, pty, `VmRSS`, child `RLIMIT_AS` 1.5 GB, 40
turns, frozen 60-body fixture) against `harness_base` built from the pin
`f93e0cd10`:

| build | idle | after 40 turns | delta/turn | emitted-IR barriers |
|---|---:|---:|---:|---:|
| pin `f93e0cd10` | 2644 KB | 4244 KB | **~40 KB** | **113** |

Valgrind on the scripted TUI (`--leak-check=full`, 3 vs 8 turns, per-stack
diff) attributes the per-turn growth to:

| site (allocation stack) | per-turn |
|---|---:|
| `briev_bits_to_str` ← `builder_string` | ~7.4 KB |
| `coll_resize` (list growth) | ~2.2 KB |
| `coll_resize` ← `tui_window` | ~2.0 KB |
| `json_parse_core` (recursive parse) | ~1.0 KB |
| `stream_step` ← `turn_next` | ~1.0 KB |
| `briev_bits_to_str` ← `briev_str_substr` | ~0.9 KB |
| `__briev_region_malloc` ← `json_parse*` | ~1.3 KB |
| `turn_begin` ← `tui_key_loop` | ~0.5 KB |
| `json_parse` | ~0.5 KB |

The turn path (`stream_step`, `turn_next`, `read_step`, `settle_step`,
`delta_step`, `dispatch_step`, `open_scripted_call`, `open_live_call`,
`scripted_next`) is emitted as barriers (confirmed in the pin's `.ll`); e.g.
`stream_step` calls the transfer regions `messages_to_openai_json` and
`build_stream_request` whose results transfer to a **null parent** and leak.

## Fix

**Per-site allocation partitioning.** For each allocation site, the reclamation
analysis computes its reachability to escape roots *within its owner's own
root* (the existing `escaped` closure: globals, incoming stores, syscalls,
returned value). A site that reaches an escape root is **permanently
untracked**: the emitter marks its IR allocation call, and `reclamation::lower`
consumes the marker so the site **never adopts** into a region frame — it stays
plain `malloc`. The enclosing owner can then be a **region** (not a barrier) for
everything else, and callee transfer-region results re-home into its frame and
are freed at leave.

### Soundness

- An untracked site is never linked into a frame's record list, so frame
  teardown never frees it. This is *strictly weaker* than today's barrier
  behavior (which already leaves the site untracked); it cannot introduce a
  use-after-free.
- The escape closure is transitive: if an untracked allocation A points to B,
  B is reachable from the same escape root and is therefore untracked too. A
  frame never frees a value reachable from an untracked value.
- An owner becomes a region only when **every** escaping allocation of its call
  closure is untracked. An escaping allocation with no site identity (a
  construction site with no `analysis_id`) keeps the owner a barrier —
  conservative, never unsound.
- Sites are keyed by the `analysis_id` already stamped on `Alloc#`/`Malloc#`
  calls by `analysis::allocation::analyze_alloc_strategies`, so the fact is
  identical in the AST and HIR walks (parity gate preserved).

### Emitter-marker protocol

- `emit_alloc` (`Alloc#`) and `emit_malloc` (`Malloc#`) append
  `; briev.untracked_alloc` to the emitted `call ptr @malloc(...)` when the
  site's `analysis_id` is in `ReclamationPlan.untracked_allocations`.
- `reclamation::lower`'s `rewrite_allocator_call` leaves a marked line
  unrewritten (plain `@malloc`), and `owned_call` adoption is skipped for a
  marked owned-return line.

### Composition with iteration regions

The `iteration_candidate` / `transfer_candidate` / `classify` obligations
exclude untracked nodes from the owner's `allocations` set, so a recursive fold
whose only escaping allocations are untracked `Alloc#`/`Malloc#` sites (its
loop-carried builder buffers) can become an iteration region; the per-iteration
frame then owns the rest and frees it at the backedge.

## Tests

- `analysis::reclamation::tests::an_escaping_alloc_site_is_untracked_not_a_barrier`
- `analysis::reclamation::tests::a_non_alloc_escape_keeps_the_barrier`
- `hir::reclamation::tests::plan_matches_ast_for_untracked_allocations`
- `backend::llvm::reclamation::tests::an_untracked_alloc_is_not_rewritten`
- `analysis::allocation::tests::malloc_sites_are_stamped`

## Docs

- `docs/architecture/llvm-memory-management.md` — untracked-allocation
  amendment.
- `BUGS.md` — entry with the residual closure.
- `docs/plans/2026-12-06-aggregate-return-escape-partition.md` — reference.
