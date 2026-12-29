#!/usr/bin/env bash
# mksh spec-suite smoke driver (ecosuite inventory, rubash#2909).
#
# Proves the vendored pin is intact and runnable. This is NOT the battery:
# the 604-test check.t run is scheduled under the eco chain wave; this smoke
# drives a fixed 5-face subset (alias-1 alias-2 alias-3 break-1 continue-1)
# through the VERBATIM upstream harness (upstream/check.pl + check.t).
#
# Usage:
#   smoke/run-smoke.sh [<shell-under-test>]
#     <shell-under-test>  default: the bash running this driver. Pass an
#                         absolute path (check.pl requires one; it prefixes
#                         the program with its cwd otherwise).
# Env:
#   MKSH_SMOKE_PERL      perl to run check.pl with (default: perl from PATH)
#   MKSH_SMOKE_ARTIFACTS directory to also capture the raw check.pl stream
#                        (repo raw-artifact convention, like
#                        BATS_OWN_SUITE_ARTIFACTS).
#
# Output: TSV rows on stdout
#   pin-sha256\tok|fail\t<detail>
#   face\t<name>\tok|fail\t<one-line detail>
#   totals\tpassed=<n>\tfailed=<n>
# Exit code: 0 normally; 1 only when the byte-pin verification fails (a
# corrupted vendored tree is a hard inventory error). Face pass/fail is
# recorded as pin-liveness evidence, not gated here: mksh-specific faces
# legitimately diverge on non-mksh shells (alias-3 under bash, for example).
set -u

here=$(cd "$(dirname "$0")" && pwd)
suite_dir=$(cd "$here/.." && pwd)
shell_under_test=${1:-${BASH:-bash}}
shell_under_test=$(command -v -- "$shell_under_test" 2>/dev/null || echo "$shell_under_test")
perl_bin=${MKSH_SMOKE_PERL:-perl}

fail=0

# 1. Byte-pin verification (the manifest is generated from the tarball that
#    carries the sha256 recorded in ../README.md).
if (cd "$suite_dir" && sha256sum -c upstream.sha256 --quiet >/dev/null 2>&1); then
  printf 'pin-sha256\tok\t%s files\n' "$(grep -c . "$suite_dir/upstream.sha256")"
else
  printf 'pin-sha256\tfail\tupstream.sha256 mismatch\n'
  fail=1
fi

# 2. Fixed 5-face smoke through the verbatim harness.
raw=$("$perl_bin" "$suite_dir/upstream/check.pl" \
      -s "$suite_dir/upstream/check.t" \
      -p "$shell_under_test" \
      -v alias-1 alias-2 alias-3 break-1 continue-1 2>&1)
if [ -n "${MKSH_SMOKE_ARTIFACTS:-}" ]; then
  mkdir -p "$MKSH_SMOKE_ARTIFACTS"
  printf '%s\n' "$raw" > "$MKSH_SMOKE_ARTIFACTS/check.pl-smoke.txt"
fi

# 3. Parse the check.pl stream into TSV rows. check.pl emits one record per
#    test: a header line "pass <test-set>:<name>" or "FAIL <test-set>:<name>"
#    (<test-set> is whatever -s was given), followed by indented detail
#    lines on failure. The name is what follows the last colon.
printf '%s\n' "$raw" | awk '
  /^pass .*:/ {
    match($0, /:[^:]*$/)
    printf "face\t%s\tok\t\n", substr($0, RSTART + 1)
    pending = ""
    next
  }
  /^FAIL .*:/ {
    match($0, /:[^:]*$/)
    pending = substr($0, RSTART + 1)
    next
  }
  pending != "" && /^\tunexpected/ {
    sub(/^\t+/, "")
    gsub(/\t/, " ")
    printf "face\t%s\tfail\t%.80s\n", pending, $0
    pending = ""
    next
  }
  /^[^\t]/ && pending != "" {
    printf "face\t%s\tfail\t\n", pending
    pending = ""
  }
  END {
    if (pending != "") printf "face\t%s\tfail\t\n", pending
  }
'

# 4. Totals (from the harness's own counters).
passed=$(printf '%s\n' "$raw" | sed -n 's/^Total passed: //p' | awk '{print $1}')
failed=$(printf '%s\n' "$raw" | sed -n 's/^Total failed: //p' | awk '{print $1}')
printf 'totals\tpassed=%s\tfailed=%s\n' "${passed:-?}" "${failed:-?}"

exit "$fail"
