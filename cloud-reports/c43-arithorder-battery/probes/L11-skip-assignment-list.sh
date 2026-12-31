n=0 p=3
v=$(( n && (p*=2, ++n, p--) ))
printf 'v=%s n=%s p=%s\n' "${v}" "${n}" "${p}"
