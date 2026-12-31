x=1 y=0 z=0
v=$(( (x-- || y++) && (z+=x+1) ))
printf 'v=%s x=%s y=%s z=%s\n' "${v}" "${x}" "${y}" "${z}"
