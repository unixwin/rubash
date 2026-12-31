x='aba'
r=x
a=('a b' '' aba)
n=3
cat <(printf '[%s]' L"${u:-${#x}}"R ${!r} $((${#a[0]} + ${u:-$((n + 1))})))
