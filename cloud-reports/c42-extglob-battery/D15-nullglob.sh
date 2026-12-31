shopt -s extglob
shopt -s nullglob
: >sea >port
set -- +(ship|tug)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
