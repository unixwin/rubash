a=('a b' '' aba)
for i in "${v:-${v:-d/?$((5 % 2 + 1))}}" ${a[@]: -1:$(((0 ^ 3)))}; do printf '<%s>\n' "$i"; done
