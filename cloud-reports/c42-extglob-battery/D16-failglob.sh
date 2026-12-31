shopt -s extglob
shopt -s failglob
: >puzzle >jigsaw
set -- @(puzz|jig)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
