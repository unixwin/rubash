a=(A 'b c' a)
cat <(printf '[%s]' ${a[*],,} "$((5 * 2))") <(printf '%s\n' ${#a[*]} "${a[1]^^}")
