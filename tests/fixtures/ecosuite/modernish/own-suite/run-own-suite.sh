#!/usr/bin/env bash
# modernish own-suite driver (ecosuite pin, rubash#2902).
#
# Drives the VERBATIM upstream suite (upstream/bin/modernish --test) under a
# shell under test, emitting per-case TSV verdict rows like the bats-core and
# bash-completion own-suite drivers.
#
# PROTOCOL (recorded 2026-12-16, rubash#2902 lane): modernish runs in WHATEVER
# shell executes bin/modernish — its `#!/bin/sh` shebang is a trap. Launching
# `upstream/bin/modernish --test` directly runs the whole suite under /bin/sh
# (dash on Linux) and measures nothing about the intended shell. The shell
# under test must therefore BE the interpreter:
#     MSH_SHELL=<shell-under-test> <shell-under-test> upstream/bin/modernish --test
# MSH_SHELL must name that same shell, so this driver exports it: modernish's
# init uses it for every helper-shell spawn (insubshell detection, the
# SIGPIPESTATUS probe, the `use loop find` helpers). Left unset, modernish's
# goodsh.sh confirms the first suitable shell it finds on $DEFPATH/$PATH
# (observed 2026-12-16: /bin/bash, the Ubuntu 5.2 shell, while the shell
# under test was /usr/local/bin/bash 5.3.20), and the run measures a mix.
# The helper-shell row reports the shell modernish actually confirmed.
#
# Usage:
#   run-own-suite.sh [<shell-under-test>]
#     <shell-under-test>  default: the bash running this driver. Pass an
#                         absolute path on the same host as the driver.
# Env:
#   MODERNISH_OWN_SUITE_QUICK      set to 1 to skip the full battery and only
#                                  verify the pin, init and bootstrap reach.
#   MODERNISH_OWN_SUITE_ARTIFACTS  directory to also capture the raw suite
#                                  streams (repo raw-artifact convention,
#                                  like MKSH_SMOKE_ARTIFACTS).
#
# Output: TSV rows on stdout
#   pin-sha256\tok|fail\t<detail>
#   init\tok|fail\trc=<n>\t<first output line>
#   helper-shell\tok|fail|unknown\t<helper shell modernish confirmed>
#   case\t<set>.t\t<NNN: title>\tok|FAIL|xfail|skipped|warning\t<failbody>
#   suite-summary\tok=<n>\tskipped=<n>\twarnings=<n>\txfail=<n>\tfail=<n>\trc=<n>
#   suite-death\trc=<n>\t<last suite output line>
# Exit code: 0 normally; 1 only when the byte-pin verification fails (a
# corrupted vendored tree is a hard inventory error). Suite verdicts —
# including a mid-run death under a diverging shell — are recorded as
# pin-liveness evidence, not gated here. A helper-shell fail row (modernish
# could not confirm the shell under test and fell back to another shell) is
# reported the same way, not gated.
set -u

here=$(cd "$(dirname "$0")" && pwd)
suite_dir=$(cd "$here/.." && pwd)
shell_under_test=${1:-${BASH:-bash}}
shell_under_test=$(command -v -- "$shell_under_test" 2>/dev/null || echo "$shell_under_test")

# The helper shell must be the shell under test (see PROTOCOL above). Export
# overrides an inherited MSH_SHELL so the run never measures a mix.
export MSH_SHELL=$shell_under_test

fail=0

# 1. Byte-pin verification (manifest generated from the codeload tarball whose
#    sha256 is recorded in ../README.md).
if (cd "$suite_dir" && sha256sum -c upstream.sha256 --quiet >/dev/null 2>&1); then
  printf 'pin-sha256\tok\t%s files\n' "$(grep -c . "$suite_dir/upstream.sha256")"
else
  printf 'pin-sha256\tfail\tupstream.sha256 mismatch\n'
  exit 1
fi

artifacts=${MODERNISH_OWN_SUITE_ARTIFACTS:-}
if [ -n "$artifacts" ]; then
  mkdir -p "$artifacts"
fi

# 2. Init probe: full modernish stage-1 init (std/defpath/fatal/goodsh + core
#    library) under the shell under test.
init_out=$("$shell_under_test" "$suite_dir/upstream/bin/modernish" --version 2>&1)
init_rc=$?
init_first=$(printf '%s\n' "$init_out" | head -1)
if [ "$init_rc" -eq 0 ]; then
  printf 'init\tok\trc=%s\t%.100s\n' "$init_rc" "$init_first"
else
  printf 'init\tfail\trc=%s\t%.100s\n' "$init_rc" "$init_first"
fi

# Helper-shell check: `--version` reports the shell modernish confirmed in
# goodsh.sh. It must be the shell under test; anything else means modernish
# silently fell back to another shell for its helper spawns.
helper=$(printf '%s\n' "$init_out" | sed -n 's/^Known-good shell:[[:space:]]*MSH_SHELL=//p' | head -1)
helper=${helper%% ->*}
case $helper in
  ( "$shell_under_test" ) printf 'helper-shell\tok\t%s\n' "$helper" ;;
  ( '' ) printf 'helper-shell\tunknown\tno "Known-good shell" line in --version output\n' ;;
  ( * ) printf 'helper-shell\tfail\twanted=%s\thelper=%s\n' "$shell_under_test" "$helper" ;;
esac
if [ -n "$artifacts" ]; then
  printf '%s\n' "$init_out" > "$artifacts/init.out"
fi

if [ "${MODERNISH_OWN_SUITE_QUICK:-0}" = 1 ]; then
  exit "$fail"
fi

# 3. The chain: full `bin/modernish --test` battery under the shell under test.
err_tmp=$(mktemp "${TMPDIR:-/tmp}/msh-own-suite-err.XXXXXX")
run_out=$("$shell_under_test" "$suite_dir/upstream/bin/modernish" --test 2>"$err_tmp")
run_rc=$?
if [ -n "$artifacts" ]; then
  printf '%s\n' "$run_out" > "$artifacts/test.out"
  cp "$err_tmp" "$artifacts/test.err" 2>/dev/null || :
fi

# 4. Per-case rows (same parser as the #2902 lane ledger).
printf '%s\n' "$run_out" | awk '
  /^\* lib\/modernish\/tst\// {
    set = $0
    sub(/^\* lib\/modernish\/tst\//, "", set)
    sub(/\.t[ \t]*$/, "", set)
    next
  }
  /^  [0-9][0-9][0-9]: / {
    test = $0
    sub(/^  /, "", test)
    pos = match(test, / - (ok|FAIL|xfail|skipped|warning)/)
    if (pos == 0) next
    title = substr(test, 1, pos - 1)
    rest = substr(test, pos + 3)
    verdict = rest
    body = "-"
    bpos = match(verdict, /: /)
    if (bpos > 0) {
      body = substr(verdict, bpos + 2)
      verdict = substr(verdict, 1, bpos - 1)
    }
    sub(/[ \t]+$/, "", title)
    gsub(/\t/, " ", body)
    printf "case\t%s.t\t%s\t%s\t%s\n", set, title, verdict, body
  }
'

# 5. Summary / death rows.
summary=$(printf '%s\n' "$run_out" | sed -n '/^Out of /,$p')
if [ -n "$summary" ]; then
  oks=$(printf '%s\n' "$summary" | sed -n 's/^- \([0-9]*\) succeeded$/\1/p')
  skips=$(printf '%s\n' "$summary" | sed -n 's/^- \([0-9]*\) \(were\|was\) skipped$/\1/p')
  warns=$(printf '%s\n' "$summary" | sed -n 's/^- \([0-9]*\) produced warnings$/\1/p')
  xfails=$(printf '%s\n' "$summary" | sed -n 's/^- \([0-9]*\) failed expectedly$/\1/p')
  fails=$(printf '%s\n' "$summary" | sed -n 's/^- \([0-9]*\) failed unexpectedly$/\1/p')
  printf 'suite-summary\tok=%s\tskipped=%s\twarnings=%s\txfail=%s\tfail=%s\trc=%s\n' \
    "${oks:-0}" "${skips:-0}" "${warns:-0}" "${xfails:-0}" "${fails:-0}" "$run_rc"
else
  if printf '%s\n' "$run_out" | grep -q .; then
    detail=$(printf '%s\n' "$run_out" | grep . | tail -1)
  elif [ -s "$err_tmp" ]; then
    detail=$(tail -1 "$err_tmp")
  else
    detail="(no suite output; death before the intro banner)"
  fi
  printf 'suite-death\trc=%s\t%.160s\n' "$run_rc" "$detail"
fi

rm -f "$err_tmp"
exit "$fail"
