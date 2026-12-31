a=('' 'a*' 'a:a')
n=4
set -- 'a b' '' ba
s=$(printf '<%s>\n' ${#a[0]} "${a[$(((n ^ 1) % 3))%3]}" "${@: -2}")
printf '%s\n' "${s//a/_}"
