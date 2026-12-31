shopt -s globstar
a=(ba aaa 'x y')
x=''
for i in ${v:-d/**/${u:-.*}.txt} "$((${#a[1]} & 3))" "${x@U}"; do printf '<%s>\n' "$i"; done
