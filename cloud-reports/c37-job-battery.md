# C37 job-control battery

**203 probes · 154 MATCH · 49 DIFFERENCE**

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/usr/bin/bash` is reference **B** throughout. **R** is the Linux debug build of rubash 1.5.10 at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` from `main`. Its version banner reads `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` and `build: 305f14c0d (debug)`. These measurements describe this environment only. They do not establish conformance to the project's WSL baseline.

[Probe ledger](#probe-ledger) · [Difference dossiers](#difference-dossiers) · [Original scripts](c37-job-battery/probes/) · [Reduced scripts](c37-job-battery/min/) · [Byte evidence](c37-job-battery/evidence.json)

| Family | Probes | MATCH | DIFFERENCE |
|---|---:|---:|---:|
| `fg` selection and return status | 19 | 17 | 2 |
| `bg` selection and resumption | 17 | 16 | 1 |
| `jobs` formats, filters and lookup | 31 | 13 | 18 |
| `wait -n` and `-p` | 29 | 26 | 3 |
| `wait` with PID lists | 22 | 22 | 0 |
| Interactive stop notifications | 15 | 0 | 15 |
| SIGHUP and shell exit | 25 | 23 | 2 |
| `disown` and job retention | 25 | 23 | 2 |
| SIGTSTP and SIGCONT state | 20 | 14 | 6 |
| **Total** | **203** | **154** | **49** |

## Findings

The 49 DIFFERENCE verdicts include 24 stdout-only, 17 stderr-only, 6 status-only and 2 affecting both streams. Both complete passes gave the same verdict for every original script.

- **Formatting accounts for 21 differences.** The only change in those cases was three more ASCII spaces between the state and the command in R. In [037](#037-jobs-plain), for example, R emitted 20 spaces after `Running` and B emitted 17. Another two cases, [171](#171-disown-running-with-explicit) and [182](#182-disown-removed-bg), differ solely in OS-assigned process-group numbers. All remain DIFFERENCE.
- **Job selection and waiting.** After `bg` resumed the older job, R kept the previous value of `$!` and B changed it ([034](#034-bg-saved-last-pid)). Waiting again for an already collected PID returned the child's status in R and 127 in B after both `fg` ([017](#017-fg-consume-then-wait)) and `wait -n` ([083](#083-next-consumed-pid)). All explicit PID-list probes matched.
- **State and notifications.** In [200](#200-state-external-stop), [201](#201-state-external-resume) and [202](#202-state-self-stop), both sides saw the same process state in Linux. The running and stopped job counts disagreed. In [130](#130-notice-background-changed), R reported a stop on stdout at `jobs -n` while B had already sent a notice to stderr.
- **HUP delivery and exit status are separate observations.** Both watchers reported `clear` on default login exit (146), `HUP` with `huponexit` (147) and `clear` after marking the current job with `disown -h` (151). Both saw HUP at `logout 12`, but the shell statuses differed ([148](#148-hup-login-logout)). The previous-job case [153](#153-hup-login-mark-previous) is **timing-sensitive**. Its reduction produced 14 DIFFERENCE and 6 MATCH in 20 additional paired trials.

## Measurement and reproduction

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · Linux x86-64

These are fresh scripts written for this battery. No published test corpus was used. Only original scripts count toward the totals. [run.py](c37-job-battery/run.py) compares the raw tuple of stdout bytes, stderr bytes and process return code. MATCH requires equality of all three. No trimming, decoding, line-ending conversion, PID replacement, prompt removal or sorting precedes comparison. Each negative return code denotes termination by that signal, so `-1` records SIGHUP. A timeout aborts the runner. Both full passes completed within the three-second limit per shell invocation.

1. Each invocation uses a fresh working directory and session with a private controlling PTY. The runner copies the exact script bytes to `p`, sets `LC_ALL=C`, `TERM=dumb`, empty primary and secondary prompts, a private home and a PATH containing the fixture directory, `/usr/bin` and `/bin`. It captures fd 1 and fd 2 in separate binary files. Both shells receive `--noprofile --norc`.
2. File mode invokes the shell with `p` and attaches the PTY slave to stdin. Scripts request monitoring with `set -m` where applicable. Interactive cases use `-i <p` for notices and interactive HUP cases, or `-il <p` for login HUP cases. This exercises prompt boundaries with file input. The transcripts include input echoed by the shells. The interactive launch groups explicitly redirect their own job-start banners.
3. [tick.c](c37-job-battery/tick.c) supplies timed exits, self-stops, a terminal foreground-group check, and an independent `/proc` state reading. `tick watch` blocks HUP, announces readiness and writes `HUP` or `clear` to inherited stdout after the runner observes shell termination and releases it. This tests whether HUP was pending. It cannot distinguish a kernel hangup from a shell-sent signal. The runner reaps or terminates surviving jobs after observation.
4. Some scripts check PID equality, count `jobs` rows or inspect fields inside the script to avoid comparing unrelated PID values. The linked scripts show exactly which bytes they emit. Timing gaps let the shell observe state transitions. Scheduling can still change results on replay.

From the checkout root, with Cargo, a C compiler and Python 3 on Linux, run

```sh
cargo build --locked --bin rubash
python3 cloud-reports/c37-job-battery/run.py probes
python3 cloud-reports/c37-job-battery/run.py min
python3 cloud-reports/c37-job-battery/run.py min '153-*'
```

The optional glob selects a subset. Use `--output PATH` to keep a separate run. Defaults are under `target/issue-suites/results/c37/`. The checked-in [evidence](c37-job-battery/evidence.json) includes SHA-256 digests, invocation flags, hex streams and signed return codes. `probes` holds the first full pass. `min` holds the second reduced pass, which reproduced all 49 differences. Under `repeat`, changed records replace their counterparts to reconstruct the second full pass and first reduced pass. Identical records are shared. The 20 additional paired trials for probe 153 are stored in order by verdict. Each corresponds exactly to the recorded MATCH or DIFFERENCE transcript for that reduction.

## Probe ledger

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · Status columns give the shell return codes. Each DIFFERENCE links to its dossier.

| Original script | Verdict | R | B | Unequal fields |
|---|---|---:|---:|---|
| [001-fg-implicit](c37-job-battery/probes/001-fg-implicit.sh) | MATCH | 22 | 22 | — |
| [002-fg-plus](c37-job-battery/probes/002-fg-plus.sh) | MATCH | 22 | 22 | — |
| [003-fg-percent](c37-job-battery/probes/003-fg-percent.sh) | MATCH | 22 | 22 | — |
| [004-fg-short](c37-job-battery/probes/004-fg-short.sh) | MATCH | 22 | 22 | — |
| [005-fg-minus](c37-job-battery/probes/005-fg-minus.sh) | MATCH | 11 | 11 | — |
| [006-fg-terminated-minus](c37-job-battery/probes/006-fg-terminated-minus.sh) | MATCH | 11 | 11 | — |
| [007-fg-previous-then-current](c37-job-battery/probes/007-fg-previous-then-current.sh) | MATCH | 27 | 27 | — |
| [008-fg-substring](c37-job-battery/probes/008-fg-substring.sh) | MATCH | 11 | 11 | — |
| [009-fg-after-removal](c37-job-battery/probes/009-fg-after-removal.sh) | MATCH | 17 | 17 | — |
| [010-fg-ambiguous](c37-job-battery/probes/010-fg-ambiguous.sh) | MATCH | 1 | 1 | — |
| [011-fg-single-minus](c37-job-battery/probes/011-fg-single-minus.sh) | MATCH | 8 | 8 | — |
| [012-fg-empty-current](c37-job-battery/probes/012-fg-empty-current.sh) | MATCH | 1 | 1 | — |
| [013-fg-stopped-current](c37-job-battery/probes/013-fg-stopped-current.sh) | MATCH | 31 | 31 | — |
| [014-fg-stopped-previous](c37-job-battery/probes/014-fg-stopped-previous.sh) | MATCH | 16 | 16 | — |
| [015-fg-pipeline-tail](c37-job-battery/probes/015-fg-pipeline-tail.sh) | MATCH | 32 | 32 | — |
| [016-fg-tty-handoff](c37-job-battery/probes/016-fg-tty-handoff.sh) | [DIFFERENCE](#016-fg-tty-handoff) | 0 | 0 | stdout |
| [017-fg-consume-then-wait](c37-job-battery/probes/017-fg-consume-then-wait.sh) | [DIFFERENCE](#017-fg-consume-then-wait) | 26 | 127 | status |
| [018-fg-second-spec](c37-job-battery/probes/018-fg-second-spec.sh) | MATCH | 11 | 11 | — |
| [019-fg-monitor-off](c37-job-battery/probes/019-fg-monitor-off.sh) | MATCH | 1 | 1 | — |
| [020-bg-implicit](c37-job-battery/probes/020-bg-implicit.sh) | MATCH | 0 | 0 | — |
| [021-bg-plus](c37-job-battery/probes/021-bg-plus.sh) | MATCH | 0 | 0 | — |
| [022-bg-percent](c37-job-battery/probes/022-bg-percent.sh) | MATCH | 0 | 0 | — |
| [023-bg-short](c37-job-battery/probes/023-bg-short.sh) | MATCH | 0 | 0 | — |
| [024-bg-minus](c37-job-battery/probes/024-bg-minus.sh) | MATCH | 0 | 0 | — |
| [025-bg-terminated-minus](c37-job-battery/probes/025-bg-terminated-minus.sh) | MATCH | 0 | 0 | — |
| [026-bg-all-stopped](c37-job-battery/probes/026-bg-all-stopped.sh) | MATCH | 0 | 0 | — |
| [027-bg-by-id-then-current](c37-job-battery/probes/027-bg-by-id-then-current.sh) | MATCH | 0 | 0 | — |
| [028-bg-already-running](c37-job-battery/probes/028-bg-already-running.sh) | MATCH | 0 | 0 | — |
| [029-bg-second-resume](c37-job-battery/probes/029-bg-second-resume.sh) | MATCH | 0 | 0 | — |
| [030-bg-single-minus](c37-job-battery/probes/030-bg-single-minus.sh) | MATCH | 0 | 0 | — |
| [031-bg-empty-current](c37-job-battery/probes/031-bg-empty-current.sh) | MATCH | 1 | 1 | — |
| [032-bg-bad-then-valid](c37-job-battery/probes/032-bg-bad-then-valid.sh) | MATCH | 1 | 1 | — |
| [033-bg-promote-stop](c37-job-battery/probes/033-bg-promote-stop.sh) | MATCH | 0 | 0 | — |
| [034-bg-saved-last-pid](c37-job-battery/probes/034-bg-saved-last-pid.sh) | [DIFFERENCE](#034-bg-saved-last-pid) | 0 | 1 | status |
| [035-bg-resume-and-wait](c37-job-battery/probes/035-bg-resume-and-wait.sh) | MATCH | 37 | 37 | — |
| [036-bg-monitor-off](c37-job-battery/probes/036-bg-monitor-off.sh) | MATCH | 1 | 1 | — |
| [037-jobs-plain](c37-job-battery/probes/037-jobs-plain.sh) | [DIFFERENCE](#037-jobs-plain) | 0 | 0 | stdout |
| [038-jobs-markers](c37-job-battery/probes/038-jobs-markers.sh) | [DIFFERENCE](#038-jobs-markers) | 0 | 0 | stdout |
| [039-jobs-reverse-operands](c37-job-battery/probes/039-jobs-reverse-operands.sh) | [DIFFERENCE](#039-jobs-reverse-operands) | 0 | 0 | stdout |
| [040-jobs-repeated-spec](c37-job-battery/probes/040-jobs-repeated-spec.sh) | [DIFFERENCE](#040-jobs-repeated-spec) | 0 | 0 | stdout |
| [041-jobs-substring](c37-job-battery/probes/041-jobs-substring.sh) | [DIFFERENCE](#041-jobs-substring) | 0 | 0 | stdout |
| [042-jobs-prefix-collision](c37-job-battery/probes/042-jobs-prefix-collision.sh) | MATCH | 1 | 1 | — |
| [043-jobs-missing-between](c37-job-battery/probes/043-jobs-missing-between.sh) | [DIFFERENCE](#043-jobs-missing-between) | 1 | 1 | stdout |
| [044-jobs-running](c37-job-battery/probes/044-jobs-running.sh) | [DIFFERENCE](#044-jobs-running) | 0 | 0 | stdout |
| [045-jobs-stopped](c37-job-battery/probes/045-jobs-stopped.sh) | [DIFFERENCE](#045-jobs-stopped) | 0 | 0 | stdout |
| [046-jobs-both-filters](c37-job-battery/probes/046-jobs-both-filters.sh) | [DIFFERENCE](#046-jobs-both-filters) | 0 | 0 | stdout |
| [047-jobs-stopped-running](c37-job-battery/probes/047-jobs-stopped-running.sh) | [DIFFERENCE](#047-jobs-stopped-running) | 0 | 0 | stdout |
| [048-jobs-new-twice](c37-job-battery/probes/048-jobs-new-twice.sh) | [DIFFERENCE](#048-jobs-new-twice) | 0 | 0 | stdout |
| [049-jobs-change-after-list](c37-job-battery/probes/049-jobs-change-after-list.sh) | MATCH | 0 | 0 | — |
| [050-jobs-listed-then-stopped](c37-job-battery/probes/050-jobs-listed-then-stopped.sh) | [DIFFERENCE](#050-jobs-listed-then-stopped) | 0 | 0 | stdout |
| [051-jobs-pipeline](c37-job-battery/probes/051-jobs-pipeline.sh) | [DIFFERENCE](#051-jobs-pipeline) | 0 | 0 | stdout |
| [052-jobs-compound](c37-job-battery/probes/052-jobs-compound.sh) | [DIFFERENCE](#052-jobs-compound) | 0 | 0 | stdout |
| [053-jobs-pid-last](c37-job-battery/probes/053-jobs-pid-last.sh) | MATCH | 0 | 0 | — |
| [054-jobs-pid-previous](c37-job-battery/probes/054-jobs-pid-previous.sh) | MATCH | 0 | 0 | — |
| [055-jobs-pid-filter](c37-job-battery/probes/055-jobs-pid-filter.sh) | MATCH | 0 | 0 | — |
| [056-jobs-pid-pipeline](c37-job-battery/probes/056-jobs-pid-pipeline.sh) | [DIFFERENCE](#056-jobs-pid-pipeline) | 1 | 0 | status |
| [057-jobs-long-leader](c37-job-battery/probes/057-jobs-long-leader.sh) | MATCH | 0 | 0 | — |
| [058-jobs-long-pipeline](c37-job-battery/probes/058-jobs-long-pipeline.sh) | [DIFFERENCE](#058-jobs-long-pipeline) | 0 | 0 | stdout |
| [059-jobs-long-stopped](c37-job-battery/probes/059-jobs-long-stopped.sh) | MATCH | 0 | 0 | — |
| [060-jobs-long-pid-order](c37-job-battery/probes/060-jobs-long-pid-order.sh) | MATCH | 0 | 0 | — |
| [061-jobs-pid-long-order](c37-job-battery/probes/061-jobs-pid-long-order.sh) | [DIFFERENCE](#061-jobs-pid-long-order) | 0 | 1 | status |
| [062-jobs-execute-current](c37-job-battery/probes/062-jobs-execute-current.sh) | MATCH | 0 | 0 | — |
| [063-jobs-execute-previous](c37-job-battery/probes/063-jobs-execute-previous.sh) | MATCH | 0 | 0 | — |
| [064-jobs-execute-unknown](c37-job-battery/probes/064-jobs-execute-unknown.sh) | MATCH | 0 | 0 | — |
| [065-jobs-incompatible](c37-job-battery/probes/065-jobs-incompatible.sh) | MATCH | 1 | 1 | — |
| [066-jobs-completed](c37-job-battery/probes/066-jobs-completed.sh) | [DIFFERENCE](#066-jobs-completed) | 0 | 0 | stdout |
| [067-jobs-after-wait](c37-job-battery/probes/067-jobs-after-wait.sh) | MATCH | 0 | 0 | — |
| [068-next-none](c37-job-battery/probes/068-next-none.sh) | MATCH | 127 | 127 | — |
| [069-next-unset-on-empty](c37-job-battery/probes/069-next-unset-on-empty.sh) | MATCH | 0 | 0 | — |
| [070-next-single](c37-job-battery/probes/070-next-single.sh) | MATCH | 19 | 19 | — |
| [071-next-faster-last](c37-job-battery/probes/071-next-faster-last.sh) | MATCH | 12 | 12 | — |
| [072-next-faster-first](c37-job-battery/probes/072-next-faster-first.sh) | MATCH | 14 | 14 | — |
| [073-next-drain](c37-job-battery/probes/073-next-drain.sh) | MATCH | 127 | 127 | — |
| [074-next-pid-only](c37-job-battery/probes/074-next-pid-only.sh) | MATCH | 21 | 21 | — |
| [075-next-pid-reverse](c37-job-battery/probes/075-next-pid-reverse.sh) | MATCH | 14 | 14 | — |
| [076-next-pid-pair](c37-job-battery/probes/076-next-pid-pair.sh) | MATCH | 12 | 12 | — |
| [077-next-pid-subset](c37-job-battery/probes/077-next-pid-subset.sh) | MATCH | 18 | 18 | — |
| [078-next-duplicate](c37-job-battery/probes/078-next-duplicate.sh) | MATCH | 12 | 12 | — |
| [079-next-restrict-then-any](c37-job-battery/probes/079-next-restrict-then-any.sh) | MATCH | 14 | 14 | — |
| [080-next-which-pid](c37-job-battery/probes/080-next-which-pid.sh) | MATCH | 0 | 0 | — |
| [081-next-reuse-variable](c37-job-battery/probes/081-next-reuse-variable.sh) | MATCH | 0 | 0 | — |
| [082-next-cleared-after-drain](c37-job-battery/probes/082-next-cleared-after-drain.sh) | MATCH | 0 | 0 | — |
| [083-next-consumed-pid](c37-job-battery/probes/083-next-consumed-pid.sh) | [DIFFERENCE](#083-next-consumed-pid) | 15 | 127 | status |
| [084-next-plain-before-next](c37-job-battery/probes/084-next-plain-before-next.sh) | MATCH | 127 | 127 | — |
| [085-next-done-before-next](c37-job-battery/probes/085-next-done-before-next.sh) | MATCH | 6 | 6 | — |
| [086-next-invalid-only](c37-job-battery/probes/086-next-invalid-only.sh) | [DIFFERENCE](#086-next-invalid-only) | 127 | 127 | stderr |
| [087-next-invalid-mixed](c37-job-battery/probes/087-next-invalid-mixed.sh) | [DIFFERENCE](#087-next-invalid-mixed) | 23 | 23 | stderr |
| [088-next-missing-job](c37-job-battery/probes/088-next-missing-job.sh) | MATCH | 127 | 127 | — |
| [089-next-bad-variable](c37-job-battery/probes/089-next-bad-variable.sh) | MATCH | 1 | 1 | — |
| [090-next-signal](c37-job-battery/probes/090-next-signal.sh) | MATCH | 143 | 143 | — |
| [091-next-pipeline](c37-job-battery/probes/091-next-pipeline.sh) | MATCH | 0 | 0 | — |
| [092-next-current](c37-job-battery/probes/092-next-current.sh) | MATCH | 26 | 26 | — |
| [093-next-previous](c37-job-battery/probes/093-next-previous.sh) | MATCH | 21 | 21 | — |
| [094-next-spec-and-pid](c37-job-battery/probes/094-next-spec-and-pid.sh) | MATCH | 0 | 0 | — |
| [095-next-force-running](c37-job-battery/probes/095-next-force-running.sh) | MATCH | 12 | 12 | — |
| [096-next-skip-stopped](c37-job-battery/probes/096-next-skip-stopped.sh) | MATCH | 0 | 0 | — |
| [097-list-forward](c37-job-battery/probes/097-list-forward.sh) | MATCH | 12 | 12 | — |
| [098-list-reverse](c37-job-battery/probes/098-list-reverse.sh) | MATCH | 21 | 21 | — |
| [099-list-three](c37-job-battery/probes/099-list-three.sh) | MATCH | 32 | 32 | — |
| [100-list-duplicate](c37-job-battery/probes/100-list-duplicate.sh) | MATCH | 26 | 26 | — |
| [101-list-repeat-single](c37-job-battery/probes/101-list-repeat-single.sh) | MATCH | 9 | 9 | — |
| [102-list-twice](c37-job-battery/probes/102-list-twice.sh) | MATCH | 12 | 12 | — |
| [103-list-options-end](c37-job-battery/probes/103-list-options-end.sh) | MATCH | 14 | 14 | — |
| [104-list-bad-first](c37-job-battery/probes/104-list-bad-first.sh) | MATCH | 9 | 9 | — |
| [105-list-bad-last](c37-job-battery/probes/105-list-bad-last.sh) | MATCH | 127 | 127 | — |
| [106-list-non-number](c37-job-battery/probes/106-list-non-number.sh) | MATCH | 26 | 26 | — |
| [107-list-empty-operand](c37-job-battery/probes/107-list-empty-operand.sh) | MATCH | 1 | 1 | — |
| [108-list-mixed-spec](c37-job-battery/probes/108-list-mixed-spec.sh) | MATCH | 12 | 12 | — |
| [109-list-signal-first](c37-job-battery/probes/109-list-signal-first.sh) | MATCH | 29 | 29 | — |
| [110-list-signal-last](c37-job-battery/probes/110-list-signal-last.sh) | MATCH | 143 | 143 | — |
| [111-list-select-then-list](c37-job-battery/probes/111-list-select-then-list.sh) | MATCH | 12 | 12 | — |
| [112-list-all-then-list](c37-job-battery/probes/112-list-all-then-list.sh) | MATCH | 127 | 127 | — |
| [113-list-pid-result](c37-job-battery/probes/113-list-pid-result.sh) | MATCH | 0 | 0 | — |
| [114-list-pipeline](c37-job-battery/probes/114-list-pipeline.sh) | MATCH | 18 | 18 | — |
| [115-list-forced](c37-job-battery/probes/115-list-forced.sh) | MATCH | 14 | 14 | — |
| [116-list-disowned](c37-job-battery/probes/116-list-disowned.sh) | MATCH | 0 | 0 | — |
| [117-list-nohup](c37-job-battery/probes/117-list-nohup.sh) | MATCH | 12 | 12 | — |
| [118-list-stopped-last](c37-job-battery/probes/118-list-stopped-last.sh) | MATCH | 148 | 148 | — |
| [119-notice-foreground-eof](c37-job-battery/probes/119-notice-foreground-eof.sh) | [DIFFERENCE](#119-notice-foreground-eof) | 148 | 148 | stderr |
| [120-notice-foreground-exit](c37-job-battery/probes/120-notice-foreground-exit.sh) | [DIFFERENCE](#120-notice-foreground-exit) | 1 | 1 | stderr |
| [121-notice-foreground-resume](c37-job-battery/probes/121-notice-foreground-resume.sh) | [DIFFERENCE](#121-notice-foreground-resume) | 14 | 14 | stderr |
| [122-notice-foreground-bg](c37-job-battery/probes/122-notice-foreground-bg.sh) | [DIFFERENCE](#122-notice-foreground-bg) | 0 | 0 | stderr |
| [123-notice-sigstop](c37-job-battery/probes/123-notice-sigstop.sh) | [DIFFERENCE](#123-notice-sigstop) | 0 | 0 | stderr |
| [124-notice-tty-input](c37-job-battery/probes/124-notice-tty-input.sh) | [DIFFERENCE](#124-notice-tty-input) | 0 | 0 | stderr |
| [125-notice-tty-output](c37-job-battery/probes/125-notice-tty-output.sh) | [DIFFERENCE](#125-notice-tty-output) | 0 | 0 | stderr |
| [126-notice-foreground-immediate](c37-job-battery/probes/126-notice-foreground-immediate.sh) | [DIFFERENCE](#126-notice-foreground-immediate) | 0 | 0 | stderr |
| [127-notice-background-eof](c37-job-battery/probes/127-notice-background-eof.sh) | [DIFFERENCE](#127-notice-background-eof) | 0 | 0 | stderr |
| [128-notice-background-warning](c37-job-battery/probes/128-notice-background-warning.sh) | [DIFFERENCE](#128-notice-background-warning) | 1 | 1 | stderr |
| [129-notice-background-resume](c37-job-battery/probes/129-notice-background-resume.sh) | [DIFFERENCE](#129-notice-background-resume) | 0 | 0 | stderr |
| [130-notice-background-changed](c37-job-battery/probes/130-notice-background-changed.sh) | [DIFFERENCE](#130-notice-background-changed) | 0 | 0 | stdout + stderr |
| [131-notice-background-immediate](c37-job-battery/probes/131-notice-background-immediate.sh) | [DIFFERENCE](#131-notice-background-immediate) | 0 | 0 | stderr |
| [132-notice-background-continued](c37-job-battery/probes/132-notice-background-continued.sh) | [DIFFERENCE](#132-notice-background-continued) | 0 | 0 | stderr |
| [133-notice-jobs-suppression](c37-job-battery/probes/133-notice-jobs-suppression.sh) | [DIFFERENCE](#133-notice-jobs-suppression) | 0 | 0 | stdout + stderr |
| [134-hup-script-plain](c37-job-battery/probes/134-hup-script-plain.sh) | MATCH | 3 | 3 | — |
| [135-hup-script-monitored](c37-job-battery/probes/135-hup-script-monitored.sh) | MATCH | 5 | 5 | — |
| [136-hup-script-signal](c37-job-battery/probes/136-hup-script-signal.sh) | MATCH | -1 | -1 | — |
| [137-hup-script-job-signal](c37-job-battery/probes/137-hup-script-job-signal.sh) | MATCH | 0 | 0 | — |
| [138-hup-interactive-ordinary](c37-job-battery/probes/138-hup-interactive-ordinary.sh) | MATCH | 4 | 4 | — |
| [139-hup-interactive-option](c37-job-battery/probes/139-hup-interactive-option.sh) | MATCH | 6 | 6 | — |
| [140-hup-interactive-hangup](c37-job-battery/probes/140-hup-interactive-hangup.sh) | MATCH | -1 | -1 | — |
| [141-hup-interactive-ignore](c37-job-battery/probes/141-hup-interactive-ignore.sh) | MATCH | 8 | 8 | — |
| [142-hup-interactive-mark](c37-job-battery/probes/142-hup-interactive-mark.sh) | MATCH | -1 | -1 | — |
| [143-hup-interactive-remove](c37-job-battery/probes/143-hup-interactive-remove.sh) | MATCH | -1 | -1 | — |
| [144-hup-interactive-remove-all](c37-job-battery/probes/144-hup-interactive-remove-all.sh) | MATCH | -1 | -1 | — |
| [145-hup-interactive-remove-running](c37-job-battery/probes/145-hup-interactive-remove-running.sh) | MATCH | -1 | -1 | — |
| [146-hup-login-default](c37-job-battery/probes/146-hup-login-default.sh) | MATCH | 7 | 7 | — |
| [147-hup-login-option](c37-job-battery/probes/147-hup-login-option.sh) | MATCH | 0 | 0 | — |
| [148-hup-login-logout](c37-job-battery/probes/148-hup-login-logout.sh) | [DIFFERENCE](#148-hup-login-logout) | 0 | 12 | status |
| [149-hup-login-eof](c37-job-battery/probes/149-hup-login-eof.sh) | MATCH | 0 | 0 | — |
| [150-hup-login-clear-option](c37-job-battery/probes/150-hup-login-clear-option.sh) | MATCH | 0 | 0 | — |
| [151-hup-login-mark](c37-job-battery/probes/151-hup-login-mark.sh) | MATCH | 0 | 0 | — |
| [152-hup-login-mark-by-pid](c37-job-battery/probes/152-hup-login-mark-by-pid.sh) | MATCH | 0 | 0 | — |
| [153-hup-login-mark-previous](c37-job-battery/probes/153-hup-login-mark-previous.sh) | [DIFFERENCE](#153-hup-login-mark-previous) | 0 | 0 | stdout |
| [154-hup-login-other-marked](c37-job-battery/probes/154-hup-login-other-marked.sh) | MATCH | 0 | 0 | — |
| [155-hup-login-mark-all](c37-job-battery/probes/155-hup-login-mark-all.sh) | MATCH | 0 | 0 | — |
| [156-hup-login-mark-running](c37-job-battery/probes/156-hup-login-mark-running.sh) | MATCH | 0 | 0 | — |
| [157-hup-login-remove-running](c37-job-battery/probes/157-hup-login-remove-running.sh) | MATCH | 0 | 0 | — |
| [158-hup-login-remove-all](c37-job-battery/probes/158-hup-login-remove-all.sh) | MATCH | 0 | 0 | — |
| [159-disown-empty](c37-job-battery/probes/159-disown-empty.sh) | MATCH | 1 | 1 | — |
| [160-disown-empty-mark](c37-job-battery/probes/160-disown-empty-mark.sh) | MATCH | 1 | 1 | — |
| [161-disown-empty-all](c37-job-battery/probes/161-disown-empty-all.sh) | MATCH | 0 | 0 | — |
| [162-disown-empty-running](c37-job-battery/probes/162-disown-empty-running.sh) | MATCH | 0 | 0 | — |
| [163-disown-remove-current](c37-job-battery/probes/163-disown-remove-current.sh) | MATCH | 0 | 0 | — |
| [164-disown-remove-previous](c37-job-battery/probes/164-disown-remove-previous.sh) | MATCH | 0 | 0 | — |
| [165-disown-remove-by-pid](c37-job-battery/probes/165-disown-remove-by-pid.sh) | MATCH | 0 | 0 | — |
| [166-disown-remove-multiple](c37-job-battery/probes/166-disown-remove-multiple.sh) | MATCH | 0 | 0 | — |
| [167-disown-remove-all](c37-job-battery/probes/167-disown-remove-all.sh) | MATCH | 0 | 0 | — |
| [168-disown-remove-running](c37-job-battery/probes/168-disown-remove-running.sh) | MATCH | 0 | 0 | — |
| [169-disown-remove-running-all](c37-job-battery/probes/169-disown-remove-running-all.sh) | MATCH | 0 | 0 | — |
| [170-disown-running-only-stopped](c37-job-battery/probes/170-disown-running-only-stopped.sh) | MATCH | 0 | 0 | — |
| [171-disown-running-with-explicit](c37-job-battery/probes/171-disown-running-with-explicit.sh) | [DIFFERENCE](#171-disown-running-with-explicit) | 0 | 0 | stderr |
| [172-disown-all-with-explicit](c37-job-battery/probes/172-disown-all-with-explicit.sh) | MATCH | 0 | 0 | — |
| [173-disown-mark-current](c37-job-battery/probes/173-disown-mark-current.sh) | MATCH | 0 | 0 | — |
| [174-disown-mark-previous](c37-job-battery/probes/174-disown-mark-previous.sh) | MATCH | 0 | 0 | — |
| [175-disown-mark-all](c37-job-battery/probes/175-disown-mark-all.sh) | MATCH | 0 | 0 | — |
| [176-disown-mark-running](c37-job-battery/probes/176-disown-mark-running.sh) | MATCH | 0 | 0 | — |
| [177-disown-mark-twice](c37-job-battery/probes/177-disown-mark-twice.sh) | MATCH | 38 | 38 | — |
| [178-disown-mark-remove](c37-job-battery/probes/178-disown-mark-remove.sh) | MATCH | 0 | 0 | — |
| [179-disown-unknown-between](c37-job-battery/probes/179-disown-unknown-between.sh) | MATCH | 0 | 0 | — |
| [180-disown-removed-fg](c37-job-battery/probes/180-disown-removed-fg.sh) | MATCH | 1 | 1 | — |
| [181-disown-marked-fg](c37-job-battery/probes/181-disown-marked-fg.sh) | MATCH | 21 | 21 | — |
| [182-disown-removed-bg](c37-job-battery/probes/182-disown-removed-bg.sh) | [DIFFERENCE](#182-disown-removed-bg) | 1 | 1 | stderr |
| [183-disown-marked-bg](c37-job-battery/probes/183-disown-marked-bg.sh) | MATCH | 0 | 0 | — |
| [184-state-pid-stop](c37-job-battery/probes/184-state-pid-stop.sh) | MATCH | 0 | 0 | — |
| [185-state-spec-stop](c37-job-battery/probes/185-state-spec-stop.sh) | MATCH | 0 | 0 | — |
| [186-state-stop-display](c37-job-battery/probes/186-state-stop-display.sh) | [DIFFERENCE](#186-state-stop-display) | 0 | 0 | stdout |
| [187-state-continue-display](c37-job-battery/probes/187-state-continue-display.sh) | [DIFFERENCE](#187-state-continue-display) | 0 | 0 | stdout |
| [188-state-continue-counts](c37-job-battery/probes/188-state-continue-counts.sh) | MATCH | 0 | 0 | — |
| [189-state-spec-continue](c37-job-battery/probes/189-state-spec-continue.sh) | MATCH | 0 | 0 | — |
| [190-state-double-stop](c37-job-battery/probes/190-state-double-stop.sh) | MATCH | 148 | 148 | — |
| [191-state-double-continue](c37-job-battery/probes/191-state-double-continue.sh) | MATCH | 0 | 0 | — |
| [192-state-restop](c37-job-battery/probes/192-state-restop.sh) | MATCH | 148 | 148 | — |
| [193-state-wait-stop](c37-job-battery/probes/193-state-wait-stop.sh) | MATCH | 148 | 148 | — |
| [194-state-wait-resume](c37-job-battery/probes/194-state-wait-resume.sh) | MATCH | 53 | 53 | — |
| [195-state-consume-changes](c37-job-battery/probes/195-state-consume-changes.sh) | [DIFFERENCE](#195-state-consume-changes) | 0 | 0 | stdout |
| [196-state-stop-promotes](c37-job-battery/probes/196-state-stop-promotes.sh) | MATCH | 0 | 0 | — |
| [197-state-resume-markers](c37-job-battery/probes/197-state-resume-markers.sh) | MATCH | 1 | 1 | — |
| [198-state-stop-order](c37-job-battery/probes/198-state-stop-order.sh) | MATCH | 0 | 0 | — |
| [199-state-resume-previous](c37-job-battery/probes/199-state-resume-previous.sh) | MATCH | 0 | 0 | — |
| [200-state-external-stop](c37-job-battery/probes/200-state-external-stop.sh) | [DIFFERENCE](#200-state-external-stop) | 0 | 0 | stdout |
| [201-state-external-resume](c37-job-battery/probes/201-state-external-resume.sh) | [DIFFERENCE](#201-state-external-resume) | 0 | 0 | stdout |
| [202-state-self-stop](c37-job-battery/probes/202-state-self-stop.sh) | [DIFFERENCE](#202-state-self-stop) | 0 | 0 | stdout |
| [203-state-external-round-trip](c37-job-battery/probes/203-state-external-round-trip.sh) | MATCH | 0 | 0 | — |

## Difference dossiers

Each dossier gives the observed discrepancy, the reduced file, and both pairs of captures. `R` denotes rubash and `B` denotes **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**. The stream values are Python bytes literals. `b''` is empty, `\n` is LF and `\r` is CR. Spaces inside a literal are data. The separate streams do not establish their relative write times.

I minimized by removing jobs, commands, operands and options while retaining the distinguishing behavior. The same discrepancy can reduce to the same script. The 49 reduced files have 30 distinct contents. Where a stopped state is the prerequisite, some reductions use unignorable SIGSTOP and a PID wait to avoid a startup race with SIGTSTP. The original files retain the requested signals. Synchronization and PID-independent observations are kept where needed. These are the shortest scripts I found that preserve each effect. I did not exhaustively search all shorter shell programs.

### 016-fg-tty-handoff

**DIFFERENCE** · file · [Original](c37-job-battery/probes/016-fg-tty-handoff.sh) · [Minimized repro](c37-job-battery/min/016-fg-tty-handoff.sh)

Both terminal checks printed `background`. R put that line before the command printed by `fg` and B put it after. This is a stdout ordering difference.

```bash
set -m
tick tty &
fg
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'background\ntick tty\n'
             stderr=b''
B status=0  stdout=b'tick tty\nbackground\n'
             stderr=b''
Minimized
R status=0  stdout=b'background\ntick tty\n'
             stderr=b''
B status=0  stdout=b'tick tty\nbackground\n'
             stderr=b''
```

### 017-fg-consume-then-wait

**DIFFERENCE** · file · [Original](c37-job-battery/probes/017-fg-consume-then-wait.sh) · [Minimized repro](c37-job-battery/min/017-fg-consume-then-wait.sh)

Both `fg` calls returned 26. The subsequent PID wait returned 26 in R and 127 in B. The reduction exposes the previously redirected diagnostic and uses a child that exits successfully.

```bash
set -m
sleep .1 &
fg
wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=26  stdout=b'tick 85 26\nfg=26\n'
             stderr=b''
B status=127  stdout=b'tick 85 26\nfg=26\n'
             stderr=b''
Minimized
R status=0  stdout=b'sleep .1\n'
             stderr=b''
B status=127  stdout=b'sleep .1\n'
             stderr=b'p: line 4: wait: pid 11112 is not a child of this shell\n'
```

### 034-bg-saved-last-pid

**DIFFERENCE** · file · [Original](c37-job-battery/probes/034-bg-saved-last-pid.sh) · [Minimized repro](c37-job-battery/min/034-bg-saved-last-pid.sh)

The original test compared `$!` before and after resuming job 1. The value stayed equal in R and changed in B. The reduction checks equality with job 2 directly.

```bash
set -m
sleep 1 &
sleep 1 &
kill -STOP %1
sleep .05
bg
jobs -x test $! = %2
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+ sleep 2 &\n'
             stderr=b''
B status=1  stdout=b'[1]+ sleep 2 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+ sleep 1 &\n'
             stderr=b''
B status=1  stdout=b'[1]+ sleep 1 &\n'
             stderr=b''
```

### 037-jobs-plain

**DIFFERENCE** · file · [Original](c37-job-battery/probes/037-jobs-plain.sh) · [Minimized repro](c37-job-battery/min/037-jobs-plain.sh)

The single running listing has 20 spaces after `Running` in R and 17 in B.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 038-jobs-markers

**DIFFERENCE** · file · [Original](c37-job-battery/probes/038-jobs-markers.sh) · [Minimized repro](c37-job-battery/min/038-jobs-markers.sh)

The three job markers agree. Only the padding after `Running` differs on each row.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]   Running                    sleep 1 &\n[2]-  Running                    sleep 2 &\n[3]+  Running                    sleep 3 &\n'
             stderr=b''
B status=0  stdout=b'[1]   Running                 sleep 1 &\n[2]-  Running                 sleep 2 &\n[3]+  Running                 sleep 3 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 039-jobs-reverse-operands

**DIFFERENCE** · file · [Original](c37-job-battery/probes/039-jobs-reverse-operands.sh) · [Minimized repro](c37-job-battery/min/039-jobs-reverse-operands.sh)

Both listings follow the requested current-then-previous order. Only the state padding differs.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[2]+  Running                    sleep 3 &\n[1]-  Running                    sleep 2 &\n'
             stderr=b''
B status=0  stdout=b'[2]+  Running                 sleep 3 &\n[1]-  Running                 sleep 2 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 040-jobs-repeated-spec

**DIFFERENCE** · file · [Original](c37-job-battery/probes/040-jobs-repeated-spec.sh) · [Minimized repro](c37-job-battery/min/040-jobs-repeated-spec.sh)

Both aliases list job 2 twice. The gap before each command differs.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[2]+  Running                    sleep 3 &\n[2]+  Running                    sleep 3 &\n'
             stderr=b''
B status=0  stdout=b'[2]+  Running                 sleep 3 &\n[2]+  Running                 sleep 3 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 041-jobs-substring

**DIFFERENCE** · file · [Original](c37-job-battery/probes/041-jobs-substring.sh) · [Minimized repro](c37-job-battery/min/041-jobs-substring.sh)

The substring selects job 1 on both sides. The state padding differs.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]-  Running                    sleep 2 &\n'
             stderr=b''
B status=0  stdout=b'[1]-  Running                 sleep 2 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 043-jobs-missing-between

**DIFFERENCE** · file · [Original](c37-job-battery/probes/043-jobs-missing-between.sh) · [Minimized repro](c37-job-battery/min/043-jobs-missing-between.sh)

Both shells list the two valid jobs, diagnose the missing middle operand and return 1. The two rows differ in padding.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=1  stdout=b'[1]-  Running                    sleep 2 &\n[2]+  Running                    sleep 3 &\n'
             stderr=b'p: line 4: jobs: %9: no such job\n'
B status=1  stdout=b'[1]-  Running                 sleep 2 &\n[2]+  Running                 sleep 3 &\n'
             stderr=b'p: line 4: jobs: %9: no such job\n'
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 044-jobs-running

**DIFFERENCE** · file · [Original](c37-job-battery/probes/044-jobs-running.sh) · [Minimized repro](c37-job-battery/min/044-jobs-running.sh)

The running filter selects job 2 in both shells. R adds three spaces before its command.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[2]-  Running                    sleep 3 &\n'
             stderr=b''
B status=0  stdout=b'[2]-  Running                 sleep 3 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 045-jobs-stopped

**DIFFERENCE** · file · [Original](c37-job-battery/probes/045-jobs-stopped.sh) · [Minimized repro](c37-job-battery/min/045-jobs-stopped.sh)

The stopped filter selects job 1 in both shells. R pads the state with three extra spaces.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Stopped                    sleep 2\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 2\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b''
```

### 046-jobs-both-filters

**DIFFERENCE** · file · [Original](c37-job-battery/probes/046-jobs-both-filters.sh) · [Minimized repro](c37-job-battery/min/046-jobs-both-filters.sh)

With both states present, `jobs -rs` emits nothing in R and the stopped job in B. Only a stopped job is needed to expose the difference.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
jobs -rs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 2\n'
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b''
```

### 047-jobs-stopped-running

**DIFFERENCE** · file · [Original](c37-job-battery/probes/047-jobs-stopped-running.sh) · [Minimized repro](c37-job-battery/min/047-jobs-stopped-running.sh)

In the reverse order, `jobs -sr` emits nothing in R and the running job in B.

```bash
sleep 1 &
jobs -sr
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[2]-  Running                 sleep 3 &\n'
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 048-jobs-new-twice

**DIFFERENCE** · file · [Original](c37-job-battery/probes/048-jobs-new-twice.sh) · [Minimized repro](c37-job-battery/min/048-jobs-new-twice.sh)

Only the first `jobs -n` emits a row. That row differs in padding.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Running                    sleep 1 &\nsecond\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\nsecond\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 050-jobs-listed-then-stopped

**DIFFERENCE** · file · [Original](c37-job-battery/probes/050-jobs-listed-then-stopped.sh) · [Minimized repro](c37-job-battery/min/050-jobs-listed-then-stopped.sh)

After the first listing and a stop, `jobs -ns` shows the same command with different padding.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Stopped                    sleep 2\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 2\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b''
```

### 051-jobs-pipeline

**DIFFERENCE** · file · [Original](c37-job-battery/probes/051-jobs-pipeline.sh) · [Minimized repro](c37-job-battery/min/051-jobs-pipeline.sh)

Both single-line summaries include the full pipeline. Only the gap before it differs.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Running                    sleep 2 | cat &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 2 | cat &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 052-jobs-compound

**DIFFERENCE** · file · [Original](c37-job-battery/probes/052-jobs-compound.sh) · [Minimized repro](c37-job-battery/min/052-jobs-compound.sh)

Both listings preserve the compound command. The state padding differs.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Running                    ( sleep 2; exit 8 ) &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 ( sleep 2; exit 8 ) &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 056-jobs-pid-pipeline

**DIFFERENCE** · file · [Original](c37-job-battery/probes/056-jobs-pid-pipeline.sh) · [Minimized repro](c37-job-battery/min/056-jobs-pid-pipeline.sh)

The test requires a nonempty `jobs -p` value distinct from the pipeline’s `$!`. R returns false and B true. The reduction retains only the inequality test.

```bash
sleep 1 | cat &
test "$(jobs -p)" != "$!"
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=1  stdout=b''
             stderr=b''
B status=0  stdout=b''
             stderr=b''
Minimized
R status=1  stdout=b''
             stderr=b''
B status=0  stdout=b''
             stderr=b''
```

### 058-jobs-long-pipeline

**DIFFERENCE** · file · [Original](c37-job-battery/probes/058-jobs-long-pipeline.sh) · [Minimized repro](c37-job-battery/min/058-jobs-long-pipeline.sh)

The original prints the field count and last field of each long-format line. R yields one line and B two. The reduction counts lines directly.

```bash
sleep 1 | cat &
jobs -l | wc -l
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'8 &\n'
             stderr=b''
B status=0  stdout=b'5 2\n4 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'1\n'
             stderr=b''
B status=0  stdout=b'2\n'
             stderr=b''
```

### 061-jobs-pid-long-order

**DIFFERENCE** · file · [Original](c37-job-battery/probes/061-jobs-pid-long-order.sh) · [Minimized repro](c37-job-battery/min/061-jobs-pid-long-order.sh)

With `-pl`, the listing equals the bare PID in R only. Probe 060 checks the opposite option order.

```bash
sleep 1 &
test "$(jobs -pl)" = "$!"
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b''
B status=1  stdout=b''
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=1  stdout=b''
             stderr=b''
```

### 066-jobs-completed

**DIFFERENCE** · file · [Original](c37-job-battery/probes/066-jobs-completed.sh) · [Minimized repro](c37-job-battery/min/066-jobs-completed.sh)

Both report the same completed job and exit code. The gap between the state and command differs.

```bash
false &
sleep .05
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Exit 17                    tick 30 17\n'
             stderr=b''
B status=0  stdout=b'[1]+  Exit 17                 tick 30 17\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Exit 1                     false\n'
             stderr=b''
B status=0  stdout=b'[1]+  Exit 1                  false\n'
             stderr=b''
```

### 083-next-consumed-pid

**DIFFERENCE** · file · [Original](c37-job-battery/probes/083-next-consumed-pid.sh) · [Minimized repro](c37-job-battery/min/083-next-consumed-pid.sh)

A second `wait -n` for the collected PID returns the child status again in R and 127 in B. Removing the redirection exposes B’s diagnostic.

```bash
sleep .1 &
wait -n
wait -n $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=15  stdout=b''
             stderr=b''
B status=127  stdout=b''
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=127  stdout=b''
             stderr=b'p: line 3: wait: 11227: no such job\n'
```

### 086-next-invalid-only

**DIFFERENCE** · file · [Original](c37-job-battery/probes/086-next-invalid-only.sh) · [Minimized repro](c37-job-battery/min/086-next-invalid-only.sh)

The numeric non-child operand yields status 127 on both sides. The diagnostic wording differs.

```bash
wait -n 1
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=127  stdout=b''
             stderr=b"p: line 1: wait: `9999999': not a pid or valid job spec\n"
B status=127  stdout=b''
             stderr=b'p: line 1: wait: 9999999: no such job\n'
Minimized
R status=127  stdout=b''
             stderr=b"p: line 1: wait: `1': not a pid or valid job spec\n"
B status=127  stdout=b''
             stderr=b'p: line 1: wait: 1: no such job\n'
```

### 087-next-invalid-mixed

**DIFFERENCE** · file · [Original](c37-job-battery/probes/087-next-invalid-mixed.sh) · [Minimized repro](c37-job-battery/min/087-next-invalid-mixed.sh)

Both shells collect the valid child and return 23. The message about the other operand differs even without the valid child.

```bash
wait -n 1
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=23  stdout=b''
             stderr=b"p: line 2: wait: `9999999': not a pid or valid job spec\n"
B status=23  stdout=b''
             stderr=b'p: line 2: wait: 9999999: no such job\n'
Minimized
R status=127  stdout=b''
             stderr=b"p: line 1: wait: `1': not a pid or valid job spec\n"
B status=127  stdout=b''
             stderr=b'p: line 1: wait: 1: no such job\n'
```

### 119-notice-foreground-eof

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/119-notice-foreground-eof.sh) · [Minimized repro](c37-job-battery/min/119-notice-foreground-eof.sh)

Both reach EOF with a stopped foreground job. Their warning and status agree. The stop notice differs in padding.

```bash
tick stop
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                    tick stop\nexit\nThere are stopped jobs.\nexit\n'
B status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                 tick stop\nexit\nThere are stopped jobs.\nexit\n'
Minimized
R status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                    tick stop\nexit\nThere are stopped jobs.\nexit\n'
B status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                 tick stop\nexit\nThere are stopped jobs.\nexit\n'
```

### 120-notice-foreground-exit

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/120-notice-foreground-exit.sh) · [Minimized repro](c37-job-battery/min/120-notice-foreground-exit.sh)

The two exit attempts and the warning agree. The foreground stop notice differs only in padding.

```bash
tick stop
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=1  stdout=b''
             stderr=b'tick stop 23\n\n[1]+  Stopped                    tick stop 23\nexit\nexit\nThere are stopped jobs.\nexit\nexit\n'
B status=1  stdout=b''
             stderr=b'tick stop 23\n\n[1]+  Stopped                 tick stop 23\nexit\nexit\nThere are stopped jobs.\nexit\nexit\n'
Minimized
R status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                    tick stop\nexit\nThere are stopped jobs.\nexit\n'
B status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                 tick stop\nexit\nThere are stopped jobs.\nexit\n'
```

### 121-notice-foreground-resume

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/121-notice-foreground-resume.sh) · [Minimized repro](c37-job-battery/min/121-notice-foreground-resume.sh)

Both resume the foreground job and return 14. The stop notice differs in padding before the resume.

```bash
tick stop
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=14  stdout=b'stop=148\ntick stop 14\n'
             stderr=b'tick stop 14\n\n[1]+  Stopped                    tick stop 14\necho stop=$?\nfg %+\nexit\n'
B status=14  stdout=b'stop=148\ntick stop 14\n'
             stderr=b'tick stop 14\n\n[1]+  Stopped                 tick stop 14\necho stop=$?\nfg %+\nexit\n'
Minimized
R status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                    tick stop\nexit\nThere are stopped jobs.\nexit\n'
B status=148  stdout=b''
             stderr=b'tick stop\n\n[1]+  Stopped                 tick stop\nexit\nThere are stopped jobs.\nexit\n'
```

### 122-notice-foreground-bg

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/122-notice-foreground-bg.sh) · [Minimized repro](c37-job-battery/min/122-notice-foreground-bg.sh)

The initial stop notices differ in padding. After `bg` and `wait`, B also prints an exit notification absent in R. The reduction keeps that completion visible.

```bash
tick stop 1
bg
wait
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+ tick stop 17 &\n'
             stderr=b'tick stop 17\n\n[1]+  Stopped                    tick stop 17\nbg %%\nwait\nexit\n'
B status=0  stdout=b'[1]+ tick stop 17 &\n'
             stderr=b'tick stop 17\n\n[1]+  Stopped                 tick stop 17\nbg %%\nwait\n[1]+  Exit 17                 tick stop 17\nexit\n'
Minimized
R status=0  stdout=b'[1]+ tick stop 1 &\n'
             stderr=b'tick stop 1\n\n[1]+  Stopped                    tick stop 1\nbg\nwait\nexit\n'
B status=0  stdout=b'[1]+ tick stop 1 &\n'
             stderr=b'tick stop 1\n\n[1]+  Stopped                 tick stop 1\nbg\nwait\n[1]+  Exit 1                  tick stop 1\nexit\n'
```

### 123-notice-sigstop

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/123-notice-sigstop.sh) · [Minimized repro](c37-job-battery/min/123-notice-sigstop.sh)

The SIGSTOP foreground notice differs only in padding. The reduction ends at EOF with the job still stopped.

```bash
tick freeze
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'tick freeze\n'
             stderr=b'tick freeze\n\n[1]+  Stopped                    tick freeze\nfg\nexit\n'
B status=0  stdout=b'tick freeze\n'
             stderr=b'tick freeze\n\n[1]+  Stopped                 tick freeze\nfg\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'tick freeze\n\n[1]+  Stopped                    tick freeze\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'tick freeze\n\n[1]+  Stopped                 tick freeze\nexit\nThere are stopped jobs.\nexit\n'
```

### 124-notice-tty-input

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/124-notice-tty-input.sh) · [Minimized repro](c37-job-battery/min/124-notice-tty-input.sh)

The SIGTTIN foreground notice differs only in padding. The reduction stops before `fg`.

```bash
tick input
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'tick input\n'
             stderr=b'tick input\n\n[1]+  Stopped                    tick input\nfg\nexit\n'
B status=0  stdout=b'tick input\n'
             stderr=b'tick input\n\n[1]+  Stopped                 tick input\nfg\nexit\n'
Minimized
R status=149  stdout=b''
             stderr=b'tick input\n\n[1]+  Stopped                    tick input\nexit\nThere are stopped jobs.\nexit\n'
B status=149  stdout=b''
             stderr=b'tick input\n\n[1]+  Stopped                 tick input\nexit\nThere are stopped jobs.\nexit\n'
```

### 125-notice-tty-output

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/125-notice-tty-output.sh) · [Minimized repro](c37-job-battery/min/125-notice-tty-output.sh)

The SIGTTOU foreground notice differs only in padding. The reduction stops before `fg`.

```bash
tick output
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'tick output\n'
             stderr=b'tick output\n\n[1]+  Stopped                    tick output\nfg\nexit\n'
B status=0  stdout=b'tick output\n'
             stderr=b'tick output\n\n[1]+  Stopped                 tick output\nfg\nexit\n'
Minimized
R status=150  stdout=b''
             stderr=b'tick output\n\n[1]+  Stopped                    tick output\nexit\nThere are stopped jobs.\nexit\n'
B status=150  stdout=b''
             stderr=b'tick output\n\n[1]+  Stopped                 tick output\nexit\nThere are stopped jobs.\nexit\n'
```

### 126-notice-foreground-immediate

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/126-notice-foreground-immediate.sh) · [Minimized repro](c37-job-battery/min/126-notice-foreground-immediate.sh)

With immediate notifications, B ends the stop notice with CRLF and R with LF. The state padding also differs.

```bash
set -b
tick stop
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'tick stop\n'
             stderr=b'set -b\ntick stop\n\n[1]+  Stopped                    tick stop\nfg\nexit\n'
B status=0  stdout=b'tick stop\n'
             stderr=b'set -b\ntick stop\n\n[1]+  Stopped                 tick stop\r\nfg\nexit\n'
Minimized
R status=148  stdout=b''
             stderr=b'set -b\ntick stop\n\n[1]+  Stopped                    tick stop\nexit\nThere are stopped jobs.\nexit\n'
B status=148  stdout=b''
             stderr=b'set -b\ntick stop\n\n[1]+  Stopped                 tick stop\r\nexit\nThere are stopped jobs.\nexit\n'
```

### 127-notice-background-eof

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/127-notice-background-eof.sh) · [Minimized repro](c37-job-battery/min/127-notice-background-eof.sh)

B announces the background stop before EOF. R omits that line. Both warn about stopped jobs on exit.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\nexit\nThere are stopped jobs.\nexit\n'
B status=0  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\nexit\nThere are stopped jobs.\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\nexit\nThere are stopped jobs.\nexit\n'
```

### 128-notice-background-warning

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/128-notice-background-warning.sh) · [Minimized repro](c37-job-battery/min/128-notice-background-warning.sh)

The explicit exit attempts trigger the same warning. Only B prints the earlier stop notice.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=1  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\nexit\nexit\nThere are stopped jobs.\nexit\nexit\n'
B status=1  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\nexit\nexit\nThere are stopped jobs.\nexit\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\nexit\nThere are stopped jobs.\nexit\n'
```

### 129-notice-background-resume

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/129-notice-background-resume.sh) · [Minimized repro](c37-job-battery/min/129-notice-background-resume.sh)

Both print the same `bg` confirmation. Only B announces the preceding stop on stderr.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+ sleep 2 &\n'
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\nbg %+\nexit\n'
B status=0  stdout=b'[1]+ sleep 2 &\n'
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\nbg %+\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\nexit\nThere are stopped jobs.\nexit\n'
```

### 130-notice-background-changed

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/130-notice-background-changed.sh) · [Minimized repro](c37-job-battery/min/130-notice-background-changed.sh)

B announces the stop on stderr and leaves `jobs -n` empty. R emits a stopped row on stdout at `jobs -n`.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
jobs -n
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Stopped                    sleep 2\n'
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\njobs -n\nexit\n'
B status=0  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\njobs -n\nexit\n'
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\njobs -n\nexit\n'
B status=0  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\njobs -n\nexit\n'
```

### 131-notice-background-immediate

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/131-notice-background-immediate.sh) · [Minimized repro](c37-job-battery/min/131-notice-background-immediate.sh)

With `set -b`, B emits a CRLF-terminated stop notice absent from R. The first reduced pass also captured a later termination notice from B.

```bash
set -b
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+ sleep 2 &\n'
             stderr=b'set -b\n{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\nbg\nexit\n'
B status=0  stdout=b'[1]+ sleep 2 &\n'
             stderr=b'set -b\n{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\r\nbg\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'set -b\n{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'set -b\n{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\r\nexit\nThere are stopped jobs.\nexit\n'
```

### 132-notice-background-continued

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/132-notice-background-continued.sh) · [Minimized repro](c37-job-battery/min/132-notice-background-continued.sh)

Only B announces the stop before the explicit SIGCONT. The difference is already present before continuation.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\nkill -CONT %+\nsleep .05\ndisown\nexit\n'
B status=0  stdout=b''
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP %+; sleep .05\n\n[1]+  Stopped                 sleep 2\nkill -CONT %+\nsleep .05\ndisown\nexit\n'
Minimized
R status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\nexit\nThere are stopped jobs.\nexit\n'
B status=147  stdout=b''
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!\n\n[1]+  Stopped                 sleep 1\nexit\nThere are stopped jobs.\nexit\n'
```

### 133-notice-jobs-suppression

**DIFFERENCE** · interactive `-i` · [Original](c37-job-battery/probes/133-notice-jobs-suppression.sh) · [Minimized repro](c37-job-battery/min/133-notice-jobs-suppression.sh)

The explicit stopped-job listing differs in padding. B also prints a stop notice on stderr after the command line that includes `jobs -s`.

```bash
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!; jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Stopped                    sleep 2\n'
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP $!; sleep .05; jobs -s\nexit\n'
B status=0  stdout=b'[1]+  Stopped                 sleep 2\n'
             stderr=b'{ sleep 2 & } 2>/dev/null\nsleep .03\nkill -TSTP $!; sleep .05; jobs -s\n\n[1]+  Stopped                 sleep 2\nexit\n'
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!; jobs\nexit\n'
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b'{ sleep 1 & } 2>/dev/null\nkill -STOP $!; wait $!; jobs\n\n[1]+  Stopped                 sleep 1\nexit\n'
```

### 148-hup-login-logout

**DIFFERENCE** · interactive login `-il` · [Original](c37-job-battery/probes/148-hup-login-logout.sh) · [Minimized repro](c37-job-battery/min/148-hup-login-logout.sh)

Both observers saw HUP. R returned 0 for `logout 12` and B returned 12. The status difference survives without a job or the option.

```bash
logout 1
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'HUP\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\nlogout 12\n'
B status=12  stdout=b'HUP\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\nlogout 12\n'
Minimized
R status=0  stdout=b''
             stderr=b'logout 1\n'
B status=1  stdout=b''
             stderr=b'logout 1\n'
```

### 153-hup-login-mark-previous

**DIFFERENCE** · interactive login `-il` · [Original](c37-job-battery/probes/153-hup-login-mark-previous.sh) · [Minimized repro](c37-job-battery/min/153-hup-login-mark-previous.sh)

**Timing-sensitive.** With the watcher marked by `disown -h %-`, R reported `clear` and B reported `HUP` in both complete passes. The reduction uses EOF. Its first pass matched and its second differed. Of 20 separate paired trials, 14 differed and 6 matched. The runs alone cannot identify the signal sender.

```bash
shopt -s huponexit
{ tick watch & } 2>/dev/null
tick ready
{ sleep 1 & } 2>/dev/null
disown -h %-
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'clear\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\n{ sleep 2 & } 2>/dev/null\ndisown -h %-\nexit\nlogout\n'
B status=0  stdout=b'HUP\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\n{ sleep 2 & } 2>/dev/null\ndisown -h %-\nexit\nlogout\n'
Minimized
R status=0  stdout=b'clear\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\n{ sleep 1 & } 2>/dev/null\ndisown -h %-\nlogout\n'
B status=0  stdout=b'HUP\n'
             stderr=b'shopt -s huponexit\n{ tick watch & } 2>/dev/null\ntick ready\n{ sleep 1 & } 2>/dev/null\ndisown -h %-\nlogout\n'
```

### 171-disown-running-with-explicit

**DIFFERENCE** · file · [Original](c37-job-battery/probes/171-disown-running-with-explicit.sh) · [Minimized repro](c37-job-battery/min/171-disown-running-with-explicit.sh)

**Process-group ID only.** Both warn about deletion of the stopped job and leave the same counts. The numeric group in the warning changes with each run.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
disown
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'1\n0\n'
             stderr=b'p: line 7: warning: deleting stopped job 1 with process group 6186\n'
B status=0  stdout=b'1\n0\n'
             stderr=b'p: line 7: warning: deleting stopped job 1 with process group 6191\n'
Minimized
R status=0  stdout=b''
             stderr=b'p: line 5: warning: deleting stopped job 1 with process group 11326\n'
B status=0  stdout=b''
             stderr=b'p: line 5: warning: deleting stopped job 1 with process group 11328\n'
```

### 182-disown-removed-bg

**DIFFERENCE** · file · [Original](c37-job-battery/probes/182-disown-removed-bg.sh) · [Minimized repro](c37-job-battery/min/182-disown-removed-bg.sh)

**Process-group ID only.** Both warn about deletion and then reject `bg` with status 1. Only the group number differs, so the reduction ends at `disown`.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
disown
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=1  stdout=b''
             stderr=b'p: line 6: warning: deleting stopped job 1 with process group 6305\np: line 7: bg: %+: no such job\n'
B status=1  stdout=b''
             stderr=b'p: line 6: warning: deleting stopped job 1 with process group 6309\np: line 7: bg: %+: no such job\n'
Minimized
R status=0  stdout=b''
             stderr=b'p: line 5: warning: deleting stopped job 1 with process group 11331\n'
B status=0  stdout=b''
             stderr=b'p: line 5: warning: deleting stopped job 1 with process group 11333\n'
```

### 186-state-stop-display

**DIFFERENCE** · file · [Original](c37-job-battery/probes/186-state-stop-display.sh) · [Minimized repro](c37-job-battery/min/186-state-stop-display.sh)

Both `jobs -s` listings report the stopped job. The state padding differs by three spaces.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Stopped                    sleep 2\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 2\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b''
```

### 187-state-continue-display

**DIFFERENCE** · file · [Original](c37-job-battery/probes/187-state-continue-display.sh) · [Minimized repro](c37-job-battery/min/187-state-continue-display.sh)

Both `jobs -r` listings report a running job after SIGCONT. The same padding difference occurs on a newly started job.

```bash
sleep 1 &
jobs
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'[1]+  Running                    sleep 2 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 2 &\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Running                    sleep 1 &\n'
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 195-state-consume-changes

**DIFFERENCE** · file · [Original](c37-job-battery/probes/195-state-consume-changes.sh) · [Minimized repro](c37-job-battery/min/195-state-consume-changes.sh)

After the stopped state has been listed, the post-SIGCONT `jobs -n` prints a running row only in B.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
jobs >/dev/null
kill -CONT $!
sleep .05
jobs -n
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 2 &\n'
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Running                 sleep 1 &\n'
             stderr=b''
```

### 200-state-external-stop

**DIFFERENCE** · file · [Original](c37-job-battery/probes/200-state-external-stop.sh) · [Minimized repro](c37-job-battery/min/200-state-external-stop.sh)

Both Linux checks read `stopped` after external SIGTSTP. The next two lines count running and stopped jobs, respectively. R reports one running and B one stopped.

```bash
set -m
sleep 1 &
/bin/kill -TSTP $!
sleep .05
jobs -s
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'stopped\n1\n0\n'
             stderr=b''
B status=0  stdout=b'stopped\n0\n1\n'
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 sleep 1\n'
             stderr=b''
```

### 201-state-external-resume

**DIFFERENCE** · file · [Original](c37-job-battery/probes/201-state-external-resume.sh) · [Minimized repro](c37-job-battery/min/201-state-external-resume.sh)

After an external SIGCONT, both Linux checks read `live`. R still lists a stopped job and B lists a running job.

```bash
set -m
sleep 1 &
kill -STOP $!
wait $!
/bin/kill -CONT $!
jobs -s
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'live\n0\n1\n'
             stderr=b''
B status=0  stdout=b'live\n1\n0\n'
             stderr=b''
Minimized
R status=0  stdout=b'[1]+  Stopped                    sleep 1\n'
             stderr=b''
B status=0  stdout=b''
             stderr=b''
```

### 202-state-self-stop

**DIFFERENCE** · file · [Original](c37-job-battery/probes/202-state-self-stop.sh) · [Minimized repro](c37-job-battery/min/202-state-self-stop.sh)

The child stops itself with SIGTSTP. Both Linux checks read `stopped`. R counts a running job and B counts a stopped job.

```bash
set -m
tick stop &
sleep .05
jobs -s
```

```text
B = UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original
R status=0  stdout=b'stopped\n1\n0\n'
             stderr=b''
B status=0  stdout=b'stopped\n0\n1\n'
             stderr=b''
Minimized
R status=0  stdout=b''
             stderr=b''
B status=0  stdout=b'[1]+  Stopped                 tick stop\n'
             stderr=b''
```

[Back to the probe ledger](#probe-ledger)
