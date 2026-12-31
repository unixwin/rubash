x='a b a'
r=x
n=5
cat <(cat <(printf '%s:' L"${!r}"_ $(($((${u:-$((n % 3))})) % 3)) "${!r}"))
