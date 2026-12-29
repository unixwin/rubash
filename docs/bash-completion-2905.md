# bash-completion 2.18.0 on captain-tailnet

[Three-way results](../tests/fixtures/ecosuite/bash-completion/own-suite/matrix.tsv)
· [Reproduction](../tests/fixtures/ecosuite/bash-completion/README.md#same-host-gnu-bash-5320-comparison-2905)

## Results

| Shell | Pass | Fail or error | Skip | Xfail | Fail where GNU passed |
| --- | ---: | ---: | ---: | ---: | ---: |
| GNU Bash 5.3.20 | 1,587 | 46 | 599 | 16 | – |
| rubash | 1,569 | 60 | 601 | 18 | 49 |
| niu | 802 | 827 | 600 | 19 | 801 |

Among the 1,587 GNU passes, rubash passed 1,536 and xfailed 2.
niu passed 783 and xfailed 3. The remaining failures in that subset
break down as follows. Each individual case carries its own evidence in
the matrix.

| Diagnostic family | rubash | niu |
| --- | ---: | ---: |
| Completion assertion | 38 | 783 |
| Other assert_complete call | 1 | 5 |
| Timeout or EOF | 1 | 4 |
| Unexpected command output | 2 | 1 |
| Command error | 1 | 1 |
| Other assertion or fixture failure | 6 | 7 |

The first niu run recorded 67 timeouts or EOFs across all cases. After
separating the command echo and Tab and rebuilding with the fixes,
4 remained. Many cases now reach a failing assertion. In the GNU-pass
subset, 476 niu cases have the same bare assertion for an empty
completion. The single-Tab probe below isolates one cause.

## How to read the matrix

Each row identifies one upstream test by module and parametrized test
name. The columns give the outcomes of **the same upstream assertions**
on three real interactive shells. A pass on both sides does not establish
byte equality for unconstrained output. The 2.18.0 pin has 2,248 distinct
tests, including the upstream unit modules. JUnit can report a test again
at teardown. The existing reducer keeps the worst outcome once.

- `pass` includes non-strict XPASS, as reported by pytest JUnit.
- `fail` includes assertion failures and fixture errors. Each detail
  records a mechanism tag, phase (`failure` or `error`) and the reduced
  pytest diagnostic. Tags classify symptoms. They do not assign blame.
- `skip` and `xfail` remain separate. Neither counts as a passing test.
  Installed commands, users and services affect these results.

The bridge runs the vendored suite unchanged. The outer PTY passes
keystrokes, including a single Tab, to the shell's controlling PTY.
GNU output passes through unchanged. For rubash and niu, the relay
reduces repaint frames to incremental echo so pexpect can synchronize on
the prompt and command text. It leaves the shell responsible for candidate
generation and listing. The inner PTY starts at 24 rows by 240 columns
before exec so readline cannot first sample the default width. The decoder
keeps partial frames across reads, including a split after the second CR.

## Readline insertion probes

The owner is GNU Bash `9c465866`, `lib/readline/complete.c:1924
append_to_match()`. Lines 1955–1967 handle directory marking independently
of space suppression. Lines 1976 and 1983 append the ordinary suffix only
at end of line. The standalone editor in `src/script_driver/mod.rs` now
removes the engine's directory marker before quoting, applies the
line-editor setting, and respects the text after point.

From the repository root, source this file in an interactive shell with
`--norc`, `TERM=dumb` and `INPUTRC=/dev/null`.

```bash
complete -W 'apple' fruit
complete -o filenames -o nospace -W 'scripts' dir
complete -o filenames -W 'scripts' folder
```

Send each input followed by Tab, then abort the line with Ctrl-C.
The last two rows follow `bind 'set mark-directories off'`. The table
shows raw PTY echo using Python byte escapes. The patched rubash echo
matched the GNU column.

| Input | GNU 5.3.20 | rubash 23578509e |
| --- | --- | --- |
| `fruit aX\x02` | `fruit aX\x08ppleX\x08` | `fruit aX\x08pple X\x08` |
| `dir sc` | `dir scripts/` | `dir scripts/` |
| `folder sc/\x02` | `folder sc/\x08ripts/\x08` | `folder sc/\x08ripts//\x08` |
| `folder sc` | `folder scripts` | `folder scripts/` |
| `folder 'sc` | `folder 'scripts` | `folder 'scripts/` |

The probes are additional regressions. They are excluded from the upstream
test counts.

## Single-Tab listing in niu

With the suite's `test/config/inputrc`, `PS1=/@`, `TERM=dumb` and
`NIU_COMPLETION_STYLE=gnu`, register `complete -W 'foo bar' testcmd`.
Send `testcmd ` and one Tab, then a second Tab separately. Raw output
from the inner PTYs shows:

| Shell | First Tab | Second Tab |
| --- | --- | --- |
| GNU | `testcmd \r\nbar\r\nfoo\r\n/@testcmd ` | repeats list |
| niu | redraws `/@testcmd ` only | draws `bar  foo` on row 24 |

The suite requests `show-all-if-ambiguous on` and
`completion-display-width 0`. In [niu's GnuMenu::apply_activate](https://github.com/unixwin/niubash/blob/8103624ebff275028ff01204e1e3239be7ca0ad3/crates/niubash-runtime/src/completion/gnu_menu.rs#L665-L699)
an ambiguous first attempt deactivates the menu. This explains the
probe and is one cause of empty results. It does not explain every
empty assertion. Fixing this menu requires a change in niubash. The
bridge does not inject a second Tab or construct a candidate list.

## Fixes from the first full run

- `unit/test_unit_split.py` failed in `test_1`, `test_2`, `test_3` and
  `test_protect_from_IFS`. The caller forwards all but its final argument
  using `"${@:1:$#-1}"`. With one parameter, GNU `subst.c:3745 pos_params`
  returns no words. The empty-word check in
  `command_prepare/word_shape/quote_and_null.rs` was consulting the
  original argument count. It now distinguishes a slice from the full
  list at the empty-result check (`subst.c:12026 expand_word_internal`),
  without re-evaluating arithmetic. A separate empty quote is preserved.
- `unit/test_unit_compgen_filedir.py::TestUnitCompgenFiledir::test_18`
  failed for both functions. GNU `lib/readline/complete.c:1836
  make_quoted_replacement` decides whether quoting is needed. Then
  `bashline.c:4394 bash_quote_filename` calls `lib/sh/shquote.c:258
  sh_backslash_quote` with the default table for full quoting. The
  unquoted insertion path now shares the table used by printf. For
  `_f() { COMPREPLY=('[x]'); }; complete -o filenames -F _f f`,
  typing `f \[x` and Tab echoed `b'f \\[x] '` before the change and
  `b'f \\[x\\] '` on GNU and the fixed build.
- The same module's `test_25` exposed a relay error. Unix rubash emits
  incremental echo before switching to a full repaint when replacing
  text. The relay now remembers the plain prompt line so it can back up
  over the replaced suffix. The focused rerun passed both parameters.
- niu can coalesce typed text and Tab in one redraw. The relay gives
  the command a chance to paint before forwarding a Tab received in
  the same chunk. This wait is bounded at 500 ms. If no frame arrives,
  it still forwards the keystroke. A PTY regression verifies byte order.

The positional probe was run from a script file:

```bash
f() { printf 'argc=%d\n' "$#"; for x; do printf '<%s>\n' "$x"; done; }
g() { f "${@:1:$#-1}" arr "${@:$#}"; }
g one
```

GNU and fixed rubash printed `argc=2\n<arr>\n<one>\n`. The original
rubash printed `argc=3\n<>\n<arr>\n<one>\n`.

## Recording details

The host was captain-tailnet, Linux x86-64, with Python 3.12.14,
pytest 9.2.0, pexpect 4.9.0 and pytest-xdist 3.9.0. The three legs used
the runner's `run` function with 8 GNU workers, 8 rubash workers and 12
niu workers. The target legs overlapped. The CLI runs them sequentially
with the same worker count by default. Timing, worker assignment and host
tools can change outcomes.

GNU Bash was compiled from the repository's pinned submodule on Linux.
The system Bash 5.2 was only used as a driver. Both targets used Cargo's
dev profile with optimization level 1 and debug info disabled. niu
1.5.9 came from `unixwin/niubash@8103624e`, with its path override
pointing to this checkout. The standalone incremental build retained
its base revision banner. The exact binaries used were:

| Leg | SHA-256 |
| --- | --- |
| GNU Bash 5.3.20 | `bc24c5c14d4dc61ce4e4f911528be938d77ab2bb0ba7b2c50f1509b91aaab2c0` |
| rubash with the fixes in 59c08d172 | `44fef0af6962c71dc471f0faae9e080e9288c60fcd48346b3b33e9ee7b56c4e7` |
| niu linked against 59c08d172 | `6b6458ac6fde25b1d0559cfd1d5e26e34781590b3c547b8380aa29edcfe156d8` |

An initial GNU run had 52 fixture timeouts with the beginning of the
`source .../config/bashrc` echo truncated. None recurred after moving
the window-size initialization before exec. Of the final GNU failures,
22 were timeouts, including 19 waiting for the prompt after Ctrl-C.

The two focused rubash modules (`test_unit_split` and
`test_unit_compgen_filedir`) passed 78 of 82 cases. Both parameters
of `test_28_dot_3` and `test_29_dotdot` still diverge on parent-directory
completion. The Python command module passed 19 of 19 on a separate
rerun, including `test_9` (failed in the full run) and `test_bb`
(skipped there). The matrix retains the full run throughout.
