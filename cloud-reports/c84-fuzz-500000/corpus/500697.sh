a=(A 'b c' a)
cat <(printf '%s:' "${v:-$((${#a[@]}))}" "${a[*]^a}")
