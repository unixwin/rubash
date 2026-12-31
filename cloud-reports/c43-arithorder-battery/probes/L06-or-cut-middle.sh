i=0 k=-2 j=3
v=$(( i++ || k++ || (j-=k) ))
printf 'v=%s i=%s k=%s j=%s\n' "${v}" "${i}" "${k}" "${j}"
