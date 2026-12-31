x=2 z=1
v=$(( x || ++z, z+=x-- ))
printf 'v=%s x=%s z=%s\n' "${v}" "${x}" "${z}"
