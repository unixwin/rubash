x='a:b:c'
r=x
a=('' 'a*' 'a:a')
n=2
s=$(printf '<%s>\n' "$(printf '%s:' "${v:-${!r}}" "${x: 1:1}" "${a[1]: 1:1}" > >(cat))" ${!r} "${a[$((n * 2))%3]}")
printf '%s\n' "${s//a/_}"
