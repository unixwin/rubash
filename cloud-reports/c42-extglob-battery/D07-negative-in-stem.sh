shopt -s extglob
: >tag.x >tag.ox >tag.box >tag. >bog.x
set -- tag.!(x|ox)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
