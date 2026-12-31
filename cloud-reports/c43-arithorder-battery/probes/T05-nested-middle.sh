g=1 h=0 tag=7
v=$(( g++ ? h++ ? ++tag : tag-- : (tag=0) ))
printf 'v=%s g=%s h=%s tag=%s\n' "${v}" "${g}" "${h}" "${tag}"
