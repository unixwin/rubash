# C100 · Bash 5.4-devel wave 2 strays A

The starting point was `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
A fresh build on unmodified main diverged on all four probes. The reference
build of the pinned `third_party/bash` revision `9c465866` (GNU Bash 5.3.20)
reproduced the 5.3 column both with `-c` and with script files. The 5.4
targets come from the supplied T73 captures.

## Probes

Each script ran in its own process with `--noprofile --norc`, then `-r` for
B28 and B29 only, then `-c SCRIPT p`. Stdin was empty. Each run had a fresh
HOME and working directory, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and
`TERM=dumb`. Results are JSON triples of stdout, stderr and exit status.

| Item | Result | Script | Main and GNU 5.3.20 | Branch, byte-equal to T73 5.4-devel |
| --- | --- | --- | --- | --- |
| B09 | Implemented | `BASH_COMPAT=42; s="<"; echo "${s//</\&lt;}"` | `["&lt;\n","",0]` | `["\\&lt;\n","",0]` |
| B10 | Implemented | `[[ - == [a-[:digit:]] ]]` | `["","",1]` | `["","",0]` |
| B28 | Implemented | `hash -p ls z` | `["","",0]` | `["","p: line 1: hash: ls: restricted\n",1]` |
| B29 | Implemented | `BASH_CMDS[z]=ls` | `["","",0]` | `["","p: line 1: z: restricted\n",0]` |

B09 uses one literal backslash before the ampersand after decoding the
brief's Markdown escapes. The target stdout bytes are `5c 26 6c 74 3b 0a`.

## Changes

### B09 · Quoted legacy replacements (`2cdb2f9b`)

In `third_party/bash/subst.c:9362 parameter_brace_patsub`, lines 9430–9444
select the replacement expansion by compatibility level and outer quote
state. See also `subst.c:3891 quote_string_for_repl` and
`subst.c:9152 shouldexp_replacement` for the subsequent treatment of escapes.

In `src/executor/expand_braced_replacement/mod.rs`,
`expand_braced_replacement_parameter` passes the outer quote state into
`expand_patsub_replacement_text`. In the existing compatibility level ≤42
path with `patsub_replacement` enabled, `mark_patsub_replacement_quotes_compat42`
and `quote_scan.rs::push_unquoted_escape_compat42` protect both characters
of a quoted `\&` through match substitution. The marker encoding is unchanged.
The list callers supply their own quote state in `src/executor/arrays/executor.rs`
(`array_pattern_word_values`), `src/executor/command_substitution_values/mod.rs`
(`positional_modified_word_values`) and
`src/executor/assignment_expansion/compound/mod.rs`
(`expand_compound_positional_at_assignment_impl`). A comparison of 214
replacement controls in arguments and assignments found no other changes
in that sample.

### B10 · Hyphen next to a POSIX class (`6edfd0bf`)

In `third_party/bash/lib/glob/sm_loop.c:398 BRACKMATCH`, the range logic
at line 568 can consume the opening bracket of a class. The class boundary
is defined by `lib/glob/sm_loop.c:383 PARSE_SUBBRACKET`.

In `src/executor/conditional/pattern.rs`, `case_bracket_expression_matches_with_case`
now calls `bracket_range_end` for plain and escaped range starts. A complete
class after the hyphen leaves three independent members for the matcher.
The lookahead remembers the first closing bracket so repeated incomplete
prefixes take linear time. An extra regression test covers an incomplete
class followed by an escaped `]` and a valid class in the same expression.
A separate comparison of 540 control patterns against nine candidate
characters each gave identical results on both revisions.

### B28 · Restricted hash insertion (`edeabcfb`)

In `src/builtins/hash/mod.rs::execute_with_io_and_functions`, restricted
`hash -p` now rejects a resolved bare pathname before adding a mapping.
The check retains the order of `third_party/bash/builtins/hash.def:81 hash_builtin`
after usage checks, reset and target listing. An unresolved bare name still
reports `not found` as on main. Slash-containing paths still report `restricted`.

### B29 · Restricted BASH_CMDS assignment (`edeabcfb`)

The live array setter corresponds to `third_party/bash/variables.c:1715 assign_hashcmd`.
The diagnostic form follows `builtins/common.c:286 sh_restricted`.
In `src/executor/dynamic_arrays/assoc_and_declare/dynamic_assoc.rs`,
`assign_bash_cmd` reports the key through the assignment diagnostic sink
and skips both table and lookup cache writes. The assignment retains its
status. The callers are `route_dynamic_assoc_entries` in that file,
`src/executor/array_assignment_exec.rs::execute_array_element_assignment`
and `src/executor/temporary_assignments/entry.rs::apply_shell_assignment`.
The restriction applies to live element, compound and scalar writes.
An ordinary variable created after `unset BASH_CMDS` keeps its previous behavior.
All 24 hash and dynamic-array controls matched main. A separate restricted
overwrite check confirmed that an existing mapping for `ls` still resolved
to `/usr/bin/ls` after `BASH_CMDS[ls]=cat`.

## Rust regression comparison

The same test selection ran on unmodified main and on `5fd650f4d`. Both
returned Cargo status 101. Comparing test names and failure names found
no additions to or removals from the failure set. The ten new tests in
`tests/cli_tests/bash54_patterns_and_hash.rs` also ran separately and passed.
`cargo build --locked --bin rubash` and `python3 scripts/check-rustfmt.py`
succeeded.

| Revision | Existing passed | Existing failed | New passed | New failed |
| --- | ---: | ---: | ---: | ---: |
| Main | 731 | 17 | — | — |
| Branch | 731 | 17 | 10 | 0 |

The 17 failures below are the complete set on **both main and the branch**.

```text
command_chaining::part_022::test_hash_p_without_name_prints_table
command_chaining::part_024::test_parameter_replacement_matches_literal_backslashes
issue390_parse_error_wording_regressions::q1_arith_brackets_are_evaluator_data
issue804_restricted_redirect_command_regressions::ambiguity_precedes_the_restricted_refusal_everywhere
issue804_restricted_redirect_command_regressions::write_directions_are_refused_regardless_of_target
oils_spec_bracket_shift_regressions::shift_invalid_arg
oils_spec_bracket_shift_regressions::test_a_eq_noninteger
oils_spec_bracket_shift_regressions::test_bracket_syntax_errors
oils_spec_bracket_shift_regressions::test_dash_ef
oils_spec_bracket_shift_regressions::test_extra_args
oils_spec_bracket_shift_regressions::test_looks_like_octal
oils_spec_bracket_shift_regressions::test_lparen_foo_runtime_error
oils_spec_bracket_shift_regressions::test_negative_octal_etc
oils_spec_bracket_shift_regressions::test_no_octal_in_bracket
oils_spec_bracket_shift_regressions::test_no_recursive_arith
oils_spec_bracket_shift_regressions::test_t_invalid
oils_spec_bracket_shift_regressions::test_unquoted_empty_var
```

The Linux comparison used an isolated Cargo target directory and the
following selection.

```sh
CARGO_TARGET_DIR=target/c100 CARGO_PROFILE_DEV_DEBUG=0 \
timeout -k 10s 600s cargo test --locked --no-fail-fast --lib \
  --test issues_0001_0399 --test issues_1000_1299 --test issues_1500_1699 \
  --test issues_2000_2299 --test issues_2700_2799 --test issues_3000_3199 \
  --test issues_4200_4299 --test compat_expand --test compat_builtins \
  --test executor_tests --test regression --test cli_tests -- \
  patsub pattern_replace parameter_replace braced_replacement bracket \
  posix_class class_name conditional::pattern glob:: restricted hash \
  bash_cmds dynamic_assoc issue1107 issue1109 issue3211 issue3573
```

## Upstream comparison

Both 83-suite runs used the same bounded Linux adaptation of
`scripts/true-baseline.sh`. The reference was GNU Bash 5.3.20 built from
the pinned submodule. Each revision used its own fixture and result
directories, its saved Rubash binary and a native Linux PATH. The harness
compares stdout with the GNU reference and records stderr and status
separately. These comparisons cover the shipping baseline outside the
four T73 probes.

The Windows/WSL runner expects a fixed GNU binary path. I used a temporary
copy pointed at the local build. The Unix branch of the `zecho.rs` test
helper needs a mutable byte vector for `truncate` (Rust E0596). I applied
`let mut bytes` only in the temporary helper copy. All 26 helper parity
checks passed on each revision. The checkout's harness and helpers are
unchanged.

The default fixture lacks the loadables Makefile. Both sides initially
exited 2 in `glob-bracket`, so I reran that suite on both revisions with
`BUILD_DIR` set to the configured GNU build directory. All 103 stdout lines
matched GNU on each run, stderr was empty and the exit status was 0.

The first branch run inherited a different `SIGPIPE` disposition from
the process that reaped test children. The only count differences were
`trap` (7 to 0) and `varenv` (16 to 12). The differing lines printed
`trap -- '' SIGPIPE`. Rerunning both with the same inherited signal
setting as main reproduced 7 and 16 respectively.

With those fixture and signal settings matched, the same 14 suites had
stdout differences on main and the final branch. The other 69 had zero
differing lines. The counts below are the harness's differing stdout lines
against GNU 5.3.20. All suite exit statuses matched between revisions and
no suite timed out.

| Suite | Main | Branch |
| --- | ---: | ---: |
| `arith-for` | 8 | 8 |
| `builtins` | 108 | 108 |
| `glob` | 20 | 20 |
| `intl` | 4 | 4 |
| `invocation` | 22 | 22 |
| `more-exp` | 12 | 12 |
| `new-exp` | 8 | 8 |
| `posixexp` | 3 | 3 |
| `posixpipe` | 2 | 2 |
| `read` | 2 | 2 |
| `tilde` | 6 | 6 |
| `trap` | 7 | 7 |
| `type` | 9 | 9 |
| `varenv` | 16 | 16 |

## Blockers

None. The 5.4-devel comparison uses the provided captures. No 5.4-devel
binary was required. Local logs are under `target/issue-suites/results/c100/`
and are excluded from the branch.
