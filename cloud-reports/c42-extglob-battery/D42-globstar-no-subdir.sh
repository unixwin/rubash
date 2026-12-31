shopt -s extglob
shopt -s globstar
: >wax >watt >waxed
set -- **/@(wax|watt)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
