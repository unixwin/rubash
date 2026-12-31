BASH_TRAPSIG=keep
trap 'echo unexpected' ERR
if false; then echo unreachable; fi
false || echo recovered
false | true
printf 'pipeline=%s value=%s\n' "${PIPESTATUS[*]}" "$BASH_TRAPSIG"
