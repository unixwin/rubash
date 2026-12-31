a=(A 'b c' a)
set -- a bb aba
x='a:b:c'
cat <(cat <(printf '<%s>\n' a"$((${u:-5} * 2))"R "${a[$((${#@} & 3))%3]}" "${x: -1:1}"))
