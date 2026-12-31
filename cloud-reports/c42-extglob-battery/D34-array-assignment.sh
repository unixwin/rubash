shopt -s extglob
: >foo.dat >bar.dat >baz.txt
v=(@(foo|bar).dat)
printf '[%s]\n' "${v[@]}"
set -- *.@(dat|txt)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
