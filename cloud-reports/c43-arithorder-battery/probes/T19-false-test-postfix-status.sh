x=0 y=1
(( x++ ? --y : --x ))
rc=$?
printf 'rc=%s x=%s y=%s\n' "${rc}" "${x}" "${y}"
