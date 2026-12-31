x=1 y=3 z=7
v=$(( x=y=(z++, z-x), z+=y ))
printf 'v=%s x=%s y=%s z=%s\n' "${v}" "${x}" "${y}" "${z}"
