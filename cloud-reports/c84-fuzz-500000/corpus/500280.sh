a=('' 'a*' 'a:a')
x='aba'
r=x
set -- a bb aba
cat <(printf '<%s>\n' "${a[1]/%a/}" "${a[@]^^[ab]}" "${!r}" $((${#@} - (${#a[*]} ^ ${u:-5}))))
