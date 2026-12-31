shopt -s extglob
: >rate >prorate >proprorate >overrate
set -- ?(pro)rate
printf '%s\n' "$#"
printf '<%s>\n' "$@"
