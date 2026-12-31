x='abBA'
r=x
n=2
cat <(cat <(printf '[%s]' "$(printf '[%s]' $((${u:-5})) "$((${u:-3} * 2))" "${!r}")" "$((n % 3))"))
