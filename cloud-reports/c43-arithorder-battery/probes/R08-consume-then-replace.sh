i=1 x='i++' y=x
v=$(( y++, y+i ))
printf 'v=%s i=%s x=%s y=%s\n' "${v}" "${i}" "${x}" "${y}"
