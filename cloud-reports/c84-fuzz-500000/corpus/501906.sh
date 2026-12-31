n=1
g='?'
a=('a b' '' aba)
x='Az ab'
r=x
cat <(printf '%s:' "$((n + 1))" d/$g ${#a[*]}) <(printf '%s:' "${x@Q}" "${!r}")
