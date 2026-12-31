# C101 · Bash 5.4-devel read and input semantics

**All seven T73 probes match the supplied 5.4-devel captures byte for byte.** Five required changes. B37 and B38 already matched on unmodified `main` and their implementations were left alone.

The base is `305f14c0d43e6380fdd6825da6b3515f0367f0a2`, verified against `origin/main` before testing. The implementation ends at `4e127bb3d` on `codex/c101-b54-wave2-read-input`.

## Probe results

Each cell gives the observed Rubash `[stdout, stderr, exit]` as JSON. The final column also equals the T73 target.

| Item | Disposition | Unmodified main | Branch |
| --- | --- | --- | --- |
| B34 | Implemented | `["","",1]` | `["","",0]` |
| B35 | Implemented | `["","",1]` | `["","",0]` |
| B36 | Implemented | `["","p: line 1: read: 0,5: invalid timeout specification\n",1]` | `["ok\n","",0]` |
| B37 | Already aligned | `["","",12]` | `["","",12]` |
| B38 | Already aligned | `["a\n","",0]` | `["a\n","",0]` |
| B39 | Implemented | `["","",0]` | `["","p: illegal option -- x\n",0]` |
| B40 | Implemented | `["","",1]` | `["","",0]` |

I built Rubash with `cargo build --locked --bin rubash` and ran the literal probes on main before editing. Each probe used a fresh shell, empty initial stdin, isolated home, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb`. Ordinary cases used `--noprofile --norc -c` and argv[0] `p`. B34 and B35 used the supplied util-linux `script -qec` PTY pipelines and delays. B36 used `localedef --no-archive -i fr_FR -f UTF-8` with a private `LOCPATH` and `LC_ALL=fr_FR.UTF-8`. B37 used the delayed pipe into `--noprofile --norc --noediting -i` with stderr discarded. B40 used Linux procfs.

I also built native GNU Bash 5.3.20 from `third_party/bash` at `9c465866` on Debian x86-64. Its seven results matched the T73 5.3 column. For the five implemented cases they equal the main cells above. GNU 5.3.20 returned `["\u0007timed out waiting for input: auto-logout\n","",0]` for B37 and `["b\n","",0]` for B38. The supplied captures were the 5.4-devel oracle.

## Changes and scope

- **B34** · `b9cfb9bae` · In `src/executor/read_builtin.rs`, `execute_read` passes the count or non-newline delimiter request through `read_timeout_zero_status` and `read_timeout_zero_poll` in `src/executor/read_builtin/helpers.rs`. On Unix, `read_timeout_zero_poll_handle` holds the temporary one-character mode only while polling the selected handle. A following read still gets the pending character. GNU anchors are `builtins/read.def:226 read_builtin` (395–398), `lib/sh/input_avail.c:64 input_avail` and `lib/sh/shtty.c:148 ttfd_onechar`. Devel commits `fbd078be` and `25c6aa5b` define the mode selection.
- **B35** · `b9cfb9bae` · `enter_stdin_read_mode` in `src/executor/read_helpers/mod.rs` serves both `read_stdin_until` and `read_inherited_process_stdin` in `src/executor/read_io/streams/stdin_readers.rs`. The Unix `enter_console_line_mode` in `src/fd/unix.rs` installs the delimiter as VEOL and respects silent reads. The kernel handles editing and echo. Counted reads and the disabled EOL byte keep character mode. GNU anchors are `builtins/read.def:226 read_builtin` (570–612) and `lib/sh/shtty.c:103 tt_setonechar`, with devel changes `468e98e5` and `979ae783`.
- **B36** · `c09da5b24` · `parse_read_timeout` in `src/executor/read_builtin/helpers.rs` accepts the shell's numeric radix for fixed-point input and keeps existing dot spellings. The fallback is confined to `read -t`. GNU anchors are `builtins/read.def:226 read_builtin` (343) and `lib/sh/uconvert.c:60 uconvert`, with `2cdb2f9b`.
- **B39** · `1f613eab1` · `getopts_opterr_enabled` in `src/executor/getopts_enable.rs` suppresses diagnostics only for a complete decimal zero. Malformed, empty and unset values enable reporting. GNU anchors are `variables.c:6248 sv_opterr` and `builtins/getopt.c:114 sh_getopt`, with `468e98e5`.
- **B40** · `4e127bb3d` · `anonymous_heredoc` in `src/fd/unix.rs` checks Linux pipe capacity with `F_GETPIPE_SZ`, writes the document into a close-on-exec memfd and rewinds it. `large_document_file`, `bind_document_file` and `bind_command_fd0_input` in `src/executor/command_input_scope/mod.rs` share the descriptor and restore the outer input. `apply_external_stdin_redirect` in `src/executor/external_setup.rs` hands it directly to an external child. In `src/executor/command_prepare/mod.rs`, `conditional_document_file` and `execute_conditional_command_with_redirects` bind it before operand expansion. On main, the probe's child inherited `/dev/null`. To preserve main's handling of small redirects, `passive_document_word` in `src/executor/command_prepare/plain_concat.rs` limits speculative sizing in conditionals to literals and plain scalar reads. Conditional bodies requiring code execution retain their prior behavior. Existing transports remain the fallback if memfd is unavailable. GNU anchors are `redir.c:423 here_document_to_fd`, `execute_cmd.c:624 execute_command_internal` (854, 1152) and `execute_cmd.c:4132 execute_cond_command`, with `9b6349ef`.

Additional PTY checks verified termios restoration after success and timeout, silent input, array reads, a NUL delimiter, counts and non-consuming polls. Linux checks found pipe input at 65,536 bytes and anonymous input at 65,537 bytes. They verified the complete bytes, including the here-string newline, shared offsets, redirect ordering and restoration of an enclosing input. The committed regressions are in `tests/cli_tests/read_input.rs` and `tests/issues_5000_5199/issue5124_read_e_multiline_retention.rs`.

## Existing test comparison

The branch added no failures. Six Rust failures reproduced in both broad runs after removing a CLI environment collision. The one additional failure on main passed in isolation on both revisions. All six new regressions passed.

| Rust selection | Main passed / failed / ignored | Branch passed / failed / ignored |
| --- | --- | --- |
| Initial runs, including the exported scratch variable `D` | 1,550 / 9 / 7 | 1,557 / 8 / 7 |
| Same runs with only the CLI results replaced by clean reruns | 1,552 / 7 / 7 | 1,559 / 6 / 7 |
| Isolated Ctrl-C and issue 5124 PTY reruns, already counted above | 7 / 0 / 0 | 9 / 0 / 0 |

The following six failures make up the branch's clean failure set. Main also failed each one.

- `command_chaining::part_048::test_read_invalid_array_name_falls_back_to_scalar_names`
- `command_chaining::part_048::test_read_invalid_options_fail_with_status_two`
- `issue860_assoc_empty_key_regressions::arith_empty_span_read_bare_name_once`
- `issue860_assoc_empty_key_regressions::arith_empty_token_read_twice_law`
- `issue2662_read_high_byte_delimiter::read_d_high_byte_delimiter_file_redirect_control`
- `issue2750_conditional_followon_attribution_regressions::issue2750_operator_fragment_herestring_follower`

Main alone failed `issue1639_read_loop_eval_discard_regressions::issue1639_read_ctrl_c_discards_rest_of_line` in the broad run. Its PTY transcript included the echoed command. The isolated pass on both revisions gives no evidence of a fix here.

The initial runs also failed `compat_issue_regressions::heredoc_parameter_error_writes_to_stderr_and_continues` and `compat_issue_regressions::unquoted_heredoc_backslash_and_parameter_errors_match_bash` on both revisions. The runner had exported its scratch path as `D`, a variable those tests expect to be unset. With `D` removed, the entire filtered CLI target passed on main (42/42) and the branch (46/46).

### Rust selection and bounds

```bash
filters=(read_ getopts opterr heredoc here_string herestring here_doc redir_)
timeout -k 10 420 cargo test --locked -j 3 --no-fail-fast --lib \
  --test cli_tests --test compat_builtins --test compat_redir \
  --test heredoc_positional_at --test issues_0001_0399 --test issues_1000_1299 \
  --test issues_1500_1699 --test issues_2700_2799 --test issues_3000_3199 \
  --test issues_4200_4299 -- "${filters[@]}"
timeout -k 10 360 cargo test --locked --test executor_tests -- "${filters[@]}"
env -u D timeout -k 5 180 cargo test --locked --offline -j 2 --no-fail-fast \
  --test issues_1500_1699 --test issues_4200_4299 -- \
  issue5124_read_e_multiline_retention issue1639_read_ctrl_c_discards_rest_of_line \
  --test-threads=1
```

### GNU and BusyBox comparisons

- **GNU Bash 5.3.20** · `scripts/true-baseline.sh read getopts redir vredir heredoc` with 40 seconds per suite. The stdout difference set was `{read}` on both revisions. The same two diff lines came from the 10 µs case in `read7.sub` (GNU `1`, Rubash `timeout 1: ok`). Rubash stdout was identical between revisions in all five suites. All GNU and Rubash suite exit statuses were zero.
- **Harness setup** · The Linux run used a scratch copy of the harness with local repository and GNU binary paths, `RUB_OVERRIDE` pointing at the debug build and the fixture directory preceding `/usr/bin:/bin`. A staged copy of the Rust `zecho` helper needed a mutable byte buffer to compile on Linux. Helper parity passed 26/26 on both revisions. The first main `read` stress run logged 1,009 runtime write assertion messages on stderr. Repeating `read` on both builds under a child subreaper yielded seven stderr lines per build, no such messages and the same stdout difference. The harness scores stdout.
- **BusyBox** · `scripts/run-busybox-bash-difftest.sh` with LF-normalized scratch copies of `ash-read`, `ash-getopts`, `ash-heredoc` and `ash-redir`, bounded at eight seconds per case. The two result tables were byte-identical. Both had 57 passes and six differences out of 63 cases. Both difference sets were `ash-heredoc/heredoc_backslash1`, `ash-redir/redir7`, `ash-redir/redir8`, `ash-redir/redir_expand`, `ash-redir/redir_leak` and `ash-redir/redir_script`.

### Other checks and limitations

`git diff --check main` and rustfmt on the changed Rust files passed. `sh scripts/validate-semantic-map.sh` exited 1 on both revisions with identical output, listing 16 missing references to 13 distinct paths, including `src/executor/command_prepare.rs`. No harness, fixture or semantic map changes are included.

No ledger item was blocked. Testing used Linux with procfs and memfd support. Other operating systems and kernels denying memfd creation were outside the verification environment.
