a=(ba aaa 'x y')
x='aba'
cat <(printf '<%s>\n' "$(printf '%s\n' ${a[@]##a*} ${#a[@]})" ${x: -1:2} "${a[*]/%?/<&>}")
