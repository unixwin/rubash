n=0 k=5 op='k+=3'
v=$(( n++ && op ))
printf 'v=%s n=%s k=%s op=%s\n' "${v}" "${n}" "${k}" "${op}"
