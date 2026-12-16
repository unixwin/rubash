#!/usr/bin/env bash
# oil (oils-for-unix) spec-suite smoke driver (ecosuite inventory, rubash#2909).
#
# Proves the vendored pin is intact and reports the harness runtime gate.
# This is NOT the battery: no spec case is executed here. The upstream
# harness at the pin (upstream/test/sh_spec.py) is Python-2-only — shebang
# `#!/usr/bin/env python2`, top-level `import cgi` + `import cStringIO`
# (cgi was removed from the CPython stdlib in 3.13; cStringIO never existed
# on any Python 3) — and upstream's documented runner (`test/spec-py.sh
# run-file <name>`) needs the full oils build tree (REPO_ROOT layout,
# stdlib/osh task files, a --oils-bin-dir built by build/py.sh). The first
# full spec-suite run is scheduled under the eco chain wave; it runs the
# corpus inside the oils build environment (or a python2-capable lane).
#
# Usage:
#   smoke/run-smoke.sh
# Env:
#   OIL_SMOKE_PYTHON2   python2 binary to probe with (default: python2 /
#                       python2.7 from PATH)
#   OIL_SMOKE_ARTIFACTS directory to also capture the probe output.
#
# Output: TSV rows on stdout
#   pin-sha256\tok|fail\t<detail>
#   corpus-files\t<n>\texpected 223
#   corpus-cases\t<n>\t^#### case-block markers across spec/*.test.sh
#   harness\tready|gated-python2\t<probe evidence>
# Exit code: 0 normally; 1 only when the byte-pin verification fails (a
# corrupted vendored tree is a hard inventory error).
set -u

here=$(cd "$(dirname "$0")" && pwd)
suite_dir=$(cd "$here/.." && pwd)
artifacts=${OIL_SMOKE_ARTIFACTS:-}

fail=0

# 1. Byte-pin verification (the manifest is generated from the tarball that
#    carries the sha256 recorded in ../README.md).
if (cd "$suite_dir" && sha256sum -c upstream.sha256 --quiet >/dev/null 2>&1); then
  printf 'pin-sha256\tok\t%s files\n' "$(grep -c . "$suite_dir/upstream.sha256")"
else
  printf 'pin-sha256\tfail\tupstream.sha256 mismatch\n'
  fail=1
fi

# 2. Corpus shape (surface integrity of the vendored spec corpus).
n_files=$(ls "$suite_dir/upstream/spec/"*.test.sh 2>/dev/null | wc -l | tr -d ' ')
printf 'corpus-files\t%s\texpected 223\n' "$n_files"
n_cases=0
for f in "$suite_dir/upstream/spec/"*.test.sh; do
  c=$(grep -ac '^#### ' "$f")
  n_cases=$((n_cases + c))
done
printf 'corpus-cases\t%s\t^#### case-block markers\n' "$n_cases"

# 3. Harness runtime gate probe: try a python2 liveness run of the verbatim
#    harness (--print-table reads metadata only, executes no cases), then
#    record the py3 ImportError as the gate evidence when python2 is absent.
py2=${OIL_SMOKE_PYTHON2:-}
[ -z "$py2" ] && py2=$(command -v python2 || command -v python2.7 || true)
probe_out=""
harness_verdict=""
if [ -n "$py2" ]; then
  probe_out=$(cd "$suite_dir" && \
    PYTHONPATH=upstream "$py2" upstream/test/sh_spec.py --print-table \
      upstream/spec/alias.test.sh 2>&1)
  rc=$?
  if [ "$rc" -eq 0 ]; then
    harness_verdict="ready"
  else
    harness_verdict="gated-python2"
    probe_out="python2 present ($py2) but harness probe rc=$rc: $probe_out"
  fi
  probe_summary="$py2"
else
  py3=$(command -v python3 || true)
  if [ -n "$py3" ]; then
    probe_out=$(cd "$suite_dir" && \
      PYTHONPATH=upstream "$py3" upstream/test/sh_spec.py --print-table \
        upstream/spec/alias.test.sh 2>&1)
    harness_verdict="gated-python2"
    if printf '%s' "$probe_out" | grep -q "No module named 'cgi'"; then
      probe_summary="py3 probe: ModuleNotFoundError: No module named 'cgi' (upstream documented)"
    else
      probe_summary="py3 probe: $(printf '%s' "$probe_out" | head -1 | cut -c1-60)"
    fi
  else
    harness_verdict="gated-python2"
    probe_summary="no python2 and no python3 on PATH"
  fi
fi
printf 'harness\t%s\t%s\n' "$harness_verdict" "$probe_summary"

if [ -n "$artifacts" ]; then
  mkdir -p "$artifacts"
  printf '%s\n' "$probe_out" > "$artifacts/sh_spec-probe.txt"
fi

exit "$fail"
