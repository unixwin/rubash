a=('a b' '' aba)
n=3
set -- A 'ab c' a
g='[!x]*'
printf '%s:' "${v:-${a[$(((n?${#@}:n) & 3))%3]}}" d/[ab]$(((2 | ${#a[0]}) % 2 + 1)).* d/$(printf %s "$g")
