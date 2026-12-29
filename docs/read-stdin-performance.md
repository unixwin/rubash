# Reading NUL-delimited records and setting up redirections

## Scope

Measured Rubash 1.5.9 at `fc135e2ae` and the same tree with one change to
`StdinCharDecoder::next_unit`. The decoder now returns standalone ASCII bytes
directly. This avoids resolving the locale and, in UTF-8 mode, building
temporary buffers. With a pending lead byte the original decoder still decides
whether an ASCII byte completes an invalid sequence. High bytes take the
original path. The change preserves the number and order of reads, signal and
deadline checks, delimiter handling and assignment.

GNU Bash 5.3.20 at `9c465866`, `builtins/read.def:385,834–837,874 read_builtin`,
takes the first delimiter byte, tests it before skipping other NULs, and
calls `read_mbchar` for high bytes in UTF-8. In a C.UTF-8 script probe,
`read -r -n 1` on hex `c3 41 78 79 7a 00` consumed `c3 41` together.
The following `read -r -d ''` got `xyz`.

## Profile and choice

* GNU gprofng, 1 ms sampling, release build, C.UTF-8, 256 KiB ASCII record
  including its final NUL on inherited fd 0. Of 211 ms sampled CPU time,
  89 ms (42%) was in the stdin decoder, including 63 ms (30% of total)
  in `locale_name`. It reads four locale variables per call.
* On a separate 64 KiB unterminated ASCII input, `strace -f -c` counted
  65,545 reads and 65,538 polls including startup. Reading ahead can move
  the shared offset past a delimiter. Skipping readiness checks can delay
  cancellation. Neither is part of this change.
* Shell-opened files already use a buffered scanner. For 10,000 short NUL
  records, the release sample spread across command execution, allocations
  and expansion. For 5,000 iterations of `: < line`, 7 of 26 ms sampled
  were under `reject_invalid_redirects`. These short profiles are directional.
  Rubash made 35, 5,036 and 5,035 openat calls in the plain, input and output
  loops respectively. GNU made 32, 5,032 and 5,032. Removing opens would
  risk changing file creation, truncation or failure ordering.
* The decoder offered the largest isolated removable cost in these profiles.
  Scripts using `done < file` exercise a separate path and serve as controls.

## Wall time

Linux x86-64, AMD EPYC 9V74, rustc 1.99.1, Cargo release with LTO, GNU Bash
built from the pinned submodule with `./configure --without-bash-malloc`
and GCC -O2. Run `python3 scripts/bench-read.py /path/to/bash /path/to/before /path/to/after`.
Each cell is the median of seven runs in milliseconds after one warm-up.
The script rotates binary order, checks output and status, and includes
process startup. Pipe timings include feeding the input from Python.
Small differences on this shared host should be treated as noise.

The C.UTF-8 inherited file and pipe cases sped up **2.48× and 2.34×**.
In C they sped up 1.76× and 1.94×. GNU remained faster. Control medians
moved both ways, including slower 4 KiB blocks in both locales. These
controls do not use the modified decoder. No general file or redirection
speedup is claimed.

### C.UTF-8

| Workload | GNU 5.3.20 | Before | After |
|---|---:|---:|---:|
| Inherited file, 256 KiB NUL | 11.97 | 505.25 | 203.92 |
| Pipe, 256 KiB NUL | 72.41 | 438.99 | 187.50 |
| File, 1 × 4 MiB NUL | 114.90 | 97.44 | 77.70 |
| File, 1,024 × 4 KiB NUL | 92.56 | 79.30 | 101.83 |
| File, 10,000 × 16 B NUL | 64.51 | 235.88 | 203.97 |
| File, 10,000 × 16 B newline | 55.58 | 151.93 | 159.74 |
| 5,000 × `:` | 12.00 | 7.37 | 8.40 |
| 5,000 × `: < line` | 37.47 | 125.35 | 106.84 |
| 5,000 × `: > /dev/null` | 32.71 | 67.92 | 72.48 |
| 5,000 × `read -r x < line` | 41.31 | 140.68 | 140.46 |
| 5,000 × `IFS= read -r -d '' x < nul` | 50.07 | 202.80 | 198.02 |

### C

| Workload | GNU 5.3.20 | Before | After |
|---|---:|---:|---:|
| Inherited file, 256 KiB NUL | 6.95 | 314.34 | 178.18 |
| Pipe, 256 KiB NUL | 66.30 | 351.28 | 181.45 |
| File, 1 × 4 MiB NUL | 103.96 | 124.08 | 154.65 |
| File, 1,024 × 4 KiB NUL | 94.74 | 142.74 | 166.59 |
| File, 10,000 × 16 B NUL | 55.00 | 192.45 | 197.38 |
| File, 10,000 × 16 B newline | 39.47 | 138.98 | 144.82 |
| 5,000 × `:` | 12.15 | 8.00 | 5.95 |
| 5,000 × `: < line` | 25.92 | 72.72 | 86.24 |
| 5,000 × `: > /dev/null` | 26.40 | 59.28 | 64.78 |
| 5,000 × `read -r x < line` | 51.13 | 154.95 | 146.28 |
| 5,000 × `IFS= read -r -d '' x < nul` | 56.83 | 257.69 | 212.83 |

## Behavior checks and limits

* 32 focused Cargo tests passed across `stdin_multibyte_regressions`,
  `issue3294`, `issue3334` and `read_perf_hotpath_pins`. The new case
  checks an invalid lead plus ASCII, consecutive NULs and EOF with a partial record.
* Ran identical script files with piped input on GNU and both Rubash builds.
  The matrix crossed C and C.UTF-8 with six modes (raw and escaped NUL,
  raw newline, raw colon, `-r -n 2`, `-r -N 3`) and ten inputs including
  empty, unterminated, escaped, multibyte, invalid and truncated data.
  Four successive reads printed each status and value.
  All 120 matched between Rubash builds on stdout, stderr and process status.
  All 80 delimiter-mode cases matched GNU, including all 40 NUL-mode cases.
  Four further streams covering bytes 0–127 in NUL-delimited input with
  and without `-r` in both locales matched GNU.
* 20 of the 40 count-limited cases differed from GNU in both builds,
  ten each for `-n` and `-N`. For example, in C, `read -r -n 2` on
  `00 00 61 00 74 61 69 6c` returns an empty first value in Rubash and
  `at` in GNU. Changing these semantics is outside this optimization.
* No upstream suite result claimed. On Linux, the WSL baseline harness
  needed local paths and a temporary mutability correction to build the
  Unix branch of `zecho.rs`. Both builds then failed the same eight
  helper parity checks on non-UTF-8 arguments before read/redir ran.
  No harness edits are included.
