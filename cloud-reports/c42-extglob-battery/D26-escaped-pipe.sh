shopt -s extglob
: >a >b >'a|b' >tail
set -- @(a\|b|tail)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
