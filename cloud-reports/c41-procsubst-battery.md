# C41 · Extended process substitution in rubash

**UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · `/usr/bin/bash`

**150 original probes · 132 MATCH · 18 DIFFERENCE** in 4 complete rounds. Each shell produced the same bytes and status for a given script in every round. The 18 reductions are additional reproductions and are excluded from the totals.

The largest cluster was early reader exit. In 7 probes ([144](#144-a-sink-that-consumes-one-byte)–[150](#150-leaving-a-consumer-loop-early)), rubash reported a successful writer where the system run showed status 141 or a broken-pipe diagnostic. The delayed and failing producer groups agreed throughout. Across the battery, stdout differed in 11 probes, stderr in 8 and exit status in 10. These counts overlap. **4 differences were visible only in exit status.**

[Run details](#run-details) · [Every verdict](#every-verdict) · [Difference dossiers](#difference-dossiers) · [Scripts](c41-procsubst-battery/probes/) · [Byte captures](c41-procsubst-battery/measurements.json) · [Replay tool](c41-procsubst-battery/replay.py)

## Coverage

**UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe range | Focus | Probes | MATCH | DIFFERENCE | Dossiers |
|---|---|---:|---:|---:|---|
| 001–015 | Compound commands in sources | 15 | 14 | 1 | [012](#012-regular-expression-inside-a-producer) |
| 016–030 | Compound commands in sinks | 15 | 15 | 0 | — |
| 031–045 | Descriptor paths, aliases and inheritance | 15 | 13 | 2 | [038](#038-file-type-seen-by-an-external-command), [045](#045-identity-of-the-output-descriptor) |
| 046–060 | Input redirections | 15 | 13 | 2 | [051](#051-input-redirection-on-a-function-definition), [057](#057-duplicating-redirected-standard-input) |
| 061–075 | Output redirections | 15 | 14 | 1 | [071](#071-output-redirection-on-a-function-definition) |
| 076–090 | Assignments and environment prefixes | 15 | 11 | 4 | [080](#080-lifetime-of-a-local-output-path), [082](#082-indexed-element-assigned-an-input-path), [083](#083-associative-elements-assigned-both-directions), [086](#086-output-path-passed-through-the-environment) |
| 091–105 | Nested substitutions | 15 | 14 | 1 | [098](#098-command-substitution-in-a-producer-argument) |
| 106–120 | Producer failures and waits | 15 | 15 | 0 | — |
| 121–135 | Delayed producers and consumers | 15 | 15 | 0 | — |
| 136–150 | Early exits and broken pipes | 15 | 8 | 7 | [144](#144-a-sink-that-consumes-one-byte), [145](#145-a-sink-that-reads-one-record), [146](#146-an-immediate-exit-followed-by-a-wait), [147](#147-a-three-byte-prefix-fed-to-a-counter), [148](#148-a-tee-branch-that-stops-reading), [149](#149-ignoring-sigpipe-before-writing), [150](#150-leaving-a-consumer-loop-early) |
| | **Total** | **150** | **132** | **18** | |

## Run details

The probes were written for this run, without importing or adapting a published corpus. The comparison is observational. The repository uses a separate GNU Bash 5.3 baseline for compatibility decisions.

- **rubash** was built on Linux x86-64 from `unixwin/rubash` main commit `305f14c0d43e6380fdd6825da6b3515f0367f0a2` with `cargo build --locked --offline --bin rubash`. The executable was `target/debug/rubash`. Its version banner was `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` with `build: 305f14c0d (debug)`.
- **System reference** was `/usr/bin/bash`, **UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**. The [measurement file](c41-procsubst-battery/measurements.json) records both full banners, binary SHA-256 digests, script hashes and raw streams as hexadecimal.
- **Invocation** used identical LF-terminated bytes in a file named `case.sh`. Each shell received that single script argument, with an empty working directory recreated before writing the file. Stdin was `/dev/null`. The environment contained only `PATH=/usr/bin:/bin`, `LC_ALL=C`, `HOME` and `TMPDIR`. Both directories pointed at the working directory. The umask was `022` and the descriptor limit was `16384`. Here `/dev/fd` points to `/proc/self/fd`.
- **Capture** used independent binary pipes for stdout and stderr. The driver drained both to EOF, waited for the script shell, and reaped orphaned descendants as a Linux subreaper. This includes output that arrived after the parent exited. Each invocation had a five-second timeout. No measured invocation timed out.
- **Verdict** was MATCH only for exact equality of both byte strings and the shell exit status. All other tuples were DIFFERENCE. No path rewriting, whitespace adjustment, diagnostic filtering or status mapping was applied. The driver rejects inconsistent rounds. The byte captures include equal outputs, including the NUL and `0xff` in probe 075.

### Replay

From the checkout root on Linux, with Cargo and Python 3.11 or later available, run

```sh
cargo build --locked --offline --bin rubash
python3 cloud-reports/c41-procsubst-battery/replay.py --rounds 4 > target/c41-replay.json
```

Append probe numbers to the Python command to select originals and their reductions. Compare the `records` arrays for a replay. Binary metadata can change with the checkout or build. Some scripts depend on external utilities, including GNU coreutils, `/usr/bin/python3` and `sh`. The measured environment had GNU coreutils 9.7, `/usr/bin/python3` 3.13.5 and `/usr/bin/sh` linked to dash. For identical diagnostic prefixes, keep the script name `case.sh`.

### Reduction and byte notation

Each dossier links to the original script and its smallest reproducer found here. I removed commands and wrappers, shortened inputs and replaced helpers where the same symptom survived. I reran each pair of original and reduced cases for ten rounds in addition to the full measurement. Changes in diagnostic text, payload or status during reduction are visible in the separate captures.

For a final check, I tried deleting every contiguous byte span before the terminating LF of each reduction. I skipped duplicates, candidates without a substitution, empty `<()` or `>()` forms and candidates that failed `/usr/bin/bash -n` or produced syntax diagnostics there. Of the 1,530 shorter candidates run through both shells, none retained both exact reduced tuples. This establishes local minimality under that deletion check. Other rewrites could be shorter. The finite writers keep enough data to exercise early closure. Tiny writes can race with the reader.

The dossiers use Python byte literals. `b''` is empty, `\n` is LF and `\xNN` is one byte in hex. Quotes and backslashes follow Python escaping. The one-line repros include a final LF. Script sizes include that LF. Each `system` entry refers to **UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**.

## Every verdict

**UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

Each result column gives **exit status / stdout bytes / stderr bytes**. The differing fields come from the byte comparison, including equal-length mismatches. Follow a script name for the input and a DIFFERENCE link for its dossier.

| ID | Original script | Verdict | rubash | System | Differing fields |
|---|---|---|---:|---:|---|
| 001 | [brace-rebind](c41-procsubst-battery/probes/001-brace-rebind.sh) | MATCH | 0 / 17 / 0 | 0 / 17 / 0 | — |
| 002 | [subshell-isolation](c41-procsubst-battery/probes/002-subshell-isolation.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 003 | [if-pipeline](c41-procsubst-battery/probes/003-if-pipeline.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 004 | [case-fallthrough](c41-procsubst-battery/probes/004-case-fallthrough.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 005 | [arithmetic-loop](c41-procsubst-battery/probes/005-arithmetic-loop.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 006 | [for-quoted](c41-procsubst-battery/probes/006-for-quoted.sh) | MATCH | 0 / 18 / 0 | 0 / 18 / 0 | — |
| 007 | [while-heredoc](c41-procsubst-battery/probes/007-while-heredoc.sh) | MATCH | 0 / 15 / 0 | 0 / 15 / 0 | — |
| 008 | [until-break](c41-procsubst-battery/probes/008-until-break.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 009 | [conditional-chain](c41-procsubst-battery/probes/009-conditional-chain.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 010 | [local-function](c41-procsubst-battery/probes/010-local-function.sh) | MATCH | 0 / 13 / 0 | 0 / 13 / 0 | — |
| 011 | [function-return](c41-procsubst-battery/probes/011-function-return.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 012 | [double-brackets](c41-procsubst-battery/probes/012-double-brackets.sh) | [DIFFERENCE](#012-regular-expression-inside-a-producer) | 0 / 0 / 227 | 0 / 3 / 0 | stdout, stderr |
| 013 | [group-stderr](c41-procsubst-battery/probes/013-group-stderr.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 014 | [two-compounds](c41-procsubst-battery/probes/014-two-compounds.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 015 | [pipeline-subshell](c41-procsubst-battery/probes/015-pipeline-subshell.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 016 | [sink-brace](c41-procsubst-battery/probes/016-sink-brace.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 017 | [sink-subshell](c41-procsubst-battery/probes/017-sink-subshell.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 018 | [sink-if](c41-procsubst-battery/probes/018-sink-if.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 019 | [sink-case](c41-procsubst-battery/probes/019-sink-case.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 020 | [sink-while](c41-procsubst-battery/probes/020-sink-while.sh) | MATCH | 0 / 12 / 0 | 0 / 12 / 0 | — |
| 021 | [sink-for](c41-procsubst-battery/probes/021-sink-for.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 022 | [sink-until](c41-procsubst-battery/probes/022-sink-until.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 023 | [sink-short-circuit](c41-procsubst-battery/probes/023-sink-short-circuit.sh) | MATCH | 0 / 11 / 0 | 0 / 11 / 0 | — |
| 024 | [sink-function](c41-procsubst-battery/probes/024-sink-function.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 025 | [sink-array](c41-procsubst-battery/probes/025-sink-array.sh) | MATCH | 0 / 11 / 0 | 0 / 11 / 0 | — |
| 026 | [sink-pipeline](c41-procsubst-battery/probes/026-sink-pipeline.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 027 | [sink-arithmetic](c41-procsubst-battery/probes/027-sink-arithmetic.sh) | MATCH | 0 / 3 / 0 | 0 / 3 / 0 | — |
| 028 | [sink-tee](c41-procsubst-battery/probes/028-sink-tee.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 029 | [sink-state](c41-procsubst-battery/probes/029-sink-state.sh) | MATCH | 0 / 10 / 12 | 0 / 10 / 12 | — |
| 030 | [sink-split-streams](c41-procsubst-battery/probes/030-sink-split-streams.sh) | MATCH | 0 / 9 / 9 | 0 / 9 / 9 | — |
| 031 | [fd-mixed-order](c41-procsubst-battery/probes/031-fd-mixed-order.sh) | MATCH | 0 / 43 / 0 | 0 / 43 / 0 | — |
| 032 | [fd-occupied](c41-procsubst-battery/probes/032-fd-occupied.sh) | MATCH | 0 / 22 / 0 | 0 / 22 / 0 | — |
| 033 | [fd-reuse](c41-procsubst-battery/probes/033-fd-reuse.sh) | MATCH | 0 / 35 / 0 | 0 / 35 / 0 | — |
| 034 | [fd-prefix-suffix](c41-procsubst-battery/probes/034-fd-prefix-suffix.sh) | MATCH | 0 / 44 / 0 | 0 / 44 / 0 | — |
| 035 | [fd-type](c41-procsubst-battery/probes/035-fd-type.sh) | MATCH | 1 / 8 / 0 | 1 / 8 / 0 | — |
| 036 | [fd-writable](c41-procsubst-battery/probes/036-fd-writable.sh) | MATCH | 0 / 9 / 0 | 0 / 9 / 0 | — |
| 037 | [fd-symlink](c41-procsubst-battery/probes/037-fd-symlink.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 038 | [fd-stat](c41-procsubst-battery/probes/038-fd-stat.sh) | [DIFFERENCE](#038-file-type-seen-by-an-external-command) | 0 / 32 / 0 | 0 / 18 / 0 | stdout |
| 039 | [fd-inherit](c41-procsubst-battery/probes/039-fd-inherit.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 040 | [fd-second-open](c41-procsubst-battery/probes/040-fd-second-open.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 041 | [fd-after-function](c41-procsubst-battery/probes/041-fd-after-function.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 042 | [fd-compare](c41-procsubst-battery/probes/042-fd-compare.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 043 | [fd-numeric-read](c41-procsubst-battery/probes/043-fd-numeric-read.sh) | MATCH | 0 / 9 / 0 | 0 / 9 / 0 | — |
| 044 | [fd-numeric-write](c41-procsubst-battery/probes/044-fd-numeric-write.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 045 | [fd-alias](c41-procsubst-battery/probes/045-fd-alias.sh) | [DIFFERENCE](#045-identity-of-the-output-descriptor) | 1 / 0 / 0 | 0 / 5 / 0 | stdout, status |
| 046 | [read-delimiter](c41-procsubst-battery/probes/046-read-delimiter.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 047 | [mapfile-offset](c41-procsubst-battery/probes/047-mapfile-offset.sh) | MATCH | 0 / 16 / 0 | 0 / 16 / 0 | — |
| 048 | [redirect-group](c41-procsubst-battery/probes/048-redirect-group.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 049 | [redirect-loop](c41-procsubst-battery/probes/049-redirect-loop.sh) | MATCH | 0 / 3 / 0 | 0 / 3 / 0 | — |
| 050 | [redirect-function](c41-procsubst-battery/probes/050-redirect-function.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 051 | [redirect-definition](c41-procsubst-battery/probes/051-redirect-definition.sh) | [DIFFERENCE](#051-input-redirection-on-a-function-definition) | 1 / 0 / 122 | 0 / 9 / 0 | stdout, stderr, status |
| 052 | [read-two-fds](c41-procsubst-battery/probes/052-read-two-fds.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 053 | [exec-read](c41-procsubst-battery/probes/053-exec-read.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 054 | [dynamic-input](c41-procsubst-battery/probes/054-dynamic-input.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 055 | [input-shadow](c41-procsubst-battery/probes/055-input-shadow.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 056 | [input-before](c41-procsubst-battery/probes/056-input-before.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 057 | [input-dup-order](c41-procsubst-battery/probes/057-input-dup-order.sh) | [DIFFERENCE](#057-duplicating-redirected-standard-input) | 0 / 6 / 0 | 0 / 10 / 0 | stdout |
| 058 | [input-heremix](c41-procsubst-battery/probes/058-input-heremix.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 059 | [input-nul](c41-procsubst-battery/probes/059-input-nul.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 060 | [input-conditional](c41-procsubst-battery/probes/060-input-conditional.sh) | MATCH | 0 / 19 / 0 | 0 / 19 / 0 | — |
| 061 | [output-append](c41-procsubst-battery/probes/061-output-append.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 062 | [output-clobber](c41-procsubst-battery/probes/062-output-clobber.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 063 | [output-both](c41-procsubst-battery/probes/063-output-both.sh) | MATCH | 0 / 7 / 0 | 0 / 7 / 0 | — |
| 064 | [output-merge](c41-procsubst-battery/probes/064-output-merge.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 065 | [output-invert](c41-procsubst-battery/probes/065-output-invert.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 066 | [output-fd](c41-procsubst-battery/probes/066-output-fd.sh) | MATCH | 0 / 5 / 4 | 0 / 5 / 4 | — |
| 067 | [exec-write](c41-procsubst-battery/probes/067-exec-write.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 068 | [dynamic-output](c41-procsubst-battery/probes/068-dynamic-output.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 069 | [output-before](c41-procsubst-battery/probes/069-output-before.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 070 | [output-loop](c41-procsubst-battery/probes/070-output-loop.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 071 | [output-function](c41-procsubst-battery/probes/071-output-function.sh) | [DIFFERENCE](#071-output-redirection-on-a-function-definition) | 0 / 0 / 0 | 0 / 7 / 0 | stdout |
| 072 | [output-pipeline](c41-procsubst-battery/probes/072-output-pipeline.sh) | MATCH | 0 / 3 / 0 | 0 / 3 / 0 | — |
| 073 | [output-tee-two](c41-procsubst-battery/probes/073-output-tee-two.sh) | MATCH | 0 / 4 / 4 | 0 / 4 / 4 | — |
| 074 | [output-combined](c41-procsubst-battery/probes/074-output-combined.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 075 | [output-binary](c41-procsubst-battery/probes/075-output-binary.sh) | MATCH | 0 / 3 / 0 | 0 / 3 / 0 | — |
| 076 | [scalar-input](c41-procsubst-battery/probes/076-scalar-input.sh) | MATCH | 1 / 17 / 0 | 1 / 17 / 0 | — |
| 077 | [scalar-output](c41-procsubst-battery/probes/077-scalar-output.sh) | MATCH | 1 / 0 / 55 | 1 / 0 / 55 | — |
| 078 | [declare-subst](c41-procsubst-battery/probes/078-declare-subst.sh) | MATCH | 1 / 13 / 43 | 1 / 13 / 43 | — |
| 079 | [export-source](c41-procsubst-battery/probes/079-export-source.sh) | MATCH | 1 / 11 / 0 | 1 / 11 / 0 | — |
| 080 | [local-sink](c41-procsubst-battery/probes/080-local-sink.sh) | [DIFFERENCE](#080-lifetime-of-a-local-output-path) | 0 / 17 / 0 | 1 / 17 / 0 | status |
| 081 | [array-literal](c41-procsubst-battery/probes/081-array-literal.sh) | MATCH | 0 / 36 / 0 | 0 / 36 / 0 | — |
| 082 | [array-index](c41-procsubst-battery/probes/082-array-index.sh) | [DIFFERENCE](#082-indexed-element-assigned-an-input-path) | 0 / 19 / 0 | 0 / 16 / 0 | stdout |
| 083 | [associative](c41-procsubst-battery/probes/083-associative.sh) | [DIFFERENCE](#083-associative-elements-assigned-both-directions) | 0 / 21 / 0 | 0 / 22 / 0 | stdout |
| 084 | [assignment-pair](c41-procsubst-battery/probes/084-assignment-pair.sh) | MATCH | 0 / 22 / 0 | 0 / 22 / 0 | — |
| 085 | [env-input](c41-procsubst-battery/probes/085-env-input.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 086 | [env-output](c41-procsubst-battery/probes/086-env-output.sh) | [DIFFERENCE](#086-output-path-passed-through-the-environment) | 1 / 0 / 248 | 0 / 3 / 0 | stdout, stderr, status |
| 087 | [function-prefix](c41-procsubst-battery/probes/087-function-prefix.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 088 | [assignment-concat](c41-procsubst-battery/probes/088-assignment-concat.sh) | MATCH | 0 / 20 / 0 | 0 / 20 / 0 | — |
| 089 | [append-sink](c41-procsubst-battery/probes/089-append-sink.sh) | MATCH | 0 / 15 / 0 | 0 / 15 / 0 | — |
| 090 | [readonly-source](c41-procsubst-battery/probes/090-readonly-source.sh) | MATCH | 1 / 11 / 55 | 1 / 11 / 55 | — |
| 091 | [nested-source](c41-procsubst-battery/probes/091-nested-source.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 092 | [nested-sink](c41-procsubst-battery/probes/092-nested-sink.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 093 | [nested-source-sink](c41-procsubst-battery/probes/093-nested-source-sink.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 094 | [nested-sink-source](c41-procsubst-battery/probes/094-nested-sink-source.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 095 | [nested-siblings](c41-procsubst-battery/probes/095-nested-siblings.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 096 | [nested-tee](c41-procsubst-battery/probes/096-nested-tee.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 097 | [nested-capture](c41-procsubst-battery/probes/097-nested-capture.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 098 | [nested-subcommand](c41-procsubst-battery/probes/098-nested-subcommand.sh) | [DIFFERENCE](#098-command-substitution-in-a-producer-argument) | 1 / 0 / 162 | 0 / 8 / 0 | stdout, stderr, status |
| 099 | [nested-loop](c41-procsubst-battery/probes/099-nested-loop.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 100 | [nested-function](c41-procsubst-battery/probes/100-nested-function.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 101 | [nested-triple](c41-procsubst-battery/probes/101-nested-triple.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 102 | [nested-path](c41-procsubst-battery/probes/102-nested-path.sh) | MATCH | 0 / 32 / 0 | 0 / 32 / 0 | — |
| 103 | [nested-exec](c41-procsubst-battery/probes/103-nested-exec.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 104 | [nested-fd-chain](c41-procsubst-battery/probes/104-nested-fd-chain.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 105 | [nested-here](c41-procsubst-battery/probes/105-nested-here.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 106 | [partial-exit](c41-procsubst-battery/probes/106-partial-exit.sh) | MATCH | 0 / 16 / 0 | 0 / 16 / 0 | — |
| 107 | [empty-failure](c41-procsubst-battery/probes/107-empty-failure.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 108 | [producer-stderr](c41-procsubst-battery/probes/108-producer-stderr.sh) | MATCH | 0 / 4 / 8 | 0 / 4 / 8 | — |
| 109 | [wait-producer](c41-procsubst-battery/probes/109-wait-producer.sh) | MATCH | 19 / 4 / 0 | 19 / 4 / 0 | — |
| 110 | [wait-assignment](c41-procsubst-battery/probes/110-wait-assignment.sh) | MATCH | 17 / 13 / 0 | 17 / 13 / 0 | — |
| 111 | [wait-last](c41-procsubst-battery/probes/111-wait-last.sh) | MATCH | 22 / 0 / 0 | 22 / 0 / 0 | — |
| 112 | [wait-input](c41-procsubst-battery/probes/112-wait-input.sh) | MATCH | 14 / 4 / 0 | 14 / 4 / 0 | — |
| 113 | [pipefail-child](c41-procsubst-battery/probes/113-pipefail-child.sh) | MATCH | 1 / 0 / 0 | 1 / 0 / 0 | — |
| 114 | [pipefail-parent](c41-procsubst-battery/probes/114-pipefail-parent.sh) | MATCH | 0 / 16 / 0 | 0 / 16 / 0 | — |
| 115 | [errexit-parent](c41-procsubst-battery/probes/115-errexit-parent.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 116 | [negated-producer](c41-procsubst-battery/probes/116-negated-producer.sh) | MATCH | 1 / 6 / 0 | 1 / 6 / 0 | — |
| 117 | [producer-exit-trap](c41-procsubst-battery/probes/117-producer-exit-trap.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 118 | [function-failure](c41-procsubst-battery/probes/118-function-failure.sh) | MATCH | 39 / 4 / 0 | 39 / 4 / 0 | — |
| 119 | [wait-after-eof](c41-procsubst-battery/probes/119-wait-after-eof.sh) | MATCH | 8 / 2 / 0 | 8 / 2 / 0 | — |
| 120 | [failure-no-wait](c41-procsubst-battery/probes/120-failure-no-wait.sh) | MATCH | 0 / 25 / 0 | 0 / 25 / 0 | — |
| 121 | [slow-gap](c41-procsubst-battery/probes/121-slow-gap.sh) | MATCH | 0 / 11 / 0 | 0 / 11 / 0 | — |
| 122 | [slow-before-read](c41-procsubst-battery/probes/122-slow-before-read.sh) | MATCH | 0 / 12 / 0 | 0 / 12 / 0 | — |
| 123 | [slow-pair](c41-procsubst-battery/probes/123-slow-pair.sh) | MATCH | 0 / 9 / 0 | 0 / 9 / 0 | — |
| 124 | [slow-eof](c41-procsubst-battery/probes/124-slow-eof.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 125 | [slow-exit](c41-procsubst-battery/probes/125-slow-exit.sh) | MATCH | 42 / 3 / 0 | 42 / 3 / 0 | — |
| 126 | [slow-close](c41-procsubst-battery/probes/126-slow-close.sh) | MATCH | 13 / 5 / 0 | 13 / 5 / 0 | — |
| 127 | [slow-exec](c41-procsubst-battery/probes/127-slow-exec.sh) | MATCH | 0 / 5 / 0 | 0 / 5 / 0 | — |
| 128 | [slow-guard](c41-procsubst-battery/probes/128-slow-guard.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 129 | [slow-retry](c41-procsubst-battery/probes/129-slow-retry.sh) | MATCH | 0 / 16 / 0 | 0 / 16 / 0 | — |
| 130 | [slow-binary](c41-procsubst-battery/probes/130-slow-binary.sh) | MATCH | 0 / 10 / 0 | 0 / 10 / 0 | — |
| 131 | [slow-while](c41-procsubst-battery/probes/131-slow-while.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 132 | [slow-nested](c41-procsubst-battery/probes/132-slow-nested.sh) | MATCH | 0 / 8 / 0 | 0 / 8 / 0 | — |
| 133 | [slow-sink](c41-procsubst-battery/probes/133-slow-sink.sh) | MATCH | 0 / 12 / 0 | 0 / 12 / 0 | — |
| 134 | [slow-command](c41-procsubst-battery/probes/134-slow-command.sh) | MATCH | 0 / 9 / 0 | 0 / 9 / 0 | — |
| 135 | [slow-consumer](c41-procsubst-battery/probes/135-slow-consumer.sh) | MATCH | 0 / 6 / 0 | 0 / 6 / 0 | — |
| 136 | [writer-one-line](c41-procsubst-battery/probes/136-writer-one-line.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 137 | [writer-small-exit](c41-procsubst-battery/probes/137-writer-small-exit.sh) | MATCH | 11 / 3 / 0 | 11 / 3 / 0 | — |
| 138 | [writer-fails](c41-procsubst-battery/probes/138-writer-fails.sh) | MATCH | 0 / 8 / 10 | 0 / 8 / 10 | — |
| 139 | [writer-no-data](c41-procsubst-battery/probes/139-writer-no-data.sh) | MATCH | 1 / 2 / 0 | 1 / 2 / 0 | — |
| 140 | [writer-closes-fd](c41-procsubst-battery/probes/140-writer-closes-fd.sh) | MATCH | 0 / 5 / 6 | 0 / 5 / 6 | — |
| 141 | [writer-pipeline](c41-procsubst-battery/probes/141-writer-pipeline.sh) | MATCH | 0 / 4 / 0 | 0 / 4 / 0 | — |
| 142 | [early-sink-wait](c41-procsubst-battery/probes/142-early-sink-wait.sh) | MATCH | 26 / 0 / 0 | 26 / 0 / 0 | — |
| 143 | [early-sink-no-read](c41-procsubst-battery/probes/143-early-sink-no-read.sh) | MATCH | 18 / 0 / 0 | 18 / 0 / 0 | — |
| 144 | [early-sink-head](c41-procsubst-battery/probes/144-early-sink-head.sh) | [DIFFERENCE](#144-a-sink-that-consumes-one-byte) | 0 / 1 / 0 | 141 / 1 / 0 | status |
| 145 | [early-sink-read](c41-procsubst-battery/probes/145-early-sink-read.sh) | [DIFFERENCE](#145-a-sink-that-reads-one-record) | 0 / 8 / 9 | 0 / 8 / 11 | stderr |
| 146 | [early-sink-exit](c41-procsubst-battery/probes/146-early-sink-exit.sh) | [DIFFERENCE](#146-an-immediate-exit-followed-by-a-wait) | 32 / 7 / 0 | 1 / 9 / 55 | stdout, stderr, status |
| 147 | [early-sink-prefix](c41-procsubst-battery/probes/147-early-sink-prefix.sh) | [DIFFERENCE](#147-a-three-byte-prefix-fed-to-a-counter) | 0 / 2 / 0 | 141 / 2 / 0 | status |
| 148 | [early-tee](c41-procsubst-battery/probes/148-early-tee.sh) | [DIFFERENCE](#148-a-tee-branch-that-stops-reading) | 0 / 2 / 6 | 0 / 2 / 8 | stderr |
| 149 | [early-ignored-pipe](c41-procsubst-battery/probes/149-early-ignored-pipe.sh) | [DIFFERENCE](#149-ignoring-sigpipe-before-writing) | 0 / 2 / 0 | 1 / 2 / 30 | stderr, status |
| 150 | [early-sink-loop](c41-procsubst-battery/probes/150-early-sink-loop.sh) | [DIFFERENCE](#150-leaving-a-consumer-loop-early) | 0 / 2 / 0 | 141 / 2 / 0 | status |

## Difference dossiers

### 012 Regular expression inside a producer

[Original · 90 bytes](c41-procsubst-battery/probes/012-double-brackets.sh) · [Minimized · 38 bytes](c41-procsubst-battery/minimized/012-double-brackets.sh) · **DIFFERENCE** in stdout, stderr

rubash reports a conditional syntax error at the opening parenthesis and emits no capture. The system shell prints the second capture. One empty group after a literal still triggers the diagnostic inside `if`, with both outer statuses zero.

```bash
cat <(if [[ x =~ x() ]];then echo;fi)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b''  stderr=b'case.sh: -c: line 2: syntax error in conditional expression: unexpected token `(\'\ncase.sh: -c: line 2: syntax error near `(\'\ncase.sh: -c: line 2: `if [[ $motif =~ ( [a-z]+ ) ( [0-9]+ ) ]] ; then echo "${BASH_REMATCH[2]}" ; fi\'\n'
Original   system  status=0  stdout=b'77\n'  stderr=b''
Minimized  rubash  status=0  stdout=b''  stderr=b"case.sh: -c: line 1: syntax error in conditional expression: unexpected token `('\ncase.sh: -c: line 1: syntax error near `('\ncase.sh: -c: line 1: `if [[ x =~ x ( ) ]] ; then echo ; fi'\n"
Minimized  system  status=0  stdout=b'\n'  stderr=b''
```

### 038 File type seen by an external command

[Original · 39 bytes](c41-procsubst-battery/probes/038-fd-stat.sh) · [Minimized · 16 bytes](c41-procsubst-battery/minimized/038-fd-stat.sh) · **DIFFERENCE** in stdout

The input endpoint is a FIFO on both sides. For the output endpoint, `stat -L` reports a regular empty file under rubash and a FIFO under the system shell. The reduced call asks only for the output type.

```bash
stat -Lc%F >(:)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'fifo/600\nregular empty file/600\n'  stderr=b''
Original   system  status=0  stdout=b'fifo/600\nfifo/600\n'  stderr=b''
Minimized  rubash  status=0  stdout=b'regular empty file\n'  stderr=b''
Minimized  system  status=0  stdout=b'fifo\n'  stderr=b''
```

### 045 Identity of the output descriptor

[Original · 82 bytes](c41-procsubst-battery/probes/045-fd-alias.sh) · [Minimized · 24 bytes](c41-procsubst-battery/minimized/045-fd-alias.sh) · **DIFFERENCE** in stdout, status

The function compares its argument to the corresponding `/proc/self/fd` entry. Only the system shell finds them identical. The reduction uses the observed first slot, `/dev/fd/63`, and exposes the result directly through the status of `-ef`.

```bash
[ >(:) -ef /dev/fd/63 ]
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=1  stdout=b''  stderr=b''
Original   system  status=0  stdout=b'same\n'  stderr=b''
Minimized  rubash  status=1  stdout=b''  stderr=b''
Minimized  system  status=0  stdout=b''  stderr=b''
```

### 051 Input redirection on a function definition

[Original · 93 bytes](c41-procsubst-battery/probes/051-redirect-definition.sh) · [Minimized · 15 bytes](c41-procsubst-battery/minimized/051-redirect-definition.sh) · **DIFFERENCE** in stdout, stderr, status

Both calls under rubash report the literal `<(echo "$shade")` as a missing file. The system shell reads the current color on each call. A single call with a no-op producer still fails when the redirection belongs to the definition.

```bash
f()(:)< <(:);f
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=1  stdout=b''  stderr=b'case.sh: line 2: <(echo "$shade"): No such file or directory\ncase.sh: line 3: <(echo "$shade"): No such file or directory\n'
Original   system  status=0  stdout=b'tan\nrust\n'  stderr=b''
Minimized  rubash  status=1  stdout=b''  stderr=b'case.sh: line 1: <(:): No such file or directory\n'
Minimized  system  status=0  stdout=b''  stderr=b''
```

### 057 Duplicating redirected standard input

[Original · 74 bytes](c41-procsubst-battery/probes/057-input-dup-order.sh) · [Minimized · 23 bytes](c41-procsubst-battery/minimized/057-input-dup-order.sh) · **DIFFERENCE** in stdout

The first field is empty under rubash. Both shells get `lead` from the replacement input. Removing the replacement leaves a smaller test of the duplicate alone. Only the system shell passes the newline to `cat` through descriptor 3.

```bash
(cat<&3)< <(echo) 3<&0
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'/lead\n'  stderr=b''
Original   system  status=0  stdout=b'gold/lead\n'  stderr=b''
Minimized  rubash  status=0  stdout=b''  stderr=b''
Minimized  system  status=0  stdout=b'\n'  stderr=b''
```

### 071 Output redirection on a function definition

[Original · 43 bytes](c41-procsubst-battery/probes/071-output-function.sh) · [Minimized · 20 bytes](c41-procsubst-battery/minimized/071-output-function.sh) · **DIFFERENCE** in stdout

Both calls exit successfully. The transformed word reaches stdout only under the system shell. Replacing the transformation with `cat` and the payload with a single newline preserves the lost output.

```bash
f()(echo)> >(cat);f
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b''  stderr=b''
Original   system  status=0  stdout=b'sIenna\n'  stderr=b''
Minimized  rubash  status=0  stdout=b''  stderr=b''
Minimized  system  status=0  stdout=b'\n'  stderr=b''
```

### 080 Lifetime of a local output path

[Original · 80 bytes](c41-procsubst-battery/probes/080-local-sink.sh) · [Minimized · 30 bytes](c41-procsubst-battery/minimized/080-local-sink.sh) · **DIFFERENCE** in status

Both shells print the same local variable value. The subsequent existence test succeeds only under rubash. The reduced function returns the status of that test without printing the path.

```bash
f()(local x=>(:);[ -e $x ]);f
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'local=/dev/fd/63\n'  stderr=b''
Original   system  status=1  stdout=b'local=/dev/fd/63\n'  stderr=b''
Minimized  rubash  status=0  stdout=b''  stderr=b''
Minimized  system  status=1  stdout=b''  stderr=b''
```

### 082 Indexed element assigned an input path

[Original · 56 bytes](c41-procsubst-battery/probes/082-array-index.sh) · [Minimized · 18 bytes](c41-procsubst-battery/minimized/082-array-index.sh) · **DIFFERENCE** in stdout

Reading the element yields the literal producer expression under rubash and a descriptor path under the system shell. Index zero allows the reduction to read the element as `$a`.

```bash
a[0]=<(:);echo $a
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'slot=<(printf pin)\n'  stderr=b''
Original   system  status=0  stdout=b'slot=/dev/fd/63\n'  stderr=b''
Minimized  rubash  status=0  stdout=b'<(:)\n'  stderr=b''
Minimized  system  status=0  stdout=b'/dev/fd/63\n'  stderr=b''
```

### 083 Associative elements assigned both directions

[Original · 125 bytes](c41-procsubst-battery/probes/083-associative.sh) · [Minimized · 18 bytes](c41-procsubst-battery/minimized/083-associative.sh) · **DIFFERENCE** in stdout

rubash prints both expressions literally. The system shell supplies two descriptor names. The output-side discrepancy survives removal of the associative declaration and the other assignment, so the reduction needs only an indexed element.

```bash
a[0]=>(:);echo $a
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'<(printf hop) >(cat)\n'  stderr=b''
Original   system  status=0  stdout=b'/dev/fd/63 /dev/fd/62\n'  stderr=b''
Minimized  rubash  status=0  stdout=b'>(:)\n'  stderr=b''
Minimized  system  status=0  stdout=b'/dev/fd/63\n'  stderr=b''
```

### 086 Output path passed through the environment

[Original · 94 bytes](c41-procsubst-battery/probes/086-env-output.sh) · [Minimized · 25 bytes](c41-procsubst-battery/minimized/086-env-output.sh) · **DIFFERENCE** in stdout, stderr, status

The external Python process gets a path it cannot open under rubash. Under the system shell its write reaches `tr`. A smaller external `sh` write still fails to open the path. Switching helpers changes the diagnostic and the failing status from 1 to 2.

```bash
x=>(cat) sh -c 'echo>$x'
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=1  stdout=b''  stderr=b'Traceback (most recent call last):\n  File "<string>", line 1, in <module>\n    import os; open(os.environ["OUTLET"],"w").write("rye")\n               ~~~~^^^^^^^^^^^^^^^^^^^^^^^^^^\nFileNotFoundError: [Errno 2] No such file or directory: \'/dev/fd/63\'\n'
Original   system  status=0  stdout=b'rYe'  stderr=b''
Minimized  rubash  status=2  stdout=b''  stderr=b'sh: 1: cannot create /dev/fd/63: Directory nonexistent\n'
Minimized  system  status=0  stdout=b'\n'  stderr=b''
```

### 098 Command substitution in a producer argument

[Original · 47 bytes](c41-procsubst-battery/probes/098-nested-subcommand.sh) · [Minimized · 19 bytes](c41-procsubst-battery/minimized/098-nested-subcommand.sh) · **DIFFERENCE** in stdout, stderr, status

Under rubash, `cat` diagnoses a literal substitution as a missing file and a syntax diagnostic follows. The system shell prints the formatted value. The inner producer can be removed. An empty command substitution after a quoted less-than sign still gives both diagnostics.

```bash
cat <(echo \< $())
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=1  stdout=b''  stderr=b"cat: '<(printf (<%s>) reed)': No such file or directory\ncase.sh: -c: line 1: syntax error near unexpected token `<'\ncase.sh: -c: line 1: `printf ( < %s > ) reed'\n"
Original   system  status=0  stdout=b'(<reed>)'  stderr=b''
Minimized  rubash  status=1  stdout=b''  stderr=b"cat: '<(echo < )': No such file or directory\ncase.sh: -c: line 1: syntax error near unexpected token `newline'\ncase.sh: -c: line 1: `echo <'\n"
Minimized  system  status=0  stdout=b'<\n'  stderr=b''
```

### 144 A sink that consumes one byte

[Original · 26 bytes](c41-procsubst-battery/probes/144-early-sink-head.sh) · [Minimized · 21 bytes](c41-procsubst-battery/minimized/144-early-sink-head.sh) · **DIFFERENCE** in status

Both readers print exactly the first byte, with no LF. The writer exits with 0 under rubash and 141 under the system shell. The reduction keeps the one-byte limit and shortens the bounded input.

```bash
seq 1e5> >(head -c1)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'1'  stderr=b''
Original   system  status=141  stdout=b'1'  stderr=b''
Minimized  rubash  status=0  stdout=b'1'  stderr=b''
Minimized  system  status=141  stdout=b'1'  stderr=b''
```

### 145 A sink that reads one record

[Original · 67 bytes](c41-procsubst-battery/probes/145-early-sink-read.sh) · [Minimized · 28 bytes](c41-procsubst-battery/minimized/145-early-sink-read.sh) · **DIFFERENCE** in stderr

The outer script reports the writer status on stderr, then exits successfully. The two statuses it prints are 0 and 141. A bare `read` suffices to end the sink after one record.

```bash
seq 1e5> >(read);echo $?>&2
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'first=1\n'  stderr=b'writer=0\n'
Original   system  status=0  stdout=b'first=1\n'  stderr=b'writer=141\n'
Minimized  rubash  status=0  stdout=b''  stderr=b'0\n'
Minimized  system  status=0  stdout=b''  stderr=b'141\n'
```

### 146 An immediate exit followed by a wait

[Original · 64 bytes](c41-procsubst-battery/probes/146-early-sink-exit.sh) · [Minimized · 38 bytes](c41-procsubst-battery/minimized/146-early-sink-exit.sh) · **DIFFERENCE** in stdout, stderr, status

The writer statuses printed on stdout are 0 and 141. The final `wait "$!"` returns 32 under rubash. Under the system shell the wait receives an empty argument, reports it and returns 1. The reduction keeps both effects.

```bash
seq 1e5> >(exit 32);echo $?;wait "$!"
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=32  stdout=b'send=0\n'  stderr=b''
Original   system  status=1  stdout=b'send=141\n'  stderr=b"case.sh: line 3: wait: `': not a pid or valid job spec\n"
Minimized  rubash  status=32  stdout=b'0\n'  stderr=b''
Minimized  system  status=1  stdout=b'141\n'  stderr=b"case.sh: line 1: wait: `': not a pid or valid job spec\n"
```

### 147 A three-byte prefix fed to a counter

[Original · 49 bytes](c41-procsubst-battery/probes/147-early-sink-prefix.sh) · [Minimized · 27 bytes](c41-procsubst-battery/minimized/147-early-sink-prefix.sh) · **DIFFERENCE** in status

Both readers count three bytes. The final status differs even though both streams match. A finite decimal sequence can replace the zero-filled input while keeping the same prefix count and both statuses.

```bash
seq 1e5> >(head -c3|wc -c)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'3\n'  stderr=b''
Original   system  status=141  stdout=b'3\n'  stderr=b''
Minimized  rubash  status=0  stdout=b'3\n'  stderr=b''
Minimized  system  status=141  stdout=b'3\n'  stderr=b''
```

### 148 A tee branch that stops reading

[Original · 58 bytes](c41-procsubst-battery/probes/148-early-tee.sh) · [Minimized · 33 bytes](c41-procsubst-battery/minimized/148-early-tee.sh) · **DIFFERENCE** in stderr

The original branch prints one line on both sides, then the script reports `tee` status 0 or 141 on stderr. The reduced branch reads one line and stops. The file `x` absorbs the normal copy in the isolated directory.

```bash
seq 1e5|tee >(read)>x;echo $?>&2
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'1\n'  stderr=b'tee=0\n'
Original   system  status=0  stdout=b'1\n'  stderr=b'tee=141\n'
Minimized  rubash  status=0  stdout=b''  stderr=b'0\n'
Minimized  system  status=0  stdout=b''  stderr=b'141\n'
```

### 149 Ignoring SIGPIPE before writing

[Original · 47 bytes](c41-procsubst-battery/probes/149-early-ignored-pipe.sh) · [Minimized · 25 bytes](c41-procsubst-battery/minimized/149-early-ignored-pipe.sh) · **DIFFERENCE** in stderr, status

With SIGPIPE ignored, the system run prints a broken-pipe diagnostic from `seq` and exits with 1. rubash has empty stderr and exits with 0. The reduction keeps the ignored signal and lets the sink finish immediately.

```bash
trap '' 13;seq 1e5> >(:)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'1\n'  stderr=b''
Original   system  status=1  stdout=b'1\n'  stderr=b'seq: write error: Broken pipe\n'
Minimized  rubash  status=0  stdout=b''  stderr=b''
Minimized  system  status=1  stdout=b''  stderr=b'seq: write error: Broken pipe\n'
```

### 150 Leaving a consumer loop early

[Original · 66 bytes](c41-procsubst-battery/probes/150-early-sink-loop.sh) · [Minimized · 14 bytes](c41-procsubst-battery/minimized/150-early-sink-loop.sh) · **DIFFERENCE** in status

Both loops print `1!` before breaking. The writer status again differs. The loop and its output can both disappear. A sink that runs only `:` reproduces the status split with two empty streams.

```bash
seq 1e5> >(:)
```

```text
system = UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)
Original   rubash  status=0  stdout=b'1!'  stderr=b''
Original   system  status=141  stdout=b'1!'  stderr=b''
Minimized  rubash  status=0  stdout=b''  stderr=b''
Minimized  system  status=141  stdout=b''  stderr=b''
```
