<p align="center">
  <img src="assets/rubash-lockup.svg" alt="rubash — embeddable bash-compatible engine" width="620" />
</p>

# Rubash — a Bash 5.3-compatible engine, from scratch in Rust

**A GNU Bash 5.3-compatible shell engine, written from scratch in Rust.** Embeddable as a library, native on Windows with **no POSIX emulation layer** — the engine inside [niubash](https://github.com/unixwin/niubash), and a from-scratch alternative to Git Bash / MSYS2's ported bash.

[中文](README.zh-CN.md) · [unixwin.dev](https://unixwin.dev)

[![CI](https://github.com/unixwin/rubash/actions/workflows/ci.yml/badge.svg)](https://github.com/unixwin/rubash/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/unixwin/rubash)](https://github.com/unixwin/rubash/releases)
[![Rust Version](https://img.shields.io/badge/rust-1.91+-blue)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Net code size](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/unixwin/rubash/master/docs/code-size-badge.json)](docs/code-size.md)
[![Stars](https://img.shields.io/github/stars/unixwin/rubash)](https://github.com/unixwin/rubash/stargazers)

Rubash is a from-scratch reimplementation of GNU Bash semantics in Rust — lexer, parser, expansion engine, executor, builtins — packaged as an **embeddable, headless engine**. It targets byte-level compatibility with GNU Bash 5.3.x (the vendored upstream tree is at the Bash-5.3 patch 20 level, #957) and runs natively on Windows, Linux, and macOS.

Rubash itself is not a shell product. It ships a reference CLI used by the compatibility harness and tooling; interactive shells are built *on top of* the engine: [niubash](https://github.com/unixwin/niubash) embeds Rubash for all bash semantics and owns line editing, prompt rendering, and completions itself.

| | |
| --- | --- |
| **Bash language level** | GNU Bash 5.3 semantics — including 5.3-only syntax such as no-fork command substitution `${ cmd; }` ([#195](https://github.com/unixwin/rubash/issues/195)) |
| **Compatibility** | 244/246 on our differential suite vs GNU Bash 5.3.20 · 83/83 GNU upstream suites on the true-baseline ledger ([Compatibility at a Glance](#compatibility-at-a-glance)) |
| **Platforms** | Windows (full stack, primary target) · Linux x86_64 (native, release binaries, CI lanes, upstream corpus replayed every push) · macOS aarch64 (release binaries, library tests in CI) |
| **Embedding** | Rust library + reference CLI; stable, versioned engine API since 1.5.0 ([#595](https://github.com/unixwin/rubash/issues/595)); niubash is the reference host |
| **License** | MIT |

**[Quick Start](#quick-start) · [Why Rubash](#why-rubash) · [vs Git Bash / MSYS2](#rubash-vs-git-bash--msys2) · [Compatibility](#compatibility-at-a-glance) · [Performance](#performance) · [Architecture](#architecture) · [Identity](#identity-and-compatibility-rubash154) · [Testing](#testing) · [Roadmap](#roadmap) · [Contributing](#contributing)**

## Quick Start

### Get it

Prebuilt tarballs for Linux (`x86_64-unknown-linux-gnu`) and macOS (`aarch64-apple-darwin`), with SHA256 sums, are attached to each [release](https://github.com/unixwin/rubash/releases) — the release badge at the top of this README tracks the latest one. On Windows, the engine ships inside [niubash](https://github.com/unixwin/niubash) — that is the binary to install; this repo ships no Windows binary of its own.

### Build from source

> Cross-platform: Windows is the full-stack primary target; Linux (`x86_64`) and macOS (`aarch64`) ship prebuilt release binaries and run CI test lanes (see "Platform status" under [Why Rubash](#why-rubash)).

```bash
git clone https://github.com/unixwin/rubash.git
cd rubash
cargo build
target/debug/rubash --version
```

`--version` prints the GNU-format banner plus a `build:` line naming the exact commit the binary was built from; on Windows it also carries the persona disclosure:

```text
note: native Windows build without an MSYS runtime; MSYS identifiers are a compatibility persona only (see README.md, Identity and Compatibility)
```

### Run a script

```console
$ target/debug/rubash -c 'echo hello from rubash'
hello from rubash

$ target/debug/rubash path/to/script.sh
```

### Run the compatibility suites

```sh
# GNU upstream corpus replay (the CI lane runner, Linux):
scripts/run-bash-upstream-tests.sh        # writes target/bash-upstream-tests/summary.md

# Full 83-suite true-baseline measurement (the harness behind the ledger;
# from Windows, per scripts/true-baseline.sh's own header):
MSYS_NO_PATHCONV=1 wsl bash /path/to/rubash/scripts/true-baseline.sh          # all 83 suites
MSYS_NO_PATHCONV=1 wsl bash /path/to/rubash/scripts/true-baseline.sh array    # single suite
```

### Embed the engine

Rubash is a library first — the CLI is a reference host. The crate is on [crates.io](https://crates.io/crates/rubash) (`cargo add rubash`), and the stable, semver'd Session API ([#595](https://github.com/unixwin/rubash/issues/595), design: [`docs/design/1.5.0-session-api.md`](docs/design/1.5.0-session-api.md)) is the supported embedding contract — the same one niubash consumes:

```rust
use rubash::api::{RunOptions, Session};

let mut session = Session::builder().build()?;
let outcome = session.run("echo hello from the embedded engine", &RunOptions::new())?;
assert_eq!(outcome.status, 0);
let exit_code = session.close(); // runs the EXIT trap and logout rules
```

`run` reports its outcome as a value — status, `Flow` (completed / exit-requested / errexit-break / cancelled), and value-form diagnostics — instead of process exits and global state, so a host decides what an `exit` means for its own UI.

## Why Rubash

**Measured, not claimed.** Compatibility here is three mechanical rulers, not an adjective:

- **Our own differential suite** — 246 original cases byte-compared against a locally built GNU Bash 5.3.20 (stdout, stderr, exit status): **244/246 identical**, up from 222/246 at the first audit (2026-10-22). The 2 residuals are documented platform differences.
- **GNU's own corpus** — the 83-suite upstream test corpus as the consistency yardstick; the full ledger is below.
- **The real ecosystem** — nvm, bats-core, bash-it, oh-my-bash, bash-completion, modernish, run for real. Every divergence becomes a public issue and a pinned regression test.

**Why native matters.** Git for Windows describes its own shell, verbatim, as "a BASH emulation used to run Git from the command line" — an emulation built to run Git. Its bash is a port riding on a POSIX emulation layer (`msys-2.0.dll`), and the emulation leaks: fork emulation, argument rewriting, device quirks in every script. Rubash has no such layer — one self-contained binary speaking Win32 directly.

**Paths are first-class, one dialect per child.** The MSYS model *guesses* which arguments look like paths and rewrites them; MSYS2's own documentation concedes the conversion "isn't perfect" and rewrites arguments that are not paths at all — which is why every AI agent and script ends up setting `MSYS_NO_PATHCONV=1` to stop `/flags` from becoming `C:/Program Files/Git/flags`. Rubash inverts the model with a per-child dialect contract (the same line GNU draws: `shell_execve` hands `execve` the raw word bytes and never rewrites argv):

- **POSIX-layer children** — anything resolved out of a WinuxCmd installation, or through the `winuxcmd` dispatcher — keep the shell's spellings and resolve `/tmp`, `/dev/*` and the shell tree itself. One documented exception crosses child classes: drive-form operands (`/d/...`) are translated by the engine funnel for every child ([#592](https://github.com/unixwin/rubash/issues/592)).
- **Native Windows programs** receive real Win32 spellings for classified path-shaped operands — virtual roots, `/mnt/X`, and drive forms with components such as `/d/repo` — translated whether or not the target exists yet. The documented verbatim classes cross exactly as typed: the bare `/`, drive-root forms (`/d`, `/d/`), attached values (`--opt=/d/x`), and grammar-data operands ([#748](https://github.com/unixwin/niubash/issues/748), [#779](https://github.com/unixwin/niubash/issues/779)).
- **The surface stays deliberately narrow**: quoted arguments are never rewritten, and the one device translation is the exact token `/dev/null` → `nul` ([#1506](https://github.com/unixwin/rubash/issues/1506)). Every overreach the suites ever found ([#31](https://github.com/unixwin/rubash/issues/31), [#59](https://github.com/unixwin/rubash/issues/59), [#60](https://github.com/unixwin/rubash/issues/60)) became a public issue and a regression test.
- **Emergency rollback**: the pre-Option-B translation behavior is available by exporting `__RUBASH_ARGV_DIALECT=legacy`.

The contract of record is niubash's `docs/src/windows-path-contract.md`.

**Bash 5.3, not 5.2.** Git for Windows bundles a Bash 5.2-line shell. Rubash targets 5.3 semantics — including syntax that structurally does not exist in 5.2, such as no-fork command substitution `${ cmd; }` ([#195](https://github.com/unixwin/rubash/issues/195)).

**Subshells without fork.** `( list )` and `$( )` run **in-process** — no process creation, no fork emulation — while everything a script can observe (exit codes, fd inheritance, shared file offsets, signal dispositions) behaves like GNU Bash. The three-layer design is detailed under [Architecture](#architecture).

**Embeddable by design.** Rubash is a Rust library that ships a reference CLI; niubash links it in-process for all shell semantics today, and the 1.5.0 release (see [Roadmap](#roadmap)) formalized that surface into a stable, versioned engine API.

**Platform status — cross-platform, Windows-first.** The engine's semantic model (in-process subshells, fd-table semantics, process boundaries) is deliberately platform-neutral, so the same ledger travels:

- **Windows** — the primary target and the platform with the full stack: one self-contained binary solving the classic Windows bash pain points (no POSIX emulation layer, no path-conversion heuristics, no `MSYS_NO_PATHCONV`, native Win32 paths as the currency, MSYS2-compatible identity for the bash ecosystem).
- **Linux** (`x86_64-unknown-linux-gnu`) — prebuilt tarballs ship with each release; builds and runs natively with real getrlimit/chmod/faccessat/uname(2) semantics and signal delivery. CI runs the engine's test lanes on Ubuntu (library tests, compatibility `cli_tests`, marker goldens) and replays the GNU upstream corpus on every push (the `Bash upstream test progress` job, `scripts/run-bash-upstream-tests.sh`); an earlier manual pass of the same corpus on the Linux binary scored 17/24 suites byte-identical (2026-09-27, ledger archived in #477/#581), and the remaining gap is tracked in the issue tracker.
- **macOS** (`aarch64-apple-darwin`) — prebuilt binaries ship with each release alongside the Linux tarballs; CI runs the library test suite natively on `macos-latest` alongside the cross-target check.

## Rubash vs Git Bash / MSYS2

| | **Rubash** | **Git Bash / MSYS2** |
| --- | --- | --- |
| Implementation | Bash semantics reimplemented from scratch in Rust, speaking Win32 directly | GNU Bash ported onto the `msys-2.0.dll` POSIX emulation layer |
| Bash language level | **GNU Bash 5.3** semantics — including 5.3-only syntax such as no-fork command substitution `${ cmd; }` ([#195](https://github.com/unixwin/rubash/issues/195)) | GNU Bash **5.2** (the version Git for Windows bundles) |
| Argument path handling | Deterministic per-child dialect contract — classified spellings translated per child class, documented verbatim classes cross unchanged; quoted arguments never rewritten; no guessing, no kill-switch variable | Heuristic rewriting of path-shaped arguments — its own docs concede it "isn't perfect"; `MSYS_NO_PATHCONV` / `MSYS2_ARG_CONV_EXCL` are the documented opt-outs |
| Subshells & command substitution | In-process — zero process creation | `fork()` emulation in the runtime |
| Console device redirects | Behave as in GNU Bash — the engine splits `CON` into `CONIN$`/`CONOUT$` ([#1312](https://github.com/unixwin/rubash/issues/1312), [#1314](https://github.com/unixwin/rubash/issues/1314)) | Fail outright in the MSYS layer with `Invalid argument` (project-measured) |
| Device paths to native programs | `/dev/null` in a native program's arguments is translated to `nul`, uniformly with the rest of the argv ([#1506](https://github.com/unixwin/rubash/issues/1506)) | Translated inside the emulation layer |
| Embeddability | A Rust library; hosts link the engine in-process (niubash is the reference host) | A standalone executable; no embeddable engine |

**Cygwin**, the third incumbent, defines itself by the same architecture: its site describes a DLL "which provides substantial POSIX API functionality" and states plainly that applications "must rebuild your application *from source*" to run in its world. A parallel universe, rebuilt from source, on the other side of a translation layer — rubash is a native build instead.

## The same ruler, pointed at the other claimants

The shells that call themselves bash replacements deserve the same measurement. Of the Rust-era peers, hush is a Lua-based *language* that never claimed to be a bash replacement, and Oils/OSH bills itself as an "upgrade path from bash", not a drop-in — neither claims the thing we measure. **brush** does: "Run it as your everyday shell", and its compatibility page rates itself "Production-ready for most use cases" while conceding ~125 known failures as "mostly edge cases". Measured on our 306-case differential corpus (byte-compared against GNU Bash 5.3.20), brush's shipped v0.4.0 scores **181/306**; a source build of its latest master commit re-measures at **183/306** — the same failure profile. Rubash on the same corpus: **304/306**. The *shape* of the gap matters more than the number — each item below is a concrete, reproducible failure:

<details>
<summary>Seven concrete, reproducible brush failures (click to expand)</summary>

- Its alias timing model is the reverse of GNU's: aliases expand in non-interactive shells without `expand_aliases`, take effect on the line that defines them, and expand at call time inside function bodies — 6 substantive divergences across 20 dedicated probes. Alias expansion is one of the simplest mechanisms in GNU semantics; a reversed timing model silently rewrites real `.bashrc` shapes.
- `printf x y` (a conversion-free format string) loops forever and hangs the script in the release (fixed on master).
- Job control in script mode is a façade: `wait $!` reports "not yet implemented"; 27 of 29 job cases diverge.
- Signal traps never fire; subshell EXIT traps are lost; globstar's `**` does not recurse — while its compatibility page lists globstar under "Fully Supported".
- Namerefs are half-built: `unset` of a nameref reports not-implemented, and a real ecosystem load (oh-my-bash) trips over exactly that.
- Exit codes and diagnostics are home-grown end to end (rc 99, ANSI color codes inside pipes) — programs and agents that decide from exit status and stderr get silently misled.
- Its headline platform is missing: Windows support is self-described "Preview", and the v0.4.0 release ships no Windows binary at all.

</details>

Lightweight is no excuse for missing limbs. Rubash's 391,758 net lines (tests excluded — the [`docs/code-size.md`](docs/code-size.md) caliber, 2.41× GNU Bash's 162,815) — 456,762 together with niubash's 65,004 (2026-11-20, same caliber) — are the finished price of two giant jobs: complete bash semantics re-implemented path by path without fork, and cross-platform itself. An implementation claiming the same thing at roughly a fifth of the engine mass, which then fails these foundation mechanisms, can be neither a bash replacement nor a reliable login shell.

## Compatibility at a Glance

```
GNU Bash 5.3.x test suite — 83 files, true-baseline measurement
(ledger: 2026-10-12 full re-run on master 764b9dde, host WINUXSH_ROOT
pin scrubbed — no upstream-script stubs, niu-mounted /bin/sh fixture,
per-suite TMPDIR, foreground timeout; environment-bound diffs counted
as zero after audit; earlier slice: 2026-09-25 on 71c933eb)

  PASS:            83/83 suites  ██████████████████████████████  100%
  ────────────────────────────────────────────────────────────────
  Raw:             62/83 suites byte-identical stdout on Windows —
                   literal 0-diff runs, scripts/true-baseline.sh
  Env-classified:  +20 suites differ only on environment-bound lines
                   (host-tool output, NTFS filename/attr bits, locale,
                   /dev/tty, path form, signal table, coproc reap
                   timing) — per-line attribution in the ledger below
  Clean:           82/83 suites with no rubash-caused diff after the
                   per-line environment audit
  nameref:         1 line (`declare -r RO_PID` visible after coproc) —
                   proven GNU 5.3.0's own coproc reap-timing race: GNU
                   vs itself flips 59/60↔1/60 on the harness filesystem,
                   60/60 deterministic on ext4 where its output is
                   byte-identical to rubash (stdout and stderr) —
                   docs/nameref-suite-residual-gnu-race-20261012.md
  Was 3427 on Sep 9 → −99%+ raw
```

The 2026-10-12 full re-run predates the v1.4.2 tag.

### Fully passing suites (zero diff, environment diffs excluded)

The clean set is derived from the ledger's per-suite classification, not hand-maintained: a suite lands here when every differing line is environment-attributed (per AGENTS.md, split rubash-caused vs environment-caused with the covering issue). The raw count above (62) plus the environment-classified set (20) plus nameref's proven-GNU race account for all 83.

<details>
<summary>All 82 clean suites by name (click to expand)</summary>

`alias` `appendop` `arith` `arith-for` `array` `assoc` `attr` `braces` `builtins` `case` `casemod` `complete` `comsub-eof` `comsub-posix` `comsub` `comsub2` `cond` `coproc` `cprint` `dbg-support` `dbg-support2` `dstack` `dstack2` `dynvar` `errors` `exp` `exportfunc` `extglob` `extglob2` `extglob3` `func` `getopts` `glob-bracket` `glob` `globstar` `heredoc` `herestr` `histexp` `history` `ifs-posix` `ifs` `intl` `invert` `invocation` `iquote` `jobs` `lastpipe` `mapfile` `more-exp` `new-exp` `nquote` `nquote1` `nquote2` `nquote3` `nquote4` `nquote5` `parser` `posix2` `posixexp` `posixexp2` `posixpat` `posixpipe` `precedence` `printf` `procsub` `quote` `quotearray` `read` `redir` `rhs-exp` `rsh` `set-e` `set-x` `shopt` `strip` `test` `tilde` `tilde2` `trap` `type` `varenv` `vredir`

</details>

(nameref — the 83rd suite — is accounted one block above: its single residual line is GNU Bash's own coproc reap race, proven byte-for-byte in [`docs/nameref-suite-residual-gnu-race-20261012.md`](docs/nameref-suite-residual-gnu-race-20261012.md).)

### Beyond the GNU suite — mixed evaluation suites and the real-world ecosystem

The same true-baseline method (script files, byte-level diff vs GNU 5.3.x) applied to dedicated evaluation suites and real-world corpora (full inventory + verdicts archived in issue #477):

| Surface | Result |
| --- | --- |
| **modernish** capability suite (cross-shell quirk probes) | **166/166 rc-vector identical** |
| **mvdan/sh parser corpus** | 559 snippets, parse-accept/exit parity after the operator-class fixes |
| **ble.sh** (29,601-line line-editor framework) | `bash -n` **rc=0 parity**; source mode terminates |
| **bash-completion** | 452/452 matrix; `bash -n` canary byte-identical |
| **git-completion** | 140/140 |
| **oh-my-bash** | 22 libs load, **252/252 functions** environment parity, PS1 byte-identical (5 themes) |
| **nvm.sh** (v0.40.x loader) | loads byte-clean incl. empty-`NVM_DIR` auto-use on Windows native (`$PWD` POSIX persona, #537); own test slice engine-caused failures fixed |
| **FFmpeg / OpenSSH / PHP / ltmain / cmake configure scripts** | `--help`/error-path output **byte-identical** |
| **git's own test framework** (t/test-lib.sh) | runs end-to-end under the engine |
| **GNU 83-suite on Linux native binary** | 17/24 byte-identical (2026-09-27 wt4/linuxrun lane, ledger archived in #477/#581); the corpus is now replayed in CI on every push (`Bash upstream test progress`, Ubuntu) |

Everything above is pinned as regression fixtures under [`tests/`](tests/) running in CI on every push: since [#4219](https://github.com/unixwin/rubash/pull/4219) the per-issue regression tests are consolidated into grouped integration crates, alongside `tests/regression.rs`'s GNU-golden matrices, suite-slice snapshots, and perf canaries — plus a C-source line-level audit ([`docs/SOURCE-AUDIT.md`](docs/SOURCE-AUDIT.md), 336 behaviors inventoried) that keeps finding and closing gaps before suites hit them.

## Performance

Measured, not claimed — under one protocol, published whether it flatters us or not. The reference asset is the 2026-10-25 baseline (PERF-BASELINE-2026-10-25 in the public [shellbench](https://github.com/unixwin/shellbench) repo): release builds, Linux, against a self-built GNU Bash 5.3.20; the in-repo ledger is [`docs/performance.md`](docs/performance.md) and perf canaries ride the CI regression suite.

**The honest headline.** On interpreter-bound micro-work, current release builds pay a roughly uniform **~3× floor tax** against GNU Bash 5.3.20 — arithmetic, function calls, assignment, and read loops land at 2.8–3.2× the per-op cost. It is one mechanism (dispatch cost), not hundreds of separate ones, and beating GNU across the full table is the project's stated performance goal: the hard gate for the flagship release after 1.5.0, tracked against this published baseline. The worst single shape in this baseline, `$((a[i]))` array-element arithmetic reads at ~11×, has since closed to 2.99× (2026-10-28 round, same protocol) — back at floor-tax level.

**Where the process model wins.** Workloads whose cost is process creation run the other way, because pipeline stages and command substitution execute in-process: the pipe benchmark costs **0.05×** GNU's time and the command-substitution loop **0.11×**; across the 409-case shellbench breadth table, the substitution class median is 0.538×. Breadth today, of 408 comparable cases: 53 ahead, 17 close, 338 behind — the behind set is the floor tax above, stated plainly.

**Startup — the one quotable set.** `-c 'true'`, p50 of 50 interleaved samples, release builds, Linux: **rubash 3.43 ms, GNU Bash 5.3.20 2.59 ms**. Windows startup figures are not quoted anywhere until they are re-measured on real Windows hardware under the same protocol.

## Roadmap

Both items below were designed in the open — scoped, anchored to the code, and finalized in design docs — and shipped with the **1.5** line. The 1.5.x patch releases continue the GNU-differential fix cadence on top of them: v1.5.3 alone closes another 40 oracle-verified divergences (see [`CHANGELOG.md`](CHANGELOG.md)), including the exit-path handoff of persistent process-substitution bodies to a detached child ([#4296](https://github.com/unixwin/rubash/issues/4296)) noted under [Architecture](#architecture).

- **Embeddable engine API** ([#595](https://github.com/unixwin/rubash/issues/595)): a stable, semver'd Session-level public contract — input injection, output streams, lifecycle, event callbacks, rc policy — with niubash migrating onto it as the reference host (tracked as niubash#863; the state-face migration landed first, the remaining seams follow the contract gaps it specified). Finalized design: [`docs/design/1.5.0-session-api.md`](docs/design/1.5.0-session-api.md); RFC draft v1: [`docs/design/1.5.0-workspace-and-engine-api.md`](docs/design/1.5.0-workspace-and-engine-api.md).
- **Native script debugger** ([#497](https://github.com/unixwin/rubash/issues/497)): `rubash --debug` (an interactive, gdb-grammar front end intended to replace the bashdb workflow) and `rubash --dap` (the same debug session over the Debug Adapter Protocol, for editors) as two views over one engine-owned event stream — the API's second real consumer. Finalized design: [`docs/design/debugger-full-design.md`](docs/design/debugger-full-design.md); M0 design: [`docs/design/debugger-m0.md`](docs/design/debugger-m0.md).

## Milestones

<p align="center">
  <img src="assets/milestone-timeline.svg" alt="The Climb — rubash milestone timeline: from a 3,427-line GNU-suite diff on 2026-09-09 to 83/83 upstream suites passing on 2026-10-12" width="880" />
</p>

Four and a half months from `chore: init` to a ledger that reads 83/83 against GNU's own corpus — with the ecosystem wall (bashdb, ble.sh, oh-my-bash, bash-completion, nvm, git's own `t/test-lib.sh`) pinned as CI fixtures behind it. Both core maintainers are upstream contributors to Microsoft's Coreutils-for-Windows project ([microsoft/coreutils](https://github.com/microsoft/coreutils)), vcpkg, and winget-pkgs.

## Architecture

```
src/
├── bin/             The `rubash` reference CLI
├── lexer/           Tokenizer (quoting, escaping, heredocs, continuations)
├── parser/          Recursive-descent (simple cmds, pipelines, case, arith-for, [[ ]])
├── expand/          Expansion engine (parameters, glob, braces, tilde, arith)
├── executor/        Command execution, builtins, dispatch, arrays, traps, identity
├── builtins/        62 engine builtins (declare, read, printf, kill, ...)
├── fd/              fd table and transports
├── jobs/            Job control, coprocs, process substitution
├── shell/           ShellState, subshell clone, init
└── lib.rs           Core types and error handling
```

- **Lexer**: Bash-style quoting, escaping, comments, variables, command substitution, arithmetic expansion, here-doc/here-string tokens, common redirects.
- **Parser**: Simple commands, pipelines, AND/OR lists, functions, brace/subshell groups, `if`, `for`, arithmetic `for`, `while`, `until`, `case`, `select`, `[[ ... ]]`, `coproc`, `time` prefixes.
- **Executor**: External commands, pipelines, redirects, temporary assignments, function calls, `source`/`.`, `eval`, shebangless script fallback, and the per-child argv dialect contract (shell spellings for POSIX-layer children, classified Win32 translation for native ones — [`docs/windows-path-contract.md`](docs/windows-path-contract.md)).
- **Expansion**: Variables, positional parameters, indexed and associative arrays, command substitution, arithmetic expansion, brace expansion, tilde expansion, pathname globbing, `${parameter...}` operators, case/replacement transforms.
- **Builtins**: 62 engine builtins — the machine-checked list lives in [`docs/builtins.md`](docs/builtins.md) (kept in sync by a test over `src/executor/builtin_names.rs`), plus intentionally-hidden fast-path builtins (`sleep`, `dirname`, `basename`, `uname`, `arch`) that keep `type`/`compgen -b` reporting them as external, exactly like GNU.

### Subshells without fork

POSIX `fork()` has no Win32 equivalent. Emulation layers (MSYS2, Cygwin) fake it at the syscall level — expensive, fragile, and the source of their best-known quirks. Rubash reproduces fork's *semantics* instead, at three layers:

1. **In-process subshells.** `( list )` and `$( )` never spawn a process. `ShellState::clone` produces the child's variables, aliases, functions, traps, and history — the memory side of a fork — and the copy is discarded when the subshell ends.
2. **A real-handle fd table with POSIX `dup` semantics.** Slots hold raw Windows `HANDLE`s, and `DuplicateHandle` duplicates share the same kernel file object — therefore the same file offset. That is exactly POSIX "dup shares the open file description", verified empirically in a POC before landing. `fork_table()` duplicates the whole table handle-by-handle, the way `fork` copies the fd table but not the file objects.
3. **Real processes only at true process boundaries.** External commands and pipeline members run via `CreateProcess` + `os_pipe` (native `fork`/`exec` on Unix); background jobs and coprocs get their own processes, with job control on Job Objects and SIGCONT via `ResumeThread` on Windows.

The result: subshells and command substitutions pay zero process-creation cost, while everything a script can observe — exit codes, fd inheritance, shared offsets, signal dispositions — behaves like GNU Bash. One boundary is deliberate: at exit, a persistent process-substitution body is handed to a detached child ([#4296](https://github.com/unixwin/rubash/issues/4296), since 1.5.3) so a still-running substitution can never block the shell's exit path — GNU exits in about 10 ms on the same shape, and so does rubash.

## Identity and Compatibility (rubash#154)

The engine presents a **selectable platform identity** instead of outsourcing it to whatever `uname.exe` happens to sit on PATH. `uname` and `arch` are engine builtins (full option parsing, coreutils/MSYS2 output shapes), and `OSTYPE`/`MACHTYPE`/`HOSTTYPE` follow the same persona. Ecosystem scripts that branch on `case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*)` or on `$OSTYPE` take their best-tested path instead of exiting — the identity exists because real scripts (bash-completion among them) refuse to run under an identity they don't recognize.

- **Default persona: MSYS2-compatible** (Windows default; disclosed everywhere — this is a compatibility mask, not a claim of being an MSYS2 port. Non-Windows builds always report the honest-native identity — the MSYS persona exists to keep Windows inside the MSYS/Cygwin script ecosystem and is unreachable elsewhere):
  - `uname -s` → `MSYS_NT-<ver>` — or `MINGW64_NT-` / `UCRT64_NT-` / `CLANG64_NT-` … when `MSYSTEM` is set, mapping the value the same way the MSYS2 runtime does;
  - `uname -m` / `arch` → `x86_64` / `aarch64` (build arch);
  - `uname -r` → the Windows version string (`10.0-19044`, same string that finishes `uname -s`);
  - `uname -o` → `Msys`; `uname -a` → `sysname nodename release version machine Msys` (the Git Bash shape);
  - `OSTYPE=msys`, `MACHTYPE=<arch>-pc-msys` (bound `set_if_not`-style, as GNU variables.c:723-725 does — an inherited value wins).
- **`RUBASH_IDENTITY=native` switches to the honest-native persona**: `uname -s` → `Windows_NT` (the native `%OS%` value), `uname -o` → `Windows`, `OSTYPE=windows`, `MACHTYPE=<arch>-pc-windows`. Tests and native-first users select this; unset the variable (or set any other value) to return to the default.

**Disclosure surfaces** (the persona must never be silent):

- `rubash --help` prints an Identity section (current persona + how to switch);
- `rubash --identity` prints the persona and every effective value (`uname -s/-m/-r/-o`, `arch`, `OSTYPE`, `MACHTYPE`), as captured on a Windows build:

  ```console
  $ rubash --identity
  identity:    msys (default; MSYS2-compatible)
  uname -s:    MSYS_NT-10.0-19045
  uname -m:    x86_64
  arch:        x86_64
  uname -r:    10.0-19045
  uname -o:    Msys
  OSTYPE:      msys
  MACHTYPE:    x86_64-pc-msys
  switch:     export RUBASH_IDENTITY=native (native) / unset it (msys default)
  ```
- this README section and the repo-root `SKILL.md` disclosure section (so AI agents consuming the repo also know the persona semantics).

`uname`/`arch` are *hidden* fast-path builtins (like `sleep`/`dirname`): `type`/`enable`/`compgen -b` keep reporting them as external commands, and they work even when PATH carries no `uname.exe` at all.

## Testing

```bash
# Unit + integration tests (see tests/ — grouped integration crates plus fixtures)
cargo test --lib
cargo test --test cli_tests

# Regression suite: GNU goldens, ecosystem snapshots, perf canaries
cargo test --test regression

# bashdb compatibility
cargo test --test cli_tests bashdb_compat -- --nocapture

# Source expansion
cargo test --test cli_tests source_expands -- --nocapture

# Console-less session gate (single hidden console, zero visible windows)
cargo test --test console_window_gate
```

The engine also runs the [bashdb](https://github.com/Trepan-Debuggers/bashdb) core debugger loop (list, step, next, where, continue, quit) end-to-end.

Compatibility is defended four ways, all of them mechanical:

- **GNU's own corpus** — the 83-suite upstream test suite, replayed in CI on every push and re-measured in full on the ledger cadence above.
- **An independent differential suite** — 246 hand-written cases run against a locally built GNU Bash 5.3.20 oracle, comparing stdout, stderr, and exit code byte-for-byte: **244/246** on current master (222/246 at the first audit, 2026-10-22; residuals tracked as issues).
- **The regression matrix** — every fixed issue lands with a regression test in `tests/` named for its issue, asserting the GNU behavior, in the same change as the fix. Fixes without a pinned test do not count as done.
- **Ecosystem fixtures** — the real-world corpora in the table above (oh-my-bash, bash-completion, nvm, git's test framework, …) pinned as CI fixtures, so a semantic change that breaks the ecosystem fails the build, not a user.

## Documentation

- GitHub issue tracker — **single source of truth** for Rubash ↔ GNU Bash compatibility status (snapshot ledgers archived 2026-10-10 in issue #477)
- [`docs/PROVENANCE.md`](docs/PROVENANCE.md) — provenance statement: what Rubash is relative to GNU Bash, and contributor methodology rules
- [`docs/builtins.md`](docs/builtins.md) — builtin inventory and dispatch model
- [`docs/bashdb-debugging-rubash.md`](docs/bashdb-debugging-rubash.md) — bashdb fixture setup and smoke test
- [`docs/bash-upstream-tests.md`](docs/bash-upstream-tests.md) — how to run GNU Bash upstream tests

## Development Principles

- Fix by root cause subsystem, not by individual expected-output lines.
- Keep bashdb external and clean; temporary instrumentation is for diagnosis only.
- Every failing bashdb command is an opportunity to find and fix a Rubash compatibility gap.
- Compatibility baseline is GNU Bash 5.3.x — the vendored upstream tree (`third_party/bash`) is at the Bash-5.3 patch 20 level (#957), with local and WSL GNU 5.3.20 baselines as differential oracles (#978).

## Provenance

Rubash is a **from-scratch rewrite of GNU Bash semantics in Rust** — not a port or translation of the GNU Bash C code. No GNU Bash source is compiled into, linked with, or copied into Rubash's own code. Compatibility is defined against the *observable behavior* of GNU Bash 5.3.x and verified by black-box differential testing. The vendored GNU Bash source lives in the separate `third_party/bash` submodule under its original GPL-3.0-or-later license and serves only as a semantic reference and test oracle. Full statement and contributor rules in [`docs/PROVENANCE.md`](docs/PROVENANCE.md).

## License

MIT — see [`LICENSE`](LICENSE).

## Contributing

Issues, compatibility reproductions, focused regression tests, and implementation patches welcome. Read [`AGENTS.md`](AGENTS.md) before compatibility work.

## Code size

Two calibers, kept apart on purpose:

- **Net caliber** — non-blank lines with test code excluded; this is the figure compared against GNU Bash (whose tree nets 162,815). It is maintained in [`docs/code-size.md`](docs/code-size.md) and shown in the badge at the top of this README.
- **Gross caliber** — the table below: [tokei](https://github.com/XAMPPRocky/tokei) over the whole tree, tests included, refreshed weekly by the readme-stats workflow.

<!-- AUTO:CODE-SIZE:START -->
| Language | Files | Code lines |
|---|---:|---:|
| Rust | 2220 | 590,086 |
| Shell | 1215 | 93,794 |
| Python | 27 | 8,400 |
| JSON | 4 | 3,282 |
| BASH | 1 | 1,283 |
| Perl | 1 | 1,140 |
| C | 5 | 223 |
| SVG | 6 | 189 |
| TOML | 1 | 50 |
| **Total** | **3480** | **698,447** |
<!-- AUTO:CODE-SIZE:END -->

## Maintainers

| Maintainer | Role |
|---|---|
| [@caomengxuan666](https://github.com/caomengxuan666) | Creator and core maintainer |
| [@arookieofc](https://github.com/arookieofc) | Core maintainer |

Everyone who has landed code is listed under [Contributors](#contributors).

## Contributors

<!-- ALL-CONTRIBUTORS-BADGE:START - Do not remove or modify this section -->
[![All Contributors](https://img.shields.io/badge/all_contributors-29-orange.svg?style=flat-square)](#contributors)
<!-- ALL-CONTRIBUTORS-BADGE:END -->

Thanks to everyone who has contributed code, compatibility reproductions, and fixes ([emoji key](https://allcontributors.org/docs/en/emoji-key)):

<p align="center">
  <a href="https://github.com/unixwin/rubash/graphs/contributors"><img src="https://contrib.rocks/image?repo=unixwin/rubash&max=100&columns=16" alt="Contributors" /></a>
</p>

<details>
<summary>Full list with contribution types (incl. issue reporters)</summary>

<!-- ALL-CONTRIBUTORS-LIST:START - Do not remove or modify this section -->
<!-- prettier-ignore-start -->
<!-- markdownlint-disable -->
<table>
  <tbody>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/caomengxuan666"><img src="https://avatars.githubusercontent.com/u/114896873?v=4&size=100" width="100px" height="100px" alt="caomengxuan666"/><br /><sub><b>caomengxuan666</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=caomengxuan666" title="Code">💻</a> <a href="#maintenance-caomengxuan666" title="Maintenance">🚧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/arookieofc"><img src="https://avatars.githubusercontent.com/u/186315048?v=4&size=100" width="100px" height="100px" alt="arookieofc"/><br /><sub><b>arookieofc</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=arookieofc" title="Code">💻</a> <a href="#maintenance-arookieofc" title="Maintenance">🚧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/apps/devin-ai-integration"><img src="https://avatars.githubusercontent.com/u/158243242?v=4&size=100" width="100px" height="100px" alt="devin-ai-integration[bot]"/><br /><sub><b>devin-ai-integration[bot]</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=devin-ai-integration[bot]" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/daiaji"><img src="https://avatars.githubusercontent.com/u/25875791?v=4&size=100" width="100px" height="100px" alt="daiaji"/><br /><sub><b>daiaji</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=daiaji" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Catapult291"><img src="https://avatars.githubusercontent.com/u/200960228?v=4&size=100" width="100px" height="100px" alt="Catapult291"/><br /><sub><b>Catapult291</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=Catapult291" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/cognition-team"><img src="https://avatars.githubusercontent.com/u/167951170?v=4&size=100" width="100px" height="100px" alt="cognition-team"/><br /><sub><b>cognition-team</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=cognition-team" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/SpookyWaste"><img src="https://avatars.githubusercontent.com/u/17810462?v=4&size=100" width="100px" height="100px" alt="SpookyWaste"/><br /><sub><b>SpookyWaste</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=SpookyWaste" title="Code">💻</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/SuperYogurt"><img src="https://avatars.githubusercontent.com/u/43920641?v=4&size=100" width="100px" height="100px" alt="SuperYogurt"/><br /><sub><b>SuperYogurt</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=SuperYogurt" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/jhermelink"><img src="https://avatars.githubusercontent.com/u/32125320?v=4&size=100" width="100px" height="100px" alt="jhermelink"/><br /><sub><b>jhermelink</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=jhermelink" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/iwantobelieve"><img src="https://avatars.githubusercontent.com/u/206045291?v=4&size=100" width="100px" height="100px" alt="iwantobelieve"/><br /><sub><b>iwantobelieve</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=iwantobelieve" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Muse-Spark"><img src="https://avatars.githubusercontent.com/u/72873513?v=4&size=100" width="100px" height="100px" alt="Muse-Spark"/><br /><sub><b>Muse-Spark</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=Muse-Spark" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Uarz"><img src="https://avatars.githubusercontent.com/u/149165079?v=4&size=100" width="100px" height="100px" alt="Uarz"/><br /><sub><b>Uarz</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=Uarz" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/bbvdf"><img src="https://avatars.githubusercontent.com/u/5507755?v=4&size=100" width="100px" height="100px" alt="bbvdf"/><br /><sub><b>bbvdf</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=bbvdf" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/deepperf"><img src="https://avatars.githubusercontent.com/u/46986112?v=4&size=100" width="100px" height="100px" alt="deepperf"/><br /><sub><b>deepperf</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=deepperf" title="Code">💻</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/audit-bot"><img src="https://avatars.githubusercontent.com/u/72415544?v=4&size=100" width="100px" height="100px" alt="audit-bot"/><br /><sub><b>audit-bot</b></sub></a><br /><a href="#tool-audit-bot" title="Tools">🔧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/claude"><img src="https://avatars.githubusercontent.com/u/81847?v=4&size=100" width="100px" height="100px" alt="claude"/><br /><sub><b>claude</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=claude" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/apps/github-actions"><img src="https://avatars.githubusercontent.com/u/41898282?v=4&size=100" width="100px" height="100px" alt="github-actions[bot]"/><br /><sub><b>github-actions[bot]</b></sub></a><br /><a href="#tool-github-actions[bot]" title="Tools">🔧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/arookieofc-ai"><img src="https://avatars.githubusercontent.com/u/282213208?v=4&size=100" width="100px" height="100px" alt="arookieofc-ai"/><br /><sub><b>arookieofc-ai</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=arookieofc-ai" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/dingyi580"><img src="https://avatars.githubusercontent.com/u/63770542?v=4&size=100" width="100px" height="100px" alt="dingyi580"/><br /><sub><b>dingyi580</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=dingyi580" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/ShiomiHC"><img src="https://avatars.githubusercontent.com/u/136112345?v=4&size=100" width="100px" height="100px" alt="shiomi"/><br /><sub><b>shiomi</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AShiomiHC" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/xuangeyouneihan"><img src="https://avatars.githubusercontent.com/u/50788434?v=4&size=100" width="100px" height="100px" alt="轩哥有内涵"/><br /><sub><b>轩哥有内涵</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3Axuangeyouneihan" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/codex"><img src="https://avatars.githubusercontent.com/u/267193182?v=4&size=100" width="100px" height="100px" alt="Codex"/><br /><sub><b>Codex</b></sub></a><br /><a href="https://github.com/unixwin/rubash/commits?author=codex" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/QZLin"><img src="https://avatars.githubusercontent.com/u/38138000?v=4&size=100" width="100px" height="100px" alt="Q.Z.Lin"/><br /><sub><b>Q.Z.Lin</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AQZLin" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/FanetheDivine"><img src="https://avatars.githubusercontent.com/u/141594291?v=4&size=100" width="100px" height="100px" alt="Fane"/><br /><sub><b>Fane</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AFanetheDivine" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/KagaJiankui"><img src="https://avatars.githubusercontent.com/u/58453886?v=4&size=100" width="100px" height="100px" alt="Falken Sakurai"/><br /><sub><b>Falken Sakurai</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AKagaJiankui" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Zniece"><img src="https://avatars.githubusercontent.com/u/193718422?v=4&size=100" width="100px" height="100px" alt="Znie"/><br /><sub><b>Znie</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AZniece" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Azathothas"><img src="https://avatars.githubusercontent.com/u/58171889?v=4&size=100" width="100px" height="100px" alt="Ajam"/><br /><sub><b>Ajam</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3AAzathothas" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/leeefun"><img src="https://avatars.githubusercontent.com/u/66462907?v=4&size=100" width="100px" height="100px" alt="leeefun"/><br /><sub><b>leeefun</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3Aleeefun" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/lanbg1996"><img src="https://avatars.githubusercontent.com/u/291953475?v=4&size=100" width="100px" height="100px" alt="lanbg1996"/><br /><sub><b>lanbg1996</b></sub></a><br /><a href="https://github.com/unixwin/rubash/issues?q=author%3Alanbg1996" title="Bug reports">🐛</a></td>
    </tr>
  </tbody>
</table>

<!-- markdownlint-restore -->
<!-- prettier-ignore-end -->

<!-- ALL-CONTRIBUTORS-LIST:END -->

</details>
Commit counts for everyone who has landed code (bots excluded), refreshed weekly by the readme-stats workflow:

<!-- AUTO:CONTRIBUTORS:START -->
| Contributor | Commits |
|---|---:|
| [@caomengxuan666](https://github.com/caomengxuan666) | 5,053 |
| [@arookieofc](https://github.com/arookieofc) | 1,636 |
| [@arookieofc-ai](https://github.com/arookieofc-ai) | 26 |
| [@Uarz](https://github.com/Uarz) | 25 |
| [@Catapult291](https://github.com/Catapult291) | 9 |
| [@daiaji](https://github.com/daiaji) | 9 |
| [@cognition-team](https://github.com/cognition-team) | 6 |
| [@SuperYogurt](https://github.com/SuperYogurt) | 4 |
| [@jhermelink](https://github.com/jhermelink) | 3 |
| [@iwantobelieve](https://github.com/iwantobelieve) | 2 |
| [@bbvdf](https://github.com/bbvdf) | 1 |
<!-- AUTO:CONTRIBUTORS:END -->


## Acknowledgements

- GNU Bash team — the reference implementation whose observable behavior defines our compatibility target
- Trepan-Debuggers/bashdb — external debugger and compatibility stress test
- Rust community — language and tooling

---

Rubash is the engine inside [niubash](https://github.com/unixwin/niubash). If you build on it, [star the repo](https://github.com/unixwin/rubash/stargazers); the most valuable contributions are compatibility reproductions — see [Contributing](#contributing).

*Last updated: 2026-12-02*
