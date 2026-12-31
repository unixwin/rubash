i=3 k=1 j=9
v=$(( i-- && --k && (j+=i) ))
printf 'v=%s i=%s k=%s j=%s\n' "${v}" "${i}" "${k}" "${j}"
