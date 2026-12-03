# Fault-injection differential corpus (rubash#2811)

In-repo, seed-reproducible differential bench for the "environment broke"
failure shapes: failed spawns, fd-table exhaustion, EINTR storms, failed
writes, plus the real-fault faces (missing files, unwritable targets,
closed descriptors). Every case runs twice in spirit:

* **GNU side** — `scripts/faultinj-gnu-ledger.sh` runs the case through
  WSL GNU Bash 5.3.x under the *real* fault and pins the result in
  `gnu-ledger.tsv`;
* **rubash side** — `tests/issues_2800_2999/issue2811_fault_differential.rs`
  runs the same source through an in-process `Session` with the fault
  *injected* by `rubash::fault_injection` (debug/test builds only; the
  hooks are `#[inline(always)]` no-ops in release builds) and compares
  status, stdout and stderr byte for byte.

```text
cargo test --test issues_2800_2999 issue2811_fault
MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<checkout>/scripts/faultinj-gnu-ledger.sh           # regenerate
MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<checkout>/scripts/faultinj-gnu-ledger.sh --check   # ledger rot check
```

The generator needs root inside WSL (it drops to `nobody` through
`setpriv` for permission faults), `perl`, and `/dev/full`. The
`spawn-06-eagain-fork` row costs ~15 s: GNU really sleeps through its
fork retries.

## Layout

| path | role |
| --- | --- |
| `cases/<arm>-NN-<slug>.sh` | one case: `#` header block, then the body |
| `gnu-ledger.tsv` | GNU oracle, generated — never hand-edited |
| `known-divergences.tsv` | rubash outcomes known to differ, pinned exactly |

## Case format

The leading `#` lines are the header (`# key: value`); everything after
the first non-`#` line is the body. Both sides run the byte-identical
source

```sh
<prelude>; { <body>
} > out.txt 2> err.txt
```

with `$0 = fault-harness`, cwd = a fresh directory holding the case's
fixtures, and nothing else. The wrapper makes the comparison
in-process-safe and puts the same undo-save fds (10 and 11) in front of
both shells, so fd numbering and `line N` attribution line up. Output
that escapes the wrapper is refused by the generator (the in-process
side cannot observe it).

| key | meaning |
| --- | --- |
| `arm` | `real`, `spawn`, `fd`, `eintr` or `write`; the id is prefixed with it |
| `about` | what the case pins |
| `gnu-source` | the owning GNU C function(s), `file:line func` |
| `plan` | rubash injection plan (grammar below); required for injected arms |
| `seeds` | `ARM SEED...` — one `FaultPlan::seeded` run per hex seed, instead of `plan` |
| `needs` | fixtures to provision (table below) |
| `gnu-prelude` / `rubash-prelude` | side-specific code before the wrapper (one line) |
| `gnu-user` | `nobody`: GNU runs as uid/gid 65534 (real EACCES / RLIMIT_NPROC) |

### Plan grammar (`FaultPlan::parse_spec`)

```text
spawn:PROGRAM=ERRNO     every spawn of PROGRAM (file stem) fails
spawn@N=ERRNO           the Nth spawn fails
fd=N                    the engine sees RLIMIT_NOFILE soft limit N
eintr=BURST/MAX         BURST EINTRs per read/wait boundary, MAX in total
write@N[:FD]=ERRNO      the Nth write (to fd FD) fails
ERRNO                   ENOENT EACCES EAGAIN ENOSPC EPIPE EIO
```

Injected errors carry the real OS error code (Win32 equivalents on
Windows), so the engine's errno classification is exercised exactly as a
failing syscall would exercise it.

### Fixtures (`needs`)

| need | GNU side | rubash side |
| --- | --- | --- |
| `ok` | copy of `/bin/true` | copy of `cmd.exe` as `ok.exe` (run as `./ok /d /c exit 0`) / `/bin/true` |
| `noloader` | `/bin/true` with its PT_INTERP renamed: execve fails ENOENT | like `ok` + `spawn:noloader=ENOENT` |
| `noexec` | mode 0644 text file: execve fails EACCES | like `ok` + `spawn:noexec=EACCES` |
| `ro.txt` | root-owned 0644 file, case runs as `nobody` | read-only file (skipped where the host can still write it) |
| `input.txt` | `alpha\nbeta\ngamma\n` | same |
| `dir` | directory `d` | same |
| `sink` | `sink.txt -> /dev/full` | nothing: the plan fails the write |

### Arm mapping

| arm | rubash injection | GNU real fault |
| --- | --- | --- |
| real | none | the same real fault |
| spawn | `spawn:PROG=ERRNO` | loader-less ELF (ENOENT), 0644 file (EACCES), `ulimit -u 1` as nobody (fork EAGAIN) |
| fd | `fd=N` clamps the open-files limit view | `ulimit -n N` |
| eintr | EINTR bursts at read/wait boundaries | none: zread/wait_for retry, so the oracle is the fault-free run |
| write | `write@N=ERRNO` | `sink.txt -> /dev/full` (ENOSPC); a reaped `exec 3> >(:)` (EPIPE) |

## Verdicts

* no `known-divergences.tsv` row for this platform → must equal the GNU row;
* a row → must reproduce the pinned outcome exactly; the bench fails once
  it matches GNU (drop the row in the fixing change) or drifts;
* every injected case is rerun under the same plan and must give the same
  outcome and fault trace (EINTR *wait* counts are wall-clock paced and
  excluded) — the determinism record;
* every injected run must show its fault reached the engine (a hook gap
  would otherwise read as parity);
* the eintr arm also runs the fault-free control against the same row.

A failing run prints a ready-to-paste `known-divergences.tsv` row.

## Tracked divergences

See `known-divergences.tsv`; each row's `tracking` tag is explained here.

| tracking | cases | GNU | rubash |
| --- | --- | --- | --- |
| `fork-eagain-retry-abort` | spawn-06 | `fork: retry:` ×4 with 1+2+4+8 s sleeps, `fork: ...`, then `throw_to_top_level` exits a non-interactive shell with 126\|128 = 254 (jobs.c:2305-2341, sig.c:406-485) | reports `./ok: Resource temporarily unavailable`, status 126, continues |
| `epipe-sigpipe-death` | write-07 | the write raises SIGPIPE at SIG_DFL: the shell dies with 141, nothing printed | reports `echo: write error: Broken pipe`, continues |
| `dup-direction-check` | real-05 | `<&4` on a write-only fd dup2()s fine; the read then fails `read: 0: read error: Bad file descriptor` (redir.c, read.def) | refuses the dup itself: `4: Bad file descriptor` |
| `windows-eisdir-open` | real-03 (windows) | open(O_WRONLY) of a directory fails EISDIR: `d: Is a directory` | CreateFile reports ERROR_ACCESS_DENIED: `d: Permission denied`; ~100 redirect-open sites format the error, no single choke point |
| `pipeline-member-line` | spawn-05 | the forked element reports its own simple command's line (`line 1`, `line 2`) | `member_spawn_failure` (pipeline_exec.rs) prefixes with the executor's current line, inside a compound the compound's (`line 3` twice) |

All rows are pinned as observed on Windows; the other platforms run the
cases against the GNU rows until a run there says otherwise.

## Findings fixed through the bench

* **spawn arm** — the injector handed the engine errno-less errors, so an
  ENOENT exec refusal classified as 126; the arm-1 pin asserted that.
  GNU `execute_cmd.c:6143` makes ENOENT `EX_NOTFOUND` (127, "cannot
  execute: required file not found", 6193). Injected errors now carry
  the real errno; the pin is 127.
* **real arm (Windows)** — a dangling `hash -p` entry reached the
  shell-script fallback, which spawned a child shell on the missing file
  (in an embedding host: `current_exe()` itself); the child reported
  under its own `$0` with no line segment. GNU `shell_execve`
  (execute_cmd.c:6133-6153) fails ENOENT and `file_error`s the execve
  filename, 127.
* **real arm** — the slash-command execve classification
  (`slash_command_execve_error_message`) stat'ed a relative spelling
  against the process cwd, so an embedding host (or the shell after a
  `cd`) reported `./d` — a directory in the session cwd — as `No such
  file or directory`/127 instead of `Is a directory`/126. It now anchors
  at the session cwd (G-02 `anchor_at_session_cwd`).
* **write arm** — log-backed builtins (`declare`, `type`, `trap`, …)
  reported `write error` once per output chunk (`declare -p` five
  times); GNU `sh_chkwrite` (builtins/common.c:319) reports once per
  builtin and purges the rest.
