i=2 j=3
v=$(( i++ ** (i==3 ? --j : j++) ))
printf 'v=%s i=%s j=%s\n' "${v}" "${i}" "${j}"
