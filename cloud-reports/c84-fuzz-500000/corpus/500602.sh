a=('' 'a*' 'a:a')
set -- a bb aba
cat <(printf '%s\n' a"${a[@],,}"R ${#@} $((${#a[0]} - ${u:-$((${#a[0]} % 3))})))
