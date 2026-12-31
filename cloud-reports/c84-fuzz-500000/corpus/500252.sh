a=('a b' '' aba)
n=3
shopt -s dotglob
x='Az ab'
cat <(printf '[%s]' "${v:-$(cat <(printf '%s\n' "${a[$(((n + ${#a[1]}) * 2))%3]}" d/${u:-a' '*}))}" "${x/a/}" "${a[1]%a*}")
