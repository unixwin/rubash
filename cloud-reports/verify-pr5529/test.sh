#!/bin/sh
# From repository root, give an absolute path to either debug binary.
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
git show a159fde5d6d7268ae5437d0fbece6891b1304a15:tests/heredoc_function_definition_print.rs >"$dir/test.rs"
CARGO_BIN_EXE_rubash="$1" rustc --edition 2021 --test "$dir/test.rs" -o "$dir/check"
timeout 60 "$dir/check"
