shopt -s extglob
mkdir bin lib
: >note >lib/b >bin/a
set -- @(note|lib|bin)/
printf '%s\n' "$#"
printf '<%s>\n' "$@"
