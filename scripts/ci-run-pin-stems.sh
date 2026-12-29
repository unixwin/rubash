#!/usr/bin/env bash
# rubash#3430 + unixwin/niubash#955: run every integration test stem
# (tests/*.rs) in CI.
#
# The rust job used to run a hand-curated --test list (lib, marker
# goldens, a handful of named pins), so any pin stem not on the list
# never executed while CI stayed green — PR #3424's issue3406 stem ran
# 0 times under a green CI (10 pass + 1 skipping); its only execution
# evidence was the review's box legs. This step enumerates the stems
# from the tree at run time, so a new target is covered by default; the
# only way out is an explicit, reasoned entry in
# scripts/ci-pin-exclusions.txt (pins-first stems whose fix has not
# landed yet, known-red stems, stems that run in their own lane).
# A stem that is missing from the run fails loudly here instead of
# silently never running — fail-loud beats fail-silent.
#
# unixwin/niubash#955 widened the enumeration from tests/issue*.rs to
# tests/*.rs: ~83 non-issue stems (oils spec corpus, executor_tests,
# lexer/parser matrices, deep audits) never executed anywhere, so their
# reds were invisible. Stems that already have a dedicated lane are
# marked ELSEWHERE in the exclusions file rather than run twice.
#
# rubash#4202: issue pins live as modules of grouped issue-range crates
# (tests/issues_AAAA_BBBB.rs), so an exclusion can name one module of a
# grouped crate as `<crate>::<module>`. The crate still runs; only that
# module's tests are filtered out (a nextest filterset), and the entry is
# stale -- an error -- unless tests/<crate>.rs declares `mod <module>;`.
#
# usage: scripts/ci-run-pin-stems.sh [--validate | --list [ARGS...]]
#   --validate  check the exclusion file without building tests
#   --list  print the selected tests (`cargo nextest list`, ARGS passed
#           through, e.g. --message-format json) instead of running
#           them: the census set, auditable without a full run.
set -euo pipefail
cd "$(dirname "$0")/.."

EXCLUSIONS_FILE="scripts/ci-pin-exclusions.txt"

mode=run
declare -a LIST_ARGS=()
case "${1:-}" in
  '') ;;
  --validate) mode=validate; [[ $# == 1 ]] || exit 2 ;;
  --list) mode=list; shift; LIST_ARGS=("$@") ;;
  *) echo "usage: $0 [--validate | --list [ARGS...]]" >&2; exit 2 ;;
esac

issue_ref='(^|[[:space:](/,;])([[:alnum:]_.-]+/)?([[:alnum:]_.-]+)?#[1-9][0-9]*([^[:alnum:]_]|$)'
declare -a EXCLUDE=()
declare -a EXCLUDE_MODULE=()
while IFS= read -r line || [[ -n "$line" ]]; do
  # Full-line comments and blank lines are skipped; the first token
  # of any other line is the stem (or crate::module), the rest is its
  # reason.
  case "$line" in
    ''|'#'*) continue ;;
  esac
  entry="${line%% *}"
  # rubash#4203: every waiver needs a tracking issue or a named CI lane.
  reason="${line#* }"
  if [[ "$entry" == "$line" ]] ||
     [[ ! "$reason" =~ $issue_ref &&
        ! "$reason" =~ ^ELSEWHERE:[[:space:]]+[^[:space:]] ]]; then
    echo "ci-pin-exclusions.txt: '$entry' needs a tracking issue or ELSEWHERE: lane" >&2
    exit 2
  fi
  case "$entry" in
    *::*) EXCLUDE_MODULE+=("$entry") ;;
    *) EXCLUDE+=("$entry") ;;
  esac
done < "$EXCLUSIONS_FILE"

is_excluded() {
  local stem="$1" e
  for e in "${EXCLUDE[@]}"; do
    [[ "$stem" == "$e" ]] && return 0
  done
  return 1
}

# A stale exclusion is an error: the file must track the tree, or a
# stem that was fixed (or renamed) would stay silently unrun.
for e in "${EXCLUDE[@]}"; do
  if [[ ! -f "tests/${e}.rs" ]]; then
    echo "ci-pin-exclusions.txt: stale entry '$e' (tests/${e}.rs not in tree)" >&2
    exit 2
  fi
done

# Module entries: the crate must exist, must not itself be excluded
# (the entry would be dead), and must declare the module.
FILTER=""
for e in "${EXCLUDE_MODULE[@]}"; do
  crate="${e%%::*}"
  module="${e#*::}"
  if [[ ! "$crate" =~ ^[A-Za-z0-9_]+$ || ! "$module" =~ ^[A-Za-z0-9_]+$ ]]; then
    echo "ci-pin-exclusions.txt: malformed entry '$e' (expected <crate>::<module>)" >&2
    exit 2
  fi
  if [[ ! -f "tests/${crate}.rs" ]]; then
    echo "ci-pin-exclusions.txt: stale entry '$e' (tests/${crate}.rs not in tree)" >&2
    exit 2
  fi
  if is_excluded "$crate"; then
    echo "ci-pin-exclusions.txt: redundant entry '$e' (crate ${crate} is excluded whole)" >&2
    exit 2
  fi
  if ! grep -Eq "^[[:space:]]*(pub[[:space:]]+)?mod[[:space:]]+${module}[[:space:]]*;" "tests/${crate}.rs"; then
    echo "ci-pin-exclusions.txt: stale entry '$e' (tests/${crate}.rs declares no module ${module})" >&2
    exit 2
  fi
  echo "EXCLUDED: ${crate}::${module}"
  FILTER="${FILTER:+${FILTER} | }(binary_id(=rubash::${crate}) & test(/^${module}::/))"
done

declare -a ARGS=()
count=0
shopt -s nullglob
for f in tests/*.rs; do
  stem="${f#tests/}"
  stem="${stem%.rs}"
  if is_excluded "$stem"; then
    echo "EXCLUDED: $stem"
    continue
  fi
  ARGS+=(--test "$stem")
  count=$((count + 1))
done
shopt -u nullglob

if [[ "$count" -eq 0 ]]; then
  echo "no test stems found under tests/*.rs" >&2
  exit 2
fi
echo "test stems to run: $count (excluded: ${#EXCLUDE[@]} stems, ${#EXCLUDE_MODULE[@]} grouped-crate modules)"

if [[ "$mode" == validate ]]; then
  exit 0
fi

declare -a FILTER_ARGS=()
if [[ -n "$FILTER" ]]; then
  FILTER_ARGS=(-E "not (${FILTER})")
fi

if [[ "$mode" == list ]]; then
  cargo nextest list --profile ci "${LIST_ARGS[@]}" "${FILTER_ARGS[@]}" "${ARGS[@]}"
  exit 0
fi

# --no-fail-fast: the gate still fails the job on any red stem, but a
# first red does not hide the rest of the census (nextest stops at the
# first failure by default).
cargo nextest run --profile ci --no-fail-fast "${FILTER_ARGS[@]}" "${ARGS[@]}"
