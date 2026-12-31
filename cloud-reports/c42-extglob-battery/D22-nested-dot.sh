shopt -s extglob
mkdir logs misc
: >logs/.raw >logs/.tmp >logs/data >misc/.raw
set -- @(logs|misc)/.!(tmp)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
