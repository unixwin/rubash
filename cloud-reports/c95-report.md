# C95 · Namerefs and array subscripts (B11–B16)

Branch `codex/c95-b54-nameref-subscript` starts from `origin/main`
`305f14c0d43e6380fdd6825da6b3515f0367f0a2`. I ran the six probes first
on a clean `cargo build --locked --bin rubash` at that commit. All six
differed from the supplied GNU Bash 5.4-devel results.

## Verdicts

All six probes matched the supplied 5.4-devel stdout, stderr and exit
status at implementation commit `b7a30ebf0`. No item was already aligned
or blocked. The shipping version remains GNU Bash 5.3.20.

| Item | Verdict | Scope |
| --- | --- | --- |
| B11 | implemented | The declaration option check rejects a bare name that would acquire both attributes. Existing nameref redeclarations and valued operands retain their 5.3 paths, including `nameref23.sub`. |
| B12 | implemented | Integer binding on an unresolved nameref rejects a valid name that would become a decimal. The diagnostic names the original operand. Already invalid operands and assignments through a resolved reference retain their previous handling. |
| B13 | implemented | The local associative conversion already cleared the flag on main. It now warns when the unset reference belongs to the same frame. |
| B14 | implemented | Restoring the temporary environment preserves the new local’s nameref flag. The variable stays exported, writes reach the target and the local disappears on return. |
| B15 | implemented | The parser rejects a literal empty subscript on a read in an arithmetic expansion when the expression survives expansion and quote removal unchanged. The error points to the start of the name. Assignment targets, arithmetic commands and subscripts emptied by expansion keep their 5.3 behavior. |
| B16 | implemented | A negative subscript past the start of a populated indexed array warns during parameter expansion. The read still yields an absent element. Scalar, empty-array, arithmetic and write paths retain their previous diagnostics. |

## GNU source and scope

The vendored tree is Bash 5.3.20 at `9c465866`. The T73 column at
`fbf370326d` defines the six exceptions. These source locations identify
the 5.3 owners, with the corresponding devel revisions from the ledger.

| Item | Vendored GNU owner | Devel revision |
| --- | --- | --- |
| B11 | `builtins/declare.def:222 declare_invalid_opts`, called at line 409 after the listing paths | `a451bfc3` |
| B12 | `builtins/declare.def:261 declare_internal` (1027–1039), `variables.c:2905 make_variable_value` and `variables.c:3320 bind_variable_value` (3353) | `3160c0b8`, `6a48b39b` |
| B13 | `builtins/declare.def:261 declare_internal` (639–642), `variables.c:2865 make_local_assoc_variable` | `403b32fa`, `c299f535` |
| B14 | `builtins/declare.def:261 declare_internal` (645–667), `variables.c:2579 make_local_variable` (2604–2630, 2691–2735) | `c299f535` |
| B15 | `expr.c:1319 readtok` (1350–1369), `expr.c:1150 expr_streval` (1183, 1227) | `19133527` |
| B16 | `arrayfunc.c:1483 array_value_internal` (1576–1586, INDEX_ERROR at 1463) | `19133527` |

## Probe protocol

Each script ran in its own process with `"$SH" --noprofile --norc -c "$script" p`,
empty stdin, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, `TERM=dumb` and
a fresh directory as both working directory and `HOME`. Each triple is
`[stdout, stderr, exit]` with the two byte streams encoded separately as JSON
strings. No trimming or newline conversion was applied.

- B11 `declare -ni n`
- B12 `declare -n a; declare -i a=x`
- B13 `f(){ local -n a; local -A a; declare -p a; }; f`
- B14 `f(){ x=y local -n x; local -p x; }; f`
- B15 `echo $((a[]))`
- B16 `a=(x); echo "${a[-2]}"`

### Rubash on main

```text
B11 ["", "", 0]
B12 ["", "", 0]
B13 ["declare -A a\n", "", 0]
B14 ["declare -x x=\"y\"\n", "", 0]
B15 ["0\n", "p: line 1: a[]: bad array subscript\np: line 1: a[]: bad array subscript\n", 0]
B16 ["\n", "p: line 1: a: bad array subscript\n", 0]
```

### Rubash on the branch

```text
B11 ["", "p: line 1: declare: cannot use -n with -i\n", 2]
B12 ["", "p: line 1: declare: x: expands to invalid variable name for name reference\n", 1]
B13 ["declare -A a\n", "p: line 1: warning: a: removing nameref attribute\n", 0]
B14 ["declare -nx x=\"y\"\n", "", 0]
B15 ["", "p: line 1: a[]: bad array subscript (error token is \"a[]\")\n", 1]
B16 ["\n", "p: line 1: warning: a: bad array subscript\n", 0]
```

The incremental binary kept an earlier revision stamp. A clean build with
`cargo build --locked --bin rubash --target-dir target/c95-verify` reported
`b7a30ebf0` and reproduced the same triples with both `-c` and LF-terminated
script files named `p`.

I also compared 30 neighboring cases against the saved main binary.
All 30 matched on both streams and status. These covered existing
references, valued declarations, temporary assignments, local scope,
computed subscripts, writes, scalar and empty-array reads, and sparse
and associative lookups.

### GNU Bash 5.3.20 cross-check

This Linux environment has no WSL installation. I built the vendored GNU
tree out of source and ran both the command form and LF-terminated script
files named `p`. Both runs reproduced the ledger’s 5.3 column.

```text
B11 ["", "", 0]
B12 ["", "", 1]
B13 ["declare -An a\n", "", 0]
B14 ["", "p: line 1: local: x: not found\n", 1]
B15 ["0\n", "p: line 1: a[]: bad array subscript\np: line 1: a[]: bad array subscript\n", 0]
B16 ["\n", "p: line 1: a: bad array subscript\n", 0]
```

## Existing tests

Ran the same bounded Rust selection on unmodified main and on the branch.
The filters are alternatives. The two dedicated targets were also run
without filters, so their counts are shown separately.

```sh
timeout -k 10s 650s cargo test --locked --lib --tests --no-fail-fast -- \
  nameref declare local_ array assoc subscript arith tempenv temp_env integer
timeout -k 5s 180s cargo test --locked --test gnu_deferred_arrays \
  --test gnu_subscript_order --no-fail-fast
```

| Run | Passed | Failed | Ignored | Cargo exit |
| --- | ---: | ---: | ---: | ---: |
| Main, filtered | 3,118 | 49 | 6 | 101 |
| Branch, filtered including six new tests | 3,124 | 49 | 6 | 101 |
| Main, both dedicated targets | 9 | 0 | 0 | 0 |
| Branch, both dedicated targets | 9 | 0 | 0 | 0 |

**No failures were added or removed.** No existing test or expected
output was edited. Two existing failures in `compat_expand`,
`array_negative_index` and `array_negative_sparse`, expect a literal
`bash` prefix and 5.3 wording. Main printed the executable path. The
branch still prints that path and adds the B16 warning label. The other
47 failures produced identical assertion output after excluding test
thread IDs.

### Main and branch failure sets

Main and branch had identical failures by target and full Rust test name.
Each list applies to both runs. All other selected targets had empty
failure sets on both runs.

#### `compat_expand` · 21 on main and 21 on the branch

```text
oils_spec_arith_regressions::arith_double_subscript
oils_spec_arith_regressions::arith_dynamic_parsing
oils_spec_arith_regressions::arith_invalid_const_B_fresh
oils_spec_arith_regressions::arith_invalid_lvalue_array
oils_spec_arith_regressions::arith_invalid_lvalue_paren
oils_spec_arith_regressions::arith_invalid_lvalue_twice
oils_spec_arith_regressions::arith_no_float
oils_spec_arith_regressions::arith_nounset
oils_spec_arith_regressions::arith_quoted_const
oils_spec_arith_regressions::arith_str_elem_space
oils_spec_arith_regressions::arith_undef_elem_nounset
oils_spec_array_regressions::array_assign_in_cmd_position
oils_spec_array_regressions::array_len_index_transform
oils_spec_array_regressions::array_multi_subscript
oils_spec_array_regressions::array_neg_index_assign_err
oils_spec_array_regressions::array_negative_index
oils_spec_array_regressions::array_negative_sparse
oils_spec_array_regressions::array_set_elem_to_array
oils_spec_array_regressions::array_unset_neg_oob
oils_spec_bracket_shift_regressions::test_a_eq_noninteger
oils_spec_bracket_shift_regressions::test_no_recursive_arith
```

#### `executor_tests` · 9 on main and 9 on the branch

```text
command_chaining::part_009::test_groups_assignment_does_not_override_dynamic_array
command_chaining::part_009::test_groups_at_expands_as_dynamic_array_words
command_chaining::part_009::test_groups_expands_as_dynamic_array
command_chaining::part_025::test_dirstack_expands_as_dynamic_array
command_chaining::part_048::test_read_invalid_array_name_falls_back_to_scalar_names
command_chaining::part_053::test_export_f_marks_function_for_declare_export_listing
command_chaining::part_054::test_declare_plus_fx_clears_exported_function_attribute
command_chaining::part_066::test_indirect_array_pattern_removes_prefixes_and_suffixes
command_chaining::part_066::test_indirect_groups_array_reference_expands_dynamic_values
```

#### `issues_0001_0399` · 6 on main and 6 on the branch

```text
issue390_parse_error_wording_regressions::q1_arith_brackets_are_evaluator_data
issue390_parse_error_wording_regressions::q1_arith_eof_names_close_paren_at_open_line_rc2
issue390_parse_error_wording_regressions::q2_subscript_quote_eof_names_the_quote
issue413_caseerr_batch2_regressions::dparen_verdict_arithmetic_side_stands
issue413_caseerr_batch2_regressions::form1_dparen_compound_subscript_eof_from_paren
issue413_caseerr_batch2_regressions::form3_compound_subscript_swallows_close_paren
```

#### `issues_1000_1299` · 13 on main and 13 on the branch

```text
issue636_atstar_compound::declare_route_message_fixed_status_with_635
issue637_eval_discard::empty_subscript_contained
issue860_assoc_empty_key_regressions::arith_empty_span_read_bare_name_once
issue860_assoc_empty_key_regressions::arith_empty_span_write_rejected
issue860_assoc_empty_key_regressions::arith_empty_sq_write_rejected
issue860_assoc_empty_key_regressions::arith_empty_token_read_twice_law
issue860_assoc_empty_key_regressions::arith_empty_token_write_invalid_identifier
issue860_assoc_empty_key_regressions::arith_multi_span_token_text_preserved
issue860_assoc_empty_key_regressions::arith_plus_eq_empty_param_no_store
issue860_assoc_empty_key_regressions::arith_plus_eq_empty_span_two_diags_no_store
issue860_assoc_empty_key_regressions::let_empty_param_write_invalid_identifier
issue860_assoc_empty_key_regressions::let_empty_sq_write_rejected
issue860_assoc_empty_key_regressions::plain_empty_span_write_rejected
```

## GNU test files

Ran the seven files below before and after with the repository’s
`scripts/true-baseline.sh` in a scratch copy on Linux. I pointed the
harness at the out-of-tree GNU 5.3.20 build, the Linux Rubash binary and
the test directory plus `/usr/bin:/bin` for the Rubash path. The Unix
branch of the Rust `zecho` helper needs a mutable buffer to compile.
I used `let mut bytes` in the scratch copy only. Both helper parity
checks passed all 26 comparisons. The 40-second per-process limits
held without timeouts.

The table counts stdout diff lines against GNU. I also compared the
stored stdout, stderr and status of each run directly across revisions.
All seven Rubash results were byte-identical before and after, including
the nonzero exits that match GNU. Each shell’s stderr matched the other’s
on every file.

| File | Main diff | Branch diff | GNU / main / branch exit |
| --- | ---: | ---: | --- |
| `nameref.tests` | 0 | 0 | 0 / 0 / 0 |
| `varenv.tests` | 16 | 16 | 0 / 0 / 0 |
| `array.tests` | 0 | 0 | 1 / 1 / 1 |
| `assoc.tests` | 0 | 0 | 0 / 0 / 0 |
| `quotearray.tests` | 0 | 0 | 0 / 0 / 0 |
| `arith.tests` | 0 | 0 | 1 / 1 / 1 |
| `arith-for.tests` | 8 | 8 | 0 / 0 / 0 |

Both GNU comparison failure sets were `{varenv, arith-for}`.
The `arith-for` differences are the executable name in diagnostics
redirected to stdout. The `varenv` differences include variable scope
and SIGPIPE trap listings.

The six focused tests in `tests/compat_expand/b54_nameref_subscript.rs`
passed. `python3 scripts/check-rustfmt.py` checked 39 targets and
`git diff --check` passed. Raw logs are local to
`target/issue-suites/results/c95/`.
