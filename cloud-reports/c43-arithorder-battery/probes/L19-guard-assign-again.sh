x=3 c=0
v=$(( (c=x--) && (x-=c) && ++c ))
printf 'v=%s x=%s c=%s\n' "${v}" "${x}" "${c}"
