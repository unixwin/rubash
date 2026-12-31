x=2 y=1
(( --x && --y ))
rc=$?
printf 'rc=%s x=%s y=%s\n' "${rc}" "${x}" "${y}"
