shopt -s extglob
: >.map >map >cap >.cap
set -- !(map)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
