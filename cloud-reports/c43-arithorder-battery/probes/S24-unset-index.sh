a=(5 6 7)
i=1
unset 'a[i--]'
printf '%s %s %s %s\n' "$i" "${a[0]-gone}" "${a[1]-gone}" "${a[2]-gone}"
