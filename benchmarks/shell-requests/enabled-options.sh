#!/usr/bin/env bash
# Each input line asks for the enabled set and shopt options in reusable form.
# No option names follow -s, so both commands only read state.
while IFS= read -r request; do
    shopt -sop || exit "$?"
    shopt -sp || exit "$?"
done
