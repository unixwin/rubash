x=1 y=4
v=$(( x-- ? y++ : y--, x=y-x ))
printf 'v=%s x=%s y=%s\n' "${v}" "${x}" "${y}"
