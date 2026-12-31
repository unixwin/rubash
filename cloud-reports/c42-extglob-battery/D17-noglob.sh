shopt -s extglob
set -f
: >mix >max
set -- m@(i|a)x
printf '%s\n' "$#"
printf '<%s>\n' "$@"
