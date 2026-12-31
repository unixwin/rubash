# C103 · Bash 5.4-devel wave 2, strays B

**B50 and B52 already match T73. B59 is not applicable because rubash ships no `fltexpr` module.** Only this report changed. The shell, tests and pinned GNU Bash 5.3.20 source are unchanged.

## Baseline

I fetched `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` and created `codex/c103-b54-wave2-strays-b` there. Before editing any tracked file I ran `cargo build --locked --bin rubash`, checked the build stamp (`305f14c0d`), and ran all three T73 scripts on that clean tree.

Each probe used a fresh Linux `target/debug/rubash --noprofile --norc -c '<script>' p`, empty stdin, a fresh temporary `HOME`, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb`. The harness passed the script as a single argument. Results below use JSON `[stdout,stderr,exit]`. The 5.4-devel reference is the supplied ledger.

### B50 · `5e427bb1` · already-aligned

```sh
set -v
x=$(echo a
echo b)
```

Main returned `["","x=$(echo a\necho b)\n",0]`. Both physical lines appear exactly once. In `src/script_driver/mod.rs:1050`, `read_next_source_group` calls `echo_verbose_input_lines` when it consumes each line. The GNU 5.3.20 comparison points are `parse.y:2475 shell_getc` (the guard at line 2712) and `parse.y:4451 parse_comsub`.

### B52 · `403b32fa` · already-aligned

```sh
TIMEFORMAT='%0R'; time sleep .65
```

Main returned `["","1\n",0]` on all three runs. Wall times for the full invocations were 0.679, 0.675 and 0.674 seconds. In `src/executor/read_helpers/timing.rs:528`, `format_time_seconds` formats the fractional seconds directly at zero decimal places. GNU 5.3.20's `execute_cmd.c:1254 mkfmt` emits the integer seconds before processing the fraction.

### B59 · `80a8f650` · not-applicable

```sh
timeout 0.5 "$SH" -c 'enable -f "$M/fltexpr" fltexpr && fltexpr -p 1e400' p
```

I set `SH=/workspace/rubash/target/debug/rubash` and `M=/workspace/rubash/third_party/bash/examples/loadables`, the directory containing GNU's example source. Main returned the following triple.

```json
["","p: line 1: enable: cannot open shared object /workspace/rubash/third_party/bash/examples/loadables/fltexpr: /workspace/rubash/third_party/bash/examples/loadables/fltexpr: cannot open shared object file: No such file or directory\n",1]
```

- Rubash supports external modules. `src/builtins/enable.rs:165` passes the filename to `src/builtins/dynamic.rs:310 load_builtin`, which opens the object and looks up the named builtin. Here `enable -f` failed, so `&&` skipped the expression.
- On main, `type -t fltexpr` returned `["","",1]`, and `enable -a` listed 61 entries without `fltexpr`. The only hit from `git grep -in fltexpr origin/main` was `docs/bash-implementation-inventory.md:141`, which classifies the example as `skip: build/support/example tool`.
- The pinned submodule (`9c465866`) contains only `examples/loadables/fltexpr.c` for this name. Its `fltexpr_strtod` at line 485 handles overflow inside the optional module. No module binary was present. I did not build one or change the loader.

The T73 5.4-devel result `["","",124]` records a wrapper timeout. It establishes no numeric result. The rubash run stopped at loading, so overflow termination remains unverified.

## Existing tests

The focused run on main passed all 42 tests. The failure set was empty (`[]`).

```sh
timeout 240s cargo test --locked --no-fail-fast \
  --test issues_0001_0399 --test issues_2700_2799 --test cli_tests --test compat_builtins -- \
  issue346_348_shopt_set_regressions:: issue2773_set_v_read_time_echo:: \
  issue3320_verbose_read_residuals:: timeformat_ time_uses_timeformat_variable \
  time_default_format_starts_with_a_real_newline_and_tabs time_p_ignores_timeformat_variable \
  time_reports_elapsed_wall_clock_for_slow_command enable_dynamic_loading::
```
