#!/usr/bin/env bash
# ecosuite own-suite driver for the bats-core pin (rubash#2212).
#
# Runs bats-core's OWN suite faces listed in rubash#2212 (the
# setup/teardown + file-evaluation machinery family: file_setup_teardown,
# suite_setup_teardown, tagging, timeout, load, warnings, junit-formatter,
# plus the two bats.bats faces named in the issue) and emits one TSV row
# per test face:
#
#   <file>\t<test>\t<verdict>\t<failbody>
#
# verdict: ok | not-ok | error (incomplete full run) | timeout (timeout = the per-run watchdog killed the
# whole run; every face of that run that produced no TAP line is recorded
# as timeout). failbody: the normalized failure body (the `# ` lines
# following a not-ok), newlines/tabs escaped so every row is one physical
# line, or `-` for ok faces. Normalization masks the run scratch dir, the
# vendored bats root, `bats-run-*` tmpdir tokens and wall-clock timings —
# the eco chain's "path artifact" exclusion, so ledgers do not depend on
# the checkout or run location.
#
# usage: run-own-suite.sh [--full|--full-inherited-fds] <shell-under-test> <out.tsv>
#   <shell-under-test> is executed AS `bash`: a PATH shim dir holding a
#   `bash` symlink is prepended, so bin/bats' `#!/usr/bin/env bash`
#   shebang and every nested `env bash` resolve to the shell under test.
#   GNU bash records the oracle ledger (gnu-verdicts.tsv); the rubash
#   binary under test produces the rubash run the pin judges.
#
# Isolation (the eco bats harness shape): every bats invocation runs
# under `env -i` with PATH=<shim>:<bats>/bin:/usr/bin:/bin, HOME and
# BATS_TMPDIR inside a fresh scratch dir, TAP formatter, per-file runs.
#
# Raw run artifacts (the repo convention keeps them under
# target/issue-suites/results/ecosuite/): set
# BATS_OWN_SUITE_ARTIFACTS=<dir> to copy every run's TAP stream, stderr
# and exit code there (numbered <n>-<file>.(tap|err|rc)).
set -u

# --full runs the ten files in #2212, including the three outstanding
# whole-file counts. Keep the default byte-exact CI pin unchanged.
full=0
inherited=0
if [ "${1-}" = --full-inherited-fds ]; then
  inherited=1
  full=1
  shift
elif [ "${1-}" = --full ]; then
  full=1
  shift
fi
if [ "$#" -ne 2 ]; then
  echo "usage: $0 [--full|--full-inherited-fds] <shell-under-test> <out.tsv>" >&2
  exit 2
fi
SHELL_UNDER_TEST=$1
OUT=$2

OWN_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
BATS_ROOT=$(cd -- "$OWN_DIR/../upstream" && pwd)

SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/bats-own-suite-XXXXXX")
trap 'rm -rf "$SCRATCH"' EXIT
if ((inherited)); then
  echo "Linux inheritance experiment (private copy, issue-205 post-close probe)" >&2
  python3 "$OWN_DIR/prepare-inherited-fds.py" "$BATS_ROOT" "$SCRATCH/upstream" || exit 1
  BATS_ROOT="$SCRATCH/upstream"
fi
BATS_BIN="$BATS_ROOT/bin/bats"
SHIM="$SCRATCH/shim"
mkdir -p "$SHIM" "$SCRATCH/tmp" "$SCRATCH/tap"
ln -s "$(cd -- "$(dirname -- "$SHELL_UNDER_TEST")" && pwd)/$(basename -- "$SHELL_UNDER_TEST")" "$SHIM/bash"
if [ "${BATS_OWN_SUITE_ARTIFACTS:-}" != "" ]; then
  mkdir -p "$BATS_OWN_SUITE_ARTIFACTS"
fi

# The scoped runs of rubash#2212, in issue order. Entries are
# "file|filter"; an empty filter runs the whole file (per-file run).
# The two bats.bats faces are driven by --filter (named tests, per the
# issue: the file's formal count is a separate owed run).
SCOPED_RUNS=(
  "file_setup_teardown.bats|"
  "suite_setup_teardown.bats|"
  "tagging.bats|"
  "timeout.bats|"
  "load.bats|"
  "warnings.bats|"
  "junit-formatter.bats|"
)
full_env=()
PER_RUN_WATCHDOG=240
if ((full)); then
  SCOPED_RUNS+=("bats.bats|" "suite.bats|" "bats_pipe.bats|")
  # The summary cases run tput even without a terminal.
  full_env=(TERM=dumb LC_ALL=C.UTF-8)
  PER_RUN_WATCHDOG=3600
else
  SCOPED_RUNS+=(
    "bats.bats|^-- can follow an option value containing --\$"
    "bats.bats|^teardown is run once after each test, even if it fails\$"
  )
fi

save_artifacts() { # <n> <file>
  if [ "${BATS_OWN_SUITE_ARTIFACTS:-}" = "" ]; then
    return 0
  fi
  local base
  base=$(printf '%s/%s-%s' "$BATS_OWN_SUITE_ARTIFACTS" "$1" "${2%.bats}")
  cp "$SCRATCH/tap/$1.tap" "$base.tap" 2>/dev/null || :
  cp "$SCRATCH/tap/$1.err" "$base.err" 2>/dev/null || :
  printf '%s\n' "$3" >"$base.rc"
}

emit_timeout_rows() { # <file> <tapfile>
  # Every face of the run without a TAP verdict line is recorded as a
  # timeout row; with a whole-run kill the plan count is the truth.
  awk -v OFS='\t' -v f="$1" '
    /^1\.\.[0-9]+$/ { plan = substr($0, 4) }
    /^(not )?ok [0-9]+ / { n++ }
    END {
      if (plan == "") plan = 1
      if (n + 0 >= plan + 0) exit 0
      printf "%s\t<timeout %d of %d faces without TAP>\ttimeout\t-\n", f, plan - n, plan
    }
  ' "$2" >>"$OUT" || true
}

parse_tap() { # <file> <tapfile>
  awk -v OFS='\t' \
      -v f="$1" \
      -v full="$full" \
      -v scratch="$SCRATCH" \
      -v batsroot="$BATS_ROOT" '
    function flush_body() {
      if (!pending) return
      pending = 0
      gsub(/\t/, " ", body)
      gsub(/\r/, "", body)
      gsub(/\\/, "\\\\", body)
      gsub(/\n/, "\\n", body)
      gsub(scratch, "<TMP>", body)
      gsub(batsroot, "<BATS>", body)
      gsub(/bats-run-[A-Za-z0-9]+/, "<RUN>", body)
      gsub(/[0-9]+ ms/, "<T> ms", body)
      gsub(/[0-9]+ms/, "<T>ms", body)
      printf "%s\t%s\t%s\t%s\n", f, name, verdict, (body == "" ? "-" : body)
    }
    # The CTRL-C abort face is harness-excluded from the byte-exact pin:
    # it is load-flaky on BOTH shells — GNU failed it at the 2026-11-13
    # recheck on the issue (SECONDS>=10: the SIGINT did not cut the nested
    # run short) and passes on an idle box, and rubash flipped across two
    # back-to-back legs on the same tree (not-ok SECONDS face, then ok).
    # A verdict this race-dependent cannot be pinned byte-exactly against
    # any shell; it stays with the #2241 CTRL-C/signal family and the
    # issue keeps it on its adjudication list.
    !full && f == "file_setup_teardown.bats" && $0 ~ /^(not )?ok [0-9]+ teardown_file should run even after user abort via CTRL-C$/ {
      flush_body()
      pending = 0
      body = ""
      next
    }
    /^(not )?ok [0-9]+ / {
      flush_body()
      if (substr($0, 1, 3) == "ok ") { verdict = "ok";     rest = substr($0, 4) }
      else                          { verdict = "not-ok";  rest = substr($0, 8) }
      sub(/^[0-9]+ /, "", rest)
      name = rest
      gsub(/\t/, " ", name)
      gsub(/\\/, "\\\\", name)
      body = ""
      pending = 1
      next
    }
    /^#/ {
      if (pending) { line = $0; sub(/^# ?/, "", line); body = body line "\n" }
      next
    }
    { flush_body() }
    END { flush_body() }
  ' "$2"
}

printf 'file\ttest\tverdict\tfailbody\n' >"$OUT"
i=0
for scoped in "${SCOPED_RUNS[@]}"; do
  i=$((i + 1))
  file=${scoped%%|*}
  filter=${scoped#*|}
  tapfile="$SCRATCH/tap/$i.tap"
  run_rc=0
  run_start=$SECONDS
  if [ -n "$filter" ]; then
    timeout -k 10 "$PER_RUN_WATCHDOG" env -i "${full_env[@]}" \
      PATH="$SHIM:$BATS_ROOT/bin:/usr/bin:/bin" \
      HOME="$SCRATCH" BATS_TMPDIR="$SCRATCH/tmp" \
      "$BATS_BIN" --formatter tap --filter "$filter" \
      "$BATS_ROOT/test/$file" >"$tapfile" 2>"$SCRATCH/tap/$i.err" || run_rc=$?
  else
    timeout -k 10 "$PER_RUN_WATCHDOG" env -i "${full_env[@]}" \
      PATH="$SHIM:$BATS_ROOT/bin:/usr/bin:/bin" \
      HOME="$SCRATCH" BATS_TMPDIR="$SCRATCH/tmp" \
      "$BATS_BIN" --formatter tap \
      "$BATS_ROOT/test/$file" >"$tapfile" 2>"$SCRATCH/tap/$i.err" || run_rc=$?
  fi
  save_artifacts "$i" "$file" "rc=$run_rc seconds=$((SECONDS - run_start))"
  if ((full)); then
    # A test process can stop after printing only part of its TAP plan.
    # Keep completed results even on timeout, and flag an incomplete run
    # instead of silently presenting the prefix as a complete ledger.
    parse_tap "$file" "$tapfile" >>"$OUT"
    awk -v f="$file" -v rc="$run_rc" -v OFS='\t' '
      /^1\.\.[0-9]+$/ { plans++; plan = substr($0, 4) }
      /^Bail out!/ { invalid = 1 }
      /^(not )?ok [0-9]+ / {
        n++
        id = ($1 == "not" ? $3 : $2)
        if (id + 0 != n) invalid = 1
      }
      /^not ok / { failures++ }
      END {
        if (plans != 1 || invalid || n + 0 != plan + 0 || rc > 1 || (rc == 1 && !failures))
          print f, "<incomplete>", (rc == 124 ? "timeout" : "error"),
                "rc=" rc " seen=" (n + 0) " plan=" plan
      }
    ' "$tapfile" >>"$OUT"
  elif [ "$run_rc" -eq 124 ]; then
    emit_timeout_rows "$file" "$tapfile"
  else
    parse_tap "$file" "$tapfile" >>"$OUT"
  fi
done
