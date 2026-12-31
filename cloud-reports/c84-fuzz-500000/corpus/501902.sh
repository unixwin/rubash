x='aba'
a=('a b' '' aba)
n=1
set -- 'a b' '' ba
cat <(printf '[%s]' ${#x} ${a[$(((${#a[0]} != n) + 1))%3]}) <(printf '%s\n' "${a[$(((${#x} - ${#@}) * 2))%3]}" "$*")
