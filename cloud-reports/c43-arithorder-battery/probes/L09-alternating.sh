x=3 y=1 z=0
v=$(( (--x && --y) || (z++ || x--) ))
printf 'v=%s x=%s y=%s z=%s\n' "${v}" "${x}" "${y}" "${z}"
