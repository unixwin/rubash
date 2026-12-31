shopt -s extglob
mkdir a b
: >top.k >a/j.k >b/ab.c
set -- **/*.@(c|k)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
