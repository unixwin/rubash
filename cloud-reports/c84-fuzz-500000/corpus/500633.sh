a=('a b' '' aba)
for i in "${#a[*]}" "${a[@]: -1:1}" ${a[$((${u:-$((${#a[1]} & 3))} + 1))%3]}; do printf '<%s>\n' "$i"; done
