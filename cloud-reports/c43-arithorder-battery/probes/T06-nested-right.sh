g=0 h=2 tag=0
v=$(( g++ ? (tag=1) : --h ? (tag=g+h) : (tag=3) ))
printf 'v=%s g=%s h=%s tag=%s\n' "${v}" "${g}" "${h}" "${tag}"
