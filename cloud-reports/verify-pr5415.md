# Independent verification of unixwin/rubash #5415

**PASS for the test-harness change.** Both Rubash binaries delivered only fds 0, 1 and 2 to both real sleepers. The PR preserves the original parent-list failure in `--full` and catches a deliberately leaked fd 42. Its opt-in inheritance mode changes only case 107. The default CI ledger is byte-identical to main, and partial TAP results survive in full mode.

| Results on each Rubash build | Passed | Failed | Skipped | Ledger rows |
|---|---:|---:|---:|---:|
| Original full suite | 414 | 1 | 7 | 422 |
| Inheritance mode | 415 | 0 | 7 | 422 |

**Reading the PR's “422/422” claim.** I reproduced the exact TSV hash. Its 422 `ok` rows include seven skips. Main has neither full option, so both full comparisons use the PR harness with the respective release binary. The native coverage gap is measured separately below.

## Scope and provenance

I ran `git fetch origin pull/5415/head`, read the [PR description](https://github.com/unixwin/rubash/pull/5415) and inspected the complete three-dot diff before testing. Its six files are the bats-core README, driver, two Python helpers and two regression scripts. The PR changes test coverage and reporting. It makes no runtime change and contains no refactor or performance claim.

| Tested build | Git commit | SHA-256 of release executable |
|---|---|---|
| Current main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | `704c7bb05e00ef447075c8f8b524cdda85f6eecd037aa58a910e1b741a6c367c` |
| Fetched head | `8e1f68194ff0cfe4323e583d80bc65310e4e190f` | `489770e03732aa7ad354b8b97d33a13bcb622255236c7925c6088498abada48b` |

The PR forked at `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. Main was 39 commits ahead of that base. Both revisions have upstream Git tree `af16ddaa647595fee19666b9482d0d47ee981348` and the same Rust parity test. I built main on `codex/c25-verify-pr5415` and the head in a detached worktree, each with a separate target directory. Both `cargo build --locked --release --bin rubash` commands succeeded. The binaries reported `build: 305f14c0d (release)` and `build: 8e1f68194 (release)`. Only the verification scripts had been committed on top of main by the time its suites ran.

Linux 6.18.64 x86_64, rustc 1.101.0, Cargo 1.101.0, Python 3.12.14 for the probes and Python 3.13.5 on the driver's isolated PATH. The system shell **GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**, ran the harness and stubs only. The extra comparison below used **vendored GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**, compiled here from the pinned submodule. This is a Linux harness verification, with no WSL compatibility certification.

## Native coverage and tests added by the PR

Main contains `run-own-suite.sh`. Both regression scripts and both Python helpers are new on the PR. I copied the exact PR tests into a scratch tree for main. For the first regression I paired the proposed test with the **main driver** and also checked that supplying the **PR driver** made it pass there. For the process test I supplied the new observer with the test, using main's unmodified upstream files and release binary. On head I ran the scripts in place. Each script is one exit-status test. Counts below are passes / failures.

| Check | Main | PR head |
|---|---|---|
| Native driver accepts `--full` | 0 / 1, status 2, no TSV | 1 / 0, status 0, 422 rows |
| Native driver accepts `--full-inherited-fds` | 0 / 1, status 2, no TSV | 1 / 0, status 0, 422 rows |
| `test-driver.sh` with revision's driver | 0 / 1, status 2 at `--full` | 1 / 0, status 0 |
| Same script with PR driver supplied | 1 / 0, status 0 | Same as native |
| `test-inherited-fds.py` with its observer | 1 / 0, status 0 | 1 / 0, status 0 |

The two unsupported main invocations had empty stdout and emitted `usage: <driver> <shell-under-test> <out.tsv>\n` on stderr. The passing driver regression was silent. The Python regression's inherited-pipe control passed, and the unmodified inner fixture emitted `1..1\nok 1 min bg\n` in both runs. This inner test checks liveness. The exact parent-list checks are in the **outer** test.

## Ledger coverage and counts

**Native default.** The existing `issue2212_bats_own_suite_gnu_parity.rs` test passed 1 / 0 on main and 1 / 0 on head. On each revision all nine Bats invocations returned 0 through the native driver. The nine runs together emitted 99 raw results per build (97 passed, 0 failed, 2 skipped). Each driver dropped only the passing Ctrl-C case from the TSV. The two 98-row files match each other and the checked-in `gnu-verdicts.tsv` byte-for-byte, SHA-256 `5e76abfb6dc1c4399391c2f8de30da49483853008dc91789be47c18146aa1bb3`.

The only `bats.bats` cases selected by default were “-- can follow an option value containing --” and “teardown is run once after each test, even if it fails”. There was no case 107, `suite.bats` or `bats_pipe.bats` result in either default ledger.

**Full comparison.** Main lacks both options. To run the same ten files on main I used an unmodified copy of the PR driver and helpers alongside an archive of main's upstream tree, pointing the shim at main's freshly built binary. The head used its native driver. These paired runs separate new test coverage from changes already present on main. Each full mode has an independent per-file watchdog. Each cell below is **passed / failed / skipped** in raw TAP, with skips subtracted from the driver's `ok` count. A dash means the driver did not run that file.

| Test file | Main default | Head default | Main full¹ | Head full | Main inherited¹ | Head inherited |
|---|---:|---:|---:|---:|---:|---:|
| file_setup_teardown.bats | 17 / 0 / 0 | 17 / 0 / 0 | 17 / 0 / 0 | 17 / 0 / 0 | 17 / 0 / 0 | 17 / 0 / 0 |
| suite_setup_teardown.bats | 19 / 0 / 0 | 19 / 0 / 0 | 19 / 0 / 0 | 19 / 0 / 0 | 19 / 0 / 0 | 19 / 0 / 0 |
| tagging.bats | 10 / 0 / 0 | 10 / 0 / 0 | 10 / 0 / 0 | 10 / 0 / 0 | 10 / 0 / 0 | 10 / 0 / 0 |
| timeout.bats | 4 / 0 / 0 | 4 / 0 / 0 | 4 / 0 / 0 | 4 / 0 / 0 | 4 / 0 / 0 | 4 / 0 / 0 |
| load.bats | 24 / 0 / 2 | 24 / 0 / 2 | 24 / 0 / 2 | 24 / 0 / 2 | 24 / 0 / 2 | 24 / 0 / 2 |
| warnings.bats | 8 / 0 / 0 | 8 / 0 / 0 | 8 / 0 / 0 | 8 / 0 / 0 | 8 / 0 / 0 | 8 / 0 / 0 |
| junit-formatter.bats | 13 / 0 / 0 | 13 / 0 / 0 | 13 / 0 / 0 | 13 / 0 / 0 | 13 / 0 / 0 | 13 / 0 / 0 |
| bats.bats | 2 / 0 / 0 | 2 / 0 / 0 | 141 / 1 / 4 | 141 / 1 / 4 | 142 / 0 / 4 | 142 / 0 / 4 |
| suite.bats | — | — | 23 / 0 / 1 | 23 / 0 / 1 | 23 / 0 / 1 | 23 / 0 / 1 |
| bats_pipe.bats | — | — | 155 / 0 / 0 | 155 / 0 / 0 | 155 / 0 / 0 | 155 / 0 / 0 |
| **Total** | 97 / 0 / 2 | 97 / 0 / 2 | 414 / 1 / 7 | 414 / 1 / 7 | 415 / 0 / 7 | 415 / 0 / 7 |

¹ PR harness supplied on main. Both default columns count raw results before the Ctrl-C exclusion.

The seven skips came from `load.bats` 16 and 18 (Windows), `bats.bats` 81 and 137 (GNU parallel unavailable), 91 (no `shellcheck.sh` in the pin), 102 (intentional long-name skip), and `suite.bats` 14 (the expected symlink is a regular file in this pin). Bats prints `ok … # skip`, which the TSV preserves as `ok` with the skip in the name.

In each original full run, only `bats.bats` exited 1. Case 107 failed at line 1398 after a 3 s nested run. The remaining files returned 0. Across the two original TSVs, the only differing bytes were the relative path to `bats.bats` in the failure body. The driver masks its absolute Bats root but leaves this relative path visible. The two files therefore have distinct hashes despite matching verdicts. The elapsed time, path and descriptor numbers in a future failure body can vary.

| TSV generated here | SHA-256 |
|---|---|
| Main binary, original full via supplied driver | `02b01510316493c41e1ab4f71dab599709e34416da0db1cdd5e3f339ae2fd00d` |
| Head, original full | `eb329ff4a1b6578fbcdae82109d0da05d8a1c00b979fdf380047a1f3c7b3aa62` |
| Both Rubash inheritance runs and vendored GNU control in both modes | `ea5a7624a6558a7023f69614334115121680e3f32b0724a3182750dff9ec07b9` |

Only data row 204 (`bats.bats` 107) changed when switching from `--full` to `--full-inherited-fds` on either revision. The other 421 rows matched byte-for-byte, including skipped names. All ten file statuses in each inheritance run were 0. All 98 default rows appeared unchanged in every full ledger. In all runs the per-file plans and numbering checked out and the saved TAP agreed with the TSV names, order and verdicts. The file-level stderr captures were empty. No full ledger contained an incomplete row. The driver itself returned 0 even for the original failing run.

The vendored GNU control recorded 415 passes, 0 failures and 7 skips in each mode, with the same per-file counts as the last table column. I repeated its original run because I edited my wrapper during the first run and it reported an EOF error after the driver and ledger audit completed. The repeat exited cleanly and reproduced the identical TSV.

## What reached the children

The new direct regression measured the original fixture. The logged lists describe the shells during the post-close `ls` calls. I checked the actual sleepers separately by their session, command line, parent and procfs descriptors.

| Direct measurement | Main | PR head |
|---|---|---|
| Fixture wall time, threshold < 10 s | 2.756 s | 2.137 s |
| `setup_file` log | `(0 1 2 253 3 4 5 6)` | `(0 1 2 253 3 4 5 6)` |
| `otherfunc` log | `(0 1 2 253 3 4 5 6)` | `(0 1 2 253 3 4 5 6 9)` |
| Sleep PID → parent PID | 58257 → 58244, 58271 → 58258 | 60312 → 60283, 60314 → 60296 |
| Child fd sets | Both `{0,1,2}` | Both `{0,1,2}` |
| All extra fds of both parents while waiting for sleep | 3 and 4 sockets, 5 pidfd, 253 directory | 3 and 4 sockets, 5 pidfd, 253 directory |

All four extras were close-on-exec. No parent retained a pipe or inheritable fd above 2 in these snapshots. The literal list is taken by a separate `ls` while the shell has the listing redirected. The later `sleep` snapshots cannot identify every transient fd at the earlier instant. In particular I did not infer the type of fd 9 from its number.

### Independent outer test and controls

I filtered `test/bats.bats` to the disowned-job test and sampled `sleep 10` in the new session through `/proc/<pid>/{cmdline,stat,fd,fdinfo}`. Each invocation found two children with distinct parents. The table gives the exit status of that single outer test and the fds actually seen on **each** sleeper. All eight invocations had empty stderr. The original filtered test is numbered 1 in isolation and 107 in the full file.

| Probe | Main | Head |
|---|---|---|
| Unmodified parent listing | 1, children 58420 and 58433 had `0 1 2` | 1, children 61066 and 61098 had `0 1 2` |
| Prepared, measure after exec | 0, children 58580 and 58593 had `0 1 2` | 0, children 62033 and 62050 had `0 1 2` |
| Prepared, `exec 42>/dev/null` immediately **before** close loop | 0, children 58696 and 58709 had `0 1 2` | 0, children 62934 and 62952 had `0 1 2` |
| Prepared, same open **after** close loop | 1, children 58817 and 58825 had `0 1 2 42` | 1, children 63587 and 63603 had `0 1 2 42` |

The unmodified tests both failed at `test/bats.bats:1398` on the `otherfunc` assertion. Both job logs read `(0 1 2 253 3 4 5 6)` on both revisions. The nested run reported 3 s on main and 2 s on head, inside the limit at line 1397. The timer covers the nested fixture, excluding the outer Bats startup and test discovery. The deliberate leak failed at the same assertion and both logs read `(0 1 2 42)` on each build. The waiting Rubash parents had 42 marked close-on-exec while their children had 42 pointing to `/dev/null`. A parent snapshot alone would miss that distinction.

This matches the scope of the close loop. In the pinned GNU source, `builtins/exec.def:99 exec_builtin` drops the undo list for an empty command at lines 132–135 and `redir.c:790 do_redirection_internal` calls `close_buffered_fd(redirector)` at line 1267. Neither operation promises that a waiting shell has no private descriptors.

### Preparation and observer checks

Both revisions used the PR helpers for these checks. I supplied them on main because they are absent there.

| Probe | Main | Head |
|---|---|---|
| Hash all pinned files before and after preparation | 303 original files → 304 in copy. Only `test/fixtures/bats/issue-205.bats` changed, only `inherited-fds.py` added | Identical change set |
| Append one newline to the original fixture in a disposable copy | Status 1, no destination created | Status 1, no destination created |
| Pass descriptors 9, 71, 531 through exec | `0\n1\n2\n9\n71\n531\n` | Same bytes |
| Same high descriptors, close stdin before exec | `1\n2\n9\n71\n531\n` | Same bytes |

Both sparse probes returned 0 with empty stderr, including when the directory scan could reuse fd 0. The negative hash check wrote `unexpected issue-205 fixture, review the observation point\n` to stderr. The original fixture SHA-256 was `2b1fad6fff00601624a990ac026e80bce0c76f4da1bd574e57468e7b52294270`. The source hashes stayed unchanged. The file census excludes Bats' own ignored `test/.bats/run-logs/*.log` output. The replacement keeps the early enumerations, loop, disown, liveness, timing and outer assertions intact.

## Controlled TAP results

[The TAP probe](verify-pr5415/tap.py) substitutes a tiny Bats executable in a scratch tree. It sends each stream to the same unfiltered `load.bats` slot, leaving the other slots valid. This isolates the ledger writer from shell behavior. The left column gives the simulated Bats exit status. All default driver calls returned 0 with empty stdout and stderr. Native main rejected `--full` with usage on stderr, empty stdout, status 2 and no TSV in every row. The head accepted it with status 0 and empty stdout and stderr. Verdicts live **inside the ledger**.

The default column is the result on **both** revisions. All 13 default outputs for this slot matched, including bodies and row order. Repeating the matrix after each build gave identical JSONL for that revision. Each `error` or `timeout` below is an extra `<incomplete>` row. The three numbers are the recorded `rc`, `seen` and `plan` fields. A blank plan field is shown as ∅.

| Input to driver | Main and head default | Head full |
|---|---|---|
| Plan 3, `ok 1 kept`, `not ok 2 broken`, `# info`, exit 124 | Only `<timeout 1 of 3 faces without TAP>`. Lost both results | Kept both verdicts and `info\n` body, then timeout (124, 2, 3) |
| Plan 2, one OK, exit 0 | One OK, no warning | One OK + error (0, 1, 2) |
| One OK without plan, exit 0 | One OK, no warning | One OK + error (0, 1, ∅) |
| Plan 2, IDs 1 and 1, exit 0 | Two OK, no warning | Both OK + error (0, 2, 2) |
| Plan 1, one OK, `Bail out! reason`, exit 0 | One OK, no warning | One OK + error (0, 1, 1) |
| `1..one`, one OK, exit 0 | One OK, no warning | One OK + error (0, 1, ∅) |

### Adjacent cases outside the supplied regression

| Input | Main and head default | Head full |
|---|---|---|
| Plan 1, ordinary failure with two diagnostics and a tab, exit 1 | One `not-ok`, literal TSV body `line 1\nline 2\n` | Identical, no spurious error |
| Two OK, trailing `1..2`, exit 0 | First, last | Both in order, no error |
| Empty `1..0`, exit 0 | No rows | No rows, no spurious error |
| One OK matching plan 1, exit 1 | One OK | One OK + error (1, 1, 1) |
| Two identical plans bracketing one OK, exit 0 | One OK | One OK + error (0, 1, 1) |
| Plan 2, IDs 2 then 1, exit 0 | Second, first | Both in that order + error (0, 2, 2) |
| Plan 2, one OK, exit 137 | One OK | One OK + error (137, 1, 2) |

These are injected exit codes. They exercise the parser and do not measure the watchdog delay. The driver labels 124 as timeout and treats 137 as error. The latter alone cannot identify the cause of a kill.

## Reproduction

Run on Linux with procfs and the Rust toolchain on PATH. Start from this report branch. The detached checkouts keep the PR code separate from the report. These commands pin the tested revisions even if the upstream branches advance. Use a fresh directory for each run.

```bash
set -eu
unset BASH_ENV WINUXSH_ROOT
unset -f rm rmdir unlink || :
p=$PWD/cloud-reports/verify-pr5415
r=$PWD/target/issue-suites/results/verify5415-repro
mkdir -p "$r"
git fetch origin pull/5415/head
git worktree add --detach "$r/main-src" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$r/head-src" 8e1f68194ff0cfe4323e583d80bc65310e4e190f
for rev in main head; do
  (
    cd "$r/$rev-src"
    out="$r/$rev"
    mkdir -p "$out"
    cargo build --locked --release --bin rubash
    target/release/rubash --version
    python3 "$p/tap.py" > "$out/tap.jsonl"
    bash "$p/run.sh" "$out/checks" checks
    bash "$p/pin.sh" "$out/default"
    bash "$p/run.sh" "$out/full" full
    bash "$p/run.sh" "$out/inherited" inherited
  )
done
python3 "$p/compare.py" "$r"
sha256sum "$r"/{main,head}/{default,full,inherited}/ledger.tsv
```

[run.sh](verify-pr5415/run.sh) saves stdout, stderr and status separately, including expected failures. [fds.py](verify-pr5415/fds.py) emits one JSON record per probe. [pin.sh](verify-pr5415/pin.sh) builds the unchanged, self-contained Rust test with `rustc --test`, pointing `CARGO_BIN_EXE_rubash` at the release binary. It runs the native default driver once, passing through `BATS_OWN_SUITE_ARTIFACTS`. [ledger.py](verify-pr5415/ledger.py) checks the TAP plan, ID sequence, row order, names and verdicts independently of the driver's AWK. [compare.py](verify-pr5415/compare.py) checks both revisions against each other and the default pin. Inspect each `raw/*.rc` and the TSV even when the driver exits 0.

For the additional GNU control, start with the initialized `third_party/bash` submodule at `9c465866b7d849378369ef700cbe2965aa9691e3` in the report checkout.

```bash
src=$PWD/third_party/bash
mkdir -p "$r/gnu-build"
(cd "$r/gnu-build" && "$src/configure" --without-bash-malloc --disable-nls && make -j2 bash)
"$r/gnu-build/bash" --version
for mode in checks full inherited; do
  (cd "$r/head-src" && bash "$p/run.sh" "$r/gnu/$mode" "$mode" "$r/gnu-build/bash")
done
cmp "$r/gnu/full/ledger.tsv" "$r/gnu/inherited/ledger.tsv"
```
