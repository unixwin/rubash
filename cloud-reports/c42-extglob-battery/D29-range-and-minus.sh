shopt -s extglob
: >- >a >a- >ab >b-- >ac >-b
set -- +([-ab])
printf '%s\n' "$#"
printf '<%s>\n' "$@"
