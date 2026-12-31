shopt -s globstar
set -- a bb aba
a=(ba aaa 'x y')
for i in ${v:-d/**/${u:-{a,b}*}.txt} $* $((${#a[0]} + ${u:-1})); do printf '<%s>\n' "$i"; done
