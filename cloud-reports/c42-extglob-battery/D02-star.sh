shopt -s extglob
: >ail >tail >tatail >ttail >tataail
set -- *(t|ta)ail
printf '%s\n' "$#"
printf '<%s>\n' "$@"
