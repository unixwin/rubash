shopt -s extglob
: >mu >nu >xi >eta
p='@(mu|nu) ?(x)i'
set -- $p
printf '%s\n' "$#"
printf '<%s>\n' "$@"
