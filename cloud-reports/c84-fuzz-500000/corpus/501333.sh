n=5
x='a b a'
cat <(printf '%s:' "$((n * 2))" "${x//?/X}")
