x=0 y=0 z=0
v=$(( (x++ ? y++ : ++y) ? (z=x+y) : --z ))
printf 'v=%s x=%s y=%s z=%s\n' "${v}" "${x}" "${y}" "${z}"
