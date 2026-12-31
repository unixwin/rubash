a=('a b' '' aba)
n=2
cat <(printf '%s:' a${#a[@]}_ "${#a[1]}" "$((n + 1))")
