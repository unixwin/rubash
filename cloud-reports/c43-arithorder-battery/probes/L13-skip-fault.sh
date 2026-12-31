n=4 k=3
(( n-- || (k/=0) ))
rc=$?
printf 'rc=%s n=%s k=%s\n' "${rc}" "${n}" "${k}"
