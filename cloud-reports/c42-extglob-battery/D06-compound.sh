shopt -s extglob
: >az1 >az22 >bz1 >aaz22 >az >bz3b
set -- @(a|b)+(z)?(+([12]))
printf '%s\n' "$#"
printf '<%s>\n' "$@"
