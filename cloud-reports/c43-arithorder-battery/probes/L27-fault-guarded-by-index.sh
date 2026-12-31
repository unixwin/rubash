i=0 n=3 a=(4 1)
v=$(( a[i++] || (n/=i-1), n+=i ))
printf 'v=%s n=%s i=%s\n' "${v}" "${n}" "${i}"
