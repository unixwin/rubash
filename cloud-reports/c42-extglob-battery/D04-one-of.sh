shopt -s extglob
: >my >myth >thy >th >thth
set -- @(my|th)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
