g='a*'
a=('' 'a*' 'a:a')
x='Az ab'
s=$(printf '%s\n' "$(printf '%s:' d/$(printf %s "$g").?xt ${a[*]//a/<&>} > >(cat))" "${x: 1:2}")
printf '%s\n' "${s//a/_}"
