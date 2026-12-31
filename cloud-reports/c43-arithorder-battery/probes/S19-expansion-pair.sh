a=(8 13 21)
i=1
printf '%s,%s,%s\n' "${a[i++]}" "${a[++i-1]}" "$i"
printf 'final=%s\n' "$i"
