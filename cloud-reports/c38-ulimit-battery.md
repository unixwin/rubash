# C38 · `ulimit` and resource limits

**232 probes · 216 MATCH · 16 DIFFERENCE**

**UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)** · `/usr/bin/bash`

Rubash was built at [`305f14c0d`](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2) from `main`. These are local observations against the system shell. They do not establish compatibility with the project's WSL reference or identify which implementation should change.

## Results

| Family | Coverage | Probes | MATCH | DIFFERENCE | Dossiers |
| --- | --- | ---: | ---: | ---: | --- |
| [`view`](#view) | Single, multiple and all limits, modes, help | 24 | 23 | 1 | [D16](#d16) |
| [`soft`](#soft) | Soft updates, unchanged hard values, restoration | 24 | 24 | 0 | — |
| [`pair`](#pair) | Hard and soft transitions, keywords, ordering, POSIX units | 27 | 27 | 0 | — |
| [`denied`](#denied) | Per-resource errors, denied raises and recovery | 29 | 29 | 0 | — |
| [`child`](#child) | Inheritance, nesting, pipelines and kernel enforcement | 28 | 28 | 0 | — |
| [`range`](#range) | `prlimit` ranges, odd byte counts and rounding | 14 | 14 | 0 | — |
| [`edge`](#edge) | Zero, infinity, scaling and integer boundaries | 20 | 17 | 3 | [D01](#d01) [D02](#d02) [D03](#d03) |
| [`flag`](#flag) | Unsupported resource letters and option parsing | 18 | 17 | 1 | [D04](#d04) |
| [`value`](#value) | Empty, malformed, signed and nondecimal operands | 31 | 30 | 1 | [D15](#d15) |
| [`scope`](#scope) | Subshells, substitutions, pipelines and builtin dispatch | 17 | 7 | 10 | [D05](#d05) [D06](#d06) [D07](#d07) [D08](#d08) [D09](#d09) [D10](#d10) [D11](#d11) [D12](#d12) [D13](#d13) [D14](#d14) |
| **Total** | | **232** | **216** | **16** | |

**13** probes differed on stdout, **6** on stderr and **3** on exit status. These counts overlap. Checking only the exit status would have missed **13** differences.

- The largest group was execution scope. Four probes reported `Invalid argument` in Rubash for a soft `unlimited` request under a finite hard limit. Six more showed an interaction between `-R` (real-time timeout) and `-r` (real-time priority). In [D12](#d12) the effect reached a separate `prlimit` process.
- The three decimal overflow cases completed successfully in both shells but produced different readbacks. A multibyte option, an empty operand and the help text account for the remaining differences.
- The two enforcement checks matched. In `child-26` the child duplicated descriptor `36` and received errno `9` at `37`. In `child-27` the write stopped at `2048` bytes and the next byte produced errno `27`. Both probes used actual system calls.

## Measurement and replay

- The [original scripts](c38-ulimit-battery/probes/) were written for this run without importing a published corpus. The [reductions](c38-ulimit-battery/minimized/) are a separate set and do not contribute to the totals.
- The tested executable was `target/debug/rubash`, built with `cargo build --locked --offline --bin rubash`. Its version banner read `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` and `build: 305f14c0d (debug)`. The tested source commit was `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
- The host ran Linux `6.18.64` with effective UID `1000` and `prlimit from util-linux 2.41.5`. Each shell inherited the limits below. The values, permissions and diagnostics may depend on the host.
- The [runner](c38-ulimit-battery/replay.py) copied the same LF-terminated bytes to `probe.sh` in a fresh temporary directory for each invocation. It ran each executable directly with the argument `probe.sh`, stdin from `/dev/null` and separate stdout and stderr pipes. The complete input environment was `LC_ALL=C`, `PATH=/usr/bin:/bin` and `HOME=.`.
- MATCH requires equality of the complete stdout and stderr byte strings and the numeric process exit status. No stream merging, newline conversion, trimming, path substitution or error filtering was applied. A matching nonzero exit counts as MATCH. All runs finished within the runner's five-second per-process timeout.
- The runner collected the originals three times and the reductions twice. Each repeated observation reproduced both streams and the exit status exactly.

<details>
<summary>Inherited limits from the runner's /proc/self/limits</summary>

```text
Limit                     Soft Limit           Hard Limit           Units
Max cpu time              unlimited            unlimited            seconds
Max file size             unlimited            unlimited            bytes
Max data size             unlimited            unlimited            bytes
Max stack size            8388608              unlimited            bytes
Max core file size        0                    unlimited            bytes
Max resident set          unlimited            unlimited            bytes
Max processes             71955                71955                processes
Max open files            16384                16384                files
Max locked memory         8388608              8388608              bytes
Max address space         unlimited            unlimited            bytes
Max file locks            unlimited            unlimited            locks
Max pending signals       71955                71955                signals
Max msgqueue size         819200               819200               bytes
Max nice priority         0                    0
Max realtime priority     0                    0
Max realtime timeout      unlimited            unlimited            us
```

</details>

Run from the checkout root with the tested build or rebuild the binary first. Use separate shell processes. Sourcing a probe can lower the caller's own hard limits. The `range` scripts target their own test shell with `prlimit --pid "$$"`.

```sh
cargo build --locked --bin rubash
mkdir -p target/issue-suites/results/c38
/usr/bin/python3 cloud-reports/c38-ulimit-battery/replay.py > target/issue-suites/results/c38/replay.jsonl
```

The first JSON line records the environment and version. Each following line records one script, its verdict and both observations. To recover the bytes of either stream, parse its JSON string and encode it with Latin-1. For a single repro, copy the linked file to `probe.sh` and use the same invocation and environment as the runner. The filename is part of several diagnostics.

## Difference dossiers

**UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**

Each entry links the original and the [minimized file](c38-ulimit-battery/minimized/). The displayed one-line script includes a final LF in the file. The output blocks are Python literals in **(stdout bytes, stderr bytes, exit status)** order. Adjacent byte strings inside parentheses concatenate with no separator. `b''` is empty, `\n` is one LF and `\xNN` is one byte.

For each difference I removed unrelated setup, reads and wrappers, then shortened flags and operands while retaining the triggering behavior and its relevant execution context. I reran the reductions and tested further character, word and context deletions. A syntax error or a different resource failure did not qualify. The reductions are local minima under these checks. Combining a write and read in one `ulimit` call adds a resource label, and removing a final command can expose a previously masked status. Both sets of bytes are shown below.

### D01

**File locks at the first value above the unsigned 64-bit maximum**

[`edge-05-past-u64.sh`](c38-ulimit-battery/probes/edge-05-past-u64.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/edge-05-past-u64.sh)

Reading the lock limit after the decimal assignment gave `unlimited` in Rubash and `0` in the system shell. The reduction attaches the value to `-x` and reads it in the same call.

```sh
ulimit -x18446744073709551616 -x
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'unlimited\n',
    b'',
    0,
)
original_system = (
    b'0\n',
    b'',
    0,
)
minimized_rubash = (
    b'file locks                          (-x) unlimited\n',
    b'',
    0,
)
minimized_system = (
    b'file locks                          (-x) 0\n',
    b'',
    0,
)
```

### D02

**File locks with a long decimal operand**

[`edge-06-very-long.sh`](c38-ulimit-battery/probes/edge-06-very-long.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/edge-06-very-long.sh)

The original long input produced `unlimited` and `39`. The shorter decimal is the first value above the unsigned 64-bit range with the same remainder of `39`. It preserved both readback values.

```sh
ulimit -x18446744073709551655 -x
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'unlimited\n',
    b'',
    0,
)
original_system = (
    b'39\n',
    b'',
    0,
)
minimized_rubash = (
    b'file locks                          (-x) unlimited\n',
    b'',
    0,
)
minimized_system = (
    b'file locks                          (-x) 39\n',
    b'',
    0,
)
```

### D03

**Soft open-file limit with an overflowing operand**

[`edge-13-nofile-overflow.sh`](c38-ulimit-battery/probes/edge-13-nofile-overflow.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/edge-13-nofile-overflow.sh)

Rubash read back the inherited ceiling of `16384`. The system shell read back `1`. Removing `-S` changes the Rubash result to a failed hard-limit raise, so the soft flag is retained.

```sh
ulimit -Sn18446744073709551617 -n
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'16384\n',
    b'',
    0,
)
original_system = (
    b'1\n',
    b'',
    0,
)
minimized_rubash = (
    b'open files                          (-n) 16384\n',
    b'',
    0,
)
minimized_system = (
    b'open files                          (-n) 1\n',
    b'',
    0,
)
```

### D04

**Multibyte invalid option**

[`flag-16-utf8.sh`](c38-ulimit-battery/probes/flag-16-utf8.sh) · DIFFERENCE on stderr · [Minimized script](c38-ulimit-battery/minimized/flag-16-utf8.sh)

With `LC_ALL=C`, Rubash included both UTF-8 bytes `c3 a9` of `é` in the error. The system shell included only `c3`. The usage line and exit status matched. The original already consists of the command and a single invalid option.

```sh
ulimit -é
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = minimized_rubash = (
    b'',
    (
        b'probe.sh: line 1: ulimit: -\xc3\xa9: invalid option\n'
        b'ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]\n'
    ),
    2,
)
original_system = minimized_system = (
    b'',
    (
        b'probe.sh: line 1: ulimit: -\xc3: invalid option\n'
        b'ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]\n'
    ),
    2,
)
```

### D05

**Open files in a subshell**

[`scope-06-subshell-unlimited.sh`](c38-ulimit-battery/probes/scope-06-subshell-unlimited.sh) · DIFFERENCE on stderr, status · [Minimized script](c38-ulimit-battery/minimized/scope-06-subshell-unlimited.sh)

Rubash rejected the request with `Invalid argument` and exited with status `1`. The system shell succeeded silently. Removing the parentheses made the two observations identical.

```sh
(ulimit -Snunlimited)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: open files: cannot modify limit: Invalid argument\n',
    1,
)
original_system = (
    b'',
    b'',
    0,
)
minimized_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: open files: cannot modify limit: Invalid argument\n',
    1,
)
minimized_system = (
    b'',
    b'',
    0,
)
```

### D06

**Message queues in a command substitution**

[`scope-07-substitution-unlimited.sh`](c38-ulimit-battery/probes/scope-07-substitution-unlimited.sh) · DIFFERENCE on stdout, stderr · [Minimized script](c38-ulimit-battery/minimized/scope-07-substitution-unlimited.sh)

The original captured a failed request and an empty value in Rubash. The system shell captured a successful read of `801`. Both parents still reported `819200`. The substitution alone exposes the failing status even without the preliminary limit change.

```sh
`ulimit -Squnlimited`
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    (
        b'1/\n'
        b'819200\n'
    ),
    b'probe.sh: line 1: ulimit: POSIX message queues: cannot modify limit: Invalid argument\n',
    0,
)
original_system = (
    (
        b'0/801\n'
        b'819200\n'
    ),
    b'',
    0,
)
minimized_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: POSIX message queues: cannot modify limit: Invalid argument\n',
    1,
)
minimized_system = (
    b'',
    b'',
    0,
)
```

### D07

**Locked memory on the left of a pipeline**

[`scope-08-pipeline-unlimited.sh`](c38-ulimit-battery/probes/scope-08-pipeline-unlimited.sh) · DIFFERENCE on stdout, stderr · [Minimized script](c38-ulimit-battery/minimized/scope-08-pipeline-unlimited.sh)

The original reader received `8192` from the system shell. Rubash instead wrote a diagnostic to stderr. The reduced pipeline uses `:` as its last stage, preserving the stderr difference and the successful pipeline status.

```sh
ulimit -Slunlimited|:
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: max locked memory: cannot modify limit: Invalid argument\n',
    0,
)
original_system = (
    b'8192\n',
    b'',
    0,
)
minimized_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: max locked memory: cannot modify limit: Invalid argument\n',
    0,
)
minimized_system = (
    b'',
    b'',
    0,
)
```

### D08

**Scheduling priority with a zero hard limit**

[`scope-09-zero-hard-unlimited.sh`](c38-ulimit-battery/probes/scope-09-zero-hard-unlimited.sh) · DIFFERENCE on stdout, stderr, status · [Minimized script](c38-ulimit-battery/minimized/scope-09-zero-hard-unlimited.sh)

The system shell accepted the request and the original read back `0`. Rubash failed before the conditional read. The reduced request retains that error without the read.

```sh
(ulimit -Seunlimited)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: scheduling priority: cannot modify limit: Invalid argument\n',
    1,
)
original_system = (
    b'0\n',
    b'',
    0,
)
minimized_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: scheduling priority: cannot modify limit: Invalid argument\n',
    1,
)
minimized_system = (
    b'',
    b'',
    0,
)
```

### D09

**Real-time timeout followed by a priority read**

[`scope-10-independent-priorities.sh`](c38-ulimit-battery/probes/scope-10-independent-priorities.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-10-independent-priorities.sh)

After writing `256` to `-R` in a subshell, Rubash reported `256` for both `-r` and `-R`. The system shell kept `-r` at `0`. One nonzero digit and a single soft read suffice.

```sh
(ulimit -R1 -r)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    (
        b'256\n'
        b'256\n'
    ),
    b'',
    0,
)
original_system = (
    (
        b'0\n'
        b'256\n'
    ),
    b'',
    0,
)
minimized_rubash = (
    b'real-time priority                  (-r) 1\n',
    b'',
    0,
)
minimized_system = (
    b'real-time priority                  (-r) 0\n',
    b'',
    0,
)
```

### D10

**Hard real-time priority after a timeout write**

[`scope-11-priority-after-time.sh`](c38-ulimit-battery/probes/scope-11-priority-after-time.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-11-priority-after-time.sh)

Rubash read `321` from `-Hr` after a write to `-R`. The system shell returned `0`. The reduced hard-mode call writes the existing hard timeout back and then reads the hard priority. Dropping `-H` changes the observation to a soft read, covered in [D09](#d09).

```sh
(ulimit -HRhard -r)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'321\n',
    b'',
    0,
)
original_system = (
    b'0\n',
    b'',
    0,
)
minimized_rubash = (
    b'real-time priority                  (-r) unlimited\n',
    b'',
    0,
)
minimized_system = (
    b'real-time priority                  (-r) 0\n',
    b'',
    0,
)
```

### D11

**Real-time priority followed by a timeout read**

[`scope-12-time-after-priority.sh`](c38-ulimit-battery/probes/scope-12-time-after-priority.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-12-time-after-priority.sh)

Setting priority to its existing value of `0` also made the timeout read as `0` in Rubash. The system shell continued to report `unlimited`. Removing the subshell eliminated the difference.

```sh
(ulimit -r0 -R)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'0\n',
    b'',
    0,
)
original_system = (
    b'unlimited\n',
    b'',
    0,
)
minimized_rubash = (
    b'real-time non-blocking time  (microseconds, -R) 0\n',
    b'',
    0,
)
minimized_system = (
    b'real-time non-blocking time  (microseconds, -R) unlimited\n',
    b'',
    0,
)
```

### D12

**Real-time timeout inherited by an external child**

[`scope-14-time-child.sh`](c38-ulimit-battery/probes/scope-14-time-child.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-14-time-child.sh)

The original `prlimit` child saw a soft and hard timeout of `0 0` under Rubash and `unlimited unlimited` under the system shell after a priority write. Removing the display options leaves the `RTTIME` row of the complete table as the witness.

```sh
(ulimit -r0;prlimit)
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'0 0\n',
    b'',
    0,
)
original_system = (
    b'unlimited unlimited\n',
    b'',
    0,
)
minimized_rubash = (
    (
        b'RESOURCE   DESCRIPTION                             SOFT      HARD UNITS\n'
        b'AS         address space limit                unlimited unlimited bytes\n'
        b'CORE       max core file size                         0 unlimited bytes\n'
        b'CPU        CPU time                           unlimited unlimited seconds\n'
        b'DATA       max data size                      unlimited unlimited bytes\n'
        b'FSIZE      max file size                      unlimited unlimited bytes\n'
        b'LOCKS      max number of file locks held      unlimited unlimited locks\n'
        b'MEMLOCK    max locked-in-memory address space   8388608   8388608 bytes\n'
        b'MSGQUEUE   max bytes in POSIX mqueues            819200    819200 bytes\n'
        b'NICE       max nice prio allowed to raise             0         0 \n'
        b'NOFILE     max number of open files               16384     16384 files\n'
        b'NPROC      max number of processes                71955     71955 processes\n'
        b'RSS        max resident set size              unlimited unlimited bytes\n'
        b'RTPRIO     max real-time priority                     0         0 \n'
        b'RTTIME     timeout for real-time tasks                0         0 microsecs\n'
        b'SIGPENDING max number of pending signals          71955     71955 signals\n'
        b'STACK      max stack size                       8388608 unlimited bytes\n'
    ),
    b'',
    0,
)
minimized_system = (
    (
        b'RESOURCE   DESCRIPTION                             SOFT      HARD UNITS\n'
        b'AS         address space limit                unlimited unlimited bytes\n'
        b'CORE       max core file size                         0 unlimited bytes\n'
        b'CPU        CPU time                           unlimited unlimited seconds\n'
        b'DATA       max data size                      unlimited unlimited bytes\n'
        b'FSIZE      max file size                      unlimited unlimited bytes\n'
        b'LOCKS      max number of file locks held      unlimited unlimited locks\n'
        b'MEMLOCK    max locked-in-memory address space   8388608   8388608 bytes\n'
        b'MSGQUEUE   max bytes in POSIX mqueues            819200    819200 bytes\n'
        b'NICE       max nice prio allowed to raise             0         0 \n'
        b'NOFILE     max number of open files               16384     16384 files\n'
        b'NPROC      max number of processes                71955     71955 processes\n'
        b'RSS        max resident set size              unlimited unlimited bytes\n'
        b'RTPRIO     max real-time priority                     0         0 \n'
        b'RTTIME     timeout for real-time tasks        unlimited unlimited microsecs\n'
        b'SIGPENDING max number of pending signals          71955     71955 signals\n'
        b'STACK      max stack size                       8388608 unlimited bytes\n'
    ),
    b'',
    0,
)
```

### D13

**Real-time timeout inside a command substitution**

[`scope-15-time-and-priority.sh`](c38-ulimit-battery/probes/scope-15-time-and-priority.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-15-time-and-priority.sh)

The original substitution read `0` in Rubash and `701` in the system shell after setting the timeout and then writing priority. Even without the initial timeout write the priority write changes the timeout in Rubash. The reduced substitution displays the inherited timeout on the system side.

```sh
echo `ulimit -r0 -R`
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'0\n',
    b'',
    0,
)
original_system = (
    b'701\n',
    b'',
    0,
)
minimized_rubash = (
    b'real-time non-blocking time (microseconds, -R) 0\n',
    b'',
    0,
)
minimized_system = (
    b'real-time non-blocking time (microseconds, -R) unlimited\n',
    b'',
    0,
)
```

### D14

**Real-time priority on the left of a pipeline**

[`scope-16-pipeline-priority.sh`](c38-ulimit-battery/probes/scope-16-pipeline-priority.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/scope-16-pipeline-priority.sh)

Rubash printed the assigned timeout as the priority. The system shell retained `0`. The original parents both reported `unlimited` for the timeout. The shorter pipeline keeps the write and priority read together.

```sh
ulimit -R1 -r|cat
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    (
        b'38\n'
        b'unlimited\n'
    ),
    b'',
    0,
)
original_system = (
    (
        b'0\n'
        b'unlimited\n'
    ),
    b'',
    0,
)
minimized_rubash = (
    b'real-time priority                  (-r) 1\n',
    b'',
    0,
)
minimized_system = (
    b'real-time priority                  (-r) 0\n',
    b'',
    0,
)
```

### D15

**Empty limit operand**

[`value-01-empty.sh`](c38-ulimit-battery/probes/value-01-empty.sh) · DIFFERENCE on stderr, status · [Minimized script](c38-ulimit-battery/minimized/value-01-empty.sh)

Rubash rejected the empty word with `invalid number` and status `1`. The system shell succeeded silently. The resource selector can be dropped without changing either observation.

```sh
ulimit ''
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: : invalid number\n',
    1,
)
original_system = (
    b'',
    b'',
    0,
)
minimized_rubash = (
    b'',
    b'probe.sh: line 1: ulimit: : invalid number\n',
    1,
)
minimized_system = (
    b'',
    b'',
    0,
)
```

### D16

**Builtin help text**

[`view-19-builtin-help.sh`](c38-ulimit-battery/probes/view-19-builtin-help.sh) · DIFFERENCE on stdout · [Minimized script](c38-ulimit-battery/minimized/view-19-builtin-help.sh)

Both commands returned status `2` with empty stderr. Rubash listed additional unit exceptions and a POSIX-mode paragraph. The single help option is already minimal. This is a version-sensitive text difference.

```sh
ulimit --help
```

```python
# UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
# (stdout, stderr, exit status)
original_rubash = minimized_rubash = (
    (
        b'ulimit: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]\n'
        b'    Modify shell resource limits.\n'
        b'    \n'
        b'    Provides control over the resources available to the shell and processes\n'
        b'    it creates, on systems that allow such control.\n'
        b'    \n'
        b'    Options:\n'
        b"      -S\tuse the `soft' resource limit\n"
        b"      -H\tuse the `hard' resource limit\n"
        b'      -a\tall current limits are reported\n'
        b'      -b\tthe socket buffer size\n'
        b'      -c\tthe maximum size of core files created\n'
        b"      -d\tthe maximum size of a process's data segment\n"
        b"      -e\tthe maximum scheduling priority (`nice')\n"
        b'      -f\tthe maximum size of files written by the shell and its children\n'
        b'      -i\tthe maximum number of pending signals\n'
        b'      -k\tthe maximum number of kqueues allocated for this process\n'
        b'      -l\tthe maximum size a process may lock into memory\n'
        b'      -m\tthe maximum resident set size\n'
        b'      -n\tthe maximum number of open file descriptors\n'
        b'      -p\tthe pipe buffer size\n'
        b'      -q\tthe maximum number of bytes in POSIX message queues\n'
        b'      -r\tthe maximum real-time scheduling priority\n'
        b'      -s\tthe maximum stack size\n'
        b'      -t\tthe maximum amount of cpu time in seconds\n'
        b'      -u\tthe maximum number of user processes\n'
        b'      -v\tthe size of virtual memory\n'
        b'      -x\tthe maximum number of file locks\n'
        b'      -P\tthe maximum number of pseudoterminals\n'
        b'      -R\tthe maximum time a real-time process can run before blocking\n'
        b'      -T\tthe maximum number of threads\n'
        b'    \n'
        b'    Not all options are available on all platforms.\n'
        b'    \n'
        b'    If LIMIT is given, it is the new value of the specified resource; the\n'
        b"    special LIMIT values `soft', `hard', and `unlimited' stand for the\n"
        b'    current soft limit, the current hard limit, and no limit, respectively.\n'
        b'    Otherwise, the current value of the specified resource is printed.  If\n'
        b'    no option is given, then -f is assumed.\n'
        b'    \n'
        b'    Values are in 1024-byte increments, except for -t, which is in seconds;\n'
        b'    -p, which is in increments of 512 bytes; -R, which is in microseconds;\n'
        b'    -b, which is in bytes; and -e, -i, -k, -n, -q, -r, -u, -x, and -P,\n'
        b'    which accept unscaled values.\n'
        b'    \n'
        b'    When in posix mode, values supplied with -c and -f are in 512-byte\n'
        b'    increments.\n'
        b'    \n'
        b'    Exit Status:\n'
        b'    Returns success unless an invalid option is supplied or an error occurs.\n'
    ),
    b'',
    2,
)
original_system = minimized_system = (
    (
        b'ulimit: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]\n'
        b'    Modify shell resource limits.\n'
        b'    \n'
        b'    Provides control over the resources available to the shell and processes\n'
        b'    it creates, on systems that allow such control.\n'
        b'    \n'
        b'    Options:\n'
        b"      -S\tuse the `soft' resource limit\n"
        b"      -H\tuse the `hard' resource limit\n"
        b'      -a\tall current limits are reported\n'
        b'      -b\tthe socket buffer size\n'
        b'      -c\tthe maximum size of core files created\n'
        b"      -d\tthe maximum size of a process's data segment\n"
        b"      -e\tthe maximum scheduling priority (`nice')\n"
        b'      -f\tthe maximum size of files written by the shell and its children\n'
        b'      -i\tthe maximum number of pending signals\n'
        b'      -k\tthe maximum number of kqueues allocated for this process\n'
        b'      -l\tthe maximum size a process may lock into memory\n'
        b'      -m\tthe maximum resident set size\n'
        b'      -n\tthe maximum number of open file descriptors\n'
        b'      -p\tthe pipe buffer size\n'
        b'      -q\tthe maximum number of bytes in POSIX message queues\n'
        b'      -r\tthe maximum real-time scheduling priority\n'
        b'      -s\tthe maximum stack size\n'
        b'      -t\tthe maximum amount of cpu time in seconds\n'
        b'      -u\tthe maximum number of user processes\n'
        b'      -v\tthe size of virtual memory\n'
        b'      -x\tthe maximum number of file locks\n'
        b'      -P\tthe maximum number of pseudoterminals\n'
        b'      -R\tthe maximum time a real-time process can run before blocking\n'
        b'      -T\tthe maximum number of threads\n'
        b'    \n'
        b'    Not all options are available on all platforms.\n'
        b'    \n'
        b'    If LIMIT is given, it is the new value of the specified resource; the\n'
        b"    special LIMIT values `soft', `hard', and `unlimited' stand for the\n"
        b'    current soft limit, the current hard limit, and no limit, respectively.\n'
        b'    Otherwise, the current value of the specified resource is printed.  If\n'
        b'    no option is given, then -f is assumed.\n'
        b'    \n'
        b'    Values are in 1024-byte increments, except for -t, which is in seconds,\n'
        b'    -p, which is in increments of 512 bytes, and -u, which is an unscaled\n'
        b'    number of processes.\n'
        b'    \n'
        b'    Exit Status:\n'
        b'    Returns success unless an invalid option is supplied or an error occurs.\n'
    ),
    b'',
    2,
)
```

## Per-probe ledger

**UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**

Each result cell gives **stdout bytes / stderr bytes / exit status**. The first two numbers are lengths for scanning. The runner compared the bytes themselves. Dossier links lead to both complete observations for every difference.

### view

Single, multiple and all limits, modes, help

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`view-01-default-file.sh`](c38-ulimit-battery/probes/view-01-default-file.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`view-02-soft-default.sh`](c38-ulimit-battery/probes/view-02-soft-default.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`view-03-hard-default.sh`](c38-ulimit-battery/probes/view-03-hard-default.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`view-04-default-all.sh`](c38-ulimit-battery/probes/view-04-default-all.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |
| [`view-05-soft-all.sh`](c38-ulimit-battery/probes/view-05-soft-all.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |
| [`view-06-hard-all.sh`](c38-ulimit-battery/probes/view-06-hard-all.sh) | 830 / 0 / 0 | 830 / 0 / 0 | MATCH |
| [`view-07-both-all.sh`](c38-ulimit-battery/probes/view-07-both-all.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |
| [`view-08-all-late-hard.sh`](c38-ulimit-battery/probes/view-08-all-late-hard.sh) | 830 / 0 / 0 | 830 / 0 / 0 | MATCH |
| [`view-09-all-ignores-operand.sh`](c38-ulimit-battery/probes/view-09-all-ignores-operand.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |
| [`view-10-all-overrides-query.sh`](c38-ulimit-battery/probes/view-10-all-overrides-query.sh) | 830 / 0 / 0 | 830 / 0 / 0 | MATCH |
| [`view-11-hard-order.sh`](c38-ulimit-battery/probes/view-11-hard-order.sh) | 251 / 0 / 0 | 251 / 0 / 0 | MATCH |
| [`view-12-soft-order.sh`](c38-ulimit-battery/probes/view-12-soft-order.sh) | 236 / 0 / 0 | 236 / 0 / 0 | MATCH |
| [`view-13-duplicate-key.sh`](c38-ulimit-battery/probes/view-13-duplicate-key.sh) | 139 / 0 / 0 | 139 / 0 / 0 | MATCH |
| [`view-14-all-keys-reversed.sh`](c38-ulimit-battery/probes/view-14-all-keys-reversed.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |
| [`view-15-mode-after-key.sh`](c38-ulimit-battery/probes/view-15-mode-after-key.sh) | 102 / 0 / 0 | 102 / 0 / 0 | MATCH |
| [`view-16-mode-between-keys.sh`](c38-ulimit-battery/probes/view-16-mode-between-keys.sh) | 137 / 0 / 0 | 137 / 0 / 0 | MATCH |
| [`view-17-pipe-both.sh`](c38-ulimit-battery/probes/view-17-pipe-both.sh) | 2 / 0 / 0 | 2 / 0 / 0 | MATCH |
| [`view-18-no-options-after-dash.sh`](c38-ulimit-battery/probes/view-18-no-options-after-dash.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`view-19-builtin-help.sh`](c38-ulimit-battery/probes/view-19-builtin-help.sh) | 2234 / 0 / 2 | 2061 / 0 / 2 | **DIFFERENCE** [D16](#d16) |
| [`view-20-all-skips-set.sh`](c38-ulimit-battery/probes/view-20-all-skips-set.sh) | 823 / 0 / 0 | 823 / 0 / 0 | MATCH |
| [`view-21-hard-vs-soft-after-set.sh`](c38-ulimit-battery/probes/view-21-hard-vs-soft-after-set.sh) | 189 / 0 / 0 | 189 / 0 / 0 | MATCH |
| [`view-22-repeat-all-after-change.sh`](c38-ulimit-battery/probes/view-22-repeat-all-after-change.sh) | 814 / 0 / 0 | 814 / 0 / 0 | MATCH |
| [`view-23-builtin-and-command.sh`](c38-ulimit-battery/probes/view-23-builtin-and-command.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`view-24-posix-units.sh`](c38-ulimit-battery/probes/view-24-posix-units.sh) | 817 / 0 / 0 | 817 / 0 / 0 | MATCH |

### soft

Soft updates, unchanged hard values, restoration

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`soft-01-rttime.sh`](c38-ulimit-battery/probes/soft-01-rttime.sh) | 26 / 0 / 0 | 26 / 0 / 0 | MATCH |
| [`soft-02-core.sh`](c38-ulimit-battery/probes/soft-02-core.sh) | 15 / 0 / 0 | 15 / 0 / 0 | MATCH |
| [`soft-03-data.sh`](c38-ulimit-battery/probes/soft-03-data.sh) | 27 / 0 / 0 | 27 / 0 / 0 | MATCH |
| [`soft-04-nice.sh`](c38-ulimit-battery/probes/soft-04-nice.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`soft-05-fsize.sh`](c38-ulimit-battery/probes/soft-05-fsize.sh) | 23 / 0 / 0 | 23 / 0 / 0 | MATCH |
| [`soft-06-sigpending.sh`](c38-ulimit-battery/probes/soft-06-sigpending.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`soft-07-memlock.sh`](c38-ulimit-battery/probes/soft-07-memlock.sh) | 14 / 0 / 0 | 14 / 0 / 0 | MATCH |
| [`soft-08-rss.sh`](c38-ulimit-battery/probes/soft-08-rss.sh) | 26 / 0 / 0 | 26 / 0 / 0 | MATCH |
| [`soft-09-nofile.sh`](c38-ulimit-battery/probes/soft-09-nofile.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`soft-10-msgqueue.sh`](c38-ulimit-battery/probes/soft-10-msgqueue.sh) | 19 / 0 / 0 | 19 / 0 / 0 | MATCH |
| [`soft-11-rtprio.sh`](c38-ulimit-battery/probes/soft-11-rtprio.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`soft-12-stack.sh`](c38-ulimit-battery/probes/soft-12-stack.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`soft-13-cpu.sh`](c38-ulimit-battery/probes/soft-13-cpu.sh) | 23 / 0 / 0 | 23 / 0 / 0 | MATCH |
| [`soft-14-nproc.sh`](c38-ulimit-battery/probes/soft-14-nproc.sh) | 17 / 0 / 0 | 17 / 0 / 0 | MATCH |
| [`soft-15-as.sh`](c38-ulimit-battery/probes/soft-15-as.sh) | 27 / 0 / 0 | 27 / 0 / 0 | MATCH |
| [`soft-16-locks.sh`](c38-ulimit-battery/probes/soft-16-locks.sh) | 24 / 0 / 0 | 24 / 0 / 0 | MATCH |
| [`soft-17-restore-soft.sh`](c38-ulimit-battery/probes/soft-17-restore-soft.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`soft-18-two-soft-updates.sh`](c38-ulimit-battery/probes/soft-18-two-soft-updates.sh) | 50 / 0 / 0 | 50 / 0 / 0 | MATCH |
| [`soft-19-zero-file.sh`](c38-ulimit-battery/probes/soft-19-zero-file.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`soft-20-zero-lockable.sh`](c38-ulimit-battery/probes/soft-20-zero-lockable.sh) | 7 / 0 / 0 | 7 / 0 / 0 | MATCH |
| [`soft-21-attached.sh`](c38-ulimit-battery/probes/soft-21-attached.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`soft-22-arithmetic.sh`](c38-ulimit-battery/probes/soft-22-arithmetic.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`soft-23-loop-steps.sh`](c38-ulimit-battery/probes/soft-23-loop-steps.sh) | 11 / 0 / 0 | 11 / 0 / 0 | MATCH |
| [`soft-24-local-function.sh`](c38-ulimit-battery/probes/soft-24-local-function.sh) | 3 / 0 / 0 | 3 / 0 / 0 | MATCH |

### pair

Hard and soft transitions, keywords, ordering, POSIX units

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`pair-01-implicit-both.sh`](c38-ulimit-battery/probes/pair-01-implicit-both.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`pair-02-hard-default.sh`](c38-ulimit-battery/probes/pair-02-hard-default.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`pair-03-explicit-both.sh`](c38-ulimit-battery/probes/pair-03-explicit-both.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`pair-04-two-modes.sh`](c38-ulimit-battery/probes/pair-04-two-modes.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-05-hard-to-soft.sh`](c38-ulimit-battery/probes/pair-05-hard-to-soft.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-06-soft-to-hard.sh`](c38-ulimit-battery/probes/pair-06-soft-to-hard.sh) | 7 / 0 / 0 | 7 / 0 / 0 | MATCH |
| [`pair-07-plain-soft.sh`](c38-ulimit-battery/probes/pair-07-plain-soft.sh) | 3 / 0 / 0 | 3 / 0 / 0 | MATCH |
| [`pair-08-plain-hard.sh`](c38-ulimit-battery/probes/pair-08-plain-hard.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-09-soft-unlimited-finite.sh`](c38-ulimit-battery/probes/pair-09-soft-unlimited-finite.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-10-soft-unlimited-infinite.sh`](c38-ulimit-battery/probes/pair-10-soft-unlimited-infinite.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`pair-11-keep-infinite.sh`](c38-ulimit-battery/probes/pair-11-keep-infinite.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`pair-12-hard-between.sh`](c38-ulimit-battery/probes/pair-12-hard-between.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`pair-13-hard-only.sh`](c38-ulimit-battery/probes/pair-13-hard-only.sh) | 5 / 0 / 0 | 5 / 0 / 0 | MATCH |
| [`pair-14-lower-again.sh`](c38-ulimit-battery/probes/pair-14-lower-again.sh) | 7 / 0 / 0 | 7 / 0 / 0 | MATCH |
| [`pair-15-posix-file.sh`](c38-ulimit-battery/probes/pair-15-posix-file.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`pair-16-posix-core-odd.sh`](c38-ulimit-battery/probes/pair-16-posix-core-odd.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-17-posix-constant.sh`](c38-ulimit-battery/probes/pair-17-posix-constant.sh) | 135 / 0 / 0 | 135 / 0 / 0 | MATCH |
| [`pair-18-multi-assign.sh`](c38-ulimit-battery/probes/pair-18-multi-assign.sh) | 130 / 0 / 0 | 130 / 0 / 0 | MATCH |
| [`pair-19-read-back-in-list.sh`](c38-ulimit-battery/probes/pair-19-read-back-in-list.sh) | 89 / 0 / 0 | 89 / 0 / 0 | MATCH |
| [`pair-20-list-query-before-set.sh`](c38-ulimit-battery/probes/pair-20-list-query-before-set.sh) | 92 / 0 / 0 | 92 / 0 / 0 | MATCH |
| [`pair-21-late-mode-set.sh`](c38-ulimit-battery/probes/pair-21-late-mode-set.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`pair-22-last-operand.sh`](c38-ulimit-battery/probes/pair-22-last-operand.sh) | 46 / 0 / 0 | 46 / 0 / 0 | MATCH |
| [`pair-23-extra-operands.sh`](c38-ulimit-battery/probes/pair-23-extra-operands.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`pair-24-default-after-dash.sh`](c38-ulimit-battery/probes/pair-24-default-after-dash.sh) | 3 / 0 / 0 | 3 / 0 / 0 | MATCH |
| [`pair-25-failed-middle.sh`](c38-ulimit-battery/probes/pair-25-failed-middle.sh) | 98 / 75 / 0 | 98 / 75 / 0 | MATCH |
| [`pair-26-failed-first.sh`](c38-ulimit-battery/probes/pair-26-failed-first.sh) | 8 / 85 / 0 | 8 / 85 / 0 | MATCH |
| [`pair-27-invalid-option-after-set.sh`](c38-ulimit-battery/probes/pair-27-invalid-option-after-set.sh) | 8 / 103 / 0 | 8 / 103 / 0 | MATCH |

### denied

Per-resource errors, denied raises and recovery

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`denied-01-rttime-above-hard.sh`](c38-ulimit-battery/probes/denied-01-rttime-above-hard.sh) | 0 / 93 / 1 | 0 / 93 / 1 | MATCH |
| [`denied-02-core-above-hard.sh`](c38-ulimit-battery/probes/denied-02-core-above-hard.sh) | 0 / 80 / 1 | 0 / 80 / 1 | MATCH |
| [`denied-03-data-above-hard.sh`](c38-ulimit-battery/probes/denied-03-data-above-hard.sh) | 0 / 79 / 1 | 0 / 79 / 1 | MATCH |
| [`denied-04-nice-above-zero.sh`](c38-ulimit-battery/probes/denied-04-nice-above-zero.sh) | 0 / 85 / 1 | 0 / 85 / 1 | MATCH |
| [`denied-05-fsize-above-hard.sh`](c38-ulimit-battery/probes/denied-05-fsize-above-hard.sh) | 0 / 75 / 1 | 0 / 75 / 1 | MATCH |
| [`denied-06-sigpending-above-hard.sh`](c38-ulimit-battery/probes/denied-06-sigpending-above-hard.sh) | 0 / 81 / 1 | 0 / 81 / 1 | MATCH |
| [`denied-07-memlock-above-hard.sh`](c38-ulimit-battery/probes/denied-07-memlock-above-hard.sh) | 0 / 83 / 1 | 0 / 83 / 1 | MATCH |
| [`denied-08-rss-above-hard.sh`](c38-ulimit-battery/probes/denied-08-rss-above-hard.sh) | 0 / 81 / 1 | 0 / 81 / 1 | MATCH |
| [`denied-09-nofile-above-hard.sh`](c38-ulimit-battery/probes/denied-09-nofile-above-hard.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`denied-10-msgqueue-above-hard.sh`](c38-ulimit-battery/probes/denied-10-msgqueue-above-hard.sh) | 0 / 86 / 1 | 0 / 86 / 1 | MATCH |
| [`denied-11-rtprio-above-zero.sh`](c38-ulimit-battery/probes/denied-11-rtprio-above-zero.sh) | 0 / 84 / 1 | 0 / 84 / 1 | MATCH |
| [`denied-12-stack-above-hard.sh`](c38-ulimit-battery/probes/denied-12-stack-above-hard.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`denied-13-cpu-above-hard.sh`](c38-ulimit-battery/probes/denied-13-cpu-above-hard.sh) | 0 / 74 / 1 | 0 / 74 / 1 | MATCH |
| [`denied-14-nproc-above-hard.sh`](c38-ulimit-battery/probes/denied-14-nproc-above-hard.sh) | 0 / 84 / 1 | 0 / 84 / 1 | MATCH |
| [`denied-15-as-above-hard.sh`](c38-ulimit-battery/probes/denied-15-as-above-hard.sh) | 0 / 80 / 1 | 0 / 80 / 1 | MATCH |
| [`denied-16-locks-above-hard.sh`](c38-ulimit-battery/probes/denied-16-locks-above-hard.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`denied-17-pipe-write.sh`](c38-ulimit-battery/probes/denied-17-pipe-write.sh) | 0 / 75 / 1 | 0 / 75 / 1 | MATCH |
| [`denied-18-pipe-keyword.sh`](c38-ulimit-battery/probes/denied-18-pipe-keyword.sh) | 0 / 75 / 1 | 0 / 75 / 1 | MATCH |
| [`denied-19-nofile-hard-under-soft.sh`](c38-ulimit-battery/probes/denied-19-nofile-hard-under-soft.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`denied-20-stack-hard-under-soft.sh`](c38-ulimit-battery/probes/denied-20-stack-hard-under-soft.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`denied-21-nofile-raise-hard.sh`](c38-ulimit-battery/probes/denied-21-nofile-raise-hard.sh) | 0 / 83 / 1 | 0 / 83 / 1 | MATCH |
| [`denied-22-file-raise-hard.sh`](c38-ulimit-battery/probes/denied-22-file-raise-hard.sh) | 0 / 82 / 1 | 0 / 82 / 1 | MATCH |
| [`denied-23-rtprio-raise-both.sh`](c38-ulimit-battery/probes/denied-23-rtprio-raise-both.sh) | 0 / 91 / 1 | 0 / 91 / 1 | MATCH |
| [`denied-24-nice-raise-hard.sh`](c38-ulimit-battery/probes/denied-24-nice-raise-hard.sh) | 0 / 92 / 1 | 0 / 92 / 1 | MATCH |
| [`denied-25-core-restore-hard.sh`](c38-ulimit-battery/probes/denied-25-core-restore-hard.sh) | 0 / 87 / 1 | 0 / 87 / 1 | MATCH |
| [`denied-26-nofile-kernel-cap.sh`](c38-ulimit-battery/probes/denied-26-nofile-kernel-cap.sh) | 0 / 83 / 1 | 0 / 83 / 1 | MATCH |
| [`denied-27-failed-soft-retained.sh`](c38-ulimit-battery/probes/denied-27-failed-soft-retained.sh) | 8 / 76 / 1 | 8 / 76 / 1 | MATCH |
| [`denied-28-failed-hard-retained.sh`](c38-ulimit-battery/probes/denied-28-failed-hard-retained.sh) | 5 / 86 / 0 | 5 / 86 / 0 | MATCH |
| [`denied-29-guarded-set.sh`](c38-ulimit-battery/probes/denied-29-guarded-set.sh) | 9 / 75 / 0 | 9 / 75 / 0 | MATCH |

### child

Inheritance, nesting, pipelines and kernel enforcement

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`child-01-rttime.sh`](c38-ulimit-battery/probes/child-01-rttime.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`child-02-core.sh`](c38-ulimit-battery/probes/child-02-core.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`child-03-data.sh`](c38-ulimit-battery/probes/child-03-data.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`child-04-fsize.sh`](c38-ulimit-battery/probes/child-04-fsize.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`child-05-sigpending.sh`](c38-ulimit-battery/probes/child-05-sigpending.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`child-06-memlock.sh`](c38-ulimit-battery/probes/child-06-memlock.sh) | 15 / 0 / 0 | 15 / 0 / 0 | MATCH |
| [`child-07-rss.sh`](c38-ulimit-battery/probes/child-07-rss.sh) | 19 / 0 / 0 | 19 / 0 / 0 | MATCH |
| [`child-08-nofile.sh`](c38-ulimit-battery/probes/child-08-nofile.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`child-09-msgqueue.sh`](c38-ulimit-battery/probes/child-09-msgqueue.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`child-10-stack.sh`](c38-ulimit-battery/probes/child-10-stack.sh) | 18 / 0 / 0 | 18 / 0 / 0 | MATCH |
| [`child-11-cpu.sh`](c38-ulimit-battery/probes/child-11-cpu.sh) | 13 / 0 / 0 | 13 / 0 / 0 | MATCH |
| [`child-12-nproc.sh`](c38-ulimit-battery/probes/child-12-nproc.sh) | 11 / 0 / 0 | 11 / 0 / 0 | MATCH |
| [`child-13-as.sh`](c38-ulimit-battery/probes/child-13-as.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`child-14-locks.sh`](c38-ulimit-battery/probes/child-14-locks.sh) | 14 / 0 / 0 | 14 / 0 / 0 | MATCH |
| [`child-15-both-nofile.sh`](c38-ulimit-battery/probes/child-15-both-nofile.sh) | 7 / 0 / 0 | 7 / 0 / 0 | MATCH |
| [`child-16-exec-hard-core.sh`](c38-ulimit-battery/probes/child-16-exec-hard-core.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`child-17-grandchild.sh`](c38-ulimit-battery/probes/child-17-grandchild.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`child-18-multi-posix.sh`](c38-ulimit-battery/probes/child-18-multi-posix.sh) | 42 / 0 / 0 | 42 / 0 / 0 | MATCH |
| [`child-19-subshell-hard.sh`](c38-ulimit-battery/probes/child-19-subshell-hard.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`child-20-subshell-three-generations.sh`](c38-ulimit-battery/probes/child-20-subshell-three-generations.sh) | 24 / 0 / 0 | 24 / 0 / 0 | MATCH |
| [`child-21-command-substitution.sh`](c38-ulimit-battery/probes/child-21-command-substitution.sh) | 22 / 0 / 0 | 22 / 0 / 0 | MATCH |
| [`child-22-pipe-writer.sh`](c38-ulimit-battery/probes/child-22-pipe-writer.sh) | 32 / 0 / 0 | 32 / 0 / 0 | MATCH |
| [`child-23-pipe-reader.sh`](c38-ulimit-battery/probes/child-23-pipe-reader.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`child-24-async-and-wait.sh`](c38-ulimit-battery/probes/child-24-async-and-wait.sh) | 30 / 0 / 0 | 30 / 0 / 0 | MATCH |
| [`child-25-multi-limit.sh`](c38-ulimit-battery/probes/child-25-multi-limit.sh) | 60 / 0 / 0 | 60 / 0 / 0 | MATCH |
| [`child-26-descriptor-bound.sh`](c38-ulimit-battery/probes/child-26-descriptor-bound.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`child-27-file-bound.sh`](c38-ulimit-battery/probes/child-27-file-bound.sh) | 13 / 0 / 0 | 13 / 0 / 0 | MATCH |
| [`child-28-exec-soft-file.sh`](c38-ulimit-battery/probes/child-28-exec-soft-file.sh) | 11 / 0 / 0 | 11 / 0 / 0 | MATCH |

### range

`prlimit` ranges, odd byte counts and rounding

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`range-01-file-units.sh`](c38-ulimit-battery/probes/range-01-file-units.sh) | 14 / 0 / 0 | 14 / 0 / 0 | MATCH |
| [`range-02-file-posix.sh`](c38-ulimit-battery/probes/range-02-file-posix.sh) | 13 / 0 / 0 | 13 / 0 / 0 | MATCH |
| [`range-03-core-under-block.sh`](c38-ulimit-battery/probes/range-03-core-under-block.sh) | 16 / 0 / 0 | 16 / 0 / 0 | MATCH |
| [`range-04-soft-to-hard-exact.sh`](c38-ulimit-battery/probes/range-04-soft-to-hard-exact.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`range-05-hard-to-soft-exact.sh`](c38-ulimit-battery/probes/range-05-hard-to-soft-exact.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`range-06-lock-page-edge.sh`](c38-ulimit-battery/probes/range-06-lock-page-edge.sh) | 14 / 0 / 0 | 14 / 0 / 0 | MATCH |
| [`range-07-lock-roundtrip.sh`](c38-ulimit-battery/probes/range-07-lock-roundtrip.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`range-08-stack-odd.sh`](c38-ulimit-battery/probes/range-08-stack-odd.sh) | 26 / 0 / 0 | 26 / 0 / 0 | MATCH |
| [`range-09-file-open-hard.sh`](c38-ulimit-battery/probes/range-09-file-open-hard.sh) | 27 / 0 / 0 | 27 / 0 / 0 | MATCH |
| [`range-10-core-open-soft.sh`](c38-ulimit-battery/probes/range-10-core-open-soft.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`range-11-queue-equal.sh`](c38-ulimit-battery/probes/range-11-queue-equal.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`range-12-nofile-keyword.sh`](c38-ulimit-battery/probes/range-12-nofile-keyword.sh) | 12 / 0 / 0 | 12 / 0 / 0 | MATCH |
| [`range-13-locks-top.sh`](c38-ulimit-battery/probes/range-13-locks-top.sh) | 62 / 0 / 0 | 62 / 0 / 0 | MATCH |
| [`range-14-zero-then-hard.sh`](c38-ulimit-battery/probes/range-14-zero-then-hard.sh) | 14 / 0 / 0 | 14 / 0 / 0 | MATCH |

### edge

Zero, infinity, scaling and integer boundaries

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`edge-01-signed-max.sh`](c38-ulimit-battery/probes/edge-01-signed-max.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`edge-02-high-bit.sh`](c38-ulimit-battery/probes/edge-02-high-bit.sh) | 20 / 0 / 0 | 20 / 0 / 0 | MATCH |
| [`edge-03-last-finite.sh`](c38-ulimit-battery/probes/edge-03-last-finite.sh) | 21 / 0 / 0 | 21 / 0 / 0 | MATCH |
| [`edge-04-infinity.sh`](c38-ulimit-battery/probes/edge-04-infinity.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
| [`edge-05-past-u64.sh`](c38-ulimit-battery/probes/edge-05-past-u64.sh) | 10 / 0 / 0 | 2 / 0 / 0 | **DIFFERENCE** [D01](#d01) |
| [`edge-06-very-long.sh`](c38-ulimit-battery/probes/edge-06-very-long.sh) | 10 / 0 / 0 | 3 / 0 / 0 | **DIFFERENCE** [D02](#d02) |
| [`edge-07-last-kib.sh`](c38-ulimit-battery/probes/edge-07-last-kib.sh) | 18 / 0 / 0 | 18 / 0 / 0 | MATCH |
| [`edge-08-kib-wrap.sh`](c38-ulimit-battery/probes/edge-08-kib-wrap.sh) | 0 / 64 / 1 | 0 / 64 / 1 | MATCH |
| [`edge-09-file-wrap-plus-one.sh`](c38-ulimit-battery/probes/edge-09-file-wrap-plus-one.sh) | 0 / 64 / 1 | 0 / 64 / 1 | MATCH |
| [`edge-10-core-max.sh`](c38-ulimit-battery/probes/edge-10-core-max.sh) | 0 / 67 / 1 | 0 / 67 / 1 | MATCH |
| [`edge-11-nofile-max.sh`](c38-ulimit-battery/probes/edge-11-nofile-max.sh) | 6 / 0 / 0 | 6 / 0 / 0 | MATCH |
| [`edge-12-nofile-max-minus-one.sh`](c38-ulimit-battery/probes/edge-12-nofile-max-minus-one.sh) | 0 / 76 / 1 | 0 / 76 / 1 | MATCH |
| [`edge-13-nofile-overflow.sh`](c38-ulimit-battery/probes/edge-13-nofile-overflow.sh) | 6 / 0 / 0 | 2 / 0 / 0 | **DIFFERENCE** [D03](#d03) |
| [`edge-14-rt-zero.sh`](c38-ulimit-battery/probes/edge-14-rt-zero.sh) | 2 / 0 / 0 | 2 / 0 / 0 | MATCH |
| [`edge-15-msgqueue-one.sh`](c38-ulimit-battery/probes/edge-15-msgqueue-one.sh) | 2 / 0 / 0 | 2 / 0 / 0 | MATCH |
| [`edge-16-locks-zero.sh`](c38-ulimit-battery/probes/edge-16-locks-zero.sh) | 2 / 0 / 0 | 2 / 0 / 0 | MATCH |
| [`edge-17-posix-file-last.sh`](c38-ulimit-battery/probes/edge-17-posix-file-last.sh) | 18 / 0 / 0 | 18 / 0 / 0 | MATCH |
| [`edge-18-posix-file-overflow.sh`](c38-ulimit-battery/probes/edge-18-posix-file-overflow.sh) | 0 / 64 / 1 | 0 / 64 / 1 | MATCH |
| [`edge-19-leading-zeroes-large.sh`](c38-ulimit-battery/probes/edge-19-leading-zeroes-large.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`edge-20-finite-then-infinity.sh`](c38-ulimit-battery/probes/edge-20-finite-then-infinity.sh) | 3 / 0 / 0 | 3 / 0 / 0 | MATCH |

### flag

Unsupported resource letters and option parsing

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`flag-01-socket-buffer.sh`](c38-ulimit-battery/probes/flag-01-socket-buffer.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-02-kqueues.sh`](c38-ulimit-battery/probes/flag-02-kqueues.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-03-ptys.sh`](c38-ulimit-battery/probes/flag-03-ptys.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-04-threads.sh`](c38-ulimit-battery/probes/flag-04-threads.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-05-upper-n.sh`](c38-ulimit-battery/probes/flag-05-upper-n.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-06-upper-x.sh`](c38-ulimit-battery/probes/flag-06-upper-x.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-07-unknown-z.sh`](c38-ulimit-battery/probes/flag-07-unknown-z.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-08-unknown-late.sh`](c38-ulimit-battery/probes/flag-08-unknown-late.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-09-unknown-cluster.sh`](c38-ulimit-battery/probes/flag-09-unknown-cluster.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-10-bad-with-all.sh`](c38-ulimit-battery/probes/flag-10-bad-with-all.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-11-long-name.sh`](c38-ulimit-battery/probes/flag-11-long-name.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-12-double-dash-value.sh`](c38-ulimit-battery/probes/flag-12-double-dash-value.sh) | 0 / 45 / 1 | 0 / 45 / 1 | MATCH |
| [`flag-13-dash-alone.sh`](c38-ulimit-battery/probes/flag-13-dash-alone.sh) | 0 / 44 / 1 | 0 / 44 / 1 | MATCH |
| [`flag-14-question.sh`](c38-ulimit-battery/probes/flag-14-question.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-15-numeric.sh`](c38-ulimit-battery/probes/flag-15-numeric.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`flag-16-utf8.sh`](c38-ulimit-battery/probes/flag-16-utf8.sh) | 0 / 104 / 2 | 0 / 103 / 2 | **DIFFERENCE** [D04](#d04) |
| [`flag-17-soft-plus.sh`](c38-ulimit-battery/probes/flag-17-soft-plus.sh) | 0 / 45 / 1 | 0 / 45 / 1 | MATCH |
| [`flag-18-assignment-spelling.sh`](c38-ulimit-battery/probes/flag-18-assignment-spelling.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |

### value

Empty, malformed, signed and nondecimal operands

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`value-01-empty.sh`](c38-ulimit-battery/probes/value-01-empty.sh) | 0 / 43 / 1 | 0 / 0 / 0 | **DIFFERENCE** [D15](#d15) |
| [`value-02-plus.sh`](c38-ulimit-battery/probes/value-02-plus.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-03-separate-negative.sh`](c38-ulimit-battery/probes/value-03-separate-negative.sh) | 0 / 103 / 2 | 0 / 103 / 2 | MATCH |
| [`value-04-attached-negative.sh`](c38-ulimit-battery/probes/value-04-attached-negative.sh) | 0 / 45 / 1 | 0 / 45 / 1 | MATCH |
| [`value-05-negative-after-dash.sh`](c38-ulimit-battery/probes/value-05-negative-after-dash.sh) | 0 / 45 / 1 | 0 / 45 / 1 | MATCH |
| [`value-06-fraction.sh`](c38-ulimit-battery/probes/value-06-fraction.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |
| [`value-07-hex.sh`](c38-ulimit-battery/probes/value-07-hex.sh) | 0 / 51 / 1 | 0 / 51 / 1 | MATCH |
| [`value-08-upper-hex.sh`](c38-ulimit-battery/probes/value-08-upper-hex.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |
| [`value-09-leading-zero-junk.sh`](c38-ulimit-battery/probes/value-09-leading-zero-junk.sh) | 0 / 53 / 1 | 0 / 53 / 1 | MATCH |
| [`value-10-kilobytes.sh`](c38-ulimit-battery/probes/value-10-kilobytes.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-11-one-digit-unit.sh`](c38-ulimit-battery/probes/value-11-one-digit-unit.sh) | 0 / 45 / 1 | 0 / 45 / 1 | MATCH |
| [`value-12-expression.sh`](c38-ulimit-battery/probes/value-12-expression.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |
| [`value-13-leading-space.sh`](c38-ulimit-battery/probes/value-13-leading-space.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-14-trailing-space.sh`](c38-ulimit-battery/probes/value-14-trailing-space.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-15-embedded-tab.sh`](c38-ulimit-battery/probes/value-15-embedded-tab.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |
| [`value-16-linebreak.sh`](c38-ulimit-battery/probes/value-16-linebreak.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-17-uppercase.sh`](c38-ulimit-battery/probes/value-17-uppercase.sh) | 0 / 52 / 1 | 0 / 52 / 1 | MATCH |
| [`value-18-short-infinity.sh`](c38-ulimit-battery/probes/value-18-short-infinity.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-19-misspelled.sh`](c38-ulimit-battery/probes/value-19-misspelled.sh) | 0 / 53 / 1 | 0 / 53 / 1 | MATCH |
| [`value-20-translated-digits.sh`](c38-ulimit-battery/probes/value-20-translated-digits.sh) | 0 / 49 / 1 | 0 / 49 / 1 | MATCH |
| [`value-21-prlimit-pair.sh`](c38-ulimit-battery/probes/value-21-prlimit-pair.sh) | 0 / 50 / 1 | 0 / 50 / 1 | MATCH |
| [`value-22-prlimit-open-left.sh`](c38-ulimit-battery/probes/value-22-prlimit-open-left.sh) | 0 / 47 / 1 | 0 / 47 / 1 | MATCH |
| [`value-23-prlimit-open-right.sh`](c38-ulimit-battery/probes/value-23-prlimit-open-right.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-24-pipe-parse-before-set.sh`](c38-ulimit-battery/probes/value-24-pipe-parse-before-set.sh) | 0 / 48 / 1 | 0 / 48 / 1 | MATCH |
| [`value-25-extra-word-after-keyword.sh`](c38-ulimit-battery/probes/value-25-extra-word-after-keyword.sh) | 0 / 53 / 1 | 0 / 53 / 1 | MATCH |
| [`value-26-default-letter.sh`](c38-ulimit-battery/probes/value-26-default-letter.sh) | 0 / 44 / 1 | 0 / 44 / 1 | MATCH |
| [`value-27-overlong-decimal-junk.sh`](c38-ulimit-battery/probes/value-27-overlong-decimal-junk.sh) | 0 / 67 / 1 | 0 / 67 / 1 | MATCH |
| [`value-28-literal-digits.sh`](c38-ulimit-battery/probes/value-28-literal-digits.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`value-29-status-in-function.sh`](c38-ulimit-battery/probes/value-29-status-in-function.sh) | 0 / 46 / 1 | 0 / 46 / 1 | MATCH |
| [`value-30-compound-argument.sh`](c38-ulimit-battery/probes/value-30-compound-argument.sh) | 0 / 50 / 1 | 0 / 50 / 1 | MATCH |
| [`value-31-stop-on-error.sh`](c38-ulimit-battery/probes/value-31-stop-on-error.sh) | 0 / 51 / 1 | 0 / 51 / 1 | MATCH |

### scope

Subshells, substitutions, pipelines and builtin dispatch

| Original script | Rubash | UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Verdict |
| --- | ---: | ---: | --- |
| [`scope-01-isolated-soft.sh`](c38-ulimit-battery/probes/scope-01-isolated-soft.sh) | 8 / 0 / 0 | 8 / 0 / 0 | MATCH |
| [`scope-02-isolated-hard.sh`](c38-ulimit-battery/probes/scope-02-isolated-hard.sh) | 5 / 0 / 0 | 5 / 0 / 0 | MATCH |
| [`scope-03-restore-after-failure.sh`](c38-ulimit-battery/probes/scope-03-restore-after-failure.sh) | 8 / 83 / 0 | 8 / 83 / 0 | MATCH |
| [`scope-04-capture-and-restore.sh`](c38-ulimit-battery/probes/scope-04-capture-and-restore.sh) | 5 / 0 / 0 | 5 / 0 / 0 | MATCH |
| [`scope-05-lastpipe.sh`](c38-ulimit-battery/probes/scope-05-lastpipe.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`scope-06-subshell-unlimited.sh`](c38-ulimit-battery/probes/scope-06-subshell-unlimited.sh) | 0 / 76 / 1 | 0 / 0 / 0 | **DIFFERENCE** [D05](#d05) |
| [`scope-07-substitution-unlimited.sh`](c38-ulimit-battery/probes/scope-07-substitution-unlimited.sh) | 10 / 86 / 0 | 13 / 0 / 0 | **DIFFERENCE** [D06](#d06) |
| [`scope-08-pipeline-unlimited.sh`](c38-ulimit-battery/probes/scope-08-pipeline-unlimited.sh) | 0 / 83 / 0 | 5 / 0 / 0 | **DIFFERENCE** [D07](#d07) |
| [`scope-09-zero-hard-unlimited.sh`](c38-ulimit-battery/probes/scope-09-zero-hard-unlimited.sh) | 0 / 85 / 1 | 2 / 0 / 0 | **DIFFERENCE** [D08](#d08) |
| [`scope-10-independent-priorities.sh`](c38-ulimit-battery/probes/scope-10-independent-priorities.sh) | 8 / 0 / 0 | 6 / 0 / 0 | **DIFFERENCE** [D09](#d09) |
| [`scope-11-priority-after-time.sh`](c38-ulimit-battery/probes/scope-11-priority-after-time.sh) | 4 / 0 / 0 | 2 / 0 / 0 | **DIFFERENCE** [D10](#d10) |
| [`scope-12-time-after-priority.sh`](c38-ulimit-battery/probes/scope-12-time-after-priority.sh) | 2 / 0 / 0 | 10 / 0 / 0 | **DIFFERENCE** [D11](#d11) |
| [`scope-13-priority-child.sh`](c38-ulimit-battery/probes/scope-13-priority-child.sh) | 4 / 0 / 0 | 4 / 0 / 0 | MATCH |
| [`scope-14-time-child.sh`](c38-ulimit-battery/probes/scope-14-time-child.sh) | 4 / 0 / 0 | 20 / 0 / 0 | **DIFFERENCE** [D12](#d12) |
| [`scope-15-time-and-priority.sh`](c38-ulimit-battery/probes/scope-15-time-and-priority.sh) | 2 / 0 / 0 | 4 / 0 / 0 | **DIFFERENCE** [D13](#d13) |
| [`scope-16-pipeline-priority.sh`](c38-ulimit-battery/probes/scope-16-pipeline-priority.sh) | 13 / 0 / 0 | 12 / 0 / 0 | **DIFFERENCE** [D14](#d14) |
| [`scope-17-function-overrides.sh`](c38-ulimit-battery/probes/scope-17-function-overrides.sh) | 10 / 0 / 0 | 10 / 0 / 0 | MATCH |
