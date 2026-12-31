i=0 z=1
v=$(( g=i++, z+=(g ? i-- : ++i), g=z-i ))
printf 'v=%s g=%s i=%s z=%s\n' "${v}" "${g}" "${i}" "${z}"
