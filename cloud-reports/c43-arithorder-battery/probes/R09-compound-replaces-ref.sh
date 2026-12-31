i=3 x='++i' y=x
v=$(( y+=i++, y+i ))
printf 'v=%s i=%s x=%s y=%s\n' "${v}" "${i}" "${x}" "${y}"
