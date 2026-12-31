a=(ba aaa 'x y')
set -- a bb aba
n=5
for i in "${v:-pre${a[1]@Q}_}" "${a[*]: 1:2}" $((${#@} * n)); do printf '<%s>\n' "$i"; done
