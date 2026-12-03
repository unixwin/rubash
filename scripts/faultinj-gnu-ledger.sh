#!/usr/bin/env bash
# License: MIT (full text: LICENSE at the repository root).
# Copyright 2024-2026 Rust-Shell Contributors.
#
# faultinj-gnu-ledger.sh -- regenerate (or check) the GNU oracle ledger of the
# rubash#2811 fault-injection differential corpus.
#
# Usage (from Windows, WSL GNU Bash 5.3.x as the only oracle):
#   MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<checkout>/scripts/faultinj-gnu-ledger.sh           # rewrite
#   MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<checkout>/scripts/faultinj-gnu-ledger.sh --check   # diff only
#   ... faultinj-gnu-ledger.sh [--check] [CASE-ID-GLOB]                                     # subset
#
# Every case in tests/fixtures/fault-injection/cases/ is run once through
# GNU bash under the REAL fault the rubash side injects (see the fixture
# README for the per-arm mapping):
#   * the case body runs as `bash -c "<gnu-prelude>; { <body>\n} > out.txt
#     2> err.txt" fault-harness` -- byte-for-byte the source the rubash test
#     hands Session::run, so line numbers and the wrapper's undo-save fds
#     (10 and 11) are identical on both sides;
#   * cwd is a fresh per-case directory holding the case's `needs:`
#     fixtures; env is `env -i PATH HOME LC_ALL=C`; stdin is /dev/null;
#   * `gnu-user: nobody` cases drop to uid/gid 65534 through setpriv so
#     permission faults (EACCES, RLIMIT_NPROC) are real for GNU.
# The ledger row is `id<TAB>status<TAB>stdout<TAB>stderr` with the two
# streams escaped (\\ \n \t \r \xHH). Output outside the wrapper (the
# prelude's own stderr) must stay empty: the rubash side cannot observe it
# in-process, so the script refuses a ledger that would depend on it.
set -u

GNU_BASH=${GNU_BASH:-/usr/local/bin/bash}
REPO=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
CORPUS=$REPO/tests/fixtures/fault-injection
LEDGER=$CORPUS/gnu-ledger.tsv

die() { printf 'faultinj-gnu-ledger: %s\n' "$*" >&2; exit 2; }

mode=write
if [ "${1:-}" = --check ]; then
    mode=check
    shift
fi
glob=${1:-*}

[ -x "$GNU_BASH" ] || die "GNU bash not found at $GNU_BASH (set GNU_BASH)"
ver=$("$GNU_BASH" -c 'printf "%s.%s" "${BASH_VERSINFO[0]}" "${BASH_VERSINFO[1]}"')
[ "$ver" = 5.3 ] || die "the oracle must be GNU bash 5.3.x, got $ver"
[ "$(id -u)" = 0 ] || die "run as root: gnu-user cases drop privileges with setpriv"
for tool in setpriv perl timeout; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is required"
done
[ -e /dev/full ] || die "/dev/full is required"

WORK=$(mktemp -d /tmp/faultinj-gnu.XXXXXX) || die "mktemp failed"
chmod 755 "$WORK"
trap 'rm -rf "$WORK"' EXIT

# Leading `# key: value` lines of a case file, one value per line.
header() {
    local file=$1 key=$2 line
    while IFS= read -r line; do
        case $line in
            '#'*) ;;
            *) break ;;
        esac
        line=${line#\#}
        line=${line# }
        case $line in
            "$key: "*) printf '%s\n' "${line#"$key: "}" ;;
        esac
    done < "$file"
}

# Everything after the leading `#` header block.
body() {
    awk 'f || !/^#/ { f = 1; print }' "$1"
}

escape() {
    [ -f "$1" ] || return 0
    perl -0777 -pe 's/\\/\\\\/g; s/\n/\\n/g; s/\t/\\t/g; s/\r/\\r/g; s/([\x00-\x08\x0b\x0c\x0e-\x1f\x7f])/sprintf("\\x%02x", ord($1))/ge' "$1"
}

# An ELF whose PT_INTERP names a loader that does not exist: execve fails
# ENOENT although the file is an executable regular file -- the
# execute_cmd.c:6190-6193 "cannot execute: required file not found" shape
# the rubash side injects as an ENOENT spawn failure.
make_noloader() {
    local interp patched
    cp /bin/true noloader || return 1
    interp=$(LC_ALL=C perl -0777 -ne 'print $1 if m{(/[\x21-\x7e]*/ld-[\x21-\x7e]*\.so\.[0-9]+)\x00}' noloader)
    [ -n "$interp" ] || return 1
    patched="${interp%?}X"
    INTERP=$interp PATCHED=$patched perl -0777 -pi -e 's/\Q$ENV{INTERP}\E/$ENV{PATCHED}/' noloader || return 1
    chmod 755 noloader
    ! cmp -s /bin/true noloader
}

provision() {
    case $1 in
        ok) cp /bin/true ok && chmod 755 ok ;;
        noloader) make_noloader ;;
        noexec) printf 'x\n' > noexec && chmod 644 noexec ;;
        ro.txt) printf 'readonly\n' > ro.txt && chmod 644 ro.txt ;;
        input.txt) printf 'alpha\nbeta\ngamma\n' > input.txt ;;
        dir) mkdir d ;;
        sink) ln -s /dev/full sink.txt ;;
        *) return 1 ;;
    esac
}

run_case() {
    local file=$1 id dir pre user need src rc
    local -a runas=()
    id=$(basename "$file" .sh)
    dir=$WORK/$id
    mkdir -p "$dir" && chmod 777 "$dir" || die "$id: cannot create $dir"
    for need in $(header "$file" needs); do
        (cd "$dir" && provision "$need") || die "$id: cannot provision '$need'"
    done
    pre=$(header "$file" gnu-prelude)
    user=$(header "$file" gnu-user)
    case $user in
        '') ;;
        nobody) runas=(setpriv --reuid=65534 --regid=65534 --clear-groups) ;;
        *) die "$id: unknown gnu-user '$user'" ;;
    esac
    src="${pre:+$pre; }{ $(body "$file")
} > out.txt 2> err.txt"
    (
        cd "$dir" || exit 125
        exec env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$dir" LC_ALL=C \
            timeout -k 5 60 "${runas[@]}" "$GNU_BASH" -c "$src" fault-harness \
            < /dev/null > outer.out 2> outer.err
    )
    rc=$?
    [ "$rc" = 124 ] && die "$id: GNU run timed out"
    if [ -s "$dir/outer.out" ] || [ -s "$dir/outer.err" ]; then
        die "$id: output escaped the wrapper (rubash cannot observe it): $(cat "$dir/outer.out" "$dir/outer.err")"
    fi
    printf '%s\t%s\t%s\t%s\n' "$id" "$rc" "$(escape "$dir/out.txt")" "$(escape "$dir/err.txt")"
}

generate() {
    local file
    printf '# rubash#2811 fault-injection differential -- GNU oracle ledger.\n'
    printf '# Generated by scripts/faultinj-gnu-ledger.sh; do not edit by hand.\n'
    printf '# gnu: %s\n' "$("$GNU_BASH" -c 'printf "%s" "$BASH_VERSION"')"
    printf 'id\tstatus\tstdout\tstderr\n'
    for file in "$CORPUS"/cases/$glob.sh; do
        [ -f "$file" ] || continue
        run_case "$file"
    done
}

out=$WORK/gnu-ledger.tsv
generate > "$out" || exit $?
if [ "$mode" = check ]; then
    if [ "$glob" != '*' ]; then
        # A subset run checks only the rows it produced.
        grep -v '^#' "$out" | grep -v '^id	' | while IFS= read -r row; do
            grep -qxF -- "$row" "$LEDGER" || { printf 'stale or missing: %s\n' "${row%%	*}"; exit 1; }
        done
        exit $?
    fi
    diff -u "$LEDGER" "$out"
    exit $?
fi
cp "$out" "$LEDGER"
printf 'faultinj-gnu-ledger: wrote %s (%s rows)\n' "$LEDGER" "$(grep -vc '^#\|^id	' "$LEDGER")" >&2
