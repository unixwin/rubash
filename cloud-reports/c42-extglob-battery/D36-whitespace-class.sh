shopt -s extglob
: >'h v' >'h	v' >'h
v' >hvv >h-v
set -- h+([[:space:]])v
printf '%s\n' "$#"
printf '<%s>\n' "$@"
