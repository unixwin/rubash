declare -ai a=(5 7 9)
i=0
a[i++]='i++ + 6'
printf '%s %s %s %s\n' "$i" "${a[0]}" "${a[1]}" "${a[2]}"
