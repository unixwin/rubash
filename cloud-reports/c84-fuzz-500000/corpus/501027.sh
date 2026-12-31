a=(ba aaa 'x y')
n=3
shopt -s dotglob
g='[!x]*'
s=$(printf '[%s]' "$(printf '%s:' "${#a[1]}" "${a[$(((${#a[@]} * n) & 3))%3]}")" ${a[$(($((${#a[*]} + 1)) + 1))%3]} d/$(printf %s "$g").*)
printf '%s\n' "${s//a/_}"
