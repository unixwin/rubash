a=('' 'a*' 'a:a')
x='aba'
cat <(printf '<%s>\n' "${a[1]: 1:$(($(printf %s $((0 * 2))) % 3))}" "${x#a*}")
