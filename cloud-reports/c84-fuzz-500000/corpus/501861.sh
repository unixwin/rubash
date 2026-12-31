n=1
a=('a b' '' aba)
cat <(printf '%s:' "$((n % 3))" ${a[*]/#a/${n:-Z}})
