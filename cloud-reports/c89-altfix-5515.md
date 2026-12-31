# Alternative fix for rubash #5515

**The branch matches GNU Bash on all 4 original scripts and all 40 DEBUG spacing and status probes.** Of 298 neighboring scripts, 293 match. All 5 remaining differences also occur on main. No previously matching stdout, stderr or exit status diverged.

## Revisions and reference shell

| Input | Revision |
| --- | --- |
| Fetched main and branch point | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| [PR #5515](https://github.com/unixwin/rubash/pull/5515) head | `eff0ed0d8d6cc4ae75d6e919e2ec091c24ed8d81` |
| PR merge base with main | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| Tested code on `codex/c89-altfix-5515` | `5c6babb163f4835b2036bfb944e9910a30e031bb` |
| Vendored `third_party/bash` | `9c465866b7d849378369ef700cbe2965aa9691e3` |

I ran `git fetch origin main` and `git fetch origin pull/5515/head`, checked the GitHub head SHA, and read the description, discussion, commit and full three-dot diff. The GitHub issue view of #5515 describes the four divergences directly. I found no separate linked issue for them. I built the fetched PR and main in detached worktrees and implemented the fix on a new branch from main.

The reference for every differential result below was **GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)**, built here from the pinned source with `./configure --without-bash-malloc` and `make -j2 bash`. This is a Linux script-file comparison. WSL and the owner's installed reference were unavailable. The system shell, **GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) — UNCALIBRATED**, was excluded as a comparison reference.

## Original failures

Each script started with `trap 'echo "<$BASH_COMMAND>"' DEBUG`. Each output cell below uses a space between successive output lines. Both the PR and the alternative produced the GNU column byte for byte. Stderr was empty and exit statuses were identical across all four executables.

| Script after the trap | Main stdout | GNU, PR and alternative stdout | Status |
| --- | --- | --- | ---: |
| `((1+1)); (( 2 + 2 ))` | `<(( 1+1 ))> <(( 2 + 2 ))>` | `<((1+1))> <(( 2 + 2 ))>` | 0 |
| `for ((i = 0; i<1; i++)); do :; done` | `<i = 0> <i<1> <:> <i++> <i<1>` | `<((i = 0))> <((i<1))> <:> <((i++))> <((i<1))>` | 0 |
| `for ((;;)); do break; done` | `<break>` | `<((1))> <((1))> <break>` | 0 |
| `x=a; [[ $x && ! y ]]` | `<x=a> <[[ $x && ! y ]]>` | `<x=a> <[[ -n $x && ! -n y ]]>` | 1 |

## Exit-status regression on the PR head

I ran each spelling in a fresh process. The trap selects a distinct exit status for each exact string.

```bash
trap 'echo "<$BASH_COMMAND>"; case "$BASH_COMMAND" in "(())") exit 41 ;; "((  ))") exit 42 ;; esac' DEBUG
((  ))
```

| Body between the delimiters | GNU stdout / status | Main stdout / status | PR stdout / status | Alternative stdout / status |
| --- | --- | --- | --- | --- |
| Empty | `<(())>` / 41 | `<((  ))>` / 42 | `<(())>` / 41 | `<(())>` / 41 |
| One space | `<(( ))>` / 1 | `<((  ))>` / 42 | `<(())>` / 41 | `<(( ))>` / 1 |
| Two spaces | `<((  ))>` / 42 | `<((  ))>` / 42 | `<(())>` / 41 | `<((  ))>` / 42 |
| Three spaces | `<((   ))>` / 1 | `<((  ))>` / 42 | `<(())>` / 41 | `<((   ))>` / 1 |
| Tab, shown as `\t` | `<((\t))>` / 1 | `<((  ))>` / 42 | `<(())>` / 41 | `<((\t))>` / 1 |

Main pads every blank body to two spaces. The PR tests `raw.trim().is_empty()` and falls back to the empty normalized expression, so the two-space case regresses from 42 to 41. The arithmetic command alone evaluates to zero and returns status 1 for both spellings. The observed status change comes from the DEBUG action.

A second probe used `shopt -s extdebug` and `trap '[[ "$BASH_COMMAND" != "((  ))" ]]' DEBUG`. A false trap condition skips execution. For **two spaces / empty**, GNU and the alternative returned **0 / 1**, main returned **0 / 0**, and the PR returned **1 / 1**. The exact two-space match with an explicit `exit 47` likewise returned 47 on GNU, main and the alternative, and 1 on the PR.

## Implementation

- `src/parser/ast_print.rs` now shares the raw arithmetic spelling across the command-text, function and command-substitution printers. A present raw body always wins, even when it contains only blanks. The fallback is for missing source text. GNU source references are `parse.y:4963 parse_arith_cmd`, `print_cmd.c:871 print_arith_command` and `execute_cmd.c:3893 execute_arith_command`.
- `src/executor/compound_exec/control_flow/arith_loop.rs` checks for DEBUG at each reached init, test and step. It uses the raw section, skips leading blanks, preserves trailing whitespace, applies the existing quote-removal operation and prints omitted sections as `((1))`. A break stops the loop before the step fires. The evaluator and its fast paths are unchanged. See `make_cmd.c:240 make_arith_for_command`, `execute_cmd.c:3163 eval_arith_for_expr`, `execute_cmd.c:3219 execute_arith_for_command` and `subst.c:3981 expand_arith_string`.
- The shared conditional renderer recognizes a bare word by its position between term boundaries. This removes a second operator table, preserves quoted operands and accounts for repeated negation. The command-substitution printer uses the same formatting and separates a leading parenthesis from the substitution opener. See `parse.y:5080 cond_term`, `print_cmd.c:881 print_cond_node`, `execute_cmd.c:4132 execute_cond_command`, `parse.y:4451 parse_comsub` at line 4636 and `print_cmd.c:164 print_comsub`.

## Measurements

A match requires the same process exit status and byte-identical stdout and stderr for the same LF-terminated file. The replay used a fresh process per shell, a clean environment with `LC_ALL=C`, stdin from `/dev/null` and a four-second timeout. No script timed out. Exact duplicate scripts were counted once.

| Script family | Unique scripts | Main matches | PR matches | Alternative matches | New differences vs main |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original PR probes | 4 | 0 | 4 | 4 | 0 |
| DEBUG spacing and status | 40 | 12 | 26 | 40 | 0 |
| Neighboring trap, conditional and arithmetic cases | 298 | 44 | 269 | 293 | 0 |
| **Total** | **342** | **56** | **299** | **337** | **0** |

The 40 regression scripts include 12 bodies under each of three traps, plus two `extdebug` and two exact-match exit scripts. Counting status alone, main differed on 11 of the 40, the PR on 9 and the alternative on 0. The neighboring set includes DEBUG, ERR, EXIT, trap installation and removal, function and subshell tracing, loops, quoted terms, arithmetic side effects, tracing and plain execution.

### Remaining differences on main, PR and branch

- `debug_for_expansion`, `debug_for_subst` and `debug_for_mutate` expose expansion order. GNU expands the arithmetic header before DEBUG. Rubash still shows the parameter or command substitution literally. A trap changing `x` can therefore affect the value later evaluated for `i=$x`. The fix avoids running substitutions twice just to display them.
- `debug_redirect` runs `((1)) >/dev/null; [[ x ]] >/dev/null`. Rubash still includes the redirect in the displayed command and fires DEBUG before applying it. GNU sends the trap output to the redirected descriptor.
- `quoted_n` runs `[[ "-n" && "-z" ]]`. The alternative's trace matches GNU. All three Rubash builds return 1 where GNU returns 0. This is the only remaining neighboring status difference on the branch.

### Rust tests

The sole test file in the PR diff was **`tests/fuzzfix3_trap_bash_command_text.rs`**. I supplied that file unchanged for the main and branch runs, verified the same Git blob `d854f905d089be64b05e67f8863f3e5241fd03f7` on all three trees, and ran `cargo test --offline --locked --test fuzzfix3_trap_bash_command_text`. The PR file was temporary. The permanent coverage lives in `tests/cli_tests/trap_command_text.rs` and checks stdout, stderr and status.

| Test target | Main passed / failed | PR passed / failed | Alternative passed / failed |
| --- | ---: | ---: | ---: |
| Exact PR file | 0 / 4 | 4 / 0 | 4 / 0 |
| `cli_tests trap_command_text` with the same new tests supplied to main | 0 / 9 | Not run | 9 / 0 |
| Existing focused Rust tests | 143 / 0 | Not run | 143 / 0 |

I used `CARGO_PROFILE_DEV_DEBUG=0` and `cargo build --locked --offline --bin rubash`. These are the additional test commands, with each target bounded by a timeout.

```sh
cargo test --locked --offline --test cli_tests trap_command_text
cargo test --locked --offline --test issues_0001_0399 -- issue521_extdebug_debug_skip issue202_declare_f_redirect issue548_arith_for
cargo test --locked --offline --test issues_1000_1299 -- issue607_arith_for_loop_machinery issue681_debug_trap issue797_bash_preexec_debug_trap issue1473_debug_trap
cargo test --locked --offline --test issues_2700_2799 -- issue2969_debug_trap_break_continue issue2749_arith_for_attribution
cargo test --locked --offline --test issues_2700_2799 -- issue2987_respawn_conditional_word_quoting
cargo test --locked --offline --test issues_3000_3199 -- issue3543_bad_substitution_comsub_canonical
cargo test --locked --offline --test parser_tests arithmetic
cargo test --locked --offline --test compat_redir
```

The existing targets above ran 12, 11, 36, 10, 3, 19 and 52 tests respectively on each revision. Windows-only tests were excluded by the Linux build. `python3 scripts/check-rustfmt.py` and `git diff --check` passed. `sh scripts/validate-semantic-map.sh` returned 1 on both main and the branch with byte-identical diagnostics for pre-existing missing paths, including `src/invocation.rs`. I did not run the full workspace or WSL compatibility suites.

<details>
<summary>Reproduce all differential probes with Python 3</summary>

Save the following block as `replay.py` and pass the four executable paths in the order shown. I ran this replay in the Cloud checkout. Its arrays are ordered main, PR, alternative. The assertion checks each previously matching output stream and status independently.

```python
# python3 replay.py /path/to/gnu/bash /path/to/main /path/to/pr /path/to/branch
import itertools, os, subprocess, sys, tempfile
from pathlib import Path

gnu, main, pr, branch = [Path(p).resolve() for p in sys.argv[1:]]
trace = """trap 'echo "<$BASH_COMMAND>"' DEBUG\n"""
groups = {key: {} for key in ("original", "spacing", "neighbors")}
seen = set()

def add(group, name, script):
    if script not in seen:
        groups[group][name] = script
        seen.add(script)

add("original", "compact", trace + '((1+1)); (( 2 + 2 ))')
add("original", "loop", trace + 'for ((i = 0; i<1; i++)); do :; done')
add("original", "omitted", trace + 'for ((;;)); do break; done')
add("original", "term", trace + 'x=a; [[ $x && ! y ]]')

bodies = ["", " ", "  ", "   ", "\t", " \t ", "0", "1", "  1  ", " 1", "1 ", "  1 +  2 "]
choose = 'trap \'echo "<$BASH_COMMAND>"; case "$BASH_COMMAND" in "(())") exit 41 ;; "((  ))") exit 42 ;; esac\' DEBUG\n'
match_two = 'trap \'if [[ "$BASH_COMMAND" == "((  ))" ]]; then exit 47; fi\' DEBUG\n'
for i, (prefix, body) in enumerate(itertools.product([trace, choose, match_two], bodies)):
    add("spacing", f"spacing_{i}", prefix + f"(({body}))")
add("spacing", "space_extdebug", 'shopt -s extdebug\ntrap \'[[ "$BASH_COMMAND" != "((  ))" ]]\' DEBUG\n((  ))')
add("spacing", "empty_extdebug", 'shopt -s extdebug\ntrap \'[[ "$BASH_COMMAND" != "((  ))" ]]\' DEBUG\n(())')
add("spacing", "selective_42", 'trap \'[[ $BASH_COMMAND != "((  ))" ]] || exit 42\' DEBUG\n((  ))')
add("spacing", "selective_empty", 'trap \'[[ $BASH_COMMAND != "(())" ]] || exit 42\' DEBUG\n((  ))')

add("neighbors", "debug_simple", trace + 'true; false; :')
add("neighbors", "debug_while", trace + 'i=0; while ((i<2)); do ((i++)); done')
add("neighbors", "debug_if", trace + 'if (( 0 )); then false; else ((2)); fi')
add("neighbors", "debug_dollar", trace + 'n=2; (( $n - 2 ))')
add("neighbors", "debug_arith_assign", trace + 'n=1; ((n+=  2)); echo "$n"')
add("neighbors", "debug_subscript", trace + 'a=(3); ((a[0]++)); echo "${a[0]}"')
add("neighbors", "debug_subshell", 'set -T\ntrap \'echo "<$BASH_COMMAND>"\' DEBUG\n( ((1)) )')
add("neighbors", "debug_function", 'set -T\nf() { ((  )); ((1)); }\ntrap \'echo "<$BASH_COMMAND>"\' DEBUG\nf')
add("neighbors", "debug_frozen", 'trap \'echo "$BASH_COMMAND"; false\' DEBUG\ntrue; echo $?')
add("neighbors", "debug_remove", trace + '((2)); trap - DEBUG; ((3))')
add("neighbors", "debug_control", trace + '((0)) || ((1)); ((1)) && ((2))')
add("neighbors", "debug_cond", trace + 'x=a; [[ $x ]]')
add("neighbors", "debug_logic", trace + '[[ a && ! ( b || c ) ]]')
add("neighbors", "debug_unary", trace + '[[ -n "$x" || -z "$y" ]]')
add("neighbors", "debug_binary", trace + '[[ foo == f* && 2 -gt 1 ]]')
add("neighbors", "debug_quoted", trace + '[[ "&&" && "!" && "a b" ]]')
add("neighbors", "debug_mixed", trace + '[[ a && b == b && ! -z x && "$x" ]]')
add("neighbors", "debug_cmp", trace + '[[ z =~ a ]]')
add("neighbors", "debug_emptyq", trace + '[[ "" ]]')
add("neighbors", "debug_for_missing_step", trace + 'for ((i=0; i<1;  )); do ((++i)); done')
add("neighbors", "debug_for_missing_init", trace + 'i=0; for (( ;i<1;i++)); do :; done')
add("neighbors", "debug_for_missing_test", trace + 'for (( i=0 ; ; i++ )); do if ((i==1)); then break; fi; done')
add("neighbors", "debug_for_zero", trace + 'for (( ; 0;  )); do false; done')
add("neighbors", "debug_for_spaces", trace + 'for ((   i=0  ;  i <  1 ;  ++i  )); do :; done')
add("neighbors", "debug_for_expansion", 'n=1\ntrap \'echo "<$BASH_COMMAND>"\' DEBUG\nfor ((i=0; i<$n; i++)); do :; done')
add("neighbors", "debug_for_continue", trace + 'for ((i=0; i<1; i++)); do continue; done')
add("neighbors", "debug_for_disarm", trace + 'for ((i=0; i<1; i++)); do trap - DEBUG; done')
add("neighbors", "debug_for_arm", 'for ((i=0; i<1; i++)); do trap \'echo "<$BASH_COMMAND>"\' DEBUG; done')
add("neighbors", "debug_for_arm_empty", 'for ((i=0; i<1; )); do ((++i)); trap \'echo "<$BASH_COMMAND>"\' DEBUG; done')
add("neighbors", "err_basic", 'trap \'echo "err[$?]:$BASH_COMMAND"\' ERR\nfalse')
add("neighbors", "err_spaced", 'trap \'echo "err[$?]:$BASH_COMMAND"\' ERR\n((0)); (( 0 )); ((  )); (())')
add("neighbors", "err_cond", 'trap \'echo "err[$?]:$BASH_COMMAND"\' ERR\n[[ $x ]]')
add("neighbors", "err_debug", 'trap \'echo "err[$?]:$BASH_COMMAND"\' ERR\ntrap \'echo "<$BASH_COMMAND>"\' DEBUG\n((0))')
add("neighbors", "exit_arith", 'trap \'echo "exit[$?]:$BASH_COMMAND"\' EXIT\n((0))')
add("neighbors", "status_plain", '((  )); echo $?; (()); echo $?; (( 1 )); echo $?; (( 0 ))')
add("neighbors", "arith_nested", 'x=2; ((x * (x + 1) == 6)); echo "$? $x"')
add("neighbors", "arith_for", 's=0; for ((i=0;i<3;i++)); do ((s+=i)); done; echo "$s"')
add("neighbors", "arith_expand", 'a=3; echo $((a + 1)); let a++; echo "$? $a"')
add("neighbors", "arith_errexit", 'set -e; ((0)); echo unreachable')
add("neighbors", "arith_xtrace", 'set -x; ((  )); (()); (( 1 )); ((0))')
add("neighbors", "for_xtrace", 'set -x; for ((i=0; i<1; i++)); do :; done')
add("neighbors", "debug_ext_skip", 'shopt -s extdebug\ntrap \'[[ "$BASH_COMMAND" != "((0))" ]]\' DEBUG\n((0))')
add("neighbors", "debug_ext_empty", 'shopt -s extdebug\ntrap \'[[ "$BASH_COMMAND" != "((1))" ]]\' DEBUG\nfor ((;;)); do echo body; break; done')
add("neighbors", "debug_redirect", trace + '((1)) >/dev/null; [[ x ]] >/dev/null')
add("neighbors", "declare_arith", 'f() { (()); ((  )); ((   )); }\ndeclare -f f')
add("neighbors", "declare_cond", 'f() { [[ $x && -n "$y" ]]; }\ndeclare -f f')
add("neighbors", "comsub_cond", trace + 'echo "$( [[ x ]] && echo yes )"')
add("neighbors", "comsub_arith", trace + 'echo "$( ((  )) || echo no )"')
add("neighbors", "comsub_as_term", trace + '[[ "$( echo x )" ]]')
add("neighbors", "bare_binop", trace + '[[ == ]]')
add("neighbors", "bare_dash_op", trace + '[[ -eq ]]')
add("neighbors", "quoted_n", trace + '[[ "-n" && "-z" ]]')
add("neighbors", "negate_twice", trace + '[[ ! ! $x ]]')
add("neighbors", "compound_cond", trace + '[[ (-n a && b) || (! c && d == d) ]]')
add("neighbors", "binary_rhs", trace + '[[ "x" = "&&" || -z "" ]]')
add("neighbors", "full_expr", trace + '(( (1 + 2) * 3  ))')
add("neighbors", "assign_with_blanks", trace + '((   x  =  4    )); ((  x    ))')
add("neighbors", "expanded_arith", trace + '(( $((1)) ))')
add("neighbors", "negative_arith", trace + '! ((  )); ! ((1))')
add("neighbors", "multi_arith", trace + '((\n 1 + 2\n))')
add("neighbors", "debug_for_tab", trace + 'for ((\ti=0\t;\ti<1\t;\ti++\t)); do :; done')
add("neighbors", "debug_for_quoted", trace + 'for ((i="0"; i<1; i++)); do :; done')
add("neighbors", "debug_for_subst", trace + 'for ((i=$(echo 0); i<1; i++)); do :; done')
add("neighbors", "debug_for_mutate", 'x=1\ntrap \'echo "<$BASH_COMMAND>"; x=2\' DEBUG\nfor ((i=$x; i<2; i++)); do echo body; done')
add("neighbors", "debug_for_blank_step", trace + 'i=0; for (( ; i++ < 1 ; )); do :; done')
add("neighbors", "debug_for_once", trace + 'for ((;;)); do ((++n==2)) && break; done')
add("neighbors", "debug_for_linestatus", 'trap \'echo "<$LINENO:$?:$BASH_COMMAND>"\' DEBUG\nfor ((i=0;i<2;i++)); do\n  ((i))\ndone')
add("neighbors", "debug_for_index", trace + 'for ((x[0]=0;x[0]<1;x[0]++)); do :; done')
add("neighbors", "debug_for_nonempty", trace + 'for ((i=0;i<2;i++)); do ((i++)); done')
add("neighbors", "for_no_trap", 'for (( ; ; )); do break; done')
add("neighbors", "status_pair", 'trap \'echo "$?:$BASH_COMMAND"\' DEBUG\n(  (true)  )\n(()) || ((  )) || (( 1 ))')

terms=['a','""','"!"','"&&"','-n "$x"','-z "$x"','x == y','x == !','x != "&&"','x =~ ^x$','3 -gt 1','-eq','( a || b )','! x','! ! y']
contexts=['{}','! {}','a && {}','{} || ! z','( {} ) && -n x','! ( z && {} )']
cases={f'cond_{i}_{j}':trace + '[[ '+c.format(t)+' ]]' for i,t in enumerate(terms) for j,c in enumerate(contexts)}
for i,(left,mid,right) in enumerate(itertools.product(['',' ','  ','\t'],['0','1','1 + 1','3 -  3','(1)'],['',' ','  ','\t'])):
    cases[f'ari_{i}']=trace + f'(({left}{mid}{right}))'
for i,(a,b,c) in enumerate(itertools.product(['',' ','i=0','  i = 0 '],['',' ','i<1','  i < 1 '],['',' ','i++','  i++ '])):
    cases[f'loop_{i}']=trace + f'for (({a};{b};{c})); do ((++n == 2)) && break; done'
for name, script in cases.items():
    add("neighbors", name, script)

with tempfile.TemporaryDirectory() as home:
    os.chdir(home)
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": home}
    def run(exe):
        p = subprocess.run([exe, "case.sh"], env=env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=4)
        return p.returncode, p.stdout, p.stderr

    for group, scripts in groups.items():
        matches, status_diffs = [0]*3, [0]*3
        for name, script in scripts.items():
            Path("case.sh").write_text(script + "\n")
            ref = run(gnu)
            results = [run(shell) for shell in (main, pr, branch)]
            for i, result in enumerate(results):
                matches[i] += result == ref
                status_diffs[i] += result[0] != ref[0]
            for field, old, new in zip(ref, results[0], results[2]):
                assert old != field or new == field, (name, results)
            if results[2] != ref:
                print("remaining", name, ref, results[2])
        print(group, len(scripts), "matches", matches, "status differences", status_diffs)
```

</details>
