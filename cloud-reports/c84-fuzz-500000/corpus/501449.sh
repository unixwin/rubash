a=('' 'a*' 'a:a')
p='a?'
set -- a bb aba
x='a:b:c'
cat <(printf '%s\n' "${a[1]}" "${a[*]%$p}" $((${#@} * ${#a[0]}))) <(printf '<%s>\n' "${x/$p/$(($(printf %s $((4 * 2))) % 3))}" ${a[@]%$p})
