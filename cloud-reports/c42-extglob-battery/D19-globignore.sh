shopt -s extglob
: >p.a >p.b >q.a >.r.a
GLOBIGNORE='@(p|q).a'
set -- *.@(a|b)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
