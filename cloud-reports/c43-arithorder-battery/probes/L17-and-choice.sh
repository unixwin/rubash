n=2 k=1 t=0
v=$(( n-- && --k ? t++ : (t=n+k) ))
printf 'v=%s n=%s k=%s t=%s\n' "${v}" "${n}" "${k}" "${t}"
