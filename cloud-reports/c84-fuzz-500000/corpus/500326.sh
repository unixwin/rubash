x='aba'
a=('a b' '' aba)
cat <(cat <(printf '<%s>\n' "${x@Q}" "${x/%[ab]/X}" "${a[$(($((${#a[1]} * 2)) + 1))%3]}"))
