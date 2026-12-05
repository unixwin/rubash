# Executor state and hot-file split design (rubash#4208)

## Scope

`Executor` is the engine's process/resource owner plus many unrelated per-command
transients. The first refactor phases must be mechanical: fields keep the same
types, interior mutability, construction values, and clone/fork-copy behavior;
methods move without rewrites; no public API changes. This document is a map for
those phases, not a semantic redesign of Bash behavior.

## Target state grouping

The top-level `Executor` should eventually retain only process/session ownership
and handles to explicit runtime states. Proposed cohesive groups, in dependency
order:

| State struct | Fields and lifetime |
| --- | --- |
| `ProcessResources` | `fd_table`, process image/signal/umask ownership, process env snapshot and journal, thread-locale snapshot, host/external-command backend and host handlers. Lifetime: executor/process resource ownership; fork copies construct explicitly. |
| `JobControlState` | background children, pending completions, coproc retirements and timed-coproc reports, reap/disposal observation counters, SIGCHLD notices, wait-notice pids, procsub child/feed ownership. Lifetime: job table observation points. |
| `ExpansionErrorState` | `evalerror_*`, nounset/conditional/parameter assignment failure latches, command expansion failure flags, reader/eval depth and line state. Lifetime: one reader-level command list, with explicitly documented boundary save/restore. |
| `TrapRuntime` | trap-running bits, trap saved status/context, DEBUG action cache/driver handoff, signal-mailbox pending termsig state, error/exit trap latches. Lifetime: trap action and signal observation frames. |
| `PipelineRuntime` | sequential/concurrent pipeline stdin/stdout stream state, stage routing payloads and ordered chunks, final-stage/pre-traced/refusal/discard marks, stage time-report handoff, stdin-consumption writeback. Lifetime: one pipeline dispatch or stage. |
| `RedirectWalkState` | redirect expansion memos and spellings, preopened handles/generation, probe verdicts, fd-var snapshots/closes/restores, noclobber preparation, exec walk save slots. Lifetime: one command's single GNU `do_redirections` walk model. |
| `ComsubRuntime` | comsub status/parse-error latches, stdin writeback, heredoc warning dedup and occurrence identity, current-shell substitution exit, drain/termsig conduit state. Lifetime: substitution expansion and child handoff. |
| `TempenvFrameState` | tempenv names/marks/bound frames/promoted/propagated names/previous cells and function-tempenv stack. Lifetime: temporary-assignment frames. |
| `ReadRuntime` | `read` deadline/timeout/interruption/EOF/delimiter/edit state plus staged-input timing. Lifetime: one `read` builtin acquisition. |
| `CommandDispatchState` | errexit conversion marks, special-builtin failure, write-failure latches, command wrapper depths, command-string/nofork/exec-tail stamps. Lifetime: one command dispatch. |
| `LexicalFrameState` | ambient/error-trap line state, per-line locale/extquote snapshots, pre-stamped line state. Lifetime: reader unit and nested-list frames. |
| `AliasRuntime` | alias-introduced word count and select scan memo. Lifetime: alias-expanded command reparse. |

Fields that are already semantic shell state must stay in `ShellState`; fields that
are host embedding surface must stay top-level or move to a small `HostWiring`
struct rather than being mixed with transient execution state.

## Hot-file module boundaries

`trap_exec.rs` is currently several owners in one file:

1. fd endpoint mirroring and file/input/output installation;
2. eval/source and trap/signal execution;
3. `exec` spawn and image replacement;
4. scoped/persistent redirection and process-substitution fd ownership;
5. fd-walk/dynamic-fd allocation and close bookkeeping;
6. debugger consult wiring;
7. small shared redirect/stdin helpers.

The safe split is by contiguous `impl Executor` method ranges plus their private
helper types. Methods remain inherent methods, so call sites do not change.
Shared helpers should move only with their owner where possible; otherwise their
visibility is widened no further than `pub(in crate::executor)` and documented as
temporary split plumbing.

`pipeline_exec.rs` has a similar shape: low-level process/pipe wait support,
the pipeline executor proper, and stage-classification/inline-command helpers.
Its embedded tests should move to integration-style or sibling test modules before
further production splits.

## Phase plan

1. **Mechanical state extraction (this phase).** Introduce `ReadRuntimeState` and
   `PipelineRuntimeState` with unchanged field types/values; update references
   mechanically. Split `trap_exec.rs` at existing domain boundaries into sibling
   modules using code moves only.
2. **Redirect/fd-walk state.** Extract `RedirectWalkState` and fd-var bookkeeping;
   convert ad-hoc save/restore pairs into small scope guards only after call-site
   inventory proves the exact boundary.
3. **Expansion/evalerror state.** Extract `ExpansionErrorState` and make every
   clearing boundary explicit; this is high risk because several latches are
   consumed by different eval/source/reader frames.
4. **Trap and comsub runtimes.** Extract `TrapRuntime` and `ComsubRuntime` after
   the trap/signal methods are out of `trap_exec.rs`; add RAII frame guards only
   where the guard exactly matches an existing save/restore pair.
5. **Job/process resources.** Separate host wiring and process resources from
   job-control bookkeeping; audit clone construction because these fields decide
   what must not cross a fork-copy boundary.
6. **Pipeline file split.** Move embedded tests, then split wait/spawn support,
   routing, and stage classification into modules with the same no-rewrite rule.
7. **Reduction target.** Only after the above groups are stable, collapse deeply
   nested boolean latches into typed frame stacks and reduce the top-level field
   count toward the issue target of 50 or fewer.

## Verification rule for every phase

Each phase must compile with unchanged public API and run focused executor tests.
No phase may use the refactor to change Bash semantics, error ordering, clone
inheritance, or latch reset timing. If a moved helper exposes a pre-existing
semantic question, record it as follow-up instead of fixing it inside the
mechanical split.
