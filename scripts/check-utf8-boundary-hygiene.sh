#!/usr/bin/env bash
# check-utf8-boundary-hygiene.sh — static guard for the UTF-8 boundary bug
# class behind unixwin/niubash#92.
#
# Failure modes this guards:
#   1. Widening a payload byte into `char` (`bytes[i] as char`,
#      `*byte as char`, `let ch = bytes[i] as char`). On multibyte input that
#      Latin-1-encodes every byte into mojibake, and a widened continuation
#      byte (0x85/0xA0 inside e.g. U+60A0 or U+E0A0) can satisfy
#      `char::is_whitespace()`/`is_control()` and drive a mid-char slice.
#   2. Slicing a `&str`/`String` at a *character* counter instead of a byte
#      offset (`&raw[cursor + 1..]`), which panics on non-ASCII input.
#
# Usage:
#   scripts/check-utf8-boundary-hygiene.sh [SRC_DIR]     # default: src
#
# Exit status: 0 when clean, 1 when violations are found.
#
# Reviewed-safe `as char` sites (ASCII-only compares, Windows drive letters,
# octal/hex digit math, deliberate GNU-equivalent byte semantics) are listed
# in ALLOWLIST as `path::extended-regex` matched against the code part of
# each line (with `//` comments stripped). A new `as char` site fails this
# check until it is added here — that review step is the point of the guard.

set -u

SRC_DIR="${1:-src}"

if [[ ! -d "$SRC_DIR" ]]; then
    echo "check-utf8-boundary-hygiene: source dir '$SRC_DIR' not found" >&2
    exit 2
fi

# --- Allowlist: path::<extended regex over the line's code portion> --------
# Keep entries tight enough that a *different* `as char` in the same file
# still trips the check.
ALLOWLIST=$(cat <<'EOF'
# bind.rs: `d` is a delimiter byte parsed from the spec (always ASCII quote);
# the error message only echoes it.
src/builtins/bind/spec_parse.rs::no closing.*d as char
# bind.rs: `delimiter: Some(d as char)` — same `d` as above: isolate_sequence
# only accepts b'"' (0x22) / b'\'' (0x27), so the widened byte is ASCII by
# construction (never a UTF-8 continuation); the value is echoed in
# diagnostics and compared for equality (BindSpecError::delimiter).
src/builtins/bind/spec_parse.rs::delimiter: Some\(d as char\)
# bind.rs: `upper & 0x1f` is <= 0x1F by construction — a C0 control char,
# never a UTF-8 continuation byte (bind -x \C-x keyspec lowering).
src/builtins/bind/spec_parse.rs::\(upper as u8 & 0x1f\) as char
# cd.rs: `windows_bare_drive_operand` folds a bare `D:` operand to the `/d/`
# slash-drive form (niubash#481); `bytes[0].is_ascii_alphabetic()` on the same
# condition pins the widened byte to ASCII, never a UTF-8 continuation byte.
src/builtins/cd/resolve.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/builtins/cd/paths.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
# printf/longdouble/parse_and_format.rs: `decimal_digit_char` widens a decimal digit value
# (0-9 by construction, debug_asserted) — never a UTF-8 continuation byte.
src/builtins/printf/longdouble/parse_and_format.rs::\(b'0' \+ digit\) as char
# printf/longdouble/parse_and_format.rs: `hex_digit_char` widens a hex nibble (0-15 by
# construction, debug_asserted) plus an ASCII base — never >= 0x80.
src/builtins/printf/longdouble/parse_and_format.rs::\(base \+ nibble\) as char
src/builtins/pwd.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/alias_helpers/simple_sed.rs::for ch in &text\[cursor\.\.start\]
src/executor/alias_helpers/simple_sed.rs::for ch in &text\[cursor\.min\(text\.len\(\)\)\.\.\]
src/executor/arithmetic/expression.rs::is_shell_name_char\(\*ch as char\)
src/executor/arithmetic/factor.rs::(is_shell_name_(char|start)\(ch as char\)|arithmetic_digit_value\(ch as char|peek\(\)\? as char)
src/executor/arithmetic/lvalue.rs::(is_shell_name_char\(ch as char\)|peek\(\)\? as char)
# arithmetic/mod.rs: `decode_locale_quote_spans` (#3023) widens `b` only
# after the `if b >= 0x80 { push_char(...); continue; }` guard directly
# above, so the widened byte is ASCII by construction — never a UTF-8
# continuation byte. The widened char is compared for equality only
# (`'`, `$`, `"` dispatch), never passed to a predicate.
src/executor/arithmetic/mod.rs::(pair\[[0-9]+\] as char|as_bytes\(\)\[\*index\] as char|\(c as char\)|let ch = b as char)
src/executor/arithmetic/value/mod.rs::is_shell_name_char\(bytes\[end\] as char\)
src/executor/arrays/storage/quoting.rs::(out\.push\(byte as char\)|b'0' \+ .*as char)
# builtin_matrix.rs: the widened bytes are option letters from
# `spec_letters()` over the BUILTIN_TABLE Getopt spec literals, all
# ASCII (no non-ASCII byte in any `OptSpec::Getopt("...")` literal)
# — ASCII by construction. If a spec ever carried a non-ASCII
# letter, only the generated matrix slug would render Latin-1.
src/executor/builtin_matrix.rs::noarg\[[0-9]+\] as char
src/executor/builtin_matrix.rs::let l = \*?letter as char;
# builtin_opt.rs: `sign` is bytes[0] of a word that passed
# `is_option_word`, which admits only b'-' (or b'+' in plus mode)
# as word[0] — ASCII by construction. (The `c` half of the same
# diagnostic is NOT allowlisted: it comes from user argv and is
# rendered via `diagnostic_byte`, see builtin_opt.rs.)
src/executor/builtin_opt/mod.rs::sign as char
src/executor/command_substitution_pipelines/mod.rs::as_bytes\(\)\[[0-9]+\] as char
src/executor/conditional.rs::is_shell_name_char\(bytes\[name_start - 1\] as char\)
src/executor/conditional.rs::is_shell_name_start\(bytes\[name_start\] as char\)
src/executor/declare_local/mod.rs::is_shell_name_(start|char)\(c as char\)
# declare_local.rs: `Opt(c)` only fires for a byte found in the row's
# spec ("+acfgilnprtuxAFGI", all ASCII), so the widened byte is ASCII
# by construction, never a UTF-8 continuation byte. (The `optopt`
# half of the same scan is NOT allowlisted: it comes from user argv
# and is rendered lossy, see declare_option_scan.)
src/executor/declare_local/mod.rs::Opt\(c\) => letters\.push\(\(c as char
src/executor/declare_local/option_scan.rs::Opt\(c\) => letters\.push\(\(c as char
# declare_local.rs: `scan_flag_only_spec` (the byte-scan twin of the
# machine path above) pushes `c` only after `letter_bytes.contains(&c)`
# succeeds, where `letter_bytes` is the same row spec's letter bytes
# (static Getopt literal, all ASCII), so the widened byte is ASCII by
# construction, never a UTF-8 continuation byte. (The `optopt` half of
# the same scan is NOT allowlisted: it comes from user argv and is
# rendered lossy via String::from_utf8_lossy, see scan_flag_only_spec.)
src/executor/declare_local/option_scan.rs::letters\.push\(\(c as char, sign == b'-'\)\)
src/executor/execution_misc.rs::(as_bytes\(\)\[0\] as char|out\.push\(byte as char\)|b'0' \+ .*as char)
# external_file_builtins.rs: `mkdir_drive_root_prefix` (#4150) widens the
# matched byte only under the same match arm's `is_ascii_alphabetic()`
# guard — the byte is an ASCII drive letter by construction, never a
# UTF-8 continuation byte (same shape as the cd.rs/pwd.rs drive entries).
src/executor/external_file_builtins/options_diag.rs::\*letter as char
src/executor/init/mod.rs::bytes\[0\] as char
src/executor/parameter_case.rs::\} as char\);
src/executor/parameter_core.rs::bytes\[index\] as char
src/executor/path/cwd_display.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/path/command_spawn/shebang_and_winuxcmd.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/path/windows_argv/arg_translate.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/path/shell_root_map/mod.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/path/shell_root_map/roots_and_tools.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/executor/pipeline_exec/inline_filters.rs::\|byte\| byte as char
# read_split.rs: `byte_domain_text` (#2819) widens `*byte` only after the
# `if *byte < 0x80` guard directly above (the else branch routes >= 0x80
# bytes to `encode_raw_byte_marker`), so the widened byte is ASCII by
# construction — never a UTF-8 continuation byte. The widened char is
# collected into storage text, never passed to a predicate.
src/executor/read_split.rs::\(\*byte as char\)\.to_string\(\)
# read_helpers.rs: `StdinCharDecoder::next_unit` (#3334) widens `byte` only
# in the `if byte < 0x80` arm (the else arm routes >= 0x80 bytes to
# `raw_byte_unit`), so the widened byte is ASCII by construction — never
# a UTF-8 continuation byte. The widened char is a unit value, never
# passed to a predicate.
src/executor/read_helpers/mod.rs::StdinUnit::Char\(byte as char\)
src/executor/shift_echo_builtins.rs::\+ 0x40\) as char
# strmatch.rs (#3839): the five `as char` sites in the strmatch port are
# the deliberate Latin-1 lift of GNU's single-byte compile (smatch.c:301-304
# FOLD is TOLOWER over `unsigned char`; smatch.c:585-603 xstrmatch routes
# here only when the input is single-byte or unconvertible). The lifted
# chars flow into gmatch() with FNM_WIDE stripped (strmatch_bytes), where
# every predicate is ASCII-only (`is_ascii_*`, `(c as u32) <= 0x7F`, i32
# range compares) — a widened continuation byte can never satisfy one —
# and the wide compile (FNM_WIDE, `to_lowercase`/`isw*`) only ever sees
# real chars decoded by `from_utf8` in xstrmatch, never widened bytes.
# :135/:136 lift pattern/string bytes into the matcher's char domain;
# equality and ordering are preserved by the bijection, exactly GNU's
# `unsigned char` domain. :158 folds only after `c.is_ascii_uppercase()`,
# so (c as u8) + 32 is 0x61..=0x7A by construction. :284 compares a
# POSIX_COLLSYMS table byte (all ASCII) for equality only. :285 returns a
# POSIX_COLLSYMS code byte (all <= 0x7F) as a char.
src/executor/strmatch.rs::let pat: Vec<char> = pattern\.iter\(\)\.map\(\|&b\| b as char\)\.collect\(\);
src/executor/strmatch.rs::let s: Vec<char> = string\.iter\(\)\.map\(\|&b\| b as char\)\.collect\(\);
src/executor/strmatch.rs::\(\(c as u8\) \+ 32\) as char
src/executor/strmatch.rs::a as char == b
src/executor/strmatch.rs::return Some\(code as char\);
# windows_drive.rs: bare `D:` command rewritten to the `D:/` drive root
# (niubash#481/#483); the same `bytes[0].is_ascii_alphabetic()` guard pins the
# widened byte to ASCII, never a UTF-8 continuation byte.
src/executor/windows_drive.rs::(as_bytes\(\)|bytes)\[[0-9]+\] as char
src/expand/braces.rs::\(byte as char\)\.to_string\(\)
src/lexer/word.rs::as_bytes\(\)\[name_start - 1\] as char
src/parser/ast_print.rs::bytes\[index\] as char
src/parser/token_actions.rs::Some\(c as char\)
src/executor/parameter_replace/mod.rs::&value\[cursor
# script_driver.rs (#1961 alias arm + speculative feeder): `cursor`/`nl`
# are BYTE offsets, not char counters — `nl` comes from `find('\n')`, so it
# indexes a 0x0A byte, and `cursor` is only ever 0 or `nl + 1`. 0x0A is
# never a UTF-8 continuation byte (0x80..=0xBF), so both slice bounds are
# always char boundaries; the final-piece slice ends at `len()`.
src/script_driver/mod.rs::push_line\(&expanded_tail\[cursor\.\.nl\]
src/script_driver/mod.rs::push_line\(&spec_text\[cursor\.\.nl\]
src/script_driver/mod.rs::push_line\(&spec_text\[cursor\.\.\]
EOF
)

allowlisted() {
    # $1 = file path, $2 = code portion of the line
    local entry entry_file entry_re
    while IFS= read -r entry; do
        [[ -z "$entry" ]] && continue
        entry_file=${entry%%::*}
        entry_re=${entry#*::}
        if [[ "$1" == "$entry_file" ]] && printf '%s' "$2" | grep -qE "$entry_re"; then
            return 0
        fi
    done <<< "$ALLOWLIST"
    return 1
}

findings=""

# Every `as char` occurrence outside `//` comments. (Stripping at the first
# `//` is a heuristic; `as char` inside a string literal containing `//`
# would be missed — acceptable for a source guard.)
hits=$(grep -rnE 'as char' "$SRC_DIR" --include='*.rs' \
    | sed 's://.*::' \
    | grep -E 'as char' || true)

# --- Check 1: every `as char` site must be allowlisted ---------------------
while IFS= read -r hit; do
    [[ -z "$hit" ]] && continue
    file=${hit%%:*}
    rest=${hit#*:}
    lineno=${rest%%:*}
    code=$(printf '%s' "${rest#*:}" | sed 's/^ *//')
    if ! allowlisted "$file" "$code"; then
        findings="$findings
$file:$lineno: unreviewed byte->char widening: $code"
    fi
done <<< "$hits"

# --- Check 2: widened byte reaching a non-ASCII-capable char predicate -----
# `char::is_whitespace`/`is_control`/`is_alphabetic`/... return true for
# code points reachable by Latin-1-widening a UTF-8 continuation byte — the
# exact mechanism of the lexer/mod.rs heredoc panic. Unconditional: no
# allowlist entry exempts it.
predicate_re='is_(whitespace|control|alphabetic|numeric|alphanumeric|uppercase|lowercase)'

# 2a. Same line: `(byte_expr as char).is_whitespace()` etc.
while IFS= read -r hit; do
    [[ -z "$hit" ]] && continue
    findings="$findings
$hit (widened byte passed to non-ASCII-capable predicate)"
done < <(printf '%s\n' "$hits" | grep -E "as char\)?[[:space:]]*\.${predicate_re}\(" || true)

# 2b. Cross-line: `let V = ... as char` followed later by `V.is_whitespace()`
#     — the lexer panic had this shape (`let ch = bytes[i] as char`).
#     Rebinding (`let V = ...` without `as char`, a `|V|` closure parameter,
#     or `for V in`) clears the taint so shadowed real-char bindings do not
#     false-positive.
check2b=$(while IFS= read -r file; do
    [[ -z "$file" ]] && continue
    sed 's://.*::' "$file" | awk -v file="$file" -v pre="$predicate_re" '
        function bind_name(seg) {
            sub(/^let[[:space:]]+/, "", seg)
            sub(/[[:space:]]*=.*/, "", seg)
            return seg
        }
        {
            line = $0
            # A `let V =` rebinds V; clear any earlier byte-widened taint.
            if (match(line, /let[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]*=/)) {
                delete bound[bind_name(substr(line, RSTART, RLENGTH))]
            }
            # `let V = ... as char` taints V as a widened byte.
            if (match(line, /let[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]*=[^;]*as[[:space:]]+char/)) {
                bound[bind_name(substr(line, RSTART, RLENGTH))] = 1
            }
            # Closure param `|V|` and `for V in` rebind V to a real char.
            if (match(line, /\|[A-Za-z_][A-Za-z0-9_]*\|/)) {
                seg = substr(line, RSTART + 1, RLENGTH - 2)
                delete bound[seg]
            }
            if (match(line, /for[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]+in/)) {
                seg = substr(line, RSTART, RLENGTH)
                sub(/^for[[:space:]]+/, "", seg)
                sub(/[[:space:]]+in.*/, "", seg)
                delete bound[seg]
            }
            re = "\\.(" pre ")\\("
            if (line ~ re) {
                for (v in bound) {
                    if (index(line, v ".") > 0) {
                        printf "%s:%d: widened byte var %s reaches predicate: %s\n", file, NR, v, line
                    }
                }
            }
        }
    '
done < <(printf '%s\n' "$hits" | cut -d: -f1 | sort -u))
[[ -n "$check2b" ]] && findings="$findings
$check2b"

# --- Check 3: &str sliced at a char counter --------------------------------
# `&s[cursor + 1..]` where `cursor` counts characters was the original
# niubash#92 panic. Flag `&ident[name..]`/`&ident[name + K..]` for index
# names that conventionally denote char positions; byte-offset uses must be
# allowlisted.
while IFS= read -r hit; do
    [[ -z "$hit" ]] && continue
    file=${hit%%:*}
    rest=${hit#*:}
    lineno=${rest%%:*}
    code=$(printf '%s' "${rest#*:}" | sed 's/^ *//')
    if ! allowlisted "$file" "$code"; then
        findings="$findings
$file:$lineno: char-counter string slice: $code"
    fi
done < <(grep -rnE '&[A-Za-z_][A-Za-z0-9_]*\[\s*(cursor|char_index|char_pos|chars_i|char_idx)([^A-Za-z0-9_]|$)' "$SRC_DIR" --include='*.rs' \
    | sed 's://.*::' \
    | grep -E '&[A-Za-z_][A-Za-z0-9_]*\[' || true)

# --- Tally -----------------------------------------------------------------
count=$(printf '%s\n' "$findings" | grep -c . || true)
echo "check-utf8-boundary-hygiene: scanned $SRC_DIR"
if [[ "$count" -gt 0 ]]; then
    printf '%s\n' "$findings" | sed '/^$/d'
    echo
    echo "check-utf8-boundary-hygiene: $count violation(s) — review the sites above;"
    echo "fix the indexing/widening, or add an allowlist entry only after confirming the"
    echo "byte involved can never be a UTF-8 continuation byte (>= 0x80)."
    exit 1
fi
echo "check-utf8-boundary-hygiene: clean"
exit 0
