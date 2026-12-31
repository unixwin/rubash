n=1 x=5
v=$(( n ? x++ : $((n+=7)) ))
printf 'v=%s n=%s x=%s\n' "${v}" "${n}" "${x}"
