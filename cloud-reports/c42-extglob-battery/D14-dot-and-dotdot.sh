shopt -s extglob
shopt -s dotglob globskipdots
: >.a >.b >a
set -- @(.|..|.a|a)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
