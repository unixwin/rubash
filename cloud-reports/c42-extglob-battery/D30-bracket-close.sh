shopt -s extglob
: >'x]' >']' >- >a >z
set -- @([]-]|a)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
