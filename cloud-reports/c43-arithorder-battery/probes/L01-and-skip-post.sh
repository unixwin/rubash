x=0 y=7
v=$(( x++ && y++ ))
printf 'v=%s x=%s y=%s\n' "${v}" "${x}" "${y}"
