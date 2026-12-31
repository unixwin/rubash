p='++n' q='--n' n=4
v=$(( n%2 ? p : q ))
printf 'v=%s n=%s p=%s q=%s\n' "${v}" "${n}" "${p}" "${q}"
