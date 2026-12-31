x=2 y=5
let 'x-=2, x && ++y, y-=x++, x*=y'
rc=$?
printf 'rc=%s x=%s y=%s\n' "${rc}" "${x}" "${y}"
