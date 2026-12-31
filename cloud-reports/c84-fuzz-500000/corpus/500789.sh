a=(A 'b c' a)
cat <(printf '<%s>\n' "${v:-$((1))}" ${a[1]@Q})
