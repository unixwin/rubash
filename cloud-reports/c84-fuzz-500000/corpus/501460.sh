shopt -s nullglob
a=(A 'b c' a)
cat <(printf '%s:' Ld/a*$(($((${#a[@]} + 1)) % 2 + 1)).*:$# $(((${#a[*]} > $((${#a[0]} * 2))) & 3)) d/*/a**)
