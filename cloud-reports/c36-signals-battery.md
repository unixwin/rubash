# C36 · Advanced signals and traps

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

**150 original probes · 126 MATCH · 24 DIFFERENCE.** Exit statuses agreed on every original. Stdout alone differed in 23 probes. Stderr alone differed in [146](#146-signal-dispositions-after-an-asynchronous-function), where GNU env reported ignored INT and QUIT under rubash.

The largest cluster concerns a signal sent inside another handler. In [001](#001-usr2-inside-usr1), rubash printed the inner marker after the main script resumed. Bash printed it inside the outer handler. In [009](#009-the-peer-marker-is-absent-at-end-of-file), the script ended without another command and rubash never printed the peer marker. The project uses a different WSL reference build. These observations are specific to the two binaries tested here and need confirmation against that reference before drawing conclusions about compatibility.

[Probe index](#probe-index) · [Difference dossiers](#difference-dossiers) · [Raw results in hex](c36-signals-battery/results.json) · [Runner](c36-signals-battery/run.py)

## Coverage

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| IDs | Primary subject | Probes | MATCH | DIFFERENCE |
| --- | --- | ---: | ---: | ---: |
| 001–015 | Nested signal delivery | 15 | 3 | 12 |
| 016–030 | Signals and traps during EXIT, ERR, DEBUG and RETURN | 15 | 15 | 0 |
| 031–045 | SIGCHLD and child completion | 15 | 11 | 4 |
| 046–060 | SIGWINCH | 15 | 14 | 1 |
| 061–075 | SIGURG | 15 | 13 | 2 |
| 076–090 | Trap listings and restoration | 15 | 14 | 1 |
| 091–105 | EXIT across execution contexts | 15 | 14 | 1 |
| 106–120 | ERR and errtrace | 15 | 15 | 0 |
| 121–135 | DEBUG and functrace | 15 | 15 | 0 |
| 136–150 | Background job dispositions | 15 | 12 | 3 |
| | **Total** | **150** | **126** | **24** |

## How to reproduce

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

- Tested rubash at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` from `main`. The locked debug build at `target/debug/rubash` reported `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` and `build: 305f14c0d (debug)`.
- The comparator was `/usr/bin/bash`. Both executables ran on Linux `6.18.64` for `x86_64`. The [ledger](c36-signals-battery/results.json) identifies both binaries and every script by SHA-256.
- I wrote these probes from scratch without using a published corpus. The runner copies the exact LF-terminated bytes into a fresh directory as `p.sh`, then invokes each executable directly with that filename. This keeps diagnostic paths identical. Each run has its own session, no terminal, stdin from `/dev/null`, and only `PATH=/usr/bin:/bin`, `HOME=.`, `LC_ALL=C` and `TZ=UTC` in its initial environment. The runner unblocks signals and resets the tested dispositions before exec.
- In the recorded run, each shell ran every original and each of the 24 reductions 10 times. All repetitions agreed within each shell. A five-second timeout or inconsistent repeat aborts the runner. The totals count each original once and exclude the reductions.
- MATCH requires equal stdout bytes, equal stderr bytes and equal process return codes. DIFFERENCE means at least one field differed. Capture uses separate pipes without decoding, trimming, sorting or merging events across streams. The ledger stores lowercase hex for each stream and the signed process return code for status.
- Reproduce from the repository root on this host with Python 3, GNU coreutils, dash and Perl available. Rebuilding at the report commit can change the rubash build stamp. Product sources are unchanged from the tested revision.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --locked --bin rubash
python3 cloud-reports/c36-signals-battery/run.py --repeat 10 > target/c36-repeat.json
```

For one case, add a filter such as `--pattern '001-*.sh'` to the Python command. The runner also checks the corresponding reduction when present.

## Probe index

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

Each filename links to its complete source. Each DIFFERENCE links to its dossier.

| Original file | Verdict | Unequal field |
| --- | --- | --- |
| [001-nested-cross-delivery.sh](c36-signals-battery/probes/001-nested-cross-delivery.sh) | [DIFFERENCE](#001-usr2-inside-usr1) | stdout |
| [002-nested-three-level.sh](c36-signals-battery/probes/002-nested-three-level.sh) | [DIFFERENCE](#002-a-three-signal-chain) | stdout |
| [003-nested-self-once.sh](c36-signals-battery/probes/003-nested-self-once.sh) | [DIFFERENCE](#003-a-handler-signals-itself-once) | stdout |
| [004-nested-replace-self.sh](c36-signals-battery/probes/004-nested-replace-self.sh) | [DIFFERENCE](#004-replacing-the-active-handler) | stdout |
| [005-nested-muted-self.sh](c36-signals-battery/probes/005-nested-muted-self.sh) | MATCH | — |
| [006-nested-install-peer.sh](c36-signals-battery/probes/006-nested-install-peer.sh) | [DIFFERENCE](#006-installing-a-handler-during-winch) | stdout |
| [007-nested-drop-peer.sh](c36-signals-battery/probes/007-nested-drop-peer.sh) | MATCH | — |
| [008-nested-inner-disarms-outer.sh](c36-signals-battery/probes/008-nested-inner-disarms-outer.sh) | [DIFFERENCE](#008-the-inner-action-resets-its-caller) | stdout |
| [009-nested-pair-backedge.sh](c36-signals-battery/probes/009-nested-pair-backedge.sh) | [DIFFERENCE](#009-the-peer-marker-is-absent-at-end-of-file) | stdout |
| [010-nested-inner-exits.sh](c36-signals-battery/probes/010-nested-inner-exits.sh) | [DIFFERENCE](#010-exit-from-an-inner-handler) | stdout |
| [011-nested-nested-status.sh](c36-signals-battery/probes/011-nested-nested-status.sh) | [DIFFERENCE](#011-status-printed-by-a-nested-handler) | stdout |
| [012-nested-dynamic-local.sh](c36-signals-battery/probes/012-nested-dynamic-local.sh) | [DIFFERENCE](#012-function-local-state-during-delivery) | stdout |
| [013-nested-nested-arguments.sh](c36-signals-battery/probes/013-nested-nested-arguments.sh) | [DIFFERENCE](#013-positional-arguments-changed-by-a-peer) | stdout |
| [014-nested-two-peers.sh](c36-signals-battery/probes/014-nested-two-peers.sh) | [DIFFERENCE](#014-two-signals-sent-in-reverse-numerical-order) | stdout |
| [015-nested-inner-rebind.sh](c36-signals-battery/probes/015-nested-inner-rebind.sh) | MATCH | — |
| [016-during-exit-sends.sh](c36-signals-battery/probes/016-during-exit-sends.sh) | MATCH | — |
| [017-during-exit-arms.sh](c36-signals-battery/probes/017-during-exit-arms.sh) | MATCH | — |
| [018-during-signal-rewrites-exit.sh](c36-signals-battery/probes/018-during-signal-rewrites-exit.sh) | MATCH | — |
| [019-during-exit-replaces-self.sh](c36-signals-battery/probes/019-during-exit-replaces-self.sh) | MATCH | — |
| [020-during-signal-fails.sh](c36-signals-battery/probes/020-during-signal-fails.sh) | MATCH | — |
| [021-during-err-sends.sh](c36-signals-battery/probes/021-during-err-sends.sh) | MATCH | — |
| [022-during-err-fails.sh](c36-signals-battery/probes/022-during-err-fails.sh) | MATCH | — |
| [023-during-exit-fails.sh](c36-signals-battery/probes/023-during-exit-fails.sh) | MATCH | — |
| [024-during-debug-sends.sh](c36-signals-battery/probes/024-during-debug-sends.sh) | MATCH | — |
| [025-during-signal-starts-debug.sh](c36-signals-battery/probes/025-during-signal-starts-debug.sh) | MATCH | — |
| [026-during-debug-in-exit.sh](c36-signals-battery/probes/026-during-debug-in-exit.sh) | MATCH | — |
| [027-during-exit-in-err.sh](c36-signals-battery/probes/027-during-exit-in-err.sh) | MATCH | — |
| [028-during-return-sends.sh](c36-signals-battery/probes/028-during-return-sends.sh) | MATCH | — |
| [029-during-trapped-return.sh](c36-signals-battery/probes/029-during-trapped-return.sh) | MATCH | — |
| [030-during-child-in-exit.sh](c36-signals-battery/probes/030-during-child-in-exit.sh) | MATCH | — |
| [031-chld-foreground.sh](c36-signals-battery/probes/031-chld-foreground.sh) | MATCH | — |
| [032-chld-failing-child.sh](c36-signals-battery/probes/032-chld-failing-child.sh) | MATCH | — |
| [033-chld-count.sh](c36-signals-battery/probes/033-chld-count.sh) | MATCH | — |
| [034-chld-builtin-only.sh](c36-signals-battery/probes/034-chld-builtin-only.sh) | MATCH | — |
| [035-chld-group.sh](c36-signals-battery/probes/035-chld-group.sh) | [DIFFERENCE](#035-chld-after-a-parenthesized-command) | stdout |
| [036-chld-substitution.sh](c36-signals-battery/probes/036-chld-substitution.sh) | [DIFFERENCE](#036-chld-after-a-command-substitution) | stdout |
| [037-chld-pipeline.sh](c36-signals-battery/probes/037-chld-pipeline.sh) | [DIFFERENCE](#037-chld-count-for-a-pipeline) | stdout |
| [038-chld-wait-pid.sh](c36-signals-battery/probes/038-chld-wait-pid.sh) | MATCH | — |
| [039-chld-wait-all.sh](c36-signals-battery/probes/039-chld-wait-all.sh) | MATCH | — |
| [040-chld-ignore-wait.sh](c36-signals-battery/probes/040-chld-ignore-wait.sh) | MATCH | — |
| [041-chld-disarm.sh](c36-signals-battery/probes/041-chld-disarm.sh) | MATCH | — |
| [042-chld-replace.sh](c36-signals-battery/probes/042-chld-replace.sh) | MATCH | — |
| [043-chld-manual.sh](c36-signals-battery/probes/043-chld-manual.sh) | MATCH | — |
| [044-chld-sends-usr.sh](c36-signals-battery/probes/044-chld-sends-usr.sh) | [DIFFERENCE](#044-usr1-sent-from-chld) | stdout |
| [045-chld-err-order.sh](c36-signals-battery/probes/045-chld-err-order.sh) | MATCH | — |
| [046-winch-default.sh](c36-signals-battery/probes/046-winch-default.sh) | MATCH | — |
| [047-winch-resize.sh](c36-signals-battery/probes/047-winch-resize.sh) | MATCH | — |
| [048-winch-numeric.sh](c36-signals-battery/probes/048-winch-numeric.sh) | MATCH | — |
| [049-winch-external.sh](c36-signals-battery/probes/049-winch-external.sh) | MATCH | — |
| [050-winch-ignore-then-catch.sh](c36-signals-battery/probes/050-winch-ignore-then-catch.sh) | MATCH | — |
| [051-winch-restore-default.sh](c36-signals-battery/probes/051-winch-restore-default.sh) | MATCH | — |
| [052-winch-inside-loop.sh](c36-signals-battery/probes/052-winch-inside-loop.sh) | MATCH | — |
| [053-winch-function-scope.sh](c36-signals-battery/probes/053-winch-function-scope.sh) | MATCH | — |
| [054-winch-child-local.sh](c36-signals-battery/probes/054-winch-child-local.sh) | [DIFFERENCE](#054-winch-targeted-at-the-subshell) | stdout |
| [055-winch-substitution-target.sh](c36-signals-battery/probes/055-winch-substitution-target.sh) | MATCH | — |
| [056-winch-conditional.sh](c36-signals-battery/probes/056-winch-conditional.sh) | MATCH | — |
| [057-winch-rearm.sh](c36-signals-battery/probes/057-winch-rearm.sh) | MATCH | — |
| [058-winch-redirection.sh](c36-signals-battery/probes/058-winch-redirection.sh) | MATCH | — |
| [059-winch-exit-code.sh](c36-signals-battery/probes/059-winch-exit-code.sh) | MATCH | — |
| [060-winch-erase-in-function.sh](c36-signals-battery/probes/060-winch-erase-in-function.sh) | MATCH | — |
| [061-urg-default.sh](c36-signals-battery/probes/061-urg-default.sh) | MATCH | — |
| [062-urg-install-numeric.sh](c36-signals-battery/probes/062-urg-install-numeric.sh) | MATCH | — |
| [063-urg-external.sh](c36-signals-battery/probes/063-urg-external.sh) | MATCH | — |
| [064-urg-mix-aliases.sh](c36-signals-battery/probes/064-urg-mix-aliases.sh) | MATCH | — |
| [065-urg-ignore-subgroup.sh](c36-signals-battery/probes/065-urg-ignore-subgroup.sh) | MATCH | — |
| [066-urg-remove-once.sh](c36-signals-battery/probes/066-urg-remove-once.sh) | MATCH | — |
| [067-urg-while-gate.sh](c36-signals-battery/probes/067-urg-while-gate.sh) | MATCH | — |
| [068-urg-replace-from-handler.sh](c36-signals-battery/probes/068-urg-replace-from-handler.sh) | MATCH | — |
| [069-urg-command-list.sh](c36-signals-battery/probes/069-urg-command-list.sh) | MATCH | — |
| [070-urg-child-install.sh](c36-signals-battery/probes/070-urg-child-install.sh) | [DIFFERENCE](#070-urg-installed-inside-a-subshell) | stdout |
| [071-urg-function-args.sh](c36-signals-battery/probes/071-urg-function-args.sh) | MATCH | — |
| [072-urg-ignores-in-child.sh](c36-signals-battery/probes/072-urg-ignores-in-child.sh) | MATCH | — |
| [073-urg-switch-signals.sh](c36-signals-battery/probes/073-urg-switch-signals.sh) | MATCH | — |
| [074-urg-command-substitution.sh](c36-signals-battery/probes/074-urg-command-substitution.sh) | [DIFFERENCE](#074-urg-output-captured-by-substitution) | stdout |
| [075-urg-status-restored.sh](c36-signals-battery/probes/075-urg-status-restored.sh) | MATCH | — |
| [076-listing-empty-filter.sh](c36-signals-battery/probes/076-listing-empty-filter.sh) | MATCH | — |
| [077-listing-mixed-order.sh](c36-signals-battery/probes/077-listing-mixed-order.sh) | MATCH | — |
| [078-listing-repeat-operands.sh](c36-signals-battery/probes/078-listing-repeat-operands.sh) | MATCH | — |
| [079-listing-aliases.sh](c36-signals-battery/probes/079-listing-aliases.sh) | MATCH | — |
| [080-listing-action-apostrophe.sh](c36-signals-battery/probes/080-listing-action-apostrophe.sh) | MATCH | — |
| [081-listing-multiline.sh](c36-signals-battery/probes/081-listing-multiline.sh) | MATCH | — |
| [082-listing-erase-single.sh](c36-signals-battery/probes/082-listing-erase-single.sh) | MATCH | — |
| [083-listing-ignore-pseudo.sh](c36-signals-battery/probes/083-listing-ignore-pseudo.sh) | MATCH | — |
| [084-listing-invalid-among-valid.sh](c36-signals-battery/probes/084-listing-invalid-among-valid.sh) | MATCH | — |
| [085-listing-end-options.sh](c36-signals-battery/probes/085-listing-end-options.sh) | MATCH | — |
| [086-listing-roundtrip.sh](c36-signals-battery/probes/086-listing-roundtrip.sh) | MATCH | — |
| [087-listing-subshell-first.sh](c36-signals-battery/probes/087-listing-subshell-first.sh) | MATCH | — |
| [088-listing-subshell-after-mutation.sh](c36-signals-battery/probes/088-listing-subshell-after-mutation.sh) | [DIFFERENCE](#088-listing-after-a-subshell-changes-a-trap) | stdout |
| [089-listing-command-substitution.sh](c36-signals-battery/probes/089-listing-command-substitution.sh) | MATCH | — |
| [090-listing-special-all.sh](c36-signals-battery/probes/090-listing-special-all.sh) | MATCH | — |
| [091-exit-group.sh](c36-signals-battery/probes/091-exit-group.sh) | MATCH | — |
| [092-exit-set-in-group.sh](c36-signals-battery/probes/092-exit-set-in-group.sh) | MATCH | — |
| [093-exit-implicit-group.sh](c36-signals-battery/probes/093-exit-implicit-group.sh) | MATCH | — |
| [094-exit-clear-in-group.sh](c36-signals-battery/probes/094-exit-clear-in-group.sh) | MATCH | — |
| [095-exit-substitution.sh](c36-signals-battery/probes/095-exit-substitution.sh) | MATCH | — |
| [096-exit-substitution-local.sh](c36-signals-battery/probes/096-exit-substitution-local.sh) | MATCH | — |
| [097-exit-set-in-function.sh](c36-signals-battery/probes/097-exit-set-in-function.sh) | MATCH | — |
| [098-exit-function-exits.sh](c36-signals-battery/probes/098-exit-function-exits.sh) | MATCH | — |
| [099-exit-function-clears.sh](c36-signals-battery/probes/099-exit-function-clears.sh) | MATCH | — |
| [100-exit-group-function.sh](c36-signals-battery/probes/100-exit-group-function.sh) | [DIFFERENCE](#100-exit-in-a-function-with-a-subshell-body) | stdout |
| [101-exit-nested-functions.sh](c36-signals-battery/probes/101-exit-nested-functions.sh) | MATCH | — |
| [102-exit-pipeline.sh](c36-signals-battery/probes/102-exit-pipeline.sh) | MATCH | — |
| [103-exit-async.sh](c36-signals-battery/probes/103-exit-async.sh) | MATCH | — |
| [104-exit-inherited-errtrace.sh](c36-signals-battery/probes/104-exit-inherited-errtrace.sh) | MATCH | — |
| [105-exit-failed-errexit.sh](c36-signals-battery/probes/105-exit-failed-errexit.sh) | MATCH | — |
| [106-err-function-default.sh](c36-signals-battery/probes/106-err-function-default.sh) | MATCH | — |
| [107-err-function-traced.sh](c36-signals-battery/probes/107-err-function-traced.sh) | MATCH | — |
| [108-err-function-final.sh](c36-signals-battery/probes/108-err-function-final.sh) | MATCH | — |
| [109-err-nested-off.sh](c36-signals-battery/probes/109-err-nested-off.sh) | MATCH | — |
| [110-err-condition-suppression.sh](c36-signals-battery/probes/110-err-condition-suppression.sh) | MATCH | — |
| [111-err-group-default.sh](c36-signals-battery/probes/111-err-group-default.sh) | MATCH | — |
| [112-err-group-traced.sh](c36-signals-battery/probes/112-err-group-traced.sh) | MATCH | — |
| [113-err-substitution-default.sh](c36-signals-battery/probes/113-err-substitution-default.sh) | MATCH | — |
| [114-err-substitution-traced.sh](c36-signals-battery/probes/114-err-substitution-traced.sh) | MATCH | — |
| [115-err-async.sh](c36-signals-battery/probes/115-err-async.sh) | MATCH | — |
| [116-err-pipeline.sh](c36-signals-battery/probes/116-err-pipeline.sh) | MATCH | — |
| [117-err-local-override.sh](c36-signals-battery/probes/117-err-local-override.sh) | MATCH | — |
| [118-err-return-from-trap.sh](c36-signals-battery/probes/118-err-return-from-trap.sh) | MATCH | — |
| [119-err-inherited-listing.sh](c36-signals-battery/probes/119-err-inherited-listing.sh) | MATCH | — |
| [120-err-erase-in-child.sh](c36-signals-battery/probes/120-err-erase-in-child.sh) | MATCH | — |
| [121-debug-function-default.sh](c36-signals-battery/probes/121-debug-function-default.sh) | MATCH | — |
| [122-debug-function-traced.sh](c36-signals-battery/probes/122-debug-function-traced.sh) | MATCH | — |
| [123-debug-attribute.sh](c36-signals-battery/probes/123-debug-attribute.sh) | MATCH | — |
| [124-debug-nested-functions.sh](c36-signals-battery/probes/124-debug-nested-functions.sh) | MATCH | — |
| [125-debug-group-default.sh](c36-signals-battery/probes/125-debug-group-default.sh) | MATCH | — |
| [126-debug-group-traced.sh](c36-signals-battery/probes/126-debug-group-traced.sh) | MATCH | — |
| [127-debug-substitution-default.sh](c36-signals-battery/probes/127-debug-substitution-default.sh) | MATCH | — |
| [128-debug-substitution-traced.sh](c36-signals-battery/probes/128-debug-substitution-traced.sh) | MATCH | — |
| [129-debug-async.sh](c36-signals-battery/probes/129-debug-async.sh) | MATCH | — |
| [130-debug-inside-install.sh](c36-signals-battery/probes/130-debug-inside-install.sh) | MATCH | — |
| [131-debug-disable-tracing.sh](c36-signals-battery/probes/131-debug-disable-tracing.sh) | MATCH | — |
| [132-debug-recursive.sh](c36-signals-battery/probes/132-debug-recursive.sh) | MATCH | — |
| [133-debug-traced-return.sh](c36-signals-battery/probes/133-debug-traced-return.sh) | MATCH | — |
| [134-debug-extdebug-skip.sh](c36-signals-battery/probes/134-debug-extdebug-skip.sh) | MATCH | — |
| [135-debug-remove-in-group.sh](c36-signals-battery/probes/135-debug-remove-in-group.sh) | MATCH | — |
| [136-bg-exec-mask.sh](c36-signals-battery/probes/136-bg-exec-mask.sh) | MATCH | — |
| [137-bg-caught-int-quit.sh](c36-signals-battery/probes/137-bg-caught-int-quit.sh) | MATCH | — |
| [138-bg-ignored-hup.sh](c36-signals-battery/probes/138-bg-ignored-hup.sh) | MATCH | — |
| [139-bg-catch-vs-ignore.sh](c36-signals-battery/probes/139-bg-catch-vs-ignore.sh) | MATCH | — |
| [140-bg-reset-ignore.sh](c36-signals-battery/probes/140-bg-reset-ignore.sh) | MATCH | — |
| [141-bg-self-int.sh](c36-signals-battery/probes/141-bg-self-int.sh) | MATCH | — |
| [142-bg-self-quit.sh](c36-signals-battery/probes/142-bg-self-quit.sh) | MATCH | — |
| [143-bg-child-trap-int.sh](c36-signals-battery/probes/143-bg-child-trap-int.sh) | MATCH | — |
| [144-bg-child-trap-quit.sh](c36-signals-battery/probes/144-bg-child-trap-quit.sh) | MATCH | — |
| [145-bg-ignored-term.sh](c36-signals-battery/probes/145-bg-ignored-term.sh) | MATCH | — |
| [146-bg-function-exec.sh](c36-signals-battery/probes/146-bg-function-exec.sh) | [DIFFERENCE](#146-signal-dispositions-after-an-asynchronous-function) | stderr |
| [147-bg-group-reset.sh](c36-signals-battery/probes/147-bg-group-reset.sh) | [DIFFERENCE](#147-clearing-an-inherited-usr1-ignore) | stdout |
| [148-bg-monitor.sh](c36-signals-battery/probes/148-bg-monitor.sh) | MATCH | — |
| [149-bg-pipeline.sh](c36-signals-battery/probes/149-bg-pipeline.sh) | MATCH | — |
| [150-bg-parent-after-wait.sh](c36-signals-battery/probes/150-bg-parent-after-wait.sh) | [DIFFERENCE](#150-the-int-listing-in-a-background-group) | stdout |

## Difference dossiers

The reductions are the smallest scripts found by removing commands and simplifying handlers while retaining the distinguishing observation. For ordering differences, both markers must still appear in the relevant order. For background jobs, `wait` keeps the shell alive until the job finishes. I tested shorter variants by deleting individual lines and simplifying commands inside handlers. Each reduced script was rerun separately. Sizes include the final LF.

Numeric traps use the Linux signal numbers on this host. In these scripts 0 means EXIT, 1 HUP, 10 USR1, 12 USR2, 17 CHLD, 23 URG and 28 WINCH. A bare `echo` writes one LF. The output blocks use Python bytes literals. `b''` is empty, `\n` is LF, and spaces inside the quotes are significant. The first pair of rows is for the original file and the second pair is for the reduction.

### 001 USR2 inside USR1

The inner marker comes after `resumed` in rubash and between `enter` and `leave` in Bash. The reduction uses a blank line for USR2 and `x` for the next command.

[Original · 100 bytes](c36-signals-battery/probes/001-nested-cross-delivery.sh) · [Minimized · 54 bytes](c36-signals-battery/minimized/001-nested-cross-delivery.sh)

```bash
trap echo 12
trap 'kill -12 $$' 10
kill -10 $$
echo x
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'enter\nleave\nresumed\ninner\n'  stderr=b''
Original  bash    status=0   stdout=b'enter\ninner\nleave\nresumed\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'x\n\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\nx\n'  stderr=b''
```

### 002 A three-signal chain

USR1 triggers WINCH, which triggers URG. In rubash each closing letter precedes the next handler. Bash prints the innermost `u` before both closing letters. The reduced `:` lets both shells reach the innermost marker.

[Original · 134 bytes](c36-signals-battery/probes/002-nested-three-level.sh) · [Minimized · 78 bytes](c36-signals-battery/minimized/002-nested-three-level.sh)

```bash
trap echo 23
trap 'kill -23 $$' 28
trap 'kill -28 $$' 10
kill -10 $$
:
echo x
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'AaWw.\nu'  stderr=b''
Original  bash    status=0   stdout=b'AWuwa.\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'x\n\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\nx\n'  stderr=b''
```

### 003 A handler signals itself once

Rubash prints one entry and one return. Bash enters the handler twice before the first call returns. The post-increment bounds re-entry and each entry prints one LF in the reduction.

[Original · 112 bytes](c36-signals-battery/probes/003-nested-self-once.sh) · [Minimized · 48 bytes](c36-signals-battery/minimized/003-nested-self-once.sh)

```bash
trap 'echo;((n++))||kill -10 $$' 10
kill -10 $$
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'up-0\ndown-1\n'  stderr=b''
Original  bash    status=0   stdout=b'up-0\nup-1\ndown-2\ndown-2\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\n\n'  stderr=b''
```

### 004 Replacing the active handler

Rubash prints `tail` before the first replacement runs. Bash runs that replacement before `tail`. One self-signal after replacement is sufficient.

[Original · 128 bytes](c36-signals-battery/probes/004-nested-replace-self.sh) · [Minimized · 54 bytes](c36-signals-battery/minimized/004-nested-replace-self.sh)

```bash
trap 'trap echo 10;kill -10 $$' 10
kill -10 $$
echo x
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'initial\ntail\nreplacement\nreplacement\n'  stderr=b''
Original  bash    status=0   stdout=b'initial\nreplacement\ntail\nreplacement\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'x\n\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\nx\n'  stderr=b''
```

### 006 Installing a handler during WINCH

The newly installed URG action first prints after `set` in rubash and before it in Bash. The second URG delivery can be removed.

[Original · 85 bytes](c36-signals-battery/probes/006-nested-install-peer.sh) · [Minimized · 54 bytes](c36-signals-battery/minimized/006-nested-install-peer.sh)

```bash
trap 'trap echo 23;kill -23 $$' 28
kill -28 $$
echo x
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'set\nhot\nhot\n'  stderr=b''
Original  bash    status=0   stdout=b'hot\nset\nhot\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'x\n\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\nx\n'  stderr=b''
```

### 008 The inner action resets its caller

Rubash still lists the USR1 action inside its handler. Bash has already removed it. Bare `trap` lists actions in the reduction and `trap 10` resets USR1.

[Original · 110 bytes](c36-signals-battery/probes/008-nested-inner-disarms-outer.sh) · [Minimized · 57 bytes](c36-signals-battery/minimized/008-nested-inner-disarms-outer.sh)

```bash
trap 'trap 10' 12
trap 'kill -12 $$;trap' 10
kill -10 $$
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b"trap -- 'kill -USR2 $$; trap -p USR1' SIGUSR1\ntrap -- 'kill -USR2 $$; trap -p USR1' SIGUSR1\ntrap -- 'trap - USR1; echo removed' SIGUSR2\nremoved\n"  stderr=b''
Original  bash    status=0   stdout=b"removed\ntrap -- 'trap - USR1; echo removed' SIGUSR2\n"  stderr=b''
Reduced   rubash  status=0   stdout=b"trap -- 'kill -12 $$;trap' SIGUSR1\ntrap -- 'trap 10' SIGUSR2\n"  stderr=b''
Reduced   bash    status=0   stdout=b"trap -- 'trap 10' SIGUSR2\n"  stderr=b''
```

### 009 The peer marker is absent at end of file

The USR2 marker `back` appears only in Bash. Removing the return signal and its guard leaves the same missing peer at end of file. Compare the extra command in [001](#001-usr2-inside-usr1).

[Original · 118 bytes](c36-signals-battery/probes/009-nested-pair-backedge.sh) · [Minimized · 47 bytes](c36-signals-battery/minimized/009-nested-pair-backedge.sh)

```bash
trap echo 12
trap 'kill -12 $$' 10
kill -10 $$
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'forward\nreturn\n'  stderr=b''
Original  bash    status=0   stdout=b'forward\nback\nreturn\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n'  stderr=b''
```

### 010 Exit from an inner handler

Only rubash prints `past` and `outside`. In the original, both shells reach EXIT with status 23. The reduction retains a single marker after the nested signal and uses a plain `exit`.

[Original · 110 bytes](c36-signals-battery/probes/010-nested-inner-exits.sh) · [Minimized · 52 bytes](c36-signals-battery/minimized/010-nested-inner-exits.sh)

```bash
trap exit 12
trap 'kill -12 $$;echo' 10
kill -10 $$
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=23  stdout=b'past\noutside\nfinal-23\n'  stderr=b''
Original  bash    status=23  stdout=b'final-23\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b''  stderr=b''
```

### 011 Status printed by a nested handler

The URG handler prints status zero in both shells. Its output follows the caller in rubash and precedes it in Bash. A blank line marks the caller in the reduction.

[Original · 108 bytes](c36-signals-battery/probes/011-nested-nested-status.sh) · [Minimized · 57 bytes](c36-signals-battery/minimized/011-nested-nested-status.sh)

```bash
trap 'echo $?' 23
trap 'kill -23 $$' 10
kill -10 $$
echo
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'first-0\nafter-0\nsecond-0\n'  stderr=b''
Original  bash    status=0   stdout=b'second-0\nfirst-0\nafter-0\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n0\n'  stderr=b''
Reduced   bash    status=0   stdout=b'0\n\n'  stderr=b''
```

### 012 Function-local state during delivery

The second handler sees the global `grey` after the function in rubash. Bash sees `red` and the caller observes the change to `teal`. In the reduction only the local variable has a value.

[Original · 180 bytes](c36-signals-battery/probes/012-nested-dynamic-local.sh) · [Minimized · 71 bytes](c36-signals-battery/minimized/012-nested-dynamic-local.sh)

```bash
trap 'echo $x' 12
f(){ local x=a;kill -12 $$;}
trap f 10
kill -10 $$
:
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'local-red\nglobal-grey\nsaw-grey\n'  stderr=b''
Original  bash    status=0   stdout=b'saw-red\nlocal-teal\nglobal-grey\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b'a\n'  stderr=b''
```

### 013 Positional arguments changed by a peer

Rubash prints `inside` before the WINCH handler changes the parameter. Bash prints `modified` on return. In the reduction the caller prints an unset parameter or the new `x`.

[Original · 144 bytes](c36-signals-battery/probes/013-nested-nested-arguments.sh) · [Minimized · 58 bytes](c36-signals-battery/minimized/013-nested-nested-arguments.sh)

```bash
trap 'set x' 28
trap 'kill -28 $$' 23
kill -23 $$
echo $1
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'back-inside\nend-inside\npeer-inside\n'  stderr=b''
Original  bash    status=0   stdout=b'peer-inside\nback-modified\nend-modified\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b'x\n'  stderr=b''
```

### 014 Two signals sent in reverse numerical order

HUP sends USR2 then USR1. Rubash prints their markers in the order 1, 2 after the main marker. Bash prints 2, 1 around the dot. The reduction distinguishes the two handlers with a blank line and `x`.

[Original · 114 bytes](c36-signals-battery/probes/014-nested-two-peers.sh) · [Minimized · 76 bytes](c36-signals-battery/minimized/014-nested-two-peers.sh)

```bash
trap echo 10
trap 'echo x' 12
trap 'kill -12 $$;kill -10 $$' 1
kill -1 $$
:
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'.end\n12'  stderr=b''
Original  bash    status=0   stdout=b'2.1end\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\nx\n'  stderr=b''
Reduced   bash    status=0   stdout=b'x\n\n'  stderr=b''
```

### 035 CHLD after a parenthesized command

Both callers observe status 9. Only Bash prints the CHLD action. A subshell containing a single no-op still triggers the difference.

[Original · 51 bytes](c36-signals-battery/probes/035-chld-group.sh) · [Minimized · 17 bytes](c36-signals-battery/minimized/035-chld-group.sh)

```bash
trap echo 17
(:)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'outer-9\n'  stderr=b''
Original  bash    status=0   stdout=b'group-9\nouter-9\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n'  stderr=b''
```

### 036 CHLD after a command substitution

Both assignments capture `cargo`. Only Bash prints a parent-side CHLD marker. An empty-result substitution suffices.

[Original · 71 bytes](c36-signals-battery/probes/036-chld-substitution.sh) · [Minimized · 18 bytes](c36-signals-battery/minimized/036-chld-substitution.sh)

```bash
trap echo 17
$(:)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'captured-cargo\n'  stderr=b''
Original  bash    status=0   stdout=b'received\ncaptured-cargo\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n'  stderr=b''
```

### 037 CHLD count for a pipeline

The byte count from the pipeline agrees. Rubash counts no CHLD actions and Bash counts two. Each action in the reduced pipeline emits one LF.

[Original · 80 bytes](c36-signals-battery/probes/037-chld-pipeline.sh) · [Minimized · 17 bytes](c36-signals-battery/minimized/037-chld-pipeline.sh)

```bash
trap echo 17
:|:
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'3\nchanges-0\n'  stderr=b''
Original  bash    status=0   stdout=b'3\nchanges-2\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n\n'  stderr=b''
```

### 044 USR1 sent from CHLD

In rubash the USR1 marker follows the last command of CHLD. In Bash it precedes that command. The reduced `sh` reads EOF from standard input and supplies a foreground child.

[Original · 97 bytes](c36-signals-battery/probes/044-chld-sends-usr.sh) · [Minimized · 45 bytes](c36-signals-battery/minimized/044-chld-sends-usr.sh)

```bash
trap echo 10
trap 'kill -10 $$;echo x' 17
sh
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'begin\nstop\nnotice\nmain\n'  stderr=b''
Original  bash    status=0   stdout=b'begin\nnotice\nstop\nmain\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'x\n\n'  stderr=b''
Reduced   bash    status=0   stdout=b'\nx\n'  stderr=b''
```

### 054 WINCH targeted at the subshell

Rubash prints two parent markers and no child marker. Bash prints a child marker and then a parent marker. With only the parent handler installed, the subshell's signal still prints its marker in rubash alone.

[Original · 104 bytes](c36-signals-battery/probes/054-winch-child-local.sh) · [Minimized · 33 bytes](c36-signals-battery/minimized/054-winch-child-local.sh)

```bash
trap echo 28
(kill -28 $BASHPID)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'group\nparent\nparent\n'  stderr=b''
Original  bash    status=0   stdout=b'child\ngroup\nparent\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b''  stderr=b''
```

### 070 URG installed inside a subshell

The child sends URG to `$BASHPID`. Only Bash prints the child's `local` marker. The reduction leaves that handler as the sole source of output.

[Original · 86 bytes](c36-signals-battery/probes/070-urg-child-install.sh) · [Minimized · 33 bytes](c36-signals-battery/minimized/070-urg-child-install.sh)

```bash
(trap echo 23;kill -23 $BASHPID)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'inside\noutside\n'  stderr=b''
Original  bash    status=0   stdout=b'local\ninside\noutside\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n'  stderr=b''
```

### 074 URG output captured by substitution

Rubash captures `end` alone. Bash also captures the URG handler's first line. The reduced outer `echo` shows whether the substitution captured `x`.

[Original · 86 bytes](c36-signals-battery/probes/074-urg-command-substitution.sh) · [Minimized · 43 bytes](c36-signals-battery/minimized/074-urg-command-substitution.sh)

```bash
echo $(trap 'echo x' 23;kill -23 $BASHPID)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'[end]\n'  stderr=b''
Original  bash    status=0   stdout=b'[payload\nend]\n'  stderr=b''
Reduced   rubash  status=0   stdout=b'\n'  stderr=b''
Reduced   bash    status=0   stdout=b'x\n'  stderr=b''
```

### 088 Listing after a subshell changes a trap

After the WINCH change, rubash also lists the parent's URG action in the child. The parent listings agree. Even a WINCH reset followed by bare `trap` exposes the extra action.

[Original · 95 bytes](c36-signals-battery/probes/088-listing-subshell-after-mutation.sh) · [Minimized · 25 bytes](c36-signals-battery/minimized/088-listing-subshell-after-mutation.sh)

```bash
trap : 23
(trap 28;trap)
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b"trap -- 'echo one' SIGURG\ntrap -- 'echo two' SIGWINCH\nparent\ntrap -- 'echo one' SIGURG\n"  stderr=b''
Original  bash    status=0   stdout=b"trap -- 'echo two' SIGWINCH\nparent\ntrap -- 'echo one' SIGURG\n"  stderr=b''
Reduced   rubash  status=0   stdout=b"trap -- ':' SIGURG\n"  stderr=b''
Reduced   bash    status=0   stdout=b''  stderr=b''
```

### 100 EXIT in a function with a subshell body

Only Bash runs the function's EXIT marker. The original return status and parent cleanup agree. The difference survives removal of the explicit return and parent trap.

[Original · 88 bytes](c36-signals-battery/probes/100-exit-group-function.sh) · [Minimized · 19 bytes](c36-signals-battery/minimized/100-exit-group-function.sh)

```bash
f()(trap echo 0)
f
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b'returned-5\nparent\n'  stderr=b''
Original  bash    status=0   stdout=b'return-5\nreturned-5\nparent\n'  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b'\n'  stderr=b''
```

### 146 Signal dispositions after an asynchronous function

GNU env reports ignored INT and QUIT on rubash's stderr and prints nothing in Bash. A background group suffices. In the reduction, `--l` is the GNU env shorthand for `--list-signal-handling`. The child `sh` receives EOF on stdin.

[Original · 68 bytes](c36-signals-battery/probes/146-bg-function-exec.sh) · [Minimized · 23 bytes](c36-signals-battery/minimized/146-bg-function-exec.sh)

```bash
(/bin/env --l sh)&wait
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b''  stderr=b'INT        ( 2): IGNORE\nQUIT       ( 3): IGNORE\n'
Original  bash    status=0   stdout=b''  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b'INT        ( 2): IGNORE\nQUIT       ( 3): IGNORE\n'
Reduced   bash    status=0   stdout=b''  stderr=b''
```

### 147 Clearing an inherited USR1 ignore

After the reset in the job, Perl sees IGNORE under rubash and the default under Bash. Both parents still list an ignored USR1. The reduced Perl command prints the value without a fallback or newline.

[Original · 110 bytes](c36-signals-battery/probes/147-bg-group-reset.sh) · [Minimized · 51 bytes](c36-signals-battery/minimized/147-bg-group-reset.sh)

```bash
trap '' 10
(trap 10;perl -e'print$SIG{USR1}')&wait
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b"IGNORE\ntrap -- '' SIGUSR1\n"  stderr=b''
Original  bash    status=0   stdout=b"default\ntrap -- '' SIGUSR1\n"  stderr=b''
Reduced   rubash  status=0   stdout=b'IGNORE'  stderr=b''
Reduced   bash    status=0   stdout=b''  stderr=b''
```

### 150 The INT listing in a background group

The job lists the parent's INT action in rubash and an empty action in Bash. Both parents later catch INT. Even without a parent trap, Bash alone lists an ignored INT in the job.

[Original · 97 bytes](c36-signals-battery/probes/150-bg-parent-after-wait.sh) · [Minimized · 12 bytes](c36-signals-battery/minimized/150-bg-parent-after-wait.sh)

```bash
(trap)&wait
```

```text
UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original  rubash  status=0   stdout=b"trap -- 'echo parent-int' SIGINT\ndone\nparent-int\nresumed\n"  stderr=b''
Original  bash    status=0   stdout=b"trap -- '' SIGINT\ndone\nparent-int\nresumed\n"  stderr=b''
Reduced   rubash  status=0   stdout=b''  stderr=b''
Reduced   bash    status=0   stdout=b"trap -- '' SIGINT\n"  stderr=b''
```
