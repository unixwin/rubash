a=(fun inkstone sea)
i=2
printf '%s %s %s\n' "${#a[i--]}" "${#a[--i]}" "$i"
