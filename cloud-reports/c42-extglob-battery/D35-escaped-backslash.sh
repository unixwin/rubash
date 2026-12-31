shopt -s extglob
: >'a\b' >ab >cd
set -- @(a\\b|cd)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
