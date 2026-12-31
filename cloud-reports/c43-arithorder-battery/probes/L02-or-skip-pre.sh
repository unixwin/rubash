x=1 y=4
v=$(( x-- || --y ))
printf 'v=%s x=%s y=%s\n' "${v}" "${x}" "${y}"
