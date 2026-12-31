x=-1 y=0
let '++x || y++'
rc=$?
printf 'rc=%s x=%s y=%s\n' "${rc}" "${x}" "${y}"
