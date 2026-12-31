shopt -s extglob
: >it >kit >kikit >kikikit >kkit
set -- +(ki)t
printf '%s\n' "$#"
printf '<%s>\n' "$@"
