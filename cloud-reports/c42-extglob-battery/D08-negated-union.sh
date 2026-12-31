shopt -s extglob
: >a.py >a.pyc >b.rs >c.tar >tmp.rs
set -- !(*.@(py|pyc)|tmp*)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
