x=5 y=12
v=$(( x^=y, y^=x, x^=y ))
printf 'v=%s x=%s y=%s\n' "${v}" "${x}" "${y}"
